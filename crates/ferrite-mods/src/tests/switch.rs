//! Mods that are switched off.

use super::*;
use crate::switch::{Place, place};

fn on_disk(e: &Env) -> Vec<String> {
    let mut names: Vec<String> = fs::read_dir(e.game.join("mods"))
        .unwrap()
        .map(|f| f.unwrap().file_name().into_string().unwrap())
        .collect();
    names.sort();
    names
}

fn put(e: &Env, name: &str, jar: &[u8]) {
    fs::create_dir_all(e.game.join("mods")).unwrap();
    fs::write(e.mod_file(name), jar).unwrap();
}

fn s(files: &[&str]) -> Vec<String> {
    files.iter().map(|f| (*f).to_owned()).collect()
}

fn apply(e: &Env, plan: &InstallPlan) {
    e.manager.apply(plan, &CancelToken::new(), &|_| {}).unwrap();
}

/// A needs LIB, by its source and by its jar.
fn app_and_lib() -> Env {
    let e = env();
    e.fake.project("A", "Alpha");
    e.fake.project("LIB", "Lib");
    let needs_lib = [("LIB", DependencyKind::Required)];
    let app = fabric_jar("alpha", "1", &[("lib", "*")], &[]);
    e.jar_version(&e.fake, "A", "a1", &needs_lib, app);
    e.jar_version(&e.fake, "LIB", "l1", &[], fabric_jar("lib", "1", &[], &[]));
    e.install("A").unwrap();
    e
}

#[test]
fn a_mod_goes_off_and_on_again() {
    let e = app_and_lib();
    let files = s(&["A-a1.jar"]);
    assert_eq!(e.manager.switch(&files, false).unwrap(), files);
    assert_eq!(on_disk(&e), ["A-a1.jar.disabled", "LIB-l1.jar"]);
    // The record stays, and says it when it is read.
    let manifest = e.manager.manifest().unwrap();
    assert!(manifest.get(ModSource::Modrinth, "A").unwrap().off);
    assert!(!manifest.get(ModSource::Modrinth, "LIB").unwrap().off);
    let text = fs::read_to_string(e.manager.manifest_path()).unwrap();
    assert!(!text.contains("\"off\""), "{text}");
    assert!(e.manager.untracked_files().unwrap().is_empty());
    assert!(e.manager.untracked_off_files().unwrap().is_empty());
    // Again changes nothing.
    assert!(e.manager.switch(&files, false).unwrap().is_empty());
    assert_eq!(e.manager.switch(&files, true).unwrap(), files);
    assert_eq!(on_disk(&e), ["A-a1.jar", "LIB-l1.jar"]);
}

#[test]
fn jars_added_by_hand_go_off_too() {
    let e = env();
    put(&e, "own.jar", b"x");
    put(&e, "other.jar.disabled", b"from another launcher");
    e.manager.switch(&s(&["own.jar"]), false).unwrap();
    assert!(e.manager.untracked_files().unwrap().is_empty());
    let off = e.manager.untracked_off_files().unwrap();
    assert_eq!(off, ["other.jar", "own.jar"]);
}

#[test]
fn nothing_is_overwritten_and_all_or_none_changes() {
    let e = env();
    for (name, body) in [("a.jar", "a"), ("b.jar", "b"), ("b.jar.disabled", "b 2")] {
        put(&e, name, body.as_bytes());
    }
    let error = e.manager.switch(&s(&["a.jar", "b.jar"]), false);
    assert!(
        matches!(error, Err(ModsError::FileConflict { .. })),
        "{error:?}"
    );
    assert_eq!(on_disk(&e), ["a.jar", "b.jar", "b.jar.disabled"]);
    // The same file twice becomes one.
    put(&e, "b.jar.disabled", b"b");
    e.manager.switch(&s(&["a.jar", "b.jar"]), false).unwrap();
    assert_eq!(on_disk(&e), ["a.jar.disabled", "b.jar.disabled"]);
    let unsafe_name = e.manager.switch(&s(&["../x.jar"]), false);
    assert!(matches!(unsafe_name, Err(ModsError::UnsafeFileName { .. })));
}

#[test]
fn the_plan_names_who_needs_it() {
    let e = app_and_lib();
    put(
        &e,
        "addon.jar",
        &fabric_jar("addon", "1", &[("alpha", "*")], &[]),
    );
    let plan = e.manager.plan_switch(&s(&["LIB-l1.jar"]), false).unwrap();
    let also: Vec<(&str, &[String])> = plan
        .also
        .iter()
        .map(|a| (a.title.as_str(), a.because.as_slice()))
        .collect();
    let (lib, alpha) = (s(&["Lib"]), s(&["Alpha"]));
    assert_eq!(also, [("addon.jar", &alpha[..]), ("Alpha", &lib[..])]);
    assert!(!plan.is_plain());

    e.manager.switch(&plan.all_files(), false).unwrap();
    assert_eq!(on_disk(&e).len(), 3);
    assert!(on_disk(&e).iter().all(|f| f.ends_with(".disabled")));

    // And what it needs, when it goes on.
    let plan = e.manager.plan_switch(&s(&["addon.jar"]), true).unwrap();
    let also: Vec<&str> = plan.also.iter().map(|a| a.title.as_str()).collect();
    assert_eq!(also, ["Alpha", "Lib"]);
    e.manager.switch(&s(&["addon.jar"]), true).unwrap();
    let nobody = e.manager.plan_switch(&s(&["addon.jar"]), false).unwrap();
    assert!(nobody.is_plain());
}

#[test]
fn a_copy_that_stays_on_is_enough() {
    let e = app_and_lib();
    let lib = fabric_jar("lib", "1", &[], &[]);
    put(&e, "bundle.jar", &fabric_jar("bundle", "1", &[], &[lib]));
    let plan = e.manager.plan_switch(&s(&["LIB-l1.jar"]), false).unwrap();
    assert!(plan.is_plain(), "{plan:?}");
}

#[test]
fn switching_on_says_what_nobody_has() {
    let e = env();
    let jar = fabric_jar("a", "1", &[("ghost", "*"), ("minecraft", "1.21.1")], &[]);
    put(&e, "a.jar.disabled", &jar);
    let plan = e.manager.plan_switch(&s(&["a.jar"]), true).unwrap();
    let missing = [("ghost".to_owned(), "a.jar".to_owned())];
    assert_eq!(plan.missing, missing);
    assert!(plan.is_plain());
}

#[test]
fn needed_outside_follows_what_the_needed_ones_need() {
    let e = app_and_lib();
    put(
        &e,
        "addon.jar",
        &fabric_jar("addon", "1", &[("alpha", "*")], &[]),
    );
    let stay = e
        .manager
        .needed_outside(&s(&["A-a1.jar", "LIB-l1.jar"]))
        .unwrap();
    let titles: Vec<&str> = stay.iter().map(|a| a.title.as_str()).collect();
    assert_eq!(titles, ["Alpha", "Lib"]);
    e.manager.switch(&s(&["addon.jar"]), false).unwrap();
    let stay = e
        .manager
        .needed_outside(&s(&["A-a1.jar", "LIB-l1.jar"]))
        .unwrap();
    assert!(stay.is_empty(), "{stay:?}");
}

#[test]
fn an_update_leaves_it_off_and_so_does_undoing_it() {
    let e = app_and_lib();
    e.manager.switch(&s(&["A-a1.jar"]), false).unwrap();
    let newer = fabric_jar("alpha", "2", &[("lib", "*"), ("new", "*")], &[]);
    e.jar_version(&e.fake, "A", "a2", &[], newer);
    e.fake
        .versions
        .lock()
        .unwrap()
        .last_mut()
        .unwrap()
        .published = "2024-05".into();
    let updates = e.manager.check_updates().unwrap();
    let plan = e.manager.plan_update(&updates).unwrap();
    assert!(plan.mods[0].off);
    // Nothing is fetched for a mod that does not run.
    assert_eq!((plan.mods.len(), plan.missing.len()), (1, 0));
    apply(&e, &plan);
    assert_eq!(on_disk(&e), ["A-a2.jar.disabled", "LIB-l1.jar"]);
    let undo = e.manager.plan_undo().unwrap().unwrap();
    e.manager.undo(&undo).unwrap();
    assert_eq!(on_disk(&e), ["A-a1.jar.disabled", "LIB-l1.jar"]);

    // One that went on since comes back as one that is on.
    e.manager.switch(&s(&["A-a1.jar"]), true).unwrap();
    let again = e.manager.plan_undo().unwrap().unwrap();
    e.manager.undo(&again).unwrap();
    assert_eq!(on_disk(&e), ["A-a2.jar", "LIB-l1.jar"]);
}

#[test]
fn installing_switches_on_what_it_needs() {
    let e = app_and_lib();
    e.manager
        .switch(&s(&["A-a1.jar", "LIB-l1.jar"]), false)
        .unwrap();
    // B needs Alpha, which needs Lib.
    e.fake.project("B", "Beta");
    let needs = [("A", DependencyKind::Required)];
    let jar = fabric_jar("beta", "1", &[("alpha", "*")], &[]);
    e.jar_version(&e.fake, "B", "b1", &needs, jar);
    let plan = e.install("B").unwrap();
    let on: Vec<(&str, Option<&str>)> = plan
        .switch_on
        .iter()
        .map(|s| (s.title.as_str(), s.required_by.as_deref()))
        .collect();
    assert_eq!(on, [("Alpha", Some("Beta")), ("Lib", Some("Alpha"))]);
    assert_eq!(on_disk(&e), ["A-a1.jar", "B-b1.jar", "LIB-l1.jar"]);
}

#[test]
fn installing_switches_on_what_only_the_jar_names() {
    let e = env();
    put(
        &e,
        "own-lib.jar.disabled",
        &fabric_jar("lib", "1", &[], &[]),
    );
    e.fake.project("B", "Beta");
    let jar = fabric_jar("beta", "1", &[("lib", "*")], &[]);
    e.jar_version(&e.fake, "B", "b1", &[], jar);
    let plan = e.install("B").unwrap();
    assert_eq!(plan.switch_on[0].file, "own-lib.jar");
    assert_eq!(on_disk(&e), ["B-b1.jar", "own-lib.jar"]);
}

#[test]
fn adding_a_mod_that_is_off_switches_it_on() {
    let e = app_and_lib();
    e.manager
        .switch(&s(&["A-a1.jar", "LIB-l1.jar"]), false)
        .unwrap();
    let request = InstallRequest::new(ModSource::Modrinth, "A");
    let plan = e.manager.plan_install(&request).unwrap();
    assert!(plan.mods.is_empty() && !plan.is_empty());
    apply(&e, &plan);
    assert_eq!(on_disk(&e), ["A-a1.jar", "LIB-l1.jar"]);

    // In another version it comes on, and the old jar goes.
    e.manager.switch(&s(&["A-a1.jar"]), false).unwrap();
    e.jar_version(&e.fake, "A", "a2", &[], fabric_jar("alpha", "2", &[], &[]));
    let mut request = InstallRequest::new(ModSource::Modrinth, "A");
    request.version = Some("a2".into());
    let plan = e.manager.plan_install(&request).unwrap();
    assert!(plan.switch_on.is_empty());
    apply(&e, &plan);
    assert_eq!(on_disk(&e), ["A-a2.jar", "LIB-l1.jar"]);
}

#[test]
fn removing_takes_the_file_of_a_mod_that_is_off() {
    let e = app_and_lib();
    e.manager.switch(&s(&["A-a1.jar"]), false).unwrap();
    e.manager.remove("A", None, false, true).unwrap();
    assert!(on_disk(&e).is_empty(), "{:?}", on_disk(&e));
}

#[test]
fn the_check_says_that_it_is_off() {
    use crate::check::{Environment, Issue, check};
    let e = app_and_lib();
    e.manager.switch(&s(&["LIB-l1.jar"]), false).unwrap();
    let (index, errors) = crate::scan::scan_dir(&e.manager.mods_dir(), ModLoader::Fabric).unwrap();
    let report = check(&index, &errors, &Environment::new(ModLoader::Fabric));
    let [problem] = report.problems.as_slice() else {
        panic!("{:?}", report.problems);
    };
    assert!(matches!(&problem.issue, Issue::Missing { off, .. } if off == &["LIB-l1.jar"]));
    let text = problem.message();
    assert_eq!(text, "requires lib, which is switched off (LIB-l1.jar)");
}

#[test]
fn a_jar_that_is_there_twice_is_on() {
    let e = env();
    put(&e, "a.jar", b"1");
    put(&e, "a.jar.disabled", b"2");
    assert_eq!(place(&e.manager.mods_dir(), "a.jar"), Place::On);
    assert_eq!(e.manager.untracked_files().unwrap(), ["a.jar"]);
    assert!(e.manager.untracked_off_files().unwrap().is_empty());
}

#[test]
fn mods_of_a_pack_say_so_also_after_an_update() {
    let e = app_and_lib();
    let manager = e
        .manager
        .with_pack_files([("a-A1.jar".to_owned(), "modrinth:PK".to_owned())]);
    let pack = |id: &str| {
        let m = manager.manifest().unwrap();
        m.get(ModSource::Modrinth, id).unwrap().pack.clone()
    };
    assert_eq!(pack("A").as_deref(), Some("modrinth:PK"));
    assert_eq!(pack("LIB"), None);
    e.fake.project("NEW", "New");
    e.net.route("https://cdn/modrinth/NEW/n1.jar", 200, "new");
    let e2 = |project: &str, id: &str, deps: &[(&str, DependencyKind)]| ModVersion {
        source: ModSource::Modrinth,
        project_id: project.into(),
        id: id.into(),
        name: id.into(),
        version_number: id.into(),
        channel: Channel::Release,
        game_versions: vec!["1.21.1".into()],
        loaders: vec!["fabric".into()],
        published: "2025".into(),
        file: ModFile {
            file_name: format!("{project}-{id}.jar"),
            url: Some(format!("https://cdn/modrinth/{project}/{id}.jar")),
            sha1: None,
            size: None,
        },
        dependencies: deps
            .iter()
            .map(|(p, kind)| Dependency {
                project_id: (*p).into(),
                version_id: None,
                kind: *kind,
            })
            .collect(),
    };
    e.net.route("https://cdn/modrinth/A/a9.jar", 200, "a9");
    e.fake
        .version(e2("A", "a9", &[("NEW", DependencyKind::Required)]));
    e.fake.version(e2("NEW", "n1", &[]));
    let installed = manager.manifest().unwrap();
    let installed = installed.get(ModSource::Modrinth, "A").unwrap().clone();
    let latest = (e.fake.as_ref() as &dyn ModProvider).version("A", "a9");
    let latest = latest.unwrap();
    let plan = manager
        .plan_update(&[Update { installed, latest }])
        .unwrap();
    manager.apply(&plan, &CancelToken::new(), &|_| {}).unwrap();
    // Under its new name, and with what only it needs.
    assert_eq!(pack("A").as_deref(), Some("modrinth:PK"));
    assert_eq!(pack("NEW").as_deref(), Some("modrinth:PK"));
    assert_eq!(pack("LIB"), None);
}
