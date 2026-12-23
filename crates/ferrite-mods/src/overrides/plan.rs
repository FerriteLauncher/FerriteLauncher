//! Turn overrides into the entries each loader's file needs.
//!
//! - Fabric: every relation the mod declares on the other id is removed
//!   (`-depends`, `-recommends`, `-suggests`, `-conflicts`, `-breaks`).
//!   Fabric Loader does not build a load order from dependencies (mods
//!   load sorted by id, shuffled in development), so nothing else is lost.
//! - NeoForge: FancyModLoader can only drop a dependency (`-dep`, which
//!   takes its load order with it) or add a load order (`+dep`, "load
//!   after"). The dependency is dropped and the load order the mod
//!   declared on it is written back: `AFTER` as `<mod> = ["+<dep>"]`,
//!   `BEFORE` as `<dep> = ["+<mod>"]`. For that the launcher reads what
//!   the mods in the folder declare. Load orders on a mod that is not
//!   installed are left out, because FancyModLoader warns about them.

use std::collections::BTreeSet;

use crate::scan::{ModIndex, Ordering, Relation};
use ferrite_profile::ModLoader;
use ferrite_profile::dep_override::Overrides;
use serde::{Deserialize, Serialize};

use crate::overrides::{fabric, neoforge};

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

/// The entries `overrides` need for `loader`. `declared` is only read
/// for NeoForge.
pub fn plan(loader: ModLoader, overrides: &Overrides, declared: &Declared) -> Plan {
    let mut out = Plan::default();
    for o in overrides {
        let (m, d) = (o.mod_id.as_str(), o.dependency.as_str());
        match loader {
            ModLoader::Fabric => {
                for kind in fabric::KINDS {
                    out.fabric
                        .push(fabric::Entry::new(m, format!("-{kind}"), d));
                }
            }
            ModLoader::NeoForge => {
                out.neoforge.push(neoforge::Entry::remove(m, d));
                if declared.installed.contains(d) {
                    for r in declared.of(m, d) {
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
    use crate::scan::{RelationKind, VersionRange};
    use ferrite_profile::dep_override::DependencyOverride;

    use super::*;

    fn rel(kind: RelationKind, by: &str, id: &str, ordering: Ordering) -> Relation {
        Relation {
            kind,
            id: id.into(),
            range: VersionRange::Any,
            by: by.into(),
            ordering,
            side: Default::default(),
        }
    }

    fn set(items: &[(&str, &str)]) -> Overrides {
        items
            .iter()
            .map(|(m, d)| DependencyOverride::new(*m, *d).unwrap())
            .collect()
    }

    fn neo(p: &Plan) -> Vec<String> {
        p.neoforge
            .iter()
            .map(|e| format!("{}={}", e.mod_id, e.value))
            .collect()
    }

    #[test]
    fn fabric_removes_every_kind() {
        let p = plan(ModLoader::Fabric, &set(&[("a", "b")]), &Declared::default());
        let keys: Vec<_> = p.fabric.iter().map(|e| e.key.as_str()).collect();
        assert_eq!(
            keys,
            [
                "-breaks",
                "-conflicts",
                "-depends",
                "-recommends",
                "-suggests"
            ]
        );
        assert!(p.neoforge.is_empty());
        let p = plan(
            ModLoader::NeoForge,
            &set(&[("a", "b")]),
            &Declared::default(),
        );
        assert_eq!(neo(&p), ["a=-b"]);
    }

    #[test]
    fn neoforge_keeps_the_load_order() {
        let declared = Declared {
            relations: vec![
                rel(
                    RelationKind::Required,
                    "create",
                    "flywheel",
                    Ordering::After,
                ),
                rel(RelationKind::Optional, "create", "jei", Ordering::Before),
                rel(
                    RelationKind::Required,
                    "create",
                    "minecraft",
                    Ordering::None,
                ),
                rel(RelationKind::Required, "create", "gone", Ordering::After),
                rel(
                    RelationKind::Required,
                    "other",
                    "flywheel",
                    Ordering::Before,
                ),
            ],
            installed: ["flywheel", "jei", "minecraft"].map(String::from).into(),
        };
        let p = plan(
            ModLoader::NeoForge,
            &set(&[
                ("create", "flywheel"),
                ("create", "jei"),
                ("create", "minecraft"),
                ("create", "gone"),
            ]),
            &declared,
        );
        assert_eq!(
            neo(&p),
            [
                "create=-flywheel",
                "create=-gone",
                "create=-jei",
                "create=-minecraft",
                "create=+flywheel",
                "jei=+create",
            ]
        );
    }
}
