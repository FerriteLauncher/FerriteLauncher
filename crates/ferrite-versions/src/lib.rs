//! Version metadata repository.
//!
//! Fetches the version manifest and version JSON files, caches them on
//! disk, verifies them against the checksums in the manifest and resolves
//! `inheritsFrom` chains into a single [`VersionJson`].

use std::fs;
use std::io;
use std::path::Path;

use ferrite_meta::{MetaError, VersionJson, VersionManifest};
use ferrite_net::download::bytes_sha1;
use ferrite_net::{Client, NetError};
use ferrite_paths::Layout;

/// Maximum `inheritsFrom` depth, to stop cycles.
const MAX_INHERITANCE_DEPTH: usize = 8;

#[derive(Debug, thiserror::Error)]
pub enum VersionsError {
    #[error(transparent)]
    Net(#[from] NetError),
    #[error(transparent)]
    Meta(#[from] MetaError),
    #[error("I/O error on {path}")]
    Io {
        path: String,
        #[source]
        source: io::Error,
    },
    #[error("version {0:?} is not installed locally and not in the version manifest")]
    UnknownVersion(String),
    #[error("checksum mismatch for version {id}: expected {expected}, got {actual}")]
    Checksum {
        id: String,
        expected: String,
        actual: String,
    },
    #[error("inheritance chain of {0:?} is too deep or cyclic")]
    InheritanceTooDeep(String),
    #[error("no version manifest available (offline and no cache): {0}")]
    NoManifest(Box<VersionsError>),
}

/// Where a manifest came from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ManifestSource {
    Remote,
    /// The remote fetch failed and the on-disk cache was used.
    Cache,
}

/// A version JSON with its inheritance chain merged.
#[derive(Debug, Clone)]
pub struct ResolvedVersion {
    pub json: VersionJson,
    /// Ids from the requested version up to the root parent.
    pub chain: Vec<String>,
}

pub struct VersionRepository {
    client: Client,
    layout: Layout,
    manifest_url: String,
}

impl VersionRepository {
    pub fn new(client: Client, layout: Layout, manifest_url: impl Into<String>) -> Self {
        Self {
            client,
            layout,
            manifest_url: manifest_url.into(),
        }
    }

    /// Fetch the manifest, falling back to the cached copy when offline.
    pub fn manifest(&self) -> Result<(VersionManifest, ManifestSource), VersionsError> {
        let cache = self.layout.manifest_cache();
        match self.client.get_bytes(&self.manifest_url) {
            Ok(bytes) => {
                let manifest = VersionManifest::from_slice(&bytes)?;
                write_file(&cache, &bytes)?;
                Ok((manifest, ManifestSource::Remote))
            }
            Err(remote_err) => match fs::read(&cache) {
                Ok(bytes) => Ok((VersionManifest::from_slice(&bytes)?, ManifestSource::Cache)),
                Err(_) => Err(VersionsError::NoManifest(Box::new(remote_err.into()))),
            },
        }
    }

    /// Ids of versions that have a JSON file on disk.
    pub fn installed_ids(&self) -> Vec<String> {
        let mut ids = Vec::new();
        if let Ok(entries) = fs::read_dir(self.layout.versions_dir()) {
            for entry in entries.flatten() {
                let id = entry.file_name().to_string_lossy().into_owned();
                if self.layout.version_json(&id).is_file() {
                    ids.push(id);
                }
            }
        }
        ids.sort();
        ids
    }

    /// Load a single version JSON (without resolving inheritance).
    ///
    /// A local copy is used when it exists and, if the manifest lists the
    /// version with a checksum, matches that checksum. Otherwise the file is
    /// downloaded, verified and cached.
    pub fn load(
        &self,
        id: &str,
        manifest: Option<&VersionManifest>,
    ) -> Result<VersionJson, VersionsError> {
        let path = self.layout.version_json(id);
        let entry = manifest.and_then(|m| m.find(id));
        let local = fs::read(&path).ok();

        if let Some(bytes) = &local {
            let valid = match entry.and_then(|e| e.sha1.as_deref()) {
                Some(expected) => bytes_sha1(bytes) == expected,
                None => true,
            };
            if valid {
                return Ok(VersionJson::from_slice(bytes)?);
            }
        }

        let Some(entry) = entry else {
            return Err(VersionsError::UnknownVersion(id.to_owned()));
        };
        let bytes = self.client.get_bytes(&entry.url)?;
        if let Some(expected) = &entry.sha1 {
            let actual = bytes_sha1(&bytes);
            if actual != *expected {
                return Err(VersionsError::Checksum {
                    id: id.to_owned(),
                    expected: expected.clone(),
                    actual,
                });
            }
        }
        let json = VersionJson::from_slice(&bytes)?;
        write_file(&path, &bytes)?;
        Ok(json)
    }

    /// Load a version and merge its whole `inheritsFrom` chain.
    pub fn resolve(
        &self,
        id: &str,
        manifest: Option<&VersionManifest>,
    ) -> Result<ResolvedVersion, VersionsError> {
        let mut chain = vec![id.to_owned()];
        let mut json = self.load(id, manifest)?;
        let mut parents = Vec::new();
        let mut next = json.inherits_from.clone();
        while let Some(parent_id) = next {
            if chain.len() > MAX_INHERITANCE_DEPTH || chain.contains(&parent_id) {
                return Err(VersionsError::InheritanceTooDeep(id.to_owned()));
            }
            let parent = self.load(&parent_id, manifest)?;
            next = parent.inherits_from.clone();
            chain.push(parent_id);
            parents.push(parent);
        }
        // Merge from the root downwards: child onto parent, repeatedly.
        if !parents.is_empty() {
            let mut merged = parents.pop().unwrap();
            while let Some(p) = parents.pop() {
                merged = p.merge_onto(merged)?;
            }
            json = json.merge_onto(merged)?;
        }
        Ok(ResolvedVersion { json, chain })
    }
}

fn write_file(path: &Path, bytes: &[u8]) -> Result<(), VersionsError> {
    let io_err = |source| VersionsError::Io {
        path: path.display().to_string(),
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
mod tests {
    use std::sync::Arc;

    use ferrite_net::memory::MemoryTransport;
    use serde_json::json;

    use super::*;

    const MANIFEST: &str = "http://meta/manifest.json";

    fn repo() -> (Arc<MemoryTransport>, VersionRepository, tempfile::TempDir) {
        let t = Arc::new(MemoryTransport::new());
        let dir = tempfile::tempdir().unwrap();
        let repo =
            VersionRepository::new(Client::new(t.clone()), Layout::new(dir.path()), MANIFEST);
        (t, repo, dir)
    }

    fn manifest_with(id: &str, url: &str, body: &[u8]) -> Vec<u8> {
        serde_json::to_vec(&json!({
            "latest": {"release": id, "snapshot": id},
            "versions": [{"id": id, "type": "release", "url": url, "sha1": bytes_sha1(body)}]
        }))
        .unwrap()
    }

    #[test]
    fn manifest_falls_back_to_cache() {
        let (t, repo, _dir) = repo();
        let body = br#"{"id":"1.0","mainClass":"M"}"#;
        t.route(
            MANIFEST,
            200,
            manifest_with("1.0", "http://meta/1.0.json", body),
        );
        let (_, src) = repo.manifest().unwrap();
        assert_eq!(src, ManifestSource::Remote);
        t.route(MANIFEST, 500, Vec::new());
        let (m, src) = repo.manifest().unwrap();
        assert_eq!(src, ManifestSource::Cache);
        assert_eq!(m.latest.release, "1.0");
    }

    #[test]
    fn no_manifest_without_cache() {
        let (_t, repo, _dir) = repo();
        assert!(matches!(repo.manifest(), Err(VersionsError::NoManifest(_))));
    }

    #[test]
    fn loads_verifies_and_caches() {
        let (t, repo, _dir) = repo();
        let body = br#"{"id":"1.0","mainClass":"M"}"#;
        t.route(
            MANIFEST,
            200,
            manifest_with("1.0", "http://meta/1.0.json", body),
        );
        t.route("http://meta/1.0.json", 200, body.to_vec());
        let (m, _) = repo.manifest().unwrap();
        let v = repo.load("1.0", Some(&m)).unwrap();
        assert_eq!(v.main_class.as_deref(), Some("M"));
        // Cached: no further request even with the manifest.
        repo.load("1.0", Some(&m)).unwrap();
        assert_eq!(t.request_count("http://meta/1.0.json"), 1);
        // And offline without a manifest.
        repo.load("1.0", None).unwrap();
        assert_eq!(repo.installed_ids(), vec!["1.0".to_owned()]);
    }

    #[test]
    fn rejects_bad_checksum() {
        let (t, repo, _dir) = repo();
        t.route(
            MANIFEST,
            200,
            manifest_with("1.0", "http://meta/1.0.json", b"expected"),
        );
        t.route("http://meta/1.0.json", 200, br#"{"id":"1.0"}"#.to_vec());
        let (m, _) = repo.manifest().unwrap();
        assert!(matches!(
            repo.load("1.0", Some(&m)),
            Err(VersionsError::Checksum { .. })
        ));
    }

    #[test]
    fn resolves_inheritance_from_local_files() {
        let (_t, repo, dir) = repo();
        let layout = Layout::new(dir.path());
        let write = |id: &str, v: serde_json::Value| {
            let p = layout.version_json(id);
            fs::create_dir_all(p.parent().unwrap()).unwrap();
            fs::write(p, serde_json::to_vec(&v).unwrap()).unwrap();
        };
        write(
            "base",
            json!({"id":"base","mainClass":"Base","assets":"a","libraries":[{"name":"g:base:1"}]}),
        );
        write(
            "mid",
            json!({"id":"mid","inheritsFrom":"base","libraries":[{"name":"g:mid:1"}]}),
        );
        write(
            "top",
            json!({"id":"top","inheritsFrom":"mid","mainClass":"Top","libraries":[{"name":"g:top:1"}]}),
        );
        let r = repo.resolve("top", None).unwrap();
        assert_eq!(r.chain, ["top", "mid", "base"]);
        assert_eq!(r.json.main_class.as_deref(), Some("Top"));
        assert_eq!(r.json.asset_index_id(), Some("a"));
        let names: Vec<_> = r.json.libraries.iter().map(|l| l.name.as_str()).collect();
        assert_eq!(names, ["g:top:1", "g:mid:1", "g:base:1"]);
        assert_eq!(r.json.jar_version(), "base");
    }

    #[test]
    fn detects_cycles() {
        let (_t, repo, dir) = repo();
        let layout = Layout::new(dir.path());
        for (id, parent) in [("a", "b"), ("b", "a")] {
            let p = layout.version_json(id);
            fs::create_dir_all(p.parent().unwrap()).unwrap();
            fs::write(p, format!(r#"{{"id":"{id}","inheritsFrom":"{parent}"}}"#)).unwrap();
        }
        assert!(matches!(
            repo.resolve("a", None),
            Err(VersionsError::InheritanceTooDeep(_))
        ));
    }
}
