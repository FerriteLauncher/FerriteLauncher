//! Adding the mods of a list to a profile.
//!
//! [`plan`] finds out which mod each listed file is, picks a version of it
//! for the profile and plans the install with
//! [`ModManager::plan_install_with_jars`], so dependencies, incompatible
//! mods and file clashes are checked as for mods added one by one.
//! [`apply`] then installs the plan. Nothing in the mods folder changes
//! before [`apply`].

use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};

use crate::import::{Limits, Pack, PackArchive};
use crate::{PackFile, PackInfo, Runs, Side, is_allowed_download};
use ferrite_mods::model::{
    Channel, InstalledMod, ModSource, ModVersion, Project, is_safe_jar_name, pick_version,
};
use ferrite_mods::{InstallPlan, InstallRequest, ModManager};
use ferrite_net::download::{CancelToken, DownloadTask, Downloader, Progress};

use crate::mod_list::{ListError, Sources, io_err};

/// Choices about a list.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ImportOptions {
    /// Leave out mods the list marks as optional.
    pub skip_optional: bool,
    /// Origins (`scheme://host[:port]`) a Modrinth list may download from
    /// besides the hosts the format allows.
    pub extra_origins: Vec<String>,
}

/// A listed mod whose listed version does not fit the profile, so another
/// version of it is installed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OtherVersion {
    pub title: String,
    pub listed: String,
    pub chosen: String,
}

/// A listed mod that is already in the profile and stays as it is.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Kept {
    pub title: String,
    pub version: String,
}

/// A listed file whose author allows downloads only on the source's own
/// site.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Manual {
    pub title: String,
    pub file_name: String,
    pub page_url: Option<String>,
}

/// A listed file that neither source knows but the list names a download
/// for. It is downloaded during planning and put into the mods folder as
/// the user's own jar.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Direct {
    pub file_name: String,
    pub staged: PathBuf,
}

/// What [`apply`] will do.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ImportPlan {
    /// The list's name, Minecraft version and loader.
    pub info: PackInfo,
    /// The mods to download, with their dependencies.
    pub install: InstallPlan,
    pub kept: Vec<Kept>,
    pub other_versions: Vec<OtherVersion>,
    /// Titles of listed mods that have no version for the profile.
    pub unavailable: Vec<String>,
    pub manual: Vec<Manual>,
    pub direct: Vec<Direct>,
    /// Listed files that cannot be told apart or downloaded.
    pub unknown: Vec<String>,
    /// Listed mods left out: optional ones (when asked) and server-only
    /// ones.
    pub left_out: Vec<String>,
    /// Listed files that are not mods (resource packs, shaders, config).
    pub not_mods: usize,
    /// Files the list carries in its overrides; they are not copied.
    pub override_files: usize,
    pub notes: Vec<String>,
}

impl ImportPlan {
    /// Whether applying it changes nothing.
    pub fn is_empty(&self) -> bool {
        self.install.is_empty() && self.direct.is_empty()
    }
}

/// A listed mod a source knows.
struct Found {
    project: Project,
    version: ModVersion,
}

/// Find the listed mods and plan adding them to `mods`. Files neither
/// source knows that the list names a download for are fetched into
/// `staging` (cleared first) so their own requirements are seen.
pub fn plan(
    archive: &mut PackArchive,
    mods: &ModManager,
    sources: &Sources<'_>,
    downloader: &Downloader,
    options: &ImportOptions,
    staging: &Path,
    cancel: &CancelToken,
) -> Result<ImportPlan, ListError> {
    let info = archive.info().clone();
    let override_dirs = archive.pack().override_dirs(Runs::Client);
    let override_files = archive.overrides(&override_dirs, &Limits::default())?.len();
    let mut plan = ImportPlan {
        info,
        install: InstallPlan::default(),
        kept: Vec::new(),
        other_versions: Vec::new(),
        unavailable: Vec::new(),
        manual: Vec::new(),
        direct: Vec::new(),
        unknown: Vec::new(),
        left_out: Vec::new(),
        not_mods: 0,
        override_files,
        notes: Vec::new(),
    };
    let mut direct_files = Vec::new();
    let found = match archive.pack().clone() {
        Pack::Modrinth(pack) => {
            find_modrinth(&mut plan, pack.files, sources, options, &mut direct_files)?
        }
        Pack::CurseForge(pack) => find_curseforge(&mut plan, &pack, sources)?,
    };
    if cancel.is_cancelled() {
        return Err(ListError::Cancelled);
    }

    let target = mods.target().clone();
    if plan.info.minecraft != target.game_version
        || plan
            .info
            .loader
            .as_ref()
            .is_none_or(|l| !l.name().eq_ignore_ascii_case(target.loader.name()))
    {
        plan.notes.push(format!(
            "the list was made for Minecraft {}{}; versions for {target} are installed",
            plan.info.minecraft,
            plan.info
                .loader
                .as_ref()
                .map(|l| format!(" with {}", l.name()))
                .unwrap_or_default()
        ));
    }

    let manifest = mods.manifest()?;
    let mut requests = Vec::new();
    let mut seen = HashSet::new();
    for f in found {
        let (source, id) = (f.project.source, f.project.id.clone());
        if !seen.insert((source, id.clone())) {
            continue;
        }
        if let Some(m) = manifest.get(source, &id) {
            plan.kept.push(Kept {
                title: m.title.clone(),
                version: m.version_number.clone(),
            });
            continue;
        }
        let version = if f.version.supports(&target) {
            f.version
        } else {
            let (_, versions) = mods.versions(source, &id)?;
            let pick = pick_version(&versions, &target, mods.shown().channel)
                .or_else(|| pick_version(&versions, &target, Channel::Alpha));
            let Some(pick) = pick else {
                plan.unavailable.push(f.project.title.clone());
                continue;
            };
            plan.other_versions.push(OtherVersion {
                title: f.project.title.clone(),
                listed: f.version.version_number.clone(),
                chosen: pick.version_number.clone(),
            });
            pick.clone()
        };
        if version.file.url.is_none() {
            plan.manual.push(Manual {
                title: f.project.title.clone(),
                file_name: version.file.file_name.clone(),
                page_url: f.project.page_url.clone(),
            });
            continue;
        }
        requests.push(InstallRequest {
            source,
            project: id,
            version: Some(version.id),
            unfit: false,
            channel: Channel::Release,
            dependencies: true,
        });
    }

    stage_direct(&mut plan, mods, downloader, direct_files, staging, cancel)?;
    let jars: Vec<PathBuf> = plan.direct.iter().map(|d| d.staged.clone()).collect();
    if !requests.is_empty() || !jars.is_empty() {
        plan.install = mods.plan_install_with_jars(&requests, &jars)?;
    }
    // A planned file takes the name; the own jar then stays out.
    plan.direct.retain(|d| {
        let clash = plan
            .install
            .mods
            .iter()
            .any(|m| m.version.file.file_name.eq_ignore_ascii_case(&d.file_name));
        if clash {
            plan.notes.push(format!(
                "{} was left out: a mod of the list installs a file of the same name",
                d.file_name
            ));
        }
        !clash
    });
    Ok(plan)
}

fn find_modrinth(
    plan: &mut ImportPlan,
    files: Vec<PackFile>,
    sources: &Sources<'_>,
    options: &ImportOptions,
    direct: &mut Vec<PackFile>,
) -> Result<Vec<Found>, ListError> {
    let mut wanted = Vec::new();
    for f in files {
        let is_mod = f.path.is_in("mods")
            && f.path.file_name().to_ascii_lowercase().ends_with(".jar")
            && is_safe_jar_name(f.path.file_name());
        if !is_mod {
            plan.not_mods += 1;
            continue;
        }
        match f.side {
            Side::Unsupported => {
                plan.left_out
                    .push(format!("{} (server only)", f.path.file_name()));
                continue;
            }
            Side::Optional if options.skip_optional => {
                plan.left_out
                    .push(format!("{} (optional)", f.path.file_name()));
                continue;
            }
            _ => {}
        }
        wanted.push(f);
    }
    if wanted.is_empty() {
        return Ok(Vec::new());
    }
    let hashes: Vec<String> = wanted.iter().filter_map(|f| f.sha1.clone()).collect();
    let versions = sources.modrinth.versions_by_sha1(&hashes)?;
    let mut ids: Vec<String> = versions.values().map(|v| v.project_id.clone()).collect();
    ids.sort();
    ids.dedup();
    let projects: HashMap<String, Project> = if ids.is_empty() {
        HashMap::new()
    } else {
        sources
            .modrinth
            .projects(&ids)?
            .into_iter()
            .map(|p| (p.id.clone(), p))
            .collect()
    };
    let mut found = Vec::new();
    for f in wanted {
        let version = f.sha1.as_ref().and_then(|h| versions.get(h));
        match version {
            Some(v) => {
                let project = projects
                    .get(&v.project_id)
                    .cloned()
                    .unwrap_or_else(|| Project {
                        source: ModSource::Modrinth,
                        id: v.project_id.clone(),
                        slug: None,
                        title: v.name.clone(),
                        summary: String::new(),
                        author: None,
                        downloads: 0,
                        page_url: None,
                        icon_url: None,
                        server: None,
                    });
                found.push(Found {
                    project,
                    version: v.clone(),
                });
            }
            None => {
                let mut f = f;
                f.downloads
                    .retain(|u| is_allowed_download(u, &options.extra_origins));
                if f.downloads.is_empty() || f.sha1.is_none() {
                    plan.unknown.push(f.path.file_name().to_owned());
                } else {
                    direct.push(f);
                }
            }
        }
    }
    Ok(found)
}

fn find_curseforge(
    plan: &mut ImportPlan,
    pack: &crate::cfpack::CfPack,
    sources: &Sources<'_>,
) -> Result<Vec<Found>, ListError> {
    let wanted: Vec<_> = pack.files.iter().filter(|r| r.required).collect();
    for r in pack.files.iter().filter(|r| !r.required) {
        plan.left_out
            .push(format!("CurseForge file {} (switched off)", r.file_id));
    }
    if wanted.is_empty() {
        return Ok(Vec::new());
    }
    let ids: Vec<u64> = wanted.iter().map(|r| r.file_id).collect();
    let files: HashMap<String, ModVersion> = sources
        .curseforge
        .files(&ids)?
        .into_iter()
        .map(|v| (v.id.clone(), v))
        .collect();
    let mut project_ids: Vec<u64> = wanted.iter().map(|r| r.project_id).collect();
    project_ids.sort_unstable();
    project_ids.dedup();
    let projects: HashMap<String, ferrite_sources::curseforge::ClassifiedProject> = sources
        .curseforge
        .projects(&project_ids)?
        .into_iter()
        .map(|p| (p.project.id.clone(), p))
        .collect();
    let mut found = Vec::new();
    for r in wanted {
        let project = projects.get(&r.project_id.to_string());
        let Some(version) = files.get(&r.file_id.to_string()) else {
            plan.unknown.push(project.map_or_else(
                || format!("CurseForge file {} of project {}", r.file_id, r.project_id),
                |p| p.project.title.clone(),
            ));
            continue;
        };
        let Some(project) = project else {
            plan.unknown.push(version.file.file_name.clone());
            continue;
        };
        let is_mod = match project.class_id {
            Some(class) => class == ferrite_sources::curseforge::MODS_CLASS_ID,
            None => version
                .file
                .file_name
                .to_ascii_lowercase()
                .ends_with(".jar"),
        };
        if !is_mod {
            plan.not_mods += 1;
            continue;
        }
        found.push(Found {
            project: project.project.clone(),
            version: version.clone(),
        });
    }
    Ok(found)
}

/// Download the files no source knows into `staging`, checked against the
/// list's SHA-1. Names already in the mods folder are left out.
fn stage_direct(
    plan: &mut ImportPlan,
    mods: &ModManager,
    downloader: &Downloader,
    files: Vec<PackFile>,
    staging: &Path,
    cancel: &CancelToken,
) -> Result<(), ListError> {
    match fs::remove_dir_all(staging) {
        Ok(()) => {}
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
        Err(e) => return Err(io_err(staging)(e)),
    }
    if files.is_empty() {
        return Ok(());
    }
    fs::create_dir_all(staging).map_err(io_err(staging))?;
    let mods_dir = mods.mods_dir();
    let mut tasks = Vec::new();
    let mut names = HashSet::new();
    for f in files {
        let name = f.path.file_name().to_owned();
        if !names.insert(name.to_ascii_lowercase()) {
            continue;
        }
        if mods_dir.join(&name).exists() {
            plan.kept.push(Kept {
                title: name,
                version: String::new(),
            });
            continue;
        }
        let staged = staging.join(&name);
        tasks.push(
            DownloadTask::new(f.downloads[0].clone(), &staged)
                .sha1(f.sha1.clone())
                .size(f.size),
        );
        plan.direct.push(Direct {
            file_name: name,
            staged,
        });
    }
    if !tasks.is_empty() {
        downloader
            .run(tasks, cancel, &|_| {})
            .map_err(ferrite_mods::ModsError::from)?;
    }
    Ok(())
}

/// What [`apply`] did.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Applied {
    pub installed: Vec<InstalledMod>,
    /// Own jars put into the mods folder.
    pub copied: Vec<String>,
}

/// Install `plan` into the mods folder.
pub fn apply(
    plan: &ImportPlan,
    mods: &ModManager,
    cancel: &CancelToken,
    on_progress: &(dyn Fn(&Progress) + Sync),
) -> Result<Applied, ListError> {
    let installed = mods.apply(&plan.install, cancel, on_progress)?;
    let dir = mods.mods_dir();
    let mut copied = Vec::new();
    if !plan.direct.is_empty() {
        fs::create_dir_all(&dir).map_err(io_err(&dir))?;
    }
    for d in &plan.direct {
        let dest = dir.join(&d.file_name);
        if dest.exists() {
            continue;
        }
        if fs::rename(&d.staged, &dest).is_err() {
            fs::copy(&d.staged, &dest).map_err(io_err(&dest))?;
            let _ = fs::remove_file(&d.staged);
        }
        copied.push(d.file_name.clone());
    }
    Ok(Applied { installed, copied })
}
