//! Resource packs and shader packs in one game directory.
//!
//! A [`PackManager`] works on `<game dir>/resourcepacks` and
//! `<game dir>/shaderpacks` for one Minecraft version and a set of
//! [`PackProvider`]s. Like mods, installing is two steps so a front end can
//! show what will happen first: [`PackManager::plan_add`] /
//! [`PackManager::plan_update`] pick versions and check file names, and
//! [`PackManager::apply`] downloads every file with checksum checks and
//! only then updates the record.
//!
//! The record of installed packs ([`PackManifest`]) is kept in
//! `<game dir>/.ferrite/packs.json`. Other `.zip` files and folders in the
//! pack folders are the user's own (added by hand, by
//! [`PackManager::add_local`], or by a modpack): they are listed but never
//! changed, and only removed when the user names one exactly.
//!
//! What a pack is, whichever source it comes from, is in [`model`];
//! [`options`] switches packs on and off in the game's own settings.

mod contents;
pub mod model;
pub mod options;

use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};

pub use contents::check_contents;
use ferrite_net::download::{
    CancelToken, DownloadError, DownloadTask, Downloader, Progress, file_sha1,
};
use ferrite_tree::{Step, Tree, TreeError};
pub use model::{
    Channel, InstalledPack, ManifestError, ModSource, ModVersion, PackKind, PackManifest,
    PackProvider, PackQuery, Project, ProviderError, SearchPage, is_safe_pack_name,
    pick_pack_version,
};

/// File name of the installed-packs record inside the game directory.
pub const MANIFEST_FILE: &str = ".ferrite/packs.json";
/// Longest name given to a pack, without a number and `.zip` behind it.
const MAX_STEM_BYTES: usize = 180;

#[derive(Debug, thiserror::Error)]
pub enum PacksError {
    /// The source's error already names the source and what was asked.
    #[error("{error}")]
    Provider {
        source_name: &'static str,
        error: ProviderError,
    },
    #[error("{0} is not available (no provider set up)")]
    NoProvider(ModSource),
    #[error("{title} has no {channel} or more stable version{}", for_game(.game_version))]
    NoCompatibleVersion {
        title: String,
        game_version: Option<String>,
        channel: Channel,
    },
    #[error("version {version} of {title} is not a {kind}{}", for_game(.game_version))]
    WrongVersion {
        title: String,
        version: String,
        kind: PackKind,
        game_version: Option<String>,
    },
    #[error(
        "the author of {title} does not allow downloads outside {source_name}; \
         download {file_name} yourself{} and put it into the {folder} folder",
        page_url.as_deref().map(|u| format!(" from {u}")).unwrap_or_default()
    )]
    NotDownloadable {
        title: String,
        source_name: &'static str,
        file_name: String,
        folder: &'static str,
        page_url: Option<String>,
    },
    #[error("{title} names an unsafe file {file_name:?}; it was not installed")]
    UnsafeFileName { title: String, file_name: String },
    #[error("{file_name} already exists in the {folder} folder ({owner}); remove it first")]
    FileConflict {
        file_name: String,
        folder: &'static str,
        owner: String,
    },
    #[error("no installed {kind} matches {key:?}")]
    NotInstalled { kind: PackKind, key: String },
    #[error("{key:?} matches several installed packs: {}; name the source or use the project id", matches.join(", "))]
    Ambiguous { key: String, matches: Vec<String> },
    #[error(
        "{name} in the {folder} folder is a folder; remove it by hand if you no longer want it"
    )]
    LocalFolder { name: String, folder: &'static str },
    #[error("{0} is not a .zip file; resource packs and shader packs are added as .zip files")]
    NotAZip(PathBuf),
    #[error("{0:?} cannot be used as a file name in the pack folder")]
    UnsafeLocalName(String),
    #[error("invalid installed-packs file {path}: {message}")]
    BadManifest { path: PathBuf, message: String },
    #[error("installed-packs file {path}: {error}")]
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
    #[error("the pack {name:?} was not added: {error}")]
    NotAdded {
        name: String,
        #[source]
        error: TreeError,
    },
}

fn for_game(game_version: &Option<String>) -> String {
    game_version
        .as_deref()
        .map(|g| format!(" for Minecraft {g}"))
        .unwrap_or_default()
}

type Result<T, E = PacksError> = std::result::Result<T, E>;

fn io_err(path: &Path) -> impl FnOnce(io::Error) -> PacksError + '_ {
    move |error| PacksError::Io {
        path: path.to_owned(),
        error,
    }
}

/// What to add.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AddRequest {
    pub kind: PackKind,
    pub source: ModSource,
    /// Project id or slug.
    pub project: String,
    /// A specific version id; the newest fitting one when `None`.
    pub version: Option<String>,
    /// Least stable versions to accept.
    pub channel: Channel,
    /// Take versions made for any Minecraft version, not only the
    /// profile's. The record then keeps to any version on updates too.
    pub any_version: bool,
}

impl AddRequest {
    pub fn new(kind: PackKind, source: ModSource, project: impl Into<String>) -> Self {
        Self {
            kind,
            source,
            project: project.into(),
            version: None,
            channel: Channel::Release,
            any_version: false,
        }
    }
}

/// One pack a plan installs.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PlannedPack {
    pub kind: PackKind,
    pub project: Project,
    pub version: ModVersion,
    /// The Minecraft version to record (see [`InstalledPack::game_version`]).
    pub game_version: Option<String>,
    /// The record it replaces, for an update or a reinstall.
    pub replaces: Option<InstalledPack>,
}

/// What [`PackManager::apply`] will do.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PackPlan {
    pub packs: Vec<PlannedPack>,
    /// Already installed in the planned version, with the file in place.
    pub unchanged: Vec<InstalledPack>,
}

impl PackPlan {
    pub fn is_empty(&self) -> bool {
        self.packs.is_empty()
    }
}

/// A newer fitting version of an installed pack.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PackUpdate {
    pub installed: InstalledPack,
    pub latest: ModVersion,
}

/// Result of [`PackManager::check_updates`].
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct UpdateCheck {
    pub updates: Vec<PackUpdate>,
    /// Packs picked for another Minecraft version that have no version for
    /// the profile's one.
    pub no_fit: Vec<InstalledPack>,
}

/// A file or folder in a pack folder that the record does not list.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LocalPack {
    pub kind: PackKind,
    pub name: String,
    pub is_dir: bool,
}

/// What [`PackManager::remove`] removed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RemovedPack {
    // Boxed: an installed record is several times the size of a local file.
    Recorded(Box<InstalledPack>),
    Local(LocalPack),
}

/// What [`PackManager::add_local`] did.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LocalAdd {
    pub file_name: String,
    /// Why the file may not work as this kind of pack, if it looks wrong.
    pub warning: Option<String>,
}

/// A pack that somebody has as a zip file, inside one, or as a folder.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FoundPack {
    /// What the pack holds, with its `pack.mcmeta` or `shaders` at the top.
    pub tree: Tree,
    /// The zip file is the pack, and can be copied as it is.
    pub is_whole_zip: bool,
}

/// Resource packs and shader packs of one game directory.
pub struct PackManager {
    game_dir: PathBuf,
    game_version: String,
    providers: Vec<Arc<dyn PackProvider>>,
    downloader: Downloader,
}

impl PackManager {
    pub fn new(
        game_dir: impl Into<PathBuf>,
        game_version: impl Into<String>,
        providers: Vec<Arc<dyn PackProvider>>,
        downloader: Downloader,
    ) -> Self {
        Self {
            game_dir: game_dir.into(),
            game_version: game_version.into(),
            providers,
            downloader,
        }
    }

    /// The Minecraft version packs are picked for.
    pub fn game_version(&self) -> &str {
        &self.game_version
    }

    pub fn game_dir(&self) -> &Path {
        &self.game_dir
    }

    /// The folder of `kind` in the game directory.
    pub fn dir(&self, kind: PackKind) -> PathBuf {
        self.game_dir.join(kind.folder())
    }

    pub fn manifest_path(&self) -> PathBuf {
        self.game_dir.join(MANIFEST_FILE)
    }

    fn game_filter(&self, any_version: bool) -> Option<String> {
        (!any_version).then(|| self.game_version.clone())
    }

    fn call<T>(
        &self,
        source: ModSource,
        f: impl FnOnce(&dyn PackProvider) -> Result<T, ProviderError>,
    ) -> Result<T> {
        let provider = self
            .providers
            .iter()
            .find(|p| p.source() == source)
            .ok_or(PacksError::NoProvider(source))?;
        f(provider.as_ref()).map_err(|error| PacksError::Provider {
            source_name: source.name(),
            error,
        })
    }

    /// Search one source for packs of `kind` (for the profile's Minecraft
    /// version unless `any_version`).
    pub fn search(
        &self,
        kind: PackKind,
        source: ModSource,
        text: &str,
        limit: u32,
        offset: u32,
        any_version: bool,
    ) -> Result<SearchPage> {
        let mut query = PackQuery::new(kind, text, self.game_filter(any_version));
        query.limit = limit;
        query.offset = offset;
        self.call(source, |p| p.search_packs(&query))
    }

    /// Fitting versions of a project, newest first.
    pub fn versions(
        &self,
        kind: PackKind,
        source: ModSource,
        project: &str,
        any_version: bool,
    ) -> Result<(Project, Vec<ModVersion>)> {
        let project = self.call(source, |p| p.pack_project(kind, project))?;
        let game = self.game_filter(any_version);
        let mut versions = self.call(source, |p| {
            p.pack_versions(kind, &project.id, game.as_deref())
        })?;
        versions.sort_by(|a, b| b.published.cmp(&a.published));
        Ok((project, versions))
    }

    /// The record of installed packs (empty when there is none yet).
    pub fn manifest(&self) -> Result<PackManifest> {
        read_manifest(&self.game_dir)
    }

    fn save_manifest(&self, manifest: &PackManifest) -> Result<()> {
        write_manifest(&self.game_dir, manifest)
    }

    /// `.zip` files and folders in the folder of `kind` that the record
    /// does not list, sorted by name. Hidden entries and the files Iris
    /// keeps its per-pack settings in (`<pack>.txt`) are left out.
    pub fn local_packs(&self, kind: PackKind) -> Result<Vec<LocalPack>> {
        let manifest = self.manifest()?;
        let dir = self.dir(kind);
        let entries = match fs::read_dir(&dir) {
            Ok(e) => e,
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
            Err(e) => return Err(io_err(&dir)(e)),
        };
        let mut out = Vec::new();
        for entry in entries {
            let entry = entry.map_err(io_err(&dir))?;
            let name = entry.file_name().to_string_lossy().into_owned();
            if name.starts_with('.') || manifest.by_file(kind, &name).is_some() {
                continue;
            }
            let is_dir = entry.file_type().map_err(io_err(&dir))?.is_dir();
            if is_dir || name.to_ascii_lowercase().ends_with(".zip") {
                out.push(LocalPack { kind, name, is_dir });
            }
        }
        out.sort_by(|a, b| a.name.cmp(&b.name));
        Ok(out)
    }

    /// Plan adding one pack.
    pub fn plan_add(&self, request: &AddRequest) -> Result<PackPlan> {
        self.plan_add_many(std::slice::from_ref(request))
    }

    /// Plan adding several packs at once, as one plan: two packs that
    /// would write the same file are refused before anything is
    /// downloaded. A request for a pack that an earlier one already names
    /// is ignored.
    pub fn plan_add_many(&self, requests: &[AddRequest]) -> Result<PackPlan> {
        let manifest = self.manifest()?;
        let mut plan = PackPlan::default();
        for request in requests {
            let kind = request.kind;
            let source = request.source;
            let project = self.call(source, |p| p.pack_project(kind, &request.project))?;
            let planned = |p: &PlannedPack| {
                p.kind == kind && p.project.source == source && p.project.id == project.id
            };
            let unchanged = |p: &InstalledPack| {
                p.kind == kind && p.source == source && p.project_id == project.id
            };
            if plan.packs.iter().any(planned) || plan.unchanged.iter().any(unchanged) {
                continue;
            }
            let game = self.game_filter(request.any_version);
            let version = match &request.version {
                Some(id) => {
                    let v = self.call(source, |p| p.pack_version(&project.id, id))?;
                    if !kind.accepts(&v, game.as_deref()) {
                        return Err(PacksError::WrongVersion {
                            title: project.title,
                            version: v.version_number,
                            kind,
                            game_version: game,
                        });
                    }
                    v
                }
                None => self.newest(kind, &project, game.as_deref(), request.channel)?,
            };
            self.push(&manifest, &mut plan, kind, project, version, game)?;
        }
        Ok(plan)
    }

    fn newest(
        &self,
        kind: PackKind,
        project: &Project,
        game: Option<&str>,
        channel: Channel,
    ) -> Result<ModVersion> {
        let versions = self.call(project.source, |p| p.pack_versions(kind, &project.id, game))?;
        pick_pack_version(&versions, kind, game, channel)
            .cloned()
            .ok_or_else(|| PacksError::NoCompatibleVersion {
                title: project.title.clone(),
                game_version: game.map(str::to_owned),
                channel,
            })
    }

    /// Add `version` to `plan` after checking its file, or note that it is
    /// already installed.
    fn push(
        &self,
        manifest: &PackManifest,
        plan: &mut PackPlan,
        kind: PackKind,
        project: Project,
        version: ModVersion,
        game_version: Option<String>,
    ) -> Result<()> {
        let file = &version.file;
        if !is_safe_pack_name(&file.file_name) {
            return Err(PacksError::UnsafeFileName {
                title: project.title,
                file_name: file.file_name.clone(),
            });
        }
        let replaces = manifest.get(kind, project.source, &project.id).cloned();
        if let Some(old) = &replaces {
            if old.version_id == version.id
                && old.game_version == game_version
                && self.dir(kind).join(&old.file_name).is_file()
            {
                plan.unchanged.push(old.clone());
                return Ok(());
            }
        }
        if file.url.is_none() {
            return Err(PacksError::NotDownloadable {
                title: project.title,
                source_name: project.source.name(),
                file_name: file.file_name.clone(),
                folder: kind.folder(),
                page_url: project.page_url,
            });
        }
        let replaced_file = replaces.as_ref().map(|r| r.file_name.as_str());
        let same_name = |name: &str| name.eq_ignore_ascii_case(&file.file_name);
        if !replaced_file.is_some_and(same_name) {
            let owner = if let Some(other) = manifest.by_file(kind, &file.file_name) {
                Some(format!("installed for {}", other.title))
            } else if plan
                .packs
                .iter()
                .any(|p| p.kind == kind && same_name(&p.version.file.file_name))
            {
                Some("planned for another pack".to_owned())
            } else if self.dir(kind).join(&file.file_name).exists() {
                Some("added by hand".to_owned())
            } else {
                None
            };
            if let Some(owner) = owner {
                return Err(PacksError::FileConflict {
                    file_name: file.file_name.clone(),
                    folder: kind.folder(),
                    owner,
                });
            }
        }
        plan.packs.push(PlannedPack {
            kind,
            project,
            version,
            game_version,
            replaces,
        });
        Ok(())
    }

    /// Installed packs (of `kind`, or of both kinds) with a newer fitting
    /// version, or picked for another Minecraft version. Each keeps its
    /// own release channel, and a pack added for any Minecraft version
    /// stays that way.
    pub fn check_updates(&self, kind: Option<PackKind>) -> Result<UpdateCheck> {
        let manifest = self.manifest()?;
        let mut out = UpdateCheck::default();
        for p in &manifest.packs {
            if kind.is_some_and(|k| k != p.kind) {
                continue;
            }
            let game = p.game_version.as_ref().map(|_| self.game_version.as_str());
            let versions = self.call(p.source, |s| s.pack_versions(p.kind, &p.project_id, game))?;
            let Some(latest) = pick_pack_version(&versions, p.kind, game, p.channel) else {
                if p.game_version
                    .as_deref()
                    .is_some_and(|g| g != self.game_version)
                {
                    out.no_fit.push(p.clone());
                }
                continue;
            };
            if latest.id != p.version_id || p.game_version.as_deref() != game {
                out.updates.push(PackUpdate {
                    installed: p.clone(),
                    latest: latest.clone(),
                });
            }
        }
        Ok(out)
    }

    /// Plan the given updates (from [`Self::check_updates`]).
    pub fn plan_update(&self, updates: &[PackUpdate]) -> Result<PackPlan> {
        let manifest = self.manifest()?;
        let mut plan = PackPlan::default();
        for u in updates {
            let i = &u.installed;
            let project = Project {
                source: i.source,
                id: i.project_id.clone(),
                slug: i.slug.clone(),
                title: i.title.clone(),
                summary: String::new(),
                author: None,
                downloads: 0,
                page_url: None,
                icon_url: i.icon_url.clone(),
                server: None,
            };
            let game = i.game_version.as_ref().map(|_| self.game_version.clone());
            self.push(
                &manifest,
                &mut plan,
                i.kind,
                project,
                u.latest.clone(),
                game,
            )?;
        }
        Ok(plan)
    }

    /// Download everything in `plan`, then update the record. Nothing is
    /// recorded or removed unless every download succeeded; files this
    /// run created are deleted again when one fails.
    pub fn apply(
        &self,
        plan: &PackPlan,
        cancel: &CancelToken,
        on_progress: &(dyn Fn(&Progress) + Sync),
    ) -> Result<Vec<InstalledPack>> {
        if plan.packs.is_empty() {
            return Ok(Vec::new());
        }
        let mut manifest = self.manifest()?;
        let mut tasks = Vec::new();
        let mut created = Vec::new();
        for p in &plan.packs {
            let file = &p.version.file;
            // Checked again here in case the plan was built by hand.
            if !is_safe_pack_name(&file.file_name) {
                return Err(PacksError::UnsafeFileName {
                    title: p.project.title.clone(),
                    file_name: file.file_name.clone(),
                });
            }
            let url = file
                .url
                .clone()
                .ok_or_else(|| PacksError::NotDownloadable {
                    title: p.project.title.clone(),
                    source_name: p.project.source.name(),
                    file_name: file.file_name.clone(),
                    folder: p.kind.folder(),
                    page_url: p.project.page_url.clone(),
                })?;
            let dir = self.dir(p.kind);
            fs::create_dir_all(&dir).map_err(io_err(&dir))?;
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
        for p in &plan.packs {
            let mut entry =
                InstalledPack::new(p.kind, &p.project, &p.version, p.game_version.clone());
            entry.installed_at = now;
            if let Some(old) = manifest.get(p.kind, entry.source, &entry.project_id) {
                if entry.slug.is_none() {
                    entry.slug = old.slug.clone();
                }
                entry.extra = old.extra.clone();
                if !old.file_name.eq_ignore_ascii_case(&entry.file_name) {
                    remove_file(&self.dir(p.kind).join(&old.file_name))?;
                }
            }
            manifest.upsert(entry.clone());
            installed.push(entry);
        }
        self.save_manifest(&manifest)?;
        Ok(installed)
    }

    /// Remove the installed pack of `kind` named by `key` (project id,
    /// slug, title or file name), optionally limited to one source. When
    /// no recorded pack matches, a `.zip` file in the folder whose name is
    /// exactly `key` is removed instead.
    pub fn remove(
        &self,
        kind: PackKind,
        key: &str,
        source: Option<ModSource>,
    ) -> Result<RemovedPack> {
        let mut manifest = self.manifest()?;
        let found: Vec<InstalledPack> = manifest
            .find(kind, key, source)
            .into_iter()
            .cloned()
            .collect();
        match found.as_slice() {
            [one] => {
                manifest.remove(kind, one.source, &one.project_id);
                remove_file(&self.dir(kind).join(&one.file_name))?;
                self.save_manifest(&manifest)?;
                Ok(RemovedPack::Recorded(Box::new(one.clone())))
            }
            [] => {
                let local = self
                    .local_packs(kind)?
                    .into_iter()
                    .find(|l| l.name == key)
                    .ok_or_else(|| PacksError::NotInstalled {
                        kind,
                        key: key.to_owned(),
                    })?;
                if local.is_dir {
                    return Err(PacksError::LocalFolder {
                        name: local.name,
                        folder: kind.folder(),
                    });
                }
                remove_file(&self.dir(kind).join(&local.name))?;
                Ok(RemovedPack::Local(local))
            }
            many => Err(PacksError::Ambiguous {
                key: key.to_owned(),
                matches: many
                    .iter()
                    .map(|p| format!("{} ({} {})", p.title, p.source.key(), p.project_id))
                    .collect(),
            }),
        }
    }

    /// Copy a `.zip` file from disk into the folder of `kind`, under its
    /// own name. It is not recorded: it counts as added by hand. An
    /// existing file of that name is never replaced.
    pub fn add_local(&self, kind: PackKind, path: &Path) -> Result<LocalAdd> {
        let name = path
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default();
        if !name.to_ascii_lowercase().ends_with(".zip") || !path.is_file() {
            return Err(PacksError::NotAZip(path.to_owned()));
        }
        if !is_safe_pack_name(&name) {
            return Err(PacksError::UnsafeLocalName(name));
        }
        let dir = self.dir(kind);
        let dest = dir.join(&name);
        let manifest = self.manifest()?;
        if dest.exists() || manifest.by_file(kind, &name).is_some() {
            let owner = manifest
                .by_file(kind, &name)
                .map(|p| format!("installed for {}", p.title))
                .unwrap_or_else(|| "added earlier".to_owned());
            return Err(PacksError::FileConflict {
                file_name: name,
                folder: kind.folder(),
                owner,
            });
        }
        let warning = check_contents(path, kind);
        self.put(kind, &name, |tmp| {
            fs::copy(path, tmp).map(drop).map_err(io_err(path))
        })?;
        Ok(LocalAdd {
            file_name: name,
            warning,
        })
    }

    /// Have `write` make the file `name` in the folder of `kind`. It is there
    /// once all of it is written.
    fn put(
        &self,
        kind: PackKind,
        name: &str,
        write: impl FnOnce(&Path) -> Result<()>,
    ) -> Result<()> {
        let dir = self.dir(kind);
        let dest = dir.join(name);
        fs::create_dir_all(&dir).map_err(io_err(&dir))?;
        let tmp = dir.join(format!(".{name}.ferrite-part"));
        let _ = fs::remove_file(&tmp);
        write(&tmp)
            .and_then(|()| fs::rename(&tmp, &dest).map_err(io_err(&dest)))
            .inspect_err(|_| {
                let _ = fs::remove_file(&tmp);
            })
    }

    /// The file in the folder of `kind` with the very contents of the file
    /// `path`.
    pub fn same_file(&self, kind: PackKind, path: &Path) -> Result<Option<String>> {
        let dir = self.dir(kind);
        let size = fs::metadata(path).map_err(io_err(path))?.len();
        let is_long = |e: &fs::DirEntry| e.metadata().is_ok_and(|m| m.is_file() && m.len() == size);
        let entries = fs::read_dir(&dir).into_iter().flatten().flatten();
        let mut sha1 = None;
        for entry in entries.filter(is_long) {
            if sha1.is_none() {
                sha1 = Some(file_sha1(path).map_err(io_err(path))?);
            }
            let name = entry.file_name().to_string_lossy().into_owned();
            if !name.starts_with('.') && file_sha1(&entry.path()).ok() == sha1 {
                return Ok(Some(name));
            }
        }
        Ok(None)
    }

    /// The file name for `pack` in the folder of `kind`, and whether it is
    /// the pack's own and no other than that.
    pub fn name_for(&self, kind: PackKind, pack: &FoundPack) -> Result<(String, bool)> {
        let path = pack.tree.path();
        let own = match pack.tree.is_zip() {
            true => path.file_stem(),
            false => path.file_name(),
        };
        let own = safe_stem(&own.unwrap_or_default().to_string_lossy());
        let manifest = self.manifest()?;
        let dir = self.dir(kind);
        let mut taken = Vec::new();
        for entry in fs::read_dir(&dir).into_iter().flatten().flatten() {
            taken.push(entry.file_name().to_string_lossy().to_lowercase());
        }
        let is_free = |name: &String| {
            !taken.contains(&name.to_lowercase()) && manifest.by_file(kind, name).is_none()
        };
        let first = format!("{own}.zip");
        if is_free(&first) {
            return Ok((first, true));
        }
        let mut numbered = (2..).map(|n| format!("{own} ({n}).zip"));
        let name = numbered.find(is_free).expect("some number is free");
        Ok((name, false))
    }

    /// Put `pack` into the folder of `kind`, always as a zip file, and give
    /// the name it got. Like [`PackManager::add_local`], it counts as added
    /// by hand and replaces nothing.
    pub fn add_found(&self, kind: PackKind, pack: &FoundPack, step: Step<'_>) -> Result<String> {
        let (name, _) = self.name_for(kind, pack)?;
        let path = pack.tree.path();
        self.put(kind, &name, |tmp| match pack.is_whole_zip {
            true => fs::copy(path, tmp).map(drop).map_err(io_err(path)),
            false => pack
                .tree
                .zip_to(tmp, step)
                .map_err(|error| PacksError::NotAdded {
                    name: name.clone(),
                    error,
                }),
        })?;
        Ok(name)
    }
}

/// `name` without what a file name may not have.
fn safe_stem(name: &str) -> String {
    let is_safe = |name: &str| is_safe_pack_name(&format!("{name}.zip"));
    let is_bad = |c: char| !is_safe(&format!("x{c}x"));
    let mut safe = String::new();
    for c in name.trim().chars() {
        if safe.len() + c.len_utf8() > MAX_STEM_BYTES {
            break;
        }
        safe.push(if is_bad(c) { '_' } else { c });
    }
    let safe = safe.trim_end();
    match is_safe(safe) {
        true => safe.to_owned(),
        false => format!("pack {}", safe.trim_matches(['.', ' ']))
            .trim_end()
            .to_owned(),
    }
}

fn remove_file(path: &Path) -> Result<()> {
    match fs::remove_file(path) {
        Ok(()) => Ok(()),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(io_err(path)(e)),
    }
}

/// The record of installed packs of a game directory (empty when there is
/// none yet), checked before use.
pub fn read_manifest(game_dir: &Path) -> Result<PackManifest> {
    let path = game_dir.join(MANIFEST_FILE);
    let Some(bytes) = ferrite_notes::read(game_dir, MANIFEST_FILE).map_err(io_err(&path))? else {
        return Ok(PackManifest::default());
    };
    let manifest: PackManifest =
        serde_json::from_slice(&bytes).map_err(|e| PacksError::BadManifest {
            path: path.clone(),
            message: e.to_string(),
        })?;
    manifest
        .validate()
        .map_err(|error| PacksError::Manifest { path, error })?;
    Ok(manifest)
}

/// Write the record of installed packs.
pub fn write_manifest(game_dir: &Path, manifest: &PackManifest) -> Result<()> {
    let mut bytes = serde_json::to_vec_pretty(manifest).expect("manifest serializes");
    bytes.push(b'\n');
    ferrite_notes::write(game_dir, MANIFEST_FILE, &bytes)
        .map_err(io_err(&game_dir.join(MANIFEST_FILE)))
}

fn now_unix() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

#[cfg(test)]
mod tests;
