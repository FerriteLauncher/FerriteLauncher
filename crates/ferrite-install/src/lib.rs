//! Installation pipeline for a single version.
//!
//! [`Installer::install`] runs these stages, emitting [`InstallEvent`]s:
//!
//! 1. Fetch the version manifest (optional: falls back to cache, then to
//!    local files only).
//! 2. Resolve the version JSON and its `inheritsFrom` chain.
//! 3. Download the client jar, libraries and log configuration.
//! 4. Download the asset index and asset objects.
//! 5. Create legacy asset copies and extract natives.
//!
//! Files that are already present and valid are not downloaded again, so
//! re-running an install is cheap and works offline once complete.

use std::path::{Path, PathBuf};

use ferrite_assets::{AssetLocations, AssetsError};
use ferrite_download::{CancelToken, DownloadError, DownloadTask, Downloader, Progress};
use ferrite_libraries::{LibraryError, LibraryPlan};
use ferrite_meta::{VersionJson, VersionManifest};
use ferrite_net::Client;
use ferrite_paths::Layout;
use ferrite_rules::Environment;
use ferrite_versions::{VersionRepository, VersionsError};

pub use ferrite_meta::{VersionManifest as Manifest, VersionType};
pub use ferrite_versions::ManifestSource;

/// Remote endpoints; override them to use a mirror.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Endpoints {
    pub manifest_url: String,
    pub assets_base_url: String,
    pub libraries_base_url: String,
}

impl Default for Endpoints {
    fn default() -> Self {
        Self {
            manifest_url: ferrite_meta::MANIFEST_URL.to_owned(),
            assets_base_url: ferrite_meta::ASSETS_BASE_URL.to_owned(),
            libraries_base_url: ferrite_meta::LIBRARIES_BASE_URL.to_owned(),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Stage {
    Manifest,
    Version,
    Libraries,
    Assets,
    Natives,
}

impl Stage {
    pub fn label(self) -> &'static str {
        match self {
            Stage::Manifest => "version manifest",
            Stage::Version => "version metadata",
            Stage::Libraries => "client and libraries",
            Stage::Assets => "assets",
            Stage::Natives => "natives",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum InstallEvent {
    StageStarted(Stage),
    Progress(Stage, Progress),
    StageFinished(Stage),
    /// Non-fatal problem, e.g. working from the cached manifest.
    Warning(String),
}

#[derive(Debug, thiserror::Error)]
pub enum InstallError {
    #[error(transparent)]
    Versions(#[from] VersionsError),
    #[error(transparent)]
    Libraries(#[from] LibraryError),
    #[error(transparent)]
    Assets(#[from] AssetsError),
    #[error("downloading {stage} failed", stage = .0.label())]
    Download(Stage, #[source] DownloadError),
    #[error("version {0} has no client download and no local client jar")]
    NoClientJar(String),
    #[error("required file is missing and cannot be downloaded: {0}")]
    MissingLocalFile(PathBuf),
    #[error("version {0} has no asset index")]
    NoAssetIndex(String),
    #[error("I/O error on {path}")]
    Io {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },
}

/// Result of a successful install: everything needed to build a command line.
#[derive(Debug, Clone)]
pub struct InstalledVersion {
    /// Version JSON merged with its parents.
    pub version: VersionJson,
    pub chain: Vec<String>,
    pub client_jar: PathBuf,
    pub libraries: LibraryPlan,
    pub assets: AssetLocations,
    pub logging_config: Option<PathBuf>,
    pub natives_dir: PathBuf,
}

impl InstalledVersion {
    /// Libraries followed by the client jar.
    pub fn classpath(&self) -> Vec<PathBuf> {
        let mut cp = self.libraries.classpath.clone();
        if !cp.contains(&self.client_jar) {
            cp.push(self.client_jar.clone());
        }
        cp
    }

    /// Required Java major version (8 when unspecified, as for old versions).
    pub fn java_major(&self) -> u32 {
        self.version
            .java_version
            .as_ref()
            .map_or(8, |j| j.major_version)
    }

    pub fn java_component(&self) -> &str {
        self.version
            .java_version
            .as_ref()
            .map_or("jre-legacy", |j| j.component.as_str())
    }
}

pub struct Installer {
    client: Client,
    layout: Layout,
    endpoints: Endpoints,
    env: Environment,
    concurrency: usize,
}

impl Installer {
    pub fn new(client: Client, layout: Layout, endpoints: Endpoints, env: Environment) -> Self {
        Self {
            client,
            layout,
            endpoints,
            env,
            concurrency: 16,
        }
    }

    pub fn concurrency(mut self, n: usize) -> Self {
        self.concurrency = n.max(1);
        self
    }

    pub fn layout(&self) -> &Layout {
        &self.layout
    }

    fn repository(&self) -> VersionRepository {
        VersionRepository::new(
            self.client.clone(),
            self.layout.clone(),
            self.endpoints.manifest_url.clone(),
        )
    }

    /// The version manifest (remote, or cached when offline).
    pub fn manifest(
        &self,
    ) -> Result<(VersionManifest, ferrite_versions::ManifestSource), VersionsError> {
        self.repository().manifest()
    }

    /// Versions with a JSON file on disk.
    pub fn installed_versions(&self) -> Vec<String> {
        self.repository().installed_ids()
    }

    fn downloader(&self) -> Downloader {
        Downloader::new(self.client.clone()).concurrency(self.concurrency)
    }

    /// Install `id` (aliases `latest-release` / `latest-snapshot` work).
    pub fn install(
        &self,
        id: &str,
        game_dir: &Path,
        cancel: &CancelToken,
        on_event: &(dyn Fn(InstallEvent) + Sync),
    ) -> Result<InstalledVersion, InstallError> {
        let repo = self.repository();

        on_event(InstallEvent::StageStarted(Stage::Manifest));
        let manifest = match repo.manifest() {
            Ok((m, ferrite_versions::ManifestSource::Remote)) => Some(m),
            Ok((m, ferrite_versions::ManifestSource::Cache)) => {
                on_event(InstallEvent::Warning(
                    "using the cached version manifest (offline?)".into(),
                ));
                Some(m)
            }
            Err(e) => {
                on_event(InstallEvent::Warning(format!(
                    "no version manifest, using local files only: {e}"
                )));
                None
            }
        };
        on_event(InstallEvent::StageFinished(Stage::Manifest));
        let id = manifest
            .as_ref()
            .map_or(id, |m| m.resolve_alias(id))
            .to_owned();

        on_event(InstallEvent::StageStarted(Stage::Version));
        let resolved = repo.resolve(&id, manifest.as_ref())?;
        on_event(InstallEvent::StageFinished(Stage::Version));
        let version = resolved.json;

        // Client jar, libraries and log configuration in one parallel run.
        on_event(InstallEvent::StageStarted(Stage::Libraries));
        let jar_id = version.jar_version().to_owned();
        let source_jar = self.layout.version_jar(&jar_id);
        let mut tasks = Vec::new();
        match version.client_download() {
            Some(d) => tasks.push(
                DownloadTask::new(d.url.clone(), &source_jar)
                    .sha1(d.sha1.clone())
                    .size(d.size),
            ),
            None if source_jar.is_file() => {}
            None => return Err(InstallError::NoClientJar(version.id.clone())),
        }
        let libraries = ferrite_libraries::plan(
            &version.libraries,
            &self.env,
            &self.layout,
            &self.endpoints.libraries_base_url,
        )?;
        tasks.extend(libraries.downloads.iter().cloned());
        let logging_config = version
            .logging
            .as_ref()
            .and_then(|l| l.client.as_ref())
            .map(|c| {
                let path = self.layout.log_config(&c.file.id);
                tasks.push(
                    DownloadTask::new(c.file.url.clone(), &path)
                        .sha1(Some(c.file.sha1.clone()))
                        .size(Some(c.file.size)),
                );
                path
            });
        self.downloader()
            .run(tasks, cancel, &|p| {
                on_event(InstallEvent::Progress(Stage::Libraries, p.clone()))
            })
            .map_err(|e| InstallError::Download(Stage::Libraries, e))?;
        if let Some(missing) = libraries.local_only.iter().find(|p| !p.is_file()) {
            return Err(InstallError::MissingLocalFile(missing.clone()));
        }
        // A version that inherits its client jar gets its own copy named
        // after it, as the official launcher does. Some mod loaders rely on
        // that file name (NeoForge ignores `${version_name}.jar`).
        let client_jar = if jar_id == version.id {
            source_jar
        } else {
            let own = self.layout.version_jar(&version.id);
            copy_if_changed(&source_jar, &own)?;
            own
        };
        on_event(InstallEvent::StageFinished(Stage::Libraries));

        on_event(InstallEvent::StageStarted(Stage::Assets));
        let index_id = version
            .asset_index_id()
            .ok_or_else(|| InstallError::NoAssetIndex(version.id.clone()))?
            .to_owned();
        let index = match &version.asset_index {
            Some(r) => match ferrite_assets::fetch_index(&self.client, &self.layout, r) {
                Ok(i) => i,
                Err(e) => match ferrite_assets::load_local_index(&self.layout, &index_id) {
                    Ok(i) => {
                        on_event(InstallEvent::Warning(format!(
                            "using local asset index: {e}"
                        )));
                        i
                    }
                    Err(_) => return Err(e.into()),
                },
            },
            None => ferrite_assets::load_local_index(&self.layout, &index_id)?,
        };
        let asset_tasks =
            ferrite_assets::plan_downloads(&index, &self.layout, &self.endpoints.assets_base_url);
        self.downloader()
            .run(asset_tasks, cancel, &|p| {
                on_event(InstallEvent::Progress(Stage::Assets, p.clone()))
            })
            .map_err(|e| InstallError::Download(Stage::Assets, e))?;
        let assets = ferrite_assets::materialize(&index, &index_id, &self.layout, game_dir)?;
        on_event(InstallEvent::StageFinished(Stage::Assets));

        on_event(InstallEvent::StageStarted(Stage::Natives));
        let natives_dir = self.layout.natives_dir(&version.id);
        ferrite_libraries::extract_natives(&libraries.natives, &natives_dir)?;
        on_event(InstallEvent::StageFinished(Stage::Natives));

        Ok(InstalledVersion {
            version,
            chain: resolved.chain,
            client_jar,
            libraries,
            assets,
            logging_config,
            natives_dir,
        })
    }
}

/// Copy `from` to `to` unless `to` already has the same content.
fn copy_if_changed(from: &Path, to: &Path) -> Result<(), InstallError> {
    let io_err = |path: &Path| {
        let path = path.to_path_buf();
        move |source| InstallError::Io { path, source }
    };
    let same = || -> std::io::Result<bool> {
        Ok(
            std::fs::metadata(to)?.len() == std::fs::metadata(from)?.len()
                && ferrite_download::file_sha1(to)? == ferrite_download::file_sha1(from)?,
        )
    };
    if same().unwrap_or(false) {
        return Ok(());
    }
    if let Some(parent) = to.parent() {
        std::fs::create_dir_all(parent).map_err(io_err(parent))?;
    }
    let tmp = to.with_extension("jar.ferrite-part");
    std::fs::copy(from, &tmp).map_err(io_err(from))?;
    std::fs::rename(&tmp, to).map_err(io_err(to))
}

#[cfg(test)]
mod tests;
