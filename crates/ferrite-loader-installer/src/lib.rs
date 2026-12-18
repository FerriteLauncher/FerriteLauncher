//! Runs a Forge-style mod loader installer jar for the client side, the
//! way the reference installer does, without its GUI:
//!
//! 1. [`LoaderInstaller::open`] reads `install_profile.json` and the
//!    version JSON from the jar and checks them. The caller then installs
//!    the vanilla version the profile names (its client jar is an input
//!    of the processors) and picks a Java runtime.
//! 2. [`LoaderInstaller::finish`] returns at once when the same version
//!    is already installed (its version JSON is unchanged and every file
//!    the installer produces or bundles is present); otherwise it
//!    * puts every library on disk: files embedded under `maven/` in the
//!      installer are extracted, the processors' own libraries are
//!      downloaded,
//!    * extracts the data files the profile points at (binary patches),
//!    * runs the client processors, skipping the ones whose outputs are
//!      already valid; the processor that downloads Mojang's mappings is
//!      replaced by a download of the URL in the vanilla version JSON,
//!    * and finally writes `versions/<id>/<id>.json`, so a version only
//!      appears once it can start.
//!
//! The installer code itself (processors) is third-party Java code run
//! with the user's permissions, exactly as when running the installer by
//! hand.

use std::collections::BTreeMap;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use ferrite_download::{CancelToken, DownloadError, DownloadTask, Downloader, Progress, file_sha1};
use ferrite_install_profile::{DataValue, InstallProfile, ProfileError, ResolvedProcessor};
use ferrite_jar::{Jar, JarError};
use ferrite_maven::Coordinate;
use ferrite_meta::{Download, Library, MetaError, VersionJson};
use ferrite_paths::Layout;
use ferrite_processors::{ProcessorError, ProcessorEvent};

/// Directory inside installers that holds bundled maven artifacts.
const EMBEDDED_MAVEN: &str = "maven/";

#[derive(Debug, thiserror::Error)]
pub enum LoaderInstallError {
    #[error(transparent)]
    Jar(#[from] JarError),
    #[error(transparent)]
    Profile(#[from] ProfileError),
    #[error(transparent)]
    Meta(#[from] MetaError),
    #[error(transparent)]
    Processor(#[from] ProcessorError),
    #[error("downloading installer libraries failed")]
    Download(#[source] DownloadError),
    #[error("downloading the Minecraft mappings failed")]
    Mappings(#[source] DownloadError),
    #[error("installer is inconsistent: {0}")]
    Inconsistent(String),
    #[error("library {0} is neither bundled in the installer nor downloadable")]
    MissingLibrary(String),
    #[error("I/O error on {path}")]
    Io {
        path: PathBuf,
        #[source]
        source: io::Error,
    },
    #[error("cancelled")]
    Cancelled,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LoaderInstallEvent {
    /// The version was installed earlier; nothing was done.
    AlreadyInstalled,
    /// Libraries extracted from the installer.
    Extracted(usize),
    Download(Progress),
    Processor(ProcessorEvent),
}

/// An opened installer whose profile has been read and checked.
#[derive(Debug, Clone)]
pub struct OpenedInstaller {
    pub path: PathBuf,
    pub profile: InstallProfile,
    pub version: VersionJson,
    version_bytes: Vec<u8>,
}

impl OpenedInstaller {
    /// Id of the version the installer creates, e.g. `neoforge-21.1.77`.
    pub fn id(&self) -> &str {
        &self.profile.version
    }

    /// Vanilla version that must be installed before [`LoaderInstaller::finish`].
    pub fn minecraft(&self) -> &str {
        &self.profile.minecraft
    }
}

/// Files of the installed vanilla version that the processors need.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VanillaFiles {
    /// The vanilla client jar of [`OpenedInstaller::minecraft`].
    pub client_jar: PathBuf,
    /// `downloads.client_mappings` of the vanilla version JSON. When
    /// present, the installer's mappings download step is done by the
    /// launcher with this URL and checksum instead of by the installer
    /// tool, which would look the URL up in Mojang's version manifest
    /// itself (ignoring mirrors and the launcher's network settings).
    pub client_mappings: Option<Download>,
}

pub struct LoaderInstaller {
    layout: Layout,
    downloader: Downloader,
}

impl LoaderInstaller {
    pub fn new(layout: Layout, downloader: Downloader) -> Self {
        Self { layout, downloader }
    }

    /// Read and check the installer's profile and version JSON.
    pub fn open(path: &Path) -> Result<OpenedInstaller, LoaderInstallError> {
        let mut jar = Jar::open(path)?;
        let profile = InstallProfile::from_slice(&jar.read("install_profile.json")?)?;
        let version_bytes = jar.read(profile.version_json_entry())?;
        let version = VersionJson::from_slice(&version_bytes)?;
        if version.id != profile.version {
            return Err(LoaderInstallError::Inconsistent(format!(
                "profile creates {} but its version JSON is {}",
                profile.version, version.id
            )));
        }
        if version.inherits_from.as_deref() != Some(profile.minecraft.as_str()) {
            return Err(LoaderInstallError::Inconsistent(format!(
                "{} inherits from {:?}, profile says Minecraft {}",
                version.id, version.inherits_from, profile.minecraft
            )));
        }
        Ok(OpenedInstaller {
            path: path.to_path_buf(),
            profile,
            version,
            version_bytes,
        })
    }

    /// Run the client side of the installer. `vanilla` holds files of the
    /// installed vanilla version of [`OpenedInstaller::minecraft`]; `java`
    /// runs the processors.
    pub fn finish(
        &self,
        installer: &OpenedInstaller,
        vanilla: &VanillaFiles,
        java: &Path,
        cancel: &CancelToken,
        on_event: &(dyn Fn(LoaderInstallEvent) + Sync),
    ) -> Result<String, LoaderInstallError> {
        if !vanilla.client_jar.is_file() {
            return Err(LoaderInstallError::Inconsistent(format!(
                "vanilla client jar {} is missing",
                vanilla.client_jar.display()
            )));
        }
        if self.is_installed(installer) {
            on_event(LoaderInstallEvent::AlreadyInstalled);
            return Ok(installer.id().to_owned());
        }
        // An older install of the same version is being redone: take its
        // version JSON away first, so an interrupted run is not mistaken
        // for a complete one.
        let path = self.layout.version_json(installer.id());
        match fs::remove_file(&path) {
            Ok(()) => {}
            Err(e) if e.kind() == io::ErrorKind::NotFound => {}
            Err(source) => return Err(LoaderInstallError::Io { path, source }),
        }
        let mut jar = Jar::open(&installer.path)?;
        self.prepare_libraries(&mut jar, installer, cancel, on_event)?;
        if cancel.is_cancelled() {
            return Err(LoaderInstallError::Cancelled);
        }

        let work = self.layout.temp_dir().join(installer.id());
        let result =
            self.run_processors(&mut jar, installer, vanilla, java, &work, cancel, on_event);
        let _ = fs::remove_dir_all(&work);
        result?;

        let path = self.layout.version_json(installer.id());
        write_file(&path, &installer.version_bytes)?;
        Ok(installer.id().to_owned())
    }

    /// Whether an earlier [`LoaderInstaller::finish`] of this installer
    /// completed and its results are still in place: the version JSON is
    /// the one in the installer (it is written last), and every game
    /// library without a download URL (files the processors create or the
    /// installer bundles) exists. Libraries with a URL are checked and
    /// downloaded by the normal version install.
    pub fn is_installed(&self, installer: &OpenedInstaller) -> bool {
        let json = self.layout.version_json(installer.id());
        if fs::read(&json).ok().as_deref() != Some(installer.version_bytes.as_slice()) {
            return false;
        }
        installer
            .version
            .libraries
            .iter()
            .all(|lib| match library_file(lib) {
                Ok(Some(file)) if file.url.is_empty() => {
                    is_valid(&self.layout.library(&file.path), file.sha1.as_deref())
                }
                Ok(_) => true,
                Err(_) => false,
            })
    }

    fn prepare_libraries(
        &self,
        jar: &mut Jar,
        installer: &OpenedInstaller,
        cancel: &CancelToken,
        on_event: &(dyn Fn(LoaderInstallEvent) + Sync),
    ) -> Result<(), LoaderInstallError> {
        let mut extracted = 0;
        let mut tasks = Vec::new();
        // Processor libraries must be present now; game libraries that are
        // bundled are extracted, the rest is left to the normal install.
        let profile_libs = installer.profile.libraries.iter().map(|l| (l, true));
        let game_libs = installer.version.libraries.iter().map(|l| (l, false));
        for (lib, required) in profile_libs.chain(game_libs) {
            let Some(file) = library_file(lib)? else {
                continue;
            };
            let dest = self.layout.library(&file.path);
            if is_valid(&dest, file.sha1.as_deref()) {
                continue;
            }
            let entry = format!("{EMBEDDED_MAVEN}{}", file.path);
            if jar.contains(&entry) {
                jar.extract(&entry, &dest)?;
                extracted += 1;
            } else if !file.url.is_empty() {
                if required {
                    tasks.push(
                        DownloadTask::new(file.url, dest)
                            .sha1(file.sha1)
                            .size(file.size),
                    );
                }
            } else if required {
                return Err(LoaderInstallError::MissingLibrary(lib.name.clone()));
            }
        }
        on_event(LoaderInstallEvent::Extracted(extracted));
        self.downloader
            .run(tasks, cancel, &|p| {
                on_event(LoaderInstallEvent::Download(p.clone()))
            })
            .map_err(|e| match e {
                DownloadError::Cancelled => LoaderInstallError::Cancelled,
                e => LoaderInstallError::Download(e),
            })?;
        Ok(())
    }

    #[allow(clippy::too_many_arguments)]
    fn run_processors(
        &self,
        jar: &mut Jar,
        installer: &OpenedInstaller,
        vanilla: &VanillaFiles,
        java: &Path,
        work: &Path,
        cancel: &CancelToken,
        on_event: &(dyn Fn(LoaderInstallEvent) + Sync),
    ) -> Result<(), LoaderInstallError> {
        let tokens = self.tokens(jar, installer, &vanilla.client_jar, work)?;
        let processors = installer
            .profile
            .client_processors()
            .map(|p| p.resolve(&tokens, &self.layout))
            .collect::<Result<Vec<_>, _>>()?;
        let processors = self.download_mappings(
            processors,
            &installer.profile.minecraft,
            vanilla,
            cancel,
            on_event,
        )?;
        fs::create_dir_all(work).map_err(|source| LoaderInstallError::Io {
            path: work.to_path_buf(),
            source,
        })?;
        ferrite_processors::run_all(java, &processors, work, cancel, &|e| {
            on_event(LoaderInstallEvent::Processor(e))
        })?;
        Ok(())
    }

    /// Download the client mappings for every processor that would only
    /// download them, and return the processors still to run.
    fn download_mappings(
        &self,
        processors: Vec<ResolvedProcessor>,
        minecraft: &str,
        vanilla: &VanillaFiles,
        cancel: &CancelToken,
        on_event: &(dyn Fn(LoaderInstallEvent) + Sync),
    ) -> Result<Vec<ResolvedProcessor>, LoaderInstallError> {
        let Some(mappings) = &vanilla.client_mappings else {
            return Ok(processors);
        };
        let mut tasks = Vec::new();
        let mut rest = Vec::new();
        for p in processors {
            match p.mojmaps_task() {
                Some(t) if t.side == "client" && t.version == minecraft => {
                    if !is_valid(&t.output, mappings.sha1.as_deref())
                        && !tasks.iter().any(|d: &DownloadTask| d.dest == t.output)
                    {
                        tasks.push(
                            DownloadTask::new(mappings.url.clone(), t.output)
                                .sha1(mappings.sha1.clone())
                                .size(mappings.size),
                        );
                    }
                }
                _ => rest.push(p),
            }
        }
        self.downloader
            .run(tasks, cancel, &|p| {
                on_event(LoaderInstallEvent::Download(p.clone()))
            })
            .map_err(|e| match e {
                DownloadError::Cancelled => LoaderInstallError::Cancelled,
                e => LoaderInstallError::Mappings(e),
            })?;
        Ok(rest)
    }

    /// Built-in tokens plus the profile's client `data`, with installer
    /// files extracted into `work`.
    fn tokens(
        &self,
        jar: &mut Jar,
        installer: &OpenedInstaller,
        minecraft_jar: &Path,
        work: &Path,
    ) -> Result<BTreeMap<String, String>, LoaderInstallError> {
        let s = |p: &Path| p.to_string_lossy().into_owned();
        let mut t = BTreeMap::new();
        t.insert("SIDE".to_owned(), "client".to_owned());
        t.insert("MINECRAFT_JAR".to_owned(), s(minecraft_jar));
        t.insert(
            "MINECRAFT_VERSION".to_owned(),
            installer.profile.minecraft.clone(),
        );
        t.insert("ROOT".to_owned(), s(self.layout.root()));
        t.insert("INSTALLER".to_owned(), s(&installer.path));
        t.insert("LIBRARY_DIR".to_owned(), s(&self.layout.libraries_dir()));
        for (key, value) in &installer.profile.data {
            let Some(value) = &value.client else {
                continue;
            };
            let resolved = match ferrite_install_profile::classify(value)? {
                DataValue::Artifact(c) => s(&self.layout.library(&c.path())),
                DataValue::Literal(l) => l,
                DataValue::InstallerFile(entry) => {
                    let dest = ferrite_paths::join_relative(work, &entry);
                    jar.extract(&entry, &dest)?;
                    s(&dest)
                }
            };
            t.insert(key.clone(), resolved);
        }
        Ok(t)
    }
}

struct LibraryFile {
    path: String,
    url: String,
    sha1: Option<String>,
    size: Option<u64>,
}

/// The main artifact of a library entry, if it has one.
fn library_file(lib: &Library) -> Result<Option<LibraryFile>, LoaderInstallError> {
    let coord: Coordinate = lib
        .name
        .parse()
        .map_err(|_| ProfileError::Coordinate(lib.name.clone()))?;
    Ok(
        match lib.downloads.as_ref().and_then(|d| d.artifact.as_ref()) {
            Some(a) => Some(LibraryFile {
                path: a.path.clone().unwrap_or_else(|| coord.path()),
                url: a.url.clone(),
                sha1: a.sha1.clone(),
                size: a.size,
            }),
            None if lib.downloads.is_some() => None,
            None => Some(LibraryFile {
                url: lib
                    .url
                    .as_deref()
                    .map(|repo| ferrite_maven::url(repo, &coord.path()))
                    .unwrap_or_default(),
                path: coord.path(),
                sha1: lib.sha1.clone(),
                size: lib.size,
            }),
        },
    )
}

fn is_valid(path: &Path, sha1: Option<&str>) -> bool {
    path.is_file() && sha1.is_none_or(|s| file_sha1(path).is_ok_and(|a| a.eq_ignore_ascii_case(s)))
}

fn write_file(path: &Path, bytes: &[u8]) -> Result<(), LoaderInstallError> {
    let io_err = |source| LoaderInstallError::Io {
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
mod tests;
