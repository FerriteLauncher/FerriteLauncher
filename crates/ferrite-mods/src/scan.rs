//! What the jars in a `mods` folder declare.
//!
//! [`read_jar`] opens one mod jar, reads the metadata file its loader
//! uses (see [`crate::metadata`]) and follows the jars nested inside it
//! (Fabric `jars`, NeoForge jar-in-jar), because a mod that bundles a
//! library mod provides that library's id too. [`ModIndex`] collects the
//! results for a folder and answers which jar provides a mod id and which
//! required mods are missing or have the wrong version.
//!
//! Jars may come from anywhere, so every read is size-limited and the
//! nesting depth and count are bounded.

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::io::{self, Read, Seek};
use std::path::{Path, PathBuf};
use std::sync::atomic::{self, AtomicUsize};

pub use crate::metadata::{
    FABRIC_MOD_JSON, FORGE_MODS_TOML, JarMetadata, LanguageLoader, MetadataError, ModEntry,
    ModLoader, NEOFORGE_MODS_TOML, Ordering, Relation, RelationKind, Requirement, Side,
    VersionRange, builtin_ids,
};
use crate::metadata::{
    ICON_FILES, JARJAR_METADATA, LANGUAGE_SERVICES, LOADER_FILES, MANIFEST, PACK_PNG,
    class_strings, icon_entries, metadata_files, parse_fabric, parse_jarjar, parse_mods_toml,
    service_classes,
};
pub use ferrite_jar::JarError;
use ferrite_jar::{Jar, manifest_attribute};

/// Largest metadata file read from a jar.
pub const MAX_METADATA_BYTES: u64 = 1 << 20;
/// Largest nested jar read into memory.
pub const MAX_NESTED_BYTES: u64 = 64 << 20;
/// The mod id of MixinExtras, which the loaders bring along.
pub const MIXIN_EXTRAS: &str = "mixinextras";
/// How deep nested jars are followed.
pub const MAX_DEPTH: usize = 4;
/// Most nested jars read for one outer jar, at all depths together.
pub const MAX_NESTED: usize = 512;
/// Largest picture read as an icon.
pub const MAX_ICON_BYTES: u64 = 4 << 20;

#[derive(Debug, thiserror::Error)]
pub enum ScanError {
    #[error(transparent)]
    Jar(#[from] JarError),
    #[error("{path}: {error}")]
    Metadata {
        path: PathBuf,
        #[source]
        error: MetadataError,
    },
}

/// A jar in the folder, or one nested inside such a jar, that could not
/// be read, so that nobody knows which mods it holds.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Unread {
    /// The file in the folder.
    pub file: String,
    /// The mod ids it seems to declare, as far as its text tells.
    pub ids: Vec<String>,
}

impl Unread {
    fn new(file: &str, error: &ScanError) -> Self {
        Unread {
            file: file.to_owned(),
            ids: match error {
                ScanError::Metadata { error, .. } => error.ids().to_vec(),
                ScanError::Jar(_) => Vec::new(),
            },
        }
    }

    /// Whether the mod `id` seems to be in it: its text says so or, when
    /// that names no mod, its file name does.
    pub fn seems_to_hold(&self, id: &str) -> bool {
        if !self.ids.is_empty() {
            return self.ids.iter().any(|i| i == id);
        }
        // `modmenu-11.0.3.jar` is `modmenu`, `modmenu-extras.jar` is not.
        let word = |c: char| {
            if c == '_' {
                '-'
            } else {
                c.to_ascii_lowercase()
            }
        };
        let file: String = self.file.chars().map(word).collect();
        let id: String = id.chars().map(word).collect();
        file.strip_prefix(&id).is_some_and(|rest| {
            rest.starts_with(['-', '.', '+'])
                && rest
                    .split(['-', '.', '+'])
                    .find(|w| !matches!(*w, "" | "neoforge" | "forge" | "fabric"))
                    .map(|w| w.trim_start_matches("mc").trim_start_matches('v'))
                    .is_some_and(|w| w == "jar" || w.starts_with(|c: char| c.is_ascii_digit()))
        })
    }
}

/// A class in a jar that loads mods written in another language, for
/// which a mods.toml asks by name (`modLoader="kotlinforforge"`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LanguageProvider {
    /// The strings in its code. The name it answers to is one of them.
    pub strings: Vec<String>,
    /// The version of the jar it is in.
    pub version: Option<String>,
    /// In a jar nested inside the one of the folder.
    pub bundled: bool,
}

/// What one mod jar declares.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ScannedJar {
    /// Mods declared by the jar itself. Empty for a jar that is not a mod
    /// for the loader (no metadata file it reads).
    pub mods: Vec<ModEntry>,
    /// Mods in jars nested inside it, at any depth.
    pub bundled: Vec<ModEntry>,
    /// Requirements of its own mods and of the bundled ones.
    pub requires: Vec<Requirement>,
    /// Every relation of its own mods and of the bundled ones.
    pub relations: Vec<Relation>,
    /// The metadata file the jar's own mods were read from.
    pub metadata_file: Option<&'static str>,
    /// The language loader the jar's own mods file asks for.
    pub language: Option<LanguageLoader>,
    /// For a jar that is not a mod for the loader: the other loaders
    /// whose metadata file it has (`"Fabric"`, `"Forge"`, ...).
    pub other_loaders: Vec<&'static str>,
    /// What the loader does not accept in the dependencies its own mods
    /// file declares.
    pub refused: Vec<String>,
    /// For each jar nested inside it that could not be read, the mod ids
    /// that one seems to declare.
    pub unread: Vec<Vec<String>>,
    /// The language loaders in it and in the jars nested inside it.
    pub language_providers: Vec<LanguageProvider>,
    /// The newest version of MixinExtras that NeoForge finds nested in it.
    pub mixin_extras: Option<String>,
}

impl ScannedJar {
    /// A jar that could not be read for `error`, for an index in which it
    /// has to have a place.
    pub fn not_read(error: &ScanError) -> Self {
        ScannedJar {
            unread: vec![Unread::new("", error).ids],
            ..ScannedJar::default()
        }
    }

    /// Whether the loader would see a mod in this jar.
    pub fn is_mod(&self) -> bool {
        !self.mods.is_empty()
    }

    /// Whether all its mods run on the client only, as far as it says.
    pub fn is_client_only(&self) -> bool {
        self.is_mod() && self.mods.iter().all(|m| m.side == Side::Client)
    }

    /// Ids of the jar's own mods, including the ids they provide.
    pub fn own_ids(&self) -> impl Iterator<Item = &str> {
        self.mods.iter().flat_map(ModEntry::ids)
    }

    /// Whether one of its own mods is an own mod of `other`, so that they
    /// cannot both be loaded.
    pub fn has_mod_of(&self, other: &ScannedJar) -> bool {
        let is_there = |id: &str| other.mods.iter().any(|m| m.id == id);
        self.mods.iter().any(|m| is_there(&m.id))
    }

    /// Every id the jar provides: its own mods and the bundled ones.
    pub fn ids(&self) -> impl Iterator<Item = &str> {
        self.own_ids()
            .chain(self.bundled.iter().flat_map(ModEntry::ids))
    }

    /// The version of the mod (own or bundled) that provides `id`.
    pub fn version_of(&self, id: &str) -> Option<Option<&str>> {
        self.mods
            .iter()
            .chain(&self.bundled)
            .find(|m| m.ids().any(|i| i == id))
            .map(|m| m.version.as_deref())
    }
}

/// Read the mod jar at `path` as `loader` would.
pub fn read_jar(path: &Path, loader: ModLoader) -> Result<ScannedJar, ScanError> {
    let mut jar = Jar::open(path)?;
    let mut out = ScannedJar::default();
    let mut budget = MAX_NESTED;
    read_into(&mut jar, loader, 0, false, &mut budget, &mut out)?;
    Ok(out)
}

/// The version of MixinExtras that a mod loader brings along in `jar`: Fabric
/// Loader's own jar, or the one of NeoForge itself (`-universal.jar`).
pub fn mixin_extras_in(jar: &Path, loader: ModLoader) -> Option<String> {
    let jar = read_jar(jar, loader).ok()?;
    match loader {
        ModLoader::Fabric => jar.version_of(MIXIN_EXTRAS)?.map(str::to_owned),
        ModLoader::NeoForge => jar.mixin_extras,
    }
}

/// Like [`read_jar`] for a jar held in memory; `name` is used in errors.
pub fn read_jar_bytes(
    name: impl Into<PathBuf>,
    bytes: Vec<u8>,
    loader: ModLoader,
) -> Result<ScannedJar, ScanError> {
    let mut jar = Jar::from_bytes(name, bytes)?;
    let mut out = ScannedJar::default();
    let mut budget = MAX_NESTED;
    read_into(&mut jar, loader, 0, false, &mut budget, &mut out)?;
    Ok(out)
}

/// The metadata of one jar (not following nested jars). `None` when it
/// has no metadata file for `loader`.
///
/// On NeoForge a jar without a mods file can still carry mods through
/// jar-in-jar (library jars such as `*-standalone.jar` do); it then
/// counts as a jar with no own mods and the nested list only.
fn metadata<R: Read + Seek>(
    jar: &mut Jar<R>,
    loader: ModLoader,
) -> Result<Option<(JarMetadata, Option<&'static str>)>, ScanError> {
    let file = metadata_files(loader)
        .iter()
        .find(|f| jar.contains(f))
        .copied();
    let mut meta = match file {
        Some(file) => own_metadata(jar, loader, file)?,
        None if loader == ModLoader::NeoForge && jar.contains(JARJAR_METADATA) => {
            JarMetadata::default()
        }
        None => return Ok(None),
    };
    if loader == ModLoader::NeoForge && jar.contains(JARJAR_METADATA) {
        if let Ok(nested) = jar
            .read_limited(JARJAR_METADATA, MAX_METADATA_BYTES)
            .map_err(ScanError::from)
            .and_then(|b| {
                parse_jarjar(&b).map_err(|error| ScanError::Metadata {
                    path: jar.path().join(JARJAR_METADATA),
                    error,
                })
            })
        {
            meta.nested = nested.paths;
            meta.mixin_extras = nested.mixin_extras;
        }
    }
    Ok(Some((meta, file)))
}

/// The other loaders whose metadata file `jar` has.
fn other_loaders<R: Read + Seek>(jar: &Jar<R>, loader: ModLoader) -> Vec<&'static str> {
    let own = metadata_files(loader);
    LOADER_FILES
        .iter()
        .filter(|(file, _)| !own.contains(file) && jar.contains(file))
        .map(|(_, name)| *name)
        .collect()
}

/// The version in the jar's manifest.
fn jar_version<R: Read + Seek>(jar: &mut Jar<R>) -> Option<String> {
    let manifest = jar.read_limited(MANIFEST, MAX_METADATA_BYTES).ok()?;
    manifest_attribute(
        &String::from_utf8_lossy(&manifest),
        "Implementation-Version",
    )
}

/// Add the language loaders of `jar` itself to `out`.
fn language_providers<R: Read + Seek>(
    jar: &mut Jar<R>,
    bundled: bool,
    out: &mut Vec<LanguageProvider>,
) {
    for service in LANGUAGE_SERVICES {
        let Ok(text) = jar.read_limited(service, MAX_METADATA_BYTES) else {
            continue;
        };
        for class in service_classes(&String::from_utf8_lossy(&text)) {
            let entry = format!("{}.class", class.replace('.', "/"));
            if let Ok(code) = jar.read_limited(&entry, MAX_CLASS_BYTES) {
                out.push(LanguageProvider {
                    strings: class_strings(&code),
                    version: jar_version(jar),
                    bundled,
                });
            }
        }
    }
}

/// Parse the jar's own mods file `file`.
fn own_metadata<R: Read + Seek>(
    jar: &mut Jar<R>,
    loader: ModLoader,
    file: &str,
) -> Result<JarMetadata, ScanError> {
    let bytes = jar.read_limited(file, MAX_METADATA_BYTES)?;
    let meta_path = jar.path().join(file);
    let err = |error| ScanError::Metadata {
        path: meta_path,
        error,
    };
    match loader {
        ModLoader::Fabric => parse_fabric(&bytes).map_err(err),
        ModLoader::NeoForge => {
            let jar_version = jar_version(jar);
            parse_mods_toml(&String::from_utf8_lossy(&bytes), jar_version.as_deref()).map_err(err)
        }
    }
}

fn read_into<R: Read + Seek>(
    jar: &mut Jar<R>,
    loader: ModLoader,
    depth: usize,
    bundled: bool,
    budget: &mut usize,
    out: &mut ScannedJar,
) -> Result<(), ScanError> {
    if loader == ModLoader::NeoForge {
        language_providers(jar, bundled, &mut out.language_providers);
    }
    let (meta, file) = match metadata(jar, loader) {
        Ok(Some(m)) => m,
        Ok(None) => {
            if !bundled {
                out.other_loaders = other_loaders(jar, loader);
            }
            return Ok(());
        }
        // A broken nested jar does not make the outer mod unreadable.
        Err(e) if bundled => {
            out.unread.push(Unread::new("", &e).ids);
            return Ok(());
        }
        Err(e) => return Err(e),
    };
    if bundled {
        out.bundled.extend(meta.mods);
    } else {
        out.mods.extend(meta.mods);
        out.metadata_file = file;
        out.language = meta.language;
        out.refused = meta.refused;
    }
    if let Some(version) = meta.mixin_extras {
        let newer = |old: &String| crate::maven::compare(&version, old).is_gt();
        if out.mixin_extras.as_ref().is_none_or(newer) {
            out.mixin_extras = Some(version);
        }
    }
    out.requires.extend(meta.requires);
    out.relations.extend(meta.relations);
    if depth + 1 >= MAX_DEPTH {
        return Ok(());
    }
    for entry in meta.nested {
        if *budget == 0 {
            break;
        }
        *budget -= 1;
        let Ok(bytes) = jar.read_limited(&entry, MAX_NESTED_BYTES) else {
            continue;
        };
        let name = format!("{}!/{entry}", jar.path().display());
        let Ok(mut inner) = Jar::from_bytes(name, bytes) else {
            continue;
        };
        read_into(&mut inner, loader, depth + 1, true, budget, out)?;
    }
    Ok(())
}

/// One jar in an index, with a label (usually its file name).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IndexedJar {
    pub file: String,
    pub jar: ScannedJar,
}

/// Where a mod id comes from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Provider<'a> {
    pub file: &'a str,
    /// Version of the mod that provides the id, if known.
    pub version: Option<&'a str>,
}

/// A requirement that the indexed jars do not meet.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Unmet {
    pub requirement: Requirement,
    /// The file of the jar that has the requirement.
    pub needed_by: String,
    /// Set when the id is provided, but at a version outside the range.
    pub found: Option<(String, String)>,
    /// Jars that could not be read and seem to hold the id. Empty when it
    /// is provided.
    pub unread: Vec<String>,
}

/// The mod jars of a folder (and planned additions), by the ids they
/// provide.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ModIndex {
    jars: Vec<IndexedJar>,
    unread: Vec<Unread>,
    /// The mods that are switched off, by the names of their jars while they
    /// are on. The loader does not see them, and nothing here counts them as
    /// present.
    off: Vec<IndexedJar>,
}

impl ModIndex {
    pub fn jars(&self) -> &[IndexedJar] {
        &self.jars
    }

    /// Add a jar, replacing one with the same label (case-insensitive).
    pub fn insert(&mut self, file: impl Into<String>, jar: ScannedJar) {
        let file = file.into();
        self.remove(&file);
        self.off.retain(|j| !j.file.eq_ignore_ascii_case(&file));
        self.jars.push(IndexedJar { file, jar });
    }

    /// The mods that are switched off.
    pub fn off_jars(&self) -> &[IndexedJar] {
        &self.off
    }

    /// Note a mod that is switched off, by the name of its jar while it is
    /// on.
    pub fn insert_off(&mut self, file: impl Into<String>, jar: ScannedJar) {
        let file = file.into();
        self.off.retain(|j| !j.file.eq_ignore_ascii_case(&file));
        self.off.push(IndexedJar { file, jar });
    }

    pub fn remove_off(&mut self, file: &str) {
        self.off.retain(|j| !j.file.eq_ignore_ascii_case(file));
    }

    /// The jars that are switched off and would provide `id`.
    pub fn off_with(&self, id: &str) -> Vec<String> {
        self.off
            .iter()
            .filter(|j| j.jar.version_of(id).is_some())
            .map(|j| j.file.clone())
            .collect()
    }

    /// The index with only the files that `keep` accepts, those that
    /// could not be read too.
    pub fn only(&self, keep: impl Fn(&str) -> bool) -> ModIndex {
        ModIndex {
            jars: self
                .jars
                .iter()
                .filter(|j| keep(&j.file))
                .cloned()
                .collect(),
            unread: self
                .unread
                .iter()
                .filter(|u| keep(&u.file))
                .cloned()
                .collect(),
            off: Vec::new(),
        }
    }

    /// Note a jar that could not be read.
    pub fn insert_unread(&mut self, file: &str, error: &ScanError) {
        self.remove(file);
        self.unread.push(Unread::new(file, error));
    }

    /// The jars that could not be read, those nested inside others too
    /// (under the name of the outer one).
    pub fn unread(&self) -> impl Iterator<Item = Unread> {
        let nested = self.jars.iter().flat_map(|j| {
            j.jar.unread.iter().map(|ids| Unread {
                file: j.file.clone(),
                ids: ids.clone(),
            })
        });
        // A nested jar that names no mod is a library, as far as is known.
        self.unread
            .iter()
            .cloned()
            .chain(nested.filter(|u| !u.ids.is_empty()))
    }

    /// The jars that could not be read and seem to hold the mod `id`.
    pub fn unread_with(&self, id: &str) -> Vec<String> {
        let mut files: Vec<String> = self
            .unread()
            .filter(|u| u.seems_to_hold(id))
            .map(|u| u.file)
            .collect();
        files.dedup();
        files
    }

    pub fn remove(&mut self, file: &str) -> Option<IndexedJar> {
        self.unread.retain(|u| !u.file.eq_ignore_ascii_case(file));
        let i = self
            .jars
            .iter()
            .position(|j| j.file.eq_ignore_ascii_case(file))?;
        Some(self.jars.remove(i))
    }

    pub fn get(&self, file: &str) -> Option<&ScannedJar> {
        self.jars
            .iter()
            .find(|j| j.file.eq_ignore_ascii_case(file))
            .map(|j| &j.jar)
    }

    /// The first jar that provides `id` (as its own mod, a provided id or
    /// a bundled mod).
    pub fn provider(&self, id: &str) -> Option<Provider<'_>> {
        self.provider_except(id, &[])
    }

    /// Like [`Self::provider`], ignoring the jars labelled `except`.
    pub fn provider_except(&self, id: &str, except: &[&str]) -> Option<Provider<'_>> {
        self.jars
            .iter()
            .filter(|j| !except.iter().any(|e| j.file.eq_ignore_ascii_case(e)))
            .find_map(|j| {
                j.jar.version_of(id).map(|version| Provider {
                    file: &j.file,
                    version,
                })
            })
    }

    /// Requirements of the indexed jars that no indexed jar or the loader
    /// meets. A provided id whose version is known and outside the range
    /// counts as unmet; an unknown version or range counts as met.
    pub fn unmet(&self, loader: ModLoader) -> Vec<Unmet> {
        let builtin = builtin_ids(loader);
        let mut out: Vec<Unmet> = Vec::new();
        for j in &self.jars {
            for r in &j.jar.requires {
                if builtin.contains(&r.id.as_str()) {
                    continue;
                }
                let found = match self.provider(&r.id) {
                    None => None,
                    Some(p) => match p.version.and_then(|v| r.range.matches(v).map(|ok| (v, ok))) {
                        Some((v, false)) => Some((p.file.to_owned(), v.to_owned())),
                        _ => continue,
                    },
                };
                if out
                    .iter()
                    .any(|u| u.requirement == *r && u.needed_by == j.file)
                {
                    continue;
                }
                out.push(Unmet {
                    requirement: r.clone(),
                    needed_by: j.file.clone(),
                    unread: match found {
                        Some(_) => Vec::new(),
                        None => self.unread_with(&r.id),
                    },
                    found,
                });
            }
        }
        out
    }
}

/// The picture a mod jar or a pack carries, as file bytes (usually PNG):
/// the one its metadata names (Fabric's and Quilt's `icon`, the
/// `logoFile` of a mods.toml), else `pack.png` at its root, which resource
/// packs have and many mods carry too. A folder (an unzipped pack) is
/// looked in for `pack.png`. `None` when there is no picture, or none of
/// at most [`MAX_ICON_BYTES`]; a jar that cannot be opened is an error.
pub fn read_icon(path: &Path) -> Result<Option<Vec<u8>>, ScanError> {
    if path.is_dir() {
        let file = path.join(PACK_PNG);
        return Ok(match fs::metadata(&file) {
            Ok(m) if m.is_file() && m.len() <= MAX_ICON_BYTES => fs::read(&file).ok(),
            _ => None,
        });
    }
    let mut jar = Jar::open(path)?;
    let mut entries = Vec::new();
    for file in ICON_FILES {
        if let Ok(bytes) = jar.read_limited(file, MAX_METADATA_BYTES) {
            entries.extend(icon_entries(file, &bytes));
        }
    }
    entries.push(PACK_PNG.to_owned());
    for entry in entries {
        match jar.read_limited(&entry, MAX_ICON_BYTES) {
            Ok(bytes) if !bytes.is_empty() => return Ok(Some(bytes)),
            _ => {}
        }
    }
    Ok(None)
}

/// Whether a file name is one the loaders load from a `mods` folder: a
/// visible `.jar` file.
pub fn is_mod_file_name(name: &str) -> bool {
    !name.starts_with('.') && name.to_ascii_lowercase().ends_with(".jar")
}

/// Read every mod jar directly inside `dir` (not in subfolders, which the
/// loaders do not read either), and those of mods that are switched off
/// ([`ModIndex::off_jars`]). Jars that cannot be read are returned
/// beside the index with their error; a missing folder is an empty index.
pub fn scan_dir(dir: &Path, loader: ModLoader) -> io::Result<(ModIndex, Vec<(String, ScanError)>)> {
    let mut index = ModIndex::default();
    let mut errors = Vec::new();
    let entries = match fs::read_dir(dir) {
        Ok(e) => e,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok((index, errors)),
        Err(e) => return Err(e),
    };
    let mut names = Vec::new();
    let mut off = Vec::new();
    for entry in entries {
        let entry = entry?;
        let name = entry.file_name().to_string_lossy().into_owned();
        if is_mod_file_name(&name) && entry.file_type()?.is_file() {
            names.push(name);
        } else if let Some(jar) = crate::switch::jar_of_off_name(&name) {
            if entry.file_type()?.is_file() {
                off.push((jar.to_owned(), entry.path()));
            }
        }
    }
    names.sort();
    off.sort();
    off.retain(|(jar, _)| !names.contains(jar));
    for (jar, path) in off {
        // The loader does not read it, so what is wrong with it is no news.
        index.insert_off(jar, read_jar(&path, loader).unwrap_or_default());
    }
    for name in names {
        match read_jar(&dir.join(&name), loader) {
            Ok(jar) => index.insert(name, jar),
            Err(e) => {
                index.insert_unread(&name, &e);
                errors.push((name, e));
            }
        }
    }
    Ok((index, errors))
}

/// Which jars directly inside `dir` hold which of `entries` (paths inside
/// a jar: a file like `a/b/C.class`, or a folder like `a/b/`), by entry.
/// An entry that no jar holds
/// itself is looked for in the jars nested inside them, under the name of
/// the outer one. Jars that cannot be read are passed over.
pub fn jars_with(
    dir: &Path,
    loader: ModLoader,
    entries: &BTreeSet<String>,
) -> BTreeMap<String, Vec<String>> {
    let mut found: BTreeMap<String, Vec<String>> = BTreeMap::new();
    let mut jars = Vec::new();
    for file in fs::read_dir(dir).into_iter().flatten().flatten() {
        let name = file.file_name().to_string_lossy().into_owned();
        if entries.is_empty() || !is_mod_file_name(&name) {
            continue;
        }
        if let Ok(jar) = Jar::open(&file.path()) {
            jars.push((name, jar));
        }
    }
    jars.sort_by(|a, b| a.0.cmp(&b.0));
    for (name, jar) in &jars {
        for entry in entries.iter().filter(|e| holds(jar, e)) {
            found.entry(entry.clone()).or_default().push(name.clone());
        }
    }
    let rest: BTreeSet<&String> = entries.iter().filter(|e| !found.contains_key(*e)).collect();
    if rest.is_empty() {
        return found;
    }
    for (name, jar) in &mut jars {
        let mut inside = BTreeSet::new();
        entries_of_nested(jar, loader, 0, &mut { MAX_NESTED }, &rest, &mut inside);
        for entry in inside {
            found.entry(entry).or_default().push(name.clone());
        }
    }
    found
}

fn holds<R: Read + Seek>(jar: &Jar<R>, entry: &str) -> bool {
    match entry.ends_with('/') {
        true => !jar.files_under(entry).is_empty(),
        false => jar.contains(entry),
    }
}

/// Add those of `wanted` that a jar nested inside `jar` holds to `found`.
fn entries_of_nested<R: Read + Seek>(
    jar: &mut Jar<R>,
    loader: ModLoader,
    depth: usize,
    budget: &mut usize,
    wanted: &BTreeSet<&String>,
    found: &mut BTreeSet<String>,
) {
    let Ok(Some((meta, _))) = metadata(jar, loader) else {
        return;
    };
    for entry in meta.nested {
        if *budget == 0 || depth + 1 >= MAX_DEPTH {
            return;
        }
        *budget -= 1;
        let Ok(bytes) = jar.read_limited(&entry, MAX_NESTED_BYTES) else {
            continue;
        };
        if let Ok(mut inner) = Jar::from_bytes(entry, bytes) {
            found.extend(
                wanted
                    .iter()
                    .filter(|e| holds(&inner, e))
                    .map(|e| (*e).clone()),
            );
            entries_of_nested(&mut inner, loader, depth + 1, budget, wanted, found);
        }
    }
}

/// Largest class file read.
const MAX_CLASS_BYTES: u64 = 8 << 20;

/// The jars directly inside `dir` with a class that mentions `class`
/// (`a.b.C`) and, in the same file, `member`: whose code uses it. Reads
/// every class of every jar and of the jars nested inside them, so it can
/// take a few seconds for a large `mods` folder.
pub fn jars_using(dir: &Path, loader: ModLoader, class: &str, member: Option<&str>) -> Vec<String> {
    let mut names: Vec<String> = fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .map(|file| file.file_name().to_string_lossy().into_owned())
        .filter(|name| is_mod_file_name(name))
        .collect();
    names.sort();
    let mention = Mention {
        class: class.replace('.', "/").into_bytes(),
        member: member.map(|m| m.as_bytes().to_vec()),
    };
    let next = AtomicUsize::new(0);
    let threads = std::thread::available_parallelism().map_or(2, |n| n.get().min(8));
    let mut found: Vec<usize> = std::thread::scope(|scope| {
        let search = || {
            let mut found = Vec::new();
            loop {
                let i = next.fetch_add(1, atomic::Ordering::Relaxed);
                let Some(name) = names.get(i) else {
                    return found;
                };
                if let Ok(mut jar) = Jar::open(&dir.join(name)) {
                    if mention.is_in(&mut jar, loader, 0, &mut { MAX_NESTED }) {
                        found.push(i);
                    }
                }
            }
        };
        let workers: Vec<_> = (0..threads).map(|_| scope.spawn(search)).collect();
        workers
            .into_iter()
            .flat_map(|w| w.join().unwrap_or_default())
            .collect()
    });
    found.sort_unstable();
    found.into_iter().map(|i| names[i].clone()).collect()
}

/// Names as they stand in the class files that use them.
struct Mention {
    class: Vec<u8>,
    member: Option<Vec<u8>>,
}

impl Mention {
    fn is_in<R: Read + Seek>(
        &self,
        jar: &mut Jar<R>,
        loader: ModLoader,
        depth: usize,
        budget: &mut usize,
    ) -> bool {
        let classes = jar.files_under("");
        for entry in classes.iter().filter(|e| e.ends_with(".class")) {
            match jar.read_limited(entry, MAX_CLASS_BYTES) {
                Ok(bytes) if self.is_in_class(&bytes) => return true,
                _ => {}
            }
        }
        if depth + 1 >= MAX_DEPTH {
            return false;
        }
        let Ok(Some((meta, _))) = metadata(jar, loader) else {
            return false;
        };
        for entry in meta.nested {
            if *budget == 0 {
                return false;
            }
            *budget -= 1;
            let inner = jar
                .read_limited(&entry, MAX_NESTED_BYTES)
                .and_then(|bytes| Jar::from_bytes(entry, bytes));
            if inner.is_ok_and(|mut inner| self.is_in(&mut inner, loader, depth + 1, budget)) {
                return true;
            }
        }
        false
    }

    fn is_in_class(&self, bytes: &[u8]) -> bool {
        has_name(bytes, &self.class) && self.member.as_ref().is_none_or(|m| has_name(bytes, m))
    }
}

/// Whether `name` stands in `bytes`, and not as a part of a longer name.
fn has_name(bytes: &[u8], name: &[u8]) -> bool {
    let of_name = |b: &u8| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'$' | b'/');
    memchr::memmem::find_iter(bytes, name).any(|i| {
        // Before it can stand the `L` of a descriptor (`La/b/C;`), or its
        // length, which can be any byte.
        !bytes.get(i + name.len()).is_some_and(of_name)
    })
}

#[cfg(test)]
mod tests {
    use std::fs::File;
    use std::io::Write;

    use super::*;

    fn zip_bytes(entries: &[(&str, &[u8])]) -> Vec<u8> {
        let mut zip = zip::ZipWriter::new(io::Cursor::new(Vec::new()));
        let opts = zip::write::SimpleFileOptions::default();
        for (name, data) in entries {
            zip.start_file(*name, opts).unwrap();
            zip.write_all(data).unwrap();
        }
        zip.finish().unwrap().into_inner()
    }

    fn write(dir: &Path, name: &str, bytes: &[u8]) {
        File::create(dir.join(name))
            .unwrap()
            .write_all(bytes)
            .unwrap();
    }

    fn fabric(id: &str, version: &str, depends: &str, jars: &[&str]) -> Vec<u8> {
        let jars: Vec<String> = jars
            .iter()
            .map(|j| format!(r#"{{"file":"{j}"}}"#))
            .collect();
        format!(
            r#"{{"schemaVersion":1,"id":"{id}","version":"{version}","depends":{{{depends}}},"jars":[{}]}}"#,
            jars.join(",")
        )
        .into_bytes()
    }

    #[test]
    fn finds_the_jars_that_hold_a_class() {
        let dir = tempfile::tempdir().unwrap();
        let lib = zip_bytes(&[
            ("fabric.mod.json", &fabric("lib", "1", "", &[])),
            ("lib/Api.class", b""),
        ]);
        let outer = zip_bytes(&[
            ("fabric.mod.json", &fabric("outer", "1", "", &["lib.jar"])),
            ("outer/Main.class", b""),
            ("lib.jar", &lib),
        ]);
        write(dir.path(), "outer.jar", &outer);
        write(dir.path(), "broken.jar", b"no zip");
        let wanted = [
            "outer/Main.class",
            "lib/Api.class",
            "gone/X.class",
            "lib/",
            "li/",
        ];
        let wanted: BTreeSet<String> = wanted.map(str::to_owned).into();
        let find = || jars_with(dir.path(), ModLoader::Fabric, &wanted);
        let found = find();
        assert_eq!(found["outer/Main.class"], ["outer.jar"]);
        assert_eq!(found["lib/Api.class"], ["outer.jar"]);
        assert_eq!(found["lib/"], ["outer.jar"]);
        assert_eq!(found.len(), 3);
        // The library's own jar goes before the one that brings it along.
        write(dir.path(), "zlib.jar", &lib);
        assert_eq!(find()["lib/Api.class"], ["zlib.jar"]);
    }

    #[test]
    fn finds_the_jars_whose_code_uses_a_class() {
        let dir = tempfile::tempdir().unwrap();
        let user = |class: &[u8]| {
            zip_bytes(&[
                ("fabric.mod.json", &fabric("user", "1", "", &[])),
                ("user/Main.class", class),
                ("notes.txt", b"lib/Api go"),
            ])
        };
        write(
            dir.path(),
            "a.jar",
            &user(b"\x01\0\x08lib/Apis\x01\0\x02go"),
        );
        write(dir.path(), "b.jar", &user(b"\x01\0\x07lib/Api\x01\0\x02go"));
        write(
            dir.path(),
            "c.jar",
            &user(b"\x01\0\x0b(Llib/Api;)V\x01\0\x03god"),
        );
        let outer = zip_bytes(&[
            ("fabric.mod.json", &fabric("outer", "1", "", &["in.jar"])),
            ("in.jar", &user(b"\x01\0\x07lib/Api\x01\0\x02go")),
        ]);
        write(dir.path(), "d.jar", &outer);
        let find = |member| jars_using(dir.path(), ModLoader::Fabric, "lib.Api", member);
        assert_eq!(find(None), ["b.jar", "c.jar", "d.jar"]);
        assert_eq!(find(Some("go")), ["b.jar", "d.jar"]);
    }

    #[test]
    fn reads_fabric_jar_with_nested_jars() {
        let api_base = zip_bytes(&[(
            "fabric.mod.json",
            &fabric(
                "fabric-api-base",
                "0.4.42",
                r#""fabricloader":">=0.4""#,
                &[],
            ),
        )]);
        let deepest = zip_bytes(&[("fabric.mod.json", &fabric("deep", "1", "", &[]))]);
        let middle = zip_bytes(&[
            (
                "fabric.mod.json",
                &fabric("middle", "1", "", &["META-INF/jars/deep.jar"]),
            ),
            ("META-INF/jars/deep.jar", &deepest),
        ]);
        let outer = zip_bytes(&[
            (
                "fabric.mod.json",
                &fabric(
                    "fabric-api",
                    "0.116.7+1.21.1",
                    r#""fabricloader":">=0.16","minecraft":"1.21.1""#,
                    &[
                        "META-INF/jars/base.jar",
                        "META-INF/jars/middle.jar",
                        "META-INF/jars/missing.jar",
                        "META-INF/jars/broken.jar",
                    ],
                ),
            ),
            ("META-INF/jars/base.jar", &api_base),
            ("META-INF/jars/middle.jar", &middle),
            ("META-INF/jars/broken.jar", b"not a zip"),
        ]);
        let jar = read_jar_bytes("fabric-api.jar", outer, ModLoader::Fabric).unwrap();
        assert!(jar.is_mod());
        assert_eq!(jar.own_ids().collect::<Vec<_>>(), ["fabric-api"]);
        assert_eq!(
            jar.ids().collect::<Vec<_>>(),
            ["fabric-api", "fabric-api-base", "middle", "deep"]
        );
        assert_eq!(jar.version_of("fabric-api-base"), Some(Some("0.4.42")));
        assert_eq!(jar.requires.len(), 3);
        assert_eq!(jar.relations.len(), 3);
        assert_eq!(jar.metadata_file, Some("fabric.mod.json"));
        assert!(jar.other_loaders.is_empty());
    }

    #[test]
    fn reads_mods_bundled_in_a_neoforge_library_jar() {
        // Like mezz_config's `*-standalone.jar`: no mods file of its own,
        // the mod sits in a jar-in-jar.
        let inner = zip_bytes(&[(
            "META-INF/neoforge.mods.toml",
            b"[[mods]]\nmodId=\"mezz_config\"\nversion=\"0.7.4\"\n",
        )]);
        let outer = zip_bytes(&[
            (
                "META-INF/MANIFEST.MF",
                b"Manifest-Version: 1.0\r\nFMLModType: GAMELIBRARY\r\n\r\n",
            ),
            (
                "META-INF/jarjar/metadata.json",
                br#"{"jars":[{"path":"META-INF/jarjar/mezz_config.jar"}]}"#,
            ),
            ("META-INF/jarjar/mezz_config.jar", &inner),
        ]);
        let jar = read_jar_bytes(
            "mezz_config-standalone.jar",
            outer.clone(),
            ModLoader::NeoForge,
        )
        .unwrap();
        assert!(!jar.is_mod());
        assert_eq!(jar.ids().collect::<Vec<_>>(), ["mezz_config"]);
        assert_eq!(jar.version_of("mezz_config"), Some(Some("0.7.4")));
        // Fabric has no jar-in-jar without fabric.mod.json.
        let fabric_view = read_jar_bytes("x.jar", outer, ModLoader::Fabric).unwrap();
        assert_eq!(fabric_view.ids().count(), 0);
    }

    #[test]
    fn reads_neoforge_jar_with_jarjar_and_manifest_version() {
        let lib = zip_bytes(&[(
            "META-INF/neoforge.mods.toml",
            b"[[mods]]\nmodId=\"mixin_lib\"\nversion=\"2.0\"\n",
        )]);
        let plain_lib = zip_bytes(&[("com/x/A.class", b"")]);
        let outer = zip_bytes(&[
            (
                "META-INF/neoforge.mods.toml",
                b"[[mods]]\nmodId=\"jei\"\nversion=\"${file.jarVersion}\"\n\
                  [[dependencies.jei]]\nmodId=\"neoforge\"\ntype=\"required\"\n\
                  [[dependencies.jei]]\nmodId=\"mezz_config\"\ntype=\"required\"\nversionRange=\"[3,)\"\n",
            ),
            (
                "META-INF/MANIFEST.MF",
                b"Manifest-Version: 1.0\r\nImplementation-Version: 19.21.0.247\r\n\r\n",
            ),
            (
                "META-INF/jarjar/metadata.json",
                br#"{"jars":[{"path":"META-INF/jarjar/lib.jar"},{"path":"META-INF/jarjar/plain.jar"}]}"#,
            ),
            ("META-INF/jarjar/lib.jar", &lib),
            ("META-INF/jarjar/plain.jar", &plain_lib),
        ]);
        let jar = read_jar_bytes("jei.jar", outer, ModLoader::NeoForge).unwrap();
        assert_eq!(jar.mods[0].version.as_deref(), Some("19.21.0.247"));
        assert_eq!(jar.ids().collect::<Vec<_>>(), ["jei", "mixin_lib"]);
        // A Fabric profile does not read NeoForge metadata.
        let fabric_view = read_jar_bytes(
            "jei.jar",
            zip_bytes(&[
                ("META-INF/neoforge.mods.toml", b""),
                ("META-INF/mods.toml", b""),
            ]),
            ModLoader::Fabric,
        )
        .unwrap();
        assert!(!fabric_view.is_mod());
        assert_eq!(fabric_view.other_loaders, ["NeoForge", "Forge"]);
    }

    #[test]
    fn records_the_metadata_file_and_language_loader() {
        let forge_style = zip_bytes(&[(
            "META-INF/mods.toml",
            b"modLoader=\"javafml\"\nloaderVersion=\"[47,)\"\n[[mods]]\nmodId=\"old\"\nversion=\"1\"\n",
        )]);
        let jar = read_jar_bytes("old.jar", forge_style, ModLoader::NeoForge).unwrap();
        assert_eq!(jar.metadata_file, Some("META-INF/mods.toml"));
        assert_eq!(jar.language.as_ref().unwrap().name, "javafml");
        let fabric_on_neoforge = zip_bytes(&[("fabric.mod.json", &fabric("x", "1", "", &[]))]);
        let jar = read_jar_bytes("x.jar", fabric_on_neoforge, ModLoader::NeoForge).unwrap();
        assert!(!jar.is_mod());
        assert_eq!(jar.metadata_file, None);
        assert_eq!(jar.other_loaders, ["Fabric"]);
    }

    /// The start of a class file whose code uses `strings`, and which has
    /// the name `not.used` in it too.
    fn class_file(strings: &[&str]) -> Vec<u8> {
        let mut pool = Vec::new();
        let mut count = 1u16;
        let text = |pool: &mut Vec<u8>, t: &str| {
            pool.push(1);
            pool.extend((t.len() as u16).to_be_bytes());
            pool.extend(t.as_bytes());
        };
        text(&mut pool, "not.used");
        // A long, which takes two places.
        pool.push(5);
        pool.extend([0; 8]);
        count += 3;
        for s in strings {
            text(&mut pool, s);
            pool.push(8);
            pool.extend(count.to_be_bytes());
            count += 2;
        }
        let mut out = vec![0xCA, 0xFE, 0xBA, 0xBE, 0, 0, 0, 69];
        out.extend(count.to_be_bytes());
        out.extend(pool);
        out
    }

    #[test]
    fn finds_language_loaders_in_libraries() {
        const SERVICE: &str =
            "META-INF/services/net.neoforged.neoforgespi.language.IModLanguageLoader";
        // Like Scalable Cat's Force: no mods file, only the class.
        let scala = zip_bytes(&[
            (
                "META-INF/MANIFEST.MF",
                b"Implementation-Version: 6.1.1-mc26.1.2-3.9.0\n",
            ),
            (SERVICE, b"# the loader\na.b.Scala\n"),
            (
                "a/b/Scala.class",
                &class_file(&["kotori_scala", "Not An Id"]),
            ),
        ]);
        let jar = read_jar_bytes("scala.jar", scala.clone(), ModLoader::NeoForge).unwrap();
        assert!(!jar.is_mod());
        assert_eq!(
            jar.language_providers,
            [LanguageProvider {
                strings: vec!["kotori_scala".into()],
                version: Some("6.1.1-mc26.1.2-3.9.0".into()),
                bundled: false,
            }]
        );
        let outer = zip_bytes(&[
            (
                "META-INF/jarjar/metadata.json",
                br#"{"jars":[{"path":"META-INF/jarjar/scala.jar"}]}"#,
            ),
            ("META-INF/jarjar/scala.jar", &scala),
        ]);
        let jar = read_jar_bytes("outer.jar", outer, ModLoader::NeoForge).unwrap();
        assert!(jar.language_providers[0].bundled);

        let odd = zip_bytes(&[
            (SERVICE, b"a.B\nc.D\n"),
            ("a/B.class", b"\xCA\xFE\xBA\xBE\0"),
        ]);
        let jar = read_jar_bytes("odd.jar", odd, ModLoader::NeoForge).unwrap();
        assert_eq!(jar.language_providers.len(), 1);
        assert!(jar.language_providers[0].strings.is_empty());
    }

    #[test]
    fn broken_outer_metadata_is_an_error() {
        let bad = zip_bytes(&[("fabric.mod.json", b"{")]);
        assert!(matches!(
            read_jar_bytes("bad.jar", bad, ModLoader::Fabric),
            Err(ScanError::Metadata { .. })
        ));
        assert!(matches!(
            read_jar_bytes("bad.jar", b"plain text".to_vec(), ModLoader::Fabric),
            Err(ScanError::Jar(_))
        ));
    }

    #[test]
    fn indexes_a_folder_and_finds_unmet_requirements() {
        let dir = tempfile::tempdir().unwrap();
        write(
            dir.path(),
            "modmenu.jar",
            &zip_bytes(&[(
                "fabric.mod.json",
                &fabric(
                    "modmenu",
                    "11.0.3",
                    r#""fabricloader":">=0.15","fabric-api":"*","placeholder-api":">=2.4","cloth-config":"*""#,
                    &[],
                ),
            )]),
        );
        write(
            dir.path(),
            "Fabric-API.JAR",
            &zip_bytes(&[("fabric.mod.json", &fabric("fabric-api", "0.116.7", "", &[]))]),
        );
        write(
            dir.path(),
            "placeholder.jar",
            &zip_bytes(&[(
                "fabric.mod.json",
                &fabric("placeholder-api", "2.3.0", "", &[]),
            )]),
        );
        write(dir.path(), "broken.jar", b"nope");
        write(dir.path(), ".hidden.jar", b"nope");
        write(dir.path(), "notes.txt", b"nope");
        fs::create_dir(dir.path().join("sub.jar")).unwrap();

        let (index, errors) = scan_dir(dir.path(), ModLoader::Fabric).unwrap();
        assert_eq!(errors.len(), 1);
        assert_eq!(errors[0].0, "broken.jar");
        assert_eq!(index.jars().len(), 3);
        assert_eq!(index.provider("fabric-api").unwrap().file, "Fabric-API.JAR");
        assert!(
            index
                .provider_except("fabric-api", &["fabric-api.jar"])
                .is_none()
        );

        let unmet = index.unmet(ModLoader::Fabric);
        let summary: Vec<_> = unmet
            .iter()
            .map(|u| (u.requirement.id.as_str(), u.found.clone()))
            .collect();
        assert_eq!(
            summary,
            [
                ("cloth-config", None),
                (
                    "placeholder-api",
                    Some(("placeholder.jar".to_owned(), "2.3.0".to_owned()))
                ),
            ]
        );
        assert!(unmet.iter().all(|u| u.needed_by == "modmenu.jar"));

        let (empty, _) = scan_dir(&dir.path().join("none"), ModLoader::Fabric).unwrap();
        assert!(empty.jars().is_empty());
    }

    #[test]
    fn a_file_that_cannot_be_read_is_not_a_missing_mod() {
        let dir = tempfile::tempdir().unwrap();
        let needs = |id: &str| format!(r#""{id}":"*""#);
        for (file, id) in [("one.jar", "library"), ("two.jar", "other")] {
            let json = fabric(file.trim_end_matches(".jar"), "1", &needs(id), &[]);
            write(dir.path(), file, &zip_bytes(&[("fabric.mod.json", &json)]));
        }
        let broken = zip_bytes(&[("fabric.mod.json", br#"{"id": "library", "depends": 1}"#)]);
        write(dir.path(), "x.jar", &broken);
        let (mut index, errors) = scan_dir(dir.path(), ModLoader::Fabric).unwrap();
        assert_eq!(errors.len(), 1);
        let unread = |index: &ModIndex| -> Vec<_> {
            let unmet = index.unmet(ModLoader::Fabric);
            unmet
                .into_iter()
                .map(|u| (u.requirement.id, u.unread))
                .collect()
        };
        assert_eq!(
            unread(&index),
            [
                ("library".to_owned(), vec!["x.jar".to_owned()]),
                ("other".to_owned(), vec![])
            ]
        );
        // Another file in its place.
        let json = fabric("library", "1", "", &[]);
        let jar = read_jar_bytes(
            "x.jar",
            zip_bytes(&[("fabric.mod.json", &json)]),
            ModLoader::Fabric,
        );
        index.insert("X.jar", jar.unwrap());
        assert_eq!(unread(&index), [("other".to_owned(), vec![])]);
        assert_eq!(index.unread().count(), 0);

        // The same for a jar nested in another one.
        let outer = zip_bytes(&[
            (
                "fabric.mod.json",
                &fabric("outer", "1", "", &["META-INF/jars/in.jar"]),
            ),
            ("META-INF/jars/in.jar", &broken),
        ]);
        index.remove("x.jar");
        index.insert(
            "outer.jar",
            read_jar_bytes("outer.jar", outer, ModLoader::Fabric).unwrap(),
        );
        assert_eq!(index.unread_with("library"), ["outer.jar"]);
    }

    #[test]
    fn a_file_name_tells_which_mod_a_broken_jar_seems_to_be() {
        let seems = |file: &str, id: &str| {
            Unread {
                file: file.into(),
                ids: Vec::new(),
            }
            .seems_to_hold(id)
        };
        assert!(seems("refinedstorage-neoforge-3.3.2.jar", "refinedstorage"));
        assert!(seems("Fabric-API-0.116.7+1.21.1.jar", "fabric-api"));
        assert!(seems("fabric-api.jar", "fabric_api"));
        assert!(seems("jei-mc1.21.1-neoforge-19.21.jar", "jei"));
        assert!(!seems(
            "refinedstorage-jei-integration-neoforge-2.0.1.jar",
            "refinedstorage"
        ));
        assert!(!seems("modmenus-1.jar", "modmenu"));
        assert!(!seems("a.jar", "refinedstorage"));
    }

    #[test]
    fn icons_from_metadata_or_pack_png() {
        let dir = tempfile::tempdir().unwrap();
        let named = zip_bytes(&[
            (
                FABRIC_MOD_JSON,
                br#"{"id": "a", "icon": {"32": "missing.png", "128": "assets/a/big.png"}}"#,
            ),
            ("assets/a/big.png", b"BIG"),
            ("pack.png", b"PACK"),
        ]);
        write(dir.path(), "named.jar", &named);
        assert_eq!(
            read_icon(&dir.path().join("named.jar")).unwrap().as_deref(),
            Some(&b"BIG"[..])
        );

        let missing = zip_bytes(&[
            (
                NEOFORGE_MODS_TOML,
                b"[[mods]]\nmodId=\"b\"\nlogoFile=\"gone.png\"\n",
            ),
            ("pack.png", b"PACK"),
        ]);
        write(dir.path(), "missing.jar", &missing);
        assert_eq!(
            read_icon(&dir.path().join("missing.jar"))
                .unwrap()
                .as_deref(),
            Some(&b"PACK"[..]),
            "a named picture that is not there falls back to pack.png"
        );

        write(dir.path(), "none.jar", &zip_bytes(&[("x.class", b"x")]));
        assert_eq!(read_icon(&dir.path().join("none.jar")).unwrap(), None);

        let folder = dir.path().join("folder-pack");
        fs::create_dir(&folder).unwrap();
        assert_eq!(read_icon(&folder).unwrap(), None);
        write(&folder, "pack.png", b"FOLDER");
        assert_eq!(read_icon(&folder).unwrap().as_deref(), Some(&b"FOLDER"[..]));

        write(dir.path(), "broken.jar", b"not a zip");
        assert!(read_icon(&dir.path().join("broken.jar")).is_err());
    }
}
