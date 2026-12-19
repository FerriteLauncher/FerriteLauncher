//! The git history of a profile's game directory, as both front ends
//! show it.

use std::path::PathBuf;

use ferrite_launcher::{CommitInfo, GitSetting, Launcher, LauncherError, Profile, redact_url};

/// Where the history of a profile stands.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HistoryStatus {
    /// The profile's setting; `None` when the history is off.
    pub setting: Option<GitSetting>,
    pub game_dir: PathBuf,
    /// The repository, when one exists (it is kept when the history is
    /// turned off).
    pub repository: Option<PathBuf>,
    /// The remote's name and its URL with any credentials hidden.
    pub remote: String,
    pub remote_url: Option<String>,
    pub commits: u64,
    pub last: Option<CommitInfo>,
    /// `git status --short` lines since the last commit.
    pub changes: Vec<String>,
}

pub fn status(launcher: &Launcher, profile: &Profile) -> Result<HistoryStatus, LauncherError> {
    let repo = launcher.profile_repo(profile);
    let remote = profile.git.clone().unwrap_or_default().remote;
    let mut out = HistoryStatus {
        setting: profile.git.clone(),
        game_dir: repo.work_tree().to_path_buf(),
        repository: None,
        remote: remote.clone(),
        remote_url: None,
        commits: 0,
        last: None,
        changes: Vec::new(),
    };
    if !repo.exists() {
        return Ok(out);
    }
    out.repository = Some(repo.git_dir().to_path_buf());
    out.remote_url = repo.remote_url(&remote)?.map(|u| redact_url(&u));
    out.last = repo.head()?;
    if out.last.is_some() {
        out.commits = repo.commit_count()?;
    }
    if repo.work_tree().is_dir() {
        out.changes = repo.changes()?;
    }
    Ok(out)
}
