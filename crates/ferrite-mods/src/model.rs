//! Mods as the launcher sees them, independent of where they come from.
//!
//! Mod sources (`ferrite-sources`) turn their API
//! responses into these types and implement [`ModProvider`]; the install
//! pipeline (`ferrite-mods`) only works with these types. The
//! record of what is installed in a game directory ([`ModManifest`]) is
//! defined here too, so a UI can show it without knowing any API.
//!
//! This module does no I/O.

use std::collections::BTreeMap;
use std::fmt;
use std::path::Path;
use std::str::FromStr;

pub use ferrite_profile::ModLoader;
use serde::{Deserialize, Serialize};

pub type BoxError = Box<dyn std::error::Error + Send + Sync>;

/// Where a mod comes from.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ModSource {
    Modrinth,
    CurseForge,
}

impl ModSource {
    pub const ALL: [ModSource; 2] = [ModSource::Modrinth, ModSource::CurseForge];

    pub fn name(self) -> &'static str {
        match self {
            ModSource::Modrinth => "Modrinth",
            ModSource::CurseForge => "CurseForge",
        }
    }

    /// The lowercase key used in files and on the command line.
    pub fn key(self) -> &'static str {
        match self {
            ModSource::Modrinth => "modrinth",
            ModSource::CurseForge => "curseforge",
        }
    }
}

impl fmt::Display for ModSource {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.name())
    }
}

impl FromStr for ModSource {
    type Err = String;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        ModSource::ALL
            .into_iter()
            .find(|m| m.key().eq_ignore_ascii_case(s))
            .ok_or_else(|| format!("unknown mod source {s:?} (expected modrinth or curseforge)"))
    }
}

/// The game a mod must fit: one Minecraft version and one loader.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct Target {
    pub game_version: String,
    pub loader: ModLoader,
}

impl Target {
    pub fn new(game_version: impl Into<String>, loader: ModLoader) -> Self {
        Self {
            game_version: game_version.into(),
            loader,
        }
    }
}

impl fmt::Display for Target {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{} {}", self.loader, self.game_version)
    }
}

/// How finished a mod version is, from most to least stable.
#[derive(
    Debug, Clone, Copy, Default, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize,
)]
#[serde(rename_all = "lowercase")]
pub enum Channel {
    #[default]
    Release,
    Beta,
    Alpha,
}

impl Channel {
    pub const ALL: [Channel; 3] = [Channel::Release, Channel::Beta, Channel::Alpha];

    pub fn is_release(&self) -> bool {
        *self == Channel::Release
    }

    pub fn key(self) -> &'static str {
        match self {
            Channel::Release => "release",
            Channel::Beta => "beta",
            Channel::Alpha => "alpha",
        }
    }
}

impl fmt::Display for Channel {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.key())
    }
}

impl FromStr for Channel {
    type Err = String;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        Channel::ALL
            .into_iter()
            .find(|c| c.key().eq_ignore_ascii_case(s))
            .ok_or_else(|| {
                format!("unknown release channel {s:?} (expected release, beta or alpha)")
            })
    }
}

/// What a search asks for. Results only include mods with a file for
/// `target`, unless it says otherwise.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SearchQuery {
    pub text: String,
    pub target: Target,
    /// Also mods without a file for `target`.
    pub unfit: bool,
    pub limit: u32,
    pub offset: u32,
}

impl SearchQuery {
    pub fn new(text: impl Into<String>, target: Target) -> Self {
        Self {
            text: text.into(),
            target,
            unfit: false,
            limit: 20,
            offset: 0,
        }
    }
}

/// Whether a mod runs on Minecraft's dedicated server, as its source
/// says (Modrinth's `server_side`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ServerSupport {
    /// The mod must be on the server too.
    Required,
    /// The mod works on the server, but does not have to be there.
    Optional,
    /// The mod does nothing on a server (a client-only mod).
    Unsupported,
}

impl ServerSupport {
    /// Modrinth's `server_side` value; `None` for `unknown` or anything
    /// else.
    pub fn from_modrinth(value: &str) -> Option<ServerSupport> {
        match value {
            "required" => Some(ServerSupport::Required),
            "optional" => Some(ServerSupport::Optional),
            "unsupported" => Some(ServerSupport::Unsupported),
            _ => None,
        }
    }

    /// Whether the mod belongs on a server.
    pub fn runs_on_server(self) -> bool {
        self != ServerSupport::Unsupported
    }
}

/// A mod project (all its versions together).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Project {
    pub source: ModSource,
    /// Stable id at the source.
    pub id: String,
    /// Readable id at the source; it can change.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub slug: Option<String>,
    pub title: String,
    #[serde(default)]
    pub summary: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub author: Option<String>,
    #[serde(default)]
    pub downloads: u64,
    /// The project's page on the source's website.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub page_url: Option<String>,
    /// Address of the project's icon (a small square picture), if the
    /// source has one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub icon_url: Option<String>,
    /// Whether it runs on a dedicated server, if the source says.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub server: Option<ServerSupport>,
}

/// One page of search results.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SearchPage {
    pub hits: Vec<Project>,
    /// Total matches at the source, if it says.
    pub total: Option<u64>,
}

/// The file of a mod version that goes into the `mods` folder.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ModFile {
    pub file_name: String,
    /// Where to download it. `None` when the source does not allow
    /// downloads outside its own website or app.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub url: Option<String>,
    /// Lowercase hex SHA-1.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sha1: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub size: Option<u64>,
}

/// How one mod version relates to another project.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum DependencyKind {
    /// Must be installed for the mod to work.
    Required,
    /// Adds features when present.
    Optional,
    /// Must not be installed together with the mod.
    Incompatible,
    /// Already bundled inside the mod's file.
    Embedded,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Dependency {
    /// Project id at the same source.
    pub project_id: String,
    /// A specific version, when the mod asks for one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub version_id: Option<String>,
    pub kind: DependencyKind,
}

/// One downloadable version of a project.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ModVersion {
    pub source: ModSource,
    pub project_id: String,
    /// Stable id of this version (a file id on CurseForge).
    pub id: String,
    /// Display name.
    pub name: String,
    /// Version number, as the author wrote it.
    pub version_number: String,
    pub channel: Channel,
    pub game_versions: Vec<String>,
    /// Lowercase loader keys (`fabric`, `neoforge`, ...).
    pub loaders: Vec<String>,
    /// Publication time as given by the source (RFC 3339), for sorting.
    pub published: String,
    pub file: ModFile,
    pub dependencies: Vec<Dependency>,
}

impl ModVersion {
    /// Whether the version declares support for `target`.
    pub fn supports(&self, target: &Target) -> bool {
        self.game_versions.iter().any(|v| v == &target.game_version)
            && self
                .loaders
                .iter()
                .any(|l| l.eq_ignore_ascii_case(target.loader.key()))
    }

    pub fn required_dependencies(&self) -> impl Iterator<Item = &Dependency> {
        self.dependencies
            .iter()
            .filter(|d| d.kind == DependencyKind::Required)
    }
}

/// Which versions of a mod there are to choose from. The user sets it once,
/// for every download of a mod. Releases that fit always show.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(default)]
pub struct ShownVersions {
    /// The least stable channel that shows.
    #[serde(skip_serializing_if = "Channel::is_release")]
    pub channel: Channel,
    /// Also versions for another Minecraft version or loader.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub unfit: bool,
}

impl ShownVersions {
    /// Whether betas and alphas show.
    pub fn unstable(self) -> bool {
        !self.channel.is_release()
    }

    pub fn set_unstable(&mut self, unstable: bool) {
        self.channel = match unstable {
            true => Channel::Alpha,
            false => Channel::Release,
        };
    }

    pub fn shows(self, version: &ModVersion, target: &Target) -> bool {
        version.channel <= self.channel && (self.unfit || version.supports(target))
    }

    /// The newest of `versions` that shows, which is the one to suggest. One
    /// for another loader is that only when there is none for this one: it
    /// cannot run, while one for another Minecraft version may.
    pub fn newest<'a>(self, versions: &'a [ModVersion], target: &Target) -> Option<&'a ModVersion> {
        let same_loader = |v: &ModVersion| {
            let loader = target.loader.key();
            v.loaders.is_empty() || v.loaders.iter().any(|l| l.eq_ignore_ascii_case(loader))
        };
        newest_of(versions, |v| self.shows(v, target) && same_loader(v))
            .or_else(|| newest_of(versions, |v| self.shows(v, target)))
    }
}

/// The newest version that supports `target` and is at least as stable as
/// `channel`. Newer means a later publication time; ties keep the order
/// the source returned.
pub fn pick_version<'a>(
    versions: &'a [ModVersion],
    target: &Target,
    channel: Channel,
) -> Option<&'a ModVersion> {
    newest_of(versions, |v| v.channel <= channel && v.supports(target))
}

fn newest_of(versions: &[ModVersion], counts: impl Fn(&ModVersion) -> bool) -> Option<&ModVersion> {
    let mut best: Option<&ModVersion> = None;
    for v in versions.iter().filter(|v| counts(v)) {
        if best.is_none_or(|b| v.published > b.published) {
            best = Some(v);
        }
    }
    best
}

/// What a source has for an installed mod.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Latest {
    /// The newest version that shows, whether it is installed or not.
    pub newest: Option<ModVersion>,
    /// When the installed version was published, if the source told.
    pub installed: Option<String>,
}

#[derive(Debug, thiserror::Error)]
pub enum ProviderError {
    /// The source needs setup first, such as an API key.
    #[error("{source_name} is not set up: {message}")]
    NotConfigured {
        source_name: &'static str,
        message: String,
    },
    #[error("{0} was not found")]
    NotFound(String),
    /// `message` already includes the text of `cause`.
    #[error("{what}: {message}")]
    Request {
        what: String,
        message: String,
        cause: Option<BoxError>,
    },
    #[error("unexpected response for {what}: {message}")]
    BadResponse { what: String, message: String },
}

/// A place to search for and download mods.
pub trait ModProvider: Send + Sync {
    fn source(&self) -> ModSource;

    /// Mods matching the query that have a file for its target.
    fn search(&self, query: &SearchQuery) -> Result<SearchPage, ProviderError>;

    /// A project by id or slug.
    fn project(&self, id_or_slug: &str) -> Result<Project, ProviderError>;

    /// The versions of a project (by id) that support `target`, in any
    /// order. Use [`pick_version`] to choose one.
    fn versions(&self, project_id: &str, target: &Target)
    -> Result<Vec<ModVersion>, ProviderError>;

    /// Every version of a project (by id), in any order.
    fn all_versions(&self, project_id: &str) -> Result<Vec<ModVersion>, ProviderError>;

    /// What there is for each of the installed `mods`, which are all from
    /// this source, in their order. A source that can answer for many mods at
    /// once does so here.
    fn latest(
        &self,
        mods: &[&InstalledMod],
        target: &Target,
        shown: ShownVersions,
    ) -> Result<Vec<Latest>, ProviderError> {
        mods.iter()
            .map(|m| latest_of(self, m, target, shown))
            .collect()
    }

    /// One version of a project by its id.
    fn version(&self, project_id: &str, version_id: &str) -> Result<ModVersion, ProviderError>;

    /// The project and version that published each of `files`, in their
    /// order, found by what is in the file and not by its name. `None` for
    /// one that this source does not know.
    fn published(
        &self,
        files: &[&Path],
    ) -> Result<Vec<Option<(Project, ModVersion)>>, ProviderError>;
}

/// What `provider` has for the installed mod `m`, by its list of versions.
pub fn latest_of(
    provider: &(impl ModProvider + ?Sized),
    m: &InstalledMod,
    target: &Target,
    shown: ShownVersions,
) -> Result<Latest, ProviderError> {
    let versions = match shown.unfit {
        true => provider.all_versions(&m.project_id)?,
        false => provider.versions(&m.project_id, target)?,
    };
    let installed = versions.iter().find(|v| v.id == m.version_id);
    Ok(Latest {
        installed: installed.map(|v| v.published.clone()),
        newest: shown.newest(&versions, target).cloned(),
    })
}

/// Whether `name` can be used as a file name directly inside the `mods`
/// folder: a plain `.jar` name with no directory parts, no characters that
/// some OS refuses, and not hidden. File names come from the network, so
/// this check is what keeps a download inside the folder.
pub fn is_safe_jar_name(name: &str) -> bool {
    is_safe_file_name(name, "jar")
}

/// Whether `name` is a plain file name ending in `.<extension>` (any
/// case) that can be used directly inside a folder of the game
/// directory: no directory parts, no characters that some OS refuses, no
/// reserved Windows device name, and not hidden.
pub fn is_safe_file_name(name: &str, extension: &str) -> bool {
    const RESERVED: &[&str] = &[
        "con", "prn", "aux", "nul", "com1", "com2", "com3", "com4", "com5", "com6", "com7", "com8",
        "com9", "lpt1", "lpt2", "lpt3", "lpt4", "lpt5", "lpt6", "lpt7", "lpt8", "lpt9",
    ];
    if name.is_empty() || name.len() > 200 || name.starts_with('.') || name.ends_with(' ') {
        return false;
    }
    if name.chars().any(|c| {
        c.is_control() || matches!(c, '/' | '\\' | ':' | '*' | '?' | '"' | '<' | '>' | '|')
    }) {
        return false;
    }
    let lower = name.to_ascii_lowercase();
    let Some(stem) = lower
        .strip_suffix(&extension.to_ascii_lowercase())
        .and_then(|s| s.strip_suffix('.'))
    else {
        return false;
    };
    let base = stem.split('.').next().unwrap_or(stem);
    !stem.is_empty() && !RESERVED.contains(&base)
}

/// Version of the installed-mods file format written by Ferrite.
pub const MANIFEST_SCHEMA: u32 = 1;

fn default_schema() -> u32 {
    MANIFEST_SCHEMA
}

/// A project at a source.
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub struct ModRef {
    pub source: ModSource,
    pub project_id: String,
}

impl ModRef {
    pub fn new(source: ModSource, project_id: impl Into<String>) -> Self {
        Self {
            source,
            project_id: project_id.into(),
        }
    }
}

/// A mod the launcher put into a `mods` folder.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct InstalledMod {
    pub source: ModSource,
    pub project_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub slug: Option<String>,
    pub title: String,
    pub version_id: String,
    pub version_number: String,
    pub channel: Channel,
    /// File name inside the `mods` folder.
    pub file_name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sha1: Option<String>,
    /// The Minecraft version and loader it was picked for.
    pub target: Target,
    /// `true` when the user asked for it, `false` when it was installed
    /// as a dependency of another mod.
    pub explicit: bool,
    /// Projects (same source) this version requires.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub requires: Vec<String>,
    /// Other installed projects (any source) that provide mods this mod's
    /// jar requires, found by reading the jar's metadata.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub needs: Vec<ModRef>,
    /// Address of the project's icon, as the source gave it at the
    /// install or last update.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub icon_url: Option<String>,
    /// Whether it runs on a dedicated server, as the source said at the
    /// install or last update (or when it was looked up later).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub server: Option<ServerSupport>,
    /// Unix time (seconds) of the install or last update.
    #[serde(default)]
    pub installed_at: u64,
    /// When the version was published, as the source gave it. `None` in
    /// records from before this was kept.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub published: Option<String>,
    /// The user chose a version that its author did not make for `target`.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub unfit: bool,
    /// Key of the modpack that it came with (see `ferrite_modpack`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pack: Option<String>,
    /// The mod is switched off. Not in the file: the name of the jar says
    /// it (see [`crate::switch`]), and reading the record looks there.
    #[serde(skip)]
    pub off: bool,
    /// Fields written by a newer launcher, kept as they are.
    #[serde(flatten)]
    pub extra: BTreeMap<String, serde_json::Value>,
}

impl InstalledMod {
    /// Record for `version` of `project`.
    pub fn new(project: &Project, version: &ModVersion, target: &Target, explicit: bool) -> Self {
        Self {
            source: version.source,
            project_id: version.project_id.clone(),
            slug: project.slug.clone(),
            title: project.title.clone(),
            icon_url: project.icon_url.clone(),
            server: project.server,
            version_id: version.id.clone(),
            version_number: version.version_number.clone(),
            channel: version.channel,
            file_name: version.file.file_name.clone(),
            sha1: version.file.sha1.clone(),
            target: target.clone(),
            explicit,
            requires: version
                .required_dependencies()
                .map(|d| d.project_id.clone())
                .collect(),
            needs: Vec::new(),
            installed_at: 0,
            published: Some(version.published.clone()).filter(|p| !p.is_empty()),
            unfit: !version.supports(target),
            pack: None,
            off: false,
            extra: BTreeMap::new(),
        }
    }

    /// The name of its jar in the `mods` folder as it is now.
    pub fn disk_name(&self) -> String {
        crate::switch::disk_name(&self.file_name, self.off)
    }

    pub fn is(&self, source: ModSource, project_id: &str) -> bool {
        self.source == source && self.project_id == project_id
    }

    /// Whether this mod requires `(source, project_id)`, as its source
    /// says or as its jar says.
    pub fn depends_on(&self, source: ModSource, project_id: &str) -> bool {
        (self.source == source && self.requires.iter().any(|r| r == project_id))
            || self
                .needs
                .iter()
                .any(|n| n.source == source && n.project_id == project_id)
    }

    /// Whether `key` names this mod: its project id, slug, title or file
    /// name (case-insensitive except for the id).
    pub fn matches(&self, key: &str) -> bool {
        self.project_id == key
            || self
                .slug
                .as_deref()
                .is_some_and(|s| s.eq_ignore_ascii_case(key))
            || self.title.eq_ignore_ascii_case(key)
            || self.file_name.eq_ignore_ascii_case(key)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum ManifestError {
    #[error(
        "installed-mods file format {0} is newer than this launcher supports ({MANIFEST_SCHEMA})"
    )]
    UnsupportedSchema(u32),
    #[error("unsafe mod file name {0:?}")]
    UnsafeFileName(String),
    #[error("{0} is listed twice")]
    Duplicate(String),
}

/// What the launcher installed into one `mods` folder.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ModManifest {
    #[serde(default = "default_schema")]
    pub schema: u32,
    #[serde(default)]
    pub mods: Vec<InstalledMod>,
    #[serde(flatten)]
    pub extra: BTreeMap<String, serde_json::Value>,
}

impl Default for ModManifest {
    fn default() -> Self {
        Self {
            schema: MANIFEST_SCHEMA,
            mods: Vec::new(),
            extra: BTreeMap::new(),
        }
    }
}

impl ModManifest {
    /// Reject files written by a newer launcher, unsafe file names and
    /// duplicate entries. A manifest read from disk is checked before any
    /// file it names is touched.
    pub fn validate(&self) -> Result<(), ManifestError> {
        if self.schema > MANIFEST_SCHEMA {
            return Err(ManifestError::UnsupportedSchema(self.schema));
        }
        for (i, m) in self.mods.iter().enumerate() {
            if !is_safe_jar_name(&m.file_name) {
                return Err(ManifestError::UnsafeFileName(m.file_name.clone()));
            }
            for other in &self.mods[..i] {
                if other.is(m.source, &m.project_id) {
                    return Err(ManifestError::Duplicate(format!(
                        "{} project {}",
                        m.source, m.project_id
                    )));
                }
                if other.file_name.eq_ignore_ascii_case(&m.file_name) {
                    return Err(ManifestError::Duplicate(format!("file {}", m.file_name)));
                }
            }
        }
        Ok(())
    }

    pub fn get(&self, source: ModSource, project_id: &str) -> Option<&InstalledMod> {
        self.mods.iter().find(|m| m.is(source, project_id))
    }

    /// Mods named by `key` (see [`InstalledMod::matches`]), optionally
    /// limited to one source.
    pub fn find(&self, key: &str, source: Option<ModSource>) -> Vec<&InstalledMod> {
        self.mods
            .iter()
            .filter(|m| source.is_none_or(|s| m.source == s) && m.matches(key))
            .collect()
    }

    /// Installed mods that require `(source, project_id)`.
    pub fn dependents(&self, source: ModSource, project_id: &str) -> Vec<&InstalledMod> {
        self.mods
            .iter()
            .filter(|m| m.depends_on(source, project_id))
            .collect()
    }

    /// Insert or replace the entry for the same project.
    pub fn upsert(&mut self, entry: InstalledMod) -> Option<InstalledMod> {
        match self
            .mods
            .iter_mut()
            .find(|m| m.is(entry.source, &entry.project_id))
        {
            Some(slot) => Some(std::mem::replace(slot, entry)),
            None => {
                self.mods.push(entry);
                None
            }
        }
    }

    pub fn remove(&mut self, source: ModSource, project_id: &str) -> Option<InstalledMod> {
        let i = self.mods.iter().position(|m| m.is(source, project_id))?;
        Some(self.mods.remove(i))
    }

    /// Mods installed only as dependencies that nothing installed
    /// requires any more.
    pub fn orphans(&self) -> Vec<&InstalledMod> {
        self.mods
            .iter()
            .filter(|m| !m.explicit && self.dependents(m.source, &m.project_id).is_empty())
            .collect()
    }

    /// The mods that were installed as dependencies and that nothing
    /// installed would require any more once the given mod is removed,
    /// following chains (a library of a library). They are only reported:
    /// a mod pulled in as a dependency may still be one the player uses
    /// for its own sake, such as Sodium after Iris.
    pub fn left_unused(&self, source: ModSource, project_id: &str) -> Vec<InstalledMod> {
        let mut rest = self.clone();
        let mut out = Vec::new();
        if rest.remove(source, project_id).is_none() {
            return out;
        }
        loop {
            let next: Vec<InstalledMod> = rest.orphans().into_iter().cloned().collect();
            if next.is_empty() {
                return out;
            }
            for m in next {
                rest.remove(m.source, &m.project_id);
                // Ones that were already unused before stay out of it.
                if self.dependents(m.source, &m.project_id).is_empty() {
                    continue;
                }
                out.push(m);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn version(
        id: &str,
        published: &str,
        channel: Channel,
        games: &[&str],
        loaders: &[&str],
    ) -> ModVersion {
        ModVersion {
            source: ModSource::Modrinth,
            project_id: "P".into(),
            id: id.into(),
            name: id.into(),
            version_number: id.into(),
            channel,
            game_versions: games.iter().map(|s| s.to_string()).collect(),
            loaders: loaders.iter().map(|s| s.to_string()).collect(),
            published: published.into(),
            file: ModFile {
                file_name: format!("{id}.jar"),
                url: Some(format!("https://cdn/{id}.jar")),
                sha1: None,
                size: None,
            },
            dependencies: vec![],
        }
    }

    fn installed(id: &str, explicit: bool, requires: &[&str]) -> InstalledMod {
        InstalledMod {
            source: ModSource::Modrinth,
            project_id: id.into(),
            slug: Some(id.to_lowercase()),
            title: format!("Mod {id}"),
            version_id: "v".into(),
            version_number: "1".into(),
            channel: Channel::Release,
            file_name: format!("{id}.jar"),
            sha1: None,
            target: Target::new("1.21.1", ModLoader::Fabric),
            explicit,
            requires: requires.iter().map(|s| s.to_string()).collect(),
            needs: Vec::new(),
            icon_url: None,
            server: None,
            installed_at: 0,
            published: None,
            unfit: false,
            pack: None,
            off: false,
            extra: BTreeMap::new(),
        }
    }

    #[test]
    fn a_version_for_another_loader_is_the_last_choice() {
        let target = Target::new("1.21.1", ModLoader::Fabric);
        let all = ShownVersions {
            channel: Channel::Release,
            unfit: true,
        };
        let versions = [
            version(
                "neo",
                "2024-03",
                Channel::Release,
                &["1.21.4"],
                &["neoforge"],
            ),
            version(
                "later",
                "2024-02",
                Channel::Release,
                &["1.21.4"],
                &["fabric"],
            ),
            version(
                "fits",
                "2024-01",
                Channel::Release,
                &["1.21.1"],
                &["fabric"],
            ),
        ];
        let newest = |versions: &[ModVersion]| all.newest(versions, &target).unwrap().id.clone();
        assert_eq!(newest(&versions), "later");
        assert_eq!(newest(&versions[..1]), "neo");
    }

    #[test]
    fn picks_newest_supported_version_within_channel() {
        let t = Target::new("1.21.1", ModLoader::Fabric);
        let vs = vec![
            version(
                "old",
                "2024-01-01T00:00:00Z",
                Channel::Release,
                &["1.21.1"],
                &["fabric"],
            ),
            version(
                "beta",
                "2024-03-01T00:00:00Z",
                Channel::Beta,
                &["1.21.1"],
                &["fabric"],
            ),
            version(
                "new",
                "2024-02-01T00:00:00Z",
                Channel::Release,
                &["1.21.1"],
                &["fabric"],
            ),
            version(
                "neo",
                "2024-04-01T00:00:00Z",
                Channel::Release,
                &["1.21.1"],
                &["neoforge"],
            ),
            version(
                "other",
                "2024-05-01T00:00:00Z",
                Channel::Release,
                &["1.21"],
                &["fabric"],
            ),
        ];
        assert_eq!(pick_version(&vs, &t, Channel::Release).unwrap().id, "new");
        assert_eq!(pick_version(&vs, &t, Channel::Beta).unwrap().id, "beta");
        let neo = Target::new("1.21.1", ModLoader::NeoForge);
        assert_eq!(pick_version(&vs, &neo, Channel::Alpha).unwrap().id, "neo");
        assert!(
            pick_version(&vs, &Target::new("1.20", ModLoader::Fabric), Channel::Alpha).is_none()
        );
    }

    #[test]
    fn loader_match_ignores_case() {
        let v = version("a", "x", Channel::Release, &["1.21.1"], &["NeoForge"]);
        assert!(v.supports(&Target::new("1.21.1", ModLoader::NeoForge)));
    }

    #[test]
    fn safe_jar_names() {
        for ok in [
            "sodium-fabric-0.6.0+mc1.21.1.jar",
            "Mod Name 1.0.JAR",
            "a.jar",
        ] {
            assert!(is_safe_jar_name(ok), "{ok}");
        }
        for bad in [
            "",
            ".jar",
            ".hidden.jar",
            "../evil.jar",
            "dir/a.jar",
            "dir\\a.jar",
            "a.zip",
            "a.jar ",
            "C:a.jar",
            "con.jar",
            "nul.1.jar",
            "a\u{0}.jar",
            "a\n.jar",
            "a?.jar",
        ] {
            assert!(!is_safe_jar_name(bad), "{bad:?}");
        }
        assert!(!is_safe_jar_name(&format!("{}.jar", "a".repeat(300))));
    }

    #[test]
    fn safe_names_with_other_extensions() {
        assert!(is_safe_file_name("Faithful 32x - 1.21.1.zip", "zip"));
        assert!(is_safe_file_name("Pack.ZIP", "zip"));
        assert!(!is_safe_file_name("pack.jar", "zip"));
        assert!(!is_safe_file_name("zip", "zip"));
        assert!(!is_safe_file_name("azip", "zip"));
        assert!(!is_safe_file_name("../a.zip", "zip"));
        assert!(!is_safe_file_name("aux.zip", "zip"));
    }

    #[test]
    fn parses_keys() {
        assert_eq!(
            "CurseForge".parse::<ModSource>().unwrap(),
            ModSource::CurseForge
        );
        assert!("forge".parse::<ModSource>().is_err());
        assert_eq!("beta".parse::<Channel>().unwrap(), Channel::Beta);
        assert!(Channel::Release < Channel::Alpha);
    }

    #[test]
    fn manifest_dependents_and_orphans() {
        let mut m = ModManifest::default();
        m.upsert(installed("A", true, &["LIB"]));
        m.upsert(installed("LIB", false, &[]));
        m.upsert(installed("OLD", false, &[]));
        assert_eq!(m.dependents(ModSource::Modrinth, "LIB").len(), 1);
        let orphans: Vec<_> = m.orphans().iter().map(|x| x.project_id.clone()).collect();
        assert_eq!(orphans, ["OLD"]);
        m.remove(ModSource::Modrinth, "A");
        assert_eq!(m.orphans().len(), 2);
        assert_eq!(m.find("mod lib", None).len(), 1);
        assert_eq!(m.find("lib", Some(ModSource::CurseForge)).len(), 0);
        assert!(m.validate().is_ok());
    }

    #[test]
    fn left_unused_follows_chains_and_skips_old_orphans() {
        let mut m = ModManifest::default();
        m.upsert(installed("IRIS", true, &["SODIUM"]));
        m.upsert(installed("SODIUM", false, &["API"]));
        m.upsert(installed("API", false, &[]));
        m.upsert(installed("OLD", false, &[]));
        m.upsert(installed("OTHER", true, &["SHARED"]));
        m.upsert(installed("SHARED", false, &[]));
        let ids = |v: Vec<InstalledMod>| v.into_iter().map(|x| x.project_id).collect::<Vec<_>>();
        assert_eq!(
            ids(m.left_unused(ModSource::Modrinth, "IRIS")),
            ["SODIUM", "API"]
        );
        assert!(m.left_unused(ModSource::Modrinth, "SHARED").is_empty());
        assert!(m.left_unused(ModSource::Modrinth, "NOPE").is_empty());
        // Nothing changed in the manifest itself.
        assert_eq!(m.mods.len(), 6);
    }

    #[test]
    fn needs_link_mods_across_sources() {
        let mut m = ModManifest::default();
        let mut a = installed("A", true, &[]);
        a.needs.push(ModRef::new(ModSource::CurseForge, "123"));
        m.upsert(a);
        let mut lib = installed("123", false, &[]);
        lib.source = ModSource::CurseForge;
        lib.file_name = "lib.jar".into();
        m.upsert(lib);
        assert_eq!(m.dependents(ModSource::CurseForge, "123").len(), 1);
        assert!(m.dependents(ModSource::Modrinth, "123").is_empty());
        assert!(m.orphans().is_empty());
        let json = serde_json::to_value(&m).unwrap();
        assert_eq!(json["mods"][0]["needs"][0]["source"], "curseforge");
        assert!(json["mods"][1].get("needs").is_none());
    }

    #[test]
    fn manifest_validation() {
        let mut m = ModManifest::default();
        m.mods.push(installed("A", true, &[]));
        m.mods.push(installed("A", true, &[]));
        assert!(matches!(m.validate(), Err(ManifestError::Duplicate(_))));
        m.mods.pop();
        m.mods[0].file_name = "../x.jar".into();
        assert!(matches!(
            m.validate(),
            Err(ManifestError::UnsafeFileName(_))
        ));
        let newer = ModManifest {
            schema: MANIFEST_SCHEMA + 1,
            ..ModManifest::default()
        };
        assert!(matches!(
            newer.validate(),
            Err(ManifestError::UnsupportedSchema(_))
        ));
    }

    #[test]
    fn manifest_keeps_unknown_fields() {
        let json = r#"{"schema":1,"mods":[],"future":{"x":1}}"#;
        let m: ModManifest = serde_json::from_str(json).unwrap();
        let back = serde_json::to_value(&m).unwrap();
        assert_eq!(back["future"]["x"], 1);
    }
}
