//! Downloads the Java runtime a version asks for (`javaVersion.component`)
//! from the runtime index Mojang publishes for its own launcher.
//!
//! Runtimes are installed into `runtimes/<component>/<platform>/`, with a
//! marker file written last so that half-finished installs are redone.

use std::collections::BTreeMap;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use ferrite_download::{
    CancelToken, DownloadError, DownloadTask, Downloader, Progress, bytes_sha1,
};
use ferrite_net::{Client, NetError};
use ferrite_paths::{Layout, join_relative};
use serde::Deserialize;

/// Index of all runtimes, per platform and component.
pub const RUNTIME_INDEX_URL: &str = "https://piston-meta.mojang.com/v1/products/java-runtime/2ec0cc96c44e5a76b9c8b7c39df7210883d12871/all.json";

const MARKER: &str = ".ferrite-runtime";

#[derive(Debug, thiserror::Error)]
pub enum JreError {
    #[error(transparent)]
    Net(#[from] NetError),
    #[error(transparent)]
    Download(#[from] DownloadError),
    #[error("invalid runtime metadata: {0}")]
    Json(#[from] serde_json::Error),
    #[error("no Mojang Java runtime is published for this platform")]
    UnsupportedPlatform,
    #[error("runtime {component:?} is not available for {platform}")]
    UnknownComponent { component: String, platform: String },
    #[error("runtime manifest checksum mismatch")]
    Checksum,
    #[error("runtime installed but no java executable was found in {0}")]
    NoExecutable(PathBuf),
    #[error("I/O error on {path}")]
    Io {
        path: PathBuf,
        #[source]
        source: io::Error,
    },
}

/// Platform key used by the runtime index, or `None` if unsupported.
pub fn platform_key() -> Option<&'static str> {
    let os = std::env::consts::OS;
    let arch = std::env::consts::ARCH;
    Some(match (os, arch) {
        ("linux", "x86_64") => "linux",
        ("linux", "x86") => "linux-i386",
        ("macos", "x86_64") => "mac-os",
        ("macos", "aarch64") => "mac-os-arm64",
        ("windows", "x86_64") => "windows-x64",
        ("windows", "x86") => "windows-x86",
        ("windows", "aarch64") => "windows-arm64",
        _ => return None,
    })
}

#[derive(Debug, Deserialize)]
struct IndexEntry {
    manifest: ManifestRef,
    version: RuntimeVersion,
}

#[derive(Debug, Deserialize)]
struct ManifestRef {
    sha1: String,
    url: String,
}

#[derive(Debug, Deserialize)]
struct RuntimeVersion {
    name: String,
}

type RuntimeIndex = BTreeMap<String, BTreeMap<String, Vec<IndexEntry>>>;

#[derive(Debug, Deserialize)]
struct RuntimeManifest {
    files: BTreeMap<String, RuntimeFile>,
}

#[derive(Debug, Deserialize)]
#[serde(tag = "type", rename_all = "lowercase")]
enum RuntimeFile {
    Directory,
    File {
        #[serde(default)]
        executable: bool,
        downloads: FileDownloads,
    },
    Link {
        target: String,
    },
}

#[derive(Debug, Deserialize)]
struct FileDownloads {
    raw: RawDownload,
}

#[derive(Debug, Deserialize)]
struct RawDownload {
    sha1: String,
    size: u64,
    url: String,
}

pub struct RuntimeProvisioner {
    client: Client,
    layout: Layout,
    index_url: String,
    platform: Option<String>,
}

impl RuntimeProvisioner {
    pub fn new(client: Client, layout: Layout, index_url: impl Into<String>) -> Self {
        Self {
            client,
            layout,
            index_url: index_url.into(),
            platform: platform_key().map(str::to_owned),
        }
    }

    /// Override the platform key (mainly for tests).
    pub fn with_platform(mut self, platform: impl Into<String>) -> Self {
        self.platform = Some(platform.into());
        self
    }

    fn platform(&self) -> Result<&str, JreError> {
        self.platform
            .as_deref()
            .ok_or(JreError::UnsupportedPlatform)
    }

    pub fn runtime_dir(&self, component: &str) -> Result<PathBuf, JreError> {
        Ok(self.layout.runtime_dir(component, self.platform()?))
    }

    /// Java executable of an already completed install, if any.
    pub fn installed(&self, component: &str) -> Option<PathBuf> {
        let dir = self.runtime_dir(component).ok()?;
        if !dir.join(MARKER).is_file() {
            return None;
        }
        ferrite_java::executable_in_home(&dir)
    }

    /// Install `component` if needed and return its java executable.
    pub fn ensure(
        &self,
        component: &str,
        downloader: &Downloader,
        cancel: &CancelToken,
        on_progress: &(dyn Fn(&Progress) + Sync),
    ) -> Result<PathBuf, JreError> {
        let platform = self.platform()?.to_owned();
        let index: RuntimeIndex = self.client.get_json(&self.index_url)?;
        let entry = index
            .get(&platform)
            .and_then(|p| p.get(component))
            .and_then(|list| list.first())
            .ok_or_else(|| JreError::UnknownComponent {
                component: component.to_owned(),
                platform: platform.clone(),
            })?;
        let dir = self.layout.runtime_dir(component, &platform);
        let marker = dir.join(MARKER);
        let stamp = format!("{} {}", entry.version.name, entry.manifest.sha1);
        if fs::read_to_string(&marker).is_ok_and(|s| s.trim() == stamp) {
            if let Some(exe) = ferrite_java::executable_in_home(&dir) {
                return Ok(exe);
            }
        }

        let bytes = self.client.get_bytes(&entry.manifest.url)?;
        if bytes_sha1(&bytes) != entry.manifest.sha1.to_ascii_lowercase() {
            return Err(JreError::Checksum);
        }
        let manifest: RuntimeManifest = serde_json::from_slice(&bytes)?;
        let _ = fs::remove_file(&marker);

        let mut tasks = Vec::new();
        let mut links = Vec::new();
        for (path, file) in &manifest.files {
            let target = join_relative(&dir, path);
            match file {
                RuntimeFile::Directory => {
                    fs::create_dir_all(&target).map_err(|source| JreError::Io {
                        path: target.clone(),
                        source,
                    })?;
                }
                RuntimeFile::File {
                    executable,
                    downloads,
                } => tasks.push(
                    DownloadTask::new(downloads.raw.url.clone(), target)
                        .sha1(Some(downloads.raw.sha1.clone()))
                        .size(Some(downloads.raw.size))
                        .executable(*executable),
                ),
                RuntimeFile::Link {
                    target: link_target,
                } => links.push((target, link_target.clone())),
            }
        }
        downloader.run(tasks, cancel, on_progress)?;
        for (path, target) in links {
            create_link(&path, &target)?;
        }
        fs::write(&marker, stamp).map_err(|source| JreError::Io {
            path: marker.clone(),
            source,
        })?;
        ferrite_java::executable_in_home(&dir).ok_or(JreError::NoExecutable(dir))
    }
}

#[cfg(unix)]
fn create_link(path: &Path, target: &str) -> Result<(), JreError> {
    // Link targets must stay inside the runtime directory.
    if target.starts_with('/') {
        return Ok(());
    }
    let io_err = |source| JreError::Io {
        path: path.to_path_buf(),
        source,
    };
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).map_err(io_err)?;
    }
    let _ = fs::remove_file(path);
    std::os::unix::fs::symlink(target, path).map_err(io_err)
}

#[cfg(not(unix))]
fn create_link(_path: &Path, _target: &str) -> Result<(), JreError> {
    Ok(())
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use ferrite_net::memory::MemoryTransport;

    use super::*;

    #[test]
    fn installs_runtime_from_index() {
        let t = Arc::new(MemoryTransport::new());
        let java_bytes = b"#!/bin/sh\necho fake java\n".to_vec();
        let manifest = format!(
            r#"{{"files":{{
                "bin":{{"type":"directory"}},
                "bin/java":{{"type":"file","executable":true,"downloads":{{"raw":{{"sha1":"{}","size":{},"url":"http://r/java"}}}}}},
                "lib/link":{{"type":"link","target":"../bin/java"}}
            }}}}"#,
            bytes_sha1(&java_bytes),
            java_bytes.len()
        );
        let index = format!(
            r#"{{"test-platform":{{"java-runtime-delta":[{{"availability":{{}},"manifest":{{"sha1":"{}","size":1,"url":"http://r/manifest.json"}},"version":{{"name":"21.0.3","released":"x"}}}}]}}}}"#,
            bytes_sha1(manifest.as_bytes())
        );
        t.route("http://r/all.json", 200, index.into_bytes());
        t.route("http://r/manifest.json", 200, manifest.into_bytes());
        t.route("http://r/java", 200, java_bytes);

        let dir = tempfile::tempdir().unwrap();
        let client = Client::new(t.clone());
        let p =
            RuntimeProvisioner::new(client.clone(), Layout::new(dir.path()), "http://r/all.json")
                .with_platform("test-platform");
        assert!(p.installed("java-runtime-delta").is_none());
        let downloader = Downloader::new(client);
        let exe = p
            .ensure(
                "java-runtime-delta",
                &downloader,
                &CancelToken::new(),
                &|_| {},
            )
            .unwrap();
        assert!(exe.ends_with("bin/java"));
        assert_eq!(p.installed("java-runtime-delta"), Some(exe.clone()));
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_ne!(fs::metadata(&exe).unwrap().permissions().mode() & 0o111, 0);
        }
        // Second call: only the index is fetched again.
        p.ensure(
            "java-runtime-delta",
            &Downloader::new(Client::new(t.clone())),
            &CancelToken::new(),
            &|_| {},
        )
        .unwrap();
        assert_eq!(t.request_count("http://r/manifest.json"), 1);

        assert!(matches!(
            p.ensure(
                "jre-legacy",
                &Downloader::new(Client::new(t)),
                &CancelToken::new(),
                &|_| {}
            ),
            Err(JreError::UnknownComponent { .. })
        ));
    }
}
