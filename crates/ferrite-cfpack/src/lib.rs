//! The manifest of a CurseForge modpack (`manifest.json` inside the
//! pack's zip).
//!
//! Unlike a Modrinth pack, the manifest names no URLs: it lists CurseForge
//! project and file ids ([`FileRef`]), which have to be looked up through
//! the CurseForge API to learn their file names, folders and download
//! URLs. Then the zip's overrides folder ([`CfPack::overrides`], usually
//! `overrides`) is copied into the game directory.
//!
//! This crate does no I/O.

use std::collections::HashSet;

use ferrite_modpack::{PackError, PackFormat, PackInfo, PackLoader, check_minecraft};
use serde::Deserialize;

/// Name of the manifest inside the zip.
pub const MANIFEST_FILE: &str = "manifest.json";
/// Overrides folder when the manifest does not name one.
pub const DEFAULT_OVERRIDES: &str = "overrides";

/// One CurseForge file the pack installs.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct FileRef {
    pub project_id: u64,
    pub file_id: u64,
    /// `false` for files the pack's author switched off; the CurseForge
    /// app does not install them.
    pub required: bool,
}

/// A parsed manifest.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CfPack {
    pub info: PackInfo,
    pub files: Vec<FileRef>,
    /// Folder in the zip copied into the game directory.
    pub overrides: String,
    /// Memory the author recommends, in MiB, when the manifest says.
    pub recommended_ram_mb: Option<u32>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct RawManifest {
    #[serde(default)]
    manifest_type: Option<String>,
    #[serde(default)]
    manifest_version: Option<u32>,
    minecraft: RawMinecraft,
    #[serde(default)]
    name: String,
    #[serde(default)]
    version: Option<String>,
    #[serde(default)]
    author: Option<String>,
    #[serde(default)]
    files: Vec<RawFile>,
    #[serde(default)]
    overrides: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct RawMinecraft {
    #[serde(default)]
    version: String,
    #[serde(default)]
    mod_loaders: Vec<RawLoader>,
    #[serde(default)]
    recommended_ram: Option<u32>,
}

#[derive(Deserialize)]
struct RawLoader {
    id: String,
    #[serde(default)]
    primary: bool,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct RawFile {
    #[serde(rename = "projectID")]
    project_id: u64,
    #[serde(rename = "fileID")]
    file_id: u64,
    #[serde(default = "yes")]
    required: bool,
}

fn yes() -> bool {
    true
}

fn invalid(message: impl Into<String>) -> PackError {
    PackError::Invalid(message.into())
}

/// A loader id such as `neoforge-21.1.77` or `fabric-0.16.14`. Some packs
/// put the Minecraft version in between (`forge-1.20.1-47.2.0`).
pub fn parse_loader(id: &str, minecraft: &str) -> Result<PackLoader, PackError> {
    let (kind, version) = id
        .split_once('-')
        .ok_or_else(|| invalid(format!("unknown mod loader {id:?}")))?;
    let version = version
        .strip_prefix(minecraft)
        .and_then(|v| v.strip_prefix('-'))
        .unwrap_or(version)
        .to_owned();
    if version.is_empty() {
        return Err(invalid(format!("mod loader {id:?} has no version")));
    }
    Ok(match kind.to_ascii_lowercase().as_str() {
        "fabric" => PackLoader::Fabric(version),
        "neoforge" => PackLoader::NeoForge(version),
        "forge" => PackLoader::Forge(version),
        "quilt" => PackLoader::Quilt(version),
        _ => return Err(invalid(format!("unknown mod loader {id:?}"))),
    })
}

/// Parse `manifest.json`.
pub fn parse(bytes: &[u8]) -> Result<CfPack, PackError> {
    let raw: RawManifest = serde_json::from_slice(bytes).map_err(|e| {
        invalid(format!(
            "{MANIFEST_FILE} is not a valid CurseForge modpack manifest: {e}"
        ))
    })?;
    if raw
        .manifest_type
        .as_deref()
        .is_some_and(|t| t != "minecraftModpack")
    {
        return Err(invalid(format!(
            "{MANIFEST_FILE} is a {:?}, not a Minecraft modpack",
            raw.manifest_type.unwrap_or_default()
        )));
    }
    if raw.manifest_version.is_some_and(|v| v != 1) {
        return Err(invalid(format!(
            "{MANIFEST_FILE} has manifest version {}; only version 1 is supported",
            raw.manifest_version.unwrap_or_default()
        )));
    }
    let minecraft = raw.minecraft.version.trim().to_owned();
    if minecraft.is_empty() {
        return Err(PackError::NoMinecraft);
    }
    check_minecraft(&minecraft)?;

    let loaders = &raw.minecraft.mod_loaders;
    let chosen: Vec<&RawLoader> = match loaders.iter().filter(|l| l.primary).count() {
        0 => loaders.iter().collect(),
        _ => loaders.iter().filter(|l| l.primary).collect(),
    };
    if chosen.len() > 1 {
        return Err(PackError::SeveralLoaders(
            chosen.iter().map(|l| l.id.clone()).collect(),
        ));
    }
    let loader = chosen
        .first()
        .map(|l| parse_loader(&l.id, &minecraft))
        .transpose()?;

    let name = raw.name.trim();
    if name.is_empty() {
        return Err(invalid("the pack has no name"));
    }

    let overrides = raw
        .overrides
        .map(|o| o.trim_matches('/').to_owned())
        .filter(|o| !o.is_empty())
        .unwrap_or_else(|| DEFAULT_OVERRIDES.to_owned());
    if overrides == "."
        || overrides == ".."
        || overrides.contains(['/', '\\', ':'])
        || overrides.chars().any(char::is_control)
    {
        return Err(invalid(format!(
            "the overrides folder {overrides:?} is not a plain folder name"
        )));
    }

    let mut seen = HashSet::new();
    let mut files = Vec::with_capacity(raw.files.len());
    for f in raw.files {
        if !seen.insert(f.file_id) {
            continue;
        }
        files.push(FileRef {
            project_id: f.project_id,
            file_id: f.file_id,
            required: f.required,
        });
    }

    Ok(CfPack {
        info: PackInfo {
            format: PackFormat::CurseForge,
            name: name.to_owned(),
            version: raw.version.filter(|v| !v.trim().is_empty()),
            summary: None,
            author: raw.author.filter(|a| !a.trim().is_empty()),
            minecraft,
            loader,
        },
        files,
        overrides,
        recommended_ram_mb: raw.minecraft.recommended_ram.filter(|r| *r > 0),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const MANIFEST: &str = r#"{
        "minecraft": {"version": "1.21.1",
            "modLoaders": [{"id": "neoforge-21.1.77", "primary": true}],
            "recommendedRam": 6144},
        "manifestType": "minecraftModpack", "manifestVersion": 1,
        "name": "All The Things", "version": "1.0.3", "author": "someone",
        "files": [{"projectID": 238222, "fileID": 5101366, "required": true},
                  {"projectID": 1, "fileID": 2, "required": false},
                  {"projectID": 238222, "fileID": 5101366, "required": true}],
        "overrides": "overrides"}"#;

    #[test]
    fn reads_a_manifest() {
        let pack = parse(MANIFEST.as_bytes()).unwrap();
        assert_eq!(pack.info.name, "All The Things");
        assert_eq!(pack.info.version.as_deref(), Some("1.0.3"));
        assert_eq!(pack.info.author.as_deref(), Some("someone"));
        assert_eq!(pack.info.minecraft, "1.21.1");
        assert_eq!(
            pack.info.loader,
            Some(PackLoader::NeoForge("21.1.77".into()))
        );
        assert_eq!(pack.files.len(), 2, "duplicates are dropped");
        assert!(pack.files[0].required);
        assert!(!pack.files[1].required);
        assert_eq!(pack.overrides, "overrides");
        assert_eq!(pack.recommended_ram_mb, Some(6144));
        assert_eq!(pack.info.format, PackFormat::CurseForge);
    }

    #[test]
    fn loader_ids() {
        assert_eq!(
            parse_loader("fabric-0.16.14", "1.21.1").unwrap(),
            PackLoader::Fabric("0.16.14".into())
        );
        assert_eq!(
            parse_loader("forge-1.20.1-47.2.0", "1.20.1").unwrap(),
            PackLoader::Forge("47.2.0".into())
        );
        assert_eq!(
            parse_loader("neoforge-47.1.106", "1.20.1").unwrap(),
            PackLoader::NeoForge("47.1.106".into())
        );
        assert!(parse_loader("liteloader-1", "1.12").is_err());
        assert!(parse_loader("fabric", "1.21").is_err());
        assert!(parse_loader("fabric-", "1.21").is_err());
    }

    #[test]
    fn several_loaders() {
        let two = MANIFEST.replace(
            r#"[{"id": "neoforge-21.1.77", "primary": true}]"#,
            r#"[{"id": "neoforge-21.1.77"}, {"id": "fabric-0.16.14"}]"#,
        );
        assert!(matches!(
            parse(two.as_bytes()),
            Err(PackError::SeveralLoaders(_))
        ));
        let primary = MANIFEST.replace(
            r#"[{"id": "neoforge-21.1.77", "primary": true}]"#,
            r#"[{"id": "neoforge-21.1.77"}, {"id": "fabric-0.16.14", "primary": true}]"#,
        );
        assert_eq!(
            parse(primary.as_bytes()).unwrap().info.loader,
            Some(PackLoader::Fabric("0.16.14".into()))
        );
    }

    #[test]
    fn rejects_bad_manifests() {
        for (from, to) in [
            (r#""overrides": "overrides""#, r#""overrides": "../x""#),
            (r#""overrides": "overrides""#, r#""overrides": "a/b""#),
            (r#""version": "1.21.1""#, r#""version": """#),
            (r#""version": "1.21.1""#, r#""version": "1.21/../x""#),
            (r#""minecraftModpack""#, r#""minecraftWorld""#),
            (r#""manifestVersion": 1"#, r#""manifestVersion": 2"#),
            (r#""name": "All The Things""#, r#""name": " ""#),
        ] {
            let m = MANIFEST.replace(from, to);
            assert_ne!(m, MANIFEST);
            assert!(parse(m.as_bytes()).is_err(), "{to}");
        }
        let default = MANIFEST.replace(r#", "overrides": "overrides""#, "");
        assert_eq!(parse(default.as_bytes()).unwrap().overrides, "overrides");
    }
}
