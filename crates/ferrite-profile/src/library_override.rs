//! Library overrides: changes a profile makes to the libraries of the
//! game version it launches.
//!
//! A version (and a mod loader on top of it) lists the libraries it
//! needs as Maven coordinates. An override names a library by group and
//! artifact (and optionally a classifier) and says what to do with it:
//!
//! * use another **version** of it, from the repository it came from or
//!   another one,
//! * use a local **file** instead (a jar that the launcher copied into
//!   its own libraries folder),
//! * **remove** it from the classpath, or
//! * **add** a library the version does not list.
//!
//! This module only holds the data model, its validation and parsing. It
//! does no I/O and does not know the version JSON format; applying the
//! overrides to a version is `ferrite_install::library_patch`'s job.

use std::fmt;
use std::str::FromStr;

use serde::{Deserialize, Serialize};

/// Longest accepted coordinate part, in bytes.
pub const MAX_PART_LEN: usize = 128;
/// Folder, inside the launcher's libraries folder, that holds the local
/// jars of [`LibrarySource::File`].
pub const LOCAL_DIR: &str = "ferrite-local";

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum OverrideError {
    #[error(
        "invalid library {0:?} (expected group:artifact or group:artifact:classifier, e.g. org.lwjgl:lwjgl)"
    )]
    InvalidLibrary(String),
    #[error(
        "invalid library {0:?} (expected group:artifact:version or group:artifact:version:classifier)"
    )]
    InvalidCoordinate(String),
    #[error("invalid {what} {value:?} (use letters, digits, '.', '_', '-' and '+')")]
    InvalidPart { what: &'static str, value: String },
    #[error("invalid repository URL {0:?} (expected an http:// or https:// URL)")]
    InvalidRepository(String),
    #[error("invalid local library path {0:?}")]
    InvalidFile(String),
    #[error("invalid SHA-1 {0:?}")]
    InvalidSha1(String),
}

fn is_valid_part(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= MAX_PART_LEN
        && !s.starts_with('.')
        && !s.contains("..")
        && s.chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-' | '+'))
}

fn check_part(what: &'static str, value: &str) -> Result<(), OverrideError> {
    if is_valid_part(value) {
        Ok(())
    } else {
        Err(OverrideError::InvalidPart {
            what,
            value: value.to_owned(),
        })
    }
}

/// Which libraries an override acts on: `group:artifact` (every
/// classifier, e.g. the jar and its natives) or
/// `group:artifact:classifier` (only that one).
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct LibraryKey {
    pub group: String,
    pub artifact: String,
    pub classifier: Option<String>,
}

impl LibraryKey {
    pub fn new(
        group: impl Into<String>,
        artifact: impl Into<String>,
        classifier: Option<String>,
    ) -> Result<Self, OverrideError> {
        let key = Self {
            group: group.into(),
            artifact: artifact.into(),
            classifier,
        };
        key.validate()?;
        Ok(key)
    }

    pub fn validate(&self) -> Result<(), OverrideError> {
        check_part("group", &self.group)?;
        check_part("artifact", &self.artifact)?;
        if let Some(c) = &self.classifier {
            check_part("classifier", c)?;
        }
        Ok(())
    }

    /// Whether the library `group:artifact[:classifier]` (of any version)
    /// is one this key names.
    pub fn matches(&self, group: &str, artifact: &str, classifier: Option<&str>) -> bool {
        self.group == group
            && self.artifact == artifact
            && self
                .classifier
                .as_deref()
                .is_none_or(|c| Some(c) == classifier)
    }

    /// Whether this key names exactly `classifier` (no classifier on both
    /// sides counts).
    pub fn names_exactly(&self, group: &str, artifact: &str, classifier: Option<&str>) -> bool {
        self.group == group && self.artifact == artifact && self.classifier.as_deref() == classifier
    }

    /// Parse `group:artifact:version[:classifier]` into a key and a
    /// version, for adding a library.
    pub fn parse_with_version(s: &str) -> Result<(Self, String), OverrideError> {
        let parts: Vec<&str> = s.trim().split(':').collect();
        if !(3..=4).contains(&parts.len()) {
            return Err(OverrideError::InvalidCoordinate(s.to_owned()));
        }
        let key = Self::new(parts[0], parts[1], parts.get(3).map(|c| (*c).to_owned()))?;
        check_part("version", parts[2])?;
        Ok((key, parts[2].to_owned()))
    }
}

impl fmt::Display for LibraryKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}:{}", self.group, self.artifact)?;
        if let Some(c) = &self.classifier {
            write!(f, ":{c}")?;
        }
        Ok(())
    }
}

impl FromStr for LibraryKey {
    type Err = OverrideError;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        let parts: Vec<&str> = s.trim().split(':').collect();
        match parts.as_slice() {
            [g, a] => Self::new(*g, *a, None),
            [g, a, c] => Self::new(*g, *a, Some((*c).to_owned())),
            _ => Err(OverrideError::InvalidLibrary(s.to_owned())),
        }
    }
}

impl Serialize for LibraryKey {
    fn serialize<S: serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        s.collect_str(self)
    }
}

impl<'de> Deserialize<'de> for LibraryKey {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let s = String::deserialize(d)?;
        s.parse().map_err(serde::de::Error::custom)
    }
}

/// Where the jar of a replaced or added library comes from.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(untagged)]
pub enum LibrarySource {
    /// A version from a Maven repository.
    Maven {
        version: String,
        /// Repository base URL. When `None`: the repository the replaced
        /// library came from, or Mojang's library server for an added one.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        repository: Option<String>,
    },
    /// A jar in the launcher's libraries folder, under [`LOCAL_DIR`].
    File {
        /// Path relative to the libraries folder, with `/` separators.
        file: String,
        /// SHA-1 of the jar, checked before each launch.
        sha1: String,
    },
}

impl LibrarySource {
    pub fn maven(version: impl Into<String>, repository: Option<String>) -> Self {
        LibrarySource::Maven {
            version: version.into(),
            repository,
        }
    }

    pub fn validate(&self) -> Result<(), OverrideError> {
        match self {
            LibrarySource::Maven {
                version,
                repository,
            } => {
                check_part("version", version)?;
                if let Some(r) = repository {
                    check_repository(r)?;
                }
                Ok(())
            }
            LibrarySource::File { file, sha1 } => {
                if !is_valid_local_path(file) {
                    return Err(OverrideError::InvalidFile(file.clone()));
                }
                if sha1.len() != 40 || !sha1.bytes().all(|b| b.is_ascii_hexdigit()) {
                    return Err(OverrideError::InvalidSha1(sha1.clone()));
                }
                Ok(())
            }
        }
    }
}

impl fmt::Display for LibrarySource {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            LibrarySource::Maven {
                version,
                repository: None,
            } => f.write_str(version),
            LibrarySource::Maven {
                version,
                repository: Some(r),
            } => write!(f, "{version} from {r}"),
            LibrarySource::File { file, .. } => {
                write!(f, "local file {}", file.rsplit('/').next().unwrap_or(file))
            }
        }
    }
}

/// Whether `url` is accepted as a Maven repository base URL.
pub fn is_valid_repository(url: &str) -> bool {
    let rest = url
        .strip_prefix("https://")
        .or_else(|| url.strip_prefix("http://"));
    rest.is_some_and(|r| {
        !r.is_empty()
            && !r.starts_with('/')
            && url.len() <= 512
            && !url.chars().any(|c| c.is_whitespace() || c.is_control())
            && !url.contains(['?', '#', '\\'])
    })
}

fn check_repository(url: &str) -> Result<(), OverrideError> {
    if is_valid_repository(url) {
        Ok(())
    } else {
        Err(OverrideError::InvalidRepository(url.to_owned()))
    }
}

/// Whether `path` is a path [`LibrarySource::File`] may hold:
/// `ferrite-local/...` made of plain parts, ending in `.jar`.
pub fn is_valid_local_path(path: &str) -> bool {
    let mut parts = path.split('/');
    parts.next() == Some(LOCAL_DIR)
        && path.ends_with(".jar")
        && path.split('/').count() >= 3
        && parts.all(is_valid_part)
}

/// What an override does.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(tag = "action", rename_all = "lowercase")]
pub enum LibraryChange {
    /// Use another version or a local file instead of the library.
    Replace {
        #[serde(flatten)]
        source: LibrarySource,
    },
    /// Leave the library out of the classpath.
    Remove,
    /// Add a library the version does not list (at the end of the
    /// classpath).
    Add {
        #[serde(flatten)]
        source: LibrarySource,
    },
}

/// One change to the libraries of a profile's version.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub struct LibraryOverride {
    pub library: LibraryKey,
    #[serde(flatten)]
    pub change: LibraryChange,
}

impl LibraryOverride {
    pub fn replace(library: LibraryKey, source: LibrarySource) -> Self {
        Self {
            library,
            change: LibraryChange::Replace { source },
        }
    }

    pub fn remove(library: LibraryKey) -> Self {
        Self {
            library,
            change: LibraryChange::Remove,
        }
    }

    pub fn add(library: LibraryKey, source: LibrarySource) -> Self {
        Self {
            library,
            change: LibraryChange::Add { source },
        }
    }

    pub fn validate(&self) -> Result<(), OverrideError> {
        self.library.validate()?;
        match &self.change {
            LibraryChange::Remove => Ok(()),
            LibraryChange::Replace { source } | LibraryChange::Add { source } => source.validate(),
        }
    }
}

impl fmt::Display for LibraryOverride {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match &self.change {
            LibraryChange::Replace { source } => write!(f, "{} -> {source}", self.library),
            LibraryChange::Remove => write!(f, "{} removed", self.library),
            LibraryChange::Add { source } => write!(f, "{} added ({source})", self.library),
        }
    }
}

/// The overrides of a profile, at most one per library key.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct LibraryOverrides(Vec<LibraryOverride>);

impl LibraryOverrides {
    pub fn new(list: impl IntoIterator<Item = LibraryOverride>) -> Self {
        let mut out = Self::default();
        for o in list {
            out.set(o);
        }
        out
    }

    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    pub fn iter(&self) -> impl Iterator<Item = &LibraryOverride> {
        self.0.iter()
    }

    pub fn get(&self, key: &LibraryKey) -> Option<&LibraryOverride> {
        self.0.iter().find(|o| o.library == *key)
    }

    /// Set the override for its key, replacing an earlier one. Returns
    /// the one it replaced.
    pub fn set(&mut self, o: LibraryOverride) -> Option<LibraryOverride> {
        let old = self.take(&o.library);
        self.0.push(o);
        self.0.sort();
        old
    }

    /// Remove the override for `key`.
    pub fn take(&mut self, key: &LibraryKey) -> Option<LibraryOverride> {
        let i = self.0.iter().position(|o| o.library == *key)?;
        Some(self.0.remove(i))
    }

    pub fn into_vec(self) -> Vec<LibraryOverride> {
        self.0
    }
}

impl FromIterator<LibraryOverride> for LibraryOverrides {
    fn from_iter<I: IntoIterator<Item = LibraryOverride>>(iter: I) -> Self {
        Self::new(iter)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn key(s: &str) -> LibraryKey {
        s.parse().unwrap()
    }

    #[test]
    fn keys_parse_and_match() {
        let k = key("org.lwjgl:lwjgl");
        assert_eq!(k.to_string(), "org.lwjgl:lwjgl");
        assert!(k.matches("org.lwjgl", "lwjgl", None));
        assert!(k.matches("org.lwjgl", "lwjgl", Some("natives-linux")));
        assert!(!k.matches("org.lwjgl", "lwjgl-glfw", None));
        assert!(k.names_exactly("org.lwjgl", "lwjgl", None));
        assert!(!k.names_exactly("org.lwjgl", "lwjgl", Some("natives-linux")));
        let n = key("org.lwjgl:lwjgl:natives-linux");
        assert!(!n.matches("org.lwjgl", "lwjgl", None));
        assert!(n.matches("org.lwjgl", "lwjgl", Some("natives-linux")));
        for bad in [
            "", "a", "a:b:c:d", "../x:y", "a:b/c", "a: b", "a::b", ".a:b",
        ] {
            assert!(bad.parse::<LibraryKey>().is_err(), "{bad}");
        }
        let (k, v) = LibraryKey::parse_with_version("org.example:extra:1.2+build.3").unwrap();
        assert_eq!(
            (k.to_string().as_str(), v.as_str()),
            ("org.example:extra", "1.2+build.3")
        );
        assert!(LibraryKey::parse_with_version("org.example:extra").is_err());
        assert!(LibraryKey::parse_with_version("org.example:extra:..").is_err());
    }

    #[test]
    fn json_shape() {
        let list = vec![
            LibraryOverride::replace(key("org.lwjgl:lwjgl"), LibrarySource::maven("3.3.4", None)),
            LibraryOverride::replace(
                key("org.ow2.asm:asm"),
                LibrarySource::maven("9.8", Some("https://repo1.maven.org/maven2/".into())),
            ),
            LibraryOverride::replace(
                key("com.example:patched"),
                LibrarySource::File {
                    file: "ferrite-local/0123/patched.jar".into(),
                    sha1: "0123456789abcdef0123456789abcdef01234567".into(),
                },
            ),
            LibraryOverride::remove(key("org.slf4j:slf4j-api")),
            LibraryOverride::add(key("org.example:extra"), LibrarySource::maven("1.0", None)),
        ];
        let json = serde_json::to_value(&list).unwrap();
        assert_eq!(
            json,
            serde_json::json!([
                {"library": "org.lwjgl:lwjgl", "action": "replace", "version": "3.3.4"},
                {"library": "org.ow2.asm:asm", "action": "replace", "version": "9.8",
                 "repository": "https://repo1.maven.org/maven2/"},
                {"library": "com.example:patched", "action": "replace",
                 "file": "ferrite-local/0123/patched.jar",
                 "sha1": "0123456789abcdef0123456789abcdef01234567"},
                {"library": "org.slf4j:slf4j-api", "action": "remove"},
                {"library": "org.example:extra", "action": "add", "version": "1.0"}
            ])
        );
        let back: Vec<LibraryOverride> = serde_json::from_value(json).unwrap();
        assert_eq!(back, list);
        for o in &back {
            o.validate().unwrap();
        }
    }

    #[test]
    fn validation() {
        let bad_sources = [
            LibrarySource::maven("1/2", None),
            LibrarySource::maven("1.0", Some("ftp://x/".into())),
            LibrarySource::maven("1.0", Some("https://".into())),
            LibrarySource::maven("1.0", Some("https://x/?a=b".into())),
            LibrarySource::File {
                file: "../x.jar".into(),
                sha1: "0123456789abcdef0123456789abcdef01234567".into(),
            },
            LibrarySource::File {
                file: "ferrite-local/x.jar".into(),
                sha1: "0123456789abcdef0123456789abcdef01234567".into(),
            },
            LibrarySource::File {
                file: "ferrite-local/a/../x.jar".into(),
                sha1: "0123456789abcdef0123456789abcdef01234567".into(),
            },
            LibrarySource::File {
                file: "ferrite-local/a/x.jar".into(),
                sha1: "xyz".into(),
            },
        ];
        for s in bad_sources {
            assert!(
                LibraryOverride::replace(key("a:b"), s.clone())
                    .validate()
                    .is_err(),
                "{s:?}"
            );
        }
        assert!(is_valid_repository("https://maven.fabricmc.net/"));
        assert!(is_valid_repository("http://127.0.0.1:8765/maven"));
    }

    #[test]
    fn one_override_per_library() {
        let mut set = LibraryOverrides::default();
        assert!(set.set(LibraryOverride::remove(key("a:b"))).is_none());
        let old = set.set(LibraryOverride::replace(
            key("a:b"),
            LibrarySource::maven("2", None),
        ));
        assert_eq!(old, Some(LibraryOverride::remove(key("a:b"))));
        set.set(LibraryOverride::remove(key("a:b:natives-linux")));
        assert_eq!(set.iter().count(), 2);
        assert!(set.take(&key("a:b")).is_some());
        assert!(set.get(&key("a:b")).is_none());
    }
}
