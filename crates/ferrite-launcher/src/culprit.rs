//! The search for the mods behind a problem of a profile: its state on
//! disk, and the directory the game is started in meanwhile.
//!
//! The game never runs in the profile's own directory during a search. A
//! start without some mods can rewrite configs and take blocks and items
//! out of a world for good, and a search that is cut short would leave
//! mods moved away. So each start runs in a copy
//! (`culprit/<id>/game`), which is brought back to the profile's state
//! before every start; the profile's directory is only read.
//!
//! What to try next is decided by `ferrite_mods::culprit`. The state
//! (`culprit/<id>/search.json`) holds what the player chose, the jars the
//! search began with, and every start and its answer.

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::io;
use std::path::{Component, Path, PathBuf};
use std::time::UNIX_EPOCH;

use ferrite_mods::culprit::{Next, Outcome, Rules, Suspects, Trial, Verdict};
use ferrite_mods::scan::{ModIndex, is_mod_file_name, scan_dir};
use ferrite_mods::switch::jar_of_off_name;
use ferrite_net::download::CancelToken;
use ferrite_paths::{NOTES_DIR, PROFILE_ID_FILE};
use ferrite_process::crash::Crash;
use ferrite_profile::{ModLoader, Profile};
use serde::{Deserialize, Serialize};

use crate::mirror::{self, Copied, MirrorError, Rule};
use crate::{Launcher, LauncherConfig, LauncherError, LoaderKind, Prepared, QuickPlay};

/// Version of `search.json`.
const SCHEMA: u32 = 1;

/// What the player looks for.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CulpritProblem {
    /// The game crashes before its title screen. The launcher sees by
    /// itself whether it does.
    StartCrash,
    /// Anything else. The player says whether it is there.
    Other,
}

/// What a search is about.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CulpritOptions {
    pub problem: CulpritProblem,
    /// Folder of the world whose copy the game gets, and opens at start
    /// when it can. The game has no world otherwise.
    pub world: Option<String>,
    /// Mods that stay in, by mod id or file name.
    pub keep: Vec<String>,
    /// Requirements the jars do not declare: a mod and those it needs, by
    /// mod id or file name.
    pub needs: Vec<(String, Vec<String>)>,
}

/// One jar of the `mods` folder when the search began.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SearchedJar {
    pub file: String,
    /// The mod's name, when it says one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub version: Option<String>,
    size: u64,
    /// Nanoseconds since 1970.
    modified: u64,
}

impl SearchedJar {
    /// The mod's name, or the file's.
    pub fn title(&self) -> &str {
        self.name.as_deref().unwrap_or(&self.file)
    }
}

/// Who said what a start showed.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum AnsweredBy {
    Launcher,
    Player,
}

/// One start of the game during a search.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CulpritStart {
    #[serde(flatten)]
    pub trial: Trial,
    pub by: AnsweredBy,
    /// How the game crashed, if it did.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub crash: Option<Crash>,
}

/// A search and all that is known so far.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CulpritSearch {
    schema: u32,
    pub problem: CulpritProblem,
    pub world: Option<String>,
    /// Unix seconds.
    pub started: u64,
    #[serde(default)]
    pub rules: Rules,
    pub jars: Vec<SearchedJar>,
    pub starts: Vec<CulpritStart>,
    /// How the search ended. Kept, because acting on it (removing the mod)
    /// changes the mods it would be worked out from.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub verdict: Option<Verdict>,
}

impl CulpritSearch {
    /// The mod in `file`, as the search began with it.
    pub fn jar(&self, file: &str) -> Option<&SearchedJar> {
        self.jars.iter().find(|j| j.file == file)
    }

    /// What an earlier start showed that crashed like `crash`. The problem
    /// is there when it was in any of them, as one start can crash for
    /// several reasons.
    pub fn known_crash(&self, crash: &Crash) -> Option<Outcome> {
        let known = |s: &&CulpritStart| s.crash.as_ref().is_some_and(|c| c.same_as(crash));
        let outcomes: Vec<Outcome> = self
            .starts
            .iter()
            .filter(known)
            .map(|s| s.trial.outcome)
            .collect();
        if outcomes.contains(&Outcome::Happens) {
            return Some(Outcome::Happens);
        }
        outcomes.last().copied()
    }

    /// What to do next.
    pub fn next(&self, suspects: &Suspects) -> Next {
        let trials: Vec<Trial> = self.starts.iter().map(|s| s.trial.clone()).collect();
        suspects.next(&trials)
    }
}

/// How the `mods` folder differs from the one a search began with.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ModsChange {
    pub added: Vec<String>,
    pub removed: Vec<String>,
    pub replaced: Vec<String>,
}

impl std::fmt::Display for ModsChange {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let parts: Vec<String> = [
            ("added", &self.added),
            ("removed", &self.removed),
            ("replaced", &self.replaced),
        ]
        .iter()
        .filter(|(_, files)| !files.is_empty())
        .map(|(what, files)| match files.as_slice() {
            [one] => format!("{one} {what}"),
            [first, rest @ ..] => format!("{first} and {} more {what}", rest.len()),
            [] => String::new(),
        })
        .collect();
        f.write_str(&parts.join(", "))
    }
}

#[derive(Debug, thiserror::Error)]
pub enum CulpritError {
    #[error("profile {0:?} has no mods to search")]
    NoMods(String),
    #[error("no installed mod has the id or file name {0:?}")]
    UnknownMod(String),
    #[error("the mods changed since the search began ({0})")]
    ModsChanged(ModsChange),
    #[error("the saved search {path} cannot be read: {message}")]
    Damaged { path: PathBuf, message: String },
    #[error("could not write {path}")]
    Write {
        path: PathBuf,
        #[source]
        source: io::Error,
    },
    #[error(transparent)]
    Copy(MirrorError),
}

impl From<MirrorError> for LauncherError {
    fn from(e: MirrorError) -> Self {
        match e {
            MirrorError::Cancelled => LauncherError::Cancelled,
            e => CulpritError::Copy(e).into(),
        }
    }
}

/// Things at the top of a game directory that a start does not need and
/// that can be large: what it writes for the player, and what only the
/// official launcher keeps there.
const LEFT_OUT: [&str; 13] = [
    "assets",
    "backups",
    "bin",
    "instances",
    "libraries",
    "replay_recordings",
    "replay_videos",
    "runtime",
    "screenshots",
    "simplebackups",
    "versions",
    "webcache",
    "webcache2",
];

/// Things at the top of a game directory that the copy keeps for itself:
/// logs, which are read after a crash, and caches, which cost time to
/// build again.
const OWN: [&str; 6] = [
    ".cache",
    ".fabric",
    ".git",
    ".mixin.out",
    "crash-reports",
    "logs",
];

/// What the copy gets of `path` (inside the game directory): of the jars
/// only `mods`, of the worlds only `world`. `jars` are all jars of the
/// search.
fn rule(path: &Path, jars: &BTreeSet<&str>, mods: &BTreeSet<String>, world: Option<&str>) -> Rule {
    let mut parts = path.components().filter_map(|c| match c {
        Component::Normal(name) => Some(name.to_string_lossy()),
        _ => None,
    });
    let top = parts.next().unwrap_or_default();
    let second = parts.next();
    let third = parts.next();
    match (&*top, second.as_deref(), third) {
        (name, None, _) if OWN.contains(&name) => Rule::Ignore,
        (name, None, _) if LEFT_OUT.contains(&name) => Rule::LeaveOut,
        ("mods", Some(file), None) if jars.contains(file) => {
            if mods.contains(file) {
                Rule::Copy
            } else {
                Rule::LeaveOut
            }
        }
        ("mods", Some(file), None) if jar_of_off_name(file).is_some() => Rule::LeaveOut,
        ("saves", Some(folder), None) if world != Some(folder) => Rule::LeaveOut,
        // Held by a game that has the world open.
        ("saves", Some(_), Some(file)) if file == "session.lock" => Rule::LeaveOut,
        // The copy is not the folder of the profile.
        (NOTES_DIR, Some(_), None) if path == Path::new(PROFILE_ID_FILE) => Rule::LeaveOut,
        (NOTES_DIR, Some(ferrite_sandbox::PRIVATE_DIR | "mod-cache"), None) => Rule::Ignore,
        _ => Rule::Copy,
    }
}

/// The jars of `dir` that the loaders load, with size and time.
fn list_jars(dir: &Path) -> Result<Vec<SearchedJar>, LauncherError> {
    let error = |source| LauncherError::ModsFolder {
        path: dir.to_owned(),
        source,
    };
    let entries = match fs::read_dir(dir) {
        Ok(entries) => entries,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(e) => return Err(error(e)),
    };
    let mut out = Vec::new();
    for entry in entries {
        let entry = entry.map_err(error)?;
        // The scan reads only names that are Unicode; so does the search.
        let Ok(file) = entry.file_name().into_string() else {
            continue;
        };
        let meta = fs::metadata(entry.path()).map_err(error)?;
        if !is_mod_file_name(&file) || !meta.is_file() {
            continue;
        }
        let modified = meta
            .modified()
            .ok()
            .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
            .map_or(0, |d| u64::try_from(d.as_nanos()).unwrap_or(u64::MAX));
        out.push(SearchedJar {
            file,
            name: None,
            version: None,
            size: meta.len(),
            modified,
        });
    }
    out.sort_by(|a, b| a.file.cmp(&b.file));
    Ok(out)
}

/// How `now` differs from `then`.
fn change(then: &[SearchedJar], now: &[SearchedJar]) -> Option<ModsChange> {
    let find = |list: &[SearchedJar], file: &str| -> Option<(u64, u64)> {
        list.iter()
            .find(|j| j.file == file)
            .map(|j| (j.size, j.modified))
    };
    let mut out = ModsChange::default();
    for j in now {
        match find(then, &j.file) {
            None => out.added.push(j.file.clone()),
            Some(before) if before != (j.size, j.modified) => out.replaced.push(j.file.clone()),
            Some(_) => {}
        }
    }
    for j in then {
        if find(now, &j.file).is_none() {
            out.removed.push(j.file.clone());
        }
    }
    (out != ModsChange::default()).then_some(out)
}

/// The jar that `name` means: a file name, the id of a mod, or the id of
/// one that a jar bundles.
fn find_jar(name: &str, jars: &[SearchedJar], index: &ModIndex) -> Result<String, CulpritError> {
    let name = name.trim();
    let has = |f: &dyn Fn(&ferrite_mods::scan::ScannedJar) -> bool| {
        index
            .jars()
            .iter()
            .find(|j| f(&j.jar))
            .map(|j| j.file.clone())
    };
    jars.iter()
        .find(|j| j.file.eq_ignore_ascii_case(name))
        .map(|j| j.file.clone())
        .or_else(|| has(&|j| j.own_ids().any(|i| i == name)))
        .or_else(|| has(&|j| j.ids().any(|i| i == name)))
        .ok_or_else(|| CulpritError::UnknownMod(name.to_owned()))
}

impl Launcher {
    fn scan_mods(&self, profile: &Profile, loader: ModLoader) -> Result<Scanned, LauncherError> {
        let dir = self.game_dir_of(profile)?.join("mods");
        let (index, unreadable) =
            scan_dir(&dir, loader).map_err(|source| LauncherError::ModsFolder {
                path: dir.clone(),
                source,
            })?;
        Ok(Scanned {
            jars: list_jars(&dir)?,
            index,
            unreadable: unreadable.into_iter().map(|(file, _)| file).collect(),
        })
    }

    /// The search of `profile`, if there is one.
    pub fn culprit_search(&self, id: &str) -> Result<Option<CulpritSearch>, LauncherError> {
        let path = self.layout().culprit_file(id);
        let damaged = |message: String| CulpritError::Damaged {
            path: path.clone(),
            message,
        };
        let bytes = match fs::read(&path) {
            Ok(bytes) => bytes,
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
            Err(e) => return Err(damaged(e.to_string()).into()),
        };
        let search: CulpritSearch =
            serde_json::from_slice(&bytes).map_err(|e| damaged(e.to_string()))?;
        if search.schema != SCHEMA {
            return Err(damaged(format!("its version is {}", search.schema)).into());
        }
        Ok(Some(search))
    }

    /// Begin a search in `profile`, in place of an earlier one. Starts
    /// nothing yet. Fails for a profile without a loader or mods.
    pub fn new_culprit_search(
        &self,
        profile: &Profile,
        options: &CulpritOptions,
    ) -> Result<CulpritSearch, LauncherError> {
        let loader = self.mod_target(profile)?.loader;
        if let Some(world) = &options.world {
            ferrite_worlds::check_folder(&self.game_dir_of(profile)?, world)?;
        }
        let Scanned {
            mut jars, index, ..
        } = self.scan_mods(profile, loader)?;
        if jars.is_empty() {
            return Err(CulpritError::NoMods(profile.name.clone()).into());
        }
        for j in &mut jars {
            if let Some(m) = index.get(&j.file).and_then(|s| s.mods.first()) {
                j.name = m.name.clone().or_else(|| Some(m.id.clone()));
                j.version = m.version.clone();
            }
        }
        let find = |name: &String| find_jar(name, &jars, &index);
        let mut rules = Rules {
            keep: options.keep.iter().map(find).collect::<Result<_, _>>()?,
            needs: BTreeMap::new(),
        };
        for (one, needed) in &options.needs {
            let needed: Vec<String> = needed.iter().map(find).collect::<Result<_, _>>()?;
            rules.needs.entry(find(one)?).or_default().extend(needed);
        }
        let search = CulpritSearch {
            schema: SCHEMA,
            problem: options.problem,
            world: options.world.clone(),
            started: ferrite_profile::store::now_unix(),
            rules,
            jars,
            starts: Vec::new(),
            verdict: None,
        };
        self.save_culprit_search(&profile.id, &search)?;
        Ok(search)
    }

    /// Write `search`, in one step, so that a launcher that stops midway
    /// leaves the one before.
    pub fn save_culprit_search(
        &self,
        id: &str,
        search: &CulpritSearch,
    ) -> Result<(), LauncherError> {
        let path = self.layout().culprit_file(id);
        let bytes = serde_json::to_vec_pretty(search).expect("serializable");
        let write = || {
            fs::create_dir_all(self.layout().culprit_dir(id))?;
            let tmp = path.with_extension("json.tmp");
            fs::write(&tmp, bytes)?;
            fs::rename(&tmp, &path)
        };
        write().map_err(|source| CulpritError::Write { path, source }.into())
    }

    /// The mods of `search`, ready to ask what to try next. Fails with
    /// [`CulpritError::ModsChanged`] when the `mods` folder is not the one
    /// it began with.
    pub fn culprit_suspects(
        &self,
        profile: &Profile,
        search: &CulpritSearch,
    ) -> Result<Suspects, LauncherError> {
        let env = self.expected_mod_environment(profile)?;
        let scanned = self.scan_mods(profile, env.loader)?;
        if let Some(change) = change(&search.jars, &scanned.jars) {
            return Err(CulpritError::ModsChanged(change).into());
        }
        Ok(Suspects::new(
            &scanned.index,
            &scanned.unreadable,
            &env,
            &profile.overrides(),
            &search.rules,
        ))
    }

    /// A launcher that starts `prepared` in the search's copy of the game
    /// directory of `profile`: with the settings of this one, but no git
    /// history. It opens the world of the search when the game can.
    pub fn for_culprit(
        &self,
        profile: &Profile,
        search: &CulpritSearch,
        prepared: &Prepared,
    ) -> Launcher {
        let version = &prepared.installed.version;
        let mut config: LauncherConfig = self.config().clone();
        config.game_dir = Some(self.layout().culprit_game_dir(&profile.id));
        config.history = None;
        config.quick_play = search
            .world
            .clone()
            .filter(|_| ferrite_launch_args::opens_worlds(version))
            .map(QuickPlay::Singleplayer);
        // Fabric shows errors in a window of its own and waits for it to
        // be closed, unless Java has no screen. Minecraft itself sets this
        // too, a moment later.
        let fabric = ferrite_loaders::installed_loader(version)
            .is_some_and(|l| l.kind == LoaderKind::Fabric);
        if fabric && search.problem == CulpritProblem::StartCrash {
            config
                .extra_jvm_args
                .insert(0, "-Djava.awt.headless=true".to_owned());
        }
        Launcher {
            client: self.client.clone(),
            relay_client: self.relay_client.clone(),
            layout: self.layout.clone(),
            env: self.env.clone(),
            pending_push: Default::default(),
            tokens: self.tokens.clone(),
            config,
        }
    }

    /// Bring the copy of `profile`'s game directory back to what the
    /// profile has, with only `mods` in its `mods` folder. Fails with
    /// [`CulpritError::ModsChanged`] like [`Launcher::culprit_suspects`].
    pub fn set_up_culprit_start(
        &self,
        profile: &Profile,
        search: &CulpritSearch,
        mods: &BTreeSet<String>,
        cancel: &CancelToken,
        on_copied: &dyn Fn(Copied),
    ) -> Result<(), LauncherError> {
        let game_dir = self.game_dir_of(profile)?;
        if let Some(change) = change(&search.jars, &list_jars(&game_dir.join("mods"))?) {
            return Err(CulpritError::ModsChanged(change).into());
        }
        let jars: BTreeSet<&str> = search.jars.iter().map(|j| j.file.as_str()).collect();
        mirror::mirror(
            &game_dir,
            &self.layout().culprit_game_dir(&profile.id),
            &|path| rule(path, &jars, mods, search.world.as_deref()),
            &|| cancel.is_cancelled(),
            on_copied,
        )?;
        Ok(())
    }

    /// Delete the copy of the game directory, and keep what was found.
    pub fn delete_culprit_copy(&self, id: &str) -> Result<(), LauncherError> {
        remove_dir(self.layout().culprit_game_dir(id))
    }

    /// Forget the search of the profile `id`, with its copy.
    pub fn delete_culprit_search(&self, id: &str) -> Result<(), LauncherError> {
        remove_dir(self.layout().culprit_dir(id))
    }
}

struct Scanned {
    jars: Vec<SearchedJar>,
    index: ModIndex,
    unreadable: Vec<String>,
}

fn remove_dir(path: PathBuf) -> Result<(), LauncherError> {
    match fs::remove_dir_all(&path) {
        Err(source) if source.kind() != io::ErrorKind::NotFound => {
            Err(CulpritError::Write { path, source }.into())
        }
        _ => Ok(()),
    }
}

#[cfg(test)]
mod tests;
