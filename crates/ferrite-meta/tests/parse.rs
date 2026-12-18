use ferrite_meta::{Argument, ArgumentValue, VersionJson, VersionManifest, VersionType};

fn fixture(name: &str) -> Vec<u8> {
    std::fs::read(format!(
        "{}/tests/fixtures/{name}",
        env!("CARGO_MANIFEST_DIR")
    ))
    .unwrap()
}

#[test]
fn parses_manifest() {
    let m = VersionManifest::from_slice(&fixture("manifest.json")).unwrap();
    assert_eq!(m.versions.len(), 4);
    assert_eq!(m.find("b1.7.3").unwrap().kind, VersionType::OldBeta);
    assert_eq!(m.find("weird").unwrap().kind, VersionType::Other);
    assert_eq!(m.resolve_alias("latest-release"), "1.21.1");
    assert_eq!(m.resolve_alias("1.0"), "1.0");
}

#[test]
fn parses_modern_version() {
    let v = VersionJson::from_slice(&fixture("modern.json")).unwrap();
    assert_eq!(v.id, "1.21.1");
    assert_eq!(v.java_version.as_ref().unwrap().major_version, 21);
    assert_eq!(v.asset_index_id(), Some("17"));
    let args = v.arguments.as_ref().unwrap();
    assert!(matches!(&args.game[0], Argument::Plain(s) if s == "--username"));
    let conditional = args
        .game
        .iter()
        .find_map(|a| match a {
            Argument::Conditional {
                value: ArgumentValue::Many(v),
                ..
            } => Some(v.clone()),
            _ => None,
        })
        .unwrap();
    assert_eq!(conditional[0], "--width");
    assert!(v.client_download().is_some());
    assert!(v.logging.as_ref().unwrap().client.is_some());
}

#[test]
fn parses_legacy_version() {
    let v = VersionJson::from_slice(&fixture("legacy.json")).unwrap();
    assert!(v.arguments.is_none());
    assert!(v.minecraft_arguments.is_some());
    let natives = v.libraries[0].natives.as_ref().unwrap();
    assert_eq!(natives["linux"], "natives-linux");
    assert_eq!(
        v.libraries[0].extract.as_ref().unwrap().exclude,
        ["META-INF/"]
    );
}

#[test]
fn merges_child_onto_parent() {
    let parent = VersionJson::from_slice(&fixture("modern.json")).unwrap();
    let child = VersionJson::from_slice(&fixture("fabric-child.json")).unwrap();
    let parent_libs = parent.libraries.len();
    let merged = child.merge_onto(parent).unwrap();
    assert_eq!(merged.id, "fabric-loader-0.16.0-1.21.1");
    assert_eq!(merged.inherits_from, None);
    assert_eq!(
        merged.main_class.as_deref(),
        Some("net.fabricmc.loader.impl.launch.knot.KnotClient")
    );
    assert_eq!(merged.libraries.len(), parent_libs + 1);
    assert_eq!(
        merged.libraries[0].name,
        "net.fabricmc:fabric-loader:0.16.0"
    );
    assert_eq!(merged.jar_version(), "1.21.1");
    assert_eq!(merged.asset_index_id(), Some("17"));
    let jvm = &merged.arguments.as_ref().unwrap().jvm;
    assert!(matches!(jvm.last().unwrap(), Argument::Plain(s) if s.starts_with("-DFabricMcEmu")));
}

#[test]
fn merge_rejects_wrong_parent() {
    let parent = VersionJson::from_slice(&fixture("legacy.json")).unwrap();
    let child = VersionJson::from_slice(&fixture("fabric-child.json")).unwrap();
    assert!(child.merge_onto(parent).is_err());
}

#[test]
fn round_trips() {
    let v = VersionJson::from_slice(&fixture("modern.json")).unwrap();
    let again = VersionJson::from_slice(&serde_json::to_vec(&v).unwrap()).unwrap();
    assert_eq!(v, again);
}
