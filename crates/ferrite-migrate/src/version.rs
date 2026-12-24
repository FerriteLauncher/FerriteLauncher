//! Which Minecraft and which mod loader an instance runs.

use std::collections::HashSet;
use std::path::Path;

use ferrite_loaders::neoforge::minecraft_version as neoforge_minecraft;
use ferrite_profile::ModLoader;
use serde::Deserialize;

use crate::text;

/// The mod loader of an instance, whether Ferrite has it or not.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Loader {
    /// Its name, for people.
    pub name: String,
    pub version: Option<String>,
    /// The loader Ferrite would use; `None` when it does not support this
    /// one.
    pub kind: Option<ModLoader>,
}

impl Loader {
    /// The loader that other launchers call `name`, for `minecraft`.
    pub fn new(name: &str, version: Option<&str>, minecraft: Option<&str>) -> Loader {
        let key: String = name
            .chars()
            .filter(char::is_ascii_alphanumeric)
            .collect::<String>()
            .to_ascii_lowercase();
        let (name, kind) = match key.as_str() {
            "fabric" | "fabricloader" => ("Fabric", Some(ModLoader::Fabric)),
            // The one for 1.20.1 is a copy of Forge with an installer and
            // mods of its own.
            "neoforge" if minecraft == Some("1.20.1") => ("NeoForge", None),
            "neoforge" => ("NeoForge", Some(ModLoader::NeoForge)),
            "forge" => ("Forge", None),
            "quilt" | "quiltloader" => ("Quilt", None),
            "legacyfabric" => ("Legacy Fabric", None),
            _ => (name, None),
        };
        Loader {
            name: name.to_owned(),
            version: version
                .map(str::trim)
                .filter(|v| !v.is_empty())
                .map(str::to_owned),
            kind,
        }
    }

    /// A Quilt instance can go on with Fabric: Quilt runs Fabric's mods, and
    /// most of those in use are.
    pub fn is_quilt(&self) -> bool {
        self.name == "Quilt"
    }
}

impl std::fmt::Display for Loader {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.name)?;
        match &self.version {
            Some(v) => write!(f, " {v}"),
            None => Ok(()),
        }
    }
}

/// What a version id stands for.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Versions {
    /// The Minecraft version, or `latest-release` / `latest-snapshot`.
    pub minecraft: Option<String>,
    pub loader: Option<Loader>,
}

/// Whether `id` is one that Mojang gives its versions, going by its form.
pub fn is_minecraft(id: &str) -> bool {
    let digits = |s: &str| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit());
    let is_number = |s: &str| s.split('.').count() > 1 && s.split('.').all(digits);
    // 1.21.1, 1.21-pre1, 1.21.11-rc2, 26.1-snapshot-3, 1.14 Pre-Release 1
    let end = id.find(['-', ' ']).unwrap_or(id.len());
    let (number, rest) = id.split_at(end);
    let rest = rest.trim_start_matches(['-', ' ']).to_ascii_lowercase();
    let stage = ["pre", "rc", "snapshot"]
        .iter()
        .any(|s| rest.starts_with(s));
    if is_number(number) && (rest.is_empty() || stage) {
        return true;
    }
    // 24w14a
    let b = id.as_bytes();
    let snapshot = b.len() >= 6
        && b[..2].iter().all(u8::is_ascii_digit)
        && b[2] == b'w'
        && b[3..5].iter().all(u8::is_ascii_digit)
        && b[5].is_ascii_lowercase()
        && b.len() < 24;
    // b1.7.3, a1.2.6, rd-132211
    let old = id
        .strip_prefix(['a', 'b'])
        .is_some_and(|r| r.starts_with(|c: char| c.is_ascii_digit()) && r.contains('.'))
        || id.strip_prefix("rd-").is_some_and(digits);
    snapshot || old
}

/// What the id says by itself, for versions that are not installed.
fn from_id(id: &str) -> Versions {
    let is_latest = matches!(id, "latest-release" | "latest-snapshot");
    if is_latest || is_minecraft(id) {
        return Versions {
            minecraft: Some(id.to_owned()),
            loader: None,
        };
    }
    let with = |name: &str, version: &str, minecraft: Option<&str>| Versions {
        minecraft: minecraft.map(str::to_owned),
        loader: Some(Loader::new(name, Some(version), minecraft)),
    };
    // fabric-loader-0.16.9-1.21.1
    for name in ["fabric", "quilt"] {
        let rest = id
            .strip_prefix(name)
            .and_then(|r| r.strip_prefix("-loader-"));
        if let Some(rest) = rest {
            // A loader's own version can have a `-` too (`0.27.0-beta.1`).
            let split = rest
                .match_indices('-')
                .map(|(i, _)| (&rest[..i], &rest[i + 1..]))
                .find(|(_, mc)| is_minecraft(mc));
            return match split {
                Some((loader, mc)) => with(name, loader, Some(mc)),
                None => with(name, rest, None),
            };
        }
    }
    // neoforge-21.1.77
    if let Some(version) = id.strip_prefix("neoforge-") {
        return with("neoforge", version, neoforge_minecraft(version).as_deref());
    }
    // 1.20.1-forge-47.2.0, 1.12.2-forge1.12.2-14.23.5.2847
    if let Some((mc, rest)) = id
        .split_once("-forge")
        .or_else(|| id.split_once("-Forge"))
        .filter(|(mc, _)| is_minecraft(mc))
    {
        let rest = rest.trim_start_matches('-');
        let version = rest.strip_prefix(mc).unwrap_or(rest);
        return with("forge", version.trim_start_matches('-'), Some(mc));
    }
    if let Some((mc, rest)) = id.split_once("-OptiFine") {
        if is_minecraft(mc) {
            return with("OptiFine", rest.trim_start_matches('_'), Some(mc));
        }
    }
    Versions::default()
}

/// What is needed of a version's JSON file.
#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
struct VersionFile {
    inherits_from: Option<String>,
    jar: Option<String>,
    main_class: Option<String>,
    libraries: Vec<LibraryName>,
    arguments: Option<GameArguments>,
    minecraft_arguments: Option<String>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
struct LibraryName {
    name: String,
}

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
struct GameArguments {
    game: Vec<serde_json::Value>,
}

impl VersionFile {
    /// The value after the game argument `name`.
    fn argument(&self, name: &str) -> Option<String> {
        let new = self.arguments.iter().flat_map(|a| &a.game);
        let mut words: Vec<&str> = new.filter_map(|a| a.as_str()).collect();
        words.extend(
            self.minecraft_arguments
                .iter()
                .flat_map(|a| a.split_whitespace()),
        );
        let at = words.iter().position(|w| *w == name)?;
        words.get(at + 1).map(|w| (*w).to_owned())
    }

    /// The version of the library `group:artifact`.
    fn library(&self, name: &str) -> Option<&str> {
        self.libraries.iter().find_map(|l| {
            let rest = l.name.strip_prefix(name)?.strip_prefix(':')?;
            Some(rest.split([':', '@']).next().unwrap_or(rest))
        })
    }

    fn loader(&self) -> Option<(&'static str, Option<String>)> {
        let own = |v: &str| Some(v.to_owned());
        // `1.20.1-47.2.0`: what it is for, then its own.
        let after = |v: &str| Some(v.split_once('-').map_or(v, |(_, v)| v).to_owned());
        if let Some(v) = self.library("org.quiltmc:quilt-loader") {
            return Some(("Quilt", own(v)));
        }
        if let Some(v) = self.library("net.fabricmc:fabric-loader") {
            return Some(("Fabric", own(v)));
        }
        let neo = self.argument("--fml.neoForgeVersion");
        if neo.is_some()
            || self
                .libraries
                .iter()
                .any(|l| l.name.starts_with("net.neoforged"))
        {
            return Some(("NeoForge", neo));
        }
        if let Some(v) = self.argument("--fml.forgeVersion") {
            return Some(("Forge", Some(v)));
        }
        for name in ["forge", "fmlloader", "minecraftforge"] {
            if let Some(v) = self.library(&format!("net.minecraftforge:{name}")) {
                return Some(("Forge", after(v)));
            }
        }
        if let Some(v) = self.library("optifine:OptiFine") {
            return Some(("OptiFine", own(v)));
        }
        self.library("com.mumfrey:liteloader")
            .map(|v| ("LiteLoader", own(v)))
    }
}

/// What the version `id` of a launcher that keeps them in `versions` (as the
/// official one does) stands for: read from its files, and from the id where
/// they are missing.
pub fn installed(versions: &Path, id: &str) -> Versions {
    let named = from_id(id);
    if matches!(id, "latest-release" | "latest-snapshot") {
        return named;
    }
    let mut out = Versions::default();
    let mut loader = None;
    let mut seen = HashSet::new();
    let mut at = id.to_owned();
    let mut last: Option<(String, VersionFile)> = None;
    while seen.len() < 10 && seen.insert(at.clone()) && is_folder_name(&at) {
        let path = versions.join(&at).join(format!("{at}.json"));
        let Ok(file) = text::read_json::<VersionFile>(&path) else {
            break;
        };
        loader = loader.or_else(|| file.loader());
        if out.minecraft.is_none() {
            out.minecraft = file
                .argument("--fml.mcVersion")
                .into_iter()
                .chain(file.jar.clone())
                .find(|v| is_minecraft(v));
        }
        let next = file.inherits_from.clone();
        last = Some((at, file));
        match next {
            Some(next) => at = next,
            None => {
                at = String::new();
                break;
            }
        }
    }
    let Some((base, file)) = last else {
        return named;
    };
    if at.is_empty() {
        // The end of the line is Minecraft itself, or a version that has
        // everything in one file.
        let is_mojangs = file.main_class.as_deref().is_some_and(|m| {
            m == "net.minecraft.client.main.Main" || m.starts_with("net.minecraft.launchwrapper")
        });
        if is_minecraft(&base) {
            out.minecraft = Some(base);
        } else if loader.is_none() && !is_mojangs {
            loader = Some(("another client", None));
        } else if out.minecraft.is_none() && base.starts_with(|c: char| c.is_ascii_digit()) {
            // Experimental ones have names of their own.
            out.minecraft = Some(base);
        }
    } else {
        // The version it builds on is not there; its name may do.
        let base = from_id(&at);
        out.minecraft = out.minecraft.or(base.minecraft);
        if loader.is_none() {
            out.loader = base.loader;
        }
    }
    out.minecraft = out.minecraft.or(named.minecraft);
    if let Some((name, version)) = loader {
        let version = version.or_else(|| named.loader.as_ref().and_then(|l| l.version.clone()));
        if name == "NeoForge" && out.minecraft.is_none() {
            out.minecraft = version.as_deref().and_then(neoforge_minecraft);
        }
        out.loader = Some(Loader::new(
            name,
            version.as_deref(),
            out.minecraft.as_deref(),
        ));
    } else if out.loader.is_none() {
        out.loader = named.loader;
    }
    out
}

/// Whether `name` is the name of one folder and not a way to another place.
pub fn is_folder_name(name: &str) -> bool {
    !name.is_empty() && name != "." && name != ".." && !name.contains(['/', '\\', ':', '\0'])
}

#[cfg(test)]
mod tests {
    use super::*;

    fn show(v: &Versions) -> String {
        let loader = v.loader.as_ref().map_or("-".to_owned(), |l| l.to_string());
        format!("{} {loader}", v.minecraft.as_deref().unwrap_or("?"))
    }

    #[test]
    fn minecraft_versions() {
        for id in [
            "1.21.1",
            "1.8",
            "26.1",
            "26.1.2",
            "1.21-pre1",
            "1.21.11-rc2",
            "26.1-snapshot-3",
            "1.14 Pre-Release 1",
            "24w14a",
            "24w14potato",
            "b1.7.3",
            "a1.2.6",
            "rd-132211",
        ] {
            assert!(is_minecraft(id), "{id}");
        }
        for id in [
            "",
            "1",
            "1.21.1-forge-52.0.1",
            "1.20.1-OptiFine_HD_U_I6",
            "fabric-loader-0.16.9-1.21",
            "ATM10",
            "1.20.1-MyPack",
            "1..2",
            "latest-release",
            "beta",
        ] {
            assert!(!is_minecraft(id), "{id}");
        }
    }

    #[test]
    fn ids_of_versions_that_are_not_installed() {
        for (id, expected) in [
            ("1.21.1", "1.21.1 -"),
            ("latest-snapshot", "latest-snapshot -"),
            ("fabric-loader-0.16.9-1.21.1", "1.21.1 Fabric 0.16.9"),
            ("fabric-loader-0.16.9-24w14a", "24w14a Fabric 0.16.9"),
            (
                "quilt-loader-0.27.0-beta.1-1.21.1",
                "1.21.1 Quilt 0.27.0-beta.1",
            ),
            (
                "fabric-loader-0.17.0-1.21.9-pre1",
                "1.21.9-pre1 Fabric 0.17.0",
            ),
            ("neoforge-21.1.77", "1.21.1 NeoForge 21.1.77"),
            ("neoforge-21.0.10-beta", "1.21 NeoForge 21.0.10-beta"),
            ("neoforge-26.1.0.5-beta", "26.1 NeoForge 26.1.0.5-beta"),
            ("1.20.1-forge-47.2.0", "1.20.1 Forge 47.2.0"),
            (
                "1.12.2-forge1.12.2-14.23.5.2847",
                "1.12.2 Forge 14.23.5.2847",
            ),
            ("1.20.1-OptiFine_HD_U_I6", "1.20.1 OptiFine HD_U_I6"),
            ("My pack", "? -"),
        ] {
            assert_eq!(show(&from_id(id)), expected, "{id}");
        }
    }

    #[test]
    fn neoforge_for_1_20_1_is_not_the_one_ferrite_has() {
        let kind = |mc| Loader::new("neoforge", Some("1"), Some(mc)).kind;
        assert_eq!(kind("1.20.1"), None);
        assert_eq!(kind("1.20.4"), Some(ModLoader::NeoForge));
    }

    #[test]
    fn installed_versions_are_read_from_their_files() {
        let dir = tempfile::tempdir().unwrap();
        let write = |id: &str, json: &str| {
            let folder = dir.path().join(id);
            std::fs::create_dir_all(&folder).unwrap();
            std::fs::write(folder.join(format!("{id}.json")), json).unwrap();
        };
        let main = r#""mainClass": "net.minecraft.client.main.Main""#;
        write("1.21.1", &format!(r#"{{"id": "1.21.1", {main}}}"#));
        write(
            "1.19_deep_dark_experimental_snapshot-1",
            &format!(r#"{{"id": "x", {main}}}"#),
        );
        write(
            "neoforge-21.1.77",
            r#"{"inheritsFrom": "1.21.1", "mainClass": "x", "arguments": {"game": [
                "--fml.neoForgeVersion", "21.1.77", "--fml.mcVersion", "1.21.1", {"rules": []}]}}"#,
        );
        write("ATM10", r#"{"inheritsFrom": "neoforge-21.1.77"}"#);
        write(
            "Renamed",
            r#"{"inheritsFrom": "1.21.1", "libraries": [{"name": "a:b:1"},
                {"name": "net.fabricmc:fabric-loader:0.16.9"}]}"#,
        );
        write(
            "quilted",
            r#"{"inheritsFrom": "1.21.1", "libraries": [
                {"name": "net.fabricmc:intermediary:1.21.1"},
                {"name": "org.quiltmc:quilt-loader:0.27.1"}]}"#,
        );
        write(
            "1.12.2-forge-14.23.5.2860",
            r#"{"inheritsFrom": "1.12.2", "mainClass": "net.minecraft.launchwrapper.Launch",
                "libraries": [{"name": "net.minecraftforge:forge:1.12.2-14.23.5.2860"}]}"#,
        );
        write("OtherClient", r#"{"mainClass": "com.example.Client"}"#);
        write("Orphan", r#"{"inheritsFrom": "Gone"}"#);
        write("circle", r#"{"inheritsFrom": "circle"}"#);
        write("broken", "{");
        for (id, expected) in [
            ("1.21.1", "1.21.1 -"),
            (
                "1.19_deep_dark_experimental_snapshot-1",
                "1.19_deep_dark_experimental_snapshot-1 -",
            ),
            ("neoforge-21.1.77", "1.21.1 NeoForge 21.1.77"),
            ("ATM10", "1.21.1 NeoForge 21.1.77"),
            ("Renamed", "1.21.1 Fabric 0.16.9"),
            ("quilted", "1.21.1 Quilt 0.27.1"),
            ("1.12.2-forge-14.23.5.2860", "1.12.2 Forge 14.23.5.2860"),
            ("OtherClient", "? another client"),
            ("Orphan", "? -"),
            ("circle", "? -"),
            ("broken", "? -"),
            ("../1.21.1", "? -"),
            ("fabric-loader-0.16.9-1.20.6", "1.20.6 Fabric 0.16.9"),
        ] {
            assert_eq!(show(&installed(dir.path(), id)), expected, "{id}");
        }
    }
}
