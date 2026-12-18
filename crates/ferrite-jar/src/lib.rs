//! Reading jar files: listing and reading entries, extracting them, and
//! reading `Main-Class` from `META-INF/MANIFEST.MF`.
//!
//! A jar is read from a file ([`Jar::open`]) or from memory
//! ([`Jar::from_bytes`]), the latter for jars nested inside other jars.

use std::fs::{self, File};
use std::io::{self, Cursor, Read, Seek};
use std::path::{Path, PathBuf};

#[derive(Debug, thiserror::Error)]
pub enum JarError {
    #[error("I/O error on {path}")]
    Io {
        path: PathBuf,
        #[source]
        source: io::Error,
    },
    #[error("{path} is not a readable jar: {message}")]
    Zip { path: PathBuf, message: String },
    #[error("{path} has no entry {entry}")]
    MissingEntry { path: PathBuf, entry: String },
    #[error("{0} has no Main-Class in its manifest")]
    NoMainClass(PathBuf),
    #[error("{path}: entry {entry} is larger than {limit} bytes")]
    TooLarge {
        path: PathBuf,
        entry: String,
        limit: u64,
    },
}

/// An open jar. `R` is where its bytes come from: a [`File`] or, for a
/// jar read from inside another jar, an in-memory buffer.
pub struct Jar<R = File> {
    path: PathBuf,
    zip: zip::ZipArchive<R>,
}

impl Jar<File> {
    pub fn open(path: &Path) -> Result<Self, JarError> {
        let file = File::open(path).map_err(|source| JarError::Io {
            path: path.to_path_buf(),
            source,
        })?;
        let zip = zip::ZipArchive::new(file).map_err(|e| JarError::Zip {
            path: path.to_path_buf(),
            message: e.to_string(),
        })?;
        Ok(Self {
            path: path.to_path_buf(),
            zip,
        })
    }
}

impl Jar<Cursor<Vec<u8>>> {
    /// A jar held in memory. `path` only names it in errors (for a nested
    /// jar, something like `outer.jar!/META-INF/jars/inner.jar`).
    pub fn from_bytes(path: impl Into<PathBuf>, bytes: Vec<u8>) -> Result<Self, JarError> {
        let path = path.into();
        let zip = zip::ZipArchive::new(Cursor::new(bytes)).map_err(|e| JarError::Zip {
            path: path.clone(),
            message: e.to_string(),
        })?;
        Ok(Self { path, zip })
    }
}

impl<R: Read + Seek> Jar<R> {
    pub fn path(&self) -> &Path {
        &self.path
    }

    pub fn contains(&self, entry: &str) -> bool {
        self.zip.index_for_name(entry).is_some()
    }

    /// Names of file entries that start with `prefix`.
    pub fn files_under(&self, prefix: &str) -> Vec<String> {
        self.zip
            .file_names()
            .filter(|n| n.starts_with(prefix) && !n.ends_with('/'))
            .map(str::to_owned)
            .collect()
    }

    /// Read an entry fully.
    pub fn read(&mut self, entry: &str) -> Result<Vec<u8>, JarError> {
        self.read_limited(entry, u64::MAX)
    }

    /// Read an entry fully, refusing entries that are larger than `limit`
    /// bytes once decompressed. Use this for entries of untrusted jars,
    /// whose stated size may be wrong: reading stops at `limit` either way.
    pub fn read_limited(&mut self, entry: &str, limit: u64) -> Result<Vec<u8>, JarError> {
        let file = match self.zip.by_name(entry) {
            Ok(f) => f,
            Err(zip::result::ZipError::FileNotFound) => {
                return Err(JarError::MissingEntry {
                    path: self.path.clone(),
                    entry: entry.to_owned(),
                });
            }
            Err(e) => {
                return Err(JarError::Zip {
                    path: self.path.clone(),
                    message: e.to_string(),
                });
            }
        };
        let too_large = || JarError::TooLarge {
            path: self.path.clone(),
            entry: entry.to_owned(),
            limit,
        };
        if file.size() > limit {
            return Err(too_large());
        }
        let mut buf = Vec::with_capacity(file.size().min(16 << 20) as usize);
        file.take(limit.saturating_add(1))
            .read_to_end(&mut buf)
            .map_err(|e| JarError::Zip {
                path: self.path.clone(),
                message: e.to_string(),
            })?;
        if buf.len() as u64 > limit {
            return Err(too_large());
        }
        Ok(buf)
    }

    /// Write an entry to `dest` (atomically, creating parent directories).
    pub fn extract(&mut self, entry: &str, dest: &Path) -> Result<(), JarError> {
        let bytes = self.read(entry)?;
        let io_err = |path: &Path| {
            let path = path.to_path_buf();
            move |source| JarError::Io { path, source }
        };
        if let Some(parent) = dest.parent() {
            fs::create_dir_all(parent).map_err(io_err(parent))?;
        }
        let mut tmp = dest.as_os_str().to_owned();
        tmp.push(".ferrite-part");
        let tmp = PathBuf::from(tmp);
        fs::write(&tmp, bytes).map_err(io_err(&tmp))?;
        fs::rename(&tmp, dest).map_err(io_err(dest))
    }

    /// `Main-Class` from the manifest.
    pub fn main_class(&mut self) -> Result<String, JarError> {
        let manifest = match self.read("META-INF/MANIFEST.MF") {
            Ok(m) => m,
            Err(JarError::MissingEntry { .. }) => {
                return Err(JarError::NoMainClass(self.path.clone()));
            }
            Err(e) => return Err(e),
        };
        manifest_attribute(&String::from_utf8_lossy(&manifest), "Main-Class")
            .ok_or_else(|| JarError::NoMainClass(self.path.clone()))
    }
}

/// Value of a main-section attribute in a jar manifest, joining
/// continuation lines (lines that start with a space).
pub fn manifest_attribute(manifest: &str, name: &str) -> Option<String> {
    let mut lines: Vec<String> = Vec::new();
    for raw in manifest.lines() {
        let line = raw.trim_end_matches('\r');
        if line.is_empty() {
            // The main section ends at the first blank line.
            break;
        }
        match (line.strip_prefix(' '), lines.last_mut()) {
            (Some(rest), Some(last)) => last.push_str(rest),
            _ => lines.push(line.to_owned()),
        }
    }
    lines.iter().find_map(|l| {
        let (k, v) = l.split_once(':')?;
        k.trim()
            .eq_ignore_ascii_case(name)
            .then(|| v.trim().to_owned())
            .filter(|v| !v.is_empty())
    })
}

#[cfg(test)]
mod tests {
    use std::io::Write;

    use super::*;

    fn jar(dir: &Path, entries: &[(&str, &[u8])]) -> PathBuf {
        let path = dir.join("t.jar");
        let mut zip = zip::ZipWriter::new(File::create(&path).unwrap());
        let opts = zip::write::SimpleFileOptions::default();
        for (name, data) in entries {
            zip.start_file(*name, opts).unwrap();
            zip.write_all(data).unwrap();
        }
        zip.finish().unwrap();
        path
    }

    #[test]
    fn reads_lists_and_extracts() {
        let dir = tempfile::tempdir().unwrap();
        let path = jar(
            dir.path(),
            &[
                ("install_profile.json", b"{}"),
                ("maven/a/b/1/b-1.jar", b"lib"),
                ("maven/a/c/1/c-1.jar", b"lib2"),
            ],
        );
        let mut j = Jar::open(&path).unwrap();
        assert!(j.contains("install_profile.json"));
        let mut under = j.files_under("maven/");
        under.sort();
        assert_eq!(under, ["maven/a/b/1/b-1.jar", "maven/a/c/1/c-1.jar"]);
        assert_eq!(j.read("install_profile.json").unwrap(), b"{}");
        assert!(matches!(j.read("nope"), Err(JarError::MissingEntry { .. })));
        let out = dir.path().join("x/y/b.jar");
        j.extract("maven/a/b/1/b-1.jar", &out).unwrap();
        assert_eq!(fs::read(out).unwrap(), b"lib");
        assert!(matches!(j.main_class(), Err(JarError::NoMainClass(_))));
    }

    #[test]
    fn reads_nested_jar_from_memory_with_limits() {
        let dir = tempfile::tempdir().unwrap();
        let inner = jar(dir.path(), &[("fabric.mod.json", b"{\"id\":\"x\"}")]);
        let inner_bytes = fs::read(&inner).unwrap();
        let mut j = Jar::from_bytes("outer.jar!/inner.jar", inner_bytes).unwrap();
        assert_eq!(j.path(), Path::new("outer.jar!/inner.jar"));
        assert_eq!(
            j.read_limited("fabric.mod.json", 64).unwrap(),
            b"{\"id\":\"x\"}"
        );
        assert!(matches!(
            j.read_limited("fabric.mod.json", 3),
            Err(JarError::TooLarge { limit: 3, .. })
        ));
        assert!(matches!(
            Jar::from_bytes("bad", b"not a zip".to_vec()),
            Err(JarError::Zip { .. })
        ));
    }

    #[test]
    fn main_class_from_manifest() {
        let dir = tempfile::tempdir().unwrap();
        let path = jar(
            dir.path(),
            &[(
                "META-INF/MANIFEST.MF",
                b"Manifest-Version: 1.0\r\nMain-Class: net.neoforged.installertools.Con\r\n sole\r\n\r\nName: x\r\nMain-Class: wrong\r\n",
            )],
        );
        assert_eq!(
            Jar::open(&path).unwrap().main_class().unwrap(),
            "net.neoforged.installertools.Console"
        );
    }
}
