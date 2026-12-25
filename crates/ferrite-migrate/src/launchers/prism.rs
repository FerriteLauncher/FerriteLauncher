//! Prism Launcher and MultiMC, which share their files' format.
//!
//! An instance is a folder with an `instance.cfg` (settings), an
//! `mmc-pack.json` (the versions of Minecraft and of the loader, as
//! *components*) and the game directory, `minecraft` or `.minecraft`. Prism
//! also notes where mods come from, one file each in `mods/.index`.
//!
//! Checked against the source of Prism Launcher 12.0.0 (commit `40dc36e`,
//! December 2026) and MultiMC (`b56ab2e`, November 2026).

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use ferrite_mods::model::ModSource;
use serde::Deserialize;

use super::{
    Hash, Install, Instance, Kind, NotTaken, Origin, channel_of_name, folder_name, folders_in,
    seconds, set_java,
};
use crate::java;
use crate::places::{PRISM_VARIABLE, Places};
use crate::text::{self, Config};
use crate::version::Loader;

/// The launchers' own settings, by which their folders are known.
const CONFIGS: [(&str, Kind); 3] = [
    ("prismlauncher.cfg", Kind::Prism),
    ("polymc.cfg", Kind::Prism),
    ("multimc.cfg", Kind::MultiMc),
];

pub fn usual_folders(places: &Places) -> Vec<PathBuf> {
    let (home, data) = (&places.home, &places.data);
    let mut out: Vec<PathBuf> = places.told(PRISM_VARIABLE).into_iter().collect();
    out.extend([
        data.join("PrismLauncher"),
        // Flatpak, Snap, and Scoop on Windows.
        home.join(".var/app/org.prismlauncher.PrismLauncher/data/PrismLauncher"),
        home.join("snap/prismlauncher/common"),
        home.join("scoop/persist/prismlauncher"),
        data.join("PolyMC"),
        home.join(".var/app/org.polymc.PolyMC/data/PolyMC"),
    ]);
    out
}

/// MultiMC keeps its data beside its program, wherever that was unpacked.
/// These are the places people use.
pub fn usual_folders_of_multimc(places: &Places) -> Vec<PathBuf> {
    let (home, data) = (&places.home, &places.data);
    let mut out = vec![
        data.join("multimc"),
        data.join("MultiMC"),
        home.join("MultiMC"),
        home.join("Desktop/MultiMC"),
        home.join("Downloads/MultiMC"),
        home.join("scoop/persist/multimc"),
    ];
    out.extend(places.documents.iter().map(|d| d.join("MultiMC")));
    if cfg!(windows) {
        out.extend(["C:\\MultiMC", "C:\\Program Files\\MultiMC"].map(PathBuf::from));
        out.push("C:\\Program Files (x86)\\MultiMC".into());
    }
    if cfg!(target_os = "macos") {
        out.push("/Applications/MultiMC.app/Data".into());
        out.push(home.join("Applications/MultiMC.app/Data"));
    }
    out
}

#[derive(Deserialize)]
struct Groups {
    #[serde(default)]
    groups: BTreeMap<String, Group>,
}

#[derive(Deserialize)]
struct Group {
    #[serde(default)]
    instances: Vec<String>,
}

pub fn read(root: &Path) -> Option<Install> {
    let (config, kind) = CONFIGS.iter().find(|(name, _)| root.join(name).is_file())?;
    let mut install = Install {
        kind: *kind,
        root: root.to_owned(),
        instances: Vec::new(),
        unreadable: Vec::new(),
    };
    let global = match Config::read(&root.join(config)) {
        Ok(c) => c,
        Err(e) => {
            install
                .unreadable
                .push(((*config).to_owned(), e.to_string()));
            Config::default()
        }
    };
    // Relative paths are meant from the launcher's folder.
    let mut dirs = vec![root.join(global.get("InstanceDir").unwrap_or("instances"))];
    let more = global
        .get("AdditionalInstanceDirs")
        .and_then(|d| serde_json::from_str::<Vec<String>>(d).ok());
    dirs.extend(more.into_iter().flatten().map(|d| root.join(d)));
    dirs.dedup();

    // Prism has the groups beside its settings since version 11.
    let groups = std::iter::once(root)
        .chain(dirs.iter().map(PathBuf::as_path))
        .find_map(|d| text::read_json::<Groups>(&d.join("instgroups.json")).ok())
        .map(|g| g.groups)
        .unwrap_or_default();
    let own: Vec<PathBuf> = std::iter::once(root.to_owned())
        .chain(dirs.iter().cloned())
        .collect();
    for folder in dirs.iter().flat_map(|d| folders_in(d)) {
        // Others are left from an installation that did not end.
        if !folder.join("instance.cfg").is_file() {
            continue;
        }
        let key = folder_name(&folder);
        match read_instance(*kind, &folder, &key, &global) {
            Ok(mut instance) => {
                instance.own = own.clone();
                instance.group = groups
                    .iter()
                    .find(|(_, g)| g.instances.contains(&key))
                    .map(|(name, _)| name.clone());
                install.instances.push(instance);
            }
            Err(why) => install.unreadable.push((key, why)),
        }
    }
    Some(install)
}

#[derive(Deserialize)]
struct Pack {
    components: Vec<Component>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Component {
    uid: String,
    version: Option<String>,
    cached_version: Option<String>,
    cached_name: Option<String>,
    #[serde(default)]
    disabled: bool,
}

fn read_instance(
    kind: Kind,
    folder: &Path,
    key: &str,
    global: &Config,
) -> Result<Instance, String> {
    let why = |what: &str, e: std::io::Error| format!("{what}: {e}");
    let config = Config::read(&folder.join("instance.cfg")).map_err(|e| why("instance.cfg", e))?;
    let pack: Pack =
        text::read_json(&folder.join("mmc-pack.json")).map_err(|e| why("mmc-pack.json", e))?;

    // When both are there, each launcher prefers another one.
    let [plain, dotted] = ["minecraft", ".minecraft"].map(|n| folder.join(n));
    let game_dir = match (plain.is_dir(), dotted.is_dir()) {
        (true, true) if kind == Kind::MultiMc => dotted,
        (false, true) => dotted,
        _ => plain,
    };
    let name = config.get("name").unwrap_or(key);
    let mut instance = Instance::new(kind, key, name, game_dir);

    let mut changes = Vec::new();
    let on = || pack.components.iter().filter(|c| !c.disabled);
    let version = |c: &Component| c.version.clone().or_else(|| c.cached_version.clone());
    instance.minecraft = on().find(|c| c.uid == "net.minecraft").and_then(version);
    for c in on() {
        let loader = match c.uid.as_str() {
            "net.fabricmc.fabric-loader" => "Fabric",
            "org.quiltmc.quilt-loader" => "Quilt",
            "net.neoforged" => "NeoForge",
            "net.minecraftforge" => "Forge",
            "com.mumfrey.liteloader" => "LiteLoader",
            // Minecraft and what comes with it or with a loader.
            uid if ["net.minecraft", "org.lwjgl", "net.fabricmc", "org.quiltmc"]
                .iter()
                .any(|own| uid.starts_with(own)) =>
            {
                continue;
            }
            uid => {
                changes.push(c.cached_name.clone().unwrap_or_else(|| uid.to_owned()));
                continue;
            }
        };
        if instance.loader.is_some() {
            changes.push(loader.to_owned());
            continue;
        }
        instance.loader = Some(Loader::new(
            loader,
            version(c).as_deref(),
            instance.minecraft.as_deref(),
        ));
    }
    if !changes.is_empty() {
        instance.not_taken.push(NotTaken::Components(changes));
    }

    // Each group of settings has a switch; without it the launcher's count.
    let get = |switch: &str, key: &str| match config.is_on(switch) {
        true => config.get(key),
        false => global.get(key),
    };
    let number = |switch: &str, key: &str| get(switch, key).and_then(|v| v.parse::<u64>().ok());
    if let Some(java) = config
        .is_on("OverrideJavaLocation")
        .then(|| config.get("JavaPath"))
        .flatten()
    {
        instance.not_taken.push(NotTaken::Java(java.to_owned()));
    }
    set_java(
        &mut instance,
        java::split(get("OverrideJavaArgs", "JvmArgs").unwrap_or_default()),
        number("OverrideMemory", "MinMemAlloc"),
        number("OverrideMemory", "MaxMemAlloc"),
    );
    if config.is_on("OverrideWindow") {
        let side = |key| config.number(key).and_then(|n| u32::try_from(n).ok());
        instance.resolution = side("MinecraftWinWidth").zip(side("MinecraftWinHeight"));
    }
    if [
        "PreLoadCommand",
        "PreLaunchCommand",
        "WrapperCommand",
        "PostExitCommand",
    ]
    .iter()
    .any(|k| get("OverrideCommands", k).is_some())
    {
        instance.not_taken.push(NotTaken::Commands);
    }
    if get("OverrideEnv", "Env").is_some_and(|e| e != "{}") {
        instance.not_taken.push(NotTaken::Environment);
    }
    instance.last_played = config
        .number("lastLaunchTime")
        .and_then(|ms| seconds(ms as i64));
    instance.played = config.number("totalTimePlayed").filter(|s| *s > 0);
    for dir in ["mods", "resourcepacks", "shaderpacks"] {
        instance
            .origins
            .extend(read_index(&instance.game_dir.join(dir).join(".index")));
    }
    Ok(instance)
}

/// A file of Prism's index, in the format of packwiz.
#[derive(Deserialize)]
struct Indexed {
    filename: String,
    name: Option<String>,
    download: Option<Download>,
    #[serde(default)]
    update: Update,
    #[serde(rename = "x-prismlauncher-release-type")]
    release_type: Option<String>,
    #[serde(rename = "x-prismlauncher-version-number")]
    version_number: Option<String>,
}

#[derive(Deserialize)]
struct Download {
    #[serde(default)]
    hash: String,
}

#[derive(Default, Deserialize)]
struct Update {
    modrinth: Option<OnModrinth>,
    curseforge: Option<OnCurseForge>,
}

#[derive(Deserialize)]
#[serde(rename_all = "kebab-case")]
struct OnModrinth {
    mod_id: String,
    version: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "kebab-case")]
struct OnCurseForge {
    project_id: u64,
    file_id: u64,
}

fn read_index(dir: &Path) -> Vec<Origin> {
    let mut paths: Vec<PathBuf> = std::fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.to_string_lossy().ends_with(".pw.toml"))
        .collect();
    paths.sort();
    paths
        .iter()
        .filter_map(|path| {
            let file: Indexed = toml::from_str(&text::read(path).ok()?).ok()?;
            let (source, project_id, version_id) = match file.update {
                Update {
                    modrinth: Some(m), ..
                } => (ModSource::Modrinth, m.mod_id, m.version),
                Update {
                    curseforge: Some(c),
                    ..
                } => (
                    ModSource::CurseForge,
                    c.project_id.to_string(),
                    c.file_id.to_string(),
                ),
                _ => return None,
            };
            Some(Origin {
                file_name: file.filename.trim_end_matches(".disabled").to_owned(),
                source,
                project_id,
                version_id,
                title: file.name,
                version: file.version_number.filter(|v| !v.is_empty()),
                channel: channel_of_name(file.release_type.as_deref()),
                hash: file.download.and_then(|d| Hash::of_length(&d.hash)),
            })
        })
        .collect()
}
