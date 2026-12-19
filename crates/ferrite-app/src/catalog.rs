//! What can be chosen for a profile: Minecraft versions and mod loader
//! versions, for pickers.

use ferrite_install::{ManifestSource, VersionType};
use ferrite_launcher::{Launcher, ModLoader};

use crate::Problem;

/// How a Minecraft version is labelled in pickers.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum VersionKind {
    Release,
    Snapshot,
    /// Old alpha and beta versions, and anything unknown.
    Old,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VersionEntry {
    pub id: String,
    pub kind: VersionKind,
    pub installed: bool,
}

/// The Minecraft versions, newest first.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VersionList {
    pub versions: Vec<VersionEntry>,
    pub latest_release: String,
    pub latest_snapshot: String,
    /// The list came from the cache because the service could not be
    /// reached.
    pub from_cache: bool,
}

impl VersionList {
    /// Releases only, or everything with `all`.
    pub fn filtered(&self, all: bool) -> impl Iterator<Item = &VersionEntry> {
        self.versions
            .iter()
            .filter(move |v| all || v.kind == VersionKind::Release)
    }
}

/// The version manifest (from the service, or the cache when offline),
/// with installed versions marked. Versions installed but not in the
/// manifest (loader versions, custom ones) are left out.
pub fn versions(launcher: &Launcher) -> Result<VersionList, Problem> {
    let installer = launcher.installer();
    let installed = installer.installed_versions();
    let (manifest, source) = installer.manifest().map_err(|e| Problem::from_error(&e))?;
    Ok(VersionList {
        versions: manifest
            .versions
            .iter()
            .map(|v| VersionEntry {
                id: v.id.clone(),
                kind: match v.kind {
                    VersionType::Release => VersionKind::Release,
                    VersionType::Snapshot => VersionKind::Snapshot,
                    _ => VersionKind::Old,
                },
                installed: installed.contains(&v.id),
            })
            .collect(),
        latest_release: manifest.latest.release.clone(),
        latest_snapshot: manifest.latest.snapshot.clone(),
        from_cache: source == ManifestSource::Cache,
    })
}

/// A loader version for a Minecraft version.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LoaderVersionEntry {
    pub version: String,
    pub stable: bool,
}

/// The versions of `loader` for Minecraft `minecraft`, newest first.
pub fn loader_versions(
    launcher: &Launcher,
    loader: ModLoader,
    minecraft: &str,
) -> Result<Vec<LoaderVersionEntry>, Problem> {
    let loaders = launcher.loaders();
    Ok(match loader {
        ModLoader::Fabric => loaders
            .fabric()
            .loaders_for(minecraft)
            .map_err(|e| Problem::from_error(&e))?
            .into_iter()
            .map(|l| LoaderVersionEntry {
                version: l.version,
                stable: l.stable,
            })
            .collect(),
        ModLoader::NeoForge => loaders
            .neoforge()
            .versions_for(minecraft)
            .map_err(|e| Problem::from_error(&e))?
            .into_iter()
            .map(|v| LoaderVersionEntry {
                version: v.version,
                stable: v.stable,
            })
            .collect(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn releases_only_unless_all() {
        let list = VersionList {
            versions: vec![
                VersionEntry {
                    id: "24w01a".into(),
                    kind: VersionKind::Snapshot,
                    installed: false,
                },
                VersionEntry {
                    id: "1.21.1".into(),
                    kind: VersionKind::Release,
                    installed: true,
                },
            ],
            latest_release: "1.21.1".into(),
            latest_snapshot: "24w01a".into(),
            from_cache: false,
        };
        assert_eq!(list.filtered(false).count(), 1);
        assert_eq!(list.filtered(true).count(), 2);
    }
}
