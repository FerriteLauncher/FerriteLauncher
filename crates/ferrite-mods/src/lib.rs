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
//!    downloaded.
//! 2. [`ModManager::apply`] downloads every file with checksum checks,
//!    and only when all of them arrived removes replaced files and writes
//!    the record.
//!
//! The record of installed mods ([`ModManifest`]) is kept in
//! `<game dir>/ferrite-mods.json`. Jar files in `mods/` that the record
//! does not list are the user's own and are never changed or deleted.

use std::collections::{HashSet, VecDeque};
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};

use ferrite_download::{CancelToken, DownloadError, DownloadTask, Downloader, Progress};
pub use ferrite_mod::{
    Channel, Dependency, DependencyKind, InstalledMod, ManifestError, ModFile, ModLoader,
    ModManifest, ModProvider, ModSource, ModVersion, Project, ProviderError, SearchPage,
    SearchQuery, Target, is_safe_jar_name, pick_version,
};

/// File name of the installed-mods record inside the game directory.
pub const MANIFEST_FILE: &str = "ferrite-mods.json";
/// Most mods one plan may contain (guards against dependency loops).
pub const MAX_PLAN: usize = 128;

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
    #[error("more than {MAX_PLAN} mods would be installed at once")]
    PlanTooLarge,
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
    /// A specific version (a file id on CurseForge); the newest fitting
    /// one when `None`.
    pub version: Option<String>,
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
}

impl InstallPlan {
    pub fn is_empty(&self) -> bool {
        self.mods.is_empty()
    }
}

/// A newer version of an installed mod.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Update {
    pub installed: InstalledMod,
    pub latest: ModVersion,
}

/// What [`ModManager::remove`] removed.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Removed {
    pub mods: Vec<InstalledMod>,
}

/// Mods of one game directory, for one target.
pub struct ModManager {
    game_dir: PathBuf,
    target: Target,
    providers: Vec<Arc<dyn ModProvider>>,
    downloader: Downloader,
}

impl ModManager {
    pub fn new(
        game_dir: impl Into<PathBuf>,
        target: Target,
        providers: Vec<Arc<dyn ModProvider>>,
        downloader: Downloader,
    ) -> Self {
        Self {
            game_dir: game_dir.into(),
            target,
            providers,
            downloader,
        }
    }

    pub fn target(&self) -> &Target {
        &self.target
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

    /// Search one source for mods that fit the target.
    pub fn search(
        &self,
        source: ModSource,
        text: &str,
        limit: u32,
        offset: u32,
    ) -> Result<SearchPage> {
        let mut query = SearchQuery::new(text, self.target.clone());
        query.limit = limit;
        query.offset = offset;
        self.call(source, |p| p.search(&query))
    }

    /// Compatible versions of a project, newest first.
    pub fn versions(&self, source: ModSource, project: &str) -> Result<(Project, Vec<ModVersion>)> {
        let project = self.call(source, |p| p.project(project))?;
        let mut versions = self.call(source, |p| p.versions(&project.id, &self.target))?;
        versions.sort_by(|a, b| b.published.cmp(&a.published));
        Ok((project, versions))
    }

    /// The record of installed mods (empty when there is none yet).
    pub fn manifest(&self) -> Result<ModManifest> {
        let path = self.manifest_path();
        let bytes = match fs::read(&path) {
            Ok(b) => b,
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(ModManifest::default()),
            Err(e) => return Err(io_err(&path)(e)),
        };
        let manifest: ModManifest =
            serde_json::from_slice(&bytes).map_err(|e| ModsError::BadManifest {
                path: path.clone(),
                message: e.to_string(),
            })?;
        manifest
            .validate()
            .map_err(|error| ModsError::Manifest { path, error })?;
        Ok(manifest)
    }

    fn save_manifest(&self, manifest: &ModManifest) -> Result<()> {
        let path = self.manifest_path();
        let mut bytes = serde_json::to_vec_pretty(manifest).expect("manifest serializes");
        bytes.push(b'\n');
        fs::create_dir_all(&self.game_dir).map_err(io_err(&self.game_dir))?;
        let tmp = path.with_extension("json.tmp");
        fs::write(&tmp, &bytes).map_err(io_err(&tmp))?;
        fs::rename(&tmp, &path).map_err(io_err(&path))
    }

    /// `.jar` files in the mods folder that the record does not list
    /// (added by hand or by another tool).
    pub fn untracked_files(&self) -> Result<Vec<String>> {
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
        let manifest = self.manifest()?;
        let source = request.source;
        let project = self.call(source, |p| p.project(&request.project))?;
        let version = match &request.version {
            Some(id) => {
                let v = self.call(source, |p| p.version(&project.id, id))?;
                if !v.supports(&self.target) {
                    return Err(ModsError::WrongTarget {
                        title: project.title,
                        version: v.version_number,
                        target: self.target.clone(),
                    });
                }
                v
            }
            None => self.newest(&project, request.channel)?,
        };
        let mut planner = Planner::new(self, &manifest);
        planner.add(project, version, true, None)?;
        if request.dependencies {
            planner.resolve_dependencies(request.channel)?;
        }
        planner.finish()
    }

    /// Installed mods with a newer fitting version, or that were picked
    /// for another target. Each mod keeps its own release channel.
    pub fn check_updates(&self) -> Result<Vec<Update>> {
        let manifest = self.manifest()?;
        let mut out = Vec::new();
        for m in &manifest.mods {
            let versions = self.call(m.source, |p| p.versions(&m.project_id, &self.target))?;
            let Some(latest) = pick_version(&versions, &self.target, m.channel) else {
                continue;
            };
            if latest.id != m.version_id || m.target != self.target {
                out.push(Update {
                    installed: m.clone(),
                    latest: latest.clone(),
                });
            }
        }
        Ok(out)
    }

    /// Plan updating the given updates (from [`Self::check_updates`]),
    /// with any new required dependencies.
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
            };
            planner.add(project, u.latest.clone(), u.installed.explicit, None)?;
        }
        planner.resolve_dependencies(Channel::Release)?;
        planner.finish()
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
    /// run created are deleted again when one fails.
    pub fn apply(
        &self,
        plan: &InstallPlan,
        cancel: &CancelToken,
        on_progress: &(dyn Fn(&Progress) + Sync),
    ) -> Result<Vec<InstalledMod>> {
        if plan.mods.is_empty() {
            return Ok(Vec::new());
        }
        let mut manifest = self.manifest()?;
        let dir = self.mods_dir();
        fs::create_dir_all(&dir).map_err(io_err(&dir))?;
        let mut tasks = Vec::new();
        let mut created = Vec::new();
        for m in &plan.mods {
            let file = &m.version.file;
            // Checked again here in case the plan was built by hand.
            if !is_safe_jar_name(&file.file_name) {
                return Err(ModsError::UnsafeFileName {
                    title: m.project.title.clone(),
                    file_name: file.file_name.clone(),
                });
            }
            let url = file.url.clone().ok_or_else(|| not_downloadable(m))?;
            let dest = dir.join(&file.file_name);
            if !dest.exists() {
                created.push(dest.clone());
            }
            tasks.push(
                DownloadTask::new(url, dest)
                    .sha1(file.sha1.clone())
                    .size(file.size),
            );
        }
        if let Err(e) = self.downloader.run(tasks, cancel, on_progress) {
            for path in created {
                let _ = fs::remove_file(path);
            }
            return Err(e.into());
        }

        let now = now_unix();
        let mut installed = Vec::new();
        for m in &plan.mods {
            let mut entry = InstalledMod::new(&m.project, &m.version, &self.target, m.explicit);
            entry.installed_at = now;
            if let Some(old) = manifest.get(entry.source, &entry.project_id) {
                entry.explicit |= old.explicit;
                if entry.slug.is_none() {
                    entry.slug = old.slug.clone();
                }
                entry.extra = old.extra.clone();
                if !old.file_name.eq_ignore_ascii_case(&entry.file_name) {
                    let old_path = dir.join(&old.file_name);
                    match fs::remove_file(&old_path) {
                        Ok(()) => {}
                        Err(e) if e.kind() == io::ErrorKind::NotFound => {}
                        Err(e) => return Err(io_err(&old_path)(e)),
                    }
                }
            }
            manifest.upsert(entry.clone());
            installed.push(entry);
        }
        self.save_manifest(&manifest)?;
        Ok(installed)
    }

    /// Remove the installed mod named by `key` (project id, slug, title or
    /// file name), optionally limited to one source. A mod that others
    /// require is only removed with `force`. With `orphans`, dependencies
    /// that nothing needs any more are removed too.
    pub fn remove(
        &self,
        key: &str,
        source: Option<ModSource>,
        force: bool,
        orphans: bool,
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
        let mut removed = vec![target];
        manifest.remove(removed[0].source, &removed[0].project_id);
        if orphans {
            loop {
                let next: Vec<InstalledMod> = manifest.orphans().into_iter().cloned().collect();
                if next.is_empty() {
                    break;
                }
                for m in next {
                    manifest.remove(m.source, &m.project_id);
                    removed.push(m);
                }
            }
        }
        let dir = self.mods_dir();
        for m in &removed {
            let path = dir.join(&m.file_name);
            match fs::remove_file(&path) {
                Ok(()) => {}
                Err(e) if e.kind() == io::ErrorKind::NotFound => {}
                Err(e) => return Err(io_err(&path)(e)),
            }
        }
        self.save_manifest(&manifest)?;
        Ok(Removed { mods: removed })
    }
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
}

impl<'a> Planner<'a> {
    fn new(manager: &'a ModManager, manifest: &'a ModManifest) -> Self {
        Self {
            manager,
            manifest,
            plan: InstallPlan::default(),
            pending: VecDeque::new(),
        }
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
    ) -> Result<()> {
        if self.planned(project.source, &project.id) {
            return Ok(());
        }
        let existing = self.manifest.get(project.source, &project.id);
        if let Some(old) = existing {
            let same = old.version_id == version.id && old.target == self.manager.target;
            let promote = explicit && !old.explicit;
            if same && !promote && self.file_is_intact(old) {
                self.plan.unchanged.push(old.clone());
                return Ok(());
            }
        }
        if self.plan.mods.len() >= MAX_PLAN {
            return Err(ModsError::PlanTooLarge);
        }
        self.plan.mods.push(PlannedMod {
            project,
            version,
            explicit,
            replaces: existing.cloned(),
            required_by,
        });
        self.pending.push_back(self.plan.mods.len() - 1);
        Ok(())
    }

    fn file_is_intact(&self, m: &InstalledMod) -> bool {
        let task =
            DownloadTask::new("", self.manager.mods_dir().join(&m.file_name)).sha1(m.sha1.clone());
        ferrite_download::is_up_to_date(&task)
    }

    fn installed_or_planned(&self, source: ModSource, project_id: &str) -> bool {
        self.planned(source, project_id) || self.manifest.get(source, project_id).is_some()
    }

    fn resolve_dependencies(&mut self, channel: Channel) -> Result<()> {
        while let Some(i) = self.pending.pop_front() {
            let parent = self.plan.mods[i].project.title.clone();
            let source = self.plan.mods[i].project.source;
            let deps = self.plan.mods[i].version.dependencies.clone();
            for dep in deps {
                match dep.kind {
                    DependencyKind::Required => {}
                    DependencyKind::Optional => {
                        if !self.installed_or_planned(source, &dep.project_id) {
                            self.plan.optional.push((
                                source,
                                dep.project_id.clone(),
                                parent.clone(),
                            ));
                        }
                        continue;
                    }
                    DependencyKind::Incompatible | DependencyKind::Embedded => continue,
                }
                if self.installed_or_planned(source, &dep.project_id) {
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
                    None => match m.newest(&project, channel) {
                        Ok(v) => v,
                        Err(ModsError::NoCompatibleVersion { .. }) if channel != Channel::Alpha => {
                            let v = m.newest(&project, Channel::Alpha)?;
                            self.plan.notes.push(format!(
                                "{} (needed by {parent}) has only {} versions for {}",
                                project.title, v.channel, m.target
                            ));
                            v
                        }
                        Err(e) => return Err(e),
                    },
                };
                self.add(project, version, false, Some(parent.clone()))?;
            }
        }
        Ok(())
    }

    fn finish(mut self) -> Result<InstallPlan> {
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
        let mut names = HashSet::new();
        for m in &self.plan.mods {
            let file = &m.version.file;
            if !is_safe_jar_name(&file.file_name) {
                return Err(ModsError::UnsafeFileName {
                    title: m.project.title.clone(),
                    file_name: file.file_name.clone(),
                });
            }
            if file.url.is_none() {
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
                if !replaced {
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
            if !tracked && dir.join(&file.file_name).exists() {
                // A file the user placed there: keep it unless it is the
                // very same file.
                let same = file.sha1.is_some()
                    && ferrite_download::is_up_to_date(
                        &DownloadTask::new("", dir.join(&file.file_name)).sha1(file.sha1.clone()),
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
