//! The git histories of a profile's game directory and of its server, as
//! both front ends show them.

use std::path::PathBuf;

use ferrite_launcher::{CommitInfo, GitSetting, Launcher, LauncherError, Profile, redact_url};
pub use ferrite_launcher::{
    GoingBack, HistoryCommit, HistoryKind, HistoryPart, ItemChange, PartChange, WentBack,
    WorldChange,
};

/// Where a history of a profile stands.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HistoryStatus {
    pub kind: HistoryKind,
    /// The setting of this history; `None` when it is off.
    pub setting: Option<GitSetting>,
    /// The directory the history keeps: the game directory, or the
    /// server directory.
    pub dir: PathBuf,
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

/// Where the history of the game directory stands.
pub fn status(launcher: &Launcher, profile: &Profile) -> Result<HistoryStatus, LauncherError> {
    status_of(launcher, profile, HistoryKind::Game)
}

/// Where the history `kind` of `profile` stands.
pub fn status_of(
    launcher: &Launcher,
    profile: &Profile,
    kind: HistoryKind,
) -> Result<HistoryStatus, LauncherError> {
    let repo = launcher.history_repo(profile, kind);
    let setting = kind.setting(profile).cloned();
    let remote = setting.clone().unwrap_or_default().remote;
    let mut out = HistoryStatus {
        kind,
        setting,
        dir: repo.work_tree().to_path_buf(),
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

/// How many commits a list shows at first, and more each time.
pub const LOG_PAGE: usize = 30;

/// The parts that go back when nobody chooses.
pub fn default_parts(plan: &GoingBack) -> Vec<HistoryPart> {
    let parts = plan.parts.iter();
    parts
        .filter(|p| p.part.goes_by_default() && p.can_go())
        .map(|p| p.part.clone())
        .collect()
}

/// Names of the worlds that were played since then and stay as they are
/// when `chosen` goes back, with older mods or an older Minecraft than they
/// were played with last.
pub fn worlds_at_risk<'a>(plan: &'a GoingBack, chosen: &[HistoryPart]) -> Vec<&'a str> {
    let mods = |p: &&PartChange| p.part == HistoryPart::Mods;
    let mods_change = plan.version.is_some()
        || plan
            .parts
            .iter()
            .find(mods)
            .is_some_and(|p| !p.items.is_empty());
    if !mods_change || !chosen.contains(&HistoryPart::Mods) {
        return Vec::new();
    }
    plan.played_since
        .iter()
        .filter(|(folder, _)| !chosen.contains(&HistoryPart::World(folder.clone())))
        .map(|(_, name)| name.as_str())
        .collect()
}
