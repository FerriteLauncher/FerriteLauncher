//! Importing modpacks (Modrinth `.mrpack` files and CurseForge modpack
//! zips) as new profiles.
//!
//! [`Launcher::open_modpack`] gets the pack (a local file, or the newest
//! or a chosen version from Modrinth or CurseForge), [`Launcher::plan_modpack`]
//! looks up what it needs, and [`Launcher::import_modpack`] creates a
//! profile with the pack's Minecraft and loader version and installs the
//! pack into the profile's own, empty game directory. The game itself is
//! installed at the first launch (or with `prepare_profile`), as for any
//! profile.

use std::fs;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};

use ferrite_modpack::Runs;
use ferrite_modpack::import::{
    Downloads, FillReport, Filling, ImportEvent, ImportOptions, ImportPlan, Limits, PackArchive,
    PackRecord, Sources,
};
use ferrite_modpack::installed::{
    AddPlan, Added, Contents, LastUpdate, LoaderChange, PackRecords, PackUndo, RemovePlan, Take,
    UpdatePlan, Updated, plan_add, target_text,
};
use ferrite_mods::model::{
    Channel, ModSource, ModVersion, Project, ProviderError, SearchPage, ShownVersions, Target,
};
use ferrite_mods::{ModManager, ModsError};
use ferrite_net::download::{CancelToken, DownloadTask, Downloader};
use ferrite_profile::memory::{java_decides, most_that_fits};
use ferrite_profile::{GameDir, HeapSource, MEMORY_RANGE_MB, Profile, ProfileEdit};
use ferrite_sources::ModpackQuery;
use ferrite_sources::curseforge::CurseForge;
use ferrite_sources::details::ProjectDetails;
use ferrite_sources::modrinth::Modrinth;

use crate::{Launcher, LauncherError};

pub use ferrite_modpack::import::{
    BlockedFile, ImportError as ModpackError, LeftOut, LeftOutReason, PackFile, PackFormat,
    PackInfo, PackLoader, PackPath, RECORD_FILE as MODPACK_RECORD_FILE, Side as PackSide,
};

/// The memory a new profile gets for a pack, see
/// [`Launcher::memory_for_pack`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PackMemory {
    /// The default for all profiles is enough.
    Default { mb: u32 },
    /// An amount of its own; `less` than is recommended when the computer
    /// has not enough.
    Own { mb: u32, less: bool },
}

/// Where a pack comes from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PackSource {
    /// A `.mrpack` or CurseForge modpack zip on disk.
    File(PathBuf),
    /// A Modrinth modpack by project id or slug; `version` is a version
    /// id or version number (the newest release when `None`).
    Modrinth {
        project: String,
        version: Option<String>,
    },
    /// A CurseForge modpack by project id or slug; `file` is a file id
    /// (the newest release when `None`).
    CurseForge {
        project: String,
        file: Option<String>,
    },
}

impl PackSource {
    /// A pack at one of the sources, its newest version.
    pub fn newest(source: ModSource, project: impl Into<String>) -> Self {
        Self::at(source, project.into(), None)
    }

    /// One version (or file) of a pack, by its id.
    pub fn version(source: ModSource, project: impl Into<String>, version: String) -> Self {
        Self::at(source, project.into(), Some(version))
    }

    fn at(source: ModSource, project: String, version: Option<String>) -> Self {
        match source {
            ModSource::Modrinth => PackSource::Modrinth { project, version },
            ModSource::CurseForge => PackSource::CurseForge {
                project,
                file: version,
            },
        }
    }
}

/// A version of a pack of a directory that is newer than the one it has.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ModpackUpdate {
    /// See [`PackRecord::key`].
    pub key: String,
    pub source: ModSource,
    pub project_id: String,
    pub name: String,
    /// The version that is there.
    pub from: Option<String>,
    pub latest: ModVersion,
    /// It is for the Minecraft version and loader that the directory has.
    pub fits: bool,
}

/// The newer version of the pack of `record` in `versions`, if there is one
/// among those that `shown` shows. One that fits `target` comes before a
/// later one that does not.
fn newer_pack(
    record: &PackRecord,
    versions: Vec<ModVersion>,
    target: &Target,
    shown: ShownVersions,
) -> Option<ModpackUpdate> {
    let there = record.version_id.as_ref();
    let since = there.and_then(|id| versions.iter().find(|v| v.id == *id));
    let since = since.map(|v| v.published.clone());
    let newer = versions.into_iter().filter(|v| {
        v.channel <= shown.channel
            && Some(&v.id) != there
            && since.as_ref().is_none_or(|s| v.published > *s)
            && (shown.unfit || fits(v, target))
    });
    let latest = newer.max_by_key(|v| (fits(v, target), v.published.clone()))?;
    Some(ModpackUpdate {
        key: record.key(),
        source: record.format.source(),
        project_id: record.project_id.clone()?,
        name: record.name.clone(),
        from: record.version.clone(),
        fits: fits(&latest, target),
        latest,
    })
}

/// The pack that `text` names: the address of its page, or
/// `modrinth:<slug>` or `curseforge:<slug>`.
pub fn pack_reference(text: &str) -> Option<(ModSource, String)> {
    let text = text.trim();
    let slug = |s: &str| {
        let s = s.split(['/', '?', '#']).next().unwrap_or_default();
        let plain = |c: char| c.is_ascii_alphanumeric() || "-_.!@$()`+,\"'".contains(c);
        (!s.is_empty() && s.chars().all(plain)).then(|| s.to_owned())
    };
    if let Some((name, project)) = text.split_once(':') {
        let source = [ModSource::Modrinth, ModSource::CurseForge]
            .into_iter()
            .find(|s| s.key().eq_ignore_ascii_case(name));
        if let Some(source) = source {
            return Some((source, slug(project.trim())?));
        }
    }
    let address = text.strip_prefix("https://").unwrap_or(text);
    let address = address.strip_prefix("www.").unwrap_or(address);
    for (page, source) in [
        ("modrinth.com/modpack/", ModSource::Modrinth),
        ("curseforge.com/minecraft/modpacks/", ModSource::CurseForge),
    ] {
        if let Some(rest) = address.strip_prefix(page) {
            return Some((source, slug(rest)?));
        }
    }
    None
}

/// Whether a version of a pack is for `target`. Not every file on
/// CurseForge names its loader.
fn fits(version: &ModVersion, target: &Target) -> bool {
    let unnamed = version.loaders.is_empty();
    let game = version.game_versions.contains(&target.game_version);
    version.supports(target) || (unnamed && game)
}

/// A pack ready to be planned and imported. A pack downloaded from a
/// source is deleted again when this is dropped.
pub struct OpenedPack {
    pub archive: PackArchive,
    /// The project at the source, for packs fetched from one.
    pub project: Option<Project>,
    /// The version (Modrinth) or file (CurseForge) that was fetched.
    pub version: Option<ModVersion>,
    temp: Option<PathBuf>,
}

impl Drop for OpenedPack {
    fn drop(&mut self) {
        if let Some(path) = &self.temp {
            let _ = fs::remove_file(path);
        }
    }
}

/// The newest version for `target` (any when `None`) at least as stable as a
/// release, or the newest of any channel when there is no release.
fn newest<'a>(versions: &'a [ModVersion], target: Option<&Target>) -> Option<&'a ModVersion> {
    let pick = |max: Channel| {
        versions
            .iter()
            .filter(|v| v.channel <= max && target.is_none_or(|t| fits(v, t)))
            .max_by(|a, b| a.published.cmp(&b.published))
    };
    pick(Channel::Release).or_else(|| pick(Channel::Alpha))
}

/// What to say when [`newest`] finds nothing.
fn no_version(title: &str, target: Option<&Target>) -> LauncherError {
    let Some(target) = target else {
        return not_found(format!("a version of the modpack {title}"));
    };
    let wanted = target_text(&target.game_version, Some(target.loader.name()));
    let pack = title.to_owned();
    ModpackError::NoVersion { pack, wanted }.into()
}

fn not_found(what: String) -> LauncherError {
    LauncherError::Modpack(ModpackError::Provider(ProviderError::NotFound(what)))
}

impl Launcher {
    pub(crate) fn modrinth(&self) -> Modrinth {
        Modrinth::with_url(self.client.clone(), &self.config.mod_endpoints.modrinth_url)
    }

    pub(crate) fn curseforge(&self) -> CurseForge {
        let e = &self.config.mod_endpoints;
        CurseForge::with_url(
            self.client.clone(),
            &e.curseforge_url,
            e.curseforge_api_key.clone(),
        )
    }

    /// The long description, links and pictures of a mod, modpack, resource
    /// pack or shader (by its project id).
    pub fn project_details(
        &self,
        source: ModSource,
        id: &str,
    ) -> Result<ProjectDetails, LauncherError> {
        let details = match source {
            ModSource::Modrinth => self.modrinth().details(id),
            ModSource::CurseForge => self.curseforge().details(id),
        };
        let source_name = source.name();
        Ok(details.map_err(|error| ModsError::Provider { source_name, error })?)
    }

    /// Modpacks at `source` that match `query`. A text that is the address of
    /// a pack's page finds that pack, whatever else `query` asks for.
    pub fn search_modpacks(
        &self,
        source: ModSource,
        query: &ModpackQuery,
    ) -> Result<SearchPage, LauncherError> {
        if let Some((source, project)) = pack_reference(&query.text) {
            return Ok(SearchPage {
                hits: vec![self.modpack_project(source, &project)?],
                total: Some(1),
            });
        }
        let page = match source {
            ModSource::Modrinth => self.modrinth().search_modpacks(query),
            ModSource::CurseForge => self.curseforge().search_modpacks(query),
        };
        Ok(page.map_err(ModpackError::from)?)
    }

    /// A modpack by its id or slug at `source`.
    pub fn modpack_project(&self, source: ModSource, id: &str) -> Result<Project, LauncherError> {
        let project = match source {
            ModSource::Modrinth => self.modrinth().modpack(id),
            ModSource::CurseForge => self.curseforge().modpack(id),
        };
        Ok(project.map_err(ModpackError::from)?)
    }

    /// The versions of a modpack (by its project id) that can be imported.
    fn modpack_versions(
        &self,
        source: ModSource,
        project_id: &str,
    ) -> Result<Vec<ModVersion>, LauncherError> {
        let versions = match source {
            ModSource::Modrinth => self.modrinth().modpack_versions(project_id),
            ModSource::CurseForge => self.curseforge().modpack_files(project_id),
        };
        Ok(versions.map_err(ModpackError::from)?)
    }

    /// The modpacks of the directory of `mods` that have a newer version, and
    /// why some could not be looked up. One that was added from a file is not
    /// in it: nothing says where it came from.
    pub fn check_modpacks(
        &self,
        mods: &ModManager,
    ) -> Result<(Vec<ModpackUpdate>, Vec<LauncherError>), LauncherError> {
        let records = PackRecords::read(mods.game_dir())?;
        let (mut updates, mut failed) = (Vec::new(), Vec::new());
        for record in records.iter() {
            let Some(id) = &record.project_id else {
                continue;
            };
            match self.modpack_versions(record.format.source(), id) {
                Ok(versions) => {
                    updates.extend(newer_pack(record, versions, mods.target(), mods.shown()))
                }
                Err(e) => failed.push(e),
            }
        }
        Ok((updates, failed))
    }

    /// The versions of a modpack for `target` (all when `None`), the newest
    /// first.
    pub fn modpack_versions_for(
        &self,
        source: ModSource,
        project_id: &str,
        target: Option<&Target>,
    ) -> Result<Vec<ModVersion>, LauncherError> {
        let mut versions = self.modpack_versions(source, project_id)?;
        versions.retain(|v| target.is_none_or(|t| fits(v, t)));
        versions.sort_by(|a, b| b.published.cmp(&a.published));
        Ok(versions)
    }

    /// The version of a modpack that [`Self::open_modpack`] takes for
    /// `target`.
    pub fn modpack_version_for(
        &self,
        source: ModSource,
        project_id: &str,
        target: &Target,
    ) -> Result<Option<ModVersion>, LauncherError> {
        let versions = self.modpack_versions(source, project_id)?;
        Ok(newest(&versions, Some(target)).cloned())
    }

    /// Get the pack and read its index. A pack from a source is
    /// downloaded (checked against the published SHA-1) into the
    /// launcher's temporary directory first. Without a version in `source`
    /// it is the newest, of those for `target` when it is given.
    pub fn open_modpack(
        &self,
        source: &PackSource,
        target: Option<&Target>,
        cancel: &CancelToken,
        on_progress: &(dyn Fn(&ferrite_net::download::Progress) + Sync),
    ) -> Result<OpenedPack, LauncherError> {
        let (project, version) = match source {
            PackSource::File(path) => {
                return Ok(OpenedPack {
                    archive: PackArchive::open(path)?,
                    project: None,
                    version: None,
                    temp: None,
                });
            }
            PackSource::Modrinth { project, version } => {
                let project = self.modpack_project(ModSource::Modrinth, project)?;
                let versions = self.modpack_versions(ModSource::Modrinth, &project.id)?;
                let chosen = match version {
                    Some(v) => versions
                        .iter()
                        .find(|x| &x.id == v || &x.version_number == v)
                        .ok_or_else(|| {
                            not_found(format!("version {v:?} of the modpack {}", project.title))
                        })?,
                    None => newest(&versions, target)
                        .ok_or_else(|| no_version(&project.title, target))?,
                };
                let chosen = chosen.clone();
                (project, chosen)
            }
            PackSource::CurseForge { project, file } => {
                let project = self.modpack_project(ModSource::CurseForge, project)?;
                let chosen = match file {
                    Some(id) => {
                        use ferrite_mods::model::ModProvider;
                        self.curseforge()
                            .version(&project.id, id)
                            .map_err(ModpackError::from)?
                    }
                    None => {
                        let files = self.modpack_versions(ModSource::CurseForge, &project.id)?;
                        newest(&files, target)
                            .ok_or_else(|| no_version(&project.title, target))?
                            .clone()
                    }
                };
                if chosen.file.url.is_none() {
                    return Err(LauncherError::PackNotDownloadable {
                        title: project.title.clone(),
                        page_url: project.page_url.clone(),
                    });
                }
                (project, chosen)
            }
        };
        let url = version
            .file
            .url
            .clone()
            .ok_or_else(|| not_found(format!("a download of the modpack {}", project.title)))?;
        let dir = self.layout.temp_dir().join("modpacks");
        let name: String = format!("{}-{}", project.id, version.id)
            .chars()
            .filter(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_'))
            .take(100)
            .collect();
        let path = dir.join(format!("{name}.zip"));
        Downloader::new(self.client.clone())
            .run(
                vec![
                    DownloadTask::new(url, &path)
                        .sha1(version.file.sha1.clone())
                        .size(version.file.size),
                ],
                cancel,
                on_progress,
            )
            .map_err(|e| LauncherError::Modpack(e.into()))?;
        let archive = match PackArchive::open(&path) {
            Ok(a) => a,
            Err(e) => {
                let _ = fs::remove_file(&path);
                return Err(e.into());
            }
        };
        Ok(OpenedPack {
            archive,
            project: Some(project),
            version: Some(version),
            temp: Some(path),
        })
    }

    /// Look up what the pack needs and decide what to install into a
    /// profile of its own.
    pub fn plan_modpack(
        &self,
        pack: &mut OpenedPack,
        skip_optional: bool,
    ) -> Result<ImportPlan, LauncherError> {
        self.plan_modpack_for(Runs::Client, pack, skip_optional)
    }

    fn plan_modpack_for(
        &self,
        runs: Runs,
        pack: &mut OpenedPack,
        skip_optional: bool,
    ) -> Result<ImportPlan, LauncherError> {
        let e = &self.config.mod_endpoints;
        let mut options = ImportOptions {
            skip_optional,
            extra_origins: Vec::new(),
            runs,
        };
        // A Modrinth mirror may serve the files of the packs it serves.
        if e.modrinth_url != ferrite_sources::modrinth::API_URL {
            options
                .extra_origins
                .extend(ferrite_modpack::import::url_origin(&e.modrinth_url));
        }
        let (modrinth, curseforge) = (self.modrinth(), self.curseforge());
        let sources = Sources {
            modrinth: &modrinth,
            curseforge: &curseforge,
        };
        let mut plan = ferrite_modpack::import::plan(
            &mut pack.archive,
            &sources,
            &options,
            &Limits::default(),
        )?;
        plan.project_id = pack.project.as_ref().map(|p| p.id.clone());
        plan.version_id = pack.version.as_ref().map(|v| v.id.clone());
        plan.page_url = pack.project.as_ref().and_then(|p| p.page_url.clone());
        plan.icon_url = pack.project.as_ref().and_then(|p| p.icon_url.clone());
        Ok(plan)
    }

    /// Look up what the pack needs to be added to `mods`, the mods of a
    /// profile or, with [`Runs::Server`], those of its server.
    pub fn plan_modpack_add(
        &self,
        runs: Runs,
        pack: &mut OpenedPack,
        mods: &ModManager,
        skip_optional: bool,
    ) -> Result<AddPlan, LauncherError> {
        let plan = self.plan_modpack_for(runs, pack, skip_optional)?;
        Ok(plan_add(plan, mods)?)
    }

    /// Add the pack to `mods`. Nothing that is there is replaced, and when
    /// it fails, nothing is left behind.
    pub fn add_modpack(
        &self,
        pack: &mut OpenedPack,
        plan: &AddPlan,
        mods: &ModManager,
        cancel: &CancelToken,
        on_event: &(dyn Fn(ImportEvent) + Sync),
    ) -> Result<Added, LauncherError> {
        // Two can be added at a time, to a profile and to its server.
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let name = format!(
            "{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        );
        let staging = self.layout.temp_dir().join("modpack-add").join(name);
        let downloader = Downloader::new(self.client.clone()).concurrency(self.config.concurrency);
        Ok(ferrite_modpack::installed::add(
            &mut pack.archive,
            plan,
            mods,
            &staging,
            &downloader,
            &Limits::default(),
            cancel,
            on_event,
        )?)
    }

    /// Take a pack out of the profile, as `plan` says. Its resource packs
    /// and shaders are no longer looked for either.
    pub fn remove_modpack(
        &self,
        profile: &Profile,
        mods: &ModManager,
        plan: &RemovePlan,
    ) -> Result<(), LauncherError> {
        ferrite_modpack::installed::remove(mods, plan)?;
        for (kind, file) in &plan.packs {
            self.forget_pack(profile, *kind, file)?;
        }
        Ok(())
    }

    /// Where the last update of a modpack is kept, to undo it.
    fn pack_keep(&self, profile: &Profile, runs: Runs) -> PathBuf {
        let name = match runs {
            Runs::Client => "modpack",
            Runs::Server => "server-modpack",
        };
        self.layout.mod_update_dir(&profile.id).join(name)
    }

    fn mods_that(&self, profile: &Profile, runs: Runs) -> Result<ModManager, LauncherError> {
        match runs {
            Runs::Client => self.mods(profile),
            Runs::Server => self.server_mods(profile),
        }
    }

    /// Get the version `version` of the pack `key` (see [`PackRecord::key`])
    /// and find out what putting it in the place of the one that is there
    /// changes. To tell what the user changed, that one is downloaded again.
    pub fn plan_modpack_update(
        &self,
        runs: Runs,
        profile: &Profile,
        key: &str,
        version: &str,
        cancel: &CancelToken,
        on_progress: &(dyn Fn(&ferrite_net::download::Progress) + Sync),
    ) -> Result<(OpenedPack, UpdatePlan), LauncherError> {
        let mods = self.mods_that(profile, runs)?;
        let records = PackRecords::read(mods.game_dir())?;
        let record = records.get(key);
        let record = record.ok_or_else(|| ModpackError::NoSuchPack(key.to_owned()))?;
        let source = record.format.source();
        let project = record.project_id.clone();
        let project = project.ok_or_else(|| ModpackError::FromFile(record.name.clone()))?;
        let skip_optional = !record.left_out.is_empty();
        let get = |version: &str| {
            let source = PackSource::version(source, project.clone(), version.to_owned());
            let mut pack = self.open_modpack(&source, None, cancel, on_progress)?;
            let plan = self.plan_modpack_for(runs, &mut pack, skip_optional)?;
            let limits = Limits::default();
            let contents = Contents::new(&mut pack.archive, plan, &limits, cancel)?;
            Ok::<_, LauncherError>((pack, contents))
        };
        let (pack, new) = get(version)?;
        // Say what cannot be done before getting another pack.
        ferrite_modpack::installed::check_target(&new.import, mods.target())?;
        let old = match record.version_id.as_deref().map(get) {
            Some(Ok((_, old))) => Some(old),
            _ if cancel.is_cancelled() => return Err(ModpackError::Cancelled.into()),
            // It may be gone. The plan tells that something is not known.
            Some(Err(_)) | None => None,
        };
        let mut plan = ferrite_modpack::installed::plan_update(&mods, key, new, old)?;
        // A profile with another loader version than the pack had goes on
        // with that one.
        let own = profile.loader.as_ref().and_then(|l| l.version.clone());
        let follows = |l: &LoaderChange| {
            runs == Runs::Client && own.is_some() && own == l.from && l.to.is_some()
        };
        plan.loader = plan.loader.filter(follows);
        Ok((pack, plan))
    }

    /// Do what `plan` says. When it fails, everything is as it was.
    #[allow(clippy::too_many_arguments)]
    pub fn update_modpack(
        &self,
        runs: Runs,
        profile: &Profile,
        pack: &mut OpenedPack,
        plan: &UpdatePlan,
        take: Take,
        cancel: &CancelToken,
        on_event: &(dyn Fn(ImportEvent) + Sync),
    ) -> Result<Updated, LauncherError> {
        let mods = self.mods_that(profile, runs)?;
        let staging = self.layout.temp_dir().join("modpack-update");
        let staging = staging.join(format!("{}-{runs:?}", profile.id));
        let downloader = Downloader::new(self.client.clone()).concurrency(self.config.concurrency);
        let updated = ferrite_modpack::installed::update(
            &mut pack.archive,
            plan,
            take,
            &mods,
            &staging,
            &self.pack_keep(profile, runs),
            &downloader,
            &Limits::default(),
            cancel,
            on_event,
        )?;
        self.after_pack_change(runs, profile, &mods, &updated.renamed, plan.loader.as_ref())?;
        Ok(updated)
    }

    /// The last update of a modpack of the profile, if it can be undone or
    /// made again.
    pub fn last_modpack_update(
        &self,
        runs: Runs,
        profile: &Profile,
    ) -> Result<Option<LastUpdate>, LauncherError> {
        let mods = self.mods_that(profile, runs)?;
        let keep = self.pack_keep(profile, runs);
        Ok(ferrite_modpack::installed::last_update(&mods, &keep)?)
    }

    /// What undoing the last update of a modpack of the profile, or making
    /// it again, does. `None` when there is none.
    pub fn plan_modpack_undo(
        &self,
        runs: Runs,
        profile: &Profile,
    ) -> Result<Option<PackUndo>, LauncherError> {
        let mods = self.mods_that(profile, runs)?;
        let keep = self.pack_keep(profile, runs);
        let mut undo = ferrite_modpack::installed::plan_undo(&mods, &keep)?;
        if let Some(undo) = &mut undo {
            let own = profile.loader.as_ref().and_then(|l| l.version.clone());
            undo.loader = undo.loader.take().filter(|l| l.from == own);
        }
        Ok(undo)
    }

    pub fn undo_modpack_update(
        &self,
        runs: Runs,
        profile: &Profile,
        plan: &PackUndo,
    ) -> Result<(), LauncherError> {
        let mods = self.mods_that(profile, runs)?;
        ferrite_modpack::installed::undo(&mods, plan, &self.pack_keep(profile, runs))?;
        self.after_pack_change(runs, profile, &mods, &plan.renamed, plan.loader.as_ref())
    }

    /// Remember how the game went with the modpacks of `profile`, for the
    /// update of one that is kept.
    pub fn modpack_update_ran(
        &self,
        profile: &Profile,
        run: ferrite_mods::undo::UpdateRun,
    ) -> Result<(), LauncherError> {
        let keep = self.pack_keep(profile, Runs::Client);
        Ok(ferrite_modpack::installed::update_ran(&keep, run)?)
    }

    /// What goes with other files of a pack: the settings that name resource
    /// packs and shaders, and the loader version of the profile.
    fn after_pack_change(
        &self,
        runs: Runs,
        profile: &Profile,
        mods: &ModManager,
        renamed: &[(ferrite_packs::model::PackKind, String, Option<String>)],
        loader: Option<&LoaderChange>,
    ) -> Result<(), LauncherError> {
        if runs == Runs::Server {
            return Ok(());
        }
        // An earlier update of single mods can only be undone when they are
        // still there.
        mods.mods_put_back()?;
        for (kind, old, new) in renamed {
            match new {
                Some(new) => self.rename_pack(profile, *kind, old, new)?,
                None => self.forget_pack(profile, *kind, old)?,
            }
        }
        if let Some(loader) = loader {
            let edit = ProfileEdit {
                loader_version: Some(loader.to.clone()),
                ..ProfileEdit::default()
            };
            self.profiles().update(&profile.id, &edit)?;
        }
        Ok(())
    }

    /// The directories of a profile that packs can be in: its game
    /// directory, and that of its server.
    fn pack_dirs(&self, profile: &Profile) -> [PathBuf; 2] {
        [
            profile.game_dir_path(&self.layout),
            self.layout.server_dir(&profile.id),
        ]
    }

    /// The memory a new profile gets for a pack whose author recommends
    /// `recommended_mb`: the default for all profiles when that is enough,
    /// otherwise what is recommended, as far as this computer has it.
    pub fn memory_for_pack(&self, recommended_mb: u32) -> PackMemory {
        let (least, most) = MEMORY_RANGE_MB;
        let fits = self.config.computer_memory_mb.map_or(most, most_that_fits);
        let mb = recommended_mb.min(fits).clamp(least, most);
        match self.config.default_memory_mb {
            Some(default) if default >= mb => PackMemory::Default { mb: default },
            _ => PackMemory::Own {
                mb,
                less: mb < recommended_mb,
            },
        }
    }

    /// How much memory the game of `profile` or its server may use now, if
    /// that is known. It is an estimate when Java decides.
    pub fn memory_now(&self, profile: &Profile, runs: Runs) -> Option<u32> {
        let (max_mb, java) = match runs {
            Runs::Client => {
                let heap = profile.heap(self.config.default_memory_mb);
                if heap.source == HeapSource::Arguments {
                    return None;
                }
                (heap.max_mb, heap.source == HeapSource::Java)
            }
            Runs::Server => {
                let own = profile.server.as_ref().and_then(|s| s.max_memory_mb);
                (own, own.is_none())
            }
        };
        match self.config.computer_memory_mb {
            Some(all) if java => Some(java_decides(all)),
            _ => max_mb,
        }
    }

    /// The profile a pack would be imported as (not saved): named after
    /// the pack (or `name`), with a name no other profile has, the pack's
    /// Minecraft version and pinned loader, its own game directory, and
    /// the memory of [`Self::memory_for_pack`].
    pub fn modpack_profile(
        &self,
        plan: &ImportPlan,
        name: Option<&str>,
    ) -> Result<(Profile, ProfileEdit), LauncherError> {
        let base = name.unwrap_or(&plan.info.name).trim().to_owned();
        let taken: Vec<String> = self
            .profiles()
            .list()?
            .profiles
            .into_iter()
            .map(|p| p.name.to_lowercase())
            .collect();
        let name = if name.is_some() {
            base
        } else {
            (1..)
                .map(|n| {
                    if n == 1 {
                        base.clone()
                    } else {
                        format!("{base} ({n})")
                    }
                })
                .find(|n| !taken.contains(&n.to_lowercase()))
                .expect("some name is free")
        };
        let edit = ProfileEdit {
            loader: Some(plan.loader.as_ref().map(|l| l.kind)),
            loader_version: Some(plan.loader.as_ref().and_then(|l| l.version.clone())),
            game_dir: Some(GameDir::Instance),
            max_memory_mb: match plan.recommended_ram_mb.map(|mb| self.memory_for_pack(mb)) {
                Some(PackMemory::Own { mb, .. }) => Some(Some(mb)),
                Some(PackMemory::Default { .. }) | None => None,
            },
            ..ProfileEdit::default()
        };
        let mut profile = Profile::new("new", &name, &plan.info.minecraft);
        edit.apply(&mut profile)
            .map_err(|e| LauncherError::Profiles(e.into()))?;
        Ok((profile, edit))
    }

    /// Create the profile from [`Self::modpack_profile`] and install the
    /// pack into its game directory. When the install fails, the profile
    /// is deleted again and nothing is left behind.
    pub fn import_modpack(
        &self,
        pack: &mut OpenedPack,
        plan: &ImportPlan,
        name: Option<&str>,
        cancel: &CancelToken,
        on_event: &(dyn Fn(ImportEvent) + Sync),
    ) -> Result<(Profile, PackRecord), LauncherError> {
        let (candidate, edit) = self.modpack_profile(plan, name)?;
        let store = self.profiles();
        let profile = store.create(&candidate.name, &candidate.version, &edit)?;
        let game_dir = profile.game_dir_path(&self.layout);
        let downloader = Downloader::new(self.client.clone()).concurrency(self.config.concurrency);
        match ferrite_modpack::import::apply(
            &mut pack.archive,
            plan,
            &game_dir,
            &downloader,
            &Limits::default(),
            cancel,
            on_event,
        ) {
            Ok(record) => Ok((profile, record)),
            Err(e) => {
                // An empty game directory goes with it.
                let _ = store.delete(&profile.id, false);
                Err(e.into())
            }
        }
    }

    /// The record of the pack that a profile was made from, if it was.
    pub fn modpack_record(&self, profile: &Profile) -> Result<Option<PackRecord>, LauncherError> {
        Ok(ferrite_modpack::import::read_record(
            &self.game_dir_of(profile)?,
        )?)
    }

    /// The files of the profile's packs that still have to be downloaded by
    /// hand.
    pub fn blocked_pack_files(&self, profile: &Profile) -> Vec<BlockedFile> {
        let dirs = self.pack_dirs(profile);
        let records = dirs.iter().filter_map(|d| PackRecords::read(d).ok());
        records
            .flat_map(|r| r.iter().flat_map(|r| r.blocked.clone()).collect::<Vec<_>>())
            .collect()
    }

    /// Those of `profiles` (as the store read them) whose packs still miss
    /// files that have to be downloaded by hand.
    pub fn missing_pack_files(&self, profiles: &[Profile]) -> Vec<Profile> {
        let misses = |p: &&Profile| !self.blocked_pack_files(p).is_empty();
        profiles.iter().filter(misses).cloned().collect()
    }

    /// Put files of the profile's packs that had to be downloaded by hand
    /// in place, from what `downloads` saw at its last look.
    pub fn fill_modpack_from(
        &self,
        profile: &Profile,
        downloads: &mut Downloads,
        filling: Filling,
    ) -> Result<FillReport, LauncherError> {
        self.game_dir_of(profile)?;
        let mut all = FillReport::default();
        for dir in self.pack_dirs(profile) {
            let one = downloads.fill(&dir, filling)?;
            all.placed.extend(one.placed);
            all.already_there.extend(one.already_there);
            all.mismatched.extend(one.mismatched);
            all.occupied.extend(one.occupied);
            all.failed.extend(one.failed);
            all.missing.extend(one.missing);
        }
        Ok(all)
    }

    /// Put files of the profile's packs that had to be downloaded by hand
    /// in place, from `dirs`.
    pub fn fill_modpack(
        &self,
        profile: &Profile,
        dirs: &[PathBuf],
    ) -> Result<FillReport, LauncherError> {
        let mut downloads = Downloads::default();
        if let Some((path, error)) = downloads.look(dirs).into_iter().next() {
            return Err(ModpackError::Io { path, error }.into());
        }
        self.fill_modpack_from(profile, &mut downloads, Filling::Asked)
    }
}

#[cfg(test)]
mod tests {
    use std::io::Write;
    use std::path::Path;
    use std::sync::Arc;

    use ferrite_net::Client;
    use ferrite_net::memory::MemoryTransport;
    use serde_json::json;

    use super::*;
    use crate::{LauncherConfig, ModLoader};

    fn mrpack(dir: &Path, body: &[u8]) -> PathBuf {
        let index = json!({
            "formatVersion": 1, "game": "minecraft", "versionId": "1", "name": "My Pack",
            "files": [{"path": "mods/a.jar",
                "hashes": {"sha1": ferrite_net::download::bytes_sha1(b"mod a"), "sha512": "0".repeat(128)},
                "downloads": ["https://cdn.modrinth.com/a.jar"], "fileSize": 5}],
            "dependencies": {"minecraft": "1.21.1", "neoforge": "21.1.77"}
        });
        let path = dir.join("pack.mrpack");
        let mut z = zip::ZipWriter::new(fs::File::create(&path).unwrap());
        let opts = zip::write::SimpleFileOptions::default();
        z.start_file("modrinth.index.json", opts).unwrap();
        z.write_all(index.to_string().as_bytes()).unwrap();
        z.start_file("overrides/options.txt", opts).unwrap();
        z.write_all(body).unwrap();
        z.finish().unwrap();
        path
    }

    fn launcher(root: &Path) -> (Arc<MemoryTransport>, Launcher) {
        let t = Arc::new(MemoryTransport::new());
        let l = Launcher::with_client(LauncherConfig::new(root), Client::new(t.clone()));
        (t, l)
    }

    #[test]
    fn imports_a_pack_as_a_new_profile() {
        let dir = tempfile::tempdir().unwrap();
        let (t, launcher) = launcher(&dir.path().join("root"));
        t.route("https://cdn.modrinth.com/a.jar", 200, "mod a");
        let path = mrpack(dir.path(), b"gamma:1");
        let mut pack = launcher
            .open_modpack(
                &PackSource::File(path.clone()),
                None,
                &CancelToken::new(),
                &|_| {},
            )
            .unwrap();
        let plan = launcher.plan_modpack(&mut pack, false).unwrap();
        let (profile, record) = launcher
            .import_modpack(&mut pack, &plan, None, &CancelToken::new(), &|_| {})
            .unwrap();
        assert_eq!(profile.name, "My Pack");
        assert_eq!(profile.version, "1.21.1");
        let loader = profile.loader.clone().unwrap();
        assert_eq!(loader.kind, ModLoader::NeoForge);
        assert_eq!(loader.version.as_deref(), Some("21.1.77"));
        let game = profile.game_dir_path(launcher.layout());
        assert!(game.join("mods/a.jar").is_file());
        assert!(game.join("options.txt").is_file());
        assert_eq!(launcher.modpack_record(&profile).unwrap(), Some(record));

        // A second import gets a name of its own.
        let mut pack = launcher
            .open_modpack(&PackSource::File(path), None, &CancelToken::new(), &|_| {})
            .unwrap();
        let plan = launcher.plan_modpack(&mut pack, false).unwrap();
        let (second, _) = launcher
            .import_modpack(&mut pack, &plan, None, &CancelToken::new(), &|_| {})
            .unwrap();
        assert_eq!(second.name, "My Pack (2)");
    }

    #[test]
    fn a_pack_gets_enough_memory() {
        let gb = 1024;
        let get = |recommended, default, computer| {
            let mut config = LauncherConfig::new("/r");
            config.default_memory_mb = default;
            config.computer_memory_mb = computer;
            Launcher::new(config).memory_for_pack(recommended)
        };
        let own = |mb| PackMemory::Own { mb, less: false };
        assert_eq!(get(6 * gb, None, Some(16 * gb)), own(6 * gb));
        assert_eq!(get(6 * gb, Some(4 * gb), Some(16 * gb)), own(6 * gb));
        for default in [6 * gb, 8 * gb] {
            assert_eq!(
                get(6 * gb, Some(default), Some(16 * gb)),
                PackMemory::Default { mb: default }
            );
        }
        // More than the computer has to give.
        assert_eq!(
            get(12 * gb, Some(4 * gb), Some(8 * gb)),
            PackMemory::Own {
                mb: 6 * gb,
                less: true
            }
        );
        assert_eq!(get(12 * gb, None, None), own(12 * gb));
        // A profile cannot have so little.
        assert_eq!(get(1, None, Some(16 * gb)), own(MEMORY_RANGE_MB.0));
    }

    #[test]
    fn the_memory_a_pack_is_added_to() {
        let mut config = LauncherConfig::new("/r");
        config.computer_memory_mb = Some(16 * 1024);
        let mut p = Profile::new("p", "P", "1.21.1");
        let now = |config: &LauncherConfig, p: &Profile, runs| {
            Launcher::new(config.clone()).memory_now(p, runs)
        };
        assert_eq!(now(&config, &p, Runs::Client), Some(4096));
        config.default_memory_mb = Some(6144);
        assert_eq!(now(&config, &p, Runs::Client), Some(6144));
        // The default is for the game, not for servers.
        assert_eq!(now(&config, &p, Runs::Server), Some(4096));
        p.jvm_args = vec!["-Xmx9G".into()];
        assert_eq!(now(&config, &p, Runs::Client), None);
    }

    #[test]
    fn a_failed_import_leaves_no_profile() {
        let dir = tempfile::tempdir().unwrap();
        let (t, launcher) = launcher(&dir.path().join("root"));
        t.route("https://cdn.modrinth.com/a.jar", 200, "other");
        let path = mrpack(dir.path(), b"gamma:1");
        let mut pack = launcher
            .open_modpack(&PackSource::File(path), None, &CancelToken::new(), &|_| {})
            .unwrap();
        let plan = launcher.plan_modpack(&mut pack, false).unwrap();
        assert!(
            launcher
                .import_modpack(&mut pack, &plan, None, &CancelToken::new(), &|_| {})
                .is_err()
        );
        assert!(launcher.profiles().list().unwrap().profiles.is_empty());
        let instances = launcher.layout().instances_dir();
        assert!(fs::read_dir(&instances).map_or(true, |mut e| e.next().is_none()));
    }

    #[test]
    fn a_pack_is_named_by_its_page() {
        let modrinth = |s: &str| Some((ModSource::Modrinth, s.to_owned()));
        let curseforge = |s: &str| Some((ModSource::CurseForge, s.to_owned()));
        for (text, want) in [
            (
                "https://modrinth.com/modpack/fabulously-optimized",
                modrinth("fabulously-optimized"),
            ),
            (" modrinth.com/modpack/fo/version/1?x=y ", modrinth("fo")),
            ("modrinth:fo", modrinth("fo")),
            (
                "https://www.curseforge.com/minecraft/modpacks/all-the-mods-10/files",
                curseforge("all-the-mods-10"),
            ),
            ("CurseForge: 925200", curseforge("925200")),
            ("all the mods", None),
            ("ATM: the pack", None),
            ("https://modrinth.com/mod/sodium", None),
            ("https://modrinth.com/modpack/", None),
            ("https://evil.example/modrinth.com/modpack/x", None),
        ] {
            assert_eq!(pack_reference(text), want, "{text}");
        }
    }

    #[test]
    fn a_pack_is_added_to_a_profile() {
        let dir = tempfile::tempdir().unwrap();
        let (t, launcher) = launcher(&dir.path().join("root"));
        t.route("https://cdn.modrinth.com/a.jar", 200, "mod a");
        let path = mrpack(dir.path(), b"gamma:1");
        let edit = ProfileEdit {
            loader: Some(Some(ModLoader::NeoForge)),
            ..ProfileEdit::default()
        };
        let profile = launcher.profiles().create("Mine", "1.21.1", &edit).unwrap();
        let cancel = CancelToken::new();
        let source = PackSource::File(path);
        let mut pack = launcher
            .open_modpack(&source, None, &cancel, &|_| {})
            .unwrap();
        let mods = launcher.mods(&profile).unwrap();
        let plan = launcher
            .plan_modpack_add(Runs::Client, &mut pack, &mods, false)
            .unwrap();
        launcher
            .add_modpack(&mut pack, &plan, &mods, &cancel, &|_| {})
            .unwrap();
        let game = profile.game_dir_path(launcher.layout());
        assert!(game.join("mods/a.jar").is_file() && game.join("options.txt").is_file());
        // It is not the pack that the profile was made from.
        assert!(launcher.modpack_record(&profile).unwrap().is_none());
        let mods = launcher.mods(&profile).unwrap();
        let packs = ferrite_modpack::installed::modpacks(&mods).unwrap();
        assert_eq!(packs[0].members.len(), 1);

        let plan = ferrite_modpack::installed::plan_remove(&mods, &packs[0].key).unwrap();
        launcher.remove_modpack(&profile, &mods, &plan).unwrap();
        assert!(!game.join("mods/a.jar").exists() && !game.join("options.txt").exists());
    }

    #[test]
    fn a_newer_version_of_a_pack_is_found_and_one_that_fits_comes_first() {
        let version = |id: &str, date: &str, channel: Channel, game: &str| ModVersion {
            source: ModSource::Modrinth,
            project_id: "PK".into(),
            id: id.into(),
            name: id.into(),
            version_number: id.into(),
            channel,
            game_versions: vec![game.into()],
            loaders: vec!["fabric".into()],
            published: date.into(),
            file: ferrite_mods::ModFile {
                file_name: "pack.mrpack".into(),
                url: None,
                sha1: None,
                size: None,
            },
            dependencies: Vec::new(),
        };
        let versions = [
            version("1", "2024-01", Channel::Release, "1.21.1"),
            version("2", "2024-02", Channel::Release, "1.21.1"),
            version("3", "2024-03", Channel::Beta, "1.21.1"),
            version("4", "2024-04", Channel::Release, "1.21.4"),
        ];
        let target = Target::new("1.21.1", ModLoader::Fabric);
        let record = |id: &str| -> PackRecord {
            let record = json!({"format": "modrinth", "name": "Pack", "version": id,
                "version_id": id, "project_id": "PK", "minecraft": "1.21.1"});
            serde_json::from_value(record).unwrap()
        };
        let found = |id: &str, channel, unfit| {
            let shown = ShownVersions { channel, unfit };
            let update = newer_pack(&record(id), versions.to_vec(), &target, shown)?;
            Some((update.latest.id, update.fits))
        };
        let is = |id: &str, fits| Some((id.to_owned(), fits));
        assert_eq!(found("1", Channel::Release, false), is("2", true));
        assert_eq!(found("1", Channel::Alpha, false), is("3", true));
        assert_eq!(found("1", Channel::Release, true), is("2", true));
        assert_eq!(found("2", Channel::Release, false), None);
        assert_eq!(found("2", Channel::Release, true), is("4", false));
        assert_eq!(found("4", Channel::Alpha, true), None);
    }
}
