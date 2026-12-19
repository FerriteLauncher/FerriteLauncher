//! Dependency overrides: "mod `a` no longer depends on mod `b`".
//!
//! Some mods declare requirements that are stricter than they need to
//! be (a Minecraft version range that leaves out a release the mod works
//! on, a required mod that is only needed for one feature). Both loaders
//! can be told to ignore such a declaration without changing the mod's
//! jar: Fabric Loader reads `config/fabric_loader_dependencies.json` and
//! NeoForge's FancyModLoader reads `dependencyOverrides` in
//! `config/fml.toml`. This crate holds the launcher's side of that: the
//! list of overrides and the question "does an override drop this
//! relation?", which the mods check asks too.
//!
//! An override drops every relation the mod declares on the other id:
//! requirements, recommendations, optional mods, incompatibilities and
//! discouraged mods. That is what NeoForge does (it filters a mod's
//! dependency list by id), and the launcher writes the same for Fabric.
//!
//! This crate does no I/O.

use std::fmt;

use serde::{Deserialize, Serialize};

/// Longest mod id accepted, as the loaders allow.
pub const MAX_ID_LEN: usize = 64;

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum OverrideError {
    #[error("{0:?} is not a mod id (1 to 64 lowercase letters, digits, '-', '_' or '.')")]
    InvalidId(String),
    #[error("a mod cannot override a dependency on itself ({0})")]
    SelfDependency(String),
    #[error("{0:?} is not of the form <mod>:<dependency>")]
    InvalidSpec(String),
}

/// Whether `id` can be a mod id for both loaders: 1 to 64 characters of
/// lowercase ASCII letters, digits, `-`, `_` and `.`.
pub fn is_valid_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= MAX_ID_LEN
        && id.bytes().all(|b| {
            b.is_ascii_lowercase() || b.is_ascii_digit() || matches!(b, b'-' | b'_' | b'.')
        })
}

/// "`mod_id` no longer depends on `dependency`": the loader ignores
/// every relation `mod_id` declares on `dependency`.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub struct DependencyOverride {
    /// The mod whose declaration is ignored.
    #[serde(rename = "mod")]
    pub mod_id: String,
    /// The mod it names.
    pub dependency: String,
}

impl DependencyOverride {
    /// A checked override.
    pub fn new(
        mod_id: impl Into<String>,
        dependency: impl Into<String>,
    ) -> Result<Self, OverrideError> {
        let o = Self {
            mod_id: mod_id.into(),
            dependency: dependency.into(),
        };
        o.validate()?;
        Ok(o)
    }

    /// Parse `<mod>:<dependency>`, as typed on a command line.
    pub fn parse(spec: &str) -> Result<Self, OverrideError> {
        let (m, d) = spec
            .split_once(':')
            .ok_or_else(|| OverrideError::InvalidSpec(spec.to_owned()))?;
        Self::new(m.trim(), d.trim())
    }

    pub fn validate(&self) -> Result<(), OverrideError> {
        for id in [&self.mod_id, &self.dependency] {
            if !is_valid_id(id) {
                return Err(OverrideError::InvalidId(id.clone()));
            }
        }
        if self.mod_id == self.dependency {
            return Err(OverrideError::SelfDependency(self.mod_id.clone()));
        }
        Ok(())
    }
}

impl fmt::Display for DependencyOverride {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}:{}", self.mod_id, self.dependency)
    }
}

/// A set of overrides, in a stable order without repeats.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Overrides {
    items: Vec<DependencyOverride>,
}

impl Overrides {
    pub fn new(items: impl IntoIterator<Item = DependencyOverride>) -> Self {
        let mut items: Vec<_> = items.into_iter().collect();
        items.sort();
        items.dedup();
        Self { items }
    }

    pub fn is_empty(&self) -> bool {
        self.items.is_empty()
    }

    pub fn len(&self) -> usize {
        self.items.len()
    }

    pub fn iter(&self) -> impl Iterator<Item = &DependencyOverride> {
        self.items.iter()
    }

    /// Whether the relation `mod_id` declares on `dependency` is ignored.
    pub fn drops(&self, mod_id: &str, dependency: &str) -> bool {
        self.items
            .iter()
            .any(|o| o.mod_id == mod_id && o.dependency == dependency)
    }

    /// The dependencies of `mod_id` that are ignored, in order.
    pub fn dropped_by<'a>(&'a self, mod_id: &'a str) -> impl Iterator<Item = &'a str> + 'a {
        self.items
            .iter()
            .filter(move |o| o.mod_id == mod_id)
            .map(|o| o.dependency.as_str())
    }

    /// The mods that have overrides, in order, once each.
    pub fn mod_ids(&self) -> Vec<&str> {
        let mut ids: Vec<&str> = self.items.iter().map(|o| o.mod_id.as_str()).collect();
        ids.dedup();
        ids
    }
}

impl<'a> IntoIterator for &'a Overrides {
    type Item = &'a DependencyOverride;
    type IntoIter = std::slice::Iter<'a, DependencyOverride>;

    fn into_iter(self) -> Self::IntoIter {
        self.items.iter()
    }
}

impl FromIterator<DependencyOverride> for Overrides {
    fn from_iter<T: IntoIterator<Item = DependencyOverride>>(iter: T) -> Self {
        Self::new(iter)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn o(m: &str, d: &str) -> DependencyOverride {
        DependencyOverride::new(m, d).unwrap()
    }

    #[test]
    fn parses_and_checks_specs() {
        assert_eq!(
            DependencyOverride::parse("create: flywheel").unwrap(),
            o("create", "flywheel")
        );
        assert_eq!(
            DependencyOverride::parse("create").unwrap_err(),
            OverrideError::InvalidSpec("create".into())
        );
        assert_eq!(
            DependencyOverride::parse("Create:flywheel").unwrap_err(),
            OverrideError::InvalidId("Create".into())
        );
        assert_eq!(
            DependencyOverride::parse("a:").unwrap_err(),
            OverrideError::InvalidId(String::new())
        );
        assert_eq!(
            DependencyOverride::parse("a:a").unwrap_err(),
            OverrideError::SelfDependency("a".into())
        );
        assert!(DependencyOverride::new("x".repeat(65), "a").is_err());
        assert_eq!(o("sodium", "minecraft").to_string(), "sodium:minecraft");
    }

    #[test]
    fn set_is_sorted_and_answers_queries() {
        let set = Overrides::new([
            o("b", "minecraft"),
            o("a", "fabric-api"),
            o("b", "java"),
            o("a", "fabric-api"),
        ]);
        assert_eq!(set.len(), 3);
        assert!(set.drops("a", "fabric-api"));
        assert!(!set.drops("fabric-api", "a"));
        assert_eq!(
            set.dropped_by("b").collect::<Vec<_>>(),
            ["java", "minecraft"]
        );
        assert_eq!(set.mod_ids(), ["a", "b"]);
    }

    #[test]
    fn serializes_with_short_field_names() {
        let json = serde_json::to_string(&o("a", "b")).unwrap();
        assert_eq!(json, r#"{"mod":"a","dependency":"b"}"#);
        let back: DependencyOverride = serde_json::from_str(&json).unwrap();
        assert_eq!(back, o("a", "b"));
    }
}
