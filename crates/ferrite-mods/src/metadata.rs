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
//! This module parses those files from bytes; reading them out of jars is
//! [`crate::scan`]'s job. It does no I/O.

use std::collections::BTreeMap;

pub use crate::version::VersionRange;
pub use ferrite_profile::ModLoader;
use serde::Deserialize;
use toml::{Table, Value};

pub const FABRIC_MOD_JSON: &str = "fabric.mod.json";
pub const NEOFORGE_MODS_TOML: &str = "META-INF/neoforge.mods.toml";
pub const FORGE_MODS_TOML: &str = "META-INF/mods.toml";
pub const JARJAR_METADATA: &str = "META-INF/jarjar/metadata.json";
pub const MANIFEST: &str = "META-INF/MANIFEST.MF";
/// Name the classes of a NeoForge jar that load mods written in another
/// language (`modLoader` in a mods.toml), the second one before Minecraft
/// 1.20.5.
pub const LANGUAGE_SERVICES: &[&str] = &[
    "META-INF/services/net.neoforged.neoforgespi.language.IModLanguageLoader",
    "META-INF/services/net.neoforged.neoforgespi.language.IModLanguageProvider",
];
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
    /// The version of MixinExtras among them, where the jar names it
    /// (NeoForge; its jar there has no mods file).
    pub mixin_extras: Option<String>,
    /// What the loader does not accept in the declared dependencies, for
    /// a file whose mods are readable all the same.
    pub refused: Vec<String>,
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
    Invalid {
        file: &'static str,
        message: String,
        /// The mod ids the file seems to declare, as far as its text
        /// tells. Empty when that shows none.
        ids: Vec<String>,
    },
}

impl MetadataError {
    /// The mod ids the file seems to declare. Empty when unknown.
    pub fn ids(&self) -> &[String] {
        match self {
            MetadataError::Invalid { ids, .. } => ids,
        }
    }
}

/// The value of `line` when it is `key = "value"` or `"key": "value"`.
fn quoted_value<'a>(line: &'a str, key: &str, separator: char) -> Option<&'a str> {
    let line = line.trim_start().trim_start_matches(['"', '\'']);
    let rest = line.strip_prefix(key)?.trim_start_matches(['"', '\'']);
    let rest = rest.trim_start().strip_prefix(separator)?.trim_start();
    let quote = rest.chars().next().filter(|c| matches!(c, '"' | '\''))?;
    rest[1..].split(quote).next()
}

/// The ids under `[[mods]]` in a mods.toml that cannot be parsed.
fn toml_ids(text: &str) -> Vec<String> {
    let mut in_mods = false;
    let mut out = Vec::new();
    for line in text.lines() {
        if line.trim_start().starts_with('[') {
            let name = line.split('#').next().unwrap_or_default();
            in_mods = name.split_whitespace().collect::<String>() == "[[mods]]";
        } else if in_mods {
            let id = quoted_value(line, "modId", '=').map(str::trim);
            out.extend(id.filter(|id| is_valid_mod_id(id)).map(str::to_owned));
        }
    }
    out
}

/// The first `"id"` in a `fabric.mod.json` that cannot be parsed.
fn json_ids(text: &str) -> Vec<String> {
    text.split(['{', ',', '\n'])
        .find_map(|part| quoted_value(part, "id", ':'))
        .filter(|id| is_valid_mod_id(id))
        .map(|id| vec![id.to_owned()])
        .unwrap_or_default()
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
    let invalid = |message| MetadataError::Invalid {
        file: FABRIC_MOD_JSON,
        message,
        ids: json_ids(&String::from_utf8_lossy(bytes)),
    };
    let raw: FabricModJson = serde_json::from_slice(bytes).map_err(|e| invalid(e.to_string()))?;
    let id = raw.id.trim().to_owned();
    if !is_valid_mod_id(&id) {
        return Err(invalid(format!("bad mod id {id:?}")));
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
        relations,
        nested: raw.jars.into_iter().map(|j| j.file).collect(),
        ..JarMetadata::default()
    };
    out.fill_requires();
    Ok(out)
}

// ---- NeoForge / Forge ----------------------------------------------------

/// The text at `key`; anything else counts as absent.
fn text<'a>(table: &'a Table, key: &str) -> Option<&'a str> {
    table.get(key).and_then(Value::as_str)
}

/// The kind of relation a dependency declares, or `None` for an unknown
/// type.
fn toml_kind(dependency: &Table) -> Option<RelationKind> {
    // NeoForge has `type`, Forge and NeoForge before 1.20.5 `mandatory`.
    let mandatory = dependency.get("mandatory").and_then(Value::as_bool);
    match (text(dependency, "type"), mandatory) {
        (Some(kind), _) => match kind.to_ascii_lowercase().as_str() {
            "required" => Some(RelationKind::Required),
            "optional" => Some(RelationKind::Optional),
            "incompatible" => Some(RelationKind::Breaks),
            "discouraged" => Some(RelationKind::Conflicts),
            _ => None,
        },
        (None, Some(false)) => Some(RelationKind::Optional),
        // NeoForge's default type is "required".
        (None, _) => Some(RelationKind::Required),
    }
}

/// What the mod `owner` declares in one entry of its dependencies, or why
/// the loader does not accept the entry.
fn toml_relation(owner: &str, entry: &Value) -> Result<Option<Relation>, String> {
    let dependency = entry
        .as_table()
        .ok_or_else(|| format!("an entry of dependencies.{owner} is not a table"))?;
    let id = text(dependency, "modId")
        .ok_or_else(|| format!("an entry of dependencies.{owner} has no modId"))?
        .trim();
    let Some(kind) = toml_kind(dependency) else {
        return Err(format!(
            "dependencies.{owner} has the unknown type {:?} for {id}",
            text(dependency, "type").unwrap_or_default()
        ));
    };
    if !is_valid_mod_id(id) {
        return Ok(None);
    }
    let ordering = text(dependency, "ordering").map(str::to_ascii_uppercase);
    Ok(Some(Relation {
        kind,
        id: id.to_owned(),
        range: text(dependency, "versionRange")
            .map(|r| VersionRange::Maven(r.to_owned()))
            .unwrap_or_default(),
        by: owner.to_owned(),
        ordering: match ordering.as_deref() {
            Some("BEFORE") => Ordering::Before,
            Some("AFTER") => Ordering::After,
            _ => Ordering::None,
        },
        side: text(dependency, "side")
            .map(Side::parse)
            .unwrap_or_default(),
    }))
}

/// Parse `neoforge.mods.toml` or `mods.toml`. `jar_version` replaces the
/// `${file.jarVersion}` placeholder (it comes from `Implementation-Version`
/// in the jar's manifest).
///
/// The loader asks for the list `dependencies.<mod id>` of each mod and
/// looks at nothing else in `dependencies`. So `[[dependencies]]` with no
/// mod id, which some mods have, is no error: those entries belong to no
/// mod, and the loader does not check them. A list that it refuses is
/// named in [`JarMetadata::refused`]; the mods are known all the same.
pub fn parse_mods_toml(
    toml: &str,
    jar_version: Option<&str>,
) -> Result<JarMetadata, MetadataError> {
    let toml = toml.strip_prefix('\u{feff}').unwrap_or(toml);
    let invalid = |message| MetadataError::Invalid {
        file: "mods.toml",
        message,
        ids: toml_ids(toml),
    };
    let raw: Table = toml::from_str(toml).map_err(|e| {
        let before = e.span().and_then(|s| toml.get(..s.start));
        let line = before.map(|t| format!("line {}: ", t.matches('\n').count() + 1));
        invalid(format!("{}{}", line.unwrap_or_default(), e.message()))
    })?;
    let mut out = JarMetadata {
        language: text(&raw, "modLoader").map(|name| LanguageLoader {
            name: name.trim().to_owned(),
            range: text(&raw, "loaderVersion")
                .map(|r| VersionRange::Maven(r.to_owned()))
                .unwrap_or_default(),
        }),
        ..JarMetadata::default()
    };
    let mods = raw.get("mods").and_then(Value::as_array);
    for m in mods.into_iter().flatten().filter_map(Value::as_table) {
        let id = text(m, "modId").unwrap_or_default().trim().to_owned();
        if !is_valid_mod_id(&id) {
            continue;
        }
        let version = match text(m, "version").map(str::trim) {
            Some("${file.jarVersion}") => jar_version.map(str::to_owned),
            Some(v) if !v.contains("${") => Some(v.to_owned()),
            _ => None,
        };
        out.mods.push(ModEntry {
            id,
            version,
            name: text(m, "displayName").map(str::to_owned),
            provides: Vec::new(),
            side: Side::Both,
        });
    }
    if out.mods.is_empty() {
        return Err(invalid("no [[mods]] entry with a valid modId".into()));
    }
    let dependencies = raw.get("dependencies").and_then(Value::as_table);
    for (owner, list) in dependencies.into_iter().flatten() {
        if !out.mods.iter().any(|m| m.id == *owner) {
            continue;
        }
        let Some(list) = list.as_array() else {
            out.refused.push(format!(
                "dependencies.{owner} is not a list ([[dependencies.{owner}]])"
            ));
            continue;
        };
        for entry in list {
            match toml_relation(owner, entry) {
                Ok(relation) => out.relations.extend(relation),
                Err(why) => out.refused.push(why),
            }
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
    #[serde(default)]
    identifier: JarJarIdentifier,
    #[serde(default)]
    version: JarJarVersion,
}

#[derive(Default, Deserialize)]
struct JarJarIdentifier {
    #[serde(default)]
    group: String,
    #[serde(default)]
    artifact: String,
}

#[derive(Default, Deserialize)]
struct JarJarVersion {
    #[serde(default, rename = "artifactVersion")]
    artifact: Option<String>,
}

/// The jars listed in `META-INF/jarjar/metadata.json`.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Nested {
    /// Their entry names.
    pub paths: Vec<String>,
    /// The version of MixinExtras, when it is one of them.
    pub mixin_extras: Option<String>,
}

/// Read `META-INF/jarjar/metadata.json`.
pub fn parse_jarjar(bytes: &[u8]) -> Result<Nested, MetadataError> {
    let raw: JarJar = serde_json::from_slice(bytes).map_err(|e| MetadataError::Invalid {
        file: JARJAR_METADATA,
        message: e.to_string(),
        ids: Vec::new(),
    })?;
    let is_mixin_extras = |i: &JarJarIdentifier| {
        i.group == "io.github.llamalad7" && i.artifact.starts_with("mixinextras")
    };
    let found = raw.jars.iter().find(|j| is_mixin_extras(&j.identifier));
    Ok(Nested {
        mixin_extras: found.and_then(|j| j.version.artifact.clone()),
        paths: raw.jars.into_iter().map(|j| j.path).collect(),
    })
}

// ---- Language loaders ------------------------------------------------------

/// The class names in a `META-INF/services` file.
pub fn service_classes(text: &str) -> impl Iterator<Item = &str> {
    text.lines()
        .map(|line| line.split('#').next().unwrap_or_default().trim())
        .filter(|line| !line.is_empty())
}

/// The strings that the code of a compiled class uses, those that could
/// be a mod id or the name of a language loader. Empty when `class` is no
/// class file.
pub fn class_strings(class: &[u8]) -> Vec<String> {
    let number = |at: usize| -> Option<usize> {
        let b = class.get(at..at + 2)?;
        Some(usize::from(u16::from_be_bytes([b[0], b[1]])))
    };
    let read = || -> Option<Vec<String>> {
        if !class.starts_with(&[0xCA, 0xFE, 0xBA, 0xBE]) {
            return None;
        }
        let count = number(8)?;
        let mut texts: BTreeMap<usize, &[u8]> = BTreeMap::new();
        let mut used = Vec::new();
        let (mut at, mut i) = (10, 1);
        while i < count {
            // The sizes of the entries of a constant pool, by their tag.
            let size = match class.get(at)? {
                1 => {
                    let len = number(at + 1)?;
                    texts.insert(i, class.get(at + 3..at + 3 + len)?);
                    2 + len
                }
                3 | 4 | 9..=12 | 17 | 18 => 4,
                5 | 6 => {
                    // These count as two entries.
                    i += 1;
                    8
                }
                8 => {
                    used.push(number(at + 1)?);
                    2
                }
                7 | 16 | 19 | 20 => 2,
                15 => 3,
                _ => return None,
            };
            at += 1 + size;
            i += 1;
        }
        let text = |i: &usize| std::str::from_utf8(texts.get(i)?).ok();
        Some(
            used.iter()
                .filter_map(text)
                .filter(|t| is_valid_mod_id(t))
                .map(str::to_owned)
                .collect(),
        )
    };
    read().unwrap_or_default()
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

    /// The shape of Refined Storage 3's file: its dependencies name no
    /// mod, and the loader looks only for `dependencies.refinedstorage`.
    #[test]
    fn dependencies_that_name_no_mod_belong_to_none() {
        let file = r#"modLoader = "javafml"
loaderVersion = "[2,)"
issueTrackerURL = "https://github.com/refinedmods/refinedstorage2"
license = "MIT"
[[mods]]
modId = "refinedstorage"
version = "3.2.1"
displayName = "Refined Storage"
description = '''
Refined Storage is a storage mod.
'''
[[mixins]]
config = "refinedstorage.mixins.json"
[[dependencies]]
modId="neoforge"
type="required"
versionRange="[26.1.2.22,)"
ordering="NONE"
side="BOTH"
"#;
        let m = parse_mods_toml(file, None).unwrap();
        assert_eq!(m.mods.len(), 1);
        assert_eq!(m.mods[0].id, "refinedstorage");
        assert_eq!(m.mods[0].version.as_deref(), Some("3.2.1"));
        assert_eq!((m.relations, m.refused), (Vec::new(), Vec::new()));

        let two = "[[mods]]\nmodId=\"a\"\n[[mods]]\nmodId=\"b\"\n[[dependencies]]\nmodId=\"c\"\n";
        let m = parse_mods_toml(two, None).unwrap();
        assert_eq!(m.mods.len(), 2);
        assert!(m.relations.is_empty());
    }

    /// NeoForge refuses such files, but what they are is known.
    #[test]
    fn odd_dependencies_do_not_hide_the_mod() {
        let read = |rest: &str| {
            let m = parse_mods_toml(&format!("[[mods]]\nmodId=\"a\"\n{rest}"), None).unwrap();
            assert_eq!(m.mods[0].id, "a");
            let ids: Vec<_> = m.relations.iter().map(|r| r.id.clone()).collect();
            (ids, m.refused.len())
        };
        assert_eq!(read("[dependencies.a]\nmodId=\"b\""), (vec![], 1));
        assert_eq!(
            read("[[dependencies.a]]\ntype=\"required\"\n[[dependencies.a]]\nmodId=\"b\""),
            (vec!["b".to_owned()], 1)
        );
        assert_eq!(read("[dependencies]\na=[1]"), (vec![], 1));
        // What stands under another mod's id is not looked at.
        assert_eq!(read("[dependencies.other]\nx=1"), (vec![], 0));
        assert_eq!(read("dependencies=\"none\""), (vec![], 0));
        // Text where the loader reads none.
        assert_eq!(
            read("[[dependencies.a]]\nmodId=\"b\"\nmandatory=\"true\""),
            (vec!["b".to_owned()], 0)
        );
    }

    #[test]
    fn errors_say_which_mod_the_file_is_about() {
        let e = parse_mods_toml(
            "license=\"x\"\n[[mods]] # one\n modId = \"a\"\nversion=\n[[dependencies.a]]\nmodId=\"b\"",
            None,
        )
        .unwrap_err();
        assert_eq!(e.ids(), ["a"]);
        let text = e.to_string();
        assert!(text.starts_with("invalid mods.toml: line 4: "), "{text}");
        assert!(!text.contains('\n'), "{text}");
        let e = parse_fabric(br#"{"schemaVersion": 1, "id": "a", "depends": 3}"#).unwrap_err();
        assert_eq!(e.ids(), ["a"]);
        assert!(parse_fabric(b"{").unwrap_err().ids().is_empty());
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
        let nested = parse_jarjar(json).unwrap();
        assert_eq!(nested.paths, ["META-INF/jarjar/y-1.2.jar"]);
        assert_eq!(nested.mixin_extras, None);
        // As in the jar of NeoForge 26.1.2.130.
        let json = br#"{"jars":[
            {"identifier":{"group":"io.github.llamalad7","artifact":"mixinextras-neoforge"},
             "version":{"range":"[0.5.5,)","artifactVersion":"0.5.5"},
             "path":"META-INF/jarjar/mixinextras-neoforge-0.5.5.jar"},
            {"path":"META-INF/jarjar/x.jar"}]}"#;
        let nested = parse_jarjar(json).unwrap();
        assert_eq!(nested.mixin_extras.as_deref(), Some("0.5.5"));
        assert_eq!(nested.paths.len(), 2);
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
