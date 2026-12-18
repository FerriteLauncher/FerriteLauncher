//! Reading jar files: listing and reading entries, extracting them, and
//! reading `Main-Class` from `META-INF/MANIFEST.MF`.

use std::fs::{self, File};
use std::io::{self, Read};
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
}

pub struct Jar {
    path: PathBuf,
    zip: zip::ZipArchive<File>,
}

impl Jar {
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
        let mut file = match self.zip.by_name(entry) {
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
        let mut buf = Vec::with_capacity(file.size() as usize);
        file.read_to_end(&mut buf).map_err(|e| JarError::Zip {
            path: self.path.clone(),
            message: e.to_string(),
        })?;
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
