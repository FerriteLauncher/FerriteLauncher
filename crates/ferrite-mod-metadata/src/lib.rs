//! The metadata a mod jar carries about itself.
//!
//! A loader reads one file from each mod jar to learn which mods it
//! contains and which other mods they need:
//!
//! - Fabric: `fabric.mod.json` (`id`, `version`, `provides`,
//!   `environment`, `depends`, `recommends`, `suggests`, `breaks`,
//!   `conflicts`, and `jars` for jars nested inside it).
//! - NeoForge: `META-INF/neoforge.mods.toml` (Minecraft 1.20.5 and later)
//!   or `META-INF/mods.toml` (older, the Forge format), with nested jars
//!   listed in `META-INF/jarjar/metadata.json`. A dependency's `side`
//!   says whether it applies on the client, the server or both.
//!
//! This crate parses those files from bytes; reading them out of jars is
//! `ferrite-mod-scan`'s job. It does no I/O.

use std::collections::BTreeMap;

pub use ferrite_mod_version::VersionRange;
pub use ferrite_profile::ModLoader;
use serde::Deserialize;

pub const FABRIC_MOD_JSON: &str = "fabric.mod.json";
pub const NEOFORGE_MODS_TOML: &str = "META-INF/neoforge.mods.toml";
pub const FORGE_MODS_TOML: &str = "META-INF/mods.toml";
pub const JARJAR_METADATA: &str = "META-INF/jarjar/metadata.json";
pub const MANIFEST: &str = "META-INF/MANIFEST.MF";
pub const QUILT_MOD_JSON: &str = "quilt.mod.json";
/// A resource pack's picture, which many mod jars also carry.
pub const PACK_PNG: &str = "pack.png";

/// The metadata files `loader` reads, most preferred first. A jar is read
/// through the first of these it contains.
pub fn metadata_files(loader: ModLoader) -> &'static [&'static str] {
    match loader {
        ModLoader::Fabric => &[FABRIC_MOD_JSON],
        ModLoader::NeoForge => &[NEOFORGE_MODS_TOML, FORGE_MODS_TOML],
    }
}

/// Mod ids the loader itself provides, which mods may depend on without
/// any jar providing them.
pub fn builtin_ids(loader: ModLoader) -> &'static [&'static str] {
    match loader {
        ModLoader::Fabric => &[
            "minecraft",
            "java",
            "fabricloader",
            "fabric-loader",
            "mixinextras",
        ],
        ModLoader::NeoForge => &[
            "minecraft",
            "java",
            "neoforge",
            "forge",
            "fml",
            "javafml",
            "lowcodefml",
            "mixinextras",
        ],
    }
}

/// Whether `id` looks like a mod id: 1 to 64 characters of lowercase
/// ASCII letters, digits, `-`, `_` and `.`. Ids are used to look mods up
/// on mod services, so anything else is ignored.
pub fn is_valid_mod_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 64
        && id.bytes().all(|b| {
            b.is_ascii_lowercase() || b.is_ascii_digit() || matches!(b, b'-' | b'_' | b'.')
        })
}

/// Which kind of game something applies to: Minecraft's client, its
/// dedicated server, or both.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Side {
    #[default]
    Both,
    Client,
    Server,
}

impl Side {
    /// Whether something on this side applies in a game of `game`'s kind
    /// (`Side::Client` or `Side::Server`).
    pub fn includes(self, game: Side) -> bool {
        self == Side::Both || game == Side::Both || self == game
    }

    pub fn name(self) -> &'static str {
        match self {
            Side::Both => "both",
            Side::Client => "client",
            Side::Server => "server",
        }
    }

    /// Fabric's `environment` value (`*`, `client`, `server`) or a
    /// NeoForge `side` (`BOTH`, `CLIENT`, `SERVER`); unknown values mean
    /// both.
    pub fn parse(value: &str) -> Side {
        let v = value.trim();
        if v.eq_ignore_ascii_case("client") {
            Side::Client
        } else if v.eq_ignore_ascii_case("server") {
            Side::Server
        } else {
            Side::Both
        }
    }
}

/// One mod declared by a jar.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ModEntry {
    pub id: String,
    /// `None` when the file does not say or uses a placeholder that could
    /// not be filled in.
    pub version: Option<String>,
    pub name: Option<String>,
    /// Other ids this mod also counts as (Fabric `provides`).
    pub provides: Vec<String>,
    /// Where the loader loads it (Fabric `environment`). NeoForge mods
    /// declare no side, so theirs is [`Side::Both`].
    pub side: Side,
}

impl ModEntry {
    /// The mod's own id and the ids it provides.
    pub fn ids(&self) -> impl Iterator<Item = &str> {
        std::iter::once(self.id.as_str()).chain(self.provides.iter().map(String::as_str))
    }
}

/// A mod that has to be present for another one to load.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Requirement {
    /// Mod id of the needed mod.
    pub id: String,
    pub range: VersionRange,
    /// Mod id of the mod that needs it.
    pub by: String,
}

/// How a mod relates to another mod id it names.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum RelationKind {
    /// Must be present in the range (Fabric `depends`, NeoForge
    /// `required`, Forge `mandatory=true`).
    Required,
    /// Should be present (Fabric `recommends`); the loader only warns.
    Recommended,
    /// May be present (Fabric `suggests`, NeoForge `optional`, Forge
    /// `mandatory=false`). NeoForge still refuses an optional mod that is
    /// present at a version outside the range.
    Optional,
    /// Must not be present in the range (Fabric `breaks`, NeoForge
    /// `incompatible`); the loader refuses to start.
    Breaks,
    /// Should not be present in the range (Fabric `conflicts`, NeoForge
    /// `discouraged`); the loader only warns.
    Conflicts,
}

impl RelationKind {
    pub fn name(self) -> &'static str {
        match self {
            RelationKind::Required => "required",
            RelationKind::Recommended => "recommended",
            RelationKind::Optional => "optional",
            RelationKind::Breaks => "incompatible",
            RelationKind::Conflicts => "discouraged",
        }
    }
}

/// Where a mod asks to be loaded relative to another mod (NeoForge's
/// `ordering`; Fabric has no load order).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Ordering {
    #[default]
    None,
    /// The declaring mod loads before the other mod.
    Before,
    /// The declaring mod loads after the other mod.
    After,
}

/// Something a mod declares about another mod id.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Relation {
    pub kind: RelationKind,
    /// Mod id of the other mod.
    pub id: String,
    pub range: VersionRange,
    /// Mod id of the mod that declares it.
    pub by: String,
    /// Load order relative to the other mod.
    pub ordering: Ordering,
    /// The kind of game the relation applies in (NeoForge `side`;
    /// Fabric relations apply in both).
    pub side: Side,
}

/// The language loader a `mods.toml` asks for (`modLoader` and
/// `loaderVersion`, for example `javafml` and `[4,)`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LanguageLoader {
    pub name: String,
    pub range: VersionRange,
}

/// What one metadata file says.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct JarMetadata {
    pub mods: Vec<ModEntry>,
    /// The required relations on the client, the ones the install
    /// planner acts on.
    pub requires: Vec<Requirement>,
    /// Every relation the file declares, on either side, required ones
    /// included; [`Relation::side`] says where each applies.
    pub relations: Vec<Relation>,
    /// The language loader (NeoForge and Forge only).
    pub language: Option<LanguageLoader>,
    /// Entry names of jars nested inside this one.
    pub nested: Vec<String>,
}

impl JarMetadata {
    /// The required relations as [`Requirement`]s.
    fn fill_requires(&mut self) {
        self.requires = self
            .relations
            .iter()
            .filter(|r| r.kind == RelationKind::Required && r.side.includes(Side::Client))
            .map(|r| Requirement {
                id: r.id.clone(),
                range: r.range.clone(),
                by: r.by.clone(),
            })
            .collect();
    }
}

/// Metadata files of every loader the launcher knows, with the loader's
/// name. Used to tell why a jar is not a mod for the profile's loader.
pub const LOADER_FILES: &[(&str, &str)] = &[
    (FABRIC_MOD_JSON, "Fabric"),
    (QUILT_MOD_JSON, "Quilt"),
    (NEOFORGE_MODS_TOML, "NeoForge"),
    (FORGE_MODS_TOML, "Forge"),
    ("mcmod.info", "Forge (before 1.13)"),
];

#[derive(Debug, thiserror::Error)]
pub enum MetadataError {
    #[error("invalid {file}: {message}")]
    Invalid { file: &'static str, message: String },
}

fn invalid(file: &'static str) -> impl FnOnce(String) -> MetadataError {
    move |message| MetadataError::Invalid { file, message }
}

// ---- Fabric ------------------------------------------------------------

#[derive(Deserialize)]
struct FabricModJson {
    id: String,
    #[serde(default)]
    version: Option<String>,
    #[serde(default)]
    name: Option<String>,
    #[serde(default)]
    provides: Vec<String>,
    /// `*`, `client` or `server`.
    #[serde(default)]
    environment: Option<String>,
    #[serde(default)]
    depends: BTreeMap<String, OneOrMany>,
    #[serde(default)]
    recommends: BTreeMap<String, OneOrMany>,
    #[serde(default)]
    suggests: BTreeMap<String, OneOrMany>,
    #[serde(default)]
    breaks: BTreeMap<String, OneOrMany>,
    #[serde(default)]
    conflicts: BTreeMap<String, OneOrMany>,
    #[serde(default)]
    jars: Vec<FabricJar>,
}

#[derive(Deserialize)]
#[serde(untagged)]
enum OneOrMany {
    One(String),
    Many(Vec<String>),
}

#[derive(Deserialize)]
struct FabricJar {
    file: String,
}

/// Parse `fabric.mod.json`.
pub fn parse_fabric(bytes: &[u8]) -> Result<JarMetadata, MetadataError> {
    // Some files start with a byte order mark.
    let bytes = bytes.strip_prefix(b"\xEF\xBB\xBF").unwrap_or(bytes);
    let raw: FabricModJson =
        serde_json::from_slice(bytes).map_err(|e| invalid(FABRIC_MOD_JSON)(e.to_string()))?;
    let id = raw.id.trim().to_owned();
    if !is_valid_mod_id(&id) {
        return Err(invalid(FABRIC_MOD_JSON)(format!("bad mod id {id:?}")));
    }
    let mut relations = Vec::new();
    for (kind, map) in [
        (RelationKind::Required, raw.depends),
        (RelationKind::Recommended, raw.recommends),
        (RelationKind::Optional, raw.suggests),
        (RelationKind::Breaks, raw.breaks),
        (RelationKind::Conflicts, raw.conflicts),
    ] {
        relations.extend(map.into_iter().filter(|(dep, _)| is_valid_mod_id(dep)).map(
            |(dep, range)| Relation {
                kind,
                id: dep,
                range: VersionRange::Fabric(match range {
                    OneOrMany::One(s) => vec![s],
                    OneOrMany::Many(v) => v,
                }),
                by: id.clone(),
                ordering: Ordering::None,
                side: Side::Both,
            },
        ));
    }
    let mut out = JarMetadata {
        mods: vec![ModEntry {
            version: raw.version.filter(|v| !v.contains("${")),
            name: raw.name,
            provides: raw
                .provides
                .into_iter()
                .filter(|p| is_valid_mod_id(p))
                .collect(),
            side: raw
                .environment
                .as_deref()
                .map(Side::parse)
                .unwrap_or_default(),
            id,
        }],
        requires: Vec::new(),
        relations,
        language: None,
        nested: raw.jars.into_iter().map(|j| j.file).collect(),
    };
    out.fill_requires();
    Ok(out)
}

// ---- NeoForge / Forge ----------------------------------------------------

#[derive(Deserialize)]
struct ModsToml {
    #[serde(default, rename = "modLoader")]
    mod_loader: Option<String>,
    #[serde(default, rename = "loaderVersion")]
    loader_version: Option<String>,
    #[serde(default)]
    mods: Vec<TomlMod>,
    #[serde(default)]
    dependencies: BTreeMap<String, Vec<TomlDependency>>,
}

#[derive(Deserialize)]
struct TomlMod {
    #[serde(rename = "modId")]
    mod_id: String,
    #[serde(default)]
    version: Option<String>,
    #[serde(default, rename = "displayName")]
    display_name: Option<String>,
}

#[derive(Deserialize)]
struct TomlDependency {
    #[serde(rename = "modId")]
    mod_id: String,
    /// NeoForge: `required`, `optional`, `incompatible`, `discouraged`.
    #[serde(default, rename = "type")]
    kind: Option<String>,
    /// Forge and NeoForge before 1.20.5.
    #[serde(default)]
    mandatory: Option<bool>,
    #[serde(default, rename = "versionRange")]
    version_range: Option<String>,
    /// `BOTH`, `CLIENT` or `SERVER`.
    #[serde(default)]
    side: Option<String>,
    /// `NONE`, `BEFORE` or `AFTER`.
    #[serde(default)]
    ordering: Option<String>,
}

impl TomlDependency {
    /// The kind of relation, or `None` for an unknown type.
    fn kind(&self) -> Option<RelationKind> {
        match (&self.kind, self.mandatory) {
            (Some(kind), _) => match kind.to_ascii_lowercase().as_str() {
                "required" => Some(RelationKind::Required),
                "optional" => Some(RelationKind::Optional),
                "incompatible" => Some(RelationKind::Breaks),
                "discouraged" => Some(RelationKind::Conflicts),
                _ => None,
            },
            (None, Some(true)) => Some(RelationKind::Required),
            (None, Some(false)) => Some(RelationKind::Optional),
            // NeoForge's default type is "required".
            (None, None) => Some(RelationKind::Required),
        }
    }
}

/// Parse `neoforge.mods.toml` or `mods.toml`. `jar_version` replaces the
/// `${file.jarVersion}` placeholder (it comes from `Implementation-Version`
/// in the jar's manifest).
pub fn parse_mods_toml(
    text: &str,
    jar_version: Option<&str>,
) -> Result<JarMetadata, MetadataError> {
    const FILE: &str = "mods.toml";
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
    let raw: ModsToml = toml::from_str(text).map_err(|e| invalid(FILE)(e.to_string()))?;
    let mut out = JarMetadata {
        language: raw.mod_loader.map(|name| LanguageLoader {
            name: name.trim().to_owned(),
            range: raw
                .loader_version
                .map(VersionRange::Maven)
                .unwrap_or(VersionRange::Any),
        }),
        ..JarMetadata::default()
    };
    for m in raw.mods {
        let id = m.mod_id.trim().to_owned();
        if !is_valid_mod_id(&id) {
            continue;
        }
        let version = match m.version.as_deref().map(str::trim) {
            Some("${file.jarVersion}") => jar_version.map(str::to_owned),
            Some(v) if !v.contains("${") => Some(v.to_owned()),
            _ => None,
        };
        out.mods.push(ModEntry {
            id,
            version,
            name: m.display_name,
            provides: Vec::new(),
            side: Side::Both,
        });
    }
    if out.mods.is_empty() {
        return Err(invalid(FILE)("no [[mods]] entry with a valid modId".into()));
    }
    for (owner, deps) in raw.dependencies {
        if !out.mods.iter().any(|m| m.id == owner) {
            continue;
        }
        for d in deps {
            let id = d.mod_id.trim().to_owned();
            let Some(kind) = d.kind() else {
                continue;
            };
            if !is_valid_mod_id(&id) {
                continue;
            }
            out.relations.push(Relation {
                kind,
                id,
                range: d
                    .version_range
                    .map(VersionRange::Maven)
                    .unwrap_or(VersionRange::Any),
                by: owner.clone(),
                ordering: match d
                    .ordering
                    .as_deref()
                    .map(str::to_ascii_uppercase)
                    .as_deref()
                {
                    Some("BEFORE") => Ordering::Before,
                    Some("AFTER") => Ordering::After,
                    _ => Ordering::None,
                },
                side: d.side.as_deref().map(Side::parse).unwrap_or_default(),
            });
        }
    }
    out.fill_requires();
    Ok(out)
}

#[derive(Deserialize)]
struct JarJar {
    #[serde(default)]
    jars: Vec<JarJarEntry>,
}

#[derive(Deserialize)]
struct JarJarEntry {
    path: String,
}

/// Entry names of the jars listed in `META-INF/jarjar/metadata.json`.
pub fn parse_jarjar(bytes: &[u8]) -> Result<Vec<String>, MetadataError> {
    let raw: JarJar =
        serde_json::from_slice(bytes).map_err(|e| invalid(JARJAR_METADATA)(e.to_string()))?;
    Ok(raw.jars.into_iter().map(|j| j.path).collect())
}

// ---- Icons ---------------------------------------------------------------

/// Metadata files that may name a picture of the mod, in the order to
/// look at them.
pub const ICON_FILES: &[&str] = &[
    FABRIC_MOD_JSON,
    QUILT_MOD_JSON,
    NEOFORGE_MODS_TOML,
    FORGE_MODS_TOML,
];

/// The edge (in pixels) an icon is shown at, at most; of the sizes a
/// Fabric or Quilt mod offers, the smallest one at least this large is
/// preferred.
const ICON_WANTED_SIZE: u32 = 64;

/// Jar entries that the metadata file `file` (one of [`ICON_FILES`])
/// names as the mod's picture, best first: Fabric's and Quilt's `icon`
/// (a path, or sizes mapped to paths) and the `logoFile` of a mods.toml.
/// Empty when the file names none or cannot be read: a missing picture is
/// no error.
pub fn icon_entries(file: &str, bytes: &[u8]) -> Vec<String> {
    let bytes = bytes.strip_prefix(b"\xEF\xBB\xBF").unwrap_or(bytes);
    let paths = match file {
        FABRIC_MOD_JSON | QUILT_MOD_JSON => {
            let Ok(json) = serde_json::from_slice::<serde_json::Value>(bytes) else {
                return Vec::new();
            };
            let icon = if file == QUILT_MOD_JSON {
                json.pointer("/quilt_loader/metadata/icon")
            } else {
                json.get("icon")
            };
            icon.map(icon_paths).unwrap_or_default()
        }
        NEOFORGE_MODS_TOML | FORGE_MODS_TOML => {
            let Ok(text) = std::str::from_utf8(bytes) else {
                return Vec::new();
            };
            let Ok(raw) = toml::from_str::<LogoToml>(text) else {
                return Vec::new();
            };
            raw.mods
                .into_iter()
                .filter_map(|m| m.logo_file)
                .chain(raw.logo_file)
                .collect()
        }
        _ => Vec::new(),
    };
    let mut out: Vec<String> = Vec::new();
    for p in paths {
        let p = p.trim().trim_start_matches('/').to_owned();
        if !p.is_empty() && !out.contains(&p) {
            out.push(p);
        }
    }
    out
}

/// Paths of a Fabric or Quilt `icon` value, best first.
fn icon_paths(icon: &serde_json::Value) -> Vec<String> {
    match icon {
        serde_json::Value::String(s) => vec![s.clone()],
        serde_json::Value::Object(sizes) => {
            let mut sized: Vec<(u32, String)> = sizes
                .iter()
                .filter_map(|(size, path)| {
                    Some((size.trim().parse().ok()?, path.as_str()?.to_owned()))
                })
                .collect();
            // Big enough ones smallest first, then smaller ones largest first.
            sized.sort_by_key(|(size, _)| {
                if *size >= ICON_WANTED_SIZE {
                    (0, *size)
                } else {
                    (1, u32::MAX - size)
                }
            });
            sized.into_iter().map(|(_, path)| path).collect()
        }
        _ => Vec::new(),
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct LogoToml {
    #[serde(default)]
    logo_file: Option<String>,
    #[serde(default)]
    mods: Vec<LogoTomlMod>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct LogoTomlMod {
    #[serde(default)]
    logo_file: Option<String>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_fabric_mod_json() {
        let json = br#"{
            "schemaVersion": 1, "id": "modmenu", "version": "11.0.3", "name": "Mod Menu",
            "provides": ["menu"],
            "depends": {"fabricloader": ">=0.15", "fabric-api": "*",
                        "minecraft": ["1.21", "1.21.1"], "Bad Id": "*"},
            "recommends": {"other": "*"},
            "jars": [{"file": "META-INF/jars/placeholder-api.jar"}]
        }"#;
        let m = parse_fabric(json).unwrap();
        assert_eq!(m.mods[0].id, "modmenu");
        assert_eq!(m.mods[0].version.as_deref(), Some("11.0.3"));
        assert_eq!(m.mods[0].ids().collect::<Vec<_>>(), ["modmenu", "menu"]);
        let ids: Vec<_> = m.requires.iter().map(|r| r.id.as_str()).collect();
        assert_eq!(ids, ["fabric-api", "fabricloader", "minecraft"]);
        assert_eq!(m.requires[1].range.matches("0.16.0"), Some(true));
        assert_eq!(m.requires[2].range.matches("1.21.1"), Some(true));
        assert!(m.requires.iter().all(|r| r.by == "modmenu"));
        assert_eq!(m.nested, ["META-INF/jars/placeholder-api.jar"]);
    }

    #[test]
    fn fabric_placeholder_version_and_bad_id() {
        let m = parse_fabric(b"\xEF\xBB\xBF{\"id\":\"x\",\"version\":\"${version}\"}").unwrap();
        assert_eq!(m.mods[0].version, None);
        assert!(parse_fabric(br#"{"id":"Not Valid"}"#).is_err());
        assert!(parse_fabric(b"not json").is_err());
    }

    #[test]
    fn reads_neoforge_mods_toml() {
        let toml = r#"
modLoader="javafml"
loaderVersion="[4,)"
license="MIT"

[[mods]]
modId="jei"
version="${file.jarVersion}"
displayName="Just Enough Items"

[[dependencies.jei]]
modId="neoforge"
type="required"
versionRange="[21.1,)"
side="BOTH"
ordering="NONE"

[[dependencies.jei]]
modId="mezz_config"
type="required"
versionRange="[3.0,)"
ordering="after"

[[dependencies.jei]]
modId="optional_thing"
type="optional"
ordering="BEFORE"

[[dependencies.jei]]
modId="server_only"
type="required"
side="SERVER"

[[dependencies.other]]
modId="ignored"
"#;
        let m = parse_mods_toml(toml, Some("19.21.0.247")).unwrap();
        assert_eq!(m.mods[0].id, "jei");
        assert_eq!(m.mods[0].version.as_deref(), Some("19.21.0.247"));
        assert_eq!(m.mods[0].name.as_deref(), Some("Just Enough Items"));
        let ids: Vec<_> = m.requires.iter().map(|r| r.id.as_str()).collect();
        assert_eq!(ids, ["neoforge", "mezz_config"]);
        assert_eq!(m.requires[1].range.matches("2.9"), Some(false));
        let order: Vec<_> = m
            .relations
            .iter()
            .map(|r| (r.id.as_str(), r.ordering))
            .collect();
        assert_eq!(
            order,
            [
                ("neoforge", Ordering::None),
                ("mezz_config", Ordering::After),
                ("optional_thing", Ordering::Before),
                ("server_only", Ordering::None),
            ]
        );
        assert_eq!(m.relations[3].side, Side::Server);
        assert_eq!(m.relations[0].side, Side::Both);
        assert_eq!(m.mods[0].side, Side::Both);
    }

    #[test]
    fn reads_the_fabric_environment() {
        let m = parse_fabric(br#"{"id":"a","environment":"client"}"#).unwrap();
        assert_eq!(m.mods[0].side, Side::Client);
        let m = parse_fabric(br#"{"id":"a","environment":"*"}"#).unwrap();
        assert_eq!(m.mods[0].side, Side::Both);
        let m = parse_fabric(br#"{"id":"a","environment":"server"}"#).unwrap();
        assert_eq!(m.mods[0].side, Side::Server);
        let m = parse_fabric(br#"{"id":"a"}"#).unwrap();
        assert_eq!(m.mods[0].side, Side::Both);
        assert!(Side::Client.includes(Side::Client));
        assert!(!Side::Client.includes(Side::Server));
        assert!(Side::Both.includes(Side::Server));
    }

    #[test]
    fn reads_forge_style_mandatory_flags() {
        let toml = r#"
modLoader="javafml"
loaderVersion="[47,)"
[[mods]]
modId="a"
version="1.0"
[[dependencies.a]]
    modId="forge"
    mandatory=true
    versionRange="[47,)"
[[dependencies.a]]
    modId="b"
    mandatory=false
[[dependencies.a]]
    modId="c"
"#;
        let m = parse_mods_toml(toml, None).unwrap();
        let ids: Vec<_> = m.requires.iter().map(|r| r.id.as_str()).collect();
        assert_eq!(ids, ["forge", "c"]);
        assert!(parse_mods_toml("modLoader=\"javafml\"", None).is_err());
        assert!(parse_mods_toml("[[mods]]\nmodId=", None).is_err());
    }

    #[test]
    fn reads_every_fabric_relation() {
        let json = br#"{"id":"a","version":"1",
            "depends":{"b":">=1"},"recommends":{"c":"*"},"suggests":{"d":"*"},
            "breaks":{"e":"<2"},"conflicts":{"f":"*"}}"#;
        let m = parse_fabric(json).unwrap();
        let kinds: Vec<_> = m
            .relations
            .iter()
            .map(|r| (r.id.as_str(), r.kind))
            .collect();
        use RelationKind::*;
        assert_eq!(
            kinds,
            [
                ("b", Required),
                ("c", Recommended),
                ("d", Optional),
                ("e", Breaks),
                ("f", Conflicts)
            ]
        );
        assert_eq!(m.requires.len(), 1);
        assert_eq!(m.language, None);
    }

    #[test]
    fn reads_every_neoforge_relation_and_the_language_loader() {
        let toml = r#"
modLoader="javafml"
loaderVersion="[4,)"
[[mods]]
modId="a"
version="1.0"
[[dependencies.a]]
modId="b"
type="optional"
versionRange="[2,)"
[[dependencies.a]]
modId="c"
type="incompatible"
[[dependencies.a]]
modId="d"
type="discouraged"
versionRange="(,1)"
[[dependencies.a]]
modId="e"
type="incompatible"
side="SERVER"
[[dependencies.a]]
modId="f"
type="something-new"
"#;
        let m = parse_mods_toml(toml, None).unwrap();
        use RelationKind::*;
        let kinds: Vec<_> = m
            .relations
            .iter()
            .map(|r| (r.id.as_str(), r.kind))
            .collect();
        assert_eq!(
            kinds,
            [
                ("b", Optional),
                ("c", Breaks),
                ("d", Conflicts),
                ("e", Breaks)
            ]
        );
        assert_eq!(m.relations[3].side, Side::Server);
        assert!(m.requires.is_empty());
        let lang = m.language.unwrap();
        assert_eq!(lang.name, "javafml");
        assert_eq!(lang.range.matches("4.0.39"), Some(true));
        assert_eq!(lang.range.matches("3.0.0"), Some(false));
    }

    #[test]
    fn reads_jarjar_metadata() {
        let json = br#"{"jars":[{"identifier":{"group":"x","artifact":"y"},
            "version":{"range":"[1,)","artifactVersion":"1.2"},
            "path":"META-INF/jarjar/y-1.2.jar","isObfuscated":false}]}"#;
        assert_eq!(parse_jarjar(json).unwrap(), ["META-INF/jarjar/y-1.2.jar"]);
    }

    #[test]
    fn mod_ids() {
        assert!(is_valid_mod_id("fabric-api"));
        assert!(is_valid_mod_id("mezz_config"));
        assert!(!is_valid_mod_id("Fabric"));
        assert!(!is_valid_mod_id("a/b"));
        assert!(!is_valid_mod_id(""));
        assert!(builtin_ids(ModLoader::Fabric).contains(&"fabricloader"));
        assert_eq!(metadata_files(ModLoader::NeoForge)[0], NEOFORGE_MODS_TOML);
    }

    #[test]
    fn icon_entries_of_each_format() {
        assert_eq!(
            icon_entries(
                FABRIC_MOD_JSON,
                br#"{"id": "a", "icon": "/assets/a/icon.png"}"#
            ),
            ["assets/a/icon.png"]
        );
        assert_eq!(
            icon_entries(
                FABRIC_MOD_JSON,
                br#"{"id": "a", "icon": {"16": "s.png", "32": "m.png", "128": "l.png", "512": "xl.png"}}"#
            ),
            ["l.png", "xl.png", "m.png", "s.png"],
            "the smallest one big enough first"
        );
        assert_eq!(
            icon_entries(
                QUILT_MOD_JSON,
                br#"{"quilt_loader": {"id": "q", "metadata": {"icon": "q.png"}}}"#
            ),
            ["q.png"]
        );
        assert_eq!(
            icon_entries(
                NEOFORGE_MODS_TOML,
                b"modLoader=\"javafml\"\nlogoFile=\"top.png\"\n[[mods]]\nmodId=\"x\"\nlogoFile=\"x.png\"\n"
            ),
            ["x.png", "top.png"]
        );
        assert!(icon_entries(FABRIC_MOD_JSON, br#"{"id": "a"}"#).is_empty());
        assert!(icon_entries(FABRIC_MOD_JSON, b"not json").is_empty());
        assert!(icon_entries(FORGE_MODS_TOML, b"[[mods]]\nmodId=\"x\"\n").is_empty());
        assert!(icon_entries("other.json", b"{}").is_empty());
    }
}
