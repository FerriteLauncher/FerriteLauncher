//! A game directory by itself, of a launcher Ferrite does not know.

use std::path::Path;

use super::{Install, Instance, Kind, folder_name};
use crate::version::{Loader, is_minecraft};

/// What the game or its mods make in every game directory.
const SIGNS: [&str; 6] = [
    "options.txt",
    "servers.dat",
    "saves",
    "mods",
    "resourcepacks",
    "shaderpacks",
];

pub fn read(root: &Path) -> Option<Install> {
    if !SIGNS.iter().any(|s| root.join(s).exists()) {
        return None;
    }
    let mut name = folder_name(root);
    // `My pack/.minecraft` is better known by the folder around it.
    if [".minecraft", "minecraft"].contains(&name.as_str()) {
        name = root.parent().map_or(name, folder_name);
    }
    let key = root.display().to_string();
    let mut instance = Instance::new(Kind::Folder, key, name, root.to_owned());
    // Nothing says which version it is; the world played last knows.
    let worlds = ferrite_worlds::list(root).unwrap_or_default();
    instance.last_played = worlds.iter().find_map(|w| w.last_played);
    instance.minecraft = worlds
        .into_iter()
        .find_map(|w| w.version)
        .filter(|v| is_minecraft(v));
    instance.loader = guess_loader(root, instance.minecraft.as_deref());
    Some(Install {
        kind: Kind::Folder,
        root: root.to_owned(),
        instances: vec![instance],
        unreadable: Vec::new(),
    })
}

/// The loader that left its settings in the folder. Without a version, as
/// nothing tells it.
fn guess_loader(root: &Path, minecraft: Option<&str>) -> Option<Loader> {
    let has = |path: &str| root.join(path).exists();
    let name = if has("config/neoforge-client.toml") || has("config/neoforge-common.toml") {
        "NeoForge"
    } else if has("config/forge-client.toml") || has("config/fml.toml") {
        "Forge"
    } else if has("config/quilt-loader.txt") || has(".quilt") {
        "Quilt"
    } else if has(".fabric") || has("config/fabric") {
        "Fabric"
    } else {
        return None;
    };
    Some(Loader::new(name, None, minecraft))
}
