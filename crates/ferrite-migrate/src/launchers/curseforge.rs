//! The CurseForge app.
//!
//! Its instances (*profiles*) are folders in `minecraft/Instances`, which are
//! game directories, each with a `minecraftinstance.json` that describes it
//! and names each mod's project and file.
//!
//! The app is closed source. The file is read as the importers of the
//! Modrinth App (commit `40db6f5`, December 2026) and GDLauncher (`68a3c6c`,
//! December 2026) read it, and its list of mods as the CurseForge API
//! describes the same objects.
//!
//! None of them knows of `timePlayed`, which newer files have. It is in
//! milliseconds: in files of one instance that were published one after the
//! other, it grew by 9 986 359 while `lastPlayed` went on by 13 180 000 ms.

use std::path::{Path, PathBuf};

use ferrite_mods::model::ModSource;
use serde::Deserialize;

use super::{
    Hash, Install, Instance, Kind, Origin, channel_of_number, count, folder_name, folders_in,
    seconds_of_text, set_java,
};
use crate::places::Places;
use crate::version::Loader;
use crate::{java, text};

const INSTANCE_FILE: &str = "minecraftinstance.json";

pub fn usual_folders(places: &Places) -> Vec<PathBuf> {
    let mut out: Vec<PathBuf> = [&places.data, &places.local_data]
        .into_iter()
        .filter_map(|d| moved_to(&d.join("CurseForge/settings.json")))
        .collect();
    out.push(places.home.join("curseforge/minecraft"));
    out.extend(
        places
            .documents
            .iter()
            .map(|d| d.join("curseforge/minecraft")),
    );
    out
}

/// Where the app's settings say that the instances are, when they were moved
/// to another disk. Nobody says how the setting is called, so any folder
/// they name that has instances is the one.
fn moved_to(settings: &Path) -> Option<PathBuf> {
    fn search(value: &serde_json::Value) -> Option<PathBuf> {
        match value {
            serde_json::Value::String(s) => {
                let path = Path::new(s.trim());
                let has = |p: &Path| p.join("Instances").is_dir();
                if !path.is_absolute() {
                    None
                } else if has(path) {
                    Some(path.to_owned())
                } else if has(&path.join("minecraft")) {
                    Some(path.join("minecraft"))
                } else {
                    path.parent()
                        .filter(|p| path.ends_with("Instances") && has(p))
                        .map(Path::to_owned)
                }
            }
            serde_json::Value::Array(a) => a.iter().find_map(search),
            serde_json::Value::Object(o) => o.values().find_map(search),
            _ => None,
        }
    }
    search(&text::read_json(settings).ok()?)
}

pub fn read(root: &Path) -> Option<Install> {
    // `root` can be the folder around them, that of the instances, or one.
    let folders = if root.join(INSTANCE_FILE).is_file() {
        vec![root.to_owned()]
    } else {
        ["Instances", "minecraft/Instances", "."]
            .iter()
            .map(|d| folders_in(&root.join(d)))
            .find(|f| f.iter().any(|f| f.join(INSTANCE_FILE).is_file()))?
    };
    let mut install = Install {
        kind: Kind::CurseForge,
        root: root.to_owned(),
        instances: Vec::new(),
        unreadable: Vec::new(),
    };
    for folder in folders {
        let path = folder.join(INSTANCE_FILE);
        if !path.is_file() {
            continue;
        }
        match text::read_json::<InstanceFile>(&path) {
            Ok(file) => install.instances.push(convert(&folder, file)),
            Err(e) => install
                .unreadable
                .push((folder_name(&folder), e.to_string())),
        }
    }
    Some(install)
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct InstanceFile {
    name: Option<String>,
    game_version: Option<String>,
    base_mod_loader: Option<BaseLoader>,
    last_played: Option<String>,
    time_played: Option<serde_json::Value>,
    allocated_memory: Option<u64>,
    #[serde(default)]
    is_memory_override: Option<bool>,
    java_args_override: Option<String>,
    #[serde(default)]
    installed_addons: Vec<serde_json::Value>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct BaseLoader {
    name: Option<String>,
    minecraft_version: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Addon {
    #[serde(alias = "addonID")]
    addon_id: u64,
    name: Option<String>,
    file_name_on_disk: Option<String>,
    installed_file: AddonFile,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct AddonFile {
    id: u64,
    file_name: Option<String>,
    display_name: Option<String>,
    release_type: Option<u64>,
    #[serde(default)]
    hashes: Vec<FileHash>,
}

#[derive(Deserialize)]
struct FileHash {
    #[serde(default)]
    value: String,
}

/// The loader in a name such as `fabric-0.16.9-1.21.1`, `forge-47.2.0` or
/// `neoforge-21.1.77`.
fn loader(name: &str, minecraft: Option<&str>) -> Loader {
    let (kind, version) = name.split_once('-').unwrap_or((name, ""));
    let version = minecraft.map_or(version, |mc| {
        let without = version
            .strip_prefix(mc)
            .and_then(|v| v.strip_prefix('-'))
            .unwrap_or(version);
        without
            .strip_suffix(mc)
            .and_then(|v| v.strip_suffix('-'))
            .unwrap_or(without)
    });
    Loader::new(kind, Some(version), minecraft)
}

fn convert(folder: &Path, file: InstanceFile) -> Instance {
    let key = folder_name(folder);
    let name = file.name.filter(|n| !n.trim().is_empty());
    let mut instance = Instance::new(
        Kind::CurseForge,
        &key,
        name.unwrap_or_else(|| key.clone()),
        folder.to_owned(),
    );
    let base = file.base_mod_loader;
    instance.minecraft = file
        .game_version
        .or_else(|| base.as_ref().and_then(|b| b.minecraft_version.clone()))
        .filter(|v| !v.is_empty());
    instance.loader = base
        .and_then(|b| b.name)
        .filter(|n| !n.is_empty())
        .map(|n| loader(&n, instance.minecraft.as_deref()));
    instance.last_played = file.last_played.as_deref().and_then(seconds_of_text);
    instance.played = count(file.time_played.as_ref())
        .map(|ms| ms / 1000)
        .filter(|s| *s > 0);
    let memory = file
        .allocated_memory
        .filter(|_| file.is_memory_override == Some(true));
    let args = java::split(file.java_args_override.as_deref().unwrap_or_default());
    set_java(&mut instance, args, None, memory);
    instance.origins = file
        .installed_addons
        .into_iter()
        .filter_map(|a| serde_json::from_value::<Addon>(a).ok())
        .filter_map(|a| {
            let on_disk = a.file_name_on_disk.filter(|n| !n.is_empty());
            let file_name = on_disk.or_else(|| a.installed_file.file_name.clone())?;
            Some(Origin {
                file_name: file_name.trim_end_matches(".disabled").to_owned(),
                source: ModSource::CurseForge,
                project_id: a.addon_id.to_string(),
                version_id: a.installed_file.id.to_string(),
                title: a.name,
                version: a.installed_file.display_name.or(a.installed_file.file_name),
                channel: channel_of_number(a.installed_file.release_type),
                hash: a
                    .installed_file
                    .hashes
                    .iter()
                    .find_map(|h| Hash::of_length(&h.value)),
            })
        })
        .collect();
    instance
}
