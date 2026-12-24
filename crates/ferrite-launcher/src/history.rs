//! Git histories of a profile's game directory and of its server.
//!
//! When a profile has [`GitSetting`] set, its whole game directory (mods,
//! config, saves, options, resource packs and so on, minus what its
//! `.gitignore` leaves out) is committed right before the game starts and
//! again after it exits, each time only when something changed. A copy
//! of the profile's settings is written into the game directory as
//! [`PROFILE_SNAPSHOT_FILE`] before each commit, so the history holds the
//! settings as well as the files.
//!
//! The profile's server has a history of its own, in another repository
//! with its own remote, set by the `git` of its [`ServerSetting`]: the
//! server directory (world, settings, player lists, mods, minus what
//! [`SERVER_GITIGNORE`] leaves out) is committed right before the server
//! starts and after it stops, with a copy of the server setting as
//! [`SETTING_SNAPSHOT_FILE`]. [`HistoryKind`] says which history a call is
//! about.
//!
//! The git directories are `<root>/repos/<id>.git` and
//! `<root>/repos/servers/<id>.git`, outside the game and server
//! directories and outside every sandbox, so the game cannot change their
//! hooks or settings.
//!
//! Git problems never stop a launch: a commit or push that fails is
//! reported as a [`LaunchEvent::Warning`] and the game starts (or the
//! launcher finishes) anyway. The push before a launch runs in the
//! background while the game plays; [`Launcher::after_exit`] waits for
//! it, commits, and pushes again. The server does the same through
//! [`Launcher::server_history_before_start`] and
//! [`Launcher::server_history_after_exit`].
//!
//! [`ServerSetting`]: ferrite_profile::ServerSetting

use std::error::Error;
use std::thread::JoinHandle;

use ferrite_git::{CommitInfo, GitError, Repo};
use ferrite_profile::{GitSetting, Profile};
pub use ferrite_server::{SERVER_GITIGNORE, SETTING_SNAPSHOT_FILE};

use crate::{LaunchEvent, Launcher, LauncherError};

/// File in the game directory that holds the profile's settings, written
/// before each commit. Ferrite only writes it; it never reads it back.
pub const PROFILE_SNAPSHOT_FILE: &str = ".ferrite/profile.json";

/// Which of a profile's two histories.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum HistoryKind {
    /// The game directory (the client).
    Game,
    /// The server directory, in a repository of its own.
    Server,
}

impl HistoryKind {
    /// The profile's setting for this history; `None` when it is off
    /// (or, for [`HistoryKind::Server`], when the profile has no server).
    pub fn setting(self, profile: &Profile) -> Option<&GitSetting> {
        match self {
            Self::Game => profile.git.as_ref(),
            Self::Server => profile.server.as_ref().and_then(|s| s.git.as_ref()),
        }
    }

    /// The prefix of the warnings this history gives.
    fn warning_prefix(self) -> &'static str {
        match self {
            Self::Game => "git history",
            Self::Server => "server git history",
        }
    }
}

/// What happened to the history of the profile being launched (or of
/// its server being started).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HistoryEvent {
    /// A commit was made.
    Committed(CommitInfo),
    /// Nothing changed since the last commit.
    Unchanged,
    /// The commits were pushed to this remote.
    Pushed(String),
}

/// What [`Launcher::enable_history_of`] did.
#[derive(Debug)]
pub struct HistoryStart {
    /// The profile as saved, with its git setting.
    pub profile: Profile,
    /// Whether the repository was created now (it is reused when the
    /// history was on before).
    pub created: bool,
    /// The first commit, unless nothing changed since the last one.
    pub commit: Option<CommitInfo>,
}

/// A push running in the background.
pub(crate) type PushHandle = JoinHandle<Result<(), GitError>>;

/// The push [`Launcher::server_history_before_start`] started, if any;
/// give it to [`Launcher::server_history_after_exit`].
#[derive(Debug, Default)]
#[must_use]
pub struct PendingPush(Option<PushHandle>);

impl Launcher {
    /// The git repository of `profile`'s game directory (which may not
    /// exist yet).
    pub fn profile_repo(&self, profile: &Profile) -> Repo {
        Repo::new(
            self.config.git.clone(),
            self.layout.profile_repo(&profile.id),
            self.game_dir_of(profile)
                .unwrap_or_else(|_| profile.game_dir_path(&self.layout)),
        )
    }

    /// The git repository of `profile`'s server directory (which may not
    /// exist yet), apart from the profile's.
    pub fn server_repo(&self, profile: &Profile) -> Repo {
        Repo::new(
            self.config.git.clone(),
            self.layout.server_repo(&profile.id),
            self.layout.server_dir(&profile.id),
        )
        .with_gitignore(SERVER_GITIGNORE)
    }

    /// The repository of the history `kind` of `profile`.
    pub fn history_repo(&self, profile: &Profile, kind: HistoryKind) -> Repo {
        match kind {
            HistoryKind::Game => self.profile_repo(profile),
            HistoryKind::Server => self.server_repo(profile),
        }
    }

    /// [`Launcher::enable_history_of`] for the game directory.
    pub fn enable_history(
        &self,
        key: &str,
        setting: GitSetting,
        remote_url: Option<&str>,
    ) -> Result<HistoryStart, LauncherError> {
        self.enable_history_of(key, HistoryKind::Game, setting, remote_url)
    }

    /// Turn the history `kind` of the profile `key` on (or change its
    /// settings): create the repository if needed, point
    /// `setting.remote` at `remote_url` when one is given, save the
    /// profile and commit what the directory holds now. Pushing needs a
    /// URL for the remote, given now or before. The server's history
    /// needs the profile to have a server.
    pub fn enable_history_of(
        &self,
        key: &str,
        kind: HistoryKind,
        setting: GitSetting,
        remote_url: Option<&str>,
    ) -> Result<HistoryStart, LauncherError> {
        let store = self.profiles();
        let mut profile = store.find(key)?;
        set_setting(&mut profile, kind, Some(setting.clone()))?;
        profile
            .validate()
            .map_err(ferrite_profile::store::ProfilesError::from)?;
        let repo = self.history_repo(&profile, kind);
        let has_remote =
            remote_url.is_some() || (repo.exists() && repo.remote_url(&setting.remote)?.is_some());
        if setting.push && !has_remote {
            return Err(LauncherError::NoGitRemote(setting.remote));
        }
        self.prepare_work_tree(&profile, kind)?;
        let created = repo.init()?;
        if let Some(url) = remote_url {
            repo.set_remote(&setting.remote, url)?;
        }
        store.save(&profile)?;
        let message = match kind {
            HistoryKind::Game => format!("Start history of {}", profile.name),
            HistoryKind::Server => format!("Start history of the server of {}", profile.name),
        };
        let commit = self.commit_history_of(&profile, kind, &message)?;
        Ok(HistoryStart {
            profile,
            created,
            commit,
        })
    }

    /// [`Launcher::disable_history_of`] for the game directory.
    pub fn disable_history(&self, key: &str) -> Result<Profile, LauncherError> {
        self.disable_history_of(key, HistoryKind::Game)
    }

    /// Turn the history `kind` of the profile `key` off. The repository
    /// is kept, so turning it on again continues the same history.
    pub fn disable_history_of(
        &self,
        key: &str,
        kind: HistoryKind,
    ) -> Result<Profile, LauncherError> {
        let store = self.profiles();
        let mut profile = store.find(key)?;
        if kind.setting(&profile).is_none() {
            return Ok(profile);
        }
        set_setting(&mut profile, kind, None)?;
        store.save(&profile)?;
        Ok(profile)
    }

    /// [`Launcher::commit_history_of`] for the game directory.
    pub fn commit_history(
        &self,
        profile: &Profile,
        message: &str,
    ) -> Result<Option<CommitInfo>, LauncherError> {
        self.commit_history_of(profile, HistoryKind::Game, message)
    }

    /// Write the settings snapshot into the directory of the history
    /// `kind` and commit the directory if anything changed. Creates the
    /// repository when the history is on but has no repository yet (for
    /// example after the profile file was edited by hand).
    pub fn commit_history_of(
        &self,
        profile: &Profile,
        kind: HistoryKind,
        message: &str,
    ) -> Result<Option<CommitInfo>, LauncherError> {
        let repo = self.history_repo(profile, kind);
        if !repo.exists() && kind.setting(profile).is_none() {
            return Err(GitError::NoRepository(repo.git_dir().to_path_buf()).into());
        }
        self.prepare_work_tree(profile, kind)?;
        if !repo.exists() {
            repo.init()?;
        }
        match kind {
            HistoryKind::Game => write_snapshot(
                &repo,
                PROFILE_SNAPSHOT_FILE,
                serde_json::to_vec_pretty(&profile.history_snapshot()),
            )?,
            HistoryKind::Server => {
                if let Some(server) = &profile.server {
                    write_snapshot(
                        &repo,
                        SETTING_SNAPSHOT_FILE,
                        serde_json::to_vec_pretty(server),
                    )?
                }
            }
        }
        Ok(repo.commit_all(message)?)
    }

    /// [`Launcher::push_history_of`] for the game directory.
    pub fn push_history(&self, profile: &Profile) -> Result<String, LauncherError> {
        self.push_history_of(profile, HistoryKind::Game)
    }

    /// Push the history `kind` to its remote. Returns the remote's name.
    pub fn push_history_of(
        &self,
        profile: &Profile,
        kind: HistoryKind,
    ) -> Result<String, LauncherError> {
        let remote = kind.setting(profile).cloned().unwrap_or_default().remote;
        self.history_repo(profile, kind).push(&remote)?;
        Ok(remote)
    }

    /// The server directory refuses to be a symbolic link; the game
    /// directory only has to be known.
    fn prepare_work_tree(&self, profile: &Profile, kind: HistoryKind) -> Result<(), LauncherError> {
        match kind {
            HistoryKind::Game => {
                self.game_dir_of(profile)?;
            }
            HistoryKind::Server => {
                self.server_dir(profile).create()?;
            }
        }
        Ok(())
    }

    /// Commit before the game starts, and start pushing in the
    /// background. Problems are warnings.
    pub(crate) fn history_before_launch(&self, on_event: &(dyn Fn(LaunchEvent) + Sync)) {
        let Some(profile) = &self.config.history else {
            return;
        };
        let message = format!(
            "Before launching {} ({}, {})",
            profile.name,
            profile.version,
            profile.loader_label()
        );
        let pending = self.history_before(profile, HistoryKind::Game, &message, on_event);
        *self.pending_push.lock().unwrap_or_else(|e| e.into_inner()) = pending;
    }

    /// Call once the game started by [`Launcher::launch`] has exited:
    /// waits for the push started before the launch, commits what the
    /// game changed and pushes, as the profile's git setting says. Does
    /// nothing for launches without a profile or without git history.
    /// Problems are reported as warnings.
    pub fn after_exit(&self, exit_code: Option<i32>, on_event: &(dyn Fn(LaunchEvent) + Sync)) {
        let Some(profile) = &self.config.history else {
            return;
        };
        let pending =
            std::mem::take(&mut *self.pending_push.lock().unwrap_or_else(|e| e.into_inner()));
        let message = format!("After {} exited ({})", profile.name, how(exit_code));
        self.history_after(profile, HistoryKind::Game, &message, pending, on_event);
    }

    /// Commit the server directory of `profile` before its server starts,
    /// and start pushing in the background, when the server's history is
    /// on. Problems are warnings. Give what it returns to
    /// [`Launcher::server_history_after_exit`].
    pub fn server_history_before_start(
        &self,
        profile: &Profile,
        on_event: &(dyn Fn(LaunchEvent) + Sync),
    ) -> PendingPush {
        let message = format!(
            "Before starting the server of {} ({}, {})",
            profile.name,
            profile.version,
            profile.loader_label()
        );
        self.history_before(profile, HistoryKind::Server, &message, on_event)
    }

    /// Call once the server of `profile` has exited: waits for the push
    /// started before it, commits what the server changed and pushes, as
    /// the server's git setting says. Problems are warnings.
    pub fn server_history_after_exit(
        &self,
        profile: &Profile,
        exit_code: Option<i32>,
        pending: PendingPush,
        on_event: &(dyn Fn(LaunchEvent) + Sync),
    ) {
        let message = format!(
            "After the server of {} stopped ({})",
            profile.name,
            how(exit_code)
        );
        self.history_after(profile, HistoryKind::Server, &message, pending, on_event);
    }

    fn history_before(
        &self,
        profile: &Profile,
        kind: HistoryKind,
        message: &str,
        on_event: &(dyn Fn(LaunchEvent) + Sync),
    ) -> PendingPush {
        let Some(setting) = kind.setting(profile) else {
            return PendingPush::default();
        };
        if !self.history_commit(profile, kind, message, on_event) || !setting.push {
            return PendingPush::default();
        }
        let repo = self.history_repo(profile, kind);
        let remote = setting.remote.clone();
        PendingPush(Some(std::thread::spawn(move || repo.push(&remote))))
    }

    fn history_after(
        &self,
        profile: &Profile,
        kind: HistoryKind,
        message: &str,
        pending: PendingPush,
        on_event: &(dyn Fn(LaunchEvent) + Sync),
    ) {
        let Some(setting) = kind.setting(profile) else {
            return;
        };
        // The push below sends everything the earlier one did, so only
        // its outcome is reported.
        if let Some(handle) = pending.0 {
            let _ = handle.join();
        }
        self.history_commit(profile, kind, message, on_event);
        if !setting.push {
            return;
        }
        match self.history_repo(profile, kind).push(&setting.remote) {
            Ok(()) => on_event(LaunchEvent::History(HistoryEvent::Pushed(
                setting.remote.clone(),
            ))),
            Err(e) => on_event(LaunchEvent::Warning(format!(
                "{}: could not push to {:?}: {}",
                kind.warning_prefix(),
                setting.remote,
                chain(&e)
            ))),
        }
    }

    /// Commit and report; `false` when the commit failed.
    fn history_commit(
        &self,
        profile: &Profile,
        kind: HistoryKind,
        message: &str,
        on_event: &(dyn Fn(LaunchEvent) + Sync),
    ) -> bool {
        match self.commit_history_of(profile, kind, message) {
            Ok(Some(c)) => {
                on_event(LaunchEvent::History(HistoryEvent::Committed(c)));
                true
            }
            Ok(None) => {
                on_event(LaunchEvent::History(HistoryEvent::Unchanged));
                true
            }
            Err(e) => {
                on_event(LaunchEvent::Warning(format!(
                    "{}: could not commit: {}",
                    kind.warning_prefix(),
                    chain(&e)
                )));
                false
            }
        }
    }
}

/// How a process ended, for a commit message.
fn how(exit_code: Option<i32>) -> String {
    match exit_code {
        Some(code) => format!("exit code {code}"),
        None => "stopped by a signal".to_owned(),
    }
}

/// Put `setting` on the history `kind` of `profile`.
fn set_setting(
    profile: &mut Profile,
    kind: HistoryKind,
    setting: Option<GitSetting>,
) -> Result<(), LauncherError> {
    match kind {
        HistoryKind::Game => profile.git = setting,
        HistoryKind::Server => {
            profile
                .server
                .as_mut()
                .ok_or_else(|| LauncherError::NoServer(profile.name.clone()))?
                .git = setting
        }
    }
    Ok(())
}

/// Write `json` (settings, which always serialize) as `file` in the work
/// tree of `repo`.
fn write_snapshot(
    repo: &Repo,
    file: &str,
    json: serde_json::Result<Vec<u8>>,
) -> Result<(), LauncherError> {
    let mut json = json.expect("settings always serialize");
    json.push(b'\n');
    let dir = repo.work_tree();
    if ferrite_notes::read(dir, file).ok().flatten().as_deref() == Some(&json[..]) {
        return Ok(());
    }
    ferrite_notes::write(dir, file, &json).map_err(|source| LauncherError::Snapshot {
        path: dir.join(file),
        source,
    })
}

/// An error with its causes, `a: b: c`.
pub(crate) fn chain(e: &dyn Error) -> String {
    let mut s = e.to_string();
    let mut source = e.source();
    while let Some(cause) = source {
        s.push_str(": ");
        s.push_str(&cause.to_string());
        source = cause.source();
    }
    s
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::path::Path;
    use std::sync::Mutex;

    use ferrite_git::Git;
    use ferrite_profile::{GameDir, ProfileEdit};

    use super::*;
    use crate::LauncherConfig;

    /// A launcher whose git reads no user configuration, or `None` when
    /// git is not installed.
    fn launcher(root: &Path) -> Option<Launcher> {
        let empty = root.join("empty-gitconfig");
        fs::create_dir_all(root).unwrap();
        fs::write(&empty, "").unwrap();
        let git = Git::default()
            .with_env("GIT_CONFIG_GLOBAL", &empty)
            .with_env("GIT_CONFIG_NOSYSTEM", "1");
        if git.version().is_err() {
            eprintln!("git is not installed; skipping");
            return None;
        }
        let mut config = LauncherConfig::new(root);
        config.git = git;
        Some(Launcher::new(config))
    }

    fn bare_remote(path: &Path) -> String {
        let st = ferrite_process::command::command("git")
            .args(["init", "--quiet", "--bare"])
            .arg(path)
            .status()
            .unwrap();
        assert!(st.success());
        path.to_str().unwrap().to_owned()
    }

    fn remote_head(url: &str) -> Option<String> {
        let out = ferrite_process::command::command("git")
            .arg(format!("--git-dir={url}"))
            .args(["rev-parse", "--verify", "--quiet", "refs/heads/main"])
            .output()
            .unwrap();
        out.status
            .success()
            .then(|| String::from_utf8(out.stdout).unwrap().trim().to_owned())
    }

    fn tracked(repo: &Repo) -> Vec<String> {
        let out = repo.command().arg("ls-files").output().unwrap();
        String::from_utf8(out.stdout)
            .unwrap()
            .lines()
            .map(str::to_owned)
            .collect()
    }

    #[test]
    fn the_home_of_a_sandboxed_game_is_in_no_history() {
        let dir = tempfile::tempdir().unwrap();
        let Some(launcher) = launcher(dir.path()) else {
            return;
        };
        let profile = launcher
            .profiles()
            .create("Modded", "1.21.1", &ProfileEdit::default())
            .unwrap();
        let game = launcher.game_dir_of(&profile).unwrap();
        // The user's own, or one from before the sandbox was there.
        fs::write(game.join(".gitignore"), "/logs/\n").unwrap();
        let home = ferrite_sandbox::PrivateDirs::new(&game).home;
        fs::create_dir_all(&home).unwrap();
        fs::write(home.join("token"), "secret").unwrap();
        launcher
            .enable_history("Modded", GitSetting::default(), None)
            .unwrap();
        let repo = launcher.profile_repo(&profile);
        let kept = [PROFILE_SNAPSHOT_FILE, ".ferrite/profile_id", ".gitignore"];
        assert_eq!(tracked(&repo), kept);

        // Neither is it in one that was turned on by an earlier version.
        fs::write(repo.git_dir().join("info/exclude"), "/mine").unwrap();
        fs::write(home.join("more"), "x").unwrap();
        fs::write(game.join("mine"), "x").unwrap();
        assert_eq!(repo.changes().unwrap(), [""; 0]);
        let head = repo.head().unwrap().unwrap().hash;
        assert_eq!(repo.way_back(&head).unwrap(), Default::default());
        assert_eq!(repo.commit_all("nothing").unwrap(), None);
    }

    #[test]
    fn enabling_commits_the_game_directory_and_the_settings() {
        let dir = tempfile::tempdir().unwrap();
        let Some(launcher) = launcher(dir.path()) else {
            return;
        };
        let profile = launcher
            .profiles()
            .create("Modded", "1.21.1", &ProfileEdit::default())
            .unwrap();
        let game = profile.game_dir_path(launcher.layout());
        fs::create_dir_all(game.join("mods")).unwrap();
        fs::write(game.join("mods/a.jar"), "jar").unwrap();
        fs::write(game.join("options.txt"), "fov:70").unwrap();
        launcher.record_played(&profile.id).unwrap();

        let start = launcher
            .enable_history("Modded", GitSetting::default(), None)
            .unwrap();
        assert!(start.created);
        let first = start.commit.expect("first commit");
        assert_eq!(first.subject, "Start history of Modded");
        assert_eq!(
            launcher.profiles().get(&profile.id).unwrap().git,
            Some(GitSetting::default())
        );

        let repo = launcher.profile_repo(&start.profile);
        assert_eq!(repo.git_dir(), dir.path().join("repos/modded.git"));
        assert!(!game.join(".git").exists());
        assert_eq!(
            tracked(&repo),
            [
                PROFILE_SNAPSHOT_FILE,
                ".ferrite/profile_id",
                ".gitignore",
                "mods/a.jar",
                "options.txt"
            ]
        );
        let snapshot: Profile =
            serde_json::from_slice(&fs::read(game.join(PROFILE_SNAPSHOT_FILE)).unwrap()).unwrap();
        assert_eq!(snapshot.id, "modded");
        assert_eq!(snapshot.last_played, None, "changes every launch");
        assert!(snapshot.git.is_some());

        // Enabling again reuses the repository; nothing changed.
        let again = launcher
            .enable_history("modded", GitSetting::default(), None)
            .unwrap();
        assert!(!again.created);
        assert_eq!(again.commit, None);

        // Turning it off keeps the history.
        assert_eq!(launcher.disable_history("modded").unwrap().git, None);
        assert!(repo.exists());
    }

    #[test]
    fn the_history_goes_on_after_the_folder_was_renamed() {
        let dir = tempfile::tempdir().unwrap();
        let Some(launcher) = launcher(dir.path()) else {
            return;
        };
        let profile = launcher
            .profiles()
            .create("Modded", "1.21.1", &ProfileEdit::default())
            .unwrap();
        let folder = |name: &str| launcher.layout().instance_dir(name);
        fs::write(folder("modded").join("options.txt"), "fov:70").unwrap();
        let start = launcher
            .enable_history("Modded", GitSetting::default(), None)
            .unwrap();

        // The profile as it was read before; a game may have run meanwhile.
        fs::rename(folder("modded"), folder("renamed")).unwrap();
        fs::write(folder("renamed").join("servers.dat"), "x").unwrap();
        launcher
            .commit_history(&start.profile, "After the rename")
            .unwrap()
            .expect("a commit with the new file only");
        let repo = launcher.profile_repo(&start.profile);
        assert_eq!(
            tracked(&repo),
            [
                PROFILE_SNAPSHOT_FILE,
                ".ferrite/profile_id",
                ".gitignore",
                "options.txt",
                "servers.dat"
            ]
        );
        assert!(!folder("modded").exists());

        // Without the folder, no commit says that everything was deleted.
        fs::remove_dir_all(folder("renamed")).unwrap();
        assert!(launcher.commit_history(&profile, "Gone").is_err());
        assert!(!folder("modded").exists() && !folder("renamed").exists());
    }

    fn git(mut command: std::process::Command, args: &[&str]) {
        let out = command.args(args).output().unwrap();
        assert!(out.status.success(), "{args:?}: {out:?}");
    }

    #[test]
    fn going_back_in_the_history_keeps_the_folder_with_its_profile() {
        let dir = tempfile::tempdir().unwrap();
        let Some(launcher) = launcher(dir.path()) else {
            return;
        };
        let store = launcher.profiles();
        let folder = |name: &str| launcher.layout().instance_dir(name);
        let id_of = |dir: &Path| fs::read_to_string(dir.join(".ferrite/profile_id")).unwrap();
        store
            .create("Modded", "1.21.1", &ProfileEdit::default())
            .unwrap();
        // A history from before folders had an id.
        fs::remove_dir_all(folder("modded").join(".ferrite")).unwrap();
        fs::write(folder("modded").join("options.txt"), "fov:70").unwrap();
        let repo = launcher.profile_repo(&store.read("modded").unwrap());
        fs::remove_dir_all(folder("modded").join(".ferrite")).unwrap();
        repo.init().unwrap();
        repo.commit_all("Before").unwrap().unwrap();
        let before = repo.head().unwrap().unwrap().hash;

        let start = launcher
            .enable_history("Modded", GitSetting::default(), None)
            .unwrap();
        let after = start.commit.unwrap().hash;
        assert!(tracked(&repo).contains(&".ferrite/profile_id".to_owned()));

        git(repo.command(), &["checkout", "--quiet", &before]);
        assert!(!folder("modded").join(".ferrite/profile_id").exists());
        let p = store.get("modded").unwrap();
        assert_eq!(p.game_dir_path(launcher.layout()), folder("modded"));
        assert_eq!(id_of(&folder("modded")), "modded\n", "written again");

        // And forward again, which finds the file there already.
        git(repo.command(), &["checkout", "--quiet", "--force", &after]);
        fs::rename(folder("modded"), folder("renamed")).unwrap();
        let p = store.get("modded").unwrap();
        assert_eq!(p.game_dir_path(launcher.layout()), folder("renamed"));
        assert_eq!(launcher.commit_history(&p, "Same").unwrap(), None);
    }

    #[test]
    fn a_clone_is_found_by_its_id_and_not_mixed_up_with_the_folder() {
        let dir = tempfile::tempdir().unwrap();
        let Some(launcher) = launcher(dir.path()) else {
            return;
        };
        let store = launcher.profiles();
        let folder = |name: &str| launcher.layout().instance_dir(name);
        let place = |id: &str| store.get(id).unwrap().game_dir_path(launcher.layout());
        store
            .create("Modded", "1.21.1", &ProfileEdit::default())
            .unwrap();
        fs::write(folder("modded").join("options.txt"), "fov:70").unwrap();
        launcher
            .enable_history("Modded", GitSetting::default(), None)
            .unwrap();
        let from = launcher.layout().profile_repo("modded");
        let clone = |to: &Path| {
            let mut command = ferrite_process::command::command("git");
            let out = command
                .args(["clone", "--quiet"])
                .args([&from, to])
                .output()
                .unwrap();
            assert!(out.status.success(), "{out:?}");
        };

        // Beside the folder itself it is a copy, also after a rename.
        clone(&folder("clone"));
        assert!(folder("clone").join(".ferrite/profile_id").is_file());
        assert_eq!(place("modded"), folder("modded"));
        fs::rename(folder("modded"), folder("renamed")).unwrap();
        assert_eq!(place("modded"), folder("renamed"));

        // In the place of the renamed folder, only the user can say.
        fs::rename(folder("clone"), folder("aside")).unwrap();
        fs::rename(folder("renamed"), folder("modded")).unwrap();
        assert_eq!(place("modded"), folder("modded"));
        fs::rename(folder("modded"), folder("renamed")).unwrap();
        fs::rename(folder("aside"), folder("modded")).unwrap();
        assert!(store.get("modded").is_err());

        // When it is all there is, it is the profile's.
        fs::rename(folder("modded"), folder("clone")).unwrap();
        fs::remove_dir_all(folder("renamed")).unwrap();
        assert_eq!(place("modded"), folder("clone"));
    }

    #[test]
    fn a_folder_that_several_profiles_chose_keeps_all_ids_through_its_history() {
        let dir = tempfile::tempdir().unwrap();
        let Some(launcher) = launcher(dir.path()) else {
            return;
        };
        let store = launcher.profiles();
        let games = dir.path().join("games");
        fs::create_dir_all(games.join("pack")).unwrap();
        let edit = ProfileEdit {
            game_dir: Some(GameDir::Custom {
                path: games.join("pack"),
            }),
            ..ProfileEdit::default()
        };
        store.create("A", "1.21.1", &edit).unwrap();
        let start = launcher
            .enable_history("A", GitSetting::default(), None)
            .unwrap();
        let only_a = start.commit.unwrap().hash;
        store.create("B", "1.21.1", &edit).unwrap();
        launcher
            .commit_history(&start.profile, "B uses it too")
            .unwrap()
            .expect("the id of B");

        // Back to when only A used it: B still does.
        let repo = launcher.profile_repo(&start.profile);
        git(repo.command(), &["checkout", "--quiet", &only_a]);
        store.list().unwrap();
        fs::rename(games.join("pack"), games.join("renamed")).unwrap();
        for id in ["a", "b"] {
            let p = store.get(id).unwrap();
            assert_eq!(p.game_dir_path(launcher.layout()), games.join("renamed"));
        }
        assert_eq!(
            fs::read_to_string(games.join("renamed/.ferrite/profile_id")).unwrap(),
            "a\nb\n"
        );
    }

    #[test]
    fn pushing_needs_a_remote_and_shared_directories_are_refused() {
        let dir = tempfile::tempdir().unwrap();
        let Some(launcher) = launcher(dir.path()) else {
            return;
        };
        let store = launcher.profiles();
        store
            .create("A", "1.21.1", &ProfileEdit::default())
            .unwrap();
        let push = GitSetting {
            push: true,
            ..GitSetting::default()
        };
        assert!(matches!(
            launcher.enable_history("A", push.clone(), None),
            Err(LauncherError::NoGitRemote(r)) if r == "origin"
        ));
        assert_eq!(store.get("a").unwrap().git, None, "not saved");
        assert!(!launcher.layout().profile_repo("a").exists(), "not created");

        let url = bare_remote(&dir.path().join("remote.git"));
        let start = launcher.enable_history("A", push, Some(&url)).unwrap();
        assert_eq!(start.profile.git.as_ref().map(|g| g.push), Some(true));
        assert_eq!(launcher.push_history(&start.profile).unwrap(), "origin");
        assert_eq!(remote_head(&url), Some(start.commit.unwrap().hash));

        store
            .create(
                "Shared",
                "1.21.1",
                &ProfileEdit {
                    game_dir: Some(GameDir::Shared),
                    ..Default::default()
                },
            )
            .unwrap();
        assert!(matches!(
            launcher.enable_history("Shared", GitSetting::default(), None),
            Err(LauncherError::Profiles(_))
        ));
        assert!(!launcher.layout().profile_repo("shared").exists());
    }

    #[test]
    fn commits_before_the_launch_and_after_the_exit() {
        let dir = tempfile::tempdir().unwrap();
        let Some(setup) = launcher(dir.path()) else {
            return;
        };
        setup
            .profiles()
            .create("Play", "1.21.1", &ProfileEdit::default())
            .unwrap();
        let url = bare_remote(&dir.path().join("remote.git"));
        let start = setup
            .enable_history(
                "Play",
                GitSetting {
                    push: true,
                    ..GitSetting::default()
                },
                Some(&url),
            )
            .unwrap();
        let profile = start.profile;
        let game = profile.game_dir_path(setup.layout());

        // Changes made between two sessions.
        fs::write(game.join("options.txt"), "fov:90").unwrap();

        let mut config = setup.config().clone();
        config.apply_profile(&profile);
        let launcher = Launcher::new(config);
        let events = Mutex::new(Vec::new());
        let on_event = |e: LaunchEvent| events.lock().unwrap().push(e);

        launcher.history_before_launch(&on_event);
        let before = match events.lock().unwrap().as_slice() {
            [LaunchEvent::History(HistoryEvent::Committed(c))] => c.clone(),
            other => panic!("{other:?}"),
        };
        assert_eq!(before.subject, "Before launching Play (1.21.1, Vanilla)");

        // The game writes a save and a log.
        fs::create_dir_all(game.join("saves/World")).unwrap();
        fs::write(game.join("saves/World/level.dat"), "lvl").unwrap();
        fs::create_dir_all(game.join("logs")).unwrap();
        fs::write(game.join("logs/latest.log"), "log").unwrap();

        events.lock().unwrap().clear();
        launcher.after_exit(Some(0), &on_event);
        let after = match events.lock().unwrap().as_slice() {
            [
                LaunchEvent::History(HistoryEvent::Committed(c)),
                LaunchEvent::History(HistoryEvent::Pushed(remote)),
            ] if remote == "origin" => c.clone(),
            other => panic!("{other:?}"),
        };
        assert_eq!(after.subject, "After Play exited (exit code 0)");
        assert_eq!(remote_head(&url), Some(after.hash.clone()));
        let repo = launcher.profile_repo(&profile);
        assert_eq!(repo.commit_count().unwrap(), 3);
        assert!(tracked(&repo).contains(&"saves/World/level.dat".to_owned()));
        assert!(!tracked(&repo).iter().any(|f| f.starts_with("logs/")));

        // A session that changes nothing adds no commit.
        events.lock().unwrap().clear();
        launcher.history_before_launch(&on_event);
        launcher.after_exit(None, &on_event);
        assert_eq!(
            events.lock().unwrap().as_slice(),
            [
                LaunchEvent::History(HistoryEvent::Unchanged),
                LaunchEvent::History(HistoryEvent::Unchanged),
                LaunchEvent::History(HistoryEvent::Pushed("origin".into())),
            ]
        );
        assert_eq!(repo.commit_count().unwrap(), 3);
    }

    #[test]
    fn git_problems_are_warnings() {
        let dir = tempfile::tempdir().unwrap();
        let mut config = LauncherConfig::new(dir.path());
        config.git = Git::new(dir.path().join("no-such-git"));
        let mut profile = Profile::new("p", "P", "1.21.1");
        profile.git = Some(GitSetting {
            push: true,
            ..GitSetting::default()
        });
        config.apply_profile(&profile);
        let launcher = Launcher::new(config);
        let events = Mutex::new(Vec::new());
        let on_event = |e: LaunchEvent| events.lock().unwrap().push(e);
        launcher.history_before_launch(&on_event);
        launcher.after_exit(Some(1), &on_event);
        let events = events.into_inner().unwrap();
        match events.as_slice() {
            [
                LaunchEvent::Warning(before),
                LaunchEvent::Warning(after),
                LaunchEvent::Warning(push),
            ] => {
                assert!(before.contains("git is not installed"), "{before}");
                assert!(after.contains("git is not installed"), "{after}");
                assert!(push.contains("could not push"), "{push}");
            }
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn launches_without_history_touch_nothing() {
        let dir = tempfile::tempdir().unwrap();
        let mut config = LauncherConfig::new(dir.path());
        config.apply_profile(&Profile::new("p", "P", "1.21.1"));
        assert!(config.history.is_none());
        let launcher = Launcher::new(config);
        let events = Mutex::new(Vec::new());
        let on_event = |e: LaunchEvent| events.lock().unwrap().push(e);
        launcher.history_before_launch(&on_event);
        launcher.after_exit(Some(0), &on_event);
        assert!(events.into_inner().unwrap().is_empty());
        assert!(!dir.path().join("repos").exists());
    }

    /// A profile with a server, saved.
    fn with_server(launcher: &Launcher, name: &str) -> Profile {
        let store = launcher.profiles();
        let mut p = store
            .create(name, "1.21.1", &ProfileEdit::default())
            .unwrap();
        p.server = Some(ferrite_profile::ServerSetting::default());
        store.save(&p).unwrap();
        p
    }

    #[test]
    fn the_server_has_a_history_of_its_own() {
        let dir = tempfile::tempdir().unwrap();
        let Some(launcher) = launcher(dir.path()) else {
            return;
        };
        let plain = launcher
            .profiles()
            .create("Plain", "1.21.1", &ProfileEdit::default())
            .unwrap();
        assert!(matches!(
            launcher.enable_history_of("Plain", HistoryKind::Server, GitSetting::default(), None),
            Err(LauncherError::NoServer(_))
        ));
        assert!(!launcher.server_repo(&plain).exists());

        let profile = with_server(&launcher, "Survival");
        let server = launcher.layout().server_dir(&profile.id);
        fs::create_dir_all(server.join("world")).unwrap();
        fs::create_dir_all(server.join("mods")).unwrap();
        fs::create_dir_all(server.join("logs")).unwrap();
        fs::create_dir_all(server.join("libraries/a")).unwrap();
        fs::write(server.join("world/level.dat"), "lvl").unwrap();
        fs::write(server.join("world/session.lock"), "lock").unwrap();
        fs::write(server.join("mods/a.jar"), "jar").unwrap();
        fs::write(server.join("server.properties"), "server-port=25565\n").unwrap();
        fs::create_dir_all(server.join(".ferrite")).unwrap();
        fs::write(server.join(".ferrite/server.json"), "{}").unwrap();
        fs::write(server.join("server.jar"), "jar").unwrap();
        fs::write(server.join("libraries/a/b.jar"), "jar").unwrap();
        fs::write(server.join("logs/latest.log"), "log").unwrap();

        let server_url = bare_remote(&dir.path().join("server-remote.git"));
        let start = launcher
            .enable_history_of(
                "Survival",
                HistoryKind::Server,
                GitSetting {
                    push: true,
                    remote: "backup".into(),
                },
                Some(&server_url),
            )
            .unwrap();
        assert!(start.created);
        assert_eq!(
            start.commit.as_ref().map(|c| c.subject.as_str()),
            Some("Start history of the server of Survival")
        );
        let saved = launcher.profiles().get(&profile.id).unwrap();
        assert_eq!(saved.git, None, "the game's history stays off");
        assert_eq!(
            HistoryKind::Server
                .setting(&saved)
                .map(|g| g.remote.as_str()),
            Some("backup")
        );

        let repo = launcher.server_repo(&saved);
        assert_eq!(
            repo.git_dir(),
            dir.path().join("repos/servers/survival.git")
        );
        assert!(!launcher.profile_repo(&saved).exists());
        assert!(!server.join(".git").exists());
        assert_eq!(
            fs::read_to_string(server.join(".gitignore")).unwrap(),
            SERVER_GITIGNORE
        );
        assert_eq!(
            tracked(&repo),
            [
                SETTING_SNAPSHOT_FILE,
                ".ferrite/server.json",
                ".gitignore",
                "mods/a.jar",
                "server.properties",
                "world/level.dat",
            ]
        );
        let snapshot: ferrite_profile::ServerSetting =
            serde_json::from_slice(&fs::read(server.join(SETTING_SNAPSHOT_FILE)).unwrap()).unwrap();
        assert_eq!(Some(&snapshot), saved.server.as_ref());

        // The game's history is another repository with another remote.
        let game_url = bare_remote(&dir.path().join("game-remote.git"));
        let game = launcher
            .enable_history(
                "Survival",
                GitSetting {
                    push: true,
                    ..GitSetting::default()
                },
                Some(&game_url),
            )
            .unwrap();
        assert_eq!(
            HistoryKind::Server
                .setting(&game.profile)
                .map(|g| g.remote.as_str()),
            Some("backup"),
            "the server's setting is kept"
        );
        let game_repo = launcher.profile_repo(&game.profile);
        assert_ne!(game_repo.git_dir(), repo.git_dir());
        assert_eq!(
            game_repo.remote_url("origin").unwrap(),
            Some(game_url.clone())
        );
        assert_eq!(repo.remote_url("origin").unwrap(), None);
        assert_eq!(repo.remote_url("backup").unwrap(), Some(server_url.clone()));
        assert!(!tracked(&game_repo).iter().any(|f| f.starts_with("world/")));

        assert_eq!(
            launcher
                .push_history_of(&game.profile, HistoryKind::Server)
                .unwrap(),
            "backup"
        );
        assert_eq!(remote_head(&server_url), Some(start.commit.unwrap().hash));
        assert_eq!(remote_head(&game_url), None, "pushed only the server");

        // Off keeps the repository; the game's history stays on.
        let off = launcher
            .disable_history_of("survival", HistoryKind::Server)
            .unwrap();
        assert_eq!(HistoryKind::Server.setting(&off), None);
        assert!(off.server.is_some());
        assert!(off.git.is_some());
        assert!(repo.exists());
        assert!(matches!(
            launcher.commit_history_of(&plain, HistoryKind::Server, "x"),
            Err(LauncherError::Git(GitError::NoRepository(_)))
        ));
    }

    #[test]
    fn the_server_commits_before_it_starts_and_after_it_stops() {
        let dir = tempfile::tempdir().unwrap();
        let Some(launcher) = launcher(dir.path()) else {
            return;
        };
        with_server(&launcher, "Srv");
        let url = bare_remote(&dir.path().join("remote.git"));
        let profile = launcher
            .enable_history_of(
                "Srv",
                HistoryKind::Server,
                GitSetting {
                    push: true,
                    ..GitSetting::default()
                },
                Some(&url),
            )
            .unwrap()
            .profile;
        let server = launcher.layout().server_dir(&profile.id);
        fs::write(server.join("server.properties"), "motd=Hi\n").unwrap();

        let events = Mutex::new(Vec::new());
        let on_event = |e: LaunchEvent| events.lock().unwrap().push(e);
        let pending = launcher.server_history_before_start(&profile, &on_event);
        let before = match events.lock().unwrap().as_slice() {
            [LaunchEvent::History(HistoryEvent::Committed(c))] => c.clone(),
            other => panic!("{other:?}"),
        };
        assert_eq!(
            before.subject,
            "Before starting the server of Srv (1.21.1, Vanilla)"
        );

        fs::create_dir_all(server.join("world")).unwrap();
        fs::write(server.join("world/level.dat"), "lvl").unwrap();
        fs::write(server.join("ops.json"), "[]").unwrap();
        events.lock().unwrap().clear();
        launcher.server_history_after_exit(&profile, Some(0), pending, &on_event);
        let after = match events.lock().unwrap().as_slice() {
            [
                LaunchEvent::History(HistoryEvent::Committed(c)),
                LaunchEvent::History(HistoryEvent::Pushed(remote)),
            ] if remote == "origin" => c.clone(),
            other => panic!("{other:?}"),
        };
        assert_eq!(
            after.subject,
            "After the server of Srv stopped (exit code 0)"
        );
        assert_eq!(remote_head(&url), Some(after.hash));
        let repo = launcher.server_repo(&profile);
        assert_eq!(repo.commit_count().unwrap(), 3);
        assert!(tracked(&repo).contains(&"ops.json".to_owned()));
        assert!(!launcher.profile_repo(&profile).exists());

        // The game's launch does not touch the server's history.
        let mut config = launcher.config().clone();
        config.apply_profile(&profile);
        assert!(config.history.is_none());

        // Without the server's history, nothing happens.
        let off = launcher
            .disable_history_of("srv", HistoryKind::Server)
            .unwrap();
        events.lock().unwrap().clear();
        let pending = launcher.server_history_before_start(&off, &on_event);
        launcher.server_history_after_exit(&off, None, pending, &on_event);
        assert!(events.lock().unwrap().is_empty());
        assert_eq!(repo.commit_count().unwrap(), 3);
    }

    #[cfg(unix)]
    #[test]
    fn a_linked_server_directory_is_refused() {
        let dir = tempfile::tempdir().unwrap();
        let Some(launcher) = launcher(dir.path()) else {
            return;
        };
        let profile = with_server(&launcher, "Linked");
        let elsewhere = dir.path().join("elsewhere");
        fs::create_dir_all(&elsewhere).unwrap();
        fs::create_dir_all(launcher.layout().servers_dir()).unwrap();
        std::os::unix::fs::symlink(&elsewhere, launcher.layout().server_dir(&profile.id)).unwrap();
        assert!(matches!(
            launcher.enable_history_of("Linked", HistoryKind::Server, GitSetting::default(), None),
            Err(LauncherError::Server(_))
        ));
        assert!(!launcher.server_repo(&profile).exists());
        assert!(!elsewhere.join(".gitignore").exists());
    }
}
