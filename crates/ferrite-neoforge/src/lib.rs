//! NeoForge version discovery and installer downloads.
//!
//! NeoForge has no launcher API. Its versions are listed in the
//! `maven-metadata.xml` of `net.neoforged:neoforge`, and each version ships
//! an installer jar (`...:installer`) holding an `install_profile.json`, a
//! version JSON and post-processing steps. This crate finds versions and
//! downloads installers; running them is `ferrite-loader-installer`'s job.
//!
//! NeoForge version numbers encode the Minecraft version:
//!
//! * `21.1.77` is for Minecraft `1.21.1`, `21.0.x` for `1.21`,
//!   `20.4.x` for `1.20.4`.
//! * From the year-based Minecraft versions on, the first three numbers
//!   are the Minecraft version: `26.1.0.x` for `26.1`, `26.1.1.x` for
//!   `26.1.1`.
//!
//! Minecraft 1.20.1 is served by a different artifact
//! (`net.neoforged:forge`) and is not covered.

use std::cmp::Ordering;

use ferrite_maven_metadata::{MavenMetadata, MetadataError};
use ferrite_meta::maven::Coordinate;
use ferrite_net::download::DownloadTask;
use ferrite_net::{Client, NetError};
use ferrite_paths::Layout;

/// Default NeoForge maven repository.
pub const NEOFORGE_MAVEN_URL: &str = "https://maven.neoforged.net/releases/";
const GROUP: &str = "net.neoforged";
const ARTIFACT: &str = "neoforge";

/// First major version that follows Minecraft's year-based numbering.
const FIRST_YEAR_MAJOR: u32 = 25;

#[derive(Debug, thiserror::Error)]
pub enum NeoForgeError {
    #[error(transparent)]
    Net(#[from] NetError),
    #[error(transparent)]
    Metadata(#[from] MetadataError),
    #[error("NeoForge has no version for Minecraft {0}")]
    NoVersion(String),
    #[error("NeoForge {0} does not exist")]
    UnknownVersion(String),
}

/// One published NeoForge version.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NeoForgeVersion {
    pub version: String,
    /// Minecraft version derived from the number, if it follows a known
    /// scheme.
    pub minecraft: Option<String>,
    /// `false` for `-beta` / `-alpha` builds.
    pub stable: bool,
}

impl NeoForgeVersion {
    pub fn parse(version: &str) -> Self {
        let lower = version.to_ascii_lowercase();
        Self {
            version: version.to_owned(),
            minecraft: minecraft_version(version),
            stable: !(lower.contains("beta") || lower.contains("alpha")),
        }
    }
}

/// Numeric parts before any `-suffix`.
fn numbers(version: &str) -> Option<Vec<u32>> {
    let core = version.split(['-', '+']).next()?;
    core.split('.').map(|p| p.parse().ok()).collect()
}

/// Minecraft version a NeoForge version is built for.
pub fn minecraft_version(neoforge: &str) -> Option<String> {
    let n = numbers(neoforge)?;
    match n.as_slice() {
        // Year-based: year.drop.hotfix.build
        [year, drop, hotfix, _build] if *year >= FIRST_YEAR_MAJOR => Some(if *hotfix == 0 {
            format!("{year}.{drop}")
        } else {
            format!("{year}.{drop}.{hotfix}")
        }),
        // 1.x based: minor.patch.build
        [minor, patch, _build] if *minor < FIRST_YEAR_MAJOR => Some(if *patch == 0 {
            format!("1.{minor}")
        } else {
            format!("1.{minor}.{patch}")
        }),
        _ => None,
    }
}

/// Compare NeoForge versions: numbers first, then a release sorts after
/// its pre-releases.
pub fn compare(a: &str, b: &str) -> Ordering {
    let na = numbers(a).unwrap_or_default();
    let nb = numbers(b).unwrap_or_default();
    na.cmp(&nb).then_with(|| {
        let pre = |s: &str| s.contains('-');
        // A version without a suffix is newer than one with it.
        pre(b).cmp(&pre(a)).then_with(|| a.cmp(b))
    })
}

/// Maven coordinate of the installer jar.
pub fn installer_coordinate(version: &str) -> Coordinate {
    Coordinate {
        group: GROUP.to_owned(),
        artifact: ARTIFACT.to_owned(),
        version: version.to_owned(),
        classifier: Some("installer".to_owned()),
        extension: "jar".to_owned(),
    }
}

/// Where the installer jar is stored.
pub fn installer_path(layout: &Layout, version: &str) -> std::path::PathBuf {
    layout.library(&installer_coordinate(version).path())
}

pub struct NeoForgeRepo {
    client: Client,
    maven_url: String,
}

impl NeoForgeRepo {
    pub fn new(client: Client, maven_url: impl Into<String>) -> Self {
        Self {
            client,
            maven_url: maven_url.into(),
        }
    }

    fn metadata_url(&self) -> String {
        ferrite_meta::maven::url(
            &self.maven_url,
            &format!("{}/{ARTIFACT}/maven-metadata.xml", GROUP.replace('.', "/")),
        )
    }

    /// Every published version, newest first.
    pub fn versions(&self) -> Result<Vec<NeoForgeVersion>, NeoForgeError> {
        let bytes = self.client.get_bytes(&self.metadata_url())?;
        let meta = MavenMetadata::parse(&bytes)?;
        let mut versions: Vec<_> = meta
            .versions
            .iter()
            .map(|v| NeoForgeVersion::parse(v))
            .collect();
        versions.sort_by(|a, b| compare(&b.version, &a.version));
        Ok(versions)
    }

    /// Versions for one Minecraft version, newest first.
    pub fn versions_for(&self, minecraft: &str) -> Result<Vec<NeoForgeVersion>, NeoForgeError> {
        Ok(self
            .versions()?
            .into_iter()
            .filter(|v| v.minecraft.as_deref() == Some(minecraft))
            .collect())
    }

    /// The version to install: `requested` if it exists, else the newest
    /// stable build for `minecraft` (or the newest build if none is
    /// stable). One of the two must be given.
    pub fn pick(
        &self,
        minecraft: Option<&str>,
        requested: Option<&str>,
    ) -> Result<NeoForgeVersion, NeoForgeError> {
        let all = self.versions()?;
        if let Some(r) = requested {
            return all
                .into_iter()
                .find(|v| v.version == r)
                .ok_or_else(|| NeoForgeError::UnknownVersion(r.to_owned()));
        }
        let mc = minecraft.unwrap_or_default();
        let matching: Vec<_> = all
            .into_iter()
            .filter(|v| v.minecraft.as_deref() == Some(mc))
            .collect();
        matching
            .iter()
            .find(|v| v.stable)
            .or(matching.first())
            .cloned()
            .ok_or_else(|| NeoForgeError::NoVersion(mc.to_owned()))
    }

    /// Download task for the installer jar, with the checksum the
    /// repository publishes next to it when it can be read.
    pub fn installer_task(&self, layout: &Layout, version: &str) -> DownloadTask {
        let url = ferrite_meta::maven::url(&self.maven_url, &installer_coordinate(version).path());
        let sha1 = self
            .client
            .get_bytes(&format!("{url}.sha1"))
            .ok()
            .and_then(|b| String::from_utf8(b).ok())
            .and_then(|s| s.split_whitespace().next().map(str::to_owned))
            .filter(|s| s.len() == 40 && s.bytes().all(|b| b.is_ascii_hexdigit()));
        DownloadTask::new(url, installer_path(layout, version)).sha1(sha1)
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use ferrite_net::memory::MemoryTransport;

    use super::*;

    const XML: &str = r#"<metadata><groupId>net.neoforged</groupId><artifactId>neoforge</artifactId>
      <versioning><versions>
        <version>20.4.237</version><version>21.0.0-beta</version><version>21.0.167</version>
        <version>21.1.9</version><version>21.1.77</version><version>21.1.78-beta</version>
        <version>26.1.0.3-beta</version><version>0.25w14craftmine.3-beta</version>
      </versions></versioning></metadata>"#;

    fn repo() -> (Arc<MemoryTransport>, NeoForgeRepo) {
        let t = Arc::new(MemoryTransport::new());
        t.route(
            "http://neo/net/neoforged/neoforge/maven-metadata.xml",
            200,
            XML,
        );
        (t.clone(), NeoForgeRepo::new(Client::new(t), "http://neo/"))
    }

    #[test]
    fn maps_minecraft_versions() {
        assert_eq!(minecraft_version("21.1.77").as_deref(), Some("1.21.1"));
        assert_eq!(minecraft_version("21.0.0-beta").as_deref(), Some("1.21"));
        assert_eq!(minecraft_version("20.4.237").as_deref(), Some("1.20.4"));
        assert_eq!(minecraft_version("26.1.0.3-beta").as_deref(), Some("26.1"));
        assert_eq!(minecraft_version("26.1.2.7").as_deref(), Some("26.1.2"));
        assert_eq!(minecraft_version("0.25w14craftmine.3-beta"), None);
    }

    #[test]
    fn sorts_newest_first() {
        let (_, r) = repo();
        let v: Vec<_> = r
            .versions()
            .unwrap()
            .into_iter()
            .map(|v| v.version)
            .collect();
        assert_eq!(
            &v[..4],
            ["26.1.0.3-beta", "21.1.78-beta", "21.1.77", "21.1.9"]
        );
        assert_eq!(compare("21.0.0", "21.0.0-beta"), Ordering::Greater);
    }

    #[test]
    fn picks_stable_for_minecraft() {
        let (_, r) = repo();
        assert_eq!(r.pick(Some("1.21.1"), None).unwrap().version, "21.1.77");
        assert_eq!(r.pick(Some("26.1"), None).unwrap().version, "26.1.0.3-beta");
        assert_eq!(r.pick(None, Some("21.1.9")).unwrap().version, "21.1.9");
        assert!(matches!(
            r.pick(Some("1.12.2"), None),
            Err(NeoForgeError::NoVersion(_))
        ));
        assert!(matches!(
            r.pick(None, Some("1.0")),
            Err(NeoForgeError::UnknownVersion(_))
        ));
    }

    #[test]
    fn installer_task_uses_published_checksum() {
        let (t, r) = repo();
        let url = "http://neo/net/neoforged/neoforge/21.1.77/neoforge-21.1.77-installer.jar";
        t.route(
            &format!("{url}.sha1"),
            200,
            "0123456789abcdef0123456789abcdef01234567",
        );
        let layout = Layout::new("/r");
        let task = r.installer_task(&layout, "21.1.77");
        assert_eq!(task.url, url);
        assert_eq!(
            task.sha1.as_deref(),
            Some("0123456789abcdef0123456789abcdef01234567")
        );
        assert!(task.dest.ends_with("neoforge-21.1.77-installer.jar"));
        // Without a checksum file the download is still possible.
        assert_eq!(r.installer_task(&layout, "21.1.9").sha1, None);
    }
}
