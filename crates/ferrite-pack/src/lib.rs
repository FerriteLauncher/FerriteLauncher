//! Resource packs and shader packs as the launcher sees them, independent
//! of where they come from.
//!
//! Both kinds are single `.zip` files that go into a folder of the game
//! directory (`resourcepacks/` or `shaderpacks/`). Unlike mods they have no
//! dependencies and no mod loader; what decides whether a version fits is
//! the Minecraft version and, for shaders, the shader format (packs made
//! for Iris or OptiFine both load in Iris and Oculus).
//!
//! Sources (`ferrite-modrinth`, `ferrite-curseforge`) implement
//! [`PackProvider`] and reuse the project and version types of
//! `ferrite_mods::model`. The record of installed packs ([`PackManifest`]) is
//! defined here so a UI can show it without knowing any API.
//!
//! This crate does no I/O.

use std::collections::BTreeMap;
use std::fmt;
use std::str::FromStr;

pub use ferrite_mods::model::{
    Channel, ModFile, ModSource, ModVersion, Project, ProviderError, SearchPage, is_safe_file_name,
};
use serde::{Deserialize, Serialize};

/// What kind of pack.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub enum PackKind {
    #[serde(rename = "resourcepack")]
    ResourcePack,
    #[serde(rename = "shader")]
    Shader,
}

/// Shader formats (Modrinth loader names) whose packs go into
/// `shaderpacks/`. Iris and Oculus load both.
pub const SHADER_FORMATS: &[&str] = &["iris", "optifine"];
/// Modrinth's loader name for resource packs.
pub const RESOURCE_PACK_LOADER: &str = "minecraft";

impl PackKind {
    pub const ALL: [PackKind; 2] = [PackKind::ResourcePack, PackKind::Shader];

    /// The key used in files and on the command line.
    pub fn key(self) -> &'static str {
        match self {
            PackKind::ResourcePack => "resourcepack",
            PackKind::Shader => "shader",
        }
    }

    /// Readable name, singular.
    pub fn name(self) -> &'static str {
        match self {
            PackKind::ResourcePack => "resource pack",
            PackKind::Shader => "shader pack",
        }
    }

    /// The folder of the game directory the files go into.
    pub fn folder(self) -> &'static str {
        match self {
            PackKind::ResourcePack => "resourcepacks",
            PackKind::Shader => "shaderpacks",
        }
    }

    /// The kind whose files live in `folder` (a top-level folder of the
    /// game directory), if any.
    pub fn from_folder(folder: &str) -> Option<PackKind> {
        PackKind::ALL.into_iter().find(|k| k.folder() == folder)
    }

    /// Modrinth loader names whose versions fit this kind.
    pub fn loaders(self) -> &'static [&'static str] {
        match self {
            PackKind::ResourcePack => &[RESOURCE_PACK_LOADER],
            PackKind::Shader => SHADER_FORMATS,
        }
    }

    /// Whether a version of a project of this kind fits: it names
    /// `game_version` (any version when `None`) and, when it lists
    /// loaders at all, one of [`Self::loaders`]. Shader versions made only
    /// for Canvas or as vanilla core shaders are not shader packs for
    /// Iris, so they do not fit.
    pub fn accepts(self, version: &ModVersion, game_version: Option<&str>) -> bool {
        let game = game_version.is_none_or(|g| version.game_versions.iter().any(|v| v == g));
        let loader = version.loaders.is_empty()
            || version
                .loaders
                .iter()
                .any(|l| self.loaders().iter().any(|k| l.eq_ignore_ascii_case(k)));
        game && loader
    }
}

impl fmt::Display for PackKind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.name())
    }
}

impl FromStr for PackKind {
    type Err = String;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        let s = s.to_ascii_lowercase();
        match s.as_str() {
            "resourcepack" | "resourcepacks" | "resource-pack" => Ok(PackKind::ResourcePack),
            "shader" | "shaders" | "shaderpack" | "shaderpacks" => Ok(PackKind::Shader),
            _ => Err(format!(
                "unknown pack kind {s:?} (expected resourcepack or shader)"
            )),
        }
    }
}

/// What a pack search asks for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PackQuery {
    pub kind: PackKind,
    pub text: String,
    /// Only packs with a version for this Minecraft version; any when
    /// `None`.
    pub game_version: Option<String>,
    pub limit: u32,
    pub offset: u32,
}

impl PackQuery {
    pub fn new(kind: PackKind, text: impl Into<String>, game_version: Option<String>) -> Self {
        Self {
            kind,
            text: text.into(),
            game_version,
            limit: 20,
            offset: 0,
        }
    }
}

/// A place to search for and download packs.
pub trait PackProvider: Send + Sync {
    fn source(&self) -> ModSource;

    /// Packs of the query's kind that match its text and have a version
    /// for its Minecraft version.
    fn search_packs(&self, query: &PackQuery) -> Result<SearchPage, ProviderError>;

    /// A project of this kind by id or slug. A project of another kind is
    /// reported as not found.
    fn pack_project(&self, kind: PackKind, id_or_slug: &str) -> Result<Project, ProviderError>;

    /// The versions of a project (by id) that fit `kind` and
    /// `game_version` (see [`PackKind::accepts`]), in any order. Use
    /// [`pick_pack_version`] to choose one.
    fn pack_versions(
        &self,
        kind: PackKind,
        project_id: &str,
        game_version: Option<&str>,
    ) -> Result<Vec<ModVersion>, ProviderError>;

    /// One version of a project by its id.
    fn pack_version(&self, project_id: &str, version_id: &str)
    -> Result<ModVersion, ProviderError>;
}

/// The newest version that fits (see [`PackKind::accepts`]) and is at
/// least as stable as `channel`. Ties keep the order the source returned.
pub fn pick_pack_version<'a>(
    versions: &'a [ModVersion],
    kind: PackKind,
    game_version: Option<&str>,
    channel: Channel,
) -> Option<&'a ModVersion> {
    let mut best: Option<&ModVersion> = None;
    for v in versions {
        if !kind.accepts(v, game_version) || v.channel > channel {
            continue;
        }
        if best.is_none_or(|b| v.published > b.published) {
            best = Some(v);
        }
    }
    best
}

/// Whether `name` can be a pack file name directly inside the pack's
/// folder: a plain `.zip` name (see [`is_safe_file_name`]).
pub fn is_safe_pack_name(name: &str) -> bool {
    is_safe_file_name(name, "zip")
}

/// Version of the installed-packs file format written by this crate.
pub const MANIFEST_SCHEMA: u32 = 1;

fn default_schema() -> u32 {
    MANIFEST_SCHEMA
}

/// A pack the launcher put into a pack folder.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct InstalledPack {
    pub kind: PackKind,
    pub source: ModSource,
    pub project_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub slug: Option<String>,
    pub title: String,
    pub version_id: String,
    pub version_number: String,
    pub channel: Channel,
    /// File name inside the kind's folder.
    pub file_name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sha1: Option<String>,
    /// The Minecraft version it was picked for; `None` when it was picked
    /// without looking at the Minecraft version. Updates keep to it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub game_version: Option<String>,
    /// Address of the project's icon, as the source gave it at the
    /// install or last update.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub icon_url: Option<String>,
    /// Unix time (seconds) of the install or last update.
    #[serde(default)]
    pub installed_at: u64,
    /// Fields written by a newer launcher, kept as they are.
    #[serde(flatten)]
    pub extra: BTreeMap<String, serde_json::Value>,
}

impl InstalledPack {
    /// Record for `version` of `project`.
    pub fn new(
        kind: PackKind,
        project: &Project,
        version: &ModVersion,
        game_version: Option<String>,
    ) -> Self {
        Self {
            kind,
            source: version.source,
            project_id: version.project_id.clone(),
            slug: project.slug.clone(),
            title: project.title.clone(),
            icon_url: project.icon_url.clone(),
            version_id: version.id.clone(),
            version_number: version.version_number.clone(),
            channel: version.channel,
            file_name: version.file.file_name.clone(),
            sha1: version.file.sha1.clone(),
            game_version,
            installed_at: 0,
            extra: BTreeMap::new(),
        }
    }

    pub fn is(&self, kind: PackKind, source: ModSource, project_id: &str) -> bool {
        self.kind == kind && self.source == source && self.project_id == project_id
    }

    /// Whether `key` names this pack: its project id, slug, title or file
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
        "installed-packs file format {0} is newer than this launcher supports ({MANIFEST_SCHEMA})"
    )]
    UnsupportedSchema(u32),
    #[error("unsafe pack file name {0:?}")]
    UnsafeFileName(String),
    #[error("{0} is listed twice")]
    Duplicate(String),
}

/// What the launcher installed into the pack folders of one game
/// directory.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PackManifest {
    #[serde(default = "default_schema")]
    pub schema: u32,
    #[serde(default)]
    pub packs: Vec<InstalledPack>,
    #[serde(flatten)]
    pub extra: BTreeMap<String, serde_json::Value>,
}

impl Default for PackManifest {
    fn default() -> Self {
        Self {
            schema: MANIFEST_SCHEMA,
            packs: Vec::new(),
            extra: BTreeMap::new(),
        }
    }
}

impl PackManifest {
    /// Reject files written by a newer launcher, unsafe file names and
    /// duplicate entries. A manifest read from disk is checked before any
    /// file it names is touched.
    pub fn validate(&self) -> Result<(), ManifestError> {
        if self.schema > MANIFEST_SCHEMA {
            return Err(ManifestError::UnsupportedSchema(self.schema));
        }
        for (i, p) in self.packs.iter().enumerate() {
            if !is_safe_pack_name(&p.file_name) {
                return Err(ManifestError::UnsafeFileName(p.file_name.clone()));
            }
            for other in &self.packs[..i] {
                if other.is(p.kind, p.source, &p.project_id) {
                    return Err(ManifestError::Duplicate(format!(
                        "{} {} project {}",
                        p.kind, p.source, p.project_id
                    )));
                }
                if other.kind == p.kind && other.file_name.eq_ignore_ascii_case(&p.file_name) {
                    return Err(ManifestError::Duplicate(format!(
                        "{}/{}",
                        p.kind.folder(),
                        p.file_name
                    )));
                }
            }
        }
        Ok(())
    }

    /// The packs of one kind, in the order they were recorded.
    pub fn of_kind(&self, kind: PackKind) -> impl Iterator<Item = &InstalledPack> {
        self.packs.iter().filter(move |p| p.kind == kind)
    }

    pub fn get(
        &self,
        kind: PackKind,
        source: ModSource,
        project_id: &str,
    ) -> Option<&InstalledPack> {
        self.packs.iter().find(|p| p.is(kind, source, project_id))
    }

    /// The recorded pack of `kind` whose file is `file_name`.
    pub fn by_file(&self, kind: PackKind, file_name: &str) -> Option<&InstalledPack> {
        self.of_kind(kind)
            .find(|p| p.file_name.eq_ignore_ascii_case(file_name))
    }

    /// Packs of `kind` named by `key` (see [`InstalledPack::matches`]),
    /// optionally limited to one source.
    pub fn find(
        &self,
        kind: PackKind,
        key: &str,
        source: Option<ModSource>,
    ) -> Vec<&InstalledPack> {
        self.of_kind(kind)
            .filter(|p| source.is_none_or(|s| p.source == s) && p.matches(key))
            .collect()
    }

    /// Insert or replace the entry for the same project.
    pub fn upsert(&mut self, entry: InstalledPack) -> Option<InstalledPack> {
        match self
            .packs
            .iter_mut()
            .find(|p| p.is(entry.kind, entry.source, &entry.project_id))
        {
            Some(slot) => Some(std::mem::replace(slot, entry)),
            None => {
                self.packs.push(entry);
                None
            }
        }
    }

    pub fn remove(
        &mut self,
        kind: PackKind,
        source: ModSource,
        project_id: &str,
    ) -> Option<InstalledPack> {
        let i = self
            .packs
            .iter()
            .position(|p| p.is(kind, source, project_id))?;
        Some(self.packs.remove(i))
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
                file_name: format!("{id}.zip"),
                url: Some(format!("https://cdn/{id}.zip")),
                sha1: None,
                size: None,
            },
            dependencies: vec![],
        }
    }

    fn installed(kind: PackKind, id: &str) -> InstalledPack {
        InstalledPack {
            kind,
            source: ModSource::Modrinth,
            project_id: id.into(),
            slug: Some(id.to_lowercase()),
            title: format!("Pack {id}"),
            version_id: "v".into(),
            version_number: "1".into(),
            channel: Channel::Release,
            file_name: format!("{id}.zip"),
            sha1: None,
            game_version: Some("1.21.1".into()),
            icon_url: None,
            installed_at: 0,
            extra: BTreeMap::new(),
        }
    }

    #[test]
    fn kinds_and_folders() {
        assert_eq!("shaders".parse::<PackKind>().unwrap(), PackKind::Shader);
        assert_eq!(
            "ResourcePack".parse::<PackKind>().unwrap(),
            PackKind::ResourcePack
        );
        assert!("datapack".parse::<PackKind>().is_err());
        assert_eq!(PackKind::Shader.folder(), "shaderpacks");
        assert_eq!(
            PackKind::from_folder("resourcepacks"),
            Some(PackKind::ResourcePack)
        );
        assert_eq!(PackKind::from_folder("mods"), None);
        assert_eq!(
            serde_json::to_string(&PackKind::ResourcePack).unwrap(),
            "\"resourcepack\""
        );
    }

    #[test]
    fn shader_versions_need_an_iris_or_optifine_format() {
        let iris = version(
            "a",
            "1",
            Channel::Release,
            &["1.21.1"],
            &["iris", "optifine"],
        );
        let canvas = version("b", "1", Channel::Release, &["1.21.1"], &["canvas"]);
        let core = version("c", "1", Channel::Release, &["1.21.1"], &["vanilla"]);
        let unknown = version("d", "1", Channel::Release, &["1.21.1"], &[]);
        assert!(PackKind::Shader.accepts(&iris, Some("1.21.1")));
        assert!(!PackKind::Shader.accepts(&canvas, Some("1.21.1")));
        assert!(!PackKind::Shader.accepts(&core, None));
        assert!(PackKind::Shader.accepts(&unknown, None));
        assert!(!PackKind::Shader.accepts(&iris, Some("1.20.1")));
        assert!(!PackKind::ResourcePack.accepts(&iris, None));
    }

    #[test]
    fn picks_newest_fitting_version() {
        let vs = vec![
            version(
                "old",
                "2024-01",
                Channel::Release,
                &["1.21.1"],
                &["minecraft"],
            ),
            version(
                "beta",
                "2024-03",
                Channel::Beta,
                &["1.21.1"],
                &["minecraft"],
            ),
            version(
                "new",
                "2024-02",
                Channel::Release,
                &["1.21", "1.21.1"],
                &["minecraft"],
            ),
            version(
                "next",
                "2024-04",
                Channel::Release,
                &["1.21.4"],
                &["minecraft"],
            ),
        ];
        let k = PackKind::ResourcePack;
        let pick = |g, c| pick_pack_version(&vs, k, g, c).map(|v| v.id.as_str());
        assert_eq!(pick(Some("1.21.1"), Channel::Release), Some("new"));
        assert_eq!(pick(Some("1.21.1"), Channel::Beta), Some("beta"));
        assert_eq!(pick(None, Channel::Release), Some("next"));
        assert_eq!(pick(Some("1.20"), Channel::Alpha), None);
    }

    #[test]
    fn manifest_finds_by_kind() {
        let mut m = PackManifest::default();
        m.upsert(installed(PackKind::ResourcePack, "A"));
        m.upsert(installed(PackKind::Shader, "A"));
        m.upsert(installed(PackKind::Shader, "B"));
        assert!(
            m.validate().is_ok(),
            "same project id under two kinds is fine"
        );
        assert_eq!(m.of_kind(PackKind::Shader).count(), 2);
        assert_eq!(m.find(PackKind::ResourcePack, "pack a", None).len(), 1);
        assert_eq!(m.find(PackKind::ResourcePack, "b", None).len(), 0);
        assert_eq!(
            m.by_file(PackKind::Shader, "b.ZIP")
                .map(|p| p.project_id.as_str()),
            Some("B")
        );
        let mut newer = installed(PackKind::Shader, "B");
        newer.version_id = "w".into();
        assert!(m.upsert(newer).is_some());
        assert_eq!(m.packs.len(), 3);
        assert!(
            m.remove(PackKind::Shader, ModSource::Modrinth, "A")
                .is_some()
        );
        assert!(
            m.get(PackKind::ResourcePack, ModSource::Modrinth, "A")
                .is_some()
        );
    }

    #[test]
    fn manifest_validation() {
        let mut m = PackManifest::default();
        m.packs.push(installed(PackKind::Shader, "A"));
        let mut same_file = installed(PackKind::Shader, "B");
        same_file.file_name = "a.zip".into();
        m.packs.push(same_file);
        assert!(matches!(m.validate(), Err(ManifestError::Duplicate(_))));
        m.packs.pop();
        m.packs[0].file_name = "../a.zip".into();
        assert!(matches!(
            m.validate(),
            Err(ManifestError::UnsafeFileName(_))
        ));
        m.packs[0].file_name = "a.jar".into();
        assert!(matches!(
            m.validate(),
            Err(ManifestError::UnsafeFileName(_))
        ));
        let newer = PackManifest {
            schema: MANIFEST_SCHEMA + 1,
            ..PackManifest::default()
        };
        assert!(matches!(
            newer.validate(),
            Err(ManifestError::UnsupportedSchema(_))
        ));
    }

    #[test]
    fn manifest_keeps_unknown_fields() {
        let json = r#"{"schema":1,"packs":[{"kind":"shader","source":"modrinth","project_id":"P",
            "title":"T","version_id":"v","version_number":"1","channel":"release",
            "file_name":"t.zip","note":"x"}],"future":1}"#;
        let m: PackManifest = serde_json::from_str(json).unwrap();
        assert_eq!(m.packs[0].game_version, None);
        let back = serde_json::to_value(&m).unwrap();
        assert_eq!(back["future"], 1);
        assert_eq!(back["packs"][0]["note"], "x");
    }
}
