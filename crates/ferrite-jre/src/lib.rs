//! Downloads the Java runtime a version asks for (`javaVersion.component`)
//! from the runtime index Mojang publishes for its own launcher.
//!
//! Runtimes are installed into `runtimes/<component>/<platform>/`, with a
//! marker file written last so that half-finished installs are redone.

use std::collections::BTreeMap;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use ferrite_net::download::{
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
    #[error("Mojang publishes no Java {major} runtime for {platform} (published: {})", published_list(.published))]
    NoRuntimeForMajor {
        major: u32,
        platform: String,
        published: Vec<u32>,
    },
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

fn published_list(majors: &[u32]) -> String {
    if majors.is_empty() {
        return "none".to_owned();
    }
    majors
        .iter()
        .map(|m| format!("Java {m}"))
        .collect::<Vec<_>>()
        .join(", ")
}

/// A runtime component of the index and the Java version it holds.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PublishedRuntime {
    /// Component name, e.g. `java-runtime-delta`.
    pub component: String,
    /// Version name as published, e.g. `21.0.13.1-1` or `8u202`.
    pub version: String,
    pub major: u32,
}

/// The runtimes `index` lists for `platform`: components named
/// `jre-*` or `java-runtime-*` with at least one published build.
fn published(index: &RuntimeIndex, platform: &str) -> Vec<PublishedRuntime> {
    let Some(components) = index.get(platform) else {
        return Vec::new();
    };
    components
        .iter()
        .filter(|(name, _)| name.starts_with("jre-") || name.starts_with("java-runtime-"))
        .filter_map(|(name, list)| {
            let entry = list.first()?;
            Some(PublishedRuntime {
                component: name.clone(),
                version: entry.version.name.clone(),
                major: ferrite_java::parse_major(&entry.version.name)?,
            })
        })
        .collect()
}

/// The component to use for Java `major`: snapshot components only when
/// nothing else has that version; among the rest, the newest build, and
/// on a tie the later name (Mojang names newer components later in the
/// Greek alphabet, e.g. `java-runtime-gamma` after `-beta`).
fn pick_for_major(runtimes: &[PublishedRuntime], major: u32) -> Option<&PublishedRuntime> {
    let snapshot = |r: &PublishedRuntime| r.component.contains("snapshot");
    runtimes.iter().filter(|r| r.major == major).max_by(|a, b| {
        snapshot(b)
            .cmp(&snapshot(a))
            .then_with(|| version_key(&a.version).cmp(&version_key(&b.version)))
            .then_with(|| a.component.cmp(&b.component))
    })
}

/// Numbers of a version name, for ordering builds of one major version.
fn version_key(version: &str) -> Vec<u64> {
    version
        .split(|c: char| !c.is_ascii_digit())
        .filter_map(|p| p.parse().ok())
        .collect()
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

    fn index(&self) -> Result<RuntimeIndex, JreError> {
        Ok(self.client.get_json(&self.index_url)?)
    }

    /// The runtimes Mojang publishes for this platform, sorted by Java
    /// version and component name.
    pub fn published(&self) -> Result<Vec<PublishedRuntime>, JreError> {
        let mut list = published(&self.index()?, self.platform()?);
        list.sort_by(|a, b| a.major.cmp(&b.major).then(a.component.cmp(&b.component)));
        Ok(list)
    }

    /// The component that holds Java `major` on this platform.
    pub fn component_for_major(&self, major: u32) -> Result<String, JreError> {
        let platform = self.platform()?.to_owned();
        let runtimes = published(&self.index()?, &platform);
        if let Some(r) = pick_for_major(&runtimes, major) {
            return Ok(r.component.clone());
        }
        let mut majors: Vec<u32> = runtimes.iter().map(|r| r.major).collect();
        majors.sort_unstable();
        majors.dedup();
        Err(JreError::NoRuntimeForMajor {
            major,
            platform,
            published: majors,
        })
    }

    /// Java executables of every completed install of this platform, by
    /// component name.
    pub fn installed_all(&self) -> Vec<(String, PathBuf)> {
        let Ok(platform) = self.platform() else {
            return Vec::new();
        };
        let Ok(entries) = fs::read_dir(self.layout.runtimes_dir()) else {
            return Vec::new();
        };
        let mut out: Vec<(String, PathBuf)> = entries
            .flatten()
            .filter_map(|e| {
                let component = e.file_name().to_str()?.to_owned();
                let dir = self.layout.runtime_dir(&component, platform);
                if !dir.join(MARKER).is_file() {
                    return None;
                }
                Some((component, ferrite_java::executable_in_home(&dir)?))
            })
            .collect();
        out.sort();
        out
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
        let index = self.index()?;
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
fn ferrite_java_exe() -> &'static str {
    if cfg!(windows) { "java.exe" } else { "java" }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use ferrite_net::memory::MemoryTransport;

    use super::*;

    fn index_json() -> &'static str {
        r#"{"linux":{
            "java-runtime-alpha":[{"manifest":{"sha1":"a","url":"u"},"version":{"name":"16.0.1.9.1"}}],
            "java-runtime-beta":[{"manifest":{"sha1":"a","url":"u"},"version":{"name":"17.0.8"}}],
            "java-runtime-gamma":[{"manifest":{"sha1":"a","url":"u"},"version":{"name":"17.0.21.1-1"}}],
            "java-runtime-gamma-snapshot":[{"manifest":{"sha1":"a","url":"u"},"version":{"name":"17.0.30"}}],
            "java-runtime-delta":[{"manifest":{"sha1":"a","url":"u"},"version":{"name":"21.0.13.1-1"}}],
            "java-runtime-epsilon":[],
            "jre-legacy":[{"manifest":{"sha1":"a","url":"u"},"version":{"name":"8u202"}}],
            "minecraft-java-exe":[{"manifest":{"sha1":"a","url":"u"},"version":{"name":"14"}}]
        }}"#
    }

    #[test]
    fn finds_the_component_for_a_java_version() {
        let t = Arc::new(MemoryTransport::new());
        t.route("http://r/all.json", 200, index_json().as_bytes().to_vec());
        let dir = tempfile::tempdir().unwrap();
        let p =
            RuntimeProvisioner::new(Client::new(t), Layout::new(dir.path()), "http://r/all.json")
                .with_platform("linux");
        assert_eq!(p.component_for_major(8).unwrap(), "jre-legacy");
        assert_eq!(p.component_for_major(16).unwrap(), "java-runtime-alpha");
        // Newest non-snapshot build wins over an older component and a
        // snapshot with a higher number.
        assert_eq!(p.component_for_major(17).unwrap(), "java-runtime-gamma");
        assert_eq!(p.component_for_major(21).unwrap(), "java-runtime-delta");
        // An empty component and the Windows launcher stub do not count.
        match p.component_for_major(14) {
            Err(e @ JreError::NoRuntimeForMajor { .. }) => {
                assert_eq!(
                    e.to_string(),
                    "Mojang publishes no Java 14 runtime for linux (published: Java 8, Java 16, Java 17, Java 21)"
                );
            }
            other => panic!("{other:?}"),
        }
        let majors: Vec<_> = p.published().unwrap().iter().map(|r| r.major).collect();
        assert_eq!(majors, [8, 16, 17, 17, 17, 21]);
    }

    #[test]
    fn lists_completed_installs() {
        let dir = tempfile::tempdir().unwrap();
        let layout = Layout::new(dir.path());
        let p = RuntimeProvisioner::new(
            Client::new(Arc::new(MemoryTransport::new())),
            layout.clone(),
            "http://r/all.json",
        )
        .with_platform("linux");
        for (component, done) in [("java-runtime-delta", true), ("jre-legacy", false)] {
            let home = layout.runtime_dir(component, "linux");
            fs::create_dir_all(home.join("bin")).unwrap();
            fs::write(home.join("bin").join(super::ferrite_java_exe()), "").unwrap();
            if done {
                fs::write(home.join(MARKER), "x").unwrap();
            }
        }
        let all = p.installed_all();
        assert_eq!(all.len(), 1);
        assert_eq!(all[0].0, "java-runtime-delta");
    }

    #[test]
    fn installs_runtime_from_index() {
        let t = Arc::new(MemoryTransport::new());
        let java_bytes = b"#!/bin/sh\necho fake java\n".to_vec();
        let exe_name = super::ferrite_java_exe();
        let manifest = format!(
            r#"{{"files":{{
                "bin":{{"type":"directory"}},
                "bin/{exe_name}":{{"type":"file","executable":true,"downloads":{{"raw":{{"sha1":"{}","size":{},"url":"http://r/java"}}}}}},
                "lib/link":{{"type":"link","target":"../bin/{exe_name}"}}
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
        assert!(exe.ends_with(Path::new("bin").join(exe_name)));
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
