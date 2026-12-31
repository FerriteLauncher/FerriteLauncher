//! What sandboxed games try to reach: kept for the profile's Sandbox tab,
//! and allowed or blocked from there, for the network also while a game runs.

use std::collections::HashMap;
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError, Weak};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use ferrite_launcher::access::{Attempt, Log, Target};
use ferrite_launcher::{
    Launcher, NetworkRule, NetworkSettings, Profile, ProfileEdit, SharedFolder, Site,
};
use ferrite_process::{LineHandler, Stream};

use super::refusals;

/// How often the file is written while things are added.
const SAVE_EVERY: Duration = Duration::from_secs(1);

fn lock<T: ?Sized>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

// ---- the log --------------------------------------------------------------

/// What the games of `profile` tried to reach.
pub fn log(launcher: &Launcher, profile: &str) -> Log {
    read(&launcher.layout().sandbox_log(profile))
}

/// One that cannot be read is as good as none.
fn read(path: &Path) -> Log {
    std::fs::read(path)
        .ok()
        .and_then(|bytes| serde_json::from_slice(&bytes).ok())
        .unwrap_or_default()
}

fn write(path: &Path, log: &Log) -> io::Result<()> {
    let folder = path.parent().ok_or(io::ErrorKind::InvalidInput)?;
    std::fs::create_dir_all(folder)?;
    // In one step, so that a reader never finds half of it.
    let new = path.with_extension("new");
    std::fs::write(&new, serde_json::to_vec(log)?)?;
    std::fs::rename(new, path)
}

/// Forget those things that `which` picks of what the games of `profile` tried
/// to reach, also for a game that runs.
pub fn clear(
    launcher: &Launcher,
    profile: &str,
    which: impl Fn(&Target) -> bool,
) -> io::Result<()> {
    let path = launcher.layout().sandbox_log(profile);
    for state in lock(&RUNNING).iter().filter_map(Weak::upgrade) {
        let mut state = lock(&state);
        if state.path.as_ref() == Some(&path) {
            state.log.entries.retain(|e| !which(&e.target));
        }
    }
    let mut log = read(&path);
    log.entries.retain(|e| !which(&e.target));
    write(&path, &log)
}

/// The logs of the games that run.
static RUNNING: Mutex<Vec<Weak<Mutex<State>>>> = Mutex::new(Vec::new());

struct State {
    path: Option<PathBuf>,
    log: Log,
    /// How often this game had tried each when it was last told.
    told: HashMap<Target, u64>,
    is_saved: bool,
    saved: Instant,
}

impl State {
    /// Take up an attempt. Returns what to say about it, once for each thing
    /// that is refused.
    fn add(&mut self, attempt: Attempt) -> Option<String> {
        let before = self.told.insert(attempt.target.clone(), attempt.times);
        let refused = match &attempt.target {
            Target::File { .. } => format!("refused {}", attempt.target),
            Target::Network { .. } => format!("refused a connection to {}", attempt.target),
        };
        let line = (!attempt.allowed && before.is_none()).then_some(refused);
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |d| d.as_secs());
        self.log.add(attempt, before.unwrap_or(0), now);
        self.is_saved = false;
        line
    }

    fn save(&mut self) {
        if self.is_saved {
            return;
        }
        // Tried again with the next change; the game does not depend on it.
        self.is_saved = (self.path.as_ref()).is_none_or(|path| write(path, &self.log).is_ok());
        self.saved = Instant::now();
    }
}

/// Keeps the log of a game until it is dropped.
pub struct Tried(Arc<Mutex<State>>);

impl Tried {
    pub fn save_when_due(&self) {
        let mut state = lock(&self.0);
        if state.saved.elapsed() >= SAVE_EVERY {
            state.save();
        }
    }
}

impl Drop for Tried {
    fn drop(&mut self) {
        lock(&self.0).save();
    }
}

/// `on_line` for a game whose sandbox tells what it tried. That goes into the
/// file `log`, if there is one, and `on_line` gets a line about each thing
/// that was refused.
///
/// Where the sandbox does not tell which files it refused, `refused` says
/// what it refused of a file that the game could not open
/// ([`ferrite_launcher::OwnFiles::refused`]). `None` for a game whose files
/// are open, which the sandbox refuses none.
pub fn watching(
    on_line: Arc<LineHandler>,
    log: Option<PathBuf>,
    refused: Option<impl Fn(&Path) -> Option<Target> + Send + Sync + 'static>,
) -> (Arc<LineHandler>, Tried) {
    let is_watched = ferrite_launcher::can_watch_games();
    let mut before = log.as_deref().map(read).unwrap_or_default();
    let known = before.entries.len();
    if let Some(refused) = refused.as_ref().filter(|_| !is_watched) {
        // Kept by a Ferrite that did not look at that.
        before.entries.retain(|e| match &e.target {
            Target::File { path, .. } => refused(path).is_some(),
            Target::Network { .. } => true,
        });
    }
    let state = Arc::new(Mutex::new(State {
        is_saved: before.entries.len() == known,
        log: before,
        path: log,
        told: HashMap::new(),
        saved: Instant::now(),
    }));
    let mut running = lock(&RUNNING);
    running.retain(|r| r.strong_count() > 0);
    running.push(Arc::downgrade(&state));
    drop(running);
    let tried = Tried(state.clone());
    let handler = move |stream, line: &str| {
        if stream != Stream::Sandbox {
            return on_line(stream, line);
        }
        if let Some(attempt) = Attempt::in_line(line) {
            let refused = lock(&state).add(attempt);
            if let Some(line) = refused {
                on_line(stream, &line);
            }
            return;
        }
        if let Some(path) = refusals::file_in(line) {
            // The sandbox has told that itself.
            if is_watched {
                return;
            }
            let Some(target) = refused.as_ref().and_then(|r| r(Path::new(path))) else {
                return;
            };
            lock(&state).add(Attempt {
                target,
                allowed: false,
                times: 1,
            });
        }
        on_line(stream, line);
    };
    (Arc::new(handler), tried)
}

// ---- the network while a game runs ----------------------------------------

/// How often the profile is looked at for other settings.
const LOOK_EVERY: Duration = Duration::from_secs(1);

/// What the network of a running game goes by. It follows the profile, whoever
/// changes that, as far as it can ([`ferrite_launcher::network_change`]).
pub struct NetworkInUse {
    profile: String,
    control: Box<dyn Write + Send>,
    settings: NetworkSettings,
    looked: Instant,
}

impl NetworkInUse {
    pub fn new(launcher: &Launcher, profile: &str, control: Box<dyn Write + Send>) -> Self {
        NetworkInUse {
            profile: profile.to_owned(),
            control,
            settings: launcher.config().sandbox.network.clone(),
            looked: Instant::now(),
        }
    }

    pub fn follow(&mut self, launcher: &Launcher) {
        if self.looked.elapsed() < LOOK_EVERY {
            return;
        }
        self.looked = Instant::now();
        // A profile that cannot be read now may be read the next time.
        if let Ok(settings) = launcher.profiles().sandbox_network(&self.profile) {
            self.go_by(settings);
        }
    }

    fn go_by(&mut self, settings: NetworkSettings) {
        // Fails for a game that is ending.
        if settings != self.settings
            && ferrite_launcher::change_network(&mut self.control, &settings).is_ok()
        {
            self.settings = settings;
        }
    }
}

// ---- allowing and blocking ------------------------------------------------

/// The edit that allows or blocks `site` in `profile`. With the `target`
/// that this is about, narrower rules that would still say otherwise go.
pub fn decide_site(
    profile: &Profile,
    site: Site,
    allow: bool,
    target: Option<&Target>,
) -> ProfileEdit {
    let mut rules = profile.sandbox.network.rules.clone();
    let rule = NetworkRule { allow, site };
    match target.and_then(Target::connection) {
        Some(connection) => rules.settle(&connection, rule),
        None => rules.set(rule),
    }
    ProfileEdit {
        sandbox_rules: Some(rules),
        ..Default::default()
    }
}

/// How far the games of `profile` may use `path`, from their next start on.
pub fn folder_access(profile: &Profile, path: &Path) -> Option<FolderAccess> {
    let folders = profile.sandbox.folders.iter();
    folders
        .filter(|f| path.starts_with(&f.path))
        .map(|f| match f.write {
            true => FolderAccess::Write,
            false => FolderAccess::Read,
        })
        .max()
}

/// The edit that lets the games of `profile` use the folder `path`, or,
/// without `access`, no longer anything that `path` is in.
pub fn decide_folder(profile: &Profile, path: &Path, access: Option<FolderAccess>) -> ProfileEdit {
    let mut folders = profile.sandbox.folders.clone();
    match access {
        None => folders.retain(|f| !path.starts_with(&f.path)),
        Some(access) => {
            let write = access == FolderAccess::Write;
            // One that is in it is no longer needed, unless it allows more.
            folders.retain(|f| !f.path.starts_with(path) || (f.write && !write && f.path != path));
            folders.push(SharedFolder {
                path: path.to_owned(),
                write,
            });
        }
    }
    ProfileEdit {
        sandbox_folders: Some(folders),
        ..Default::default()
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum FolderAccess {
    Read,
    Write,
}

#[cfg(test)]
mod tests {
    use ferrite_launcher::Protocol;

    use super::*;

    fn site(host: &str) -> Target {
        Target::Network {
            protocol: Protocol::Https,
            host: host.into(),
            port: 443,
            path: None,
        }
    }

    fn line(target: Target, allowed: bool, times: u64) -> String {
        Attempt {
            target,
            allowed,
            times,
        }
        .to_line()
    }

    #[test]
    fn what_is_tried_is_kept_and_what_is_refused_is_said_once() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("sandbox-log/a.json");
        let lines = Arc::new(Mutex::new(Vec::new()));
        let play = |told: &[String]| {
            let sink = lines.clone();
            let on_line = Arc::new(move |_, l: &str| lock(&sink).push(l.to_owned()));
            let (on_line, tried) = watching(on_line, Some(path.clone()), Some(|_: &Path| None));
            on_line(Stream::Stdout, "tried {}");
            for l in told {
                on_line(Stream::Sandbox, l);
            }
            tried.save_when_due();
            drop(tried);
        };
        let (a, b) = (site("a.example.com"), site("b.example.com"));
        play(&[
            line(a.clone(), false, 1),
            line(b.clone(), true, 1),
            line(a.clone(), false, 5),
            "refused a connection to the socket /x".into(),
        ]);
        play(&[line(a.clone(), true, 2)]);
        assert_eq!(
            *lock(&lines),
            [
                "tried {}",
                "refused a connection to https://a.example.com",
                "refused a connection to the socket /x",
                "tried {}",
            ]
        );
        let log = read(&path);
        let entries: Vec<_> = (log.entries.iter())
            .map(|e| (e.target.clone(), e.allowed, e.times))
            .collect();
        assert_eq!(entries, [(a, true, 7), (b, true, 1)]);
    }

    #[test]
    fn files_that_the_game_may_use_are_not_told() {
        // The sandbox tells that itself there.
        if ferrite_launcher::can_watch_games() {
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        let log = dir.path().join("a.json");
        let file = |path: &str| Target::File {
            path: path.into(),
            write: false,
        };
        let mut before = Log::default();
        for path in ["/game/old", "/old"] {
            let attempt = Attempt {
                target: file(path),
                allowed: false,
                times: 4,
            };
            before.add(attempt, 0, 1);
        }
        write(&log, &before).unwrap();
        let lines = Arc::new(Mutex::new(Vec::new()));
        let sink = lines.clone();
        let (on_line, tried) = watching(
            Arc::new(move |_, l: &str| lock(&sink).push(l.to_owned())),
            Some(log.clone()),
            Some(move |path: &Path| {
                (!path.starts_with("/game")).then(|| file(path.to_str().unwrap()))
            }),
        );
        let on_line = refusals::watching(on_line);
        for path in ["/game/.git", "/secret"] {
            let line = format!("java.nio.file.AccessDeniedException: {path}");
            on_line(Stream::Stdout, &line);
        }
        drop(tried);
        let told: Vec<_> = (lock(&lines).iter())
            .filter(|l| l.starts_with("refused"))
            .cloned()
            .collect();
        assert_eq!(told, ["refused /secret (as the game says)"]);
        let kept: Vec<_> = read(&log).entries.into_iter().map(|e| e.target).collect();
        assert_eq!(kept, [file("/secret"), file("/old")]);
    }

    #[test]
    fn a_running_game_is_told_other_settings_once() {
        #[derive(Clone, Default)]
        struct Sent(Arc<Mutex<Vec<u8>>>);
        impl Write for Sent {
            fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
                lock(&self.0).extend(bytes);
                Ok(bytes.len())
            }
            fn flush(&mut self) -> io::Result<()> {
                Ok(())
            }
        }
        let sent = Sent::default();
        let mut in_use = NetworkInUse {
            profile: "a".into(),
            control: Box::new(sent.clone()),
            settings: NetworkSettings::default(),
            looked: Instant::now(),
        };
        in_use.go_by(NetworkSettings::default());
        assert!(lock(&sent.0).is_empty());
        let mut profile = Profile::new("a", "A", "1.21.1");
        let edit = decide_site(&profile, "example.com".parse().unwrap(), false, None);
        edit.apply(&mut profile).unwrap();
        for _ in 0..2 {
            in_use.go_by(profile.sandbox.network.clone());
        }
        let sent = String::from_utf8(lock(&sent.0).clone()).unwrap();
        let rules = r#"{"access":"allowed","rules":{"rules":[{"block":"example.com"}]}}"#;
        assert_eq!(sent, format!("{rules}\n"));
    }

    #[test]
    fn folders_are_given_and_taken_back() {
        let dir = tempfile::tempdir().unwrap();
        let house = dir.path().join("schematics/castles/house.nbt");
        std::fs::create_dir_all(house.parent().unwrap()).unwrap();
        std::fs::write(&house, "").unwrap();
        let mut profile = Profile::new("a", "A", "1.21.1");
        let mut folders = |path: &Path, access| {
            let edit = decide_folder(&profile, path, access);
            edit.apply(&mut profile).unwrap();
            profile.sandbox.folders.clone()
        };
        let castles = house.parent().unwrap();
        assert_eq!(
            folders(castles, Some(FolderAccess::Read)),
            [SharedFolder::read_only(castles)]
        );
        let all = dir.path().join("schematics");
        folders(castles, Some(FolderAccess::Write));
        assert_eq!(
            folders(&all, Some(FolderAccess::Read)),
            [
                SharedFolder::writable(castles),
                SharedFolder::read_only(&all)
            ]
        );
        assert_eq!(
            folders(&all, Some(FolderAccess::Write)),
            [SharedFolder::writable(&all)]
        );
        assert_eq!(folders(&house, None), []);
    }
}
