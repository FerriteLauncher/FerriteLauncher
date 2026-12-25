//! Pandora Launcher.
//!
//! An instance is a folder in `instances` with an `info_v1.json`, perhaps a
//! `stats_v1.json`, and the game directory `.minecraft`. Its name is that of
//! the folder.
//!
//! A modpack stays the file it was downloaded as, in the folder of mods.
//! What it names is in a store that all instances share ([`Store`]) and is
//! put into the game directory at each start; meanwhile the true folder of
//! mods is `original_mods`, beside the game directory. Folders such as
//! `saves` can be links into `synced`, which instances share too.
//!
//! Checked against the source at commit `736f05c` (December 2026).

use std::collections::{BTreeSet, HashMap};
use std::path::{Path, PathBuf};

use serde::Deserialize;
use serde_json::Value;

use super::{Install, Instance, Kind, NotTaken, count, folder_name, folders_in, set_java};
use crate::places::Places;
use crate::version::Loader;
use crate::{java, text};

const FOLDER: &str = "PandoraLauncher";
const INSTANCES: &str = "instances";
const GAME_FOLDER: &str = ".minecraft";
/// The instance of its page for a quick start, which it does not list.
const QUICKPLAY: &str = "__QUICKPLAY__";

pub fn usual_folders(places: &Places) -> Vec<PathBuf> {
    let flatpak = places
        .home
        .join(".var/app/com.moulberry.PandoraLauncher/data");
    vec![places.data.join(FOLDER), flatpak.join(FOLDER)]
}

pub fn read(root: &Path) -> Option<Install> {
    let (root, folders) = if is_instance(root) {
        (
            root_of(root).unwrap_or(root).to_owned(),
            vec![root.to_owned()],
        )
    } else {
        // The portable one has its folder beside the program.
        let root = [root.to_owned(), root.join(FOLDER)].into_iter().find(|r| {
            folders_in(&r.join(INSTANCES))
                .iter()
                .any(|f| is_instance(f))
        })?;
        let folders = folders_in(&root.join(INSTANCES));
        (root, folders)
    };
    let general: Settings = text::read_json(&root.join("config.json")).unwrap_or_default();
    let mut install = Install {
        kind: Kind::Pandora,
        root: root.clone(),
        instances: Vec::new(),
        unreadable: Vec::new(),
    };
    for folder in folders.into_iter().filter(|f| is_instance(f)) {
        match text::read_json::<Info>(&folder.join("info_v1.json")) {
            Ok(info) => {
                let mut instance = convert(&folder, info, &general);
                instance.own.push(root.clone());
                install.instances.push(instance);
            }
            Err(e) => install
                .unreadable
                .push((folder_name(&folder), e.to_string())),
        }
    }
    Some(install)
}

fn is_instance(folder: &Path) -> bool {
    folder.join("info_v1.json").is_file()
}

/// The launcher's folder, from that of an instance.
fn root_of(instance: &Path) -> Option<&Path> {
    let instances = instance.parent()?;
    let root = instances.parent()?;
    instances.ends_with(INSTANCES).then_some(root)
}

/// What is set for an instance, or in general. Pandora takes a setting that
/// is not as it should be for one that is not there.
#[derive(Default, Deserialize)]
struct Settings {
    #[serde(default)]
    memory: Value,
    #[serde(default)]
    jvm_flags: Value,
    #[serde(default)]
    jvm_binary: Value,
}

#[derive(Deserialize)]
struct Info {
    minecraft_version: String,
    loader: String,
    preferred_loader_version: Option<String>,
    #[serde(flatten)]
    settings: Settings,
    #[serde(default)]
    wrapper_command: Value,
    #[serde(default)]
    linux_wrapper: Value,
    #[serde(default)]
    system_libraries: Value,
    #[serde(default)]
    sandbox: Value,
    #[serde(default)]
    group: Value,
}

fn is_on(setting: &Value) -> bool {
    setting["enabled"] == true
}

/// The text `key` of a setting that is switched on.
fn text_of<'a>(setting: &'a Value, key: &str) -> Option<&'a str> {
    let text = setting[key].as_str().map(str::trim);
    text.filter(|t| is_on(setting) && !t.is_empty())
}

fn convert(folder: &Path, info: Info, general: &Settings) -> Instance {
    let key = folder_name(folder);
    let name = match key.as_str() {
        QUICKPLAY => "Quickplay",
        name => name,
    };
    let mut instance = Instance::new(Kind::Pandora, &key, name, folder.join(GAME_FOLDER));
    instance.group = info.group.as_str().map(str::to_owned);
    instance.minecraft = Some(info.minecraft_version);
    // It has these three; whatever else is there it starts without a loader.
    let loader = info.loader.to_lowercase();
    if matches!(loader.as_str(), "fabric" | "forge" | "neoforge") {
        instance.loader = Some(Loader::new(
            &loader,
            info.preferred_loader_version.as_deref(),
            instance.minecraft.as_deref(),
        ));
    }
    // While a game runs, and after a crash of the launcher.
    let original = folder.join("original_mods");
    instance.mods_dir = original.is_dir().then_some(original);

    let own = info.settings;
    let binary = [&own.jvm_binary, &general.jvm_binary]
        .into_iter()
        .find_map(|b| text_of(b, "path"));
    if let Some(path) = binary {
        instance.not_taken.push(NotTaken::Java(path.to_owned()));
    }
    // The general arguments come before the instance's own.
    let args = [&general.jvm_flags, &own.jvm_flags]
        .into_iter()
        .filter_map(|f| text_of(f, "flags"))
        .flat_map(java::split)
        .collect();
    let memory = [&own.memory, &general.memory]
        .into_iter()
        .find(|m| is_on(m));
    let megabytes = |key: &str| memory.and_then(|m| count(m.get(key)));
    set_java(&mut instance, args, megabytes("min"), megabytes("max"));

    let wraps = |key: &str| info.linux_wrapper[key] == true;
    let helpers = ["use_mangohud", "use_gamemode"].into_iter().any(wraps);
    if helpers || text_of(&info.wrapper_command, "flags").is_some() {
        instance.not_taken.push(NotTaken::Commands);
    }
    let libraries: Vec<String> = [("override_glfw", "GLFW"), ("override_openal", "OpenAL")]
        .into_iter()
        .filter(|(key, _)| info.system_libraries[*key] == true)
        .map(|(_, name)| name.to_owned())
        .collect();
    if !libraries.is_empty() {
        instance.not_taken.push(NotTaken::Components(libraries));
    }
    if info.sandbox == true {
        instance.not_taken.push(NotTaken::Sandbox);
    }

    let stats: Value = text::read_json(&folder.join("stats_v1.json")).unwrap_or_default();
    instance.last_played = count(stats.get("last_played_unix_ms")).map(|ms| ms / 1000);
    instance.played = count(stats.get("total_playtime_secs"));
    instance
}

/// A file of a CurseForge modpack, which names it only by a number.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NamedFile {
    pub name: String,
    pub sha1: String,
}

/// What Pandora keeps for all its instances: the files that modpacks name.
#[derive(Debug, Clone, Default)]
pub struct Store {
    folder: PathBuf,
    by_number: HashMap<u64, NamedFile>,
}

impl Store {
    /// That of the launcher that `instance` belongs to. One without anything
    /// in it when the instance is by itself.
    pub fn of(instance: &Instance) -> Store {
        let Some(root) = instance.game_dir.parent().and_then(root_of) else {
            return Store::default();
        };
        let names = root.join("contentmeta/cached_curseforge_info.dat");
        Store {
            folder: root.join("contentlibrary"),
            by_number: std::fs::read(names)
                .map(|bytes| read_names(&bytes))
                .unwrap_or_default(),
        }
    }

    /// The file with the checksum `sha1` that is called `name`, if it was
    /// downloaded.
    pub fn file(&self, sha1: &str, name: &str) -> Option<PathBuf> {
        let sha1 = sha1.to_ascii_lowercase();
        if sha1.len() != 40 || !sha1.bytes().all(|b| b.is_ascii_hexdigit()) {
            return None;
        }
        let mut path = self.folder.join(&sha1[..2]).join(&sha1);
        if let Some(end) = Path::new(name).extension() {
            path.set_extension(end);
        }
        path.is_file().then_some(path)
    }

    /// The file with the number `id` at CurseForge.
    pub fn by_number(&self, id: u64) -> Option<&NamedFile> {
        self.by_number.get(&id)
    }
}

/// For each file: a checksum and the length of what follows, its number, its
/// SHA-1, a byte of flags, and its name after the length of that. Numbers
/// are little-endian.
fn read_names(mut bytes: &[u8]) -> HashMap<u64, NamedFile> {
    const HEAD: usize = 8;
    const BEFORE_NAME: usize = 27;
    let mut out = HashMap::new();
    while let Some(length) = bytes.get(4..HEAD) {
        let length = u32::from_le_bytes(length.try_into().expect("four bytes")) as usize;
        let Some(entry) = bytes.get(HEAD..).and_then(|b| b.get(..length)) else {
            break;
        };
        bytes = &bytes[HEAD + length..];
        let Some((fixed, name)) = entry.split_at_checked(BEFORE_NAME) else {
            continue;
        };
        let named = usize::from(u16::from_le_bytes([fixed[25], fixed[26]]));
        let Some(name) = name.get(..named).and_then(|n| std::str::from_utf8(n).ok()) else {
            continue;
        };
        let id = u32::from_le_bytes(fixed[..4].try_into().expect("four bytes"));
        let sha1 = fixed[4..24].iter().map(|b| format!("{b:02x}")).collect();
        let name = name.to_owned();
        out.insert(u64::from(id), NamedFile { name, sha1 });
    }
    out
}

/// Which files of a modpack are switched off by themselves, and which of
/// those are on that its author switched off.
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
#[serde(default)]
pub struct Switched {
    disabled_ids: BTreeSet<String>,
    disabled_names: BTreeSet<String>,
    disabled_filenames: BTreeSet<String>,
    enabled_ids: BTreeSet<String>,
    enabled_names: BTreeSet<String>,
    enabled_filenames: BTreeSet<String>,
}

impl Switched {
    /// What is noted in `mods` about the modpack called `title` in the file
    /// `file_name`.
    pub fn read(mods: &Path, title: &str, file_name: &str) -> Switched {
        #[derive(Default, Deserialize)]
        #[serde(default)]
        struct Notes {
            disabled_children: Switched,
        }
        let name = match title.trim() {
            "" => file_name.strip_suffix(".disabled").unwrap_or(file_name),
            title => title,
        };
        // A name that is a path leads out of the folder.
        if name.contains(['/', '\\']) {
            return Switched::default();
        }
        text::read_json::<Notes>(&mods.join(format!(".{name}.aux.json")))
            .unwrap_or_default()
            .disabled_children
    }

    /// Whether a file is on that goes by `ids` and `names`, and by `path` in
    /// the modpack. `off_at_first` when the pack's author switched it off.
    pub fn is_on(&self, off_at_first: bool, ids: &[&str], names: &[&str], path: &str) -> bool {
        let (by_id, by_name, by_path) = if off_at_first {
            (
                &self.enabled_ids,
                &self.enabled_names,
                &self.enabled_filenames,
            )
        } else {
            (
                &self.disabled_ids,
                &self.disabled_names,
                &self.disabled_filenames,
            )
        };
        let is_noted = ids.iter().any(|i| by_id.contains(*i))
            || names.iter().any(|n| by_name.contains(*n))
            || by_path.contains(path);
        is_noted == off_at_first
    }
}
