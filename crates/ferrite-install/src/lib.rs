//! Installation pipeline for a single version.
//!
//! [`Installer::install`] runs these stages, emitting [`InstallEvent`]s:
//!
//! 1. Fetch the version manifest (optional: falls back to cache, then to
//!    local files only).
//! 2. Resolve the version JSON and its `inheritsFrom` chain.
//! 3. Apply the library overrides, if any (see [`Installer::library_overrides`]),
//!    then download the client jar, libraries and log configuration.
//! 4. Download the asset index and asset objects.
//! 5. Create legacy asset copies and extract natives.
//!
//! Files that are already present and valid are not downloaded again, so
//! re-running an install is cheap and works offline once complete.
//! [`Installer::verify_files`] says whether "valid" includes the checksum.

pub mod assets;
pub mod libraries;
mod library_patch;
mod versions;

use std::path::{Path, PathBuf};

use crate::assets::{AssetLocations, AssetsError};
use crate::libraries::{LibraryError, LibraryPlan};
use crate::library_patch::PatchError;
use crate::versions::{VersionRepository, VersionsError};
use ferrite_meta::rules::Environment;
use ferrite_meta::{VersionJson, VersionManifest};
use ferrite_net::Client;
use ferrite_net::download::{CancelToken, DownloadError, DownloadTask, Downloader, Progress};
use ferrite_paths::Layout;
pub use ferrite_profile::library_override::LibraryOverrides;
pub use library_patch::Patched;

pub use ferrite_meta::{VersionManifest as Manifest, VersionType};
pub use versions::ManifestSource;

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
    /// Library overrides were applied; one line per changed library.
    LibrariesChanged(Vec<String>),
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
    #[error("library overrides")]
    LibraryPatch(#[from] PatchError),
    #[error("the local library {path} {problem}")]
    LocalLibrary { path: PathBuf, problem: String },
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
    library_overrides: LibraryOverrides,
    verify_files: bool,
}

impl Installer {
    pub fn new(client: Client, layout: Layout, endpoints: Endpoints, env: Environment) -> Self {
        Self {
            client,
            layout,
            endpoints,
            env,
            concurrency: 16,
            library_overrides: LibraryOverrides::default(),
            verify_files: true,
        }
    }

    /// Change the libraries of every version this installer installs
    /// (see [`library_patch`]).
    pub fn library_overrides(mut self, overrides: LibraryOverrides) -> Self {
        self.library_overrides = overrides;
        self
    }

    pub fn concurrency(mut self, n: usize) -> Self {
        self.concurrency = n.max(1);
        self
    }

    /// Whether the checksums of the game files that are already there are
    /// compared (the default). Without it, a file that is there and has
    /// the right size is taken as it is. The version JSON and the asset
    /// index are always compared, because that is also how a new one from
    /// Mojang is noticed, and so is every file that is downloaded.
    pub fn verify_files(mut self, verify: bool) -> Self {
        self.verify_files = verify;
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
    ) -> Result<(VersionManifest, crate::versions::ManifestSource), VersionsError> {
        self.repository().manifest()
    }

    /// The machine libraries and arguments are chosen for.
    pub fn environment(&self) -> &Environment {
        &self.env
    }

    /// The installed version `id` merged with its parents, from the files
    /// on disk only (nothing is downloaded, no overrides applied).
    pub fn installed_version(&self, id: &str) -> Result<VersionJson, InstallError> {
        Ok(self.repository().resolve(id, None)?.json)
    }

    /// The version `id` merged with its parents: from disk, or downloaded
    /// (version metadata only) and kept.
    pub fn version_json(&self, id: &str) -> Result<VersionJson, InstallError> {
        let repo = self.repository();
        let manifest = repo.manifest().ok().map(|(m, _)| m);
        Ok(repo.resolve(id, manifest.as_ref())?.json)
    }

    /// Versions with a JSON file on disk.
    pub fn installed_versions(&self) -> Vec<String> {
        self.repository().installed_ids()
    }

    fn downloader(&self) -> Downloader {
        Downloader::new(self.client.clone())
            .concurrency(self.concurrency)
            .verify_existing(self.verify_files)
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
            Ok((m, crate::versions::ManifestSource::Remote)) => Some(m),
            Ok((m, crate::versions::ManifestSource::Cache)) => {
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
        let mut version = resolved.json;

        // Client jar, libraries and log configuration in one parallel run.
        on_event(InstallEvent::StageStarted(Stage::Libraries));
        if !self.library_overrides.is_empty() {
            let patched = self.patch_version(&mut version)?;
            for w in patch_warnings(&patched, &version) {
                on_event(InstallEvent::Warning(w));
            }
            self.check_patched(&patched, &mut version.libraries, on_event)?;
            on_event(InstallEvent::LibrariesChanged(patched.changes));
        }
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
        let libraries = crate::libraries::plan(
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
            copy_if_changed(&source_jar, &own, self.verify_files)?;
            own
        };
        on_event(InstallEvent::StageFinished(Stage::Libraries));

        on_event(InstallEvent::StageStarted(Stage::Assets));
        let index_id = version
            .asset_index_id()
            .ok_or_else(|| InstallError::NoAssetIndex(version.id.clone()))?
            .to_owned();
        let index = match &version.asset_index {
            Some(r) => match crate::assets::fetch_index(&self.client, &self.layout, r) {
                Ok(i) => i,
                Err(e) => match crate::assets::load_local_index(&self.layout, &index_id) {
                    Ok(i) => {
                        on_event(InstallEvent::Warning(format!(
                            "using local asset index: {e}"
                        )));
                        i
                    }
                    Err(_) => return Err(e.into()),
                },
            },
            None => crate::assets::load_local_index(&self.layout, &index_id)?,
        };
        let asset_tasks =
            crate::assets::plan_downloads(&index, &self.layout, &self.endpoints.assets_base_url);
        self.downloader()
            .run(asset_tasks, cancel, &|p| {
                on_event(InstallEvent::Progress(Stage::Assets, p.clone()))
            })
            .map_err(|e| InstallError::Download(Stage::Assets, e))?;
        let assets = crate::assets::materialize(&index, &index_id, &self.layout, game_dir)?;
        on_event(InstallEvent::StageFinished(Stage::Assets));

        on_event(InstallEvent::StageStarted(Stage::Natives));
        let natives_dir = self.layout.natives_dir(&version.id);
        crate::libraries::extract_natives(&libraries.natives, &natives_dir)?;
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

impl Installer {
    /// Apply the library overrides to `version`: its libraries and the
    /// JVM arguments that name library files. Nothing is downloaded and
    /// no checksum is looked up.
    pub fn patch_version(&self, version: &mut VersionJson) -> Result<Patched, InstallError> {
        let patched = crate::library_patch::patch(
            &version.libraries,
            &self.library_overrides,
            &self.endpoints.libraries_base_url,
        )?;
        version.libraries = patched.libraries.clone();
        if let Some(args) = &mut version.arguments {
            crate::library_patch::rewrite_arguments(args, &patched.moved);
        }
        Ok(patched)
    }

    /// Check the local jars the overrides use, and look up the checksum
    /// of each jar from a repository that is not downloaded yet (Maven
    /// repositories publish it next to the jar as `<jar>.sha1`).
    fn check_patched(
        &self,
        patched: &Patched,
        libraries: &mut [ferrite_meta::Library],
        on_event: &(dyn Fn(InstallEvent) + Sync),
    ) -> Result<(), InstallError> {
        for (rel, sha1) in &patched.local_files {
            let path = self.layout.library(rel);
            if !self.verify_files && path.is_file() {
                continue;
            }
            let problem = match ferrite_net::download::file_sha1(&path) {
                Ok(actual) if actual.eq_ignore_ascii_case(sha1) => continue,
                Ok(_) => {
                    "has changed since it was added (its SHA-1 differs); add it again".to_owned()
                }
                Err(e) => format!("cannot be read: {e}"),
            };
            return Err(InstallError::LocalLibrary { path, problem });
        }
        for &i in &patched.unchecked {
            let Some(artifact) = libraries[i]
                .downloads
                .as_mut()
                .and_then(|d| d.artifact.as_mut())
            else {
                continue;
            };
            let rel = artifact.path.clone().unwrap_or_default();
            if self.layout.library(&rel).is_file() {
                continue;
            }
            match self.client.get_bytes(&format!("{}.sha1", artifact.url)) {
                Ok(bytes) => match parse_sha1(&bytes) {
                    Some(sha1) => artifact.sha1 = Some(sha1),
                    None => on_event(InstallEvent::Warning(format!(
                        "the checksum published for {rel} cannot be read; downloading it unchecked"
                    ))),
                },
                Err(e) => on_event(InstallEvent::Warning(format!(
                    "no checksum for {rel} ({e}); downloading it unchecked"
                ))),
            }
        }
        Ok(())
    }
}

/// Warnings about overrides that did nothing or that will likely break
/// the launch.
pub fn patch_warnings(patched: &Patched, version: &VersionJson) -> Vec<String> {
    let mut out = Vec::new();
    for o in &patched.unmatched {
        out.push(format!(
            "library override \"{o}\" does nothing: {} has no library {}",
            version.id, o.library
        ));
    }
    for key in &patched.already_present {
        out.push(format!(
            "{key} is already a library of {}; the added one replaces it",
            version.id
        ));
    }
    if let Some(args) = &version.arguments {
        for path in crate::library_patch::named_in_arguments(args, &patched.removed) {
            out.push(format!(
                "{path} is named in the JVM arguments of {} (module path); leaving it out will most likely stop the game from starting",
                version.id
            ));
        }
    }
    out
}

/// The SHA-1 in a Maven `.sha1` file (some add the file name after it).
fn parse_sha1(bytes: &[u8]) -> Option<String> {
    let text = std::str::from_utf8(bytes).ok()?;
    let hash = text.split_whitespace().next()?;
    (hash.len() == 40 && hash.bytes().all(|b| b.is_ascii_hexdigit()))
        .then(|| hash.to_ascii_lowercase())
}

/// Copy `from` to `to` unless `to` already has the same content, or only
/// the same size when `compare_content` is off.
fn copy_if_changed(from: &Path, to: &Path, compare_content: bool) -> Result<(), InstallError> {
    let io_err = |path: &Path| {
        let path = path.to_path_buf();
        move |source| InstallError::Io { path, source }
    };
    let same = || -> std::io::Result<bool> {
        Ok(
            std::fs::metadata(to)?.len() == std::fs::metadata(from)?.len()
                && (!compare_content
                    || ferrite_net::download::file_sha1(to)?
                        == ferrite_net::download::file_sha1(from)?),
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
