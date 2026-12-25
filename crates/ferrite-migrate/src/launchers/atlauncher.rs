//! ATLauncher.
//!
//! An instance is a folder in `instances` that is the game directory, with
//! an `instance.json`. That file is the version's JSON of Mojang with a part
//! `launcher` added, which has the name, the loader and the mods. Mods that
//! are switched off are moved to a folder `disabledmods`. It counts how often
//! an instance was played, but the time it only tells its server.
//!
//! Checked against the source of 3.4.44.0 Beta (commit `085a025`, December
//! 2026).

use std::path::{Path, PathBuf};

use ferrite_mods::model::ModSource;
use serde::Deserialize;

use super::{
    Hash, Install, Instance, Kind, NotTaken, Origin, channel_of_name, channel_of_number,
    folder_name, folders_in, seconds_of_text, set_java,
};
use crate::places::Places;
use crate::version::Loader;
use crate::{java, text};

/// Where ATLauncher puts the mods that are switched off.
pub const DISABLED_MODS: &str = "disabledmods";

pub fn usual_folders(places: &Places) -> Vec<PathBuf> {
    let (home, data) = (&places.home, &places.data);
    // Its data is beside its program. The first is where its installer for
    // Windows and its packages for Linux put it.
    let mut out = vec![
        data.join("ATLauncher"),
        data.join("atlauncher"),
        home.join(".var/app/com.atlauncher.ATLauncher/data"),
        home.join(".var/app/com.atlauncher.ATLauncher/data/ATLauncher"),
        home.join("ATLauncher"),
        home.join("Desktop/ATLauncher"),
        home.join("Downloads/ATLauncher"),
    ];
    out.extend(places.documents.iter().map(|d| d.join("ATLauncher")));
    if cfg!(target_os = "macos") {
        out.push("/Applications/ATLauncher.app/Contents/Java".into());
    }
    out
}

pub fn read(root: &Path) -> Option<Install> {
    let folders = if is_instance(root) {
        vec![root.to_owned()]
    } else {
        [root.join("instances"), root.to_owned()]
            .iter()
            .map(|d| folders_in(d))
            .find(|f| f.iter().any(|f| is_instance(f)))?
    };
    let global: Settings =
        text::read_json(&root.join("configs/ATLauncher.json")).unwrap_or_default();
    let mut install = Install {
        kind: Kind::AtLauncher,
        root: root.to_owned(),
        instances: Vec::new(),
        unreadable: Vec::new(),
    };
    for folder in folders {
        let path = folder.join("instance.json");
        if !path.is_file() {
            continue;
        }
        match text::read_json::<InstanceFile>(&path) {
            Ok(file) => {
                let mut instance = convert(&folder, file, &global);
                instance.own.push(root.to_owned());
                install.instances.push(instance);
            }
            Err(e) => install
                .unreadable
                .push((folder_name(&folder), e.to_string())),
        }
    }
    Some(install)
}

/// GDLauncher has files of that name too, without the part `launcher`.
fn is_instance(folder: &Path) -> bool {
    #[derive(Deserialize)]
    struct Shape {
        #[allow(dead_code)]
        launcher: serde::de::IgnoredAny,
    }
    text::read_json::<Shape>(&folder.join("instance.json")).is_ok()
}

#[derive(Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
struct Settings {
    maximum_memory: Option<u64>,
}

#[derive(Deserialize)]
struct InstanceFile {
    /// The Minecraft version.
    id: Option<String>,
    launcher: Launcher,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Launcher {
    name: Option<String>,
    loader_version: Option<LoaderVersion>,
    maximum_memory: Option<u64>,
    java_path: Option<String>,
    java_arguments: Option<String>,
    pre_launch_command: Option<String>,
    post_exit_command: Option<String>,
    wrapper_command: Option<String>,
    last_played: Option<serde_json::Value>,
    #[serde(default)]
    mods: Vec<serde_json::Value>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct LoaderVersion {
    version: Option<String>,
    #[serde(rename = "type")]
    kind: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Mod {
    name: Option<String>,
    version: Option<String>,
    file: String,
    #[serde(alias = "curseModId")]
    curse_forge_project_id: Option<u64>,
    #[serde(alias = "curseFileId")]
    curse_forge_file_id: Option<u64>,
    #[serde(alias = "curseFile")]
    curse_forge_file: Option<CurseForgeFile>,
    modrinth_version: Option<ModrinthVersion>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct CurseForgeFile {
    release_type: Option<u64>,
    #[serde(default)]
    hashes: Vec<Value>,
}

#[derive(Deserialize)]
struct Value {
    #[serde(default)]
    value: String,
}

#[derive(Deserialize)]
struct ModrinthVersion {
    id: String,
    #[serde(alias = "projectId")]
    project_id: String,
    #[serde(alias = "versionNumber")]
    version_number: Option<String>,
    #[serde(alias = "versionType")]
    version_type: Option<String>,
    #[serde(default)]
    files: Vec<ModrinthFile>,
}

#[derive(Deserialize)]
struct ModrinthFile {
    filename: Option<String>,
    #[serde(default)]
    hashes: std::collections::BTreeMap<String, String>,
}

fn convert(folder: &Path, file: InstanceFile, global: &Settings) -> Instance {
    let key = folder_name(folder);
    let own = file.launcher;
    let filled = |t: Option<String>| t.map(|t| t.trim().to_owned()).filter(|t| !t.is_empty());
    let name = filled(own.name).unwrap_or_else(|| key.clone());
    let mut instance = Instance::new(Kind::AtLauncher, &key, name, folder.to_owned());
    instance.minecraft = filled(file.id);
    instance.loader = own.loader_version.and_then(|l| {
        let kind = l.kind.filter(|k| k != "Dummy")?;
        Some(Loader::new(
            &kind,
            l.version.as_deref(),
            instance.minecraft.as_deref(),
        ))
    });
    if let Some(java) = filled(own.java_path) {
        instance.not_taken.push(NotTaken::Java(java));
    }
    let args = java::split(own.java_arguments.as_deref().unwrap_or_default());
    let memory = own.maximum_memory.or(global.maximum_memory);
    set_java(&mut instance, args, None, memory);
    let commands = [
        own.pre_launch_command,
        own.post_exit_command,
        own.wrapper_command,
    ];
    if commands.into_iter().any(|c| filled(c).is_some()) {
        instance.not_taken.push(NotTaken::Commands);
    }
    instance.last_played = own
        .last_played
        .as_ref()
        .and_then(|t| t.as_str())
        .and_then(seconds_of_text);
    instance.origins = own
        .mods
        .into_iter()
        .filter_map(|m| serde_json::from_value::<Mod>(m).ok())
        .filter_map(origin)
        .collect();
    instance
}

fn origin(m: Mod) -> Option<Origin> {
    let file_name = m.file.trim_end_matches(".disabled").to_owned();
    if let Some(v) = m.modrinth_version {
        let file = v
            .files
            .iter()
            .find(|f| f.filename.as_deref() == Some(&file_name))
            .or(v.files.first());
        return Some(Origin {
            hash: file
                .and_then(|f| f.hashes.get("sha1"))
                .and_then(|h| Hash::of_length(h)),
            file_name,
            source: ModSource::Modrinth,
            project_id: v.project_id,
            version_id: v.id,
            title: m.name,
            version: v.version_number.or(m.version),
            channel: channel_of_name(v.version_type.as_deref()),
        });
    }
    let (project, file) = m.curse_forge_project_id.zip(m.curse_forge_file_id)?;
    let details = m.curse_forge_file;
    Some(Origin {
        file_name,
        source: ModSource::CurseForge,
        project_id: project.to_string(),
        version_id: file.to_string(),
        title: m.name,
        version: m.version,
        channel: channel_of_number(details.as_ref().and_then(|d| d.release_type)),
        hash: details
            .iter()
            .flat_map(|d| &d.hashes)
            .find_map(|h| Hash::of_length(&h.value)),
    })
}
