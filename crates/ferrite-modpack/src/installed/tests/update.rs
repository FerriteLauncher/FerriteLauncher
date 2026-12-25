use super::*;
use crate::import::BlockedFile;

const KEY: &str = "modrinth:pack";

/// A jar of the mod `id` in the version `n`.
fn mod_jar(id: &str, n: u32) -> Vec<u8> {
    let version = n.to_string();
    let meta = json!({"schemaVersion": 1, "id": id, "version": version, "name": id});
    zip_of(&[
        ("fabric.mod.json", meta.to_string().as_bytes()),
        ("version", version.as_bytes()),
    ])
}

/// The first version: the mods a to d that Modrinth knows, e that nobody
/// does, a resource pack and settings.
fn first() -> Vec<Listed<'static>> {
    vec![
        ("mods/a-1.jar", mod_jar("a", 1), Some("A")),
        ("mods/b-1.jar", mod_jar("b", 1), Some("B")),
        ("mods/c-1.jar", mod_jar("c", 1), Some("C")),
        ("mods/d-1.jar", mod_jar("d", 1), Some("D")),
        ("resourcepacks/r-1.zip", b"resources 1".to_vec(), Some("R")),
    ]
}

const FIRST: &[(&str, &[u8])] = &[
    ("overrides/mods/e-1.jar", b"e 1"),
    ("overrides/config/a.toml", b"a 1"),
    ("overrides/config/b.toml", b"b 1"),
    ("overrides/config/old/c.toml", b"c"),
    ("overrides/config/same.toml", b"same"),
    ("overrides/options.txt", b"options 1"),
    ("overrides/saves/World/level.dat", b"world 1"),
];

/// The second one: a, b and the resource pack are newer, c is as it was, d
/// is gone and f is new.
fn second() -> Vec<Listed<'static>> {
    vec![
        ("mods/a-2.jar", mod_jar("a", 2), Some("A")),
        ("mods/b-2.jar", mod_jar("b", 2), Some("B")),
        ("mods/c-1.jar", mod_jar("c", 1), Some("C")),
        ("mods/f-1.jar", mod_jar("f", 1), Some("F")),
        ("resourcepacks/r-2.zip", b"resources 2".to_vec(), Some("R")),
    ]
}

const SECOND: &[(&str, &[u8])] = &[
    ("overrides/mods/e-2.jar", b"e 2"),
    ("overrides/config/a.toml", b"a 2"),
    ("overrides/config/b.toml", b"b 2"),
    ("overrides/config/new/d.toml", b"d"),
    ("overrides/config/same.toml", b"same"),
    ("overrides/options.txt", b"options 2"),
    ("overrides/saves/World/level.dat", b"world 2"),
];

type Opened = (PackArchive, ImportPlan, Downloader);

impl Env {
    fn at_version(&self, n: u32) -> &Self {
        self.version.set(n);
        self
    }

    /// Import the pack as a profile of its own would be.
    fn import(&self, files: &[Listed<'_>], overrides: &[(&str, &[u8])]) {
        let (mut archive, plan, downloader) =
            self.at_version(1)
                .open("Pack", files, overrides, Runs::Client, None);
        let (limits, cancel) = (Limits::default(), CancelToken::new());
        apply(
            &mut archive,
            &plan,
            &self.game(),
            &downloader,
            &limits,
            &cancel,
            &|_| {},
        )
        .unwrap();
    }

    fn contents(&self, opened: &mut Opened) -> Contents {
        let import = opened.1.clone();
        Contents::new(
            &mut opened.0,
            import,
            &Limits::default(),
            &CancelToken::new(),
        )
        .unwrap()
    }

    /// The plan for the second version, with what the first one had.
    fn plan(&self) -> (Opened, UpdatePlan) {
        let mut old = self
            .at_version(1)
            .open("Pack", &first(), FIRST, Runs::Client, None);
        let old = self.contents(&mut old);
        let mut new = self
            .at_version(2)
            .open("Pack", &second(), SECOND, Runs::Client, None);
        let contents = self.contents(&mut new);
        let plan = plan_update(&self.mods(), KEY, contents, Some(old)).unwrap();
        (new, plan)
    }

    fn keep(&self) -> PathBuf {
        self.dir.path().join("keep")
    }

    fn try_update(
        &self,
        (mut archive, _, downloader): Opened,
        plan: &UpdatePlan,
        take: Take,
    ) -> Result<Updated, ImportError> {
        update(
            &mut archive,
            plan,
            take,
            &self.mods(),
            &self.dir.path().join("staging"),
            &self.keep(),
            &downloader,
            &Limits::default(),
            &CancelToken::new(),
            &|_| {},
        )
    }

    /// Every file with what it holds, without Ferrite's own.
    fn everything(&self) -> Vec<(String, Vec<u8>)> {
        fn walk(dir: &Path, prefix: &str, out: &mut Vec<(String, Vec<u8>)>) {
            for entry in fs::read_dir(dir).unwrap() {
                let entry = entry.unwrap();
                let name = format!("{prefix}{}", entry.file_name().to_str().unwrap());
                match entry.file_type().unwrap().is_dir() {
                    true if name == ferrite_paths::NOTES_DIR => {}
                    true => walk(&entry.path(), &format!("{name}/"), out),
                    false => out.push((name, fs::read(entry.path()).unwrap())),
                }
            }
        }
        let mut out = Vec::new();
        walk(&self.game(), "", &mut out);
        out.sort();
        out
    }

    fn names(&self) -> Vec<String> {
        self.everything()
            .into_iter()
            .map(|(name, _)| name)
            .collect()
    }

    fn text(&self, path: &str) -> String {
        String::from_utf8(fs::read(self.at(path)).unwrap()).unwrap()
    }
}

fn steps(plan: &UpdatePlan) -> Vec<String> {
    let text = |v: &Option<String>| v.clone().unwrap_or("-".into());
    let mods = plan.mods.iter();
    mods.map(|m| format!("{} {} {}", m.title, text(&m.from), text(&m.to)))
        .collect()
}

#[test]
fn what_is_as_the_pack_left_it_becomes_the_new_version() {
    let env = Env::new();
    env.import(&first(), FIRST);
    let before = env.everything();
    let notes = change::Notes::read(&env.mods()).unwrap();
    let (new, plan) = env.plan();
    assert_eq!(
        steps(&plan),
        [
            "A title 1 2",
            "B title 1 2",
            "D title 1 -",
            "e-1.jar e-1.jar -",
            "e-2.jar - e-2.jar",
            "F title - 2",
        ]
    );
    let files: Vec<String> = plan
        .files
        .iter()
        .map(|(p, c)| format!("{p} {c:?}"))
        .collect();
    assert_eq!(
        files,
        [
            "config/a.toml Changed",
            "config/b.toml Changed",
            "config/new/d.toml Added",
            "config/old/c.toml Removed",
            "options.txt Changed",
            "resourcepacks/r-2.zip Changed",
        ]
    );
    assert!(plan.own_mods.is_empty() && plan.own_files.is_empty() && plan.gone.is_empty());
    assert!(!plan.guessed);
    let done = env.try_update(new, &plan, Take::default()).unwrap();
    assert_eq!(
        env.names(),
        [
            "config/a.toml",
            "config/b.toml",
            "config/new/d.toml",
            "config/same.toml",
            "mods/a-2.jar",
            "mods/b-2.jar",
            "mods/c-1.jar",
            "mods/e-2.jar",
            "mods/f-1.jar",
            "options.txt",
            "resourcepacks/r-2.zip",
            "saves/World/level.dat",
        ]
    );
    // A world is never written over.
    assert_eq!(env.text("saves/World/level.dat"), "world 1");
    assert!(!env.at("config/old").exists());
    let renamed = (
        PackKind::ResourcePack,
        "r-1.zip".into(),
        Some("r-2.zip".into()),
    );
    assert_eq!(done.renamed, [renamed]);

    let pack = env.pack();
    assert!(pack.origin);
    assert_eq!(pack.record.version.as_deref(), Some("2"));
    assert_eq!(
        titles(&pack, |_| true),
        ["A title", "B title", "C title", "e-2.jar", "F title"]
    );
    let packs = ferrite_packs::read_manifest(&env.game()).unwrap().packs;
    assert_eq!(packs.len(), 1);
    assert_eq!(packs[0].file_name, "r-2.zip");

    // And back, and there again.
    let after = env.everything();
    let undo_plan = plan_undo(&env.mods(), &env.keep()).unwrap().unwrap();
    let last = last_update(&env.mods(), &env.keep()).unwrap();
    assert_eq!(last.as_ref(), Some(&undo_plan.update));
    assert_eq!(undo_plan.update.to.as_deref(), Some("1"));
    assert!(
        !undo_plan.update.again
            && undo_plan.mods_stay.is_empty()
            && undo_plan.files_stay.is_empty()
    );
    undo(&env.mods(), &undo_plan, &env.keep()).unwrap();
    assert_eq!(env.everything(), before);
    let back = change::Notes::read(&env.mods()).unwrap();
    assert_eq!(back.records, notes.records);
    assert_eq!(back.packs, notes.packs);
    let again = plan_undo(&env.mods(), &env.keep()).unwrap().unwrap();
    assert!(again.update.again);
    undo(&env.mods(), &again, &env.keep()).unwrap();
    assert_eq!(env.everything(), after);
}

#[test]
fn what_the_user_did_stays() {
    let env = Env::new();
    env.import(&first(), FIRST);
    // b in another version, c off, d gone, and a mod of their own.
    fs::remove_file(env.at("mods/b-1.jar")).unwrap();
    env.put("mods/b-9.jar", &mod_jar("b", 9));
    let mods = env.mods();
    let mut manifest = mods.manifest().unwrap();
    let b = manifest
        .mods
        .iter_mut()
        .find(|m| m.project_id == "B")
        .unwrap();
    b.file_name = "b-9.jar".into();
    b.version_number = "9".into();
    b.version_id = "vB9".into();
    b.pack = Some(KEY.into());
    mods.save_manifest(&manifest).unwrap();
    switch_mods(&env.mods(), &["a-1.jar".to_owned()], false).unwrap();
    env.put("mods/mine.jar", &mod_jar("mine", 1));
    env.put("config/a.toml", b"mine");
    env.put("options.txt", b"mine");
    env.put("config/mine.toml", b"mine");
    fs::remove_file(env.at("config/b.toml")).unwrap();
    // One that is new in the pack is there by hand.
    env.put("mods/f-by-hand.jar", &mod_jar("f", 7));
    let before = env.everything();

    let (new, plan) = env.plan();
    assert_eq!(
        plan.own_mods,
        [OwnMod {
            title: "B title".into(),
            version: "9".into(),
            of_pack: "2".into()
        }]
    );
    let own: Vec<&str> = plan.own_files.iter().map(|p| p.as_str()).collect();
    assert_eq!(own, ["config/a.toml"]);
    let done = env.try_update(new, &plan, Take::default()).unwrap();
    assert_eq!(done.already, ["f-by-hand.jar"]);
    for path in ["config/a.toml", "options.txt", "config/mine.toml"] {
        assert_eq!(env.text(path), "mine", "{path}");
    }
    assert!(!env.has("config/b.toml"));
    let mods: Vec<String> = env.names();
    let mods: Vec<&str> = mods
        .iter()
        .filter_map(|n| n.strip_prefix("mods/"))
        .collect();
    let want = [
        "a-2.jar.disabled",
        "b-9.jar",
        "c-1.jar",
        "e-2.jar",
        "f-by-hand.jar",
        "mine.jar",
    ];
    assert_eq!(mods, want);
    assert_eq!(titles(&env.pack(), |m| m.off), ["A title"]);

    // What is changed after the update stays when it is taken back.
    switch_mods(&env.mods(), &["a-2.jar".to_owned()], true).unwrap();
    env.put("config/new/d.toml", b"mine");
    let plan = plan_undo(&env.mods(), &env.keep()).unwrap().unwrap();
    let stay: Vec<&str> = plan.files_stay.iter().map(|p| p.as_str()).collect();
    assert_eq!(stay, ["config/new/d.toml"]);
    undo(&env.mods(), &plan, &env.keep()).unwrap();
    let mut want = before;
    want.push(("config/new/d.toml".into(), b"mine".to_vec()));
    let a = want
        .iter_mut()
        .find(|f| f.0 == "mods/a-1.jar.disabled")
        .unwrap();
    a.0 = "mods/a-1.jar".into();
    want.sort();
    assert_eq!(env.everything(), want);
}

#[test]
fn what_the_pack_has_can_be_asked_for() {
    let env = Env::new();
    env.import(&first(), FIRST);
    env.put("mods/a-1.jar", &mod_jar("a", 5));
    env.put("config/a.toml", b"mine");
    env.put("options.txt", b"mine");
    let (new, plan) = env.plan();
    assert_eq!(plan.own_mods.len(), 1);
    let take = Take {
        mods: true,
        files: true,
    };
    env.try_update(new, &plan, take).unwrap();
    assert!(env.has("mods/a-2.jar") && !env.has("mods/a-1.jar"));
    assert_eq!(env.text("config/a.toml"), "a 2");
    assert_eq!(env.text("options.txt"), "mine");
    let plan = plan_undo(&env.mods(), &env.keep()).unwrap().unwrap();
    undo(&env.mods(), &plan, &env.keep()).unwrap();
    assert_eq!(env.text("config/a.toml"), "mine");
    assert_eq!(fs::read(env.at("mods/a-1.jar")).unwrap(), mod_jar("a", 5));
}

#[test]
fn a_removed_mod_stays_removed_and_one_that_others_need_stays() {
    let env = Env::new();
    env.import(&first(), FIRST);
    let mods = env.mods();
    mods.remove("b", None, false, false).unwrap();
    env.put("mods/mine.jar", &jar("mine", &["d"], "*"));
    let (new, plan) = env.plan();
    assert_eq!(plan.gone, ["B title"]);
    let needed: Vec<&str> = plan.needed.iter().map(|a| a.file.as_str()).collect();
    assert_eq!(needed, ["d-1.jar"]);
    env.try_update(new, &plan, Take::default()).unwrap();
    assert!(!env.has("mods/b-2.jar") && env.has("mods/d-1.jar"));
    let d = env.mods().manifest().unwrap();
    let d = d.mods.into_iter().find(|m| m.project_id == "D").unwrap();
    assert_eq!(d.pack, None);
    // It stays removed the next time, too.
    let mut old = env
        .at_version(2)
        .open("Pack", &second(), SECOND, Runs::Client, None);
    let old = env.contents(&mut old);
    let mut new = env
        .at_version(3)
        .open("Pack", &second(), SECOND, Runs::Client, None);
    let new = env.contents(&mut new);
    let plan = plan_update(&env.mods(), KEY, new, Some(old)).unwrap();
    assert_eq!(plan.gone, ["B title"]);
    assert!(plan.is_empty(), "{:?} {:?}", plan.mods, plan.files);
}

#[test]
fn a_failed_update_changes_nothing() {
    let env = Env::new();
    env.import(&first(), FIRST);
    let before = (env.everything(), change::Notes::read(&env.mods()).unwrap());
    let same = || {
        assert_eq!(env.everything(), before.0);
        assert_eq!(change::Notes::read(&env.mods()).unwrap(), before.1);
        assert!(plan_undo(&env.mods(), &env.keep()).unwrap().is_none());
        assert!(!env.dir.path().join("staging").exists());
    };
    // A download that does not come.
    let (_, plan) = env.plan();
    let broken = env.open(
        "Pack",
        &second(),
        SECOND,
        Runs::Client,
        Some("mods/f-1.jar"),
    );
    assert!(env.try_update(broken, &plan, Take::default()).is_err());
    same();
    // A folder that cannot be made, after some files were changed.
    env.put("config/new", b"a file");
    let (new, plan) = env.plan();
    assert!(env.try_update(new, &plan, Take::default()).is_err());
    fs::remove_file(env.at("config/new")).unwrap();
    same();
    // Something changed since the plan was made.
    let (new, plan) = env.plan();
    env.put("config/a.toml", b"mine");
    let e = env.try_update(new, &plan, Take::default()).unwrap_err();
    assert!(e.to_string().contains("changed meanwhile"), "{e}");
    env.put("config/a.toml", b"a 1");
    same();
}

#[test]
fn one_that_ended_halfway_is_taken_back() {
    let env = Env::new();
    env.import(&first(), FIRST);
    let before = env.everything();
    let (new, plan) = env.plan();
    env.try_update(new, &plan, Take::default()).unwrap();
    // As if it had ended before the record was written.
    let undo_plan = plan_undo(&env.mods(), &env.keep()).unwrap().unwrap();
    let after = change::Notes::read(&env.mods()).unwrap();
    undo(&env.mods(), &undo_plan, &env.keep()).unwrap();
    let notes = change::Notes::read(&env.mods()).unwrap();
    let again = plan_undo(&env.mods(), &env.keep()).unwrap().unwrap();
    undo(&env.mods(), &again, &env.keep()).unwrap();
    notes.records.write(&env.game(), &after.records).unwrap();
    env.mods().save_manifest(&notes.mods).unwrap();
    fs::rename(env.keep().join("last"), env.keep().join("new")).unwrap();
    fs::rename(env.at("config/a.toml"), env.at("config/a")).unwrap();
    env.put("config/a.toml", b"a 1");
    fs::remove_file(env.at("config/a")).unwrap();

    let plan = plan_undo(&env.mods(), &env.keep()).unwrap().unwrap();
    undo(&env.mods(), &plan, &env.keep()).unwrap();
    assert_eq!(env.everything(), before);
}

#[test]
fn an_added_pack_leaves_what_was_there_before() {
    let env = Env::new();
    env.put("mods/c-old.jar", &mod_jar("c", 8));
    env.put("config/a.toml", b"mine");
    env.add("Pack", &first(), FIRST);
    assert!(!env.has("mods/c-1.jar"));
    let (new, plan) = env.plan();
    assert!(plan.loader.is_none());
    assert!(plan.own_mods.is_empty() && plan.own_files.is_empty());
    // The pack is off, and its new mods are, too.
    let off = plan_switch(&env.mods(), KEY, false).unwrap();
    switch(&env.mods(), &off, Outside::Leave).unwrap();
    drop(plan);
    let (_, plan) = env.plan();
    env.try_update(new, &plan, Take::default()).unwrap();
    assert_eq!(env.text("config/a.toml"), "mine");
    assert_eq!(env.text("config/b.toml"), "b 2");
    let pack = env.pack();
    assert!(pack.is_off() && !pack.origin);
    assert!(env.has("mods/f-1.jar.disabled") && env.has("mods/a-2.jar.disabled"));
    assert!(env.has("mods/c-old.jar") && !env.has("mods/c-1.jar"));
    assert_eq!(pack.record.shared.len(), 1);
    // The whole pack can still be taken out.
    let plan = plan_remove(&env.mods(), KEY).unwrap();
    remove(&env.mods(), &plan).unwrap();
    assert_eq!(
        env.names(),
        ["config/a.toml", "mods/c-old.jar", "saves/World/level.dat"]
    );
}

#[test]
fn files_to_download_by_hand_and_a_missing_old_archive() {
    let env = Env::new();
    env.import(&first(), FIRST);
    env.put("config/b.toml", b"mine");
    let mut new = env
        .at_version(2)
        .open("Pack", &second(), SECOND, Runs::Client, None);
    let i = new
        .1
        .files
        .iter()
        .position(|f| f.path.as_str() == "mods/a-2.jar");
    let mut blocked = new.1.files.remove(i.unwrap());
    blocked.downloads.clear();
    new.1.blocked.push(blocked);
    let contents = env.contents(&mut new);
    // Without the archive of the first version, only what the record knows
    // is told from what the user changed.
    let plan = plan_update(&env.mods(), KEY, contents, None).unwrap();
    assert!(plan.guessed);
    assert_eq!(plan.by_hand.len(), 1);
    let own: Vec<&str> = plan.own_files.iter().map(|p| p.as_str()).collect();
    assert_eq!(own, ["config/a.toml", "config/b.toml"]);
    assert!(plan.own_mods.is_empty(), "{:?}", plan.own_mods);
    env.try_update(new, &plan, Take::default()).unwrap();
    assert!(!env.has("mods/a-1.jar") && !env.has("mods/a-2.jar"));
    assert!(env.has("mods/b-2.jar") && !env.has("mods/d-1.jar"));
    let missing: Vec<BlockedFile> = env.pack().record.blocked;
    assert_eq!(missing.len(), 1);

    // The user downloads it, and it goes again with the update.
    let downloads = env.dir.path().join("downloads");
    fs::create_dir_all(&downloads).unwrap();
    fs::write(downloads.join("a-2.jar"), mod_jar("a", 2)).unwrap();
    let report = import::fill_blocked(&env.game(), &[downloads]).unwrap();
    assert_eq!(report.placed.len(), 1);
    let plan = plan_undo(&env.mods(), &env.keep()).unwrap().unwrap();
    undo(&env.mods(), &plan, &env.keep()).unwrap();
    assert!(env.has("mods/a-1.jar") && !env.has("mods/a-2.jar"));
}

#[test]
fn a_version_for_another_minecraft_is_refused() {
    let env = Env::new();
    env.import(&first(), FIRST);
    let mut new = env
        .at_version(2)
        .open("Pack", &second(), SECOND, Runs::Client, None);
    new.1.info.minecraft = "1.21.4".into();
    let contents = env.contents(&mut new);
    let e = plan_update(&env.mods(), KEY, contents, None).unwrap_err();
    assert_eq!(
        e.to_string(),
        "Pack 2 is for Minecraft 1.21.4 with Fabric, and this is Minecraft 1.21.1 with Fabric"
    );
}
