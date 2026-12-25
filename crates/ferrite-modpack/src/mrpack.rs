//! The index of a Modrinth modpack (`modrinth.index.json` inside a
//! `.mrpack` zip), as described in
//! <https://support.modrinth.com/en/articles/8802351-modrinth-modpack-format-mrpack>.
//!
//! [`parse`] turns the index into a [`PackInfo`] and the [`PackFile`]s to
//! download. Files go to `path` inside the game directory; then the zip's
//! [`OVERRIDES`] folder and, on top of it, [`CLIENT_OVERRIDES`] are copied
//! there too; for a server [`SERVER_OVERRIDES`] in its place. Files marked
//! as unsupported on the client are kept in the list with
//! [`Side::Unsupported`], so the caller can say what it left out.
//!
//! This module does no I/O.

use std::collections::{BTreeMap, HashSet};

use crate::{
    FileOrigin, PackError, PackFile, PackFormat, PackInfo, PackLoader, PackPath, Side,
    check_minecraft,
};
use serde::Deserialize;

/// Name of the index inside the zip.
pub const INDEX_FILE: &str = "modrinth.index.json";
/// Folder in the zip copied into the game directory.
pub const OVERRIDES: &str = "overrides";
/// Folder in the zip copied into the game directory after [`OVERRIDES`],
/// replacing files of the same name.
pub const CLIENT_OVERRIDES: &str = "client-overrides";
/// The same for servers.
pub const SERVER_OVERRIDES: &str = "server-overrides";

/// A parsed index.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Mrpack {
    pub info: PackInfo,
    pub files: Vec<PackFile>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct RawIndex {
    format_version: u32,
    game: String,
    #[serde(default)]
    version_id: Option<String>,
    name: String,
    #[serde(default)]
    summary: Option<String>,
    #[serde(default)]
    files: Vec<RawFile>,
    #[serde(default)]
    dependencies: BTreeMap<String, String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct RawFile {
    path: String,
    #[serde(default)]
    hashes: BTreeMap<String, String>,
    #[serde(default)]
    env: Option<RawEnv>,
    #[serde(default)]
    downloads: Vec<String>,
    #[serde(default)]
    file_size: Option<u64>,
}

#[derive(Deserialize)]
struct RawEnv {
    #[serde(default)]
    client: Option<String>,
    #[serde(default)]
    server: Option<String>,
}

fn invalid(message: impl Into<String>) -> PackError {
    PackError::Invalid(message.into())
}

fn hash(hashes: &BTreeMap<String, String>, algo: &str, len: usize) -> Option<String> {
    hashes
        .get(algo)
        .filter(|h| h.len() == len && h.bytes().all(|b| b.is_ascii_hexdigit()))
        .map(|h| h.to_ascii_lowercase())
}

/// Parse `modrinth.index.json`.
pub fn parse(bytes: &[u8]) -> Result<Mrpack, PackError> {
    let raw: RawIndex = serde_json::from_slice(bytes).map_err(|e| {
        invalid(format!(
            "{INDEX_FILE} is not a valid Modrinth pack index: {e}"
        ))
    })?;
    if raw.format_version != 1 {
        return Err(invalid(format!(
            "{INDEX_FILE} has format version {}; only version 1 is supported",
            raw.format_version
        )));
    }
    if raw.game != "minecraft" {
        return Err(invalid(format!(
            "the pack is for the game {:?}, not Minecraft",
            raw.game
        )));
    }
    let name = raw.name.trim();
    if name.is_empty() {
        return Err(invalid("the pack has no name"));
    }

    let mut minecraft = None;
    let mut loaders = Vec::new();
    for (key, version) in raw.dependencies {
        let version = version.trim().to_owned();
        match key.as_str() {
            "minecraft" => minecraft = Some(version),
            "fabric-loader" => loaders.push(PackLoader::Fabric(version)),
            "neoforge" => loaders.push(PackLoader::NeoForge(version)),
            "quilt-loader" => loaders.push(PackLoader::Quilt(version)),
            "forge" => loaders.push(PackLoader::Forge(version)),
            other => {
                return Err(invalid(format!(
                    "the pack depends on {other:?}, which this launcher does not know"
                )));
            }
        }
    }
    let minecraft = minecraft.ok_or(PackError::NoMinecraft)?;
    check_minecraft(&minecraft)?;
    if loaders.len() > 1 {
        return Err(PackError::SeveralLoaders(
            loaders.iter().map(|l| l.to_string()).collect(),
        ));
    }

    let mut seen = HashSet::new();
    let mut files = Vec::with_capacity(raw.files.len());
    for f in raw.files {
        let path = PackPath::parse(&f.path)?;
        if !seen.insert(path.key()) {
            return Err(invalid(format!("the pack lists {path} twice")));
        }
        // Packs in the wild also write "unknown" (and other values); a
        // file is only left out when it is clearly not for the client.
        let side = |env: Option<&str>| match env {
            Some("optional") => Side::Optional,
            Some("unsupported") => Side::Unsupported,
            _ => Side::Required,
        };
        let (client, server) = f.env.map_or((None, None), |e| (e.client, e.server));
        let (side, server) = (side(client.as_deref()), side(server.as_deref()));
        let sha1 = hash(&f.hashes, "sha1", 40);
        let sha512 = hash(&f.hashes, "sha512", 128);
        if side != Side::Unsupported {
            if sha1.is_none() || sha512.is_none() {
                return Err(invalid(format!(
                    "{path} has no valid sha1 and sha512 hashes, which the format requires"
                )));
            }
            if f.downloads.is_empty() {
                return Err(invalid(format!("{path} has no download URL")));
            }
        }
        files.push(PackFile {
            path,
            downloads: f.downloads,
            sha1,
            sha512,
            size: f.file_size,
            side,
            server,
            origin: FileOrigin::Modrinth,
            title: None,
            page_url: None,
        });
    }

    Ok(Mrpack {
        info: PackInfo {
            format: PackFormat::Modrinth,
            name: name.to_owned(),
            version: raw.version_id.filter(|v| !v.trim().is_empty()),
            summary: raw.summary.filter(|s| !s.trim().is_empty()),
            author: None,
            minecraft,
            loader: loaders.pop(),
        },
        files,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn index(files: &str, deps: &str) -> String {
        format!(
            r#"{{"formatVersion":1,"game":"minecraft","versionId":"1.2","name":"Test Pack",
                "summary":"A pack","files":[{files}],"dependencies":{{{deps}}}}}"#
        )
    }

    fn file(path: &str, env: &str) -> String {
        format!(
            r#"{{"path":"{path}","hashes":{{"sha1":"{}","sha512":"{}"}},{env}
                "downloads":["https://cdn.modrinth.com/data/x/{path}"],"fileSize":10}}"#,
            "A".repeat(40),
            "b".repeat(128)
        )
    }

    #[test]
    fn reads_a_fabric_pack() {
        let json = index(
            &[
                file("mods/a.jar", ""),
                file(
                    "mods/opt.jar",
                    r#""env":{"client":"optional","server":"optional"},"#,
                ),
                file(
                    "mods/server.jar",
                    r#""env":{"client":"unsupported","server":"required"},"#,
                ),
            ]
            .join(","),
            r#""minecraft":"1.21.1","fabric-loader":"0.16.14""#,
        );
        let pack = parse(json.as_bytes()).unwrap();
        assert_eq!(pack.info.name, "Test Pack");
        assert_eq!(pack.info.title(), "Test Pack 1.2");
        assert_eq!(pack.info.minecraft, "1.21.1");
        assert_eq!(pack.info.loader, Some(PackLoader::Fabric("0.16.14".into())));
        assert_eq!(pack.files.len(), 3);
        assert_eq!(pack.files[0].sha1.as_deref(), Some(&*"a".repeat(40)));
        assert_eq!(pack.files[0].side, Side::Required);
        assert_eq!(pack.files[1].side, Side::Optional);
        assert_eq!(pack.files[2].side, Side::Unsupported);
        assert_eq!(pack.files[0].size, Some(10));
    }

    #[test]
    fn loaders_and_versions() {
        let neo =
            parse(index("", r#""minecraft":"1.21.1","neoforge":"21.1.77""#).as_bytes()).unwrap();
        assert_eq!(
            neo.info.loader,
            Some(PackLoader::NeoForge("21.1.77".into()))
        );
        let vanilla = parse(index("", r#""minecraft":"1.21.1""#).as_bytes()).unwrap();
        assert_eq!(vanilla.info.loader, None);
        let quilt =
            parse(index("", r#""minecraft":"1.21.1","quilt-loader":"0.26.0""#).as_bytes()).unwrap();
        assert!(quilt.info.profile_loader().is_err());
        assert!(matches!(
            parse(index("", r#""fabric-loader":"0.16.14""#).as_bytes()),
            Err(PackError::NoMinecraft)
        ));
        assert!(matches!(
            parse(
                index(
                    "",
                    r#""minecraft":"1.21.1","fabric-loader":"1","neoforge":"2""#
                )
                .as_bytes()
            ),
            Err(PackError::SeveralLoaders(_))
        ));
        assert!(parse(index("", r#""minecraft":"../x""#).as_bytes()).is_err());
    }

    #[test]
    fn rejects_bad_files() {
        let deps = r#""minecraft":"1.21.1""#;
        for files in [
            file("../evil.jar", ""),
            file("/abs.jar", ""),
            [file("mods/a.jar", ""), file("MODS/A.jar", "")].join(","),
            r#"{"path":"mods/a.jar","hashes":{"sha1":"x"},"downloads":["https://cdn.modrinth.com/a"]}"#
                .into(),
            format!(
                r#"{{"path":"mods/a.jar","hashes":{{"sha1":"{}","sha512":"{}"}},"downloads":[]}}"#,
                "a".repeat(40),
                "a".repeat(128)
            ),
        ] {
            assert!(parse(index(&files, deps).as_bytes()).is_err(), "{files}");
        }
        assert!(parse(b"{}").is_err());
        assert!(
            parse(
                br#"{"formatVersion":2,"game":"minecraft","name":"x","dependencies":{"minecraft":"1"}}"#
            )
            .is_err()
        );
        assert!(
            parse(
                br#"{"formatVersion":1,"game":"other","name":"x","dependencies":{"minecraft":"1"}}"#
            )
            .is_err()
        );
    }

    #[test]
    fn unknown_environments_count_as_required() {
        let f = file(
            "mods/a.jar",
            r#""env":{"client":"unknown","server":"unknown"},"#,
        );
        let pack = parse(index(&f, r#""minecraft":"1.21.1""#).as_bytes()).unwrap();
        assert_eq!(pack.files[0].side, Side::Required);
    }

    #[test]
    fn server_only_files_need_no_hashes() {
        let f = r#"{"path":"mods/s.jar","env":{"client":"unsupported","server":"required"},"downloads":[]}"#;
        let pack = parse(index(f, r#""minecraft":"1.21.1""#).as_bytes()).unwrap();
        assert_eq!(pack.files[0].side, Side::Unsupported);
    }
}
