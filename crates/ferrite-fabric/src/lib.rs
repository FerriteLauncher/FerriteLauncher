//! Fabric Loader support.
//!
//! Fabric publishes a ready-made launcher profile for every pair of game
//! version and loader version on its metadata service
//! (`meta.fabricmc.net`). The profile is an ordinary version JSON that
//! `inheritsFrom` the vanilla version and lists Fabric's libraries with
//! their maven repository. Installing Fabric therefore means: pick a loader
//! version, fetch that profile, check it and store it as
//! `versions/<id>/<id>.json`. Everything else (vanilla files, libraries,
//! launch) is handled by the normal install pipeline.
//!
//! Quilt serves the same API shape under `/v3/`, but only Fabric is wired
//! up here.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use ferrite_meta::{MetaError, VersionJson};
use ferrite_net::{Client, NetError};
use ferrite_paths::Layout;
use serde::Deserialize;

/// Default base URL of Fabric's metadata service.
pub const FABRIC_META_URL: &str = "https://meta.fabricmc.net/";

/// Prefix of the version ids of Fabric profiles
/// (`fabric-loader-<loader>-<game>`).
pub const PROFILE_ID_PREFIX: &str = "fabric-loader-";

#[derive(Debug, thiserror::Error)]
pub enum FabricError {
    #[error(transparent)]
    Net(#[from] NetError),
    #[error(transparent)]
    Meta(#[from] MetaError),
    #[error("Fabric has no loader for Minecraft {0}")]
    NoLoader(String),
    #[error("Fabric loader {loader} is not available for Minecraft {game}")]
    UnknownLoader { game: String, loader: String },
    #[error("Fabric profile is invalid: {0}")]
    InvalidProfile(String),
    #[error("I/O error on {path}")]
    Io {
        path: PathBuf,
        #[source]
        source: io::Error,
    },
}

/// A Fabric Loader release.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct LoaderVersion {
    pub version: String,
    #[serde(default)]
    pub maven: String,
    #[serde(default)]
    pub build: u32,
    /// Fabric marks pre-releases as not stable.
    #[serde(default)]
    pub stable: bool,
}

/// A game version Fabric supports.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct GameVersion {
    pub version: String,
    #[serde(default)]
    pub stable: bool,
}

#[derive(Deserialize)]
struct LoaderForGame {
    loader: LoaderVersion,
}

/// A Fabric profile stored on disk.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InstalledProfile {
    /// Version id to launch, e.g. `fabric-loader-0.16.9-1.21.1`.
    pub id: String,
    pub game: String,
    pub loader: String,
}

/// Client for Fabric's metadata service.
pub struct FabricMeta {
    client: Client,
    base_url: String,
}

impl FabricMeta {
    pub fn new(client: Client, base_url: impl Into<String>) -> Self {
        Self {
            client,
            base_url: base_url.into(),
        }
    }

    fn url(&self, segments: &[&str]) -> String {
        let mut url = self.base_url.trim_end_matches('/').to_owned();
        url.push_str("/v2/versions");
        for s in segments {
            url.push('/');
            url.push_str(&encode_segment(s));
        }
        url
    }

    /// Game versions Fabric supports, newest first.
    pub fn game_versions(&self) -> Result<Vec<GameVersion>, FabricError> {
        Ok(self.client.get_json(&self.url(&["game"]))?)
    }

    /// All loader versions, newest first.
    pub fn loader_versions(&self) -> Result<Vec<LoaderVersion>, FabricError> {
        Ok(self.client.get_json(&self.url(&["loader"]))?)
    }

    /// Loader versions usable with `game`, newest first.
    pub fn loaders_for(&self, game: &str) -> Result<Vec<LoaderVersion>, FabricError> {
        let entries: Vec<LoaderForGame> = self.client.get_json(&self.url(&["loader", game]))?;
        Ok(entries.into_iter().map(|e| e.loader).collect())
    }

    /// The loader to use for `game`: `requested` if given and available,
    /// otherwise the newest stable one (or the newest one if none is
    /// marked stable).
    pub fn pick_loader(&self, game: &str, requested: Option<&str>) -> Result<String, FabricError> {
        let loaders = self.loaders_for(game)?;
        pick(&loaders, game, requested)
    }

    /// Fetch and check the launcher profile for `game` and `loader`.
    pub fn profile(&self, game: &str, loader: &str) -> Result<(VersionJson, Vec<u8>), FabricError> {
        let url = self.url(&["loader", game, loader, "profile", "json"]);
        let bytes = self.client.get_bytes(&url)?;
        let json = VersionJson::from_slice(&bytes)?;
        check_profile(&json, game)?;
        Ok((json, bytes))
    }

    /// Fetch Fabric's profile for a dedicated server of `game` with
    /// `loader`: the libraries and main class the server starts with.
    pub fn server_profile(&self, game: &str, loader: &str) -> Result<VersionJson, FabricError> {
        let url = self.url(&["loader", game, loader, "server", "json"]);
        let json = VersionJson::from_slice(&self.client.get_bytes(&url)?)?;
        if json.inherits_from.as_deref() != Some(game) || json.main_class.is_none() {
            return Err(FabricError::InvalidProfile(format!(
                "server profile {} does not fit Minecraft {game}",
                json.id
            )));
        }
        Ok(json)
    }

    /// Fetch the profile and store it in `layout`. With `loader` unset the
    /// newest stable loader for `game` is used.
    pub fn install(
        &self,
        layout: &Layout,
        game: &str,
        loader: Option<&str>,
    ) -> Result<InstalledProfile, FabricError> {
        let loader = self.pick_loader(game, loader)?;
        let (json, bytes) = self.profile(game, &loader)?;
        let path = layout.version_json(&json.id);
        write_file(&path, &bytes)?;
        Ok(InstalledProfile {
            id: json.id,
            game: game.to_owned(),
            loader,
        })
    }
}

fn pick(
    loaders: &[LoaderVersion],
    game: &str,
    requested: Option<&str>,
) -> Result<String, FabricError> {
    match requested {
        Some(r) => loaders
            .iter()
            .find(|l| l.version == r)
            .map(|l| l.version.clone())
            .ok_or_else(|| FabricError::UnknownLoader {
                game: game.to_owned(),
                loader: r.to_owned(),
            }),
        None => loaders
            .iter()
            .find(|l| l.stable)
            .or(loaders.first())
            .map(|l| l.version.clone())
            .ok_or_else(|| FabricError::NoLoader(game.to_owned())),
    }
}

fn check_profile(json: &VersionJson, game: &str) -> Result<(), FabricError> {
    if !ferrite_paths::is_valid_version_id(&json.id) {
        return Err(FabricError::InvalidProfile(format!(
            "unusable version id {:?}",
            json.id
        )));
    }
    if json.inherits_from.as_deref() != Some(game) {
        return Err(FabricError::InvalidProfile(format!(
            "{} inherits from {:?}, expected {game:?}",
            json.id, json.inherits_from
        )));
    }
    if json.main_class.is_none() {
        return Err(FabricError::InvalidProfile(format!(
            "{} has no main class",
            json.id
        )));
    }
    Ok(())
}

/// Fabric profiles already on disk for `game` (any loader version),
/// newest loader first by version order. Used when the metadata service
/// cannot be reached.
pub fn installed_profiles(layout: &Layout, game: &str) -> Vec<InstalledProfile> {
    let suffix = format!("-{game}");
    let mut found = Vec::new();
    let Ok(entries) = fs::read_dir(layout.versions_dir()) else {
        return found;
    };
    for entry in entries.flatten() {
        let id = entry.file_name().to_string_lossy().into_owned();
        let Some(loader) = id
            .strip_prefix(PROFILE_ID_PREFIX)
            .and_then(|rest| rest.strip_suffix(&suffix))
        else {
            continue;
        };
        if layout.version_json(&id).is_file() {
            found.push(InstalledProfile {
                loader: loader.to_owned(),
                game: game.to_owned(),
                id,
            });
        }
    }
    found.sort_by(|a, b| compare_versions(&b.loader, &a.loader));
    found
}

/// Compare dotted version strings numerically where possible.
fn compare_versions(a: &str, b: &str) -> std::cmp::Ordering {
    let parts = |s: &str| -> Vec<(u64, String)> {
        s.split(['.', '+', '-'])
            .map(|p| (p.parse().unwrap_or(0), p.to_owned()))
            .collect()
    };
    parts(a).cmp(&parts(b))
}

/// Percent-encode one URL path segment.
fn encode_segment(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for b in s.bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'.' | b'_' | b'~' | b'+') {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

fn write_file(path: &Path, bytes: &[u8]) -> Result<(), FabricError> {
    let io_err = |source| FabricError::Io {
        path: path.to_path_buf(),
        source,
    };
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).map_err(io_err)?;
    }
    let tmp = path.with_extension("json.ferrite-part");
    fs::write(&tmp, bytes).map_err(io_err)?;
    fs::rename(&tmp, path).map_err(io_err)
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use ferrite_net::memory::MemoryTransport;

    use super::*;

    const LOADERS_1211: &str = r#"[
        {"loader":{"separator":".","build":10,"maven":"net.fabricmc:fabric-loader:0.17.0-beta.1","version":"0.17.0-beta.1","stable":false},
         "intermediary":{"maven":"net.fabricmc:intermediary:1.21.1","version":"1.21.1","stable":true},"launcherMeta":{}},
        {"loader":{"separator":".","build":9,"maven":"net.fabricmc:fabric-loader:0.16.9","version":"0.16.9","stable":true},
         "intermediary":{"maven":"net.fabricmc:intermediary:1.21.1","version":"1.21.1","stable":true},"launcherMeta":{}}
    ]"#;

    const PROFILE: &str = r#"{
        "id":"fabric-loader-0.16.9-1.21.1","inheritsFrom":"1.21.1","releaseTime":"2024-11-21T12:00:00+0000",
        "time":"2024-11-21T12:00:00+0000","type":"release","mainClass":"net.fabricmc.loader.impl.launch.knot.KnotClient",
        "arguments":{"game":[],"jvm":["-DFabricMcEmu= net.minecraft.client.main.Main "]},
        "libraries":[
          {"name":"org.ow2.asm:asm:9.7.1","url":"https://maven.fabricmc.net/","sha1":"f0ed132a49244b042cd0e15702ab9f2ce3cc8436","size":126093},
          {"name":"net.fabricmc:intermediary:1.21.1","url":"https://maven.fabricmc.net/"},
          {"name":"net.fabricmc:fabric-loader:0.16.9","url":"https://maven.fabricmc.net/"}
        ]}"#;

    fn meta() -> (Arc<MemoryTransport>, FabricMeta) {
        let t = Arc::new(MemoryTransport::new());
        let m = FabricMeta::new(Client::new(t.clone()), "http://fabric/");
        (t, m)
    }

    #[test]
    fn picks_newest_stable_loader() {
        let (t, m) = meta();
        t.route("http://fabric/v2/versions/loader/1.21.1", 200, LOADERS_1211);
        assert_eq!(m.pick_loader("1.21.1", None).unwrap(), "0.16.9");
        assert_eq!(
            m.pick_loader("1.21.1", Some("0.17.0-beta.1")).unwrap(),
            "0.17.0-beta.1"
        );
        assert!(matches!(
            m.pick_loader("1.21.1", Some("0.1.0")),
            Err(FabricError::UnknownLoader { .. })
        ));
        t.route("http://fabric/v2/versions/loader/9.9", 200, "[]");
        assert!(matches!(
            m.pick_loader("9.9", None),
            Err(FabricError::NoLoader(_))
        ));
    }

    #[test]
    fn fetches_the_server_profile() {
        let (t, m) = meta();
        let server = PROFILE.replace("KnotClient", "KnotServer");
        t.route(
            "http://fabric/v2/versions/loader/1.21.1/0.16.9/server/json",
            200,
            server.as_str(),
        );
        let json = m.server_profile("1.21.1", "0.16.9").unwrap();
        assert_eq!(
            json.main_class.as_deref(),
            Some("net.fabricmc.loader.impl.launch.knot.KnotServer")
        );
        assert_eq!(json.libraries.len(), 3);
        assert!(m.server_profile("1.20.1", "0.16.9").is_err());
    }

    #[test]
    fn installs_profile() {
        let (t, m) = meta();
        t.route("http://fabric/v2/versions/loader/1.21.1", 200, LOADERS_1211);
        t.route(
            "http://fabric/v2/versions/loader/1.21.1/0.16.9/profile/json",
            200,
            PROFILE,
        );
        let dir = tempfile::tempdir().unwrap();
        let layout = Layout::new(dir.path());
        let p = m.install(&layout, "1.21.1", None).unwrap();
        assert_eq!(p.id, "fabric-loader-0.16.9-1.21.1");
        let stored =
            VersionJson::from_slice(&fs::read(layout.version_json(&p.id)).unwrap()).unwrap();
        assert_eq!(stored.inherits_from.as_deref(), Some("1.21.1"));
        assert_eq!(stored.libraries.len(), 3);
        assert_eq!(installed_profiles(&layout, "1.21.1"), vec![p]);
        assert!(installed_profiles(&layout, "1.20.1").is_empty());
    }

    #[test]
    fn rejects_bad_profiles() {
        let (t, m) = meta();
        let url = "http://fabric/v2/versions/loader/1.21.1/0.16.9/profile/json";
        t.route(
            url,
            200,
            PROFILE.replace("\"inheritsFrom\":\"1.21.1\"", "\"inheritsFrom\":\"1.20\""),
        );
        assert!(matches!(
            m.profile("1.21.1", "0.16.9"),
            Err(FabricError::InvalidProfile(_))
        ));
        t.route(
            url,
            200,
            PROFILE.replace("fabric-loader-0.16.9-1.21.1", "../evil"),
        );
        assert!(matches!(
            m.profile("1.21.1", "0.16.9"),
            Err(FabricError::InvalidProfile(_))
        ));
    }

    #[test]
    fn encodes_path_segments() {
        let (_, m) = meta();
        assert_eq!(
            m.url(&["loader", "1.14 Pre-Release 1"]),
            "http://fabric/v2/versions/loader/1.14%20Pre-Release%201"
        );
    }

    #[test]
    fn version_ordering() {
        use std::cmp::Ordering::*;
        assert_eq!(compare_versions("0.16.10", "0.16.9"), Greater);
        assert_eq!(compare_versions("0.15.11", "0.16.0"), Less);
    }
}
