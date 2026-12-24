use super::*;
use crate::undo::{UndoPlan, UpdateRun};

impl Env {
    /// A project with the version `<id>1`, installed.
    fn with(&self, id: &str, deps: &[(&str, DependencyKind)]) {
        self.fake.project(id, &format!("Mod {id}"));
        self.version(id, &format!("{id}1"), "2024-01", deps);
        self.install(id).unwrap();
    }

    fn update(&self) -> Result<()> {
        let updates = self.manager.check_updates()?;
        let plan = self.manager.plan_update(&updates)?;
        self.manager.apply(&plan, &CancelToken::new(), &|_| {})?;
        Ok(())
    }

    fn plan(&self) -> UndoPlan {
        self.manager.plan_undo().unwrap().expect("an update")
    }

    fn undo(&self) {
        self.manager.undo(&self.plan()).unwrap();
    }

    /// The jars in the mods folder with their contents.
    fn jars(&self) -> Vec<(String, String)> {
        let mut out: Vec<_> = fs::read_dir(self.game.join("mods"))
            .unwrap()
            .map(|f| f.unwrap())
            .map(|f| {
                let text = fs::read(f.path()).unwrap();
                (
                    f.file_name().into_string().unwrap(),
                    String::from_utf8_lossy(&text).into_owned(),
                )
            })
            .collect();
        out.sort();
        out
    }

    fn names(&self) -> Vec<String> {
        self.jars().into_iter().map(|(name, _)| name).collect()
    }

    fn installed_version(&self, id: &str) -> Option<String> {
        let manifest = self.manager.manifest().unwrap();
        manifest
            .get(ModSource::Modrinth, id)
            .map(|m| m.version_id.clone())
    }

    fn kept_jars(&self) -> usize {
        let last = self._dir.path().join("updates/last");
        fs::read_dir(last)
            .unwrap()
            .filter(|f| f.as_ref().unwrap().path().extension().unwrap() == "jar")
            .count()
    }
}

/// Title, from and to of each step.
fn steps(plan: &UndoPlan) -> Vec<(&str, Option<&str>, Option<&str>)> {
    plan.steps
        .iter()
        .map(|s| (s.title.as_str(), s.from.as_deref(), s.to.as_deref()))
        .collect()
}

const NEEDS_LIB: &[(&str, DependencyKind)] = &[("LIB", DependencyKind::Required)];

/// `A` and `B` in version 1; `A2` needs a library.
fn two_with_an_update() -> Env {
    let e = env();
    e.with("A", &[]);
    e.with("B", &[]);
    e.fake.project("LIB", "Lib");
    e.version("LIB", "l1", "2024-01", &[]);
    e.version("A", "A2", "2024-02", NEEDS_LIB);
    e
}

#[test]
fn an_update_is_undone_and_made_again() {
    let e = two_with_an_update();
    let (before, record) = (e.jars(), e.manager.manifest().unwrap());
    assert_eq!(e.manager.plan_undo().unwrap(), None);
    assert!(e.manager.kept_update().unwrap().is_none());

    e.update().unwrap();
    let after = e.jars();
    assert_eq!(e.names(), ["A-A2.jar", "B-B1.jar", "LIB-l1.jar"]);
    let plan = e.plan();
    assert!(!plan.again);
    assert_eq!(plan.run, None);
    assert_eq!(
        steps(&plan),
        [("Mod A", Some("A2"), Some("A1")), ("Lib", Some("l1"), None)]
    );
    assert!(plan.steps.iter().all(|s| !s.changed_by_hand));

    // Nothing is downloaded for it.
    let requests = e.net.requests().len();
    e.undo();
    assert_eq!(e.jars(), before);
    assert_eq!(e.manager.manifest().unwrap(), record);

    // And back again.
    let plan = e.plan();
    assert!(plan.again);
    assert_eq!(
        steps(&plan),
        [("Mod A", Some("A1"), Some("A2")), ("Lib", None, Some("l1"))]
    );
    e.undo();
    assert_eq!(e.jars(), after);
    assert!(!e.plan().again);
    assert_eq!(e.net.requests().len(), requests);
}

#[test]
fn adding_and_removing_mods_is_no_update() {
    let e = env();
    e.with("A", &[]);
    e.with("B", &[]);
    e.manager.remove("B", None, false, false).unwrap();
    assert_eq!(e.manager.plan_undo().unwrap(), None);
    assert!(!e._dir.path().join("updates").exists());
}

#[test]
fn updates_until_the_game_works_are_undone_together() {
    let e = env();
    e.with("A", &[]);
    e.with("B", &[]);
    e.with("C", &[]);
    let before = e.jars();
    e.version("A", "A2", "2024-02", &[]);
    e.update().unwrap();
    e.manager.update_ran(UpdateRun::Failed).unwrap();
    assert_eq!(e.plan().run, Some(UpdateRun::Failed));
    // More updates do not help.
    e.version("A", "A3", "2024-03", &[]);
    e.version("B", "B2", "2024-03", &[]);
    e.update().unwrap();
    let plan = e.plan();
    assert_eq!(plan.run, None, "not tried yet");
    assert_eq!(
        steps(&plan),
        [
            ("Mod A", Some("A3"), Some("A1")),
            ("Mod B", Some("B2"), Some("B1")),
        ]
    );
    assert_eq!(e.kept_jars(), 2, "A2 is of no use");
    e.undo();
    assert_eq!(e.jars(), before);

    // One that worked is where the next one leads back to.
    e.undo();
    e.manager.update_ran(UpdateRun::Worked).unwrap();
    e.manager.update_ran(UpdateRun::Failed).unwrap();
    assert_eq!(e.plan().run, Some(UpdateRun::Worked));
    e.version("C", "C2", "2024-04", &[]);
    e.update().unwrap();
    assert_eq!(steps(&e.plan()), [("Mod C", Some("C2"), Some("C1"))]);
    assert_eq!(e.kept_jars(), 1);
}

#[test]
fn an_update_after_going_back_begins_anew() {
    let e = env();
    e.with("A", &[]);
    e.with("B", &[]);
    e.version("A", "A2", "2024-02", &[]);
    e.update().unwrap();
    e.undo();
    // How the game runs now says nothing about the update.
    e.manager.update_ran(UpdateRun::Failed).unwrap();
    assert_eq!(e.plan().run, None);
    e.version("B", "B2", "2024-02", &[]);
    let updates = e.manager.check_updates().unwrap();
    let only_b: Vec<Update> = updates
        .into_iter()
        .filter(|u| u.latest.id == "B2")
        .collect();
    let plan = e.manager.plan_update(&only_b).unwrap();
    e.manager
        .apply(&plan, &CancelToken::new(), &|_| {})
        .unwrap();
    let plan = e.plan();
    assert!(!plan.again);
    assert_eq!(steps(&plan), [("Mod B", Some("B2"), Some("B1"))]);
}

#[test]
fn what_changed_since_is_told_and_stays() {
    let e = two_with_an_update();
    e.with("GONE", &[]);
    e.version("B", "B2", "2024-02", &[]);
    e.update().unwrap();
    // Since then: one added, one removed that was updated, one that was
    // not, and a jar put in by hand under the name of another.
    e.with("NEW", &[]);
    e.manager.remove("B", None, false, false).unwrap();
    e.manager.remove("GONE", None, false, false).unwrap();
    fs::write(e.mod_file("A-A2.jar"), "my own build").unwrap();
    fs::write(e.mod_file("mine.jar"), "mine").unwrap();

    let plan = e.plan();
    assert_eq!(
        steps(&plan),
        [
            ("Mod A", Some("A2"), Some("A1")),
            ("Mod B", None, Some("B1")),
            ("Lib", Some("l1"), None),
        ]
    );
    let by_hand: Vec<bool> = plan.steps.iter().map(|s| s.changed_by_hand).collect();
    assert_eq!(by_hand, [true, false, false]);
    assert_eq!(plan.added_since, ["Mod NEW"]);
    assert_eq!(plan.removed_since, ["Mod GONE"]);
    e.manager.undo(&plan).unwrap();
    assert_eq!(
        e.names(),
        ["A-A1.jar", "B-B1.jar", "NEW-NEW1.jar", "mine.jar"]
    );
    // The jar changed by hand comes back too.
    e.undo();
    assert_eq!(
        e.names(),
        ["A-A2.jar", "LIB-l1.jar", "NEW-NEW1.jar", "mine.jar"]
    );
    assert_eq!(fs::read(e.mod_file("A-A2.jar")).unwrap(), b"my own build");
}

#[test]
fn a_library_that_others_need_now_stays() {
    let e = two_with_an_update();
    e.update().unwrap();
    e.with("USER", NEEDS_LIB);
    let plan = e.plan();
    assert_eq!(steps(&plan), [("Mod A", Some("A2"), Some("A1"))]);
    assert_eq!(
        plan.still_needed,
        [("Lib".to_owned(), vec!["Mod USER".to_owned()])]
    );
    e.undo();
    assert_eq!(
        e.names(),
        ["A-A1.jar", "B-B1.jar", "LIB-l1.jar", "USER-USER1.jar"]
    );

    // Also one that was asked for since.
    let e = two_with_an_update();
    e.update().unwrap();
    e.install("LIB").unwrap();
    assert_eq!(e.plan().still_needed, [("Lib".to_owned(), Vec::new())]);
}

#[test]
fn a_failed_update_leaves_the_mods_and_what_was_kept() {
    let e = env();
    e.with("A", &[]);
    e.with("B", &[]);
    e.version("A", "A2", "2024-02", &[]);
    e.update().unwrap();
    // `B` keeps its file name, so its jar is written over.
    e.version("B", "B2", "2024-02", &[]);
    e.version("A", "A3", "2024-03", &[]);
    {
        let mut versions = e.fake.versions.lock().unwrap();
        let b = versions.iter_mut().find(|v| v.id == "B2").unwrap();
        b.file.file_name = "B-B1.jar".into();
    }
    let updates = e.manager.check_updates().unwrap();
    let plan = e.manager.plan_update(&updates).unwrap();
    let (before, kept) = (e.jars(), e.manager.kept_update().unwrap());
    e.net.route("https://cdn/A/A3.jar", 200, "tampered");
    fs::remove_dir_all(e._dir.path().join("cache")).unwrap();
    let failed = e.manager.apply(&plan, &CancelToken::new(), &|_| {});
    assert!(matches!(failed, Err(ModsError::Download(_))));
    assert_eq!(e.jars(), before);
    assert_eq!(e.manager.kept_update().unwrap(), kept);
    assert!(!e._dir.path().join("updates/new").exists());

    // With the same name, going back works too.
    e.net.route("https://cdn/A/A3.jar", 200, "jar of A A3");
    e.manager
        .apply(&plan, &CancelToken::new(), &|_| {})
        .unwrap();
    assert_eq!(fs::read(e.mod_file("B-B1.jar")).unwrap(), b"jar of B B2");
    e.undo();
    assert_eq!(fs::read(e.mod_file("B-B1.jar")).unwrap(), b"jar of B B1");
    assert_eq!(e.names(), ["A-A1.jar", "B-B1.jar"]);
}

#[test]
fn two_new_jars_may_swap_their_names() {
    let e = env();
    e.with("A", &[]);
    e.with("B", &[]);
    let before = e.jars();
    for (id, name) in [("A", "B-B1.jar"), ("B", "A-A1.jar")] {
        e.version(id, &format!("{id}2"), "2024-02", &[]);
        let mut versions = e.fake.versions.lock().unwrap();
        versions.last_mut().unwrap().file.file_name = name.into();
    }
    e.update().unwrap();
    assert_eq!(fs::read(e.mod_file("B-B1.jar")).unwrap(), b"jar of A A2");
    assert_eq!(fs::read(e.mod_file("A-A1.jar")).unwrap(), b"jar of B B2");
    e.undo();
    assert_eq!(e.jars(), before);
}

#[test]
fn a_jar_that_was_missing_cannot_come_back() {
    let e = env();
    e.with("A", &[]);
    e.with("B", &[]);
    fs::remove_file(e.mod_file("A-A1.jar")).unwrap();
    e.version("A", "A2", "2024-02", &[]);
    e.version("B", "B2", "2024-02", &[]);
    e.update().unwrap();
    let plan = e.plan();
    assert_eq!(plan.not_kept, ["Mod A"]);
    assert_eq!(steps(&plan), [("Mod B", Some("B2"), Some("B1"))]);
    e.undo();
    assert_eq!(e.names(), ["A-A2.jar", "B-B1.jar"]);
}

#[test]
fn going_back_stops_before_it_harms_anything() {
    let e = env();
    e.with("A", &[]);
    e.version("A", "A2", "2024-02", &[]);
    assert!(matches!(
        e.manager.undo(&UndoPlan {
            since: 0,
            again: false,
            run: None,
            steps: Vec::new(),
            added_since: Vec::new(),
            removed_since: Vec::new(),
            still_needed: Vec::new(),
            not_kept: Vec::new(),
            other_target: None,
        }),
        Err(ModsError::NothingToUndo)
    ));
    e.update().unwrap();

    // The mods changed after the plan was shown.
    let old = e.plan();
    e.with("B", &[]);
    assert!(matches!(
        e.manager.undo(&old),
        Err(ModsError::ChangedMeanwhile)
    ));

    // A file of the player has the name of the old jar.
    fs::write(e.mod_file("A-A1.jar"), "mine").unwrap();
    let before = e.jars();
    let err = e.manager.undo(&e.plan()).unwrap_err();
    assert!(matches!(err, ModsError::FileConflict { .. }), "{err}");
    assert_eq!(e.jars(), before);
    // Unless it is that very jar.
    fs::write(e.mod_file("A-A1.jar"), "jar of A A1").unwrap();
    e.undo();
    assert_eq!(e.names(), ["A-A1.jar", "B-B1.jar"]);
}

#[test]
fn a_failure_on_the_way_back_leaves_all_as_it_was() {
    let e = two_with_an_update();
    e.update().unwrap();
    let (before, record) = (e.jars(), e.manager.manifest().unwrap());
    // The record cannot be written: a folder has the name of its draft.
    let draft = e
        .manager
        .manifest_path()
        .with_extension("json.ferrite-part");
    fs::create_dir(&draft).unwrap();
    assert!(matches!(
        e.manager.undo(&e.plan()),
        Err(ModsError::Io { .. })
    ));
    assert_eq!(e.jars(), before);
    assert_eq!(e.manager.manifest().unwrap(), record);
    fs::remove_dir(&draft).unwrap();
    e.undo();
    assert_eq!(e.names(), ["A-A1.jar", "B-B1.jar"]);
}

#[test]
fn a_jar_that_the_record_does_not_know_gets_no_second_version() {
    let e = two_with_an_update();
    e.update().unwrap();
    let record = e.manager.manifest_path();
    let text = fs::read(&record).unwrap();
    fs::remove_file(&record).unwrap();
    assert_eq!(e.manager.plan_undo().unwrap(), None);
    // It can be undone again with the record.
    fs::write(&record, text).unwrap();
    e.undo();
    assert_eq!(e.names(), ["A-A1.jar", "B-B1.jar"]);
}

#[test]
fn versions_for_another_game_are_told() {
    let e = env();
    e.with("A", &[]);
    e.version("A", "A2", "2024-02", &[]);
    e.update().unwrap();
    let newer = ModManager::new(
        &e.game,
        Target::new("1.21.4", ModLoader::Fabric),
        Vec::new(),
        Downloader::new(Client::new(e.net.clone())),
    )
    .with_update_dir(e._dir.path().join("updates"));
    assert_eq!(
        newer.plan_undo().unwrap().unwrap().other_target,
        Some(Target::new("1.21.1", ModLoader::Fabric))
    );
    assert_eq!(e.plan().other_target, None);
}

#[test]
fn a_damaged_record_of_the_update_is_told_and_replaced() {
    let e = env();
    e.with("A", &[]);
    e.version("A", "A2", "2024-02", &[]);
    e.update().unwrap();
    let file = e._dir.path().join("updates/last/update.json");
    let text = fs::read_to_string(&file).unwrap();
    for bad in [
        "{".to_owned(),
        text.replace("0.jar", "../../0.jar"),
        text.replace("A-A1.jar", "../A-A1.jar"),
        text.replacen("\"schema\": 1", "\"schema\": 9", 1),
    ] {
        fs::write(&file, bad).unwrap();
        assert!(matches!(
            e.manager.plan_undo(),
            Err(ModsError::BadKeptUpdate { .. })
        ));
    }
    e.version("A", "A3", "2024-03", &[]);
    e.update().unwrap();
    assert_eq!(steps(&e.plan()), [("Mod A", Some("A3"), Some("A2"))]);
    assert_eq!(e.installed_version("A").as_deref(), Some("A3"));
}

#[test]
fn mods_from_another_time_have_no_update_to_undo() {
    let e = two_with_an_update();
    let record = e.game.join(MANIFEST_FILE);
    // What a git history puts back.
    let put_back = |text: &[u8]| {
        fs::write(&record, text).unwrap();
        e.manager.mods_put_back().unwrap();
    };
    put_back(&fs::read(&record).unwrap());
    let first = fs::read(&record).unwrap();
    e.version("A", "A2", "2024-02", &[]);
    e.update().unwrap();
    e.manager.update_ran(UpdateRun::Failed).unwrap();
    let second = fs::read(&record).unwrap();
    e.undo();
    e.undo();
    e.manager.update_ran(UpdateRun::Worked).unwrap();
    e.version("A", "A3", "2024-03", &[]);
    e.update().unwrap();
    let third = fs::read(&record).unwrap();
    assert_eq!(steps(&e.plan())[0], ("Mod A", Some("A3"), Some("A2")));

    // Undoing the update from A2 to A3 would not lead back from A1.
    put_back(&first);
    assert_eq!(e.manager.plan_undo().unwrap(), None);
    // How the game runs with them says nothing about that update.
    e.manager.update_ran(UpdateRun::Failed).unwrap();
    put_back(&second);
    assert_eq!(e.manager.plan_undo().unwrap(), None);
    put_back(&third);
    assert_eq!(e.plan().run, None);
    assert_eq!(steps(&e.plan())[0], ("Mod A", Some("A3"), Some("A2")));

    // An update from there is one of its own.
    put_back(&first);
    fs::write(e.game.join("mods/A-A1.jar"), "A1").unwrap();
    e.update().unwrap();
    assert_eq!(steps(&e.plan())[0], ("Mod A", Some("A3"), Some("A1")));
}
