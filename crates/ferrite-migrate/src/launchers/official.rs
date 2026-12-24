//! The launcher of Mojang.
//!
//! It keeps everything in `.minecraft`: its *installations* in
//! `launcher_profiles.json` (the one from the Microsoft Store has a file of
//! its own beside it, in the same folder), the versions in `versions`, and
//! the game files next to them. Installations use that one folder together
//! unless one was given a game directory of its own.
//!
//! The launcher is closed source; the files are described at
//! <https://minecraft.wiki/w/Launcher_profiles.json>.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use serde::Deserialize;

use super::{Install, Instance, Kind, NotTaken, seconds_of_text, set_java};
use crate::places::Places;
use crate::{java, text, version};

const PROFILE_FILES: [&str; 2] = [
    "launcher_profiles.json",
    "launcher_profiles_microsoft_store.json",
];

pub fn usual_folders(places: &Places) -> Vec<PathBuf> {
    vec![
        // Windows, then macOS, then Linux.
        places.data.join(".minecraft"),
        places.data.join("minecraft"),
        places.home.join(".minecraft"),
        // As a Flatpak and as a Snap.
        places.home.join(".var/app/com.mojang.Minecraft/.minecraft"),
        places
            .home
            .join(".var/app/com.mojang.Minecraft/data/minecraft"),
        places.home.join("snap/mc-installer/current/.minecraft"),
    ]
}

/// Older files also hold accounts beside the profiles; they are skipped.
#[derive(Deserialize)]
struct ProfilesFile {
    #[serde(default)]
    profiles: BTreeMap<String, serde_json::Value>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct LauncherProfile {
    name: Option<String>,
    #[serde(rename = "type")]
    kind: Option<String>,
    last_version_id: Option<String>,
    last_used: Option<String>,
    game_dir: Option<String>,
    java_args: Option<String>,
    java_dir: Option<String>,
    resolution: Option<Size>,
}

#[derive(Deserialize)]
struct Size {
    width: Option<u32>,
    height: Option<u32>,
}

pub fn read(root: &Path) -> Option<Install> {
    let mut found = false;
    let mut install = Install {
        kind: Kind::Official,
        root: root.to_owned(),
        instances: Vec::new(),
        unreadable: Vec::new(),
    };
    for name in PROFILE_FILES {
        let path = root.join(name);
        if !path.is_file() {
            continue;
        }
        found = true;
        let file: ProfilesFile = match text::read_json(&path) {
            Ok(f) => f,
            Err(e) => {
                install.unreadable.push((name.to_owned(), e.to_string()));
                continue;
            }
        };
        for (key, value) in file.profiles {
            let profile = match serde_json::from_value::<LauncherProfile>(value) {
                Ok(p) => p,
                Err(e) => {
                    install.unreadable.push((key, e.to_string()));
                    continue;
                }
            };
            let instance = read_profile(root, key, profile);
            // Both launchers write the same installations; the one that was
            // used later knows better.
            match install.instances.iter_mut().find(|i| i.key == instance.key) {
                Some(before) if before.last_played < instance.last_played => *before = instance,
                Some(_) => {}
                None => install.instances.push(instance),
            }
        }
    }
    install
        .instances
        .sort_by(|a, b| b.last_played.cmp(&a.last_played).then(a.name.cmp(&b.name)));
    found.then_some(install)
}

fn read_profile(root: &Path, key: String, profile: LauncherProfile) -> Instance {
    let filled = |t: Option<String>| t.map(|t| t.trim().to_owned()).filter(|t| !t.is_empty());
    let kind = profile.kind.as_deref().unwrap_or_default();
    let version_id = filled(profile.last_version_id).unwrap_or_else(|| match kind {
        "latest-snapshot" => "latest-snapshot".to_owned(),
        _ => "latest-release".to_owned(),
    });
    let name = filled(profile.name).unwrap_or_else(|| match kind {
        "latest-release" => "Latest release".to_owned(),
        "latest-snapshot" => "Latest snapshot".to_owned(),
        _ => version_id.clone(),
    });
    let game_dir = filled(profile.game_dir).map_or_else(|| root.to_owned(), |d| root.join(d));
    let versions = version::installed(&root.join("versions"), &version_id);

    let mut instance = Instance::new(Kind::Official, key, name, game_dir);
    instance.own.push(root.to_owned());
    instance.minecraft = versions.minecraft;
    instance.loader = versions.loader;
    instance.last_played = profile.last_used.as_deref().and_then(seconds_of_text);
    instance.resolution = profile.resolution.and_then(|s| s.width.zip(s.height));
    if let Some(java) = filled(profile.java_dir) {
        instance.not_taken.push(NotTaken::Java(java));
    }
    let args = java::split(profile.java_args.as_deref().unwrap_or_default());
    set_java(&mut instance, args, None, None);
    instance
}
