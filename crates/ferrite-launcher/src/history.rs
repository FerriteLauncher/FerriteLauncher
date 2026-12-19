//! Git history of a profile's game directory.
//!
//! When a profile has [`GitSetting`] set, its whole game directory (mods,
//! config, saves, options, resource packs and so on, minus what its
//! `.gitignore` leaves out) is committed right before the game starts and
//! again after it exits, each time only when something changed. A copy
//! of the profile's settings is written into the game directory as
//! [`PROFILE_SNAPSHOT_FILE`] before each commit, so the history holds the
//! settings as well as the files.
//!
//! The git directory is `<root>/repos/<id>.git`, outside the game
//! directory and outside every sandbox, so the game cannot change its
//! hooks or settings.
//!
//! Git problems never stop a launch: a commit or push that fails is
//! reported as a [`LaunchEvent::Warning`] and the game starts (or the
//! launcher finishes) anyway. The push before a launch runs in the
//! background while the game plays; [`Launcher::after_exit`] waits for
//! it, commits, and pushes again.

use std::error::Error;
use std::fs;
use std::thread::JoinHandle;

use ferrite_git::{CommitInfo, GitError, Repo};
use ferrite_profile::{GitSetting, Profile};

use crate::{LaunchEvent, Launcher, LauncherError};

/// File in the game directory that holds the profile's settings, written
/// before each commit. Ferrite only writes it; it never reads it back.
pub const PROFILE_SNAPSHOT_FILE: &str = "ferrite-profile.json";

/// What happened to the history of the profile being launched.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HistoryEvent {
    /// A commit was made.
    Committed(CommitInfo),
    /// Nothing changed since the last commit.
    Unchanged,
    /// The commits were pushed to this remote.
    Pushed(String),
}

/// What [`Launcher::enable_history`] did.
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

/// A push running in the background during a game.
pub(crate) type PendingPush = JoinHandle<Result<(), GitError>>;

impl Launcher {
    /// The git repository of `profile`'s game directory (which may not
    /// exist yet).
    pub fn profile_repo(&self, profile: &Profile) -> Repo {
        Repo::new(
            self.config.git.clone(),
            self.layout.profile_repo(&profile.id),
            profile.game_dir_path(&self.layout),
        )
    }

    /// Turn the git history of the profile `key` on (or change its
    /// settings): create the repository if needed, point
    /// `setting.remote` at `remote_url` when one is given, save the
    /// profile and commit what the game directory holds now. Pushing
    /// needs a URL for the remote, given now or before.
    pub fn enable_history(
        &self,
        key: &str,
        setting: GitSetting,
        remote_url: Option<&str>,
    ) -> Result<HistoryStart, LauncherError> {
        let store = self.profiles();
        let mut profile = store.find(key)?;
        profile.git = Some(setting.clone());
        profile
            .validate()
            .map_err(ferrite_profiles::ProfilesError::from)?;
        let repo = self.profile_repo(&profile);
        let has_remote =
            remote_url.is_some() || (repo.exists() && repo.remote_url(&setting.remote)?.is_some());
        if setting.push && !has_remote {
            return Err(LauncherError::NoGitRemote(setting.remote));
        }
        let created = repo.init()?;
        if let Some(url) = remote_url {
            repo.set_remote(&setting.remote, url)?;
        }
        store.save(&profile)?;
        let commit =
            self.commit_history(&profile, &format!("Start history of {}", profile.name))?;
        Ok(HistoryStart {
            profile,
            created,
            commit,
        })
    }

    /// Turn the git history of the profile `key` off. The repository is
    /// kept, so turning it on again continues the same history.
    pub fn disable_history(&self, key: &str) -> Result<Profile, LauncherError> {
        let store = self.profiles();
        let mut profile = store.find(key)?;
        profile.git = None;
        store.save(&profile)?;
        Ok(profile)
    }

    /// Write the profile's settings into its game directory and commit
    /// the directory if anything changed. Creates the repository when
    /// the profile has a git setting but no repository yet (for example
    /// after its file was edited by hand).
    pub fn commit_history(
        &self,
        profile: &Profile,
        message: &str,
    ) -> Result<Option<CommitInfo>, LauncherError> {
        let repo = self.profile_repo(profile);
        if !repo.exists() {
            if profile.git.is_none() {
                return Err(GitError::NoRepository(repo.git_dir().to_path_buf()).into());
            }
            repo.init()?;
        }
        write_snapshot(&repo, profile)?;
        Ok(repo.commit_all(message)?)
    }

    /// Push the profile's history to its remote.
    pub fn push_history(&self, profile: &Profile) -> Result<String, LauncherError> {
        let remote = profile.git.clone().unwrap_or_default().remote;
        self.profile_repo(profile).push(&remote)?;
        Ok(remote)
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
        if !self.history_commit(profile, &message, on_event) {
            return;
        }
        let Some(setting) = profile.git.as_ref().filter(|g| g.push) else {
            return;
        };
        let repo = self.profile_repo(profile);
        let remote = setting.remote.clone();
        let handle = std::thread::spawn(move || repo.push(&remote));
        *self.pending_push.lock().unwrap_or_else(|e| e.into_inner()) = Some(handle);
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
        let pending = self
            .pending_push
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .take();
        // The push below sends everything the earlier one did, so only
        // its outcome is reported.
        if let Some(handle) = pending {
            let _ = handle.join();
        }
        let how = match exit_code {
            Some(code) => format!("exit code {code}"),
            None => "stopped by a signal".to_owned(),
        };
        let message = format!("After {} exited ({how})", profile.name);
        self.history_commit(profile, &message, on_event);
        let Some(setting) = profile.git.as_ref().filter(|g| g.push) else {
            return;
        };
        match self.profile_repo(profile).push(&setting.remote) {
            Ok(()) => on_event(LaunchEvent::History(HistoryEvent::Pushed(
                setting.remote.clone(),
            ))),
            Err(e) => on_event(LaunchEvent::Warning(format!(
                "git history: could not push to {:?}: {}",
                setting.remote,
                chain(&e)
            ))),
        }
    }

    /// Commit and report; `false` when the commit failed.
    fn history_commit(
        &self,
        profile: &Profile,
        message: &str,
        on_event: &(dyn Fn(LaunchEvent) + Sync),
    ) -> bool {
        match self.commit_history(profile, message) {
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
                    "git history: could not commit: {}",
                    chain(&e)
                )));
                false
            }
        }
    }
}

fn write_snapshot(repo: &Repo, profile: &Profile) -> Result<(), LauncherError> {
    let path = repo.work_tree().join(PROFILE_SNAPSHOT_FILE);
    let mut json = serde_json::to_vec_pretty(&profile.history_snapshot())
        .expect("a profile always serializes");
    json.push(b'\n');
    if fs::read(&path).ok().as_deref() == Some(json.as_slice()) {
        return Ok(());
    }
    // Never write through a link the game may have put there.
    if fs::symlink_metadata(&path).is_ok_and(|m| !m.is_file()) {
        fs::remove_file(&path).map_err(|source| LauncherError::Snapshot {
            path: path.clone(),
            source,
        })?;
    }
    fs::write(&path, json).map_err(|source| LauncherError::Snapshot { path, source })
}

/// An error with its causes, `a: b: c`.
fn chain(e: &dyn Error) -> String {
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
    use std::path::Path;
    use std::process::Command;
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
        let st = Command::new("git")
            .args(["init", "--quiet", "--bare"])
            .arg(path)
            .status()
            .unwrap();
        assert!(st.success());
        path.to_str().unwrap().to_owned()
    }

    fn remote_head(url: &str) -> Option<String> {
        let out = Command::new("git")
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
                ".gitignore",
                PROFILE_SNAPSHOT_FILE,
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
}
