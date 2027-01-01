//! Mod loader installation pipeline.
//!
//! [`Loaders::install`] turns a [`LoaderRequest`] ("Fabric for 1.21.1",
//! "NeoForge 21.1.77") into an installed version id that the normal
//! install and launch path can start:
//!
//! * **Fabric**: fetch the profile from Fabric's metadata service and
//!   store it ([`fabric`]).
//! * **NeoForge**: pick a version ([`neoforge`]), download its installer,
//!   have the caller install the vanilla version and pick a Java runtime,
//!   then run the installer's client steps ([`installer`]).
//!
//! When the loader's servers cannot be reached, an already installed
//! profile or a cached installer is used instead, so a loader version
//! that was installed once keeps working offline.

use std::fmt;
use std::fs;
use std::path::PathBuf;

use crate::fabric::{FabricError, FabricMeta};
use crate::installer::{LoaderInstallError, LoaderInstallEvent, LoaderInstaller};
use crate::neoforge::{NeoForgeError, NeoForgeRepo};
use ferrite_meta::VersionJson;
use ferrite_net::Client;
use ferrite_net::download::{CancelToken, DownloadError, Downloader, Progress};
use ferrite_paths::Layout;

pub mod fabric;
mod install_profile;
mod installed;
pub mod installer;
mod maven_metadata;
pub mod neoforge;
pub mod processors;

pub use installed::{
    InstalledLoader, fml_version_in_args, installed_loader, installed_version_id, javafml_version,
    read_installed_loader,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LoaderKind {
    Fabric,
    NeoForge,
}

impl LoaderKind {
    pub fn name(self) -> &'static str {
        match self {
            LoaderKind::Fabric => "Fabric",
            LoaderKind::NeoForge => "NeoForge",
        }
    }
}

impl fmt::Display for LoaderKind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.name())
    }
}

impl std::str::FromStr for LoaderKind {
    type Err = String;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s.to_ascii_lowercase().as_str() {
            "fabric" => Ok(LoaderKind::Fabric),
            "neoforge" => Ok(LoaderKind::NeoForge),
            other => Err(format!(
                "unknown mod loader {other:?} (expected fabric or neoforge)"
            )),
        }
    }
}

/// What to install.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LoaderRequest {
    pub kind: LoaderKind,
    /// Minecraft version. Required for Fabric; for NeoForge it can be
    /// omitted when `version` is given.
    pub minecraft: Option<String>,
    /// Loader version; the newest stable one when omitted.
    pub version: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LoaderEndpoints {
    pub fabric_meta_url: String,
    pub neoforge_maven_url: String,
}

impl Default for LoaderEndpoints {
    fn default() -> Self {
        Self {
            fabric_meta_url: crate::fabric::FABRIC_META_URL.to_owned(),
            neoforge_maven_url: crate::neoforge::NEOFORGE_MAVEN_URL.to_owned(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LoaderEvent {
    /// The loader version that will be installed.
    Selected {
        kind: LoaderKind,
        version: String,
        minecraft: String,
    },
    InstallerDownload(Progress),
    Installer(LoaderInstallEvent),
    Warning(String),
}

/// Error from the caller's vanilla install / Java selection.
pub type BoxError = Box<dyn std::error::Error + Send + Sync>;

#[derive(Debug, thiserror::Error)]
pub enum LoaderError {
    #[error(transparent)]
    Fabric(#[from] FabricError),
    #[error(transparent)]
    NeoForge(#[from] NeoForgeError),
    #[error(transparent)]
    Installer(#[from] LoaderInstallError),
    #[error("downloading the {0} installer failed")]
    Download(LoaderKind, #[source] DownloadError),
    #[error("{0} needs a Minecraft version")]
    NeedsMinecraft(LoaderKind),
    #[error("{kind} {version} is for Minecraft {actual}, not {requested}")]
    MinecraftMismatch {
        kind: LoaderKind,
        version: String,
        actual: String,
        requested: String,
    },
    #[error("preparing Minecraft {minecraft} for the {kind} installer failed")]
    Vanilla {
        kind: LoaderKind,
        minecraft: String,
        #[source]
        source: BoxError,
    },
}

/// Supplies, for a vanilla version, its installed client jar and a Java
/// executable to run installer steps with.
pub type VanillaProvider<'a> = dyn Fn(&str) -> Result<(PathBuf, PathBuf), BoxError> + 'a;

pub struct Loaders {
    client: Client,
    layout: Layout,
    endpoints: LoaderEndpoints,
    concurrency: usize,
    verify_files: bool,
}

impl Loaders {
    pub fn new(client: Client, layout: Layout, endpoints: LoaderEndpoints) -> Self {
        Self {
            client,
            layout,
            endpoints,
            concurrency: 16,
            verify_files: true,
        }
    }

    pub fn concurrency(mut self, n: usize) -> Self {
        self.concurrency = n.max(1);
        self
    }

    /// See [`LoaderInstaller::verify_files`].
    pub fn verify_files(mut self, verify: bool) -> Self {
        self.verify_files = verify;
        self
    }

    pub fn fabric(&self) -> FabricMeta {
        FabricMeta::new(self.client.clone(), self.endpoints.fabric_meta_url.clone())
    }

    pub fn neoforge(&self) -> NeoForgeRepo {
        NeoForgeRepo::new(
            self.client.clone(),
            self.endpoints.neoforge_maven_url.clone(),
        )
    }

    fn downloader(&self) -> Downloader {
        Downloader::new(self.client.clone()).concurrency(self.concurrency)
    }

    /// Install the requested loader and return the version id to launch.
    pub fn install(
        &self,
        request: &LoaderRequest,
        vanilla: &VanillaProvider<'_>,
        cancel: &CancelToken,
        on_event: &(dyn Fn(LoaderEvent) + Sync),
    ) -> Result<String, LoaderError> {
        match request.kind {
            LoaderKind::Fabric => self.install_fabric(request, on_event),
            LoaderKind::NeoForge => self.install_neoforge(request, vanilla, cancel, on_event),
        }
    }

    fn install_fabric(
        &self,
        request: &LoaderRequest,
        on_event: &(dyn Fn(LoaderEvent) + Sync),
    ) -> Result<String, LoaderError> {
        let game = request
            .minecraft
            .as_deref()
            .ok_or(LoaderError::NeedsMinecraft(LoaderKind::Fabric))?;
        let meta = self.fabric();
        let profile = match meta.install(&self.layout, game, request.version.as_deref()) {
            Ok(p) => p,
            // Unreachable service: fall back to a profile installed earlier.
            Err(FabricError::Net(e)) => {
                let local = crate::fabric::installed_profiles(&self.layout, game)
                    .into_iter()
                    .find(|p| request.version.as_ref().is_none_or(|v| *v == p.loader));
                let Some(local) = local else {
                    return Err(FabricError::Net(e).into());
                };
                on_event(LoaderEvent::Warning(format!(
                    "Fabric metadata unavailable, using the installed {}: {e}",
                    local.id
                )));
                local
            }
            Err(e) => return Err(e.into()),
        };
        on_event(LoaderEvent::Selected {
            kind: LoaderKind::Fabric,
            version: profile.loader.clone(),
            minecraft: profile.game.clone(),
        });
        Ok(profile.id)
    }

    fn install_neoforge(
        &self,
        request: &LoaderRequest,
        vanilla: &VanillaProvider<'_>,
        cancel: &CancelToken,
        on_event: &(dyn Fn(LoaderEvent) + Sync),
    ) -> Result<String, LoaderError> {
        const KIND: LoaderKind = LoaderKind::NeoForge;
        if request.minecraft.is_none() && request.version.is_none() {
            return Err(LoaderError::NeedsMinecraft(KIND));
        }
        let repo = self.neoforge();
        let version = match repo.pick(request.minecraft.as_deref(), request.version.as_deref()) {
            Ok(v) => v.version,
            Err(NeoForgeError::Net(e)) => {
                let local = request.version.clone().or_else(|| {
                    request
                        .minecraft
                        .as_deref()
                        .and_then(|mc| self.newest_cached_neoforge(mc))
                });
                let Some(v) = local else {
                    return Err(NeoForgeError::Net(e).into());
                };
                on_event(LoaderEvent::Warning(format!(
                    "NeoForge version list unavailable, using {v}: {e}"
                )));
                v
            }
            Err(e) => return Err(e.into()),
        };

        // Installer jar (kept in the libraries directory for offline use).
        let installer_path = crate::neoforge::installer_path(&self.layout, &version);
        if !installer_path.is_file() {
            let task = repo.installer_task(&self.layout, &version);
            self.downloader()
                .run(vec![task], cancel, &|p| {
                    on_event(LoaderEvent::InstallerDownload(p.clone()))
                })
                .map_err(|e| LoaderError::Download(KIND, e))?;
        }
        let opened = LoaderInstaller::open(&installer_path)?;
        let minecraft = opened.minecraft().to_owned();
        if let Some(requested) = &request.minecraft {
            if *requested != minecraft {
                return Err(LoaderError::MinecraftMismatch {
                    kind: KIND,
                    version,
                    actual: minecraft,
                    requested: requested.clone(),
                });
            }
        }
        on_event(LoaderEvent::Selected {
            kind: KIND,
            version: version.clone(),
            minecraft: minecraft.clone(),
        });

        let (client_jar, java) = vanilla(&minecraft).map_err(|source| LoaderError::Vanilla {
            kind: KIND,
            minecraft: minecraft.clone(),
            source,
        })?;
        let installer = LoaderInstaller::new(self.layout.clone(), self.downloader())
            .verify_files(self.verify_files);
        Ok(installer.finish(&opened, &client_jar, &java, cancel, &|e| {
            on_event(LoaderEvent::Installer(e))
        })?)
    }

    /// Newest NeoForge version with a cached installer whose installed
    /// version JSON inherits from `minecraft`.
    fn newest_cached_neoforge(&self, minecraft: &str) -> Option<String> {
        let mut found: Vec<String> = fs::read_dir(self.layout.versions_dir())
            .ok()?
            .flatten()
            .filter_map(|e| {
                let id = e.file_name().to_string_lossy().into_owned();
                let version = id.strip_prefix("neoforge-")?.to_owned();
                let json = fs::read(self.layout.version_json(&id)).ok()?;
                let json = VersionJson::from_slice(&json).ok()?;
                (json.inherits_from.as_deref() == Some(minecraft)
                    && crate::neoforge::installer_path(&self.layout, &version).is_file())
                .then_some(version)
            })
            .collect();
        found.sort_by(|a, b| crate::neoforge::compare(b, a));
        found.into_iter().next()
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use ferrite_net::memory::MemoryTransport;

    use super::*;

    #[test]
    fn parses_kinds() {
        assert_eq!("Fabric".parse::<LoaderKind>().unwrap(), LoaderKind::Fabric);
        assert_eq!(
            "neoforge".parse::<LoaderKind>().unwrap(),
            LoaderKind::NeoForge
        );
        assert!("forge".parse::<LoaderKind>().is_err());
    }

    fn loaders(dir: &std::path::Path) -> (Arc<MemoryTransport>, Loaders) {
        let t = Arc::new(MemoryTransport::new());
        let l = Loaders::new(
            Client::new(t.clone()),
            Layout::new(dir),
            LoaderEndpoints {
                fabric_meta_url: "http://fabric/".into(),
                neoforge_maven_url: "http://neo/".into(),
            },
        );
        (t, l)
    }

    fn no_vanilla(_: &str) -> Result<(PathBuf, PathBuf), BoxError> {
        Err("not expected".into())
    }

    #[test]
    fn fabric_online_then_offline() {
        let dir = tempfile::tempdir().unwrap();
        let (t, l) = loaders(dir.path());
        t.route(
            "http://fabric/v2/versions/loader/1.0",
            200,
            r#"[{"loader":{"version":"0.2.0","stable":true}}]"#,
        );
        t.route(
            "http://fabric/v2/versions/loader/1.0/0.2.0/profile/json",
            200,
            r#"{"id":"fabric-loader-0.2.0-1.0","inheritsFrom":"1.0","mainClass":"K"}"#,
        );
        let req = LoaderRequest {
            kind: LoaderKind::Fabric,
            minecraft: Some("1.0".into()),
            version: None,
        };
        let id = l
            .install(&req, &no_vanilla, &CancelToken::new(), &|_| {})
            .unwrap();
        assert_eq!(id, "fabric-loader-0.2.0-1.0");

        let (_, offline) = loaders(dir.path());
        let warnings = std::sync::Mutex::new(0);
        let id = offline
            .install(&req, &no_vanilla, &CancelToken::new(), &|e| {
                if matches!(e, LoaderEvent::Warning(_)) {
                    *warnings.lock().unwrap() += 1;
                }
            })
            .unwrap();
        assert_eq!(id, "fabric-loader-0.2.0-1.0");
        assert_eq!(*warnings.lock().unwrap(), 1);
    }

    #[test]
    fn neoforge_needs_a_version_or_minecraft() {
        let dir = tempfile::tempdir().unwrap();
        let (_, l) = loaders(dir.path());
        let req = LoaderRequest {
            kind: LoaderKind::NeoForge,
            minecraft: None,
            version: None,
        };
        assert!(matches!(
            l.install(&req, &no_vanilla, &CancelToken::new(), &|_| {}),
            Err(LoaderError::NeedsMinecraft(_))
        ));
    }
}
