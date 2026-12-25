//! Modpacks as the launcher sees them, independent of their format.
//!
//! The format modules ([`mrpack`] for Modrinth `.mrpack` files,
//! [`cfpack`] for CurseForge modpack zips) turn a pack's index into
//! these types; the import pipeline ([`import`]) only works
//! with them. The record of an imported pack ([`PackRecord`], kept in the
//! game directory) is defined here too, so a UI can show it without
//! knowing either format.
//!
//! Pack files name paths inside the game directory and URLs to download
//! from. Both come from whoever made the pack, so [`PackPath`] only
//! accepts plain relative paths and [`is_allowed_download`] only accepts
//! the hosts the Modrinth format allows.
//!
//! [`mod_list`] writes and reads packs that only name mods. The types
//! here do no I/O.

mod cfpack;
pub mod import;
pub mod installed;
pub mod mod_list;
mod mrpack;

use ferrite_mods::ModSource;
use std::collections::BTreeMap;
use std::fmt;
use std::path::{Path, PathBuf};

pub use ferrite_profile::{LoaderSetting, ModLoader};
use serde::{Deserialize, Serialize};

/// The format a pack was made in.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum PackFormat {
    /// A Modrinth `.mrpack` file (`modrinth.index.json`).
    Modrinth,
    /// A CurseForge modpack zip (`manifest.json`).
    CurseForge,
}

impl PackFormat {
    /// The site whose packs have this format.
    pub fn source(self) -> ModSource {
        match self {
            PackFormat::Modrinth => ModSource::Modrinth,
            PackFormat::CurseForge => ModSource::CurseForge,
        }
    }

    /// The name in records.
    pub fn key(self) -> &'static str {
        match self {
            PackFormat::Modrinth => "modrinth",
            PackFormat::CurseForge => "curseforge",
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            PackFormat::Modrinth => "Modrinth",
            PackFormat::CurseForge => "CurseForge",
        }
    }
}

impl fmt::Display for PackFormat {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.name())
    }
}

/// Mod loaders that packs name, supported by Ferrite or not.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum PackLoader {
    Fabric(String),
    NeoForge(String),
    Quilt(String),
    Forge(String),
}

impl PackLoader {
    pub fn name(&self) -> &'static str {
        match self {
            PackLoader::Fabric(_) => "Fabric",
            PackLoader::NeoForge(_) => "NeoForge",
            PackLoader::Quilt(_) => "Quilt",
            PackLoader::Forge(_) => "Forge",
        }
    }

    pub fn version(&self) -> &str {
        match self {
            PackLoader::Fabric(v)
            | PackLoader::NeoForge(v)
            | PackLoader::Quilt(v)
            | PackLoader::Forge(v) => v,
        }
    }

    /// The profile's loader setting for this loader, pinned to the pack's
    /// version, or why Ferrite cannot run it.
    pub fn setting(&self, minecraft: &str) -> Result<LoaderSetting, PackError> {
        let kind = match self {
            PackLoader::Fabric(_) => ModLoader::Fabric,
            PackLoader::NeoForge(v) if minecraft == "1.20.1" || v.starts_with("47.") => {
                return Err(PackError::OldNeoForge { version: v.clone() });
            }
            PackLoader::NeoForge(_) => ModLoader::NeoForge,
            PackLoader::Quilt(v) | PackLoader::Forge(v) => {
                return Err(PackError::UnsupportedLoader {
                    loader: self.name(),
                    version: v.clone(),
                });
            }
        };
        Ok(LoaderSetting {
            kind,
            version: Some(self.version().to_owned()),
        })
    }
}

impl fmt::Display for PackLoader {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{} {}", self.name(), self.version())
    }
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum PackError {
    #[error(
        "the pack needs {loader} {version}, which Ferrite cannot run (it runs Fabric and NeoForge)"
    )]
    UnsupportedLoader {
        loader: &'static str,
        version: String,
    },
    #[error(
        "the pack needs NeoForge {version} for Minecraft 1.20.1, which Ferrite cannot run \
         (it runs NeoForge from Minecraft 1.20.2 on)"
    )]
    OldNeoForge { version: String },
    #[error("the pack names more than one mod loader: {}", .0.join(", "))]
    SeveralLoaders(Vec<String>),
    #[error("the pack does not say which Minecraft version it is for")]
    NoMinecraft,
    #[error("the pack names an unusable Minecraft version {0:?}")]
    BadMinecraft(String),
    #[error("the pack's file path {0:?} is not a plain relative path inside the game directory")]
    UnsafePath(String),
    #[error("{0}")]
    Invalid(String),
}

/// What a pack says about itself.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PackInfo {
    pub format: PackFormat,
    pub name: String,
    /// The pack's own version, as its author wrote it.
    pub version: Option<String>,
    pub summary: Option<String>,
    pub author: Option<String>,
    pub minecraft: String,
    /// `None` for a pack without a mod loader (resource packs, shaders).
    pub loader: Option<PackLoader>,
}

impl PackInfo {
    /// The loader setting a profile for this pack needs, or why Ferrite
    /// cannot run the pack.
    pub fn profile_loader(&self) -> Result<Option<LoaderSetting>, PackError> {
        self.loader
            .as_ref()
            .map(|l| l.setting(&self.minecraft))
            .transpose()
    }

    /// `name version`, or the name alone.
    pub fn title(&self) -> String {
        title(&self.name, self.version.as_deref())
    }
}

fn title(name: &str, version: Option<&str>) -> String {
    match version {
        // Many authors write the version into the name.
        Some(v) if !v.is_empty() && !name.contains(v) => format!("{name} {v}"),
        _ => name.to_owned(),
    }
}

/// Check a Minecraft version id from a pack (it becomes a directory name).
pub fn check_minecraft(version: &str) -> Result<(), PackError> {
    let ok = !version.is_empty()
        && version.len() <= 64
        && version != "."
        && version != ".."
        && version
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_' | '+' | ' '));
    if ok {
        Ok(())
    } else {
        Err(PackError::BadMinecraft(version.to_owned()))
    }
}

/// A relative path inside the game directory, with `/` separators.
///
/// Only plain paths are accepted: no absolute paths, no `.` or `..`, no
/// drive letters or other `:`, no backslashes, no characters or names
/// that Windows refuses, nothing in the folder that the launcher keeps for
/// itself ([`NOTES_DIR`](ferrite_paths::NOTES_DIR)). Paths are
/// compared without regard to case, because the game directory may be on
/// a file system that ignores it.
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub struct PackPath(String);

/// Longest accepted path, in bytes.
pub const MAX_PATH_LEN: usize = 512;

impl PackPath {
    pub fn parse(path: &str) -> Result<Self, PackError> {
        const RESERVED: &[&str] = &[
            "con", "prn", "aux", "nul", "com1", "com2", "com3", "com4", "com5", "com6", "com7",
            "com8", "com9", "lpt1", "lpt2", "lpt3", "lpt4", "lpt5", "lpt6", "lpt7", "lpt8", "lpt9",
        ];
        let bad = || PackError::UnsafePath(path.to_owned());
        if path.is_empty() || path.len() > MAX_PATH_LEN || path.starts_with('/') {
            return Err(bad());
        }
        let parts: Vec<&str> = path.split('/').collect();
        for part in &parts {
            if part.is_empty()
                || *part == "."
                || *part == ".."
                || part.ends_with(' ')
                || part.ends_with('.')
                || part.chars().any(|c| {
                    c.is_control() || matches!(c, '\\' | ':' | '*' | '?' | '"' | '<' | '>' | '|')
                })
            {
                return Err(bad());
            }
            let lower = part.to_ascii_lowercase();
            let base = lower.split('.').next().unwrap_or(&lower);
            if RESERVED.contains(&base) {
                return Err(bad());
            }
        }
        let top = parts[0].to_ascii_lowercase();
        // The second is the short name that Windows gives the folder.
        if top.starts_with(ferrite_paths::NOTES_DIR) || top.starts_with("ferrit~") {
            return Err(bad());
        }
        Ok(Self(path.to_owned()))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }

    /// The path under `base`.
    pub fn under(&self, base: &Path) -> PathBuf {
        let mut out = base.to_path_buf();
        out.extend(self.0.split('/'));
        out
    }

    /// The last component.
    pub fn file_name(&self) -> &str {
        self.0.rsplit('/').next().unwrap_or(&self.0)
    }

    /// The directory part, `""` for a file at the top.
    pub fn dir(&self) -> &str {
        self.0.rsplit_once('/').map_or("", |(d, _)| d)
    }

    /// Whether the file sits directly in `dir` (case-insensitive).
    pub fn is_in(&self, dir: &str) -> bool {
        self.dir().eq_ignore_ascii_case(dir)
    }

    /// The same path in lower case, for comparing paths.
    pub fn key(&self) -> String {
        self.0.to_ascii_lowercase()
    }
}

impl fmt::Display for PackPath {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl TryFrom<String> for PackPath {
    type Error = PackError;
    fn try_from(s: String) -> Result<Self, Self::Error> {
        PackPath::parse(&s)
    }
}

impl From<PackPath> for String {
    fn from(p: PackPath) -> Self {
        p.0
    }
}

/// Whether a file is wanted on the client.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Side {
    #[default]
    Required,
    /// The pack works without it; installed unless the user says no.
    Optional,
    /// Only for servers; never installed.
    Unsupported,
}

/// What a pack is installed for. Packs can hold files that only one of the
/// two wants.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
pub enum Runs {
    #[default]
    Client,
    Server,
}

/// Where a pack file comes from, for the record and for messages.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "source", rename_all = "lowercase")]
pub enum FileOrigin {
    /// Listed by URL in a `.mrpack`.
    Modrinth,
    /// A file of a CurseForge project.
    CurseForge { project_id: u64, file_id: u64 },
}

/// A file a pack downloads into the game directory.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PackFile {
    pub path: PackPath,
    /// Download URLs, tried in order. Empty when the source does not allow
    /// downloads outside its own website or app.
    pub downloads: Vec<String>,
    /// Lowercase hex SHA-1.
    pub sha1: Option<String>,
    /// Lowercase hex SHA-512.
    pub sha512: Option<String>,
    pub size: Option<u64>,
    /// Whether the client needs it.
    pub side: Side,
    /// Whether a server needs it.
    pub server: Side,
    pub origin: FileOrigin,
    /// A readable name (the mod's title), when known.
    pub title: Option<String>,
    /// The page to download it from by hand, when downloads are not
    /// allowed.
    pub page_url: Option<String>,
}

/// Hosts the Modrinth pack format allows downloads from
/// (<https://support.modrinth.com/en/articles/8802351-modrinth-modpack-format-mrpack>).
pub const MODRINTH_DOWNLOAD_HOSTS: &[&str] = &[
    "cdn.modrinth.com",
    "github.com",
    "raw.githubusercontent.com",
    "gitlab.com",
];

/// `scheme://host[:port]` of a URL in lower case, or `None` when it is not
/// an `http`/`https` URL or carries user info.
pub fn url_origin(url: &str) -> Option<String> {
    let (scheme, rest) = url.split_once("://")?;
    let scheme = scheme.to_ascii_lowercase();
    if scheme != "http" && scheme != "https" {
        return None;
    }
    let authority = rest.split(['/', '?', '#']).next()?;
    if authority.is_empty()
        || authority.contains('@')
        || authority.contains('\\')
        || authority.chars().any(|c| c.is_control() || c == ' ')
    {
        return None;
    }
    Some(format!("{scheme}://{}", authority.to_ascii_lowercase()))
}

/// Whether a pack may download from `url`: an `https` URL on one of
/// [`MODRINTH_DOWNLOAD_HOSTS`] (port 443 only), or a URL whose origin is
/// one of `extra_origins` (such as the Modrinth mirror the launcher is
/// configured with).
pub fn is_allowed_download(url: &str, extra_origins: &[String]) -> bool {
    let Some(origin) = url_origin(url) else {
        return false;
    };
    if extra_origins
        .iter()
        .any(|o| o.eq_ignore_ascii_case(&origin))
    {
        return true;
    }
    origin
        .strip_prefix("https://")
        .map(|h| h.strip_suffix(":443").unwrap_or(h))
        .is_some_and(|host| MODRINTH_DOWNLOAD_HOSTS.contains(&host))
}

/// Version of the imported-pack record written by Ferrite.
pub const RECORD_SCHEMA: u32 = 1;

fn default_schema() -> u32 {
    RECORD_SCHEMA
}

/// A file the pack lists that could not be downloaded, because its author
/// does not allow downloads outside the source's own website or app. The
/// user downloads it by hand; the launcher then puts it in place.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BlockedFile {
    pub path: PackPath,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    /// Lowercase hex SHA-1, to recognise the file once downloaded.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sha1: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub size: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub page_url: Option<String>,
    pub origin: FileOrigin,
}

impl BlockedFile {
    pub fn from_file(file: &PackFile) -> Self {
        Self {
            path: file.path.clone(),
            title: file.title.clone(),
            sha1: file.sha1.clone(),
            size: file.size,
            page_url: file.page_url.clone(),
            origin: file.origin.clone(),
        }
    }

    /// The file name to look for.
    pub fn file_name(&self) -> &str {
        self.path.file_name()
    }
}

/// A file that a pack brought itself, outside of its list of downloads.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WrittenFile {
    pub path: PackPath,
    /// Lowercase hex SHA-1 it had then, to see whether it was changed.
    pub sha1: String,
}

/// A mod that a pack lists and that was there already, from the user or
/// from another pack.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SharedMod {
    /// See [`ferrite_profile::shared_mod_key`].
    pub key: String,
    pub title: String,
}

/// A pack that was switched off as a whole.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct PackOff {
    /// The mods that stay off when the pack is switched on again, because
    /// they were off by themselves
    /// ([`ferrite_profile::shared_mod_key`]).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub alone: Vec<String>,
}

/// What was imported into a game directory: `.ferrite/modpack.json` there
/// for the pack the directory was made from, an entry of
/// `.ferrite/added_modpacks.json` for one that was added later.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PackRecord {
    #[serde(default = "default_schema")]
    pub schema: u32,
    pub format: PackFormat,
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub version: Option<String>,
    /// Project id at the source, when the pack was fetched from it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub project_id: Option<String>,
    /// Version id (Modrinth) or file id (CurseForge) at the source.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub version_id: Option<String>,
    pub minecraft: String,
    /// `fabric 0.16.14`, `neoforge 21.1.77`, or `None`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub loader: Option<LoaderSetting>,
    /// Unix time (seconds).
    #[serde(default)]
    pub imported_at: u64,
    /// Files the pack listed that were downloaded (not the overrides).
    #[serde(default)]
    pub files: Vec<PackPath>,
    /// Optional files left out on request.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub left_out: Vec<PackPath>,
    /// Files still to be downloaded by hand.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub blocked: Vec<BlockedFile>,
    /// The pack's page at its source.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub page_url: Option<String>,
    /// Address of the pack's picture at its source.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub icon_url: Option<String>,
    /// For the pack a directory was made from only the jars of mods; for a
    /// pack that was added everything it wrote and [`Self::files`] does not
    /// list as a mod.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub written: Vec<WrittenFile>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub shared: Vec<SharedMod>,
    /// `None` while the pack is on.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub off: Option<PackOff>,
    /// Fields written by a newer launcher, kept as they are.
    #[serde(flatten)]
    pub extra: BTreeMap<String, serde_json::Value>,
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum RecordError {
    #[error("imported-pack file format {0} is newer than this launcher supports ({RECORD_SCHEMA})")]
    UnsupportedSchema(u32),
}

impl PackRecord {
    pub fn new(info: &PackInfo, loader: Option<LoaderSetting>) -> Self {
        Self {
            schema: RECORD_SCHEMA,
            format: info.format,
            name: info.name.clone(),
            version: info.version.clone(),
            project_id: None,
            version_id: None,
            minecraft: info.minecraft.clone(),
            loader,
            imported_at: 0,
            files: Vec::new(),
            left_out: Vec::new(),
            blocked: Vec::new(),
            page_url: None,
            icon_url: None,
            written: Vec::new(),
            shared: Vec::new(),
            off: None,
            extra: BTreeMap::new(),
        }
    }

    /// What tells this pack from the others in a directory, and what the
    /// record of a mod names its pack by.
    pub fn key(&self) -> String {
        match &self.project_id {
            Some(id) => format!("{}:{id}", self.format.key()),
            None => format!("file:{}", self.name.to_lowercase()),
        }
    }

    /// `name version`, or the name alone.
    pub fn title(&self) -> String {
        title(&self.name, self.version.as_deref())
    }

    pub fn validate(&self) -> Result<(), RecordError> {
        if self.schema > RECORD_SCHEMA {
            return Err(RecordError::UnsupportedSchema(self.schema));
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn plain_paths_only() {
        for ok in [
            "mods/sodium.jar",
            "config/sodium-options.json",
            "resourcepacks/My Pack.zip",
            "options.txt",
            "mods/sub/x.jar",
            "ferrite.txt",
            "config/.ferrite/x",
        ] {
            assert!(PackPath::parse(ok).is_ok(), "{ok}");
        }
        for bad in [
            "",
            "/etc/passwd",
            "../x",
            "mods/../../x",
            "mods/./x.jar",
            "mods//x.jar",
            "mods/",
            "C:/x",
            "mods\\x.jar",
            "mods/con.txt",
            "mods/x.jar.",
            "mods/x ",
            "a\u{0}b",
            ".ferrite",
            ".ferrite/mods.json",
            ".Ferrite/profile_id",
            "FERRIT~1/mods.json",
        ] {
            assert!(PackPath::parse(bad).is_err(), "{bad:?}");
        }
        assert!(PackPath::parse(&"a/".repeat(300)).is_err());
    }

    #[test]
    fn path_parts() {
        let p = PackPath::parse("mods/Sodium.jar").unwrap();
        assert_eq!(p.file_name(), "Sodium.jar");
        assert_eq!(p.dir(), "mods");
        assert!(p.is_in("MODS"));
        assert!(!PackPath::parse("mods/a/b.jar").unwrap().is_in("mods"));
        assert_eq!(PackPath::parse("options.txt").unwrap().dir(), "");
        let base = Path::new("/game");
        assert_eq!(p.under(base), Path::new("/game/mods/Sodium.jar"));
        let json = serde_json::to_string(&p).unwrap();
        assert_eq!(json, "\"mods/Sodium.jar\"");
        assert!(serde_json::from_str::<PackPath>("\"../x\"").is_err());
    }

    #[test]
    fn loaders() {
        let fabric = PackLoader::Fabric("0.16.14".into());
        assert_eq!(
            fabric.setting("1.21.1").unwrap(),
            LoaderSetting {
                kind: ModLoader::Fabric,
                version: Some("0.16.14".into())
            }
        );
        assert_eq!(
            PackLoader::NeoForge("21.1.77".into())
                .setting("1.21.1")
                .unwrap()
                .kind,
            ModLoader::NeoForge
        );
        assert!(matches!(
            PackLoader::NeoForge("47.1.106".into()).setting("1.20.1"),
            Err(PackError::OldNeoForge { .. })
        ));
        let err = PackLoader::Forge("47.2.0".into())
            .setting("1.20.1")
            .unwrap_err();
        assert_eq!(
            err.to_string(),
            "the pack needs Forge 47.2.0, which Ferrite cannot run (it runs Fabric and NeoForge)"
        );
        assert!(PackLoader::Quilt("0.26".into()).setting("1.21.1").is_err());
    }

    #[test]
    fn download_hosts() {
        let none: Vec<String> = Vec::new();
        assert!(is_allowed_download(
            "https://cdn.modrinth.com/data/AANobbMI/versions/x/sodium.jar",
            &none
        ));
        assert!(is_allowed_download(
            "https://github.com/a/b/releases/download/1/x.jar",
            &none
        ));
        assert!(is_allowed_download("https://CDN.modrinth.com:443/x", &none));
        for bad in [
            "http://cdn.modrinth.com/x.jar",
            "https://cdn.modrinth.com.evil.example/x.jar",
            "https://evil.example/x.jar",
            "https://user@cdn.modrinth.com/x.jar",
            "https://cdn.modrinth.com:8443/x.jar",
            "file:///etc/passwd",
            "ftp://github.com/x",
            "https:///x",
        ] {
            assert!(!is_allowed_download(bad, &none), "{bad}");
        }
        let mirror = vec![url_origin("http://127.0.0.1:8766/modrinth/v2").unwrap()];
        assert_eq!(mirror[0], "http://127.0.0.1:8766");
        assert!(is_allowed_download(
            "http://127.0.0.1:8766/files/a.jar",
            &mirror
        ));
        assert!(!is_allowed_download(
            "http://127.0.0.1:9999/files/a.jar",
            &mirror
        ));
    }

    #[test]
    fn minecraft_ids() {
        assert!(check_minecraft("1.21.1").is_ok());
        assert!(check_minecraft("24w14a").is_ok());
        assert!(check_minecraft("1.21.1/../x").is_err());
        assert!(check_minecraft("").is_err());
    }

    #[test]
    fn record_round_trip_keeps_unknown_fields() {
        let json = r#"{"schema":1,"format":"modrinth","name":"P","minecraft":"1.21.1",
            "files":["mods/a.jar"],"future":true}"#;
        let r: PackRecord = serde_json::from_str(json).unwrap();
        assert!(r.validate().is_ok());
        let back = serde_json::to_value(&r).unwrap();
        assert_eq!(back["future"], true);
        assert_eq!(back["files"][0], "mods/a.jar");
        let bad = r#"{"format":"modrinth","name":"P","minecraft":"1","files":["../a"]}"#;
        assert!(serde_json::from_str::<PackRecord>(bad).is_err());
        let newer = PackRecord {
            schema: RECORD_SCHEMA + 1,
            ..r
        };
        assert!(newer.validate().is_err());
    }
}
