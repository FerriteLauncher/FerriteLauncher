use crate::scan::{
    FORGE_MODS_TOML, JarError, LanguageLoader, LanguageProvider, ModEntry, NEOFORGE_MODS_TOML,
    ScannedJar,
};

use super::*;

fn entry(id: &str, version: &str) -> ModEntry {
    ModEntry {
        id: id.into(),
        version: Some(version.into()),
        name: None,
        provides: Vec::new(),
        side: Default::default(),
    }
}

fn fabric(r: &str) -> VersionRange {
    VersionRange::Fabric(vec![r.into()])
}

fn rel(kind: RelationKind, by: &str, id: &str, range: VersionRange) -> Relation {
    Relation {
        kind,
        id: id.into(),
        range,
        by: by.into(),
        ordering: Default::default(),
        side: Default::default(),
    }
}

fn jar(mods: Vec<ModEntry>, relations: Vec<Relation>) -> ScannedJar {
    ScannedJar {
        mods,
        relations,
        metadata_file: Some("fabric.mod.json"),
        ..ScannedJar::default()
    }
}

fn fabric_env() -> Environment {
    Environment {
        loader: ModLoader::Fabric,
        minecraft: Some("1.21.1".into()),
        loader_version: Some("0.16.10".into()),
        fml_version: None,
        mixin_extras: Some("0.4.1".into()),
        java: Some(21),
        side: Side::Client,
    }
}

fn kinds(report: &Report) -> Vec<(&str, Severity, &str)> {
    report
        .problems
        .iter()
        .map(|p| {
            let kind = match &p.issue {
                Issue::Missing { .. } => "missing",
                Issue::RecommendedMissing { .. } => "recommended_missing",
                Issue::OptionalMissing { .. } => "optional_missing",
                Issue::WrongVersion { .. } => "wrong_version",
                Issue::Incompatible { .. } => "incompatible",
                Issue::Discouraged { .. } => "discouraged",
                Issue::Unchecked { .. } => "unchecked",
                Issue::LibraryOnly { .. } => "library_only",
                Issue::GameVersionUnknown { .. } => "game_version_unknown",
                Issue::LanguageLoader { .. } => "language_loader",
                Issue::WrongLoader { .. } => "wrong_loader",
                Issue::ForgeMod => "forge_mod",
                Issue::NotAMod => "not_a_mod",
                Issue::Unreadable { .. } => "unreadable",
                Issue::BadDependencies { .. } => "bad_dependencies",
                Issue::Duplicate { .. } => "duplicate",
            };
            (p.file.as_str(), p.severity, kind)
        })
        .collect()
}

#[test]
fn everything_fits() {
    use RelationKind::*;
    let mut index = ModIndex::default();
    index.insert(
        "modmenu.jar",
        jar(
            vec![entry("modmenu", "11.0.3")],
            vec![
                rel(Required, "modmenu", "minecraft", fabric("~1.21")),
                rel(Required, "modmenu", "fabricloader", fabric(">=0.15")),
                rel(Required, "modmenu", "java", fabric(">=21")),
                rel(Required, "modmenu", "fabric-api", fabric("*")),
                rel(Required, "modmenu", "placeholder-api", fabric(">=2.4")),
                rel(Breaks, "modmenu", "old", fabric("*")),
            ],
        ),
    );
    let mut api = jar(vec![entry("fabric-api", "0.116.7+1.21.1")], Vec::new());
    api.bundled.push(entry("placeholder-api", "2.4.2+1.21"));
    index.insert("fabric-api.jar", api);
    let report = check(&index, &[], &fabric_env());
    assert_eq!(kinds(&report), []);
    assert!(!report.has_errors());
    assert_eq!(report.summary(), "no problems");
    assert_eq!(report.jars.len(), 2);
    assert_eq!(report.jars[0].file, "fabric-api.jar");
    assert!(report.jars[0].mods[1].bundled);
}

#[test]
fn missing_and_wrong_versions() {
    use RelationKind::*;
    let mut index = ModIndex::default();
    index.insert(
        "a.jar",
        jar(
            vec![entry("a", "1.0")],
            vec![
                rel(Required, "a", "minecraft", fabric("1.20.x")),
                rel(Required, "a", "fabricloader", fabric(">=0.17")),
                rel(Required, "a", "java", fabric(">=25")),
                rel(Required, "a", "b", fabric(">=2")),
                rel(Required, "a", "c", fabric("*")),
                rel(Recommended, "a", "d", fabric("*")),
                rel(Optional, "a", "e", fabric("*")),
                rel(Optional, "a", "b", fabric(">=5")),
            ],
        ),
    );
    index.insert("b.jar", jar(vec![entry("b", "1.5")], Vec::new()));
    let report = check(&index, &[], &fabric_env());
    let k = kinds(&report);
    assert_eq!(
        k.iter().filter(|(_, s, _)| *s == Severity::Error).count(),
        5,
        "{k:?}"
    );
    assert!(k.contains(&("a.jar", Severity::Error, "missing")));
    assert!(k.contains(&("a.jar", Severity::Warning, "recommended_missing")));
    assert!(k.contains(&("a.jar", Severity::Info, "optional_missing")));
    // Fabric does not check the version of a suggested mod.
    assert_eq!(k.len(), 7, "{k:?}");
    let messages: Vec<String> = report.problems.iter().map(Problem::message).collect();
    assert!(
        messages.contains(&"requires b >=2, but b 1.5 (b.jar) is installed".to_owned()),
        "{messages:?}"
    );
    assert!(
        messages.contains(&"requires minecraft 1.20.x, but Minecraft 1.21.1 is installed".into()),
        "{messages:?}"
    );
    assert!(report.has_errors());
    assert_eq!(report.summary(), "5 errors, 1 warning, 1 note");
}

#[test]
fn provides_and_bundled_copies_count() {
    use RelationKind::*;
    let mut index = ModIndex::default();
    index.insert(
        "a.jar",
        jar(
            vec![entry("a", "1")],
            vec![
                rel(Required, "a", "alias", fabric(">=1")),
                rel(Required, "a", "lib", fabric(">=2")),
            ],
        ),
    );
    let mut provider = entry("real", "3");
    provider.provides.push("alias".into());
    index.insert("real.jar", jar(vec![provider], Vec::new()));
    // One old and one new copy of `lib`: the new one is enough.
    let mut x = jar(vec![entry("x", "1")], Vec::new());
    x.bundled.push(entry("lib", "1.0"));
    index.insert("x.jar", x);
    let mut y = jar(vec![entry("y", "1")], Vec::new());
    y.bundled.push(entry("lib", "2.1"));
    index.insert("y.jar", y);
    assert_eq!(kinds(&check(&index, &[], &fabric_env())), []);
}

#[test]
fn only_the_bundled_copy_that_loads_is_checked() {
    use RelationKind::*;
    let old_loader = || fabric("<0.16");
    let mut index = ModIndex::default();
    // The older copy in a.jar asks for an old loader, but b.jar bundles a
    // newer copy, which is the one Fabric loads.
    let mut a = jar(
        vec![entry("a", "1.0")],
        vec![rel(Required, "base", "fabricloader", old_loader())],
    );
    a.bundled.push(entry("base", "0.4.1"));
    let mut b = jar(
        vec![entry("b", "1.0")],
        vec![rel(Required, "base", "fabricloader", fabric(">=0.16"))],
    );
    b.bundled.push(entry("base", "0.4.2"));
    // A jar's own copy wins over every bundled one.
    let mut c = jar(
        vec![entry("c", "1.0")],
        vec![rel(Required, "lib", "fabricloader", old_loader())],
    );
    c.bundled.push(entry("lib", "9.0"));
    index.insert("a.jar", a);
    index.insert("b.jar", b);
    index.insert("c.jar", c);
    index.insert("lib.jar", jar(vec![entry("lib", "1.0")], Vec::new()));
    let report = check(&index, &[], &fabric_env());
    assert!(report.problems.is_empty(), "{:?}", report.problems);

    // With the newer copy gone, the older one loads and is checked.
    index.remove("b.jar");
    let report = check(&index, &[], &fabric_env());
    assert_eq!(
        kinds(&report),
        [("a.jar", Severity::Error, "wrong_version")]
    );
}

#[test]
fn the_same_problem_of_one_jar_is_reported_once() {
    use RelationKind::*;
    let mut index = ModIndex::default();
    let mut api = jar(
        vec![entry("fabric-api", "0.116.0")],
        ["fabric-api", "fabric-api-base", "fabric-screen-api-v1"]
            .into_iter()
            .map(|by| rel(Required, by, "fabricloader", fabric(">=0.17")))
            .collect(),
    );
    api.bundled.push(entry("fabric-api-base", "0.4.42"));
    api.bundled.push(entry("fabric-screen-api-v1", "2.0.24"));
    api.relations.push(rel(
        Required,
        "fabric-screen-api-v1",
        "missing",
        fabric("*"),
    ));
    index.insert("fabric-api.jar", api);
    let report = check(&index, &[], &fabric_env());
    assert_eq!(
        kinds(&report),
        [
            ("fabric-api.jar", Severity::Error, "wrong_version"),
            ("fabric-api.jar", Severity::Error, "missing"),
        ]
    );
    let p = &report.problems[0];
    assert_eq!(p.mod_id.as_deref(), Some("fabric-api"));
    assert_eq!(p.also, ["fabric-api-base", "fabric-screen-api-v1"]);
    assert!(report.problems[1].also.is_empty());
    assert_eq!(report.summary(), "2 errors");
}

#[test]
fn incompatible_and_discouraged() {
    use RelationKind::*;
    let mut index = ModIndex::default();
    index.insert(
        "a.jar",
        jar(
            vec![entry("a", "1")],
            vec![
                rel(Breaks, "a", "b", fabric("<2")),
                rel(Breaks, "a", "c", fabric("*")),
                rel(Conflicts, "a", "d", fabric("*")),
                rel(Breaks, "a", "absent", fabric("*")),
                rel(Breaks, "a", "fabricloader", fabric("<0.16")),
            ],
        ),
    );
    index.insert("b.jar", jar(vec![entry("b", "1.9")], Vec::new()));
    index.insert("c.jar", jar(vec![entry("c", "5")], Vec::new()));
    index.insert("d.jar", jar(vec![entry("d", "5")], Vec::new()));
    let report = check(&index, &[], &fabric_env());
    assert_eq!(
        kinds(&report),
        [
            ("a.jar", Severity::Error, "incompatible"),
            ("a.jar", Severity::Error, "incompatible"),
            ("a.jar", Severity::Warning, "discouraged"),
        ]
    );
}

#[test]
fn unknown_versions_are_not_guessed() {
    use RelationKind::*;
    let mut index = ModIndex::default();
    let mut placeholder = entry("b", "1");
    placeholder.version = None;
    index.insert("b.jar", jar(vec![placeholder], Vec::new()));
    index.insert(
        "a.jar",
        jar(
            vec![entry("a", "1")],
            vec![
                rel(Required, "a", "b", fabric(">=1")),
                rel(Required, "a", "minecraft", fabric(">=1.21")),
                rel(Required, "a", "fabricloader", fabric(">=0.15")),
                rel(Required, "a", "mixinextras", fabric("*")),
            ],
        ),
    );
    let env = Environment {
        minecraft: Some("24w14a".into()),
        loader_version: None,
        ..fabric_env()
    };
    let report = check(&index, &[], &env);
    assert_eq!(
        kinds(&report),
        [
            ("Fabric Loader", Severity::Warning, "game_version_unknown"),
            ("a.jar", Severity::Warning, "unchecked"),
            ("a.jar", Severity::Warning, "unchecked"),
        ]
    );
    assert!(!report.has_errors());
}

#[test]
fn file_level_problems() {
    let mut index = ModIndex::default();
    let mut forge = jar(Vec::new(), Vec::new());
    forge.metadata_file = None;
    forge.other_loaders = vec!["NeoForge", "Forge"];
    index.insert("forge-mod.jar", forge);
    let mut plain = jar(Vec::new(), Vec::new());
    plain.metadata_file = None;
    index.insert("plain.jar", plain);
    index.insert("one.jar", jar(vec![entry("dup", "1")], Vec::new()));
    index.insert("two.jar", jar(vec![entry("dup", "2")], Vec::new()));
    let unreadable = vec![(
        "broken.jar".to_owned(),
        ScanError::Jar(JarError::Zip {
            path: "broken.jar".into(),
            message: "bad".into(),
        }),
    )];
    let report = check(&index, &unreadable, &fabric_env());
    assert_eq!(
        kinds(&report),
        [
            ("broken.jar", Severity::Error, "unreadable"),
            ("forge-mod.jar", Severity::Warning, "wrong_loader"),
            ("one.jar", Severity::Error, "duplicate"),
            ("plain.jar", Severity::Info, "not_a_mod"),
            ("two.jar", Severity::Error, "duplicate"),
        ]
    );
    assert_eq!(
        report.problems[1].message(),
        "is a mod for NeoForge / Forge, not for this loader, and will not be loaded"
    );
    assert_eq!(
        report.problems[2].message(),
        "contains mod dup, which two.jar also contains; the loader refuses two copies"
    );
}

#[test]
fn a_mod_in_a_file_that_cannot_be_read_is_not_called_missing() {
    let broken = |file: &str, ids: &[&str]| ScanError::Metadata {
        path: file.into(),
        error: crate::metadata::MetadataError::Invalid {
            file: "mods.toml",
            message: "bad".into(),
            ids: ids.iter().map(|i| (*i).to_owned()).collect(),
        },
    };
    let needs = || {
        jar(
            vec![entry("extradisks", "1")],
            vec![rel(
                RelationKind::Required,
                "extradisks",
                "refinedstorage",
                VersionRange::Maven("[2.0.0,)".into()),
            )],
        )
    };
    let env = neoforge_env("1.21.1");
    let message = |file: &str, ids: &[&str]| {
        let mut index = ModIndex::default();
        index.insert("extradisks.jar", needs());
        let unreadable = vec![(file.to_owned(), broken(file, ids))];
        index.insert_unread(file, &unreadable[0].1);
        let report = check(&index, &unreadable, &env);
        let p = report.for_file("extradisks.jar").next().unwrap();
        (p.severity, p.message())
    };
    assert_eq!(
        message("rs.jar", &["refinedstorage"]),
        (
            Severity::Warning,
            "required refinedstorage [2.0.0,) could not be checked: rs.jar seems to have it, \
             and could not be read"
                .to_owned()
        )
    );
    // Nothing tells what it is.
    assert_eq!(
        message("rs.jar", &[]),
        (
            Severity::Error,
            "requires refinedstorage [2.0.0,), which was not found; it may be in a file that \
             could not be read: rs.jar"
                .to_owned()
        )
    );
    // It is another mod.
    assert_eq!(
        message("rs.jar", &["other"]),
        (
            Severity::Error,
            "requires refinedstorage [2.0.0,), which is not installed".to_owned()
        )
    );
}

#[test]
fn dependencies_the_loader_refuses_are_told() {
    let mut index = ModIndex::default();
    let mut a = jar(vec![entry("a", "1")], Vec::new());
    a.refused.push("dependencies.a is not a list".into());
    index.insert("a.jar", a);
    let report = check(&index, &[], &neoforge_env("1.21.1"));
    assert_eq!(
        kinds(&report),
        [("a.jar", Severity::Warning, "bad_dependencies")]
    );
    assert_eq!(report.problems[0].mod_id.as_deref(), Some("a"));
}

#[test]
fn a_language_loader_can_come_from_a_library() {
    let provider = |version: &str| {
        let mut library = ScannedJar::default();
        library.language_providers.push(LanguageProvider {
            strings: vec!["other".into(), "kotori_scala".into()],
            version: Some(version.into()),
            bundled: false,
        });
        library
    };
    let mut quarry = jar(vec![entry("quarryplus", "1")], Vec::new());
    quarry.language = Some(LanguageLoader {
        name: "kotori_scala".into(),
        range: VersionRange::Maven("[5.0.0, ),[1,)".into()),
    });
    let mut index = ModIndex::default();
    index.insert("quarry.jar", quarry);
    let env = neoforge_env("1.21.1");
    let missing = [("quarry.jar", Severity::Error, "language_loader")];
    assert_eq!(kinds(&check(&index, &[], &env)), missing);
    index.insert("scala.jar", provider("6.1.1-mc26.1.2-3.9.0"));
    assert_eq!(kinds(&check(&index, &[], &env)), []);
    index.insert("scala.jar", provider("0.9"));
    let report = check(&index, &[], &env);
    assert_eq!(kinds(&report), missing);
    assert_eq!(
        report.problems[0].message(),
        "needs language loader kotori_scala [5.0.0, ),[1,), but kotori_scala 0.9 (scala.jar) \
         is installed"
    );
}

#[test]
fn newer_loaders_ignore_what_lowcodefml_asks_for() {
    let mut data = jar(vec![entry("data", "1")], Vec::new());
    data.language = Some(LanguageLoader {
        name: "lowcodefml".into(),
        range: VersionRange::Maven("[1,2)".into()),
    });
    let mut index = ModIndex::default();
    index.insert("data.jar", data);
    let mut env = neoforge_env("1.21.1");
    assert!(check(&index, &[], &env).has_errors());
    env.fml_version = Some("11.0".into());
    assert_eq!(kinds(&check(&index, &[], &env)), []);
}

#[test]
fn an_unknown_version_of_the_game_is_told_once() {
    let mut index = ModIndex::default();
    for id in ["a", "b", "c"] {
        let mut m = jar(
            vec![entry(id, "1")],
            vec![rel(
                RelationKind::Optional,
                id,
                "neoforge",
                VersionRange::Maven("[21,)".into()),
            )],
        );
        m.language = Some(LanguageLoader {
            name: "javafml".into(),
            range: VersionRange::Maven("[4,)".into()),
        });
        index.insert(format!("{id}.jar"), m);
    }
    let mut env = neoforge_env("1.21.4");
    env.fml_version = None;
    env.loader_version = None;
    let report = check(&index, &[], &env);
    assert_eq!(
        kinds(&report),
        [
            ("FancyModLoader", Severity::Warning, "game_version_unknown"),
            ("NeoForge", Severity::Info, "game_version_unknown"),
        ]
    );
    assert_eq!(
        report.problems[0].message(),
        "the installed version is not known, so what 3 mods ask of it was not checked"
    );
}

#[test]
fn fabric_uses_the_newest_mixin_extras() {
    use RelationKind::*;
    let needs = |range| {
        jar(
            vec![entry("a", "1")],
            vec![rel(Required, "a", "mixinextras", range)],
        )
    };
    let mut index = ModIndex::default();
    let mut env = fabric_env();
    index.insert("a.jar", needs(fabric(">=0.4")));
    assert_eq!(kinds(&check(&index, &[], &env)), []);
    index.insert("a.jar", needs(fabric(">=0.5")));
    let report = check(&index, &[], &env);
    assert_eq!(
        report.problems[0].message(),
        "requires mixinextras >=0.5, but MixinExtras 0.4.1 is installed"
    );
    // One nested in a mod counts when it is newer than the loader's.
    for (version, fits) in [("0.3.5", false), ("0.5.0", true)] {
        let mut b = jar(vec![entry("b", "1")], Vec::new());
        b.bundled.push(entry("mixinextras", version));
        index.insert("b.jar", b);
        assert_eq!(!check(&index, &[], &env).has_errors(), fits, "{version}");
    }
    // And then it is also the one that a mod breaks with.
    let breaks = rel(Breaks, "a", "mixinextras", fabric("<0.5"));
    index.insert("a.jar", jar(vec![entry("a", "1")], vec![breaks]));
    assert_eq!(kinds(&check(&index, &[], &env)), []);
    env.mixin_extras = None;
    assert_eq!(
        kinds(&check(&index, &[], &env)),
        [("MixinExtras", Severity::Warning, "game_version_unknown")]
    );
}

/// NeoForge 21.1.200 and 26.1.2.130 call it missing when a mod requires it,
/// and take no notice of any other relation to it.
#[test]
fn neoforge_has_mixin_extras_only_as_a_library() {
    use RelationKind::*;
    let maven = |r: &str| VersionRange::Maven(r.into());
    let a = |kind| {
        let relation = rel(kind, "a", "mixinextras", maven("[0.4,)"));
        jar(vec![entry("a", "1")], vec![relation])
    };
    let env = neoforge_env("1.21.1");
    let mut index = ModIndex::default();
    for kind in [Optional, Breaks, Conflicts] {
        index.insert("a.jar", a(kind));
        assert_eq!(kinds(&check(&index, &[], &env)), [], "{kind:?}");
    }
    index.insert("a.jar", a(Required));
    let mut b = jar(vec![entry("b", "1")], Vec::new());
    b.mixin_extras = Some("0.5.3".into());
    index.insert("b.jar", b);
    let report = check(&index, &[], &env);
    assert_eq!(kinds(&report), [("a.jar", Severity::Error, "library_only")]);
    assert_eq!(
        report.problems[0].message(),
        "requires the mod mixinextras [0.4,); NeoForge has MixinExtras 0.5.3 only as a \
         library, not as a mod, and refuses to start"
    );
    index.insert(
        "m.jar",
        jar(vec![entry("mixinextras", "0.4.1")], Vec::new()),
    );
    assert_eq!(kinds(&check(&index, &[], &env)), []);
}

fn neoforge_env(minecraft: &str) -> Environment {
    Environment {
        loader: ModLoader::NeoForge,
        minecraft: Some(minecraft.into()),
        loader_version: Some("21.1.268".into()),
        fml_version: Some("4.0.42".into()),
        mixin_extras: Some("0.5.0".into()),
        java: Some(21),
        side: Side::Client,
    }
}

fn neo_jar(mods: Vec<ModEntry>, relations: Vec<Relation>, file: &'static str) -> ScannedJar {
    ScannedJar {
        mods,
        relations,
        metadata_file: Some(file),
        language: Some(LanguageLoader {
            name: "javafml".into(),
            range: VersionRange::Maven("[4,)".into()),
        }),
        ..ScannedJar::default()
    }
}

#[test]
fn neoforge_rules() {
    use RelationKind::*;
    let maven = |r: &str| VersionRange::Maven(r.into());
    let mut index = ModIndex::default();
    index.insert(
        "jei.jar",
        neo_jar(
            vec![entry("jei", "19.21.0.247")],
            vec![
                rel(Required, "jei", "neoforge", maven("[21.1,)")),
                rel(Required, "jei", "minecraft", maven("[1.21.1,1.21.2)")),
                rel(Optional, "jei", "mezz_config", maven("[3,)")),
                rel(Optional, "jei", "absent", maven("[1,)")),
                rel(Breaks, "jei", "old", VersionRange::Any),
            ],
            NEOFORGE_MODS_TOML,
        ),
    );
    index.insert(
        "mezz.jar",
        neo_jar(
            vec![entry("mezz_config", "2.1")],
            Vec::new(),
            NEOFORGE_MODS_TOML,
        ),
    );
    let mut old_lang = neo_jar(vec![entry("needs5", "1")], Vec::new(), NEOFORGE_MODS_TOML);
    old_lang.language = Some(LanguageLoader {
        name: "javafml".into(),
        range: maven("[5,)"),
    });
    index.insert("needs5.jar", old_lang);
    index.insert(
        "forge.jar",
        neo_jar(vec![entry("forgemod", "1")], Vec::new(), FORGE_MODS_TOML),
    );
    let report = check(&index, &[], &neoforge_env("1.21.1"));
    assert_eq!(
        kinds(&report),
        [
            ("forge.jar", Severity::Warning, "forge_mod"),
            ("jei.jar", Severity::Error, "wrong_version"),
            ("jei.jar", Severity::Info, "optional_missing"),
            ("needs5.jar", Severity::Error, "language_loader"),
        ]
    );
    // Minecraft 1.20.1 NeoForge still reads mods.toml.
    let mut index = ModIndex::default();
    index.insert(
        "forge.jar",
        neo_jar(vec![entry("forgemod", "1")], Vec::new(), FORGE_MODS_TOML),
    );
    assert_eq!(kinds(&check(&index, &[], &neoforge_env("1.20.1"))), []);
}

#[test]
fn neoforge_accepts_1_21_for_1_21_1() {
    use RelationKind::*;
    let maven = |r: &str| VersionRange::Maven(r.into());
    let mut index = ModIndex::default();
    index.insert(
        "iris.jar",
        neo_jar(
            vec![entry("iris", "1.8.14")],
            vec![
                rel(Required, "iris", "minecraft", maven("[1.21,1.21.1)")),
                rel(Required, "iris", "neoforge", maven("[21.0.143,21.1)")),
            ],
            NEOFORGE_MODS_TOML,
        ),
    );
    assert_eq!(kinds(&check(&index, &[], &neoforge_env("1.21.1"))), []);
    let mut env = neoforge_env("1.21.4");
    env.loader_version = Some("21.4.1".into());
    assert_eq!(
        kinds(&check(&index, &[], &env)),
        [
            ("iris.jar", Severity::Error, "wrong_version"),
            ("iris.jar", Severity::Error, "wrong_version"),
        ]
    );
}

#[test]
fn report_serializes() {
    let mut index = ModIndex::default();
    index.insert(
        "a.jar",
        jar(
            vec![entry("a", "1")],
            vec![rel(RelationKind::Required, "a", "b", fabric(">=1"))],
        ),
    );
    let report = check(&index, &[], &fabric_env());
    let json = serde_json::to_value(&report).unwrap();
    assert_eq!(json["problems"][0]["kind"], "missing");
    assert_eq!(json["problems"][0]["severity"], "error");
    assert_eq!(json["problems"][0]["mod_id"], "a");
    assert_eq!(json["environment"]["loader"], "fabric");
}

fn ov(m: &str, d: &str) -> DependencyOverride {
    DependencyOverride::new(m, d).unwrap()
}

#[test]
fn overrides_drop_relations_like_the_loader() {
    let mut index = ModIndex::default();
    index.insert(
        "strict.jar",
        jar(
            vec![entry("strict", "1.0")],
            vec![
                rel(
                    RelationKind::Required,
                    "strict",
                    "minecraft",
                    fabric("1.21"),
                ),
                rel(RelationKind::Required, "strict", "missing-lib", fabric("*")),
                rel(RelationKind::Breaks, "strict", "other", fabric("*")),
            ],
        ),
    );
    index.insert("other.jar", jar(vec![entry("other", "2.0")], vec![]));

    let plain = check(&index, &[], &fabric_env());
    assert_eq!(plain.count(Severity::Error), 3, "{:?}", kinds(&plain));
    assert!(plain.overrides.is_empty());

    let overrides = Overrides::new([
        ov("strict", "minecraft"),
        ov("strict", "missing-lib"),
        ov("strict", "other"),
        ov("other", "nothing"),
        ov("absent", "x"),
    ]);
    let report = check_with(&index, &[], &fabric_env(), &overrides);
    assert!(report.problems.is_empty(), "{:?}", kinds(&report));

    let uses: Vec<_> = report
        .overrides
        .iter()
        .map(|u| {
            (
                u.what.to_string(),
                u.dropped.len(),
                u.mod_installed,
                u.dependency_installed,
            )
        })
        .collect();
    assert_eq!(
        uses,
        [
            ("absent:x".to_owned(), 0, false, false),
            ("other:nothing".to_owned(), 0, true, false),
            ("strict:minecraft".to_owned(), 1, true, true),
            ("strict:missing-lib".to_owned(), 1, true, false),
            ("strict:other".to_owned(), 1, true, true),
        ]
    );
    assert_eq!(report.overrides[2].dropped[0].file, "strict.jar");

    let notes: Vec<_> = report
        .overrides
        .iter()
        .map(|u| u.note(ModLoader::NeoForge))
        .collect();
    assert!(
        notes[0]
            .as_deref()
            .unwrap()
            .contains("absent is not installed")
    );
    assert!(
        notes[1]
            .as_deref()
            .unwrap()
            .contains("declares nothing about nothing")
    );
    assert_eq!(notes[2], None);
    assert!(
        notes[3]
            .as_deref()
            .unwrap()
            .contains("NeoForge warns at start")
    );
    assert_eq!(report.overrides[3].note(ModLoader::Fabric), None);
}

#[test]
fn neoforge_keeps_the_declared_load_order() {
    let mut index = ModIndex::default();
    let mut after = rel(RelationKind::Required, "strict", "lib", fabric(">=2.0"));
    after.ordering = crate::scan::Ordering::After;
    let mut gone = rel(RelationKind::Required, "strict", "gone", fabric("*"));
    gone.ordering = crate::scan::Ordering::After;
    index.insert(
        "strict.jar",
        jar(
            vec![entry("strict", "1.0")],
            vec![
                after,
                gone,
                rel(RelationKind::Required, "strict", "plain", fabric(">=2.0")),
            ],
        ),
    );
    index.insert("lib.jar", jar(vec![entry("lib", "1.0")], vec![]));
    index.insert("plain.jar", jar(vec![entry("plain", "1.0")], vec![]));
    let overrides = Overrides::new([
        ov("strict", "lib"),
        ov("strict", "gone"),
        ov("strict", "plain"),
    ]);

    let mut neo = fabric_env();
    neo.loader = ModLoader::NeoForge;
    let report = check_with(&index, &[], &neo, &overrides);
    assert!(
        report.problems.iter().all(|p| p.file != "strict.jar"),
        "{:?}",
        kinds(&report)
    );
    let effects: Vec<_> = report
        .overrides
        .iter()
        .map(|u| (u.what.dependency.as_str(), u.dropped[0].effect))
        .collect();
    assert_eq!(
        effects,
        [
            ("gone", Effect::Dropped),
            ("lib", Effect::OrderKept),
            ("plain", Effect::Dropped),
        ]
    );

    let report = check_with(&index, &[], &fabric_env(), &overrides);
    assert!(
        report
            .overrides
            .iter()
            .all(|u| u.dropped[0].effect == Effect::Dropped)
    );
}

#[test]
fn relations_of_the_other_side_are_not_checked() {
    use RelationKind::*;
    let maven = |r: &str| VersionRange::Maven(r.into());
    let side = |mut r: Relation, s: Side| {
        r.side = s;
        r
    };
    let mut index = ModIndex::default();
    index.insert(
        "a.jar",
        neo_jar(
            vec![entry("a", "1")],
            vec![
                side(
                    rel(Required, "a", "client_lib", maven("[1,)")),
                    Side::Client,
                ),
                side(
                    rel(Required, "a", "server_lib", maven("[1,)")),
                    Side::Server,
                ),
            ],
            NEOFORGE_MODS_TOML,
        ),
    );
    let missing = |env: &Environment| -> Vec<String> {
        check(&index, &[], env)
            .problems
            .iter()
            .filter_map(|p| match &p.issue {
                Issue::Missing { id, .. } => Some(id.clone()),
                _ => None,
            })
            .collect()
    };
    let client = neoforge_env("1.21.1");
    assert_eq!(missing(&client), ["client_lib"]);
    let server = Environment {
        side: Side::Server,
        ..client
    };
    assert_eq!(missing(&server), ["server_lib"]);
}
