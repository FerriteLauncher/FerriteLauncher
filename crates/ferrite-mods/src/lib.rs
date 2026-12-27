//! Mods in one game directory.
//!
//! A [`ModManager`] works on `<game dir>/mods` for one [`Target`] (the
//! Minecraft version and loader of a profile) and a set of
//! [`ModProvider`]s. Installing is two steps so a front end can show what
//! will happen before anything is downloaded:
//!
//! 1. [`ModManager::plan_install`] / [`ModManager::plan_update`] pick a
//!    version for each mod, add the required dependencies, and check for
//!    incompatible mods, file name clashes and files that may not be
//!    downloaded. Dependencies come from two places: what the source
//!    declares, and what the mod's own jar declares (`fabric.mod.json`,
//!    `neoforge.mods.toml`). To read the jar, planning downloads each
//!    planned file into a cache directory first.
//! 2. [`ModManager::apply`] downloads every file with checksum checks,
//!    and only when all of them arrived removes replaced files and writes
//!    the record.
//!
//! The record of installed mods ([`ModManifest`]) is kept in
//! `<game dir>/.ferrite/mods.json`. Jar files in `mods/` that the record
//! does not list are the user's own and are never changed or deleted, but
//! the mods inside them count as installed: a dependency that such a jar
//! already provides is not installed again.
//!
//! A mod id that a planned jar requires and nothing provides is looked up
//! on every configured source (the needing mod's own source first) by its
//! id as a project slug and then by searching for it; a candidate is only
//! taken when its jar really contains that mod id. Ids that cannot be found
//! are listed in [`InstallPlan::missing`].
//!
//! The parts it is made of:
//!
//! * [`model`] - what a mod is, whichever source it comes from.
//! * [`scan`] - what the jars in a `mods` folder say about themselves.
//! * [`check`] - whether those mods fit the game and each other.
//! * [`jars`] - mods from jar files that the user has.
//! * [`culprit`] - which of them causes a problem, by leaving some out.
//! * [`switch`] - switching mods off and on without removing them.
//! * [`overrides`] - telling the loader to ignore what a mod requires.
//! * [`undo`] - going back to the mods from before the last update.

pub mod check;
pub mod culprit;
pub mod jars;
mod maven;
mod metadata;
pub mod model;
pub mod overrides;
pub mod scan;
pub mod switch;
pub mod undo;
mod version;
use std::collections::{HashMap, HashSet, VecDeque};
use std::fmt;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};

use crate::jars::{Copies, LeavingJar, PlannedJar};
use crate::scan::{ModIndex, ScannedJar, builtin_ids};
use crate::switch::{Place, disk_name, off_name, place};
use ferrite_net::download::{CancelToken, DownloadError, DownloadTask, Downloader, Progress};
use ferrite_paths::NOTES_DIR;
pub use model::{
    Channel, Dependency, DependencyKind, InstalledMod, Latest, ManifestError, ModFile, ModLoader,
    ModManifest, ModProvider, ModRef, ModSource, ModVersion, Project, ProviderError, SearchPage,
    SearchQuery, ServerSupport, ShownVersions, Target, is_safe_jar_name, latest_of, pick_version,
};

/// File name of the installed-mods record inside the game directory.
pub const MANIFEST_FILE: &str = ".ferrite/mods.json";
/// Most mods one plan may contain (guards against dependency loops); a
/// plan of many requests may hold half as many again as it asks for.
pub const MAX_PLAN: usize = 128;
/// Search results per source checked for a mod id that is not a slug.
pub const SEARCH_CANDIDATES: usize = 3;

#[derive(Debug, thiserror::Error)]
pub enum ModsError {
    /// The source's error already names the source and what was asked.
    #[error("{error}")]
    Provider {
        source_name: &'static str,
        error: ProviderError,
    },
    #[error("{0} is not available (no provider set up)")]
    NoProvider(ModSource),
    #[error("{title} has no {channel} or more stable version for {target}")]
    NoCompatibleVersion {
        title: String,
        target: Target,
        channel: Channel,
    },
    #[error("version {version} of {title} does not support {target}")]
    WrongTarget {
        title: String,
        version: String,
        target: Target,
    },
    #[error(
        "the author of {title} does not allow downloads outside {source_name}; \
         download {file_name} yourself{} and put it into the mods folder",
        page_url.as_deref().map(|u| format!(" from {u}")).unwrap_or_default()
    )]
    NotDownloadable {
        title: String,
        source_name: &'static str,
        file_name: String,
        page_url: Option<String>,
    },
    #[error("{title} names an unsafe file {file_name:?}; it was not installed")]
    UnsafeFileName { title: String, file_name: String },
    #[error("{file_name} already exists in the mods folder ({owner}); remove it first")]
    FileConflict { file_name: String, owner: String },
    #[error("{title} is incompatible with {other}")]
    Incompatible { title: String, other: String },
    #[error("more than {0} mods would be installed at once")]
    PlanTooLarge(usize),
    #[error("{title} has no version {version:?}")]
    NoSuchVersion { title: String, version: String },
    #[error("no installed mod matches {0:?}")]
    NotInstalled(String),
    #[error("{key:?} matches several installed mods: {}; name the source or use the project id", matches.join(", "))]
    Ambiguous { key: String, matches: Vec<String> },
    #[error("{title} is required by {}; remove those first or force it", dependents.join(", "))]
    RequiredBy {
        title: String,
        dependents: Vec<String>,
    },
    #[error("invalid installed-mods file {path}: {message}")]
    BadManifest { path: PathBuf, message: String },
    #[error("installed-mods file {path}: {error}")]
    Manifest {
        path: PathBuf,
        #[source]
        error: ManifestError,
    },
    #[error("the kept update {path} cannot be read: {message}")]
    BadKeptUpdate { path: PathBuf, message: String },
    #[error("there is no update of mods to undo")]
    NothingToUndo,
    #[error("the mods changed meanwhile; look at what would change again")]
    ChangedMeanwhile,
    #[error("{0} changed while it was being added; add it again")]
    FileChanged(PathBuf),
    #[error("{path}: {error}")]
    Io {
        path: PathBuf,
        #[source]
        error: io::Error,
    },
    #[error(transparent)]
    Download(#[from] DownloadError),
}

type Result<T, E = ModsError> = std::result::Result<T, E>;

fn io_err(path: &Path) -> impl FnOnce(io::Error) -> ModsError + '_ {
    move |error| ModsError::Io {
        path: path.to_owned(),
        error,
    }
}

/// What to install.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InstallRequest {
    pub source: ModSource,
    /// Project id or slug.
    pub project: String,
    /// A specific version (a file id on CurseForge); the newest one that
    /// may be taken when `None`.
    pub version: Option<String>,
    /// Also take versions for another Minecraft version or loader.
    pub unfit: bool,
    /// Least stable release channel to accept.
    pub channel: Channel,
    /// Also install required dependencies.
    pub dependencies: bool,
}

impl InstallRequest {
    pub fn new(source: ModSource, project: impl Into<String>) -> Self {
        Self {
            source,
            project: project.into(),
            version: None,
            unfit: false,
            channel: Channel::Release,
            dependencies: true,
        }
    }
}

/// One mod a plan will download.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PlannedMod {
    pub project: Project,
    pub version: ModVersion,
    /// Asked for by the user (or already marked so), not only pulled in
    /// as a dependency.
    pub explicit: bool,
    /// The installed entry this replaces (update or reinstall).
    pub replaces: Option<InstalledMod>,
    /// Title of the mod that requires it, for dependencies.
    pub required_by: Option<String>,
    /// Other projects (installed or planned, any source) that provide
    /// mods this mod's jar requires.
    pub needs: Vec<ModRef>,
    /// The installed one is switched off, and the new version will be too.
    pub off: bool,
    /// Its author did not make this version for the Minecraft version and
    /// loader it is going into.
    pub unfit: bool,
    /// The user's own copy of the file, which is taken in place of a
    /// download.
    pub from: Option<PathBuf>,
}

impl PlannedMod {
    /// Whether its author wants it to be downloaded from its page, and the
    /// user did not do that yet.
    pub fn by_hand_only(&self) -> bool {
        self.version.file.url.is_none() && self.from.is_none()
    }
}

/// An installed mod that is switched off and that a plan switches on.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SwitchedOn {
    /// The name of its jar while it is on.
    pub file: String,
    pub title: String,
    /// Title of the planned mod that requires it; `None` when it was asked
    /// for itself.
    pub required_by: Option<String>,
}

/// A mod that a planned mod's jar requires, which is not installed and
/// could not be found on any source.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MissingDependency {
    /// Mod id from the jar's metadata.
    pub id: String,
    /// Version range asked for (`*` for any).
    pub range: String,
    /// Titles of the planned mods that need it.
    pub needed_by: Vec<String>,
    /// Sources searched without finding it.
    pub searched: Vec<ModSource>,
    /// Sources that could not be searched, with the reason.
    pub not_searched: Vec<(ModSource, String)>,
}

impl fmt::Display for MissingDependency {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "{} needs the mod `{}`",
            self.needed_by.join(" and "),
            self.id
        )?;
        if self.range != "*" {
            write!(f, " ({})", self.range)?;
        }
        f.write_str(", which is not installed")?;
        if !self.searched.is_empty() {
            let names: Vec<&str> = self.searched.iter().map(|s| s.name()).collect();
            write!(f, " and was not found on {}", names.join(" or "))?;
        }
        for (source, reason) in &self.not_searched {
            write!(f, "; {source} could not be searched ({reason})")?;
        }
        f.write_str(". The game will not start until it is added")
    }
}

/// Result of planning: what [`ModManager::apply`] will do.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct InstallPlan {
    pub mods: Vec<PlannedMod>,
    /// Mods asked for that are already installed at the chosen version.
    pub unchanged: Vec<InstalledMod>,
    /// Optional dependencies that were not installed: (project id,
    /// title of the mod that suggests it).
    pub optional: Vec<(ModSource, String, String)>,
    /// Things the user should know, such as a dependency that only has
    /// a beta version.
    pub notes: Vec<String>,
    /// Mods that planned jars require and that no source has.
    pub missing: Vec<MissingDependency>,
    /// Installed mods that are switched off and go on, because they were
    /// asked for or a planned mod requires them.
    pub switch_on: Vec<SwitchedOn>,
    /// Jars of the user's that no source knows.
    pub jars: Vec<PlannedJar>,
    /// Jars that make way for another copy of the same mod.
    pub leaving: Vec<LeavingJar>,
}

impl InstallPlan {
    pub fn is_empty(&self) -> bool {
        self.mods.is_empty() && self.switch_on.is_empty() && self.jars.is_empty()
    }

    /// How many mods come into the folder, new or in another version.
    pub fn coming(&self) -> usize {
        self.mods.len() + self.jars.len()
    }
}

/// An installed mod and the version to put in its place, as found by
/// [`ModManager::check_updates`] or as the user chose it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Update {
    pub installed: InstalledMod,
    pub latest: ModVersion,
}

/// What [`ModManager::look_for_updates`] found.
#[derive(Debug, Default)]
pub struct UpdateCheck {
    /// What the sources have for each mod that was looked up, whether it is
    /// an update or not.
    pub latest: Vec<(InstalledMod, Latest)>,
    /// The sources that could not be asked.
    pub failed: Vec<ModsError>,
}

impl UpdateCheck {
    /// The updates among them for a folder with `target`.
    pub fn updates(&self, target: &Target) -> Vec<Update> {
        let update = |(m, latest): &(InstalledMod, Latest)| {
            let newest = latest.newest.as_ref()?;
            is_update(m, latest.installed.as_deref(), newest, target).then(|| Update {
                installed: m.clone(),
                latest: newest.clone(),
            })
        };
        self.latest.iter().filter_map(update).collect()
    }
}

/// Whether `newest`, the newest version of `m` that shows, is an update for a
/// folder with `target`. `since` is when the installed version was published,
/// if the source told.
pub fn is_update(
    m: &InstalledMod,
    since: Option<&str>,
    newest: &ModVersion,
    target: &Target,
) -> bool {
    if m.target != *target {
        return true;
    }
    // The newest that shows can be older, such as the last release when a
    // beta is installed.
    let since = since.or(m.published.as_deref());
    newest.id != m.version_id && since.is_none_or(|d| newest.published.as_str() > d)
}

/// What [`ModManager::remove`] removed.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Removed {
    pub mods: Vec<InstalledMod>,
    /// Mods that only the removed one still needed, which stayed because
    /// they were not asked to go too.
    pub kept_unused: Vec<InstalledMod>,
}

/// Mods of one game directory, for one target.
pub struct ModManager {
    game_dir: PathBuf,
    cache_dir: PathBuf,
    /// Where the last update is kept, to undo it (see [`undo`]).
    update_dir: Option<PathBuf>,
    target: Target,
    shown: ShownVersions,
    providers: Vec<Arc<dyn ModProvider>>,
    downloader: Downloader,
    /// The key of the modpack that a jar came with, by its name in lower
    /// case, for mods whose record does not say it.
    pack_files: HashMap<String, String>,
}

impl ModManager {
    pub fn new(
        game_dir: impl Into<PathBuf>,
        target: Target,
        providers: Vec<Arc<dyn ModProvider>>,
        downloader: Downloader,
    ) -> Self {
        let game_dir = game_dir.into();
        Self {
            cache_dir: game_dir.join(NOTES_DIR).join("mod-cache"),
            update_dir: None,
            game_dir,
            target,
            shown: ShownVersions::default(),
            providers,
            downloader,
            pack_files: HashMap::new(),
        }
    }

    /// Which versions the user wants to choose from.
    pub fn with_shown(mut self, shown: ShownVersions) -> Self {
        self.shown = shown;
        self
    }

    pub fn shown(&self) -> ShownVersions {
        self.shown
    }

    /// The jars that modpacks brought, as pairs of a file name and the key of
    /// the pack. Records from before mods knew their pack are completed with
    /// it.
    pub fn with_pack_files(mut self, files: impl IntoIterator<Item = (String, String)>) -> Self {
        self.pack_files = files
            .into_iter()
            .map(|(file, pack)| (file.to_ascii_lowercase(), pack))
            .collect();
        self
    }

    /// Where planning keeps the files it downloads to read their
    /// metadata (default: `.ferrite/mod-cache` in the game directory).
    /// Installing takes the files from there instead of downloading them
    /// again, and removes them.
    pub fn with_cache_dir(mut self, dir: impl Into<PathBuf>) -> Self {
        self.cache_dir = dir.into();
        self
    }

    pub fn cache_dir(&self) -> &Path {
        &self.cache_dir
    }

    /// Cache file for `version`: named by its SHA-1 when the source gives
    /// one, by source and version id otherwise.
    fn cache_path(&self, version: &ModVersion) -> PathBuf {
        let name = match &version.file.sha1 {
            Some(h) if h.len() == 40 && h.bytes().all(|b| b.is_ascii_hexdigit()) => {
                format!("{}.jar", h.to_ascii_lowercase())
            }
            _ => {
                let id: String = version
                    .id
                    .chars()
                    .filter(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_'))
                    .take(64)
                    .collect();
                format!("{}-{id}.jar", version.source.key())
            }
        };
        self.cache_dir.join(name)
    }

    pub fn target(&self) -> &Target {
        &self.target
    }

    pub fn game_dir(&self) -> &Path {
        &self.game_dir
    }

    pub fn mods_dir(&self) -> PathBuf {
        self.game_dir.join("mods")
    }

    pub fn manifest_path(&self) -> PathBuf {
        self.game_dir.join(MANIFEST_FILE)
    }

    fn provider(&self, source: ModSource) -> Result<&dyn ModProvider> {
        self.providers
            .iter()
            .find(|p| p.source() == source)
            .map(|p| p.as_ref())
            .ok_or(ModsError::NoProvider(source))
    }

    fn call<T>(
        &self,
        source: ModSource,
        f: impl FnOnce(&dyn ModProvider) -> Result<T, ProviderError>,
    ) -> Result<T> {
        f(self.provider(source)?).map_err(|error| ModsError::Provider {
            source_name: source.name(),
            error,
        })
    }

    /// Search one source for mods that have a version for the target, or for
    /// all when versions for other games show too.
    pub fn search(
        &self,
        source: ModSource,
        text: &str,
        limit: u32,
        offset: u32,
    ) -> Result<SearchPage> {
        let mut query = SearchQuery::new(text, self.target.clone());
        query.unfit = self.shown.unfit;
        query.limit = limit;
        query.offset = offset;
        self.call(source, |p| p.search(&query))
    }

    /// Compatible versions of a project, newest first.
    pub fn versions(&self, source: ModSource, project: &str) -> Result<(Project, Vec<ModVersion>)> {
        let project = self.call(source, |p| p.project(project))?;
        let versions = self.versions_of(source, &project.id, false)?;
        Ok((project, versions))
    }

    /// The versions of the project with the id `project_id`, newest first:
    /// those that fit the target, or `all`, for other games too.
    pub fn versions_of(
        &self,
        source: ModSource,
        project_id: &str,
        all: bool,
    ) -> Result<Vec<ModVersion>> {
        let mut versions = self.call(source, |p| match all {
            true => p.all_versions(project_id),
            false => p.versions(project_id, &self.target),
        })?;
        versions.sort_by(|a, b| b.published.cmp(&a.published));
        Ok(versions)
    }

    /// The installed mod `m` with the version to put in its place: the one
    /// whose id or number is `version`, whatever it was made for, or the
    /// newest that shows. `None` when there is none, or it is installed.
    pub fn change_to(&self, m: &InstalledMod, version: Option<&str>) -> Result<Option<Update>> {
        let all = version.is_some() || self.shown.unfit;
        let mut versions = self.versions_of(m.source, &m.project_id, all)?;
        let latest = match version {
            None => self.shown.newest(&versions, &self.target).cloned(),
            Some(text) => {
                let id = versions.iter().position(|v| v.id == text);
                // The same number is often used for each loader and game.
                let fits = |v: &ModVersion| v.version_number == text && v.supports(&self.target);
                let i = id
                    .or_else(|| versions.iter().position(fits))
                    .or_else(|| versions.iter().position(|v| v.version_number == text))
                    .ok_or_else(|| ModsError::NoSuchVersion {
                        title: m.title.clone(),
                        version: text.to_owned(),
                    })?;
                Some(versions.swap_remove(i))
            }
        };
        let new = latest.filter(|v| v.id != m.version_id || m.target != self.target);
        Ok(new.map(|latest| Update {
            installed: m.clone(),
            latest,
        }))
    }

    /// The version of `m` that is installed, as its source has it.
    pub fn installed_version(&self, m: &InstalledMod) -> Result<ModVersion> {
        self.call(m.source, |p| p.version(&m.project_id, &m.version_id))
    }

    /// The project whose jar has the mod with the id `id`, which `wanted_by`
    /// requires in the versions `range`, or where it was looked for in vain.
    pub fn find_mod(
        &self,
        id: &str,
        range: &str,
        wanted_by: &str,
    ) -> Result<Result<Project, MissingDependency>> {
        let manifest = self.manifest()?;
        let mut planner = Planner::new(self, &manifest);
        let found = planner.look_up(id, ModSource::Modrinth, Channel::Alpha);
        planner.drop_unused_downloads();
        Ok(match found {
            Lookup::Found(found) => Ok(found.0),
            Lookup::NotFound {
                searched,
                not_searched,
            } => Err(MissingDependency {
                id: id.to_owned(),
                range: range.to_owned(),
                needed_by: vec![wanted_by.to_owned()],
                searched,
                not_searched,
            }),
        })
    }

    /// The record of installed mods (empty when there is none yet), with
    /// which of them are switched off now.
    pub fn manifest(&self) -> Result<ModManifest> {
        let path = self.manifest_path();
        let Some(bytes) =
            ferrite_notes::read(&self.game_dir, MANIFEST_FILE).map_err(io_err(&path))?
        else {
            return Ok(ModManifest::default());
        };
        let mut manifest: ModManifest =
            serde_json::from_slice(&bytes).map_err(|e| ModsError::BadManifest {
                path: path.clone(),
                message: e.to_string(),
            })?;
        manifest
            .validate()
            .map_err(|error| ModsError::Manifest { path, error })?;
        let dir = self.mods_dir();
        for m in &mut manifest.mods {
            m.off = place(&dir, &m.file_name) == Place::Off;
            if m.pack.is_none() {
                m.pack = self
                    .pack_files
                    .get(&m.file_name.to_ascii_lowercase())
                    .cloned();
            }
        }
        Ok(manifest)
    }

    /// Write the record.
    pub fn save_manifest(&self, manifest: &ModManifest) -> Result<()> {
        let path = self.manifest_path();
        let mut bytes = serde_json::to_vec_pretty(manifest).expect("manifest serializes");
        bytes.push(b'\n');
        ferrite_notes::write(&self.game_dir, MANIFEST_FILE, &bytes).map_err(io_err(&path))
    }

    /// Record what the source says about servers for installed mods
    /// (`(source, project id, support)`), for mods installed before the
    /// record kept it. Returns how many entries changed.
    pub fn record_server_support(
        &self,
        found: &[(ModSource, String, ServerSupport)],
    ) -> Result<usize> {
        let mut manifest = self.manifest()?;
        let mut changed = 0;
        for m in &mut manifest.mods {
            if let Some((_, _, s)) = found
                .iter()
                .find(|(src, id, _)| *src == m.source && *id == m.project_id)
            {
                if m.server != Some(*s) {
                    m.server = Some(*s);
                    changed += 1;
                }
            }
        }
        if changed > 0 {
            self.save_manifest(&manifest)?;
        }
        Ok(changed)
    }

    /// `.jar` files in the mods folder that the record does not list
    /// (added by hand or by another tool), without those that are switched
    /// off.
    pub fn untracked_files(&self) -> Result<Vec<String>> {
        self.untracked(false)
    }

    /// The same for jars that are switched off, by their names while they
    /// are on.
    pub fn untracked_off_files(&self) -> Result<Vec<String>> {
        self.untracked(true)
    }

    fn untracked(&self, off: bool) -> Result<Vec<String>> {
        let manifest = self.manifest()?;
        let dir = self.mods_dir();
        let entries = match fs::read_dir(&dir) {
            Ok(e) => e,
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
            Err(e) => return Err(io_err(&dir)(e)),
        };
        let mut out = Vec::new();
        for entry in entries {
            let entry = entry.map_err(io_err(&dir))?;
            let name = entry.file_name().to_string_lossy().into_owned();
            let name = if off {
                match switch::jar_of_off_name(&name) {
                    // With the jar beside it, that one counts.
                    Some(jar) if !dir.join(jar).exists() => jar.to_owned(),
                    _ => continue,
                }
            } else {
                name
            };
            let is_jar = name.to_ascii_lowercase().ends_with(".jar");
            if is_jar
                && !manifest
                    .mods
                    .iter()
                    .any(|m| m.file_name.eq_ignore_ascii_case(&name))
            {
                out.push(name);
            }
        }
        out.sort();
        Ok(out)
    }

    /// Plan installing one mod and, if asked, its required dependencies.
    pub fn plan_install(&self, request: &InstallRequest) -> Result<InstallPlan> {
        self.plan_install_many(std::slice::from_ref(request))
    }

    /// Plan installing several mods at once, as one plan: dependencies
    /// that two of them share are installed once, a mod asked for that
    /// another one also requires is installed as asked for, and the jars
    /// of all of them are read before any dependency is looked up, so a
    /// mod one request brings is not fetched again for another.
    ///
    /// Dependencies are added for the requests that ask for them, in the
    /// least stable channel any of those requests accepts. A request for
    /// a project that an earlier one already names is ignored.
    pub fn plan_install_many(&self, requests: &[InstallRequest]) -> Result<InstallPlan> {
        self.plan_install_with_jars(requests, &[])
    }

    /// Like [`ModManager::plan_install_many`], with `jars`: jar files that
    /// the caller will put into the mods folder beside the plan (such as
    /// the hand-added jars of an imported mod list). They count as
    /// present, so a dependency one of them provides is not installed
    /// again. Their names must not clash with planned files; the caller
    /// checks that against the plan.
    ///
    /// A plan may hold [`MAX_PLAN`] mods besides the ones asked for, so a
    /// long list can be planned at once.
    pub fn plan_install_with_jars(
        &self,
        requests: &[InstallRequest],
        jars: &[PathBuf],
    ) -> Result<InstallPlan> {
        let manifest = self.manifest()?;
        let mut planner = Planner::new(self, &manifest);
        planner.limit = MAX_PLAN.max(requests.len() + MAX_PLAN / 2);
        for path in jars {
            let name = path
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_default();
            let jar = match crate::scan::read_jar(path, self.target.loader) {
                Ok(jar) => jar,
                Err(e) => {
                    planner.note(format!(
                        "could not read {name} to see which mods it contains: {e}"
                    ));
                    ScannedJar::not_read(&e)
                }
            };
            planner.index().insert(name, jar);
        }
        let mut channel: Option<Channel> = None;
        for request in requests {
            let source = request.source;
            let project = self.call(source, |p| p.project(&request.project))?;
            let version = match &request.version {
                Some(id) => {
                    let v = self.call(source, |p| p.version(&project.id, id))?;
                    if !request.unfit && !v.supports(&self.target) {
                        return Err(ModsError::WrongTarget {
                            title: project.title,
                            version: v.version_number,
                            target: self.target.clone(),
                        });
                    }
                    v
                }
                None if request.unfit => {
                    let versions = self.versions_of(source, &project.id, true)?;
                    let fits = |v: &ModVersion| v.channel <= request.channel;
                    versions.into_iter().find(fits).ok_or_else(|| {
                        ModsError::NoCompatibleVersion {
                            title: project.title.clone(),
                            target: self.target.clone(),
                            channel: request.channel,
                        }
                    })?
                }
                None => self.newest(&project, request.channel)?,
            };
            let added = planner.add(project, version, true, None)?;
            if request.dependencies {
                channel = channel.max(Some(request.channel));
            } else if let Some(i) = added {
                planner.skip_dependencies(i);
            }
        }
        if let Some(channel) = channel {
            planner.resolve_dependencies(channel)?;
        }
        planner.finish()
    }

    /// Installed mods for which there is a newer version among those that
    /// show ([`Self::with_shown`]), or that were picked for another target.
    /// The mods of modpacks are left out: a pack is updated as a whole.
    pub fn check_updates(&self) -> Result<Vec<Update>> {
        let mut check = self.look_for_updates()?;
        match check.failed.is_empty() {
            true => Ok(check.updates(&self.target)),
            false => Err(check.failed.remove(0)),
        }
    }

    /// The same, but a source that cannot be asked does not keep what the
    /// others have back.
    pub fn look_for_updates(&self) -> Result<UpdateCheck> {
        let manifest = self.manifest()?;
        let own = || manifest.mods.iter().filter(|m| m.pack.is_none());
        let mut out = UpdateCheck::default();
        for source in ModSource::ALL {
            let mods: Vec<&InstalledMod> = own().filter(|m| m.source == source).collect();
            if mods.is_empty() {
                continue;
            }
            match self.call(source, |p| p.latest(&mods, &self.target, self.shown)) {
                Ok(latest) => {
                    let mods = mods.into_iter().cloned();
                    out.latest.extend(mods.zip(latest));
                }
                Err(e) => out.failed.push(e),
            }
        }
        let place = |m: &InstalledMod| {
            let is = |o: &InstalledMod| o.is(m.source, &m.project_id);
            manifest.mods.iter().position(is)
        };
        out.latest.sort_by_cached_key(|(m, _)| place(m));
        Ok(out)
    }

    /// Plan putting the given versions in place of the installed ones, with
    /// any new required dependencies. An installed one can be a jar without a
    /// record that [`Self::recognised`] knows.
    pub fn plan_update(&self, updates: &[Update]) -> Result<InstallPlan> {
        let manifest = self.manifest()?;
        let mut planner = Planner::new(self, &manifest);
        for u in updates {
            let project = Project {
                source: u.installed.source,
                id: u.installed.project_id.clone(),
                slug: u.installed.slug.clone(),
                title: u.installed.title.clone(),
                summary: String::new(),
                author: None,
                downloads: 0,
                page_url: None,
                icon_url: u.installed.icon_url.clone(),
                server: None,
            };
            let recorded = manifest.get(project.source, &project.id).is_some();
            let added = planner.add(project, u.latest.clone(), u.installed.explicit, None)?;
            if let Some(i) = added.filter(|_| !recorded) {
                planner.leave_jar(&u.installed);
                planner.plan.mods[i].replaces = Some(u.installed.clone());
            }
            // A mod that is off stays off, and needs nothing meanwhile.
            if let Some(i) = added.filter(|_| u.installed.off) {
                planner.plan.mods[i].off = true;
                planner.skip_dependencies(i);
            }
        }
        planner.resolve_dependencies(self.shown.channel)?;
        planner.finish()
    }

    /// Download `versions` into the cache, for a plan with them not to wait
    /// for one after the other. Those without a checksum are left out.
    pub fn fetch(
        &self,
        versions: &[ModVersion],
        on_progress: &(dyn Fn(&Progress) + Sync),
    ) -> Result<()> {
        let task = |v: &ModVersion| {
            let (file, url) = (&v.file, v.file.url.clone()?);
            // Without a checksum a cached copy cannot be trusted.
            let sha1 = file.sha1.clone()?;
            is_safe_jar_name(&file.file_name).then(|| {
                DownloadTask::new(url, self.cache_path(v))
                    .sha1(Some(sha1))
                    .size(file.size)
            })
        };
        let tasks: Vec<DownloadTask> = versions.iter().filter_map(task).collect();
        fs::create_dir_all(&self.cache_dir).map_err(io_err(&self.cache_dir))?;
        self.downloader
            .run(tasks, &CancelToken::new(), on_progress)?;
        Ok(())
    }

    /// What the jar of `version` declares. It is downloaded into the cache
    /// unless it is there, as after planning to install it. `None` when it
    /// cannot be downloaded or read.
    pub fn read_version(&self, version: &ModVersion) -> Option<scan::ScannedJar> {
        Planner::new(self, &ModManifest::default()).scan(version)
    }

    fn newest(&self, project: &Project, channel: Channel) -> Result<ModVersion> {
        let versions = self.call(project.source, |p| p.versions(&project.id, &self.target))?;
        pick_version(&versions, &self.target, channel)
            .cloned()
            .ok_or_else(|| ModsError::NoCompatibleVersion {
                title: project.title.clone(),
                target: self.target.clone(),
                channel,
            })
    }

    /// Download everything in `plan`, then update the record. Nothing is
    /// recorded or removed unless every download succeeded; files this
    /// run created are deleted again when one fails, and those it wrote
    /// over come back. The jars that make way for another version are kept
    /// for [`ModManager::undo`].
    pub fn apply(
        &self,
        plan: &InstallPlan,
        cancel: &CancelToken,
        on_progress: &(dyn Fn(&Progress) + Sync),
    ) -> Result<Vec<InstalledMod>> {
        if plan.is_empty() {
            return Ok(Vec::new());
        }
        if plan.coming() == 0 {
            self.switch_on(plan)?;
            return Ok(Vec::new());
        }
        let mut manifest = self.manifest()?;
        let dir = self.mods_dir();
        fs::create_dir_all(&dir).map_err(io_err(&dir))?;
        // Checked again here in case the plan was built by hand.
        for m in &plan.mods {
            if !is_safe_jar_name(&m.version.file.file_name) {
                return Err(ModsError::UnsafeFileName {
                    title: m.project.title.clone(),
                    file_name: m.version.file.file_name.clone(),
                });
            }
            if m.by_hand_only() {
                return Err(not_downloadable(m));
            }
        }
        let copies = Copies::make(&plan.jars, &dir)?;
        let keeping = self.keep_replaced(plan, &manifest)?;
        let mut tasks = Vec::new();
        let mut created = Vec::new();
        let mut changed = None;
        for m in &plan.mods {
            let file = &m.version.file;
            let dest = dir.join(disk_name(&file.file_name, m.off));
            if !dest.exists() {
                created.push(dest.clone());
            }
            match &m.from {
                None => self.copy_from_cache(&m.version, &dest),
                Some(from) if copy_verified(from, file, &dest) => {}
                Some(from) if file.url.is_none() => changed = Some(from.clone()),
                Some(_) => {}
            }
            tasks.push(
                DownloadTask::new(file.url.clone().unwrap_or_default(), dest)
                    .sha1(file.sha1.clone())
                    .size(file.size),
            );
        }
        let delete_created = || {
            for path in &created {
                let _ = fs::remove_file(path);
            }
        };
        let arrived = match changed {
            Some(path) => Err(ModsError::FileChanged(path)),
            None => self
                .downloader
                .run(tasks, cancel, on_progress)
                .map_err(ModsError::from),
        };
        if let Err(e) = arrived {
            delete_created();
            if let Some(keeping) = keeping {
                keeping.give_up();
            }
            return Err(e);
        }

        let switched = match self.switch_on(plan) {
            Ok(files) => files,
            Err(e) => {
                delete_created();
                if let Some(keeping) = keeping {
                    keeping.give_up();
                }
                return Err(e);
            }
        };

        let now = now_unix();
        let mut installed = Vec::new();
        for m in &plan.mods {
            let mut entry = InstalledMod::new(&m.project, &m.version, &self.target, m.explicit);
            entry.installed_at = now;
            entry.needs = m.needs.clone();
            entry.off = m.off;
            if let Some(old) = manifest.get(entry.source, &entry.project_id) {
                entry.explicit |= old.explicit;
                entry.pack = old.pack.clone();
                if m.off {
                    // Nobody looked what it needs.
                    entry.needs = old.needs.clone();
                }
                if entry.slug.is_none() {
                    entry.slug = old.slug.clone();
                }
                entry.extra = old.extra.clone();
            }
            installed.push(entry);
        }
        self.join_packs(plan, &mut installed);
        if let Some(keeping) = keeping {
            if let Err(e) = keeping.finish(&installed, &plan.jars) {
                delete_created();
                let _ = self.switch(&switched, false);
                return Err(e);
            }
        }
        // Its name may be the one of a new jar.
        let coming = |name: &str| {
            let is = |new: &str| new.eq_ignore_ascii_case(name);
            installed.iter().any(|m| is(&m.disk_name()))
                || plan.jars.iter().any(|j| is(&j.file_name))
        };
        for old in &plan.leaving {
            let recorded = |m: &&InstalledMod| m.file_name.eq_ignore_ascii_case(&old.file);
            if let Some(m) = manifest.mods.iter().find(recorded).cloned() {
                manifest.remove(m.source, &m.project_id);
            }
            if !coming(&old.disk_name()) {
                let path = dir.join(old.disk_name());
                match fs::remove_file(&path) {
                    Err(e) if e.kind() != io::ErrorKind::NotFound => return Err(io_err(&path)(e)),
                    _ => {}
                }
            }
        }
        copies.place()?;
        for entry in &installed {
            if let Some(old) = manifest.upsert(entry.clone()) {
                let old_name = old.disk_name();
                if !coming(&old_name) {
                    let old_path = dir.join(&old_name);
                    match fs::remove_file(&old_path) {
                        Ok(()) => {}
                        Err(e) if e.kind() == io::ErrorKind::NotFound => {}
                        Err(e) => return Err(io_err(&old_path)(e)),
                    }
                }
            }
        }
        self.save_manifest(&manifest)?;
        for m in &plan.mods {
            let _ = fs::remove_file(self.cache_path(&m.version));
            // The same jar, switched off and in no record, is not needed.
            let left = dir.join(off_name(&m.version.file.file_name));
            if !m.off && left.is_file() {
                let _ = fs::remove_file(left);
            }
        }
        Ok(installed)
    }

    /// Switch on what `plan` asks for. Returns the jars that were off.
    fn switch_on(&self, plan: &InstallPlan) -> Result<Vec<String>> {
        let files: Vec<String> = plan.switch_on.iter().map(|s| s.file.clone()).collect();
        self.switch(&files, true)
    }

    /// A new mod that only an updated mod of a modpack requires belongs to
    /// the pack too.
    fn join_packs(&self, plan: &InstallPlan, installed: &mut [InstalledMod]) {
        loop {
            let mut changed = false;
            for i in 0..installed.len() {
                let planned = &plan.mods[i];
                if installed[i].pack.is_some() || planned.explicit || planned.replaces.is_some() {
                    continue;
                }
                let by = planned.required_by.as_deref();
                let pack = plan
                    .mods
                    .iter()
                    .zip(installed.iter())
                    .find(|(m, _)| Some(m.project.title.as_str()) == by)
                    .and_then(|(_, entry)| entry.pack.clone());
                if pack.is_some() {
                    installed[i].pack = pack;
                    changed = true;
                }
            }
            if !changed {
                return;
            }
        }
    }

    /// Put the cached copy of `version`'s file at `dest` when it matches
    /// the published SHA-1, so the download that follows is skipped.
    /// Without a SHA-1 the cache is not trusted and the file is downloaded.
    fn copy_from_cache(&self, version: &ModVersion, dest: &Path) {
        if version.file.sha1.is_some() {
            copy_verified(&self.cache_path(version), &version.file, dest);
        }
    }

    /// Remove the installed mod named by `key` (project id, slug, title or
    /// file name), optionally limited to one source. A mod that others
    /// require is only removed with `force`. With `unused`, the mods that
    /// it alone kept needed ([`ModManifest::left_unused`]) are removed too;
    /// without it they stay, since a mod first added as a dependency may
    /// be one the player uses for its own sake.
    pub fn remove(
        &self,
        key: &str,
        source: Option<ModSource>,
        force: bool,
        unused: bool,
    ) -> Result<Removed> {
        let mut manifest = self.manifest()?;
        let target = {
            let found = manifest.find(key, source);
            match found.as_slice() {
                [] => return Err(ModsError::NotInstalled(key.to_owned())),
                [one] => (*one).clone(),
                many => {
                    return Err(ModsError::Ambiguous {
                        key: key.to_owned(),
                        matches: many
                            .iter()
                            .map(|m| format!("{} ({} {})", m.title, m.source.key(), m.project_id))
                            .collect(),
                    });
                }
            }
        };
        let dependents: Vec<String> = manifest
            .dependents(target.source, &target.project_id)
            .into_iter()
            .filter(|m| !m.is(target.source, &target.project_id))
            .map(|m| m.title.clone())
            .collect();
        if !dependents.is_empty() && !force {
            return Err(ModsError::RequiredBy {
                title: target.title,
                dependents,
            });
        }
        let left_unused = manifest.left_unused(target.source, &target.project_id);
        manifest.remove(target.source, &target.project_id);
        let mut removed = vec![target];
        let mut kept_unused = Vec::new();
        if unused {
            for m in left_unused {
                manifest.remove(m.source, &m.project_id);
                removed.push(m);
            }
        } else {
            kept_unused = left_unused;
        }
        let dir = self.mods_dir();
        for m in &removed {
            let path = dir.join(m.disk_name());
            match fs::remove_file(&path) {
                Ok(()) => {}
                Err(e) if e.kind() == io::ErrorKind::NotFound => {}
                Err(e) => return Err(io_err(&path)(e)),
            }
        }
        self.save_manifest(&manifest)?;
        Ok(Removed {
            mods: removed,
            kept_unused,
        })
    }
}

/// Have `dest` be the copy of `file` at `from`. Returns whether it is, which
/// it cannot be when `from` holds something else.
fn copy_verified(from: &Path, file: &ModFile, dest: &Path) -> bool {
    let is_that = |path: &Path| {
        let task = DownloadTask::new("", path).sha1(file.sha1.clone());
        ferrite_net::download::is_up_to_date(&task.size(file.size))
    };
    if is_that(dest) {
        return true;
    }
    if !is_that(from) {
        return false;
    }
    let mut tmp = dest.as_os_str().to_owned();
    tmp.push(".ferrite-part");
    let tmp = PathBuf::from(tmp);
    if fs::copy(from, &tmp).is_err() || !is_that(&tmp) || fs::rename(&tmp, dest).is_err() {
        let _ = fs::remove_file(&tmp);
        return false;
    }
    true
}

fn not_downloadable(m: &PlannedMod) -> ModsError {
    ModsError::NotDownloadable {
        title: m.project.title.clone(),
        source_name: m.project.source.name(),
        file_name: m.version.file.file_name.clone(),
        page_url: m.project.page_url.clone(),
    }
}

fn now_unix() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

/// Builds an [`InstallPlan`] against the current record.
struct Planner<'a> {
    manager: &'a ModManager,
    manifest: &'a ModManifest,
    plan: InstallPlan,
    /// Planned mods whose dependencies are not looked at yet.
    pending: VecDeque<usize>,
    /// The mods folder's jars plus the planned ones, by file name. Read
    /// on first use.
    index: Option<ModIndex>,
    /// What each downloaded cache file contains.
    scanned: HashMap<PathBuf, ScannedJar>,
    /// Cache files this plan downloaded.
    fetched: Vec<PathBuf>,
    /// Mod ids already looked up on the sources.
    looked_up: HashSet<String>,
    /// Most mods the plan may hold.
    limit: usize,
}

/// Outcome of looking a mod id up on the sources.
enum Lookup {
    Found(Box<(Project, ModVersion)>),
    NotFound {
        searched: Vec<ModSource>,
        not_searched: Vec<(ModSource, String)>,
    },
}

impl<'a> Planner<'a> {
    fn new(manager: &'a ModManager, manifest: &'a ModManifest) -> Self {
        Self {
            manager,
            manifest,
            plan: InstallPlan::default(),
            pending: VecDeque::new(),
            index: None,
            scanned: HashMap::new(),
            fetched: Vec::new(),
            looked_up: HashSet::new(),
            limit: MAX_PLAN,
        }
    }

    fn loader(&self) -> ModLoader {
        self.manager.target.loader
    }

    fn note(&mut self, note: String) {
        if !self.plan.notes.contains(&note) {
            self.plan.notes.push(note);
        }
    }

    /// The index of mod jars, reading the mods folder the first time.
    fn index(&mut self) -> &mut ModIndex {
        if self.index.is_none() {
            let dir = self.manager.mods_dir();
            let index = match crate::scan::scan_dir(&dir, self.loader()) {
                Ok((index, errors)) => {
                    for (file, e) in errors {
                        self.note(format!(
                            "could not read {file} to see which mods it contains: {e}"
                        ));
                    }
                    index
                }
                Err(e) => {
                    self.note(format!(
                        "could not read the mods folder {}: {e}",
                        dir.display()
                    ));
                    ModIndex::default()
                }
            };
            self.index = Some(index);
        }
        self.index.as_mut().expect("index was just set")
    }

    /// Download `version`'s file into the cache (unless a verified copy is
    /// there) and read its metadata. `None` when the file cannot be
    /// downloaded or read; a note says why.
    fn scan(&mut self, version: &ModVersion) -> Option<ScannedJar> {
        let file = &version.file;
        let path = self.manager.cache_path(version);
        if let Some(jar) = self.scanned.get(&path) {
            return Some(jar.clone());
        }
        let url = file.url.as_ref()?;
        if !is_safe_jar_name(&file.file_name) {
            return None;
        }
        let task = DownloadTask::new(url.clone(), &path)
            .sha1(file.sha1.clone())
            .size(file.size);
        // Without a checksum a cached copy cannot be trusted.
        if file.sha1.is_none() || !ferrite_net::download::is_up_to_date(&task) {
            let _ = fs::remove_file(&path);
            if let Err(e) = fs::create_dir_all(&self.manager.cache_dir) {
                self.note(format!(
                    "could not create {}: {e}",
                    self.manager.cache_dir.display()
                ));
                return None;
            }
            let result = self
                .manager
                .downloader
                .run(vec![task], &CancelToken::new(), &|_| {});
            if let Err(e) = result {
                self.note(format!(
                    "could not download {} to read which mods it needs: {e}",
                    file.file_name
                ));
                return None;
            }
            self.fetched.push(path.clone());
        }
        let jar = match crate::scan::read_jar(&path, self.loader()) {
            Ok(jar) => jar,
            Err(e) => {
                self.note(format!(
                    "could not read {} to see which mods it needs: {e}",
                    file.file_name
                ));
                ScannedJar::not_read(&e)
            }
        };
        self.scanned.insert(path, jar.clone());
        Some(jar)
    }

    /// Read planned mod `i` and put it into the index in place of the file
    /// it replaces.
    fn read_planned(&mut self, i: usize) {
        let version = self.plan.mods[i].version.clone();
        let title = self.plan.mods[i].project.title.clone();
        let jar = self.scan(&version).unwrap_or_default();
        let file = version.file.file_name.clone();
        let replaced = self.plan.mods[i]
            .replaces
            .as_ref()
            .map(|o| o.file_name.clone());
        let index = self.index();
        if let Some(old) = replaced {
            index.remove(&old);
            index.remove_off(&old);
        }
        let mut copies = Vec::new();
        for m in &jar.mods {
            if let Some(p) = index.provider_except(&m.id, &[&file]) {
                copies.push(format!(
                    "{title} contains the mod `{}`, which {} already provides; \
                     the loader refuses to start with two copies of a mod",
                    m.id, p.file
                ));
            }
        }
        index.insert(file, jar);
        for c in copies {
            self.note(c);
        }
    }

    /// Which file already provides every mod in `jar`, if any, in words. A
    /// file that could not be read counts as what it seems to be.
    fn already_provided(&mut self, jar: &ScannedJar) -> Option<String> {
        if !jar.is_mod() {
            return None;
        }
        let index = self.index();
        let mut out = None;
        for m in &jar.mods {
            let told = match index.provider(&m.id) {
                Some(p) => format!("{} already contains it", p.file),
                None => format!(
                    "{} seems to have it, but could not be read",
                    index.unread_with(&m.id).first()?
                ),
            };
            out.get_or_insert(told);
        }
        out
    }

    /// The jar that is switched off and has every mod of `jar`, if any.
    fn already_off(&mut self, jar: &ScannedJar) -> Option<String> {
        let index = self.index();
        let files = index.off_with(&jar.mods.first()?.id);
        files
            .into_iter()
            .find(|f| jar.mods.iter().all(|m| index.off_with(&m.id).contains(f)))
    }

    fn planned(&self, source: ModSource, project_id: &str) -> bool {
        self.plan
            .mods
            .iter()
            .any(|m| m.project.source == source && m.project.id == project_id)
    }

    fn add(
        &mut self,
        project: Project,
        version: ModVersion,
        explicit: bool,
        required_by: Option<String>,
    ) -> Result<Option<usize>> {
        if self.planned(project.source, &project.id) {
            return Ok(None);
        }
        let existing = self.manifest.get(project.source, &project.id);
        if let Some(old) = existing {
            let same = old.version_id == version.id && old.target == self.manager.target;
            let promote = explicit && !old.explicit;
            if same && !promote && self.file_is_intact(old) {
                if explicit && old.off {
                    self.switch_on(&old.file_name, None);
                }
                if !self.plan.unchanged.contains(old) {
                    self.plan.unchanged.push(old.clone());
                }
                return Ok(None);
            }
        }
        if self.plan.mods.len() >= self.limit {
            return Err(ModsError::PlanTooLarge(self.limit));
        }
        self.plan.mods.push(PlannedMod {
            unfit: !version.supports(&self.manager.target),
            project,
            version,
            explicit,
            replaces: existing.cloned(),
            required_by,
            needs: Vec::new(),
            off: false,
            from: None,
        });
        let i = self.plan.mods.len() - 1;
        self.pending.push_back(i);
        Ok(Some(i))
    }

    /// Leave planned mod `i` out of dependency resolution: it was asked
    /// for without its dependencies.
    fn skip_dependencies(&mut self, i: usize) {
        self.pending.retain(|&p| p != i);
    }

    fn file_is_intact(&self, m: &InstalledMod) -> bool {
        let task =
            DownloadTask::new("", self.manager.mods_dir().join(m.disk_name())).sha1(m.sha1.clone());
        ferrite_net::download::is_up_to_date(&task)
    }

    /// Have the jar `file`, which is switched off, go on, with the ones it
    /// needs that are off too. `by` is the mod that requires it.
    fn switch_on(&mut self, file: &str, by: Option<String>) {
        if self.is_switched_on(file) {
            return;
        }
        let recorded = self
            .manifest
            .mods
            .iter()
            .find(|m| m.file_name.eq_ignore_ascii_case(file));
        let jar = self
            .index()
            .off_jars()
            .iter()
            .find(|j| j.file.eq_ignore_ascii_case(file))
            .cloned();
        let own_name = jar
            .as_ref()
            .and_then(|j| j.jar.mods.first())
            .and_then(|m| m.name.clone());
        let title = recorded
            .map(|m| m.title.clone())
            .or(own_name)
            .unwrap_or_else(|| file.to_owned());
        self.plan.switch_on.push(SwitchedOn {
            file: file.to_owned(),
            title: title.clone(),
            required_by: by,
        });
        let mut needed: Vec<String> = recorded
            .into_iter()
            .flat_map(|m| {
                let others = self.manifest.mods.iter();
                others.filter(|d| d.off && m.depends_on(d.source, &d.project_id))
            })
            .map(|d| d.file_name.clone())
            .collect();
        if let Some(j) = jar {
            for r in &j.jar.requires {
                if self.index().provider(&r.id).is_none() {
                    needed.extend(self.index().off_with(&r.id).into_iter().next());
                }
            }
            self.index().insert(j.file, j.jar);
        }
        for file in needed {
            self.switch_on(&file, Some(title.clone()));
        }
    }

    fn is_switched_on(&self, file: &str) -> bool {
        self.plan
            .switch_on
            .iter()
            .any(|s| s.file.eq_ignore_ascii_case(file))
    }

    /// Switch the installed project on when it is off, for `parent`.
    fn needs_installed(&mut self, source: ModSource, project_id: &str, parent: &str) {
        let off = self.manifest.get(source, project_id).filter(|m| m.off);
        if let Some(m) = off.filter(|_| !self.planned(source, project_id)) {
            self.switch_on(&m.file_name, Some(parent.to_owned()));
        }
    }

    fn installed_or_planned(&self, source: ModSource, project_id: &str) -> bool {
        self.planned(source, project_id) || self.manifest.get(source, project_id).is_some()
    }

    /// Add required dependencies until nothing is missing: first those the
    /// sources declare, then those the planned jars declare.
    fn resolve_dependencies(&mut self, channel: Channel) -> Result<()> {
        loop {
            while !self.pending.is_empty() {
                // Read every jar waiting here before looking anything up,
                // so that one of them can stand in for a dependency of
                // another (the same mod from another source).
                let batch: Vec<usize> = self.pending.drain(..).collect();
                for &i in &batch {
                    self.read_planned(i);
                }
                for i in batch {
                    self.source_dependencies(i, channel)?;
                }
            }
            if !self.jar_dependencies(channel)? {
                return Ok(());
            }
        }
    }

    /// Dependencies of planned mod `i` that its source declares.
    fn source_dependencies(&mut self, i: usize, channel: Channel) -> Result<()> {
        let parent = self.plan.mods[i].project.title.clone();
        let source = self.plan.mods[i].project.source;
        let deps = self.plan.mods[i].version.dependencies.clone();
        for dep in deps {
            match dep.kind {
                DependencyKind::Required => {}
                DependencyKind::Optional => {
                    if !self.installed_or_planned(source, &dep.project_id) {
                        self.plan
                            .optional
                            .push((source, dep.project_id.clone(), parent.clone()));
                    }
                    continue;
                }
                DependencyKind::Incompatible | DependencyKind::Embedded => continue,
            }
            if self.installed_or_planned(source, &dep.project_id) {
                self.needs_installed(source, &dep.project_id, &parent);
                continue;
            }
            let m = self.manager;
            let project = m.call(source, |p| p.project(&dep.project_id))?;
            let pinned = match &dep.version_id {
                Some(v) => Some(m.call(source, |p| p.version(&project.id, v))?)
                    .filter(|v| v.supports(&m.target)),
                None => None,
            };
            let version = match pinned {
                Some(v) => v,
                None => match self.newest_for_dependency(&project, channel, &parent) {
                    // Nobody promised that this version works here.
                    Err(ModsError::NoCompatibleVersion { title, target, .. })
                        if self.plan.mods[i].unfit =>
                    {
                        self.note(format!(
                            "{parent} needs {title}, which has no version for {target}"
                        ));
                        continue;
                    }
                    found => found?,
                },
            };
            // The same mod may already be there from another source or
            // as a jar the user added.
            if let Some(jar) = self.scan(&version) {
                if let Some(file) = self.already_off(&jar) {
                    self.switch_on(&file, Some(parent.clone()));
                    continue;
                }
                if let Some(told) = self.already_provided(&jar) {
                    self.note(format!(
                        "{} (needed by {parent}) is not installed: {told}",
                        project.title
                    ));
                    continue;
                }
            }
            self.add(project, version, false, Some(parent.clone()))?;
        }
        Ok(())
    }

    /// The newest version of a dependency in `channel`, falling back to
    /// less stable ones with a note.
    fn newest_for_dependency(
        &mut self,
        project: &Project,
        channel: Channel,
        parent: &str,
    ) -> Result<ModVersion> {
        let m = self.manager;
        match m.newest(project, channel) {
            Ok(v) => Ok(v),
            Err(ModsError::NoCompatibleVersion { .. }) if channel != Channel::Alpha => {
                let v = m.newest(project, Channel::Alpha)?;
                self.note(format!(
                    "{} (needed by {parent}) has only {} versions for {}",
                    project.title, v.channel, m.target
                ));
                Ok(v)
            }
            Err(e) => Err(e),
        }
    }

    /// Mods that planned jars require and nothing provides: look each one
    /// up on the sources. Returns whether anything was added.
    fn jar_dependencies(&mut self, channel: Channel) -> Result<bool> {
        let loader = self.loader();
        let unmet = self.index().unmet(loader);
        let mut added = false;
        for u in unmet {
            let is_it = |file: &str| file.eq_ignore_ascii_case(&u.needed_by);
            let mut mods = self.plan.mods.iter();
            let mut jars = self.plan.jars.iter();
            let (title, source) = if let Some(m) = mods.find(|m| is_it(&m.version.file.file_name)) {
                (m.project.title.clone(), m.project.source)
            } else if let Some(j) = jars.find(|j| is_it(&j.file_name)) {
                (j.title.clone(), ModSource::Modrinth)
            } else {
                // Only the mods being installed get their needs filled.
                continue;
            };
            let r = &u.requirement;
            if let Some((file, version)) = &u.found {
                self.note(format!(
                    "{title} needs `{}` {}, but {file} has version {version}",
                    r.id, r.range
                ));
                continue;
            }
            if let Some(file) = self.index().off_with(&r.id).into_iter().next() {
                self.switch_on(&file, Some(title));
                continue;
            }
            if !u.unread.is_empty() {
                self.note(format!(
                    "{title} needs `{}` {}; {} seems to have it, but could not be read",
                    r.id,
                    r.range,
                    u.unread.join(", ")
                ));
                continue;
            }
            if let Some(missing) = self.plan.missing.iter_mut().find(|m| m.id == r.id) {
                if !missing.needed_by.contains(&title) {
                    missing.needed_by.push(title);
                }
                continue;
            }
            if !self.looked_up.insert(r.id.clone()) {
                continue;
            }
            match self.look_up(&r.id, source, channel) {
                Lookup::Found(found) => {
                    let (project, version) = *found;
                    if self.plan.mods.len() >= self.limit {
                        return Err(ModsError::PlanTooLarge(self.limit));
                    }
                    self.add(project, version, false, Some(title))?;
                    added = true;
                }
                Lookup::NotFound {
                    searched,
                    not_searched,
                } => self.plan.missing.push(MissingDependency {
                    id: r.id.clone(),
                    range: r.range.to_string(),
                    needed_by: vec![title],
                    searched,
                    not_searched,
                }),
            }
        }
        Ok(added)
    }

    /// Find a project whose jar contains the mod id `id`, on `first` and
    /// then on the other sources.
    fn look_up(&mut self, id: &str, first: ModSource, channel: Channel) -> Lookup {
        let mut sources = vec![first];
        for p in &self.manager.providers {
            if !sources.contains(&p.source()) {
                sources.push(p.source());
            }
        }
        let mut searched = Vec::new();
        let mut not_searched = Vec::new();
        for source in sources {
            match self.look_up_in(source, id, channel) {
                Ok(Some(found)) => return Lookup::Found(Box::new(found)),
                Ok(None) => searched.push(source),
                Err(reason) => not_searched.push((source, reason)),
            }
        }
        Lookup::NotFound {
            searched,
            not_searched,
        }
    }

    /// Try `id` (and `id` with `_` as `-`) as a project slug, then the
    /// first search results for `id`.
    fn look_up_in(
        &mut self,
        source: ModSource,
        id: &str,
        channel: Channel,
    ) -> Result<Option<(Project, ModVersion)>, String> {
        let m = self.manager;
        let provider = m.provider(source).map_err(|e| e.to_string())?;
        let mut tried = HashSet::new();
        let mut keys = vec![id.to_owned()];
        let dashed = id.replace('_', "-");
        if dashed != id {
            keys.push(dashed);
        }
        for key in keys {
            let project = match provider.project(&key) {
                Ok(p) => p,
                Err(ProviderError::NotFound(_)) => continue,
                Err(e) => return Err(e.to_string()),
            };
            if tried.insert(project.id.clone()) {
                if let Some(v) = self.candidate(&project, id, channel)? {
                    return Ok(Some((project, v)));
                }
            }
        }
        let mut query = SearchQuery::new(id, m.target.clone());
        query.limit = 10;
        let hits = provider.search(&query).map_err(|e| e.to_string())?.hits;
        let mut checked = 0;
        for project in hits {
            if checked == SEARCH_CANDIDATES {
                break;
            }
            if !tried.insert(project.id.clone()) {
                continue;
            }
            checked += 1;
            if let Some(v) = self.candidate(&project, id, channel)? {
                return Ok(Some((project, v)));
            }
        }
        Ok(None)
    }

    /// The newest fitting version of `project` if its jar contains mod id
    /// `id` (as its own mod, a provided id or a bundled mod).
    fn candidate(
        &mut self,
        project: &Project,
        id: &str,
        channel: Channel,
    ) -> Result<Option<ModVersion>, String> {
        if self.installed_or_planned(project.source, &project.id) {
            return Ok(None);
        }
        let m = self.manager;
        let versions = m
            .provider(project.source)
            .map_err(|e| e.to_string())?
            .versions(&project.id, &m.target)
            .map_err(|e| e.to_string())?;
        let Some(version) = pick_version(&versions, &m.target, channel)
            .or_else(|| pick_version(&versions, &m.target, Channel::Alpha))
            .cloned()
        else {
            return Ok(None);
        };
        let contains = self
            .scan(&version)
            .is_some_and(|jar| jar.ids().any(|i| i == id));
        if contains && version.channel > channel {
            self.note(format!(
                "{} has only {} versions for {}",
                project.title, version.channel, m.target
            ));
        }
        Ok(contains.then_some(version))
    }

    /// Record, for each planned mod, the other installed or planned
    /// projects that provide what its jar requires, so they are not
    /// removed as unused while it needs them.
    fn link_needs(&mut self) {
        let Some(index) = &self.index else { return };
        let builtin = builtin_ids(self.loader());
        let mut links = Vec::new();
        for (i, m) in self.plan.mods.iter().enumerate() {
            let file = &m.version.file.file_name;
            let Some(jar) = index.get(file) else { continue };
            let mut needs: Vec<ModRef> = Vec::new();
            for r in &jar.requires {
                if builtin.contains(&r.id.as_str()) {
                    continue;
                }
                let Some(p) = index.provider(&r.id) else {
                    continue;
                };
                if p.file.eq_ignore_ascii_case(file) {
                    continue;
                }
                let owner = self
                    .plan
                    .mods
                    .iter()
                    .find(|o| o.version.file.file_name.eq_ignore_ascii_case(p.file))
                    .map(|o| ModRef::new(o.project.source, o.project.id.clone()))
                    .or_else(|| {
                        self.manifest
                            .mods
                            .iter()
                            .find(|o| o.file_name.eq_ignore_ascii_case(p.file))
                            .map(|o| ModRef::new(o.source, o.project_id.clone()))
                    });
                let Some(owner) = owner else { continue };
                let declared = owner.source == m.project.source
                    && m.version
                        .required_dependencies()
                        .any(|d| d.project_id == owner.project_id);
                if !declared && !needs.contains(&owner) {
                    needs.push(owner);
                }
            }
            links.push((i, needs));
        }
        for (i, needs) in links {
            self.plan.mods[i].needs = needs;
        }
    }

    /// Delete cache files downloaded for candidates that were not taken.
    fn drop_unused_downloads(&mut self) {
        let keep: HashSet<PathBuf> = self
            .plan
            .mods
            .iter()
            .map(|m| self.manager.cache_path(&m.version))
            .collect();
        for path in self.fetched.drain(..) {
            if !keep.contains(&path) {
                let _ = fs::remove_file(path);
            }
        }
    }

    fn finish(mut self) -> Result<InstallPlan> {
        self.link_needs();
        self.drop_unused_downloads();
        self.plan.optional.retain(|(s, id, _)| {
            !self
                .plan
                .mods
                .iter()
                .any(|m| m.project.source == *s && &m.project.id == id)
        });
        self.plan.optional.dedup();
        self.check_incompatible()?;
        self.check_files()?;
        Ok(self.plan)
    }

    /// No planned mod may be incompatible with an installed or planned
    /// one.
    fn check_incompatible(&self) -> Result<()> {
        for m in &self.plan.mods {
            for dep in &m.version.dependencies {
                if dep.kind != DependencyKind::Incompatible {
                    continue;
                }
                let source = m.project.source;
                let other = self
                    .plan
                    .mods
                    .iter()
                    .find(|o| o.project.source == source && o.project.id == dep.project_id)
                    .map(|o| o.project.title.clone())
                    .or_else(|| {
                        self.manifest
                            .get(source, &dep.project_id)
                            .map(|o| o.title.clone())
                    });
                if let Some(other) = other {
                    return Err(ModsError::Incompatible {
                        title: m.project.title.clone(),
                        other,
                    });
                }
            }
        }
        Ok(())
    }

    /// Every file is downloadable, has a safe name, and does not clash
    /// with another mod's file or a file the user put there.
    fn check_files(&self) -> Result<()> {
        let dir = self.manager.mods_dir();
        let mut names: HashSet<String> = self
            .plan
            .jars
            .iter()
            .map(|j| j.file_name.to_ascii_lowercase())
            .collect();
        let leaves = |file: &str| {
            let mut leaving = self.plan.leaving.iter();
            leaving.any(|l| l.file.eq_ignore_ascii_case(file))
        };
        for m in &self.plan.mods {
            let file = &m.version.file;
            if !is_safe_jar_name(&file.file_name) {
                return Err(ModsError::UnsafeFileName {
                    title: m.project.title.clone(),
                    file_name: file.file_name.clone(),
                });
            }
            if m.by_hand_only() {
                return Err(not_downloadable(m));
            }
            if !names.insert(file.file_name.to_ascii_lowercase()) {
                return Err(ModsError::FileConflict {
                    file_name: file.file_name.clone(),
                    owner: "two mods of this install use the same name".into(),
                });
            }
            let owner = self.manifest.mods.iter().find(|o| {
                o.file_name.eq_ignore_ascii_case(&file.file_name)
                    && !o.is(m.project.source, &m.project.id)
            });
            if let Some(owner) = owner {
                // The owner may be replaced by this same plan under
                // another name; then the file is free.
                let replaced = self.plan.mods.iter().any(|p| {
                    p.project.source == owner.source
                        && p.project.id == owner.project_id
                        && !p
                            .version
                            .file
                            .file_name
                            .eq_ignore_ascii_case(&owner.file_name)
                });
                if !replaced && !leaves(&owner.file_name) {
                    return Err(ModsError::FileConflict {
                        file_name: file.file_name.clone(),
                        owner: format!("installed for {}", owner.title),
                    });
                }
            }
            let tracked = self
                .manifest
                .mods
                .iter()
                .any(|o| o.file_name.eq_ignore_ascii_case(&file.file_name));
            let there = [false, true]
                .map(|off| dir.join(disk_name(&file.file_name, off)))
                .into_iter()
                .find(|p| p.exists());
            if let Some(there) = there.filter(|_| !tracked && !leaves(&file.file_name)) {
                // A file the user placed there: keep it unless it is the
                // very same file.
                let same = file.sha1.is_some()
                    && ferrite_net::download::is_up_to_date(
                        &DownloadTask::new("", there).sha1(file.sha1.clone()),
                    );
                if !same {
                    return Err(ModsError::FileConflict {
                        file_name: file.file_name.clone(),
                        owner: "not installed by the launcher".into(),
                    });
                }
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests;
