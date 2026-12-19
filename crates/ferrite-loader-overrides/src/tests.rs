use std::collections::BTreeSet;

use ferrite_dep_override::{OverrideMode, Overrides};
use ferrite_mod_scan::{Ordering, Relation, RelationKind, VersionRange};

use super::*;

fn o(m: &str, d: &str) -> DependencyOverride {
    DependencyOverride::new(m, d).unwrap()
}

fn set(items: &[DependencyOverride]) -> Overrides {
    items.iter().cloned().collect()
}

/// The plan for `items` with nothing declared (enough for removals).
fn p(loader: ModLoader, items: &[DependencyOverride]) -> Plan {
    plan(loader, &set(items), &Declared::default())
}

fn read(dir: &Path, rel: &str) -> Option<String> {
    fs::read_to_string(dir.join(rel)).ok()
}

#[test]
fn nothing_to_do_writes_nothing() {
    let dir = tempfile::tempdir().unwrap();
    let r = sync(dir.path(), Some(ModLoader::Fabric), &Plan::default()).unwrap();
    assert!(r.written.is_empty());
    assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 0);
}

#[test]
fn writes_then_removes_fabric_overrides() {
    let dir = tempfile::tempdir().unwrap();
    let g = dir.path();
    let plan = p(ModLoader::Fabric, &[o("sodium", "minecraft")]);
    let r = sync(g, Some(ModLoader::Fabric), &plan).unwrap();
    assert_eq!(r.written, [fabric::FILE]);
    assert!(
        read(g, fabric::FILE)
            .unwrap()
            .contains("\"minecraft\": \"*\"")
    );
    assert_eq!(read_written(g).unwrap().fabric.len(), 5);
    assert!(read(g, STATE_FILE).unwrap().contains("\"version\": 2"));

    // Same again: nothing changes.
    let r = sync(g, Some(ModLoader::Fabric), &plan).unwrap();
    assert!(r.written.is_empty());

    let r = sync(g, Some(ModLoader::Fabric), &Plan::default()).unwrap();
    assert_eq!(r.written, [fabric::FILE]);
    assert!(!read(g, fabric::FILE).unwrap().contains("sodium"));
    assert!(!g.join(STATE_FILE).exists());
}

#[test]
fn switching_loader_moves_the_overrides() {
    let dir = tempfile::tempdir().unwrap();
    let g = dir.path();
    let both = Plan {
        fabric: p(ModLoader::Fabric, &[o("a", "b")]).fabric,
        neoforge: p(ModLoader::NeoForge, &[o("a", "b")]).neoforge,
    };
    sync(g, Some(ModLoader::Fabric), &both).unwrap();
    assert!(!g.join(neoforge::FILE).exists());
    let r = sync(g, Some(ModLoader::NeoForge), &both).unwrap();
    assert_eq!(r.written, [fabric::FILE, neoforge::FILE]);
    assert!(!read(g, fabric::FILE).unwrap().contains("\"a\""));
    assert!(read(g, neoforge::FILE).unwrap().contains("a = [\"-b\"]"));
    let state = read_written(g).unwrap();
    assert!(state.fabric.is_empty());
    assert_eq!(state.neoforge, [neoforge::Entry::remove("a", "b")]);

    // A vanilla launch in the same directory takes everything out.
    sync(g, None, &both).unwrap();
    assert!(!read(g, neoforge::FILE).unwrap().contains("-b"));
    assert!(!g.join(STATE_FILE).exists());
}

#[test]
fn any_version_keeps_the_relation_with_any_range() {
    let dir = tempfile::tempdir().unwrap();
    let g = dir.path();
    let declared = Declared {
        relations: vec![Relation {
            kind: RelationKind::Required,
            id: "flywheel".into(),
            range: VersionRange::Maven("[1.0,1.1)".into()),
            by: "create".into(),
            ordering: Ordering::After,
        }],
        installed: BTreeSet::from(["flywheel".to_owned()]),
    };
    let any: Overrides =
        [DependencyOverride::with_mode("create", "flywheel", OverrideMode::AnyVersion).unwrap()]
            .into_iter()
            .collect();

    sync(
        g,
        Some(ModLoader::Fabric),
        &plan(ModLoader::Fabric, &any, &declared),
    )
    .unwrap();
    let v: serde_json::Value = serde_json::from_str(&read(g, fabric::FILE).unwrap()).unwrap();
    assert_eq!(v["overrides"]["create"]["-depends"]["flywheel"], "*");
    assert_eq!(v["overrides"]["create"]["+depends"]["flywheel"], "*");
    assert!(v["overrides"]["create"].get("+suggests").is_none());

    sync(
        g,
        Some(ModLoader::NeoForge),
        &plan(ModLoader::NeoForge, &any, &declared),
    )
    .unwrap();
    assert!(
        read(g, neoforge::FILE)
            .unwrap()
            .contains("create = [\"-flywheel\", \"+flywheel\"]")
    );
}

#[test]
fn reads_the_first_state_format() {
    let dir = tempfile::tempdir().unwrap();
    let g = dir.path();
    fs::create_dir_all(g.join("config")).unwrap();
    fs::write(
        g.join(neoforge::FILE),
        "[dependencyOverrides]\na = [\"-b\"]\n",
    )
    .unwrap();
    fs::write(
        g.join(STATE_FILE),
        r#"{"neoforge": [{"mod": "a", "dependency": "b"}]}"#,
    )
    .unwrap();
    sync(g, Some(ModLoader::NeoForge), &Plan::default()).unwrap();
    assert!(!read(g, neoforge::FILE).unwrap().contains("-b"));
    assert!(!g.join(STATE_FILE).exists());
}

#[test]
fn leaves_entries_written_by_hand() {
    let dir = tempfile::tempdir().unwrap();
    let g = dir.path();
    fs::create_dir_all(g.join("config")).unwrap();
    fs::write(
        g.join(neoforge::FILE),
        "# kept\n[dependencyOverrides]\ncreate = [\"-jei\"]\n",
    )
    .unwrap();
    let plan = p(ModLoader::NeoForge, &[o("create", "flywheel")]);
    sync(g, Some(ModLoader::NeoForge), &plan).unwrap();
    assert!(
        read(g, neoforge::FILE)
            .unwrap()
            .contains("create = [\"-jei\", \"-flywheel\"]")
    );
    sync(g, Some(ModLoader::NeoForge), &Plan::default()).unwrap();
    let text = read(g, neoforge::FILE).unwrap();
    assert!(text.starts_with("# kept\n"));
    assert!(text.contains("create = [\"-jei\"]"));
}

#[test]
fn a_broken_file_is_not_overwritten() {
    let dir = tempfile::tempdir().unwrap();
    let g = dir.path();
    fs::create_dir_all(g.join("config")).unwrap();
    fs::write(g.join(fabric::FILE), "{ broken").unwrap();
    let err = sync(
        g,
        Some(ModLoader::Fabric),
        &p(ModLoader::Fabric, &[o("a", "b")]),
    )
    .unwrap_err();
    assert!(matches!(err, SyncError::File(_)), "{err}");
    assert_eq!(read(g, fabric::FILE).unwrap(), "{ broken");
    assert!(!g.join(STATE_FILE).exists());
}

#[cfg(unix)]
#[test]
fn symbolic_links_are_refused() {
    let dir = tempfile::tempdir().unwrap();
    let outside = tempfile::tempdir().unwrap();
    let g = dir.path();
    let plan = p(ModLoader::Fabric, &[o("a", "b")]);

    std::os::unix::fs::symlink(outside.path(), g.join("config")).unwrap();
    let err = sync(g, Some(ModLoader::Fabric), &plan).unwrap_err();
    assert!(matches!(err, SyncError::Symlink(_)), "{err}");
    assert_eq!(fs::read_dir(outside.path()).unwrap().count(), 0);

    fs::remove_file(g.join("config")).unwrap();
    fs::create_dir(g.join("config")).unwrap();
    let target = outside.path().join("target.json");
    fs::write(&target, "{}").unwrap();
    std::os::unix::fs::symlink(&target, g.join(fabric::FILE)).unwrap();
    let err = sync(g, Some(ModLoader::Fabric), &plan).unwrap_err();
    assert!(matches!(err, SyncError::Symlink(_)), "{err}");
    assert_eq!(fs::read_to_string(&target).unwrap(), "{}");
}

#[test]
fn knows_which_loader_versions_read_overrides() {
    let f = |v| reads_overrides(ModLoader::Fabric, v, None);
    assert_eq!(f("0.12.11"), Some(false));
    assert_eq!(f("0.12.12"), Some(true));
    assert_eq!(f("0.16.10"), Some(true));
    let n = |fml| reads_overrides(ModLoader::NeoForge, "21.1.77", fml);
    assert_eq!(n(Some("3.0.45")), Some(false));
    assert_eq!(n(Some("4.0.24")), Some(true));
    assert_eq!(n(Some("13.0.2")), Some(true));
    assert_eq!(n(None), None);
}
