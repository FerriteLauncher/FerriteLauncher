//! Import a modpack into a game directory.
//!
//! Importing is two steps, like installing mods, so a front end can show
//! what will happen before anything is written:
//!
//! 1. [`plan`] reads the pack ([`PackArchive`]), looks up what it needs
//!    from the sources (for a CurseForge pack: every file's name, folder
//!    and download URL; for both: which mods the files are, so they show
//!    up in the installed-mods record), and sorts the files into those to
//!    download, those that may not be downloaded by other applications
//!    ([`ImportPlan::blocked`]), and those left out
//!    ([`ImportPlan::left_out`]).
//! 2. [`apply`] downloads the files with checksum checks into an empty
//!    game directory, copies the overrides on top, and writes the
//!    installed-mods record (`.ferrite/mods.json`), the installed-packs
//!    record for resource packs and shaders (`.ferrite/packs.json`) and the
//!    pack record
//!    ([`RECORD_FILE`]). When something fails, the game directory is left
//!    as empty as it was.
//!
//! Files that may not be downloaded are kept in the pack record.
//! [`fill_blocked`] puts them in place once the user downloaded them by
//! hand, recognising them by name, size and SHA-1; [`Downloads`] does so
//! while they arrive.

mod archive;
mod fill;

use std::collections::{HashMap, HashSet};
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

pub use crate::{
    BlockedFile, FileOrigin, LoaderSetting, PackError, PackFile, PackFormat, PackInfo, PackLoader,
    PackPath, PackRecord, Runs, Side, WrittenFile, is_allowed_download, url_origin,
};
pub use archive::{OverrideEntry, Pack, PackArchive};
use ferrite_mods::model::{
    InstalledMod, ModManifest, ModVersion, Project, ProviderError, Target, is_safe_jar_name,
};
use ferrite_net::download::{CancelToken, DownloadError, DownloadTask, Downloader, Progress};
use ferrite_packs::model::{InstalledPack, PackKind, PackManifest, is_safe_pack_name};
use ferrite_sources::curseforge::{
    CurseForge, MODS_CLASS_ID, RESOURCE_PACKS_CLASS_ID, SHADERS_CLASS_ID,
};
use ferrite_sources::modrinth::Modrinth;
pub use fill::{Downloads, FillReport, Filling, fill_blocked};
use serde::Serialize;

/// File name of the pack record inside the game directory.
pub const RECORD_FILE: &str = ".ferrite/modpack.json";
/// Largest pack index read from a zip.
pub const MAX_INDEX_BYTES: u64 = 64 * 1024 * 1024;

/// Bounds on what a pack's zip may write.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Limits {
    pub max_entries: usize,
    pub max_total_bytes: u64,
    pub max_file_bytes: u64,
}

impl Default for Limits {
    fn default() -> Self {
        Self {
            max_entries: 200_000,
            max_total_bytes: 8 * 1024 * 1024 * 1024,
            max_file_bytes: 2 * 1024 * 1024 * 1024,
        }
    }
}

#[derive(Debug, thiserror::Error)]
pub enum ImportError {
    #[error("{} is not a modpack: {message}", path.display())]
    NotAPack { path: PathBuf, message: String },
    #[error(transparent)]
    Pack(#[from] PackError),
    /// The source's error already names the source and what was asked.
    #[error("{0}")]
    Provider(#[from] ProviderError),
    #[error(
        "the pack downloads from places a Modrinth pack may not use ({}): {}",
        crate::MODRINTH_DOWNLOAD_HOSTS.join(", "),
        .0.iter().map(|(p, u)| format!("{p} from {u}")).collect::<Vec<_>>().join("; ")
    )]
    DisallowedHost(Vec<(String, String)>),
    #[error("the pack's zip has more than {0} entries")]
    TooManyEntries(usize),
    #[error("{0} in the pack is larger than allowed")]
    TooLarge(String),
    #[error("{0} in the pack is a symbolic link; packs may only contain files")]
    Symlink(String),
    #[error("the game directory {} is not empty; a pack is only imported into an empty one", .0.display())]
    NotEmpty(PathBuf),
    #[error("{}: {error}", path.display())]
    Io {
        path: PathBuf,
        #[source]
        error: io::Error,
    },
    #[error("invalid pack record {}: {message}", path.display())]
    BadRecord { path: PathBuf, message: String },
    #[error(transparent)]
    Mods(#[from] ferrite_mods::ModsError),
    #[error(transparent)]
    Packs(#[from] ferrite_packs::PacksError),
    #[error("{0} is in the profile already")]
    AlreadyAdded(String),
    #[error("{pack} is for {wanted}, and this is {present}")]
    OtherTarget {
        pack: String,
        /// `Minecraft 1.21.1 with NeoForge`
        wanted: String,
        present: String,
    },
    #[error("{pack} has no version for {wanted}")]
    NoVersion { pack: String, wanted: String },
    #[error("{0} was added from a file, so there is no place to look for other versions")]
    FromFile(String),
    #[error("there is no modpack {0:?}")]
    NoSuchPack(String),
    #[error(transparent)]
    Download(#[from] DownloadError),
    #[error("cancelled")]
    Cancelled,
}

pub(crate) fn io_err(path: &Path) -> impl FnOnce(io::Error) -> ImportError + '_ {
    move |error| ImportError::Io {
        path: path.to_owned(),
        error,
    }
}

/// Choices the user can make about a pack.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ImportOptions {
    /// Leave out files the pack marks as optional.
    pub skip_optional: bool,
    /// Origins (`scheme://host[:port]`) a Modrinth pack may download from
    /// besides the hosts the format allows, such as a Modrinth mirror.
    pub extra_origins: Vec<String>,
    /// Whether the pack is for the game or for a server.
    pub runs: Runs,
}

/// Why a file of the pack is not installed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LeftOutReason {
    /// Only for servers.
    ServerOnly,
    /// Only for the client, in a pack for a server.
    ClientOnly,
    /// Optional, and the user chose to leave optional files out.
    Optional,
    /// Switched off by the pack's author.
    Disabled,
}

/// A file of the pack that is not installed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LeftOut {
    /// The path, or a description when the file was not looked up.
    pub what: String,
    pub path: Option<PackPath>,
    pub reason: LeftOutReason,
}

/// What [`apply`] will do.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ImportPlan {
    pub info: PackInfo,
    /// The loader a profile for the pack needs (pinned to the pack's
    /// version), `None` for a pack without one.
    pub loader: Option<LoaderSetting>,
    /// Files to download.
    pub files: Vec<PackFile>,
    /// Files whose author does not allow downloads outside the source's
    /// own website or app. They have to be downloaded by hand.
    pub blocked: Vec<PackFile>,
    pub left_out: Vec<LeftOut>,
    /// Folders of the zip copied into the game directory, in order.
    pub override_dirs: Vec<String>,
    /// Number of files the overrides hold.
    pub override_files: usize,
    /// Entries for the installed-mods record, for files in `mods/` that a
    /// source knows.
    pub records: Vec<InstalledMod>,
    /// Entries for the installed-packs record, for files in
    /// `resourcepacks/` and `shaderpacks/` that a source knows.
    pub pack_records: Vec<InstalledPack>,
    /// Things the user should know.
    pub notes: Vec<String>,
    /// Memory the pack's author recommends, in MiB.
    pub recommended_ram_mb: Option<u32>,
    /// Project and version (or file) id of the pack at its source, when
    /// it was fetched from there; kept in the pack record.
    pub project_id: Option<String>,
    pub version_id: Option<String>,
    /// The pack's page and picture at its source.
    pub page_url: Option<String>,
    pub icon_url: Option<String>,
    pub runs: Runs,
}

impl ImportPlan {
    /// Total known size of the files to download.
    pub fn download_bytes(&self) -> u64 {
        self.files.iter().filter_map(|f| f.size).sum()
    }
}

/// The sources a plan may ask.
pub struct Sources<'a> {
    pub modrinth: &'a Modrinth,
    pub curseforge: &'a CurseForge,
}

/// Look up everything the pack needs and decide what to install.
///
/// For a CurseForge pack this needs the CurseForge API (and so an API
/// key). For a Modrinth pack no lookup is needed to install it; finding
/// which mods the files are is best effort, and when Modrinth cannot be
/// reached the files are installed without being recorded.
pub fn plan(
    archive: &mut PackArchive,
    sources: &Sources<'_>,
    options: &ImportOptions,
    limits: &Limits,
) -> Result<ImportPlan, ImportError> {
    let info = archive.info().clone();
    let loader = info.profile_loader()?;
    let target = loader
        .as_ref()
        .map(|l| Target::new(info.minecraft.clone(), l.kind));
    let override_dirs = archive.pack().override_dirs(options.runs);
    let override_files = archive.overrides(&override_dirs, limits)?.len();
    let mut plan = ImportPlan {
        info,
        loader,
        files: Vec::new(),
        blocked: Vec::new(),
        left_out: Vec::new(),
        override_dirs,
        override_files,
        records: Vec::new(),
        pack_records: Vec::new(),
        notes: Vec::new(),
        recommended_ram_mb: None,
        project_id: None,
        version_id: None,
        page_url: None,
        icon_url: None,
        runs: options.runs,
    };
    match archive.pack().clone() {
        Pack::Modrinth(pack) => {
            plan_modrinth(&mut plan, pack.files, options)?;
            record_modrinth(&mut plan, sources.modrinth, target.as_ref());
        }
        Pack::CurseForge(pack) => {
            plan.recommended_ram_mb = pack.recommended_ram_mb;
            plan_curseforge(&mut plan, &pack, sources.curseforge, target.as_ref())?;
        }
    }
    Ok(plan)
}

fn plan_modrinth(
    plan: &mut ImportPlan,
    files: Vec<PackFile>,
    options: &ImportOptions,
) -> Result<(), ImportError> {
    let mut disallowed = Vec::new();
    for mut f in files {
        let (side, elsewhere) = match options.runs {
            Runs::Client => (f.side, LeftOutReason::ServerOnly),
            Runs::Server => (f.server, LeftOutReason::ClientOnly),
        };
        let reason = match side {
            Side::Unsupported => Some(elsewhere),
            Side::Optional if options.skip_optional => Some(LeftOutReason::Optional),
            _ => None,
        };
        if let Some(reason) = reason {
            plan.left_out.push(LeftOut {
                what: f.path.to_string(),
                path: Some(f.path),
                reason,
            });
            continue;
        }
        if f.sha1.is_none() {
            return Err(PackError::Invalid(format!("{} has no valid sha1 hash", f.path)).into());
        }
        let first = f
            .downloads
            .first()
            .map(|u| url_origin(u).unwrap_or_else(|| u.clone()))
            .unwrap_or_else(|| "no URL".to_owned());
        f.downloads
            .retain(|u| is_allowed_download(u, &options.extra_origins));
        if f.downloads.is_empty() {
            disallowed.push((f.path.to_string(), first));
            continue;
        }
        plan.files.push(f);
    }
    if !disallowed.is_empty() {
        return Err(ImportError::DisallowedHost(disallowed));
    }
    Ok(())
}

/// Files directly in `mods/` that can be recorded.
fn recordable(f: &PackFile) -> bool {
    f.path.is_in("mods") && is_safe_jar_name(f.path.file_name()) && f.sha1.is_some()
}

/// The kind of pack a file directly in `resourcepacks/` or `shaderpacks/`
/// is, when it can be recorded.
pub(crate) fn pack_kind(f: &PackFile) -> Option<PackKind> {
    PackKind::ALL.into_iter().find(|k| {
        f.path.is_in(k.folder()) && is_safe_pack_name(f.path.file_name()) && f.sha1.is_some()
    })
}

fn record_modrinth(plan: &mut ImportPlan, modrinth: &Modrinth, target: Option<&Target>) {
    // Mods are recorded for the pack's loader; packs need none.
    let wanted: Vec<&PackFile> = plan
        .files
        .iter()
        .filter(|f| (target.is_some() && recordable(f)) || pack_kind(f).is_some())
        .collect();
    if wanted.is_empty() {
        return;
    }
    let hashes: Vec<String> = wanted.iter().filter_map(|f| f.sha1.clone()).collect();
    let found = match modrinth.versions_by_sha1(&hashes) {
        Ok(found) => found,
        Err(e) => {
            plan.notes.push(format!(
                "could not ask Modrinth which mods and packs the pack's files are ({e}); they \
                 are installed, but `ferrite mod list` / `ferrite mod update` (and the same for \
                 resource packs and shaders) will not know them"
            ));
            return;
        }
    };
    let mut ids: Vec<String> = found.values().map(|v| v.project_id.clone()).collect();
    ids.sort();
    ids.dedup();
    let projects: HashMap<String, Project> = match modrinth.projects(&ids) {
        Ok(list) => list.into_iter().map(|p| (p.id.clone(), p)).collect(),
        Err(e) => {
            plan.notes.push(format!(
                "could not read the names of the pack's mods from Modrinth ({e}); they are \
                 recorded under their project ids"
            ));
            HashMap::new()
        }
    };
    let minecraft = plan.info.minecraft.clone();
    let mut seen = HashSet::new();
    let mut records = Vec::new();
    let mut pack_records = Vec::new();
    for f in wanted {
        let Some(version) = f.sha1.as_ref().and_then(|h| found.get(h)) else {
            continue;
        };
        let kind = pack_kind(f);
        if !seen.insert((kind, version.project_id.clone())) {
            continue;
        }
        let project = projects
            .get(&version.project_id)
            .cloned()
            .unwrap_or_else(|| bare_project(version));
        match (kind, target) {
            (Some(kind), _) => {
                pack_records.push(pack_record(kind, &project, version, &minecraft, f))
            }
            (None, Some(target)) => records.push(record(&project, version, target, f)),
            (None, None) => {}
        }
    }
    plan.records.extend(records);
    plan.pack_records.extend(pack_records);
}

fn bare_project(version: &ModVersion) -> Project {
    Project {
        source: version.source,
        id: version.project_id.clone(),
        slug: None,
        title: version.project_id.clone(),
        summary: String::new(),
        author: None,
        downloads: 0,
        page_url: None,
        icon_url: None,
        server: None,
    }
}

fn record(
    project: &Project,
    version: &ModVersion,
    target: &Target,
    file: &PackFile,
) -> InstalledMod {
    let mut entry = InstalledMod::new(project, version, target, true);
    // Its author chose it for this game, whatever the mod's page says.
    entry.unfit = false;
    entry.file_name = file.path.file_name().to_owned();
    entry.sha1 = file.sha1.clone();
    entry.installed_at = now_unix();
    entry
}

fn pack_record(
    kind: PackKind,
    project: &Project,
    version: &ModVersion,
    minecraft: &str,
    file: &PackFile,
) -> InstalledPack {
    let mut entry = InstalledPack::new(kind, project, version, Some(minecraft.to_owned()));
    entry.file_name = file.path.file_name().to_owned();
    entry.sha1 = file.sha1.clone();
    entry.installed_at = now_unix();
    entry
}

fn plan_curseforge(
    plan: &mut ImportPlan,
    pack: &crate::cfpack::CfPack,
    curseforge: &CurseForge,
    target: Option<&Target>,
) -> Result<(), ImportError> {
    let mut wanted = Vec::new();
    for r in &pack.files {
        if r.required {
            wanted.push(*r);
        } else {
            plan.left_out.push(LeftOut {
                what: format!("CurseForge file {} of project {}", r.file_id, r.project_id),
                path: None,
                reason: LeftOutReason::Disabled,
            });
        }
    }
    if wanted.is_empty() {
        return Ok(());
    }
    let ids: Vec<u64> = wanted.iter().map(|r| r.file_id).collect();
    let files: HashMap<String, ModVersion> = curseforge
        .files(&ids)?
        .into_iter()
        .map(|v| (v.id.clone(), v))
        .collect();
    let mut project_ids: Vec<u64> = wanted.iter().map(|r| r.project_id).collect();
    project_ids.sort_unstable();
    project_ids.dedup();
    let projects: HashMap<String, ferrite_sources::curseforge::ClassifiedProject> = curseforge
        .projects(&project_ids)?
        .into_iter()
        .map(|p| (p.project.id.clone(), p))
        .collect();

    let mut missing = Vec::new();
    let mut paths = HashSet::new();
    for r in wanted {
        let Some(version) = files.get(&r.file_id.to_string()) else {
            missing.push(format!("file {} of project {}", r.file_id, r.project_id));
            continue;
        };
        let project = projects.get(&r.project_id.to_string());
        let title = project
            .map(|p| p.project.title.clone())
            .unwrap_or_else(|| format!("CurseForge project {}", r.project_id));
        let file_name = &version.file.file_name;
        let folder = match project.and_then(|p| p.class_id) {
            Some(MODS_CLASS_ID) => "mods",
            Some(RESOURCE_PACKS_CLASS_ID) => "resourcepacks",
            Some(SHADERS_CLASS_ID) => "shaderpacks",
            _ if file_name.to_ascii_lowercase().ends_with(".jar") => "mods",
            _ => {
                plan.notes.push(format!(
                    "{title} ({file_name}) is a kind of CurseForge project the launcher does not \
                     know where to put; it was not installed"
                ));
                continue;
            }
        };
        let path = PackPath::parse(&format!("{folder}/{file_name}")).map_err(|_| {
            PackError::Invalid(format!(
                "CurseForge names an unsafe file {file_name:?} for {title}"
            ))
        })?;
        if !paths.insert(path.key()) {
            plan.notes.push(format!(
                "{title} would replace another file of the pack at {path}; it was left out"
            ));
            continue;
        }
        let file = PackFile {
            downloads: version.file.url.clone().into_iter().collect(),
            sha1: version.file.sha1.clone(),
            sha512: None,
            size: version.file.size,
            side: Side::Required,
            server: Side::Required,
            origin: FileOrigin::CurseForge {
                project_id: r.project_id,
                file_id: r.file_id,
            },
            title: Some(title),
            page_url: project
                .and_then(|p| p.project.page_url.as_deref())
                .map(|u| format!("{}/files/{}", u.trim_end_matches('/'), r.file_id)),
            path,
        };
        if file.downloads.is_empty() {
            plan.blocked.push(file);
            continue;
        }
        if let (Some(target), Some(p)) = (target, project) {
            if p.class_id == Some(MODS_CLASS_ID) && recordable(&file) {
                plan.records
                    .push(record(&p.project, version, target, &file));
            }
        }
        if let (Some(kind), Some(p)) = (pack_kind(&file), project) {
            let minecraft = plan.info.minecraft.clone();
            plan.pack_records
                .push(pack_record(kind, &p.project, version, &minecraft, &file));
        }
        plan.files.push(file);
    }
    if !missing.is_empty() {
        plan.notes.push(format!(
            "CurseForge no longer has {} the pack lists ({}); the pack may not work without them",
            if missing.len() == 1 {
                "a file"
            } else {
                "files"
            },
            missing.join(", ")
        ));
    }
    Ok(())
}

/// What [`apply`] is doing.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ImportEvent {
    Download(Progress),
    Overrides { done: usize, total: usize },
}

/// Install `plan` into `game_dir`, which must be empty or missing.
///
/// Files are downloaded first (each URL of a file is tried in turn), then
/// the overrides are copied on top, then the records are written. When
/// anything fails, everything written is removed again.
pub fn apply(
    archive: &mut PackArchive,
    plan: &ImportPlan,
    game_dir: &Path,
    downloader: &Downloader,
    limits: &Limits,
    cancel: &CancelToken,
    on_event: &(dyn Fn(ImportEvent) + Sync),
) -> Result<PackRecord, ImportError> {
    let existed = match fs::read_dir(game_dir) {
        // A profile's own folder has the profile's id from the start.
        Ok(_) if !ferrite_notes::only_id(game_dir) => {
            return Err(ImportError::NotEmpty(game_dir.to_owned()));
        }
        Ok(_) => true,
        Err(e) if e.kind() == io::ErrorKind::NotFound => false,
        Err(e) => return Err(io_err(game_dir)(e)),
    };
    fs::create_dir_all(game_dir).map_err(io_err(game_dir))?;
    let result = install(
        archive, plan, game_dir, downloader, limits, cancel, on_event,
    );
    if result.is_err() {
        let _ = fs::remove_dir_all(game_dir);
        if existed {
            let _ = fs::create_dir_all(game_dir);
        }
    }
    result
}

fn install(
    archive: &mut PackArchive,
    plan: &ImportPlan,
    game_dir: &Path,
    downloader: &Downloader,
    limits: &Limits,
    cancel: &CancelToken,
    on_event: &(dyn Fn(ImportEvent) + Sync),
) -> Result<PackRecord, ImportError> {
    download(plan, game_dir, downloader, cancel, on_event)?;
    let dirs = &plan.override_dirs;
    let written = archive.extract_overrides(dirs, game_dir, limits, cancel, &|done, total| {
        on_event(ImportEvent::Overrides { done, total })
    })?;

    // An override may have replaced a downloaded mod; record only files
    // that are still the ones the record describes.
    let mut manifest = ModManifest::default();
    for entry in &plan.records {
        let path = game_dir.join("mods").join(&entry.file_name);
        let intact = entry.sha1.as_deref().is_some_and(|want| {
            ferrite_net::download::file_sha1(&path)
                .is_ok_and(|have| have.eq_ignore_ascii_case(want))
        });
        if intact && manifest.get(entry.source, &entry.project_id).is_none() {
            manifest.upsert(entry.clone());
        }
    }
    if !manifest.mods.is_empty() {
        write_note(game_dir, ferrite_mods::MANIFEST_FILE, &manifest)?;
    }

    let mut packs = PackManifest::default();
    for entry in &plan.pack_records {
        let path = game_dir.join(entry.kind.folder()).join(&entry.file_name);
        let intact = entry.sha1.as_deref().is_some_and(|want| {
            ferrite_net::download::file_sha1(&path)
                .is_ok_and(|have| have.eq_ignore_ascii_case(want))
        });
        if intact
            && packs
                .get(entry.kind, entry.source, &entry.project_id)
                .is_none()
        {
            packs.upsert(entry.clone());
        }
    }
    if !packs.packs.is_empty() {
        write_note(game_dir, ferrite_packs::MANIFEST_FILE, &packs)?;
    }

    let mut record = PackRecord::new(&plan.info, plan.loader.clone());
    record.project_id = plan.project_id.clone();
    record.version_id = plan.version_id.clone();
    record.page_url = plan.page_url.clone();
    record.icon_url = plan.icon_url.clone();
    record.imported_at = now_unix();
    record.files = plan.files.iter().map(|f| f.path.clone()).collect();
    record.left_out = plan
        .left_out
        .iter()
        .filter(|l| l.reason == LeftOutReason::Optional)
        .filter_map(|l| l.path.clone())
        .collect();
    record.blocked = plan.blocked.iter().map(BlockedFile::from_file).collect();
    record.written = written_jars(&written, game_dir)?;
    write_record(game_dir, &record)?;
    Ok(record)
}

/// The jars of mods among the files from the overrides.
fn written_jars(written: &[PackPath], game_dir: &Path) -> Result<Vec<WrittenFile>, ImportError> {
    let mut seen = HashSet::new();
    let jar = |p: &&PackPath| p.is_in("mods") && is_safe_jar_name(p.file_name());
    written
        .iter()
        .filter(jar)
        .filter(|p| seen.insert(p.key()))
        .map(|p| written_file(p, game_dir))
        .collect()
}

pub(crate) fn written_file(path: &PackPath, game_dir: &Path) -> Result<WrittenFile, ImportError> {
    let file = path.under(game_dir);
    Ok(WrittenFile {
        path: path.clone(),
        sha1: ferrite_net::download::file_sha1(&file).map_err(io_err(&file))?,
    })
}

fn download(
    plan: &ImportPlan,
    game_dir: &Path,
    downloader: &Downloader,
    cancel: &CancelToken,
    on_event: &(dyn Fn(ImportEvent) + Sync),
) -> Result<(), ImportError> {
    // Round n uses the n-th URL of every file that is still missing.
    let mut pending: Vec<&PackFile> = plan.files.iter().collect();
    let mut round = 0;
    loop {
        let tasks: Vec<DownloadTask> = pending
            .iter()
            .map(|f| {
                DownloadTask::new(f.downloads[round].clone(), f.path.under(game_dir))
                    .sha1(f.sha1.clone())
                    .size(f.size)
            })
            .collect();
        match downloader.run(tasks, cancel, &|p| {
            on_event(ImportEvent::Download(p.clone()))
        }) {
            Ok(_) => return Ok(()),
            Err(DownloadError::Failed(failures)) => {
                round += 1;
                let failed: HashSet<&Path> = failures.iter().map(|f| f.dest.as_path()).collect();
                let next: Vec<&PackFile> = pending
                    .iter()
                    .copied()
                    .filter(|f| failed.contains(f.path.under(game_dir).as_path()))
                    .collect();
                if next.iter().any(|f| f.downloads.len() <= round) {
                    return Err(DownloadError::Failed(failures).into());
                }
                pending = next;
            }
            Err(e) => return Err(e.into()),
        }
    }
}

/// Write a record of Ferrite's own into the game directory.
pub(crate) fn write_note(
    game_dir: &Path,
    file: &str,
    value: &impl Serialize,
) -> Result<(), ImportError> {
    let mut bytes = serde_json::to_vec_pretty(value).expect("records serialize");
    bytes.push(b'\n');
    ferrite_notes::write(game_dir, file, &bytes).map_err(io_err(&game_dir.join(file)))
}

/// The pack record of a game directory, `None` when nothing was imported
/// there.
pub fn read_record(game_dir: &Path) -> Result<Option<PackRecord>, ImportError> {
    let path = game_dir.join(RECORD_FILE);
    let Some(bytes) = ferrite_notes::read(game_dir, RECORD_FILE).map_err(io_err(&path))? else {
        return Ok(None);
    };
    let bad = |message: String| ImportError::BadRecord {
        path: path.clone(),
        message,
    };
    let record: PackRecord = serde_json::from_slice(&bytes).map_err(|e| bad(e.to_string()))?;
    record.validate().map_err(|e| bad(e.to_string()))?;
    Ok(Some(record))
}

pub fn write_record(game_dir: &Path, record: &PackRecord) -> Result<(), ImportError> {
    write_note(game_dir, RECORD_FILE, record)
}

fn now_unix() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
}

#[cfg(test)]
mod tests;
