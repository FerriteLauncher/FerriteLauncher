//! What is already installed: the loader version a version JSON belongs
//! to, and the installed version id for a loader and Minecraft version.

use std::fs;

use ferrite_meta::{Argument, VersionJson};
use ferrite_paths::Layout;

use crate::LoaderKind;

/// A loader version as its installed version JSON describes it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InstalledLoader {
    pub kind: LoaderKind,
    /// Fabric Loader or NeoForge version.
    pub version: String,
    /// FancyModLoader version (NeoForge only).
    pub fml_version: Option<String>,
    /// The Minecraft version it is for, when the file says.
    pub minecraft: Option<String>,
}

/// The value after `flag` in the plain game arguments.
fn game_arg<'a>(json: &'a VersionJson, flag: &str) -> Option<&'a str> {
    let args = &json.arguments.as_ref()?.game;
    let mut plain = args.iter().filter_map(|a| match a {
        Argument::Plain(s) => Some(s.as_str()),
        Argument::Conditional { .. } => None,
    });
    while let Some(a) = plain.next() {
        if a == flag {
            return plain.next();
        }
    }
    None
}

/// Which loader `json` (a version JSON, merged with its parents or not)
/// runs: Fabric from its `net.fabricmc:fabric-loader` library, NeoForge
/// from its `--fml.*` game arguments. `None` for vanilla versions.
pub fn installed_loader(json: &VersionJson) -> Option<InstalledLoader> {
    if let Some(version) = json.libraries.iter().find_map(|l| {
        let mut parts = l.name.split(':');
        (parts.next()? == "net.fabricmc" && parts.next()? == "fabric-loader")
            .then(|| parts.next())
            .flatten()
    }) {
        return Some(InstalledLoader {
            kind: LoaderKind::Fabric,
            version: version.to_owned(),
            fml_version: None,
            minecraft: json.inherits_from.clone(),
        });
    }
    let version =
        game_arg(json, "--fml.neoForgeVersion").or_else(|| game_arg(json, "--fml.forgeVersion"))?;
    Some(InstalledLoader {
        kind: LoaderKind::NeoForge,
        version: version.to_owned(),
        fml_version: game_arg(json, "--fml.fmlVersion").map(str::to_owned),
        minecraft: game_arg(json, "--fml.mcVersion")
            .map(str::to_owned)
            .or_else(|| json.inherits_from.clone()),
    })
}

fn read_json(layout: &Layout, id: &str) -> Option<VersionJson> {
    let bytes = fs::read(layout.version_json(id)).ok()?;
    VersionJson::from_slice(&bytes).ok()
}

/// The installed version id of `kind` for `minecraft`: the one for
/// `version` when given, otherwise the newest installed one. `None` when
/// none is installed. Nothing is downloaded.
pub fn installed_version_id(
    layout: &Layout,
    kind: LoaderKind,
    minecraft: &str,
    version: Option<&str>,
) -> Option<String> {
    match kind {
        LoaderKind::Fabric => ferrite_fabric::installed_profiles(layout, minecraft)
            .into_iter()
            .find(|p| version.is_none_or(|v| v == p.loader))
            .map(|p| p.id),
        LoaderKind::NeoForge => {
            if let Some(v) = version {
                let id = format!("neoforge-{v}");
                return layout.version_json(&id).is_file().then_some(id);
            }
            let mut found: Vec<(String, String)> = fs::read_dir(layout.versions_dir())
                .ok()?
                .flatten()
                .filter_map(|e| {
                    let id = e.file_name().to_string_lossy().into_owned();
                    let v = id.strip_prefix("neoforge-")?.to_owned();
                    let json = read_json(layout, &id)?;
                    (json.inherits_from.as_deref() == Some(minecraft)).then_some((id, v))
                })
                .collect();
            found.sort_by(|a, b| ferrite_neoforge::compare(&b.1, &a.1));
            found.into_iter().next().map(|(id, _)| id)
        }
    }
}

/// [`installed_loader`] for the installed version `id`.
pub fn read_installed_loader(layout: &Layout, id: &str) -> Option<InstalledLoader> {
    installed_loader(&read_json(layout, id)?)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn json(text: &str) -> VersionJson {
        VersionJson::from_slice(text.as_bytes()).unwrap()
    }

    #[test]
    fn reads_fabric_and_neoforge() {
        let fabric = json(
            r#"{"id":"fabric-loader-0.16.10-1.21.1","inheritsFrom":"1.21.1",
                "libraries":[{"name":"org.ow2.asm:asm:9.7"},
                             {"name":"net.fabricmc:fabric-loader:0.16.10"}]}"#,
        );
        let l = installed_loader(&fabric).unwrap();
        assert_eq!(l.kind, LoaderKind::Fabric);
        assert_eq!(l.version, "0.16.10");
        assert_eq!(l.minecraft.as_deref(), Some("1.21.1"));

        let neo = json(
            r#"{"id":"neoforge-21.1.268","inheritsFrom":"1.21.1",
                "arguments":{"game":["--fml.neoForgeVersion","21.1.268",
                    "--fml.fmlVersion","4.0.42","--fml.mcVersion","1.21.1",
                    {"rules":[],"value":"x"}]}}"#,
        );
        let l = installed_loader(&neo).unwrap();
        assert_eq!(l.kind, LoaderKind::NeoForge);
        assert_eq!(l.version, "21.1.268");
        assert_eq!(l.fml_version.as_deref(), Some("4.0.42"));
        assert_eq!(l.minecraft.as_deref(), Some("1.21.1"));

        assert_eq!(installed_loader(&json(r#"{"id":"1.21.1"}"#)), None);
    }

    #[test]
    fn finds_installed_ids() {
        let dir = tempfile::tempdir().unwrap();
        let layout = Layout::new(dir.path());
        let put = |id: &str, body: &str| {
            let path = layout.version_json(id);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, body).unwrap();
        };
        put(
            "neoforge-21.1.9",
            r#"{"id":"neoforge-21.1.9","inheritsFrom":"1.21.1"}"#,
        );
        put(
            "neoforge-21.1.77",
            r#"{"id":"neoforge-21.1.77","inheritsFrom":"1.21.1"}"#,
        );
        put(
            "neoforge-21.4.1",
            r#"{"id":"neoforge-21.4.1","inheritsFrom":"1.21.4"}"#,
        );
        put(
            "fabric-loader-0.16.10-1.21.1",
            r#"{"id":"fabric-loader-0.16.10-1.21.1","inheritsFrom":"1.21.1"}"#,
        );
        let id = |kind, mc, v| installed_version_id(&layout, kind, mc, v);
        assert_eq!(
            id(LoaderKind::NeoForge, "1.21.1", None).as_deref(),
            Some("neoforge-21.1.77")
        );
        assert_eq!(
            id(LoaderKind::NeoForge, "1.21.1", Some("21.1.9")).as_deref(),
            Some("neoforge-21.1.9")
        );
        assert_eq!(id(LoaderKind::NeoForge, "1.21.1", Some("21.1.1")), None);
        assert_eq!(
            id(LoaderKind::Fabric, "1.21.1", None).as_deref(),
            Some("fabric-loader-0.16.10-1.21.1")
        );
        assert_eq!(id(LoaderKind::Fabric, "1.21.1", Some("0.15.0")), None);
        assert_eq!(id(LoaderKind::Fabric, "1.20.1", None), None);
    }
}
