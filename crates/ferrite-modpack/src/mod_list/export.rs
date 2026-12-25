//! Writing the mods of a game directory as a mod list.
//!
//! [`plan`] reads every jar in the mods folder, hashes it and asks the
//! list's source which file it is; [`write`] writes the list. Only the
//! references go into the file, never a jar.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::fs::{self, File};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};

use crate::{PackLoader, PackPath, is_allowed_download};
use ferrite_mods::model::{ModManifest, ModSource, is_safe_jar_name};
use ferrite_sources::curseforge::fingerprint;
use sha2::Digest;

use crate::mod_list::{ListError, ListFormat, Sources, io_err};

/// What to export.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExportRequest {
    pub format: ListFormat,
    /// The list's name (the profile's, usually).
    pub name: String,
    /// The list's version, free text.
    pub version: String,
    pub author: Option<String>,
    /// Minecraft version and loader the mods are for.
    pub minecraft: String,
    pub loader: PackLoader,
    /// The mods folder and the record of what the launcher installed
    /// there.
    pub mods_dir: PathBuf,
    pub manifest: ModManifest,
    /// Origins (`scheme://host[:port]`) a Modrinth list may download from
    /// besides the hosts the format allows, such as a Modrinth mirror.
    pub extra_origins: Vec<String>,
}

/// Where a listed mod is downloaded from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Reference {
    Modrinth {
        project_id: String,
        version_id: String,
        url: String,
    },
    CurseForge {
        project_id: u64,
        file_id: u64,
    },
}

/// A mod the list names.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Listed {
    pub title: String,
    pub file_name: String,
    pub sha1: String,
    pub sha512: String,
    pub size: u64,
    pub reference: Reference,
}

/// Why a jar of the mods folder is not in the list.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LeftOutReason {
    /// The list's source does not know the file (a mod added by hand from
    /// elsewhere, a changed or self-built jar, or a mod only the other
    /// source has). Naming it would mean packing the jar itself.
    Unknown,
    /// CurseForge could not be asked which file it is: no API key.
    NoCurseForgeKey,
    /// The source names a download address the format does not allow.
    DisallowedUrl(String),
    /// The launcher installed it, but its file is not in the mods folder.
    FileMissing,
    /// The mod is switched off, so the list goes without it as the game does.
    SwitchedOff,
    /// The file name is not one a list may carry.
    UnsafeName,
}

/// A jar (or recorded mod) that is not in the list.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LeftOut {
    pub title: String,
    pub file_name: String,
    /// Where the launcher installed it from, for a recorded mod.
    pub source: Option<ModSource>,
    pub reason: LeftOutReason,
}

/// What [`write`] will write.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExportPlan {
    pub request: ExportRequest,
    /// Sorted by title.
    pub listed: Vec<Listed>,
    pub left_out: Vec<LeftOut>,
    pub notes: Vec<String>,
}

/// A jar of the mods folder with its hashes.
struct Jar {
    file_name: String,
    title: Option<String>,
    source: Option<ModSource>,
    /// The project and version (file) id the launcher recorded, when the
    /// jar is still the file it installed.
    recorded: Option<(String, String)>,
    sha1: String,
    sha512: String,
    size: u64,
    fingerprint: u32,
}

fn read_jars(request: &ExportRequest) -> Result<(Vec<Jar>, Vec<LeftOut>), ListError> {
    let dir = &request.mods_dir;
    let mut names = Vec::new();
    match fs::read_dir(dir) {
        Ok(entries) => {
            for entry in entries {
                let entry = entry.map_err(io_err(dir))?;
                let name = entry.file_name().to_string_lossy().into_owned();
                let is_file = entry.file_type().map(|t| t.is_file()).unwrap_or(false);
                if is_file && name.to_ascii_lowercase().ends_with(".jar") {
                    names.push(name);
                }
            }
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
        Err(e) => return Err(io_err(dir)(e)),
    }
    names.sort_by_key(|n| n.to_ascii_lowercase());

    let mut jars = Vec::new();
    let mut left_out = Vec::new();
    for name in names {
        let entry = request
            .manifest
            .mods
            .iter()
            .find(|m| m.file_name.eq_ignore_ascii_case(&name));
        if !is_safe_jar_name(&name) || PackPath::parse(&format!("mods/{name}")).is_err() {
            left_out.push(LeftOut {
                title: entry.map_or_else(|| name.clone(), |m| m.title.clone()),
                file_name: name,
                source: entry.map(|m| m.source),
                reason: LeftOutReason::UnsafeName,
            });
            continue;
        }
        let path = dir.join(&name);
        let mut bytes = Vec::new();
        File::open(&path)
            .and_then(|mut f| f.read_to_end(&mut bytes))
            .map_err(io_err(&path))?;
        let sha1 = sha1_smol::Sha1::from(&bytes).digest().to_string();
        let sha512 = hex(&sha2::Sha512::digest(&bytes));
        let recorded = entry
            .filter(|m| {
                m.sha1
                    .as_deref()
                    .is_none_or(|h| h.eq_ignore_ascii_case(&sha1))
            })
            .map(|m| (m.project_id.clone(), m.version_id.clone()));
        jars.push(Jar {
            title: entry.map(|m| m.title.clone()),
            source: entry.map(|m| m.source),
            recorded,
            size: bytes.len() as u64,
            fingerprint: fingerprint(&bytes),
            sha1,
            sha512,
            file_name: name,
        });
    }
    for m in &request.manifest.mods {
        if !jars
            .iter()
            .any(|j| j.file_name.eq_ignore_ascii_case(&m.file_name))
            && !left_out
                .iter()
                .any(|l| l.file_name.eq_ignore_ascii_case(&m.file_name))
        {
            left_out.push(LeftOut {
                title: m.title.clone(),
                file_name: m.file_name.clone(),
                source: Some(m.source),
                reason: match m.off {
                    true => LeftOutReason::SwitchedOff,
                    false => LeftOutReason::FileMissing,
                },
            });
        }
    }
    Ok((jars, left_out))
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

/// Read the mods folder and find each jar at the list's source.
///
/// For a Modrinth list every jar is looked up on Modrinth by its SHA-1,
/// whatever source it was installed from (most mods are on both). For a
/// CurseForge list, mods installed from CurseForge are named by the ids
/// the launcher recorded; the rest are looked up by CurseForge's
/// fingerprint, which needs an API key.
pub fn plan(request: ExportRequest, sources: &Sources<'_>) -> Result<ExportPlan, ListError> {
    let (jars, mut left_out) = read_jars(&request)?;
    let mut notes = Vec::new();
    let mut listed = match request.format {
        ListFormat::Modrinth => list_modrinth(&request, &jars, sources, &mut left_out)?,
        ListFormat::CurseForge => list_curseforge(&jars, sources, &mut left_out, &mut notes)?,
    };
    listed.sort_by_key(|l| l.title.to_lowercase());
    left_out.sort_by_key(|l| l.title.to_lowercase());
    Ok(ExportPlan {
        request,
        listed,
        left_out,
        notes,
    })
}

fn list_modrinth(
    request: &ExportRequest,
    jars: &[Jar],
    sources: &Sources<'_>,
    left_out: &mut Vec<LeftOut>,
) -> Result<Vec<Listed>, ListError> {
    if jars.is_empty() {
        return Ok(Vec::new());
    }
    let hashes: Vec<String> = jars.iter().map(|j| j.sha1.clone()).collect();
    let found = sources.modrinth.versions_by_sha1(&hashes)?;
    // Titles of jars the launcher did not record.
    let mut ids: Vec<String> = jars
        .iter()
        .filter(|j| j.title.is_none())
        .filter_map(|j| found.get(&j.sha1))
        .map(|v| v.project_id.clone())
        .collect();
    ids.sort();
    ids.dedup();
    let titles: HashMap<String, String> = if ids.is_empty() {
        HashMap::new()
    } else {
        // Only names are missing when this fails.
        sources
            .modrinth
            .projects(&ids)
            .map(|ps| ps.into_iter().map(|p| (p.id, p.title)).collect())
            .unwrap_or_default()
    };
    let mut listed = Vec::new();
    for jar in jars {
        let Some(version) = found.get(&jar.sha1) else {
            left_out.push(left(jar, LeftOutReason::Unknown));
            continue;
        };
        let url = match version.file.url.clone() {
            Some(url) if is_allowed_download(&url, &request.extra_origins) => url,
            Some(url) => {
                left_out.push(left(jar, LeftOutReason::DisallowedUrl(url)));
                continue;
            }
            None => {
                left_out.push(left(jar, LeftOutReason::Unknown));
                continue;
            }
        };
        let title = jar
            .title
            .clone()
            .or_else(|| titles.get(&version.project_id).cloned())
            .unwrap_or_else(|| version.name.clone());
        listed.push(Listed {
            title,
            file_name: jar.file_name.clone(),
            sha1: jar.sha1.clone(),
            sha512: jar.sha512.clone(),
            size: jar.size,
            reference: Reference::Modrinth {
                project_id: version.project_id.clone(),
                version_id: version.id.clone(),
                url,
            },
        });
    }
    Ok(listed)
}

fn left(jar: &Jar, reason: LeftOutReason) -> LeftOut {
    LeftOut {
        title: jar.title.clone().unwrap_or_else(|| jar.file_name.clone()),
        file_name: jar.file_name.clone(),
        source: jar.source,
        reason,
    }
}

fn list_curseforge(
    jars: &[Jar],
    sources: &Sources<'_>,
    left_out: &mut Vec<LeftOut>,
    notes: &mut Vec<String>,
) -> Result<Vec<Listed>, ListError> {
    let mut listed = Vec::new();
    let mut rest = Vec::new();
    for jar in jars {
        let ids = match (&jar.recorded, jar.source) {
            (Some((p, f)), Some(ModSource::CurseForge)) => {
                p.parse::<u64>().ok().zip(f.parse::<u64>().ok())
            }
            _ => None,
        };
        match ids {
            Some((project_id, file_id)) => listed.push(curseforge_entry(
                jar,
                jar.title.clone().unwrap_or_else(|| jar.file_name.clone()),
                project_id,
                file_id,
            )),
            None => rest.push(jar),
        }
    }
    if rest.is_empty() {
        return Ok(listed);
    }
    if !sources.curseforge.has_api_key() {
        for jar in rest {
            left_out.push(left(jar, LeftOutReason::NoCurseForgeKey));
        }
        notes.push(
            "mods not installed from CurseForge can only be found there with a CurseForge API \
             key"
            .to_owned(),
        );
        return Ok(listed);
    }
    let fingerprints: Vec<u32> = rest.iter().map(|j| j.fingerprint).collect();
    let found = sources.curseforge.files_by_fingerprint(&fingerprints)?;
    let mut ids: Vec<u64> = found
        .values()
        .filter_map(|v| v.project_id.parse().ok())
        .collect();
    ids.sort_unstable();
    ids.dedup();
    let titles: HashMap<String, String> = if ids.is_empty() {
        HashMap::new()
    } else {
        sources
            .curseforge
            .projects(&ids)
            .map(|ps| {
                ps.into_iter()
                    .map(|p| (p.project.id, p.project.title))
                    .collect()
            })
            .unwrap_or_default()
    };
    for jar in rest {
        let ids = found.get(&jar.fingerprint).and_then(|v| {
            Some((
                v.project_id.parse::<u64>().ok()?,
                v.id.parse::<u64>().ok()?,
                v,
            ))
        });
        match ids {
            Some((project_id, file_id, version)) => {
                let title = jar
                    .title
                    .clone()
                    .or_else(|| titles.get(&version.project_id).cloned())
                    .unwrap_or_else(|| version.name.clone());
                listed.push(curseforge_entry(jar, title, project_id, file_id));
            }
            None => left_out.push(left(jar, LeftOutReason::Unknown)),
        }
    }
    Ok(listed)
}

fn curseforge_entry(jar: &Jar, title: String, project_id: u64, file_id: u64) -> Listed {
    Listed {
        title,
        file_name: jar.file_name.clone(),
        sha1: jar.sha1.clone(),
        sha512: jar.sha512.clone(),
        size: jar.size,
        reference: Reference::CurseForge {
            project_id,
            file_id,
        },
    }
}

/// `modrinth.index.json` for a plan.
pub fn modrinth_index(plan: &ExportPlan) -> serde_json::Value {
    let r = &plan.request;
    let files: Vec<serde_json::Value> = plan
        .listed
        .iter()
        .filter_map(|l| match &l.reference {
            Reference::Modrinth { url, .. } => Some(serde_json::json!({
                "path": format!("mods/{}", l.file_name),
                "hashes": {"sha1": l.sha1, "sha512": l.sha512},
                "downloads": [url],
                "fileSize": l.size,
            })),
            Reference::CurseForge { .. } => None,
        })
        .collect();
    let mut dependencies = BTreeMap::new();
    dependencies.insert("minecraft", r.minecraft.clone());
    let key = match &r.loader {
        PackLoader::Fabric(_) => "fabric-loader",
        PackLoader::NeoForge(_) => "neoforge",
        PackLoader::Quilt(_) => "quilt-loader",
        PackLoader::Forge(_) => "forge",
    };
    dependencies.insert(key, r.loader.version().to_owned());
    let mut index = serde_json::json!({
        "formatVersion": 1,
        "game": "minecraft",
        "versionId": r.version,
        "name": r.name,
        "files": files,
        "dependencies": dependencies,
    });
    if let Some(author) = &r.author {
        index["summary"] = serde_json::Value::from(format!("Mods by {author}"));
    }
    index
}

/// `manifest.json` for a plan.
pub fn curseforge_manifest(plan: &ExportPlan) -> serde_json::Value {
    let r = &plan.request;
    let files: Vec<serde_json::Value> = plan
        .listed
        .iter()
        .filter_map(|l| match l.reference {
            Reference::CurseForge {
                project_id,
                file_id,
            } => Some(serde_json::json!({
                "projectID": project_id,
                "fileID": file_id,
                "required": true,
            })),
            Reference::Modrinth { .. } => None,
        })
        .collect();
    let loader = format!(
        "{}-{}",
        r.loader.name().to_ascii_lowercase(),
        r.loader.version()
    );
    serde_json::json!({
        "minecraft": {
            "version": r.minecraft,
            "modLoaders": [{"id": loader, "primary": true}],
        },
        "manifestType": "minecraftModpack",
        "manifestVersion": 1,
        "name": r.name,
        "version": r.version,
        "author": r.author.clone().unwrap_or_default(),
        "files": files,
        "overrides": "overrides",
    })
}

/// Write the list to `dest` (replacing a file there). The file is written
/// next to `dest` first and moved into place when complete. Fails with
/// [`ListError::Empty`] when the plan lists no mod.
pub fn write(plan: &ExportPlan, dest: &Path) -> Result<(), ListError> {
    if plan.listed.is_empty() {
        return Err(ListError::Empty);
    }
    let (name, json) = match plan.request.format {
        ListFormat::Modrinth => (crate::mrpack::INDEX_FILE, modrinth_index(plan)),
        ListFormat::CurseForge => (crate::cfpack::MANIFEST_FILE, curseforge_manifest(plan)),
    };
    let bytes = serde_json::to_vec_pretty(&json).expect("JSON serializes");
    if let Some(parent) = dest.parent().filter(|p| !p.as_os_str().is_empty()) {
        fs::create_dir_all(parent).map_err(io_err(parent))?;
    }
    let mut tmp_name = dest.file_name().unwrap_or_default().to_os_string();
    tmp_name.push(".ferrite-part");
    let tmp = dest.with_file_name(tmp_name);
    let zip_err = |e: zip::result::ZipError| ListError::Zip {
        path: dest.to_owned(),
        message: e.to_string(),
    };
    let result = (|| {
        let file = File::create(&tmp).map_err(io_err(&tmp))?;
        let mut zip = zip::ZipWriter::new(file);
        let options = zip::write::SimpleFileOptions::default()
            .compression_method(zip::CompressionMethod::Deflated);
        zip.start_file(name, options).map_err(zip_err)?;
        zip.write_all(&bytes).map_err(io_err(&tmp))?;
        let file = zip.finish().map_err(zip_err)?;
        file.sync_all().map_err(io_err(&tmp))?;
        drop(file);
        if cfg!(windows) && dest.exists() {
            fs::remove_file(dest).map_err(io_err(dest))?;
        }
        fs::rename(&tmp, dest).map_err(io_err(dest))
    })();
    if result.is_err() {
        let _ = fs::remove_file(&tmp);
    }
    result
}

/// The titles of the left-out jars, for a message.
pub fn left_out_titles(plan: &ExportPlan) -> Vec<String> {
    let mut seen = HashSet::new();
    plan.left_out
        .iter()
        .filter(|l| seen.insert(l.title.clone()))
        .map(|l| l.title.clone())
        .collect()
}

impl LeftOutReason {
    /// One line for the reason, for a list of left-out mods.
    pub fn describe(&self, format: ListFormat) -> String {
        match self {
            LeftOutReason::Unknown => format!("{format} does not know this file"),
            LeftOutReason::NoCurseForgeKey => {
                "CurseForge could not be asked without an API key".to_owned()
            }
            LeftOutReason::DisallowedUrl(url) => {
                format!("{format} names a download address a list may not use ({url})")
            }
            LeftOutReason::SwitchedOff => "it is switched off".to_owned(),
            LeftOutReason::FileMissing => "its file is not in the mods folder".to_owned(),
            LeftOutReason::UnsafeName => "its file name cannot be put in a list".to_owned(),
        }
    }
}
