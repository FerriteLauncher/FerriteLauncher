//! GDLauncher (the one called Carbon, since 2023).
//!
//! An instance is a folder in `data/instances` with an `instance.json` and
//! the game directory `instance`. Where its mods come from is in a database
//! that is not read; Ferrite asks Modrinth about them instead.
//!
//! Checked against the source at commit `68a3c6c` (December 2026).

use std::path::{Path, PathBuf};

use serde::Deserialize;

use super::{
    Install, Instance, Kind, NotTaken, count, folder_name, folders_in, seconds_of_text, set_java,
};
use crate::places::{GDLAUNCHER_VARIABLE, Places};
use crate::version::Loader;
use crate::{java, text};

/// Holds the folder that replaces `data`, when the user moved it.
const MOVED: &str = "runtime_path_override";

pub fn usual_folders(places: &Places) -> Vec<PathBuf> {
    let mut out: Vec<PathBuf> = places.told(GDLAUNCHER_VARIABLE).into_iter().collect();
    out.push(places.data.join("gdlauncher_carbon"));
    out
}

pub fn read(root: &Path) -> Option<Install> {
    let moved = text::read(&root.join(MOVED))
        .ok()
        .map(|t| PathBuf::from(t.trim()))
        .filter(|p| p.is_absolute());
    let (own, folders) = if is_instance(root) {
        (root.to_owned(), vec![root.to_owned()])
    } else {
        moved
            .into_iter()
            .chain([root.join("data"), root.to_owned()])
            .flat_map(|d| [d.join("instances"), d])
            .map(|d| (d.clone(), folders_in(&d)))
            .find(|(_, f)| f.iter().any(|f| is_instance(f)))?
    };
    let mut install = Install {
        kind: Kind::GdLauncher,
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
                let mut instance = convert(&folder, file);
                instance.own.push(own.clone());
                install.instances.push(instance);
            }
            Err(e) => install
                .unreadable
                .push((folder_name(&folder), e.to_string())),
        }
    }
    Some(install)
}

/// ATLauncher has files of that name too.
fn is_instance(folder: &Path) -> bool {
    #[derive(Deserialize)]
    struct Shape {
        #[allow(dead_code)]
        game_configuration: serde::de::IgnoredAny,
    }
    text::read_json::<Shape>(&folder.join("instance.json")).is_ok()
}

#[derive(Deserialize)]
struct InstanceFile {
    name: Option<String>,
    last_played: Option<String>,
    seconds_played: Option<serde_json::Value>,
    game_configuration: Configuration,
    pre_launch_hook: Option<String>,
    post_exit_hook: Option<String>,
    wrapper_command: Option<String>,
}

#[derive(Deserialize)]
struct Configuration {
    /// An object, or the name of a version made by hand.
    version: Option<serde_json::Value>,
    extra_java_args: Option<String>,
    memory: Option<Memory>,
    game_resolution: Option<String>,
    java_override: Option<serde_json::Value>,
}

#[derive(Deserialize)]
struct Memory {
    min_mb: Option<u64>,
    max_mb: Option<u64>,
}

fn convert(folder: &Path, file: InstanceFile) -> Instance {
    let key = folder_name(folder);
    let name = file.name.filter(|n| !n.trim().is_empty());
    let mut instance = Instance::new(
        Kind::GdLauncher,
        &key,
        name.unwrap_or_else(|| key.clone()),
        folder.join("instance"),
    );
    let config = file.game_configuration;
    let version = config.version.unwrap_or_default();
    instance.minecraft = version["release"].as_str().map(str::to_owned);
    let loader = &version["modloaders"][0];
    instance.loader = loader["type"].as_str().map(|kind| {
        Loader::new(
            kind,
            loader["version"].as_str(),
            instance.minecraft.as_deref(),
        )
    });
    if let Some(java) = config
        .java_override
        .as_ref()
        .and_then(|j| j["Path"].as_str())
    {
        instance.not_taken.push(NotTaken::Java(java.to_owned()));
    }
    let args = java::split(config.extra_java_args.as_deref().unwrap_or_default());
    let memory = config.memory;
    set_java(
        &mut instance,
        args,
        memory.as_ref().and_then(|m| m.min_mb),
        memory.as_ref().and_then(|m| m.max_mb),
    );
    // `custom:1920x1080`
    instance.resolution = config.game_resolution.and_then(|r| {
        let (w, h) = r.split_once(':')?.1.split_once('x')?;
        Some((w.parse().ok()?, h.parse().ok()?))
    });
    let commands = [
        file.pre_launch_hook,
        file.post_exit_hook,
        file.wrapper_command,
    ];
    if commands.into_iter().flatten().any(|c| !c.trim().is_empty()) {
        instance.not_taken.push(NotTaken::Commands);
    }
    instance.last_played = file.last_played.as_deref().and_then(seconds_of_text);
    instance.played = count(file.seconds_played.as_ref());
    instance
}
