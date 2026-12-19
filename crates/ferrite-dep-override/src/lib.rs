//! Dependency overrides: "mod `a` no longer depends on mod `b`", or
//! "mod `a` takes any version of mod `b`".
//!
//! Some mods declare requirements that are stricter than they need to
//! be (a Minecraft version range that leaves out a release the mod works
//! on, a required mod that is only needed for one feature). Both loaders
//! can be told to ignore such a declaration without changing the mod's
//! jar: Fabric Loader reads `config/fabric_loader_dependencies.json` and
//! NeoForge's FancyModLoader reads `dependencyOverrides` in
//! `config/fml.toml`. This crate holds the launcher's side of that: the
//! list of overrides and what each one asks for.
//!
//! An override has a [`OverrideMode`]:
//!
//! - [`OverrideMode::Remove`] drops every relation the mod declares on
//!   the other id: requirements, recommendations, optional mods,
//!   incompatibilities and discouraged mods, and with them any load order
//!   the mod asked for.
//! - [`OverrideMode::AnyVersion`] keeps what the mod needs or wants from
//!   the other mod (and the load order it asked for) but accepts any
//!   version of it. Incompatibilities and discouraged mods are dropped,
//!   because "incompatible with any version" would forbid the mod
//!   altogether.
//!
//! This crate does no I/O.

use std::collections::BTreeMap;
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
    #[error("{0:?} is not an override mode (remove or any-version)")]
    InvalidMode(String),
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

/// What an override does with the relations a mod declares on another.
#[derive(
    Debug, Clone, Copy, Default, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize,
)]
#[serde(rename_all = "kebab-case")]
pub enum OverrideMode {
    /// Drop them all, load order included.
    #[default]
    Remove,
    /// Keep requirements, recommendations, optional mods and the load
    /// order, with any version accepted; drop incompatibilities.
    AnyVersion,
}

impl OverrideMode {
    pub const ALL: [OverrideMode; 2] = [OverrideMode::Remove, OverrideMode::AnyVersion];

    /// The key used in files and on the command line.
    pub fn key(self) -> &'static str {
        match self {
            OverrideMode::Remove => "remove",
            OverrideMode::AnyVersion => "any-version",
        }
    }

    pub fn description(self) -> &'static str {
        match self {
            OverrideMode::Remove => "the relation is dropped, load order included",
            OverrideMode::AnyVersion => {
                "kept with any version accepted, load order included (NeoForge keeps only the \
                 load order)"
            }
        }
    }
}

impl fmt::Display for OverrideMode {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.key())
    }
}

impl std::str::FromStr for OverrideMode {
    type Err = OverrideError;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s.trim().to_ascii_lowercase().as_str() {
            "remove" => Ok(OverrideMode::Remove),
            "any-version" | "any" => Ok(OverrideMode::AnyVersion),
            _ => Err(OverrideError::InvalidMode(s.to_owned())),
        }
    }
}

fn is_remove(m: &OverrideMode) -> bool {
    *m == OverrideMode::Remove
}

/// An override of what `mod_id` declares about `dependency`.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub struct DependencyOverride {
    /// The mod whose declaration is overridden.
    #[serde(rename = "mod")]
    pub mod_id: String,
    /// The mod it names.
    pub dependency: String,
    #[serde(default, skip_serializing_if = "is_remove")]
    pub mode: OverrideMode,
}

impl DependencyOverride {
    /// A checked override that drops the relations.
    pub fn new(
        mod_id: impl Into<String>,
        dependency: impl Into<String>,
    ) -> Result<Self, OverrideError> {
        Self::with_mode(mod_id, dependency, OverrideMode::Remove)
    }

    /// A checked override with `mode`.
    pub fn with_mode(
        mod_id: impl Into<String>,
        dependency: impl Into<String>,
        mode: OverrideMode,
    ) -> Result<Self, OverrideError> {
        let o = Self {
            mod_id: mod_id.into(),
            dependency: dependency.into(),
            mode,
        };
        o.validate()?;
        Ok(o)
    }

    /// Parse `<mod>:<dependency>`, as typed on a command line, with the
    /// default mode.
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

    /// Whether it is about the same pair of mods as `other`.
    pub fn same_pair(&self, other: &DependencyOverride) -> bool {
        self.mod_id == other.mod_id && self.dependency == other.dependency
    }

    /// `<mod>:<dependency>`, without the mode.
    pub fn pair(&self) -> String {
        format!("{}:{}", self.mod_id, self.dependency)
    }
}

impl fmt::Display for DependencyOverride {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}:{}", self.mod_id, self.dependency)?;
        if self.mode == OverrideMode::AnyVersion {
            f.write_str(" (any version)")?;
        }
        Ok(())
    }
}

/// A set of overrides, in a stable order, at most one per pair of mods
/// (the last one given wins).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Overrides {
    items: Vec<DependencyOverride>,
}

impl Overrides {
    pub fn new(items: impl IntoIterator<Item = DependencyOverride>) -> Self {
        let mut by_pair: BTreeMap<(String, String), DependencyOverride> = BTreeMap::new();
        for o in items {
            by_pair.insert((o.mod_id.clone(), o.dependency.clone()), o);
        }
        Self {
            items: by_pair.into_values().collect(),
        }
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

    /// The override of what `mod_id` declares about `dependency`.
    pub fn get(&self, mod_id: &str, dependency: &str) -> Option<&DependencyOverride> {
        self.items
            .iter()
            .find(|o| o.mod_id == mod_id && o.dependency == dependency)
    }

    /// Whether any override has `mode`.
    pub fn any_with(&self, mode: OverrideMode) -> bool {
        self.items.iter().any(|o| o.mode == mode)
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

    fn any(m: &str, d: &str) -> DependencyOverride {
        DependencyOverride::with_mode(m, d, OverrideMode::AnyVersion).unwrap()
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
        assert_eq!(
            any("sodium", "minecraft").to_string(),
            "sodium:minecraft (any version)"
        );
        assert_eq!(any("a", "b").pair(), "a:b");
        assert!(any("a", "b").same_pair(&o("a", "b")));
    }

    #[test]
    fn parses_modes() {
        assert_eq!("remove".parse(), Ok(OverrideMode::Remove));
        assert_eq!("any-version".parse(), Ok(OverrideMode::AnyVersion));
        assert_eq!("Any".parse(), Ok(OverrideMode::AnyVersion));
        assert!("optional".parse::<OverrideMode>().is_err());
    }

    #[test]
    fn set_keeps_one_override_per_pair() {
        let set = Overrides::new([
            o("b", "minecraft"),
            o("a", "fabric-api"),
            o("b", "java"),
            any("a", "fabric-api"),
        ]);
        assert_eq!(set.len(), 3);
        assert_eq!(
            set.get("a", "fabric-api").unwrap().mode,
            OverrideMode::AnyVersion
        );
        assert!(set.get("fabric-api", "a").is_none());
        let pairs: Vec<_> = set.iter().map(DependencyOverride::pair).collect();
        assert_eq!(pairs, ["a:fabric-api", "b:java", "b:minecraft"]);
        assert!(set.any_with(OverrideMode::AnyVersion));
        assert!(!Overrides::new([o("a", "b")]).any_with(OverrideMode::AnyVersion));
    }

    #[test]
    fn serializes_with_short_field_names() {
        let json = serde_json::to_string(&o("a", "b")).unwrap();
        assert_eq!(json, r#"{"mod":"a","dependency":"b"}"#);
        let back: DependencyOverride = serde_json::from_str(&json).unwrap();
        assert_eq!(back, o("a", "b"));
        let json = serde_json::to_string(&any("a", "b")).unwrap();
        assert_eq!(json, r#"{"mod":"a","dependency":"b","mode":"any-version"}"#);
        let back: DependencyOverride = serde_json::from_str(&json).unwrap();
        assert_eq!(back, any("a", "b"));
    }
}
