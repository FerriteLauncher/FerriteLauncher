//! Turn overrides into the entries each loader's file needs.
//!
//! [`OverrideMode::Remove`] needs nothing but the override. For
//! [`OverrideMode::AnyVersion`] the launcher has to know what the mod
//! declares, because neither file can say "keep this relation but widen
//! its range":
//!
//! - Fabric: each requirement, recommendation and suggestion the mod
//!   declares on the other id is removed and added again with range `*`
//!   (`-depends` then `+depends`). Kinds the mod does not declare are not
//!   added, so an optional mod does not become required.
//!   Incompatibilities are removed.
//! - NeoForge: FancyModLoader can only drop a dependency (`-dep`) or add
//!   a load order (`+dep`, "load after"). The dependency is dropped and
//!   the load order the mod declared is written back: `AFTER` as
//!   `<mod> = ["+<dep>"]`, `BEFORE` as `<dep> = ["+<mod>"]`. Whether the
//!   other mod is present is no longer enforced. Load orders on a mod that
//!   is not installed are left out.

use std::collections::BTreeSet;

use ferrite_dep_override::{OverrideMode, Overrides};
use ferrite_mod_scan::{ModIndex, Ordering, Relation, RelationKind};
use ferrite_profile::ModLoader;
use serde::{Deserialize, Serialize};

use crate::{fabric, neoforge};

/// The entries the launcher writes into each loader's file.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Plan {
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub fabric: Vec<fabric::Entry>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub neoforge: Vec<neoforge::Entry>,
}

impl Plan {
    pub fn is_empty(&self) -> bool {
        self.fabric.is_empty() && self.neoforge.is_empty()
    }

    fn finish(mut self) -> Self {
        self.fabric.sort();
        self.fabric.dedup();
        // Keep the order of a mod's NeoForge list stable: removals first.
        self.neoforge.sort_by(|a, b| {
            (&a.mod_id, !a.value.starts_with('-'), &a.value).cmp(&(
                &b.mod_id,
                !b.value.starts_with('-'),
                &b.value,
            ))
        });
        self.neoforge.dedup();
        self
    }
}

/// What the mods in the folder declare, as far as the plan needs it.
#[derive(Debug, Clone, Default)]
pub struct Declared {
    pub relations: Vec<Relation>,
    /// Ids that some jar provides (own, bundled or `provides`).
    pub installed: BTreeSet<String>,
}

impl Declared {
    /// Everything the jars of `index` declare.
    pub fn from_index(index: &ModIndex) -> Self {
        let mut out = Self::default();
        for j in index.jars() {
            out.relations.extend(j.jar.relations.iter().cloned());
            out.installed.extend(j.jar.ids().map(str::to_owned));
        }
        out
    }

    fn of<'a>(&'a self, by: &'a str, id: &'a str) -> impl Iterator<Item = &'a Relation> + 'a {
        self.relations
            .iter()
            .filter(move |r| r.by == by && r.id == id)
    }
}

fn fabric_key(kind: RelationKind) -> &'static str {
    match kind {
        RelationKind::Required => "depends",
        RelationKind::Recommended => "recommends",
        RelationKind::Optional => "suggests",
        RelationKind::Conflicts => "conflicts",
        RelationKind::Breaks => "breaks",
    }
}

fn is_positive(kind: RelationKind) -> bool {
    matches!(
        kind,
        RelationKind::Required | RelationKind::Recommended | RelationKind::Optional
    )
}

/// The entries `overrides` need for `loader`. `declared` is only read
/// for [`OverrideMode::AnyVersion`].
pub fn plan(loader: ModLoader, overrides: &Overrides, declared: &Declared) -> Plan {
    let mut out = Plan::default();
    for o in overrides {
        let (m, d) = (o.mod_id.as_str(), o.dependency.as_str());
        match (loader, o.mode) {
            (ModLoader::Fabric, OverrideMode::Remove) => {
                for kind in fabric::KINDS {
                    out.fabric
                        .push(fabric::Entry::new(m, format!("-{kind}"), d));
                }
            }
            (ModLoader::Fabric, OverrideMode::AnyVersion) => {
                for kind in ["conflicts", "breaks"] {
                    out.fabric
                        .push(fabric::Entry::new(m, format!("-{kind}"), d));
                }
                for r in declared.of(m, d).filter(|r| is_positive(r.kind)) {
                    let kind = fabric_key(r.kind);
                    out.fabric
                        .push(fabric::Entry::new(m, format!("-{kind}"), d));
                    out.fabric
                        .push(fabric::Entry::new(m, format!("+{kind}"), d));
                }
            }
            (ModLoader::NeoForge, mode) => {
                out.neoforge.push(neoforge::Entry::remove(m, d));
                if mode == OverrideMode::AnyVersion && declared.installed.contains(d) {
                    for r in declared.of(m, d).filter(|r| is_positive(r.kind)) {
                        match r.ordering {
                            Ordering::After => out.neoforge.push(neoforge::Entry::after(m, d)),
                            Ordering::Before => out.neoforge.push(neoforge::Entry::after(d, m)),
                            Ordering::None => {}
                        }
                    }
                }
            }
        }
    }
    out.finish()
}

#[cfg(test)]
mod tests {
    use ferrite_dep_override::DependencyOverride;
    use ferrite_mod_scan::VersionRange;

    use super::*;

    fn rel(kind: RelationKind, by: &str, id: &str, ordering: Ordering) -> Relation {
        Relation {
            kind,
            id: id.into(),
            range: VersionRange::Any,
            by: by.into(),
            ordering,
        }
    }

    fn set(items: &[(&str, &str, OverrideMode)]) -> Overrides {
        items
            .iter()
            .map(|(m, d, mode)| DependencyOverride::with_mode(*m, *d, *mode).unwrap())
            .collect()
    }

    fn fabric_keys(p: &Plan) -> Vec<String> {
        p.fabric
            .iter()
            .map(|e| format!("{}.{}.{}", e.mod_id, e.key, e.dependency))
            .collect()
    }

    fn neo(p: &Plan) -> Vec<String> {
        p.neoforge
            .iter()
            .map(|e| format!("{}={}", e.mod_id, e.value))
            .collect()
    }

    #[test]
    fn remove_needs_nothing_declared() {
        let p = plan(
            ModLoader::Fabric,
            &set(&[("a", "b", OverrideMode::Remove)]),
            &Declared::default(),
        );
        assert_eq!(p.fabric.len(), 5);
        assert!(p.fabric.iter().all(|e| e.key.starts_with('-')));
        let p = plan(
            ModLoader::NeoForge,
            &set(&[("a", "b", OverrideMode::Remove)]),
            &Declared::default(),
        );
        assert_eq!(neo(&p), ["a=-b"]);
    }

    #[test]
    fn fabric_any_version_rewrites_only_declared_kinds() {
        let declared = Declared {
            relations: vec![
                rel(RelationKind::Required, "a", "b", Ordering::None),
                rel(RelationKind::Optional, "a", "b", Ordering::None),
                rel(RelationKind::Required, "x", "b", Ordering::None),
            ],
            installed: BTreeSet::new(),
        };
        let p = plan(
            ModLoader::Fabric,
            &set(&[("a", "b", OverrideMode::AnyVersion)]),
            &declared,
        );
        assert_eq!(
            fabric_keys(&p),
            [
                "a.+depends.b",
                "a.+suggests.b",
                "a.-breaks.b",
                "a.-conflicts.b",
                "a.-depends.b",
                "a.-suggests.b",
            ]
        );
    }

    #[test]
    fn neoforge_any_version_keeps_the_load_order() {
        let declared = Declared {
            relations: vec![
                rel(
                    RelationKind::Required,
                    "create",
                    "flywheel",
                    Ordering::After,
                ),
                rel(RelationKind::Optional, "create", "jei", Ordering::Before),
                rel(RelationKind::Breaks, "create", "old", Ordering::After),
                rel(RelationKind::Required, "create", "gone", Ordering::After),
            ],
            installed: ["flywheel", "jei", "old"].map(String::from).into(),
        };
        let p = plan(
            ModLoader::NeoForge,
            &set(&[
                ("create", "flywheel", OverrideMode::AnyVersion),
                ("create", "jei", OverrideMode::AnyVersion),
                ("create", "old", OverrideMode::AnyVersion),
                ("create", "gone", OverrideMode::AnyVersion),
            ]),
            &declared,
        );
        assert_eq!(
            neo(&p),
            [
                "create=-flywheel",
                "create=-gone",
                "create=-jei",
                "create=-old",
                "create=+flywheel",
                "jei=+create",
            ]
        );
    }
}
