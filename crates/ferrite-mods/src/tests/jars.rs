use crate::jars::{JarFile, JarKind, JarPick, OtherFile};

use super::*;

impl Env {
    /// A file in the user's downloads.
    fn download(&self, name: &str, bytes: &[u8]) -> PathBuf {
        let dir = self._dir.path().join("downloads");
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join(name), bytes).unwrap();
        dir.join(name)
    }

    fn read(&self, paths: &[PathBuf]) -> Vec<JarFile> {
        let read = self.manager.read_jars(paths).unwrap();
        assert!(read.failed.is_empty());
        read.files
    }

    fn plan_files(&self, files: &[JarFile]) -> Result<InstallPlan> {
        let picks: Vec<JarPick<'_>> = files.iter().map(JarPick::File).collect();
        self.manager.plan_jars(&picks, true)
    }

    fn add(&self, paths: &[PathBuf]) -> InstallPlan {
        let plan = self.plan_files(&self.read(paths)).unwrap();
        self.apply(&plan).unwrap();
        plan
    }

    fn apply(&self, plan: &InstallPlan) -> Result<Vec<InstalledMod>> {
        self.manager.apply(plan, &CancelToken::new(), &|_| {})
    }

    fn go_back(&self) {
        let plan = self.manager.plan_undo().unwrap().unwrap();
        self.manager.undo(&plan).unwrap();
    }

    /// The names in the mods folder.
    fn folder(&self) -> Vec<String> {
        let files = fs::read_dir(self.game.join("mods")).unwrap();
        let mut names: Vec<String> = files
            .map(|f| f.unwrap().file_name().into_string().unwrap())
            .collect();
        names.sort();
        names
    }
}

#[test]
fn a_file_that_a_source_knows_becomes_its_mod() {
    let e = env_two();
    e.fake.project("LIB", "Lib");
    e.jar_version(
        &e.fake,
        "LIB",
        "l1",
        &[],
        fabric_jar("lib", "1.0", &[], &[]),
    );
    // Its author wants it to be downloaded from its page.
    e.cf.project("7", "Seven");
    let jar = fabric_jar("seven", "1.0", &[("lib", "*")], &[]);
    e.jar_version(&e.cf, "7", "f1", &[], jar.clone());
    e.cf.versions.lock().unwrap()[0].file.url = None;

    let path = e.download("seven (1).jar", &jar);
    let files = e.read(std::slice::from_ref(&path));
    let file = &files[0];
    assert_eq!(file.kind, JarKind::Mod);
    assert_eq!((file.title(), file.version()), ("Seven".into(), Some("f1")));
    let plan = e.plan_files(&files).unwrap();
    assert_eq!(titles(&plan), ["Seven", "Lib"]);
    assert!(plan.jars.is_empty() && !plan.mods[0].by_hand_only());
    e.apply(&plan).unwrap();
    assert_eq!(e.folder(), ["7-f1.jar", "LIB-l1.jar"]);
    assert!(path.is_file(), "the original stays");
    let manifest = e.manager.manifest().unwrap();
    let seven = manifest.get(ModSource::CurseForge, "7").unwrap();
    assert!(seven.explicit && !seven.unfit);
    assert_eq!(seven.sha1, Some(bytes_sha1(&jar)));
    assert!(e.manager.untracked_files().unwrap().is_empty());

    // Once more, there is nothing to do.
    let files = e.read(&[path]);
    assert!(files[0].there[0].same_file && !files[0].there[0].by_hand);
    assert!(e.plan_files(&files).unwrap().is_empty());
}

#[test]
fn a_file_that_nobody_knows_is_copied_with_what_it_needs() {
    let e = env();
    e.fake.project("LIB", "Lib");
    e.jar_version(
        &e.fake,
        "LIB",
        "l1",
        &[],
        fabric_jar("lib", "1.0", &[], &[]),
    );
    let jar = fabric_jar("own", "1.0", &[("lib", "*"), ("nowhere", "*")], &[]);
    let path = e.download("own.jar", &jar);
    let plan = e.add(std::slice::from_ref(&path));
    assert_eq!(plan.jars[0].title, "own");
    assert_eq!(titles(&plan), ["Lib"]);
    assert_eq!(plan.mods[0].required_by.as_deref(), Some("own"));
    assert_eq!(plan.missing[0].id, "nowhere");
    assert_eq!(e.folder(), ["LIB-l1.jar", "own.jar"]);
    assert_eq!(e.manager.untracked_files().unwrap(), ["own.jar"]);
    assert!(path.is_file());
    // Nothing made way, so there is nothing to go back to.
    assert!(e.manager.plan_undo().unwrap().is_none());

    // Another mod in a file of the same name gets another one.
    let other = e.download("own.jar", &fabric_jar("other", "1.0", &[], &[]));
    e.add(&[other]);
    assert_eq!(e.folder(), ["LIB-l1.jar", "own-2.jar", "own.jar"]);

    // A source knows it by now, so it gets its record where it is.
    e.fake.project("OWN", "Own");
    e.jar_version(&e.fake, "OWN", "o1", &[], jar.clone());
    let again = e.download("again.jar", &jar);
    let plan = e.add(&[again]);
    assert!(plan.leaving.is_empty());
    assert_eq!(e.folder(), ["LIB-l1.jar", "own-2.jar", "own.jar"]);
    assert_eq!(e.manager.untracked_files().unwrap(), ["own-2.jar"]);
}

#[test]
fn says_what_a_file_is() {
    use std::io::Write as _;
    let e = env();
    let zip = |names: &[&str]| {
        let mut zip = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
        for name in names {
            zip.start_file::<_, ()>(*name, Default::default()).unwrap();
            zip.write_all(b"{}").unwrap();
        }
        zip.finish().unwrap().into_inner()
    };
    let kind = |bytes: &[u8]| e.read(&[e.download("x.jar", bytes)]).remove(0).kind;
    let other = |names: &[&str]| kind(&zip(names));
    use OtherFile::*;
    assert_eq!(other(&["a.class"]), JarKind::NotAMod(Unknown));
    let pack = other(&["pack.mcmeta", "assets/minecraft/a.png"]);
    assert_eq!(pack, JarKind::NotAMod(ResourcePack));
    assert_eq!(other(&["shaders/a.fsh"]), JarKind::NotAMod(ShaderPack));
    let index = other(&["modrinth.index.json"]);
    assert_eq!(index, JarKind::NotAMod(Modpack));
    assert_eq!(other(&["plugin.yml"]), JarKind::NotAMod(Plugin));
    let neoforge = other(&["META-INF/neoforge.mods.toml"]);
    assert_eq!(neoforge, JarKind::OtherLoader(vec!["NeoForge"]));
    assert!(matches!(kind(b"hello"), JarKind::Unreadable(_)));
    let gone = e._dir.path().join("gone.jar");
    assert!(matches!(e.read(&[gone])[0].kind, JarKind::Unreadable(_)));
}

#[test]
fn an_older_copy_makes_way_and_comes_back() {
    let e = env();
    // One that is recorded gives way to one that nobody knows.
    e.fake.project("A", "Alpha");
    e.jar_version(
        &e.fake,
        "A",
        "a1",
        &[],
        fabric_jar("alpha", "1.0", &[], &[]),
    );
    e.install("alpha").unwrap();
    let build = e.download("alpha-build.jar", &fabric_jar("alpha", "1.1", &[], &[]));
    let files = e.read(std::slice::from_ref(&build));
    let there = &files[0].there[0];
    assert_eq!(there.version.as_deref(), Some("a1"));
    assert!(!there.same_file && !there.by_hand);
    let plan = e.add(&[build]);
    assert_eq!(plan.leaving[0].file, "A-a1.jar");
    assert_eq!(e.folder(), ["alpha-build.jar"]);
    assert!(e.manager.manifest().unwrap().mods.is_empty());

    // The next build in a file of the same name, before the game ran.
    let build = e.download("alpha-build.jar", &fabric_jar("alpha", "1.2", &[], &[]));
    e.add(&[build]);
    let undo = e.manager.plan_undo().unwrap().unwrap();
    let steps: Vec<_> = undo
        .steps
        .iter()
        .map(|s| (s.from.as_deref(), s.to.as_deref()))
        .collect();
    assert_eq!(steps, [(None, Some("a1")), (Some("1.2"), None)]);
    e.go_back();
    assert_eq!(e.folder(), ["A-a1.jar"]);
    assert_eq!(e.manager.manifest().unwrap().mods.len(), 1);
    // And forward again.
    e.go_back();
    assert_eq!(e.folder(), ["alpha-build.jar"]);
    let read = scan::read_jar(&e.mod_file("alpha-build.jar"), ModLoader::Fabric);
    assert_eq!(read.unwrap().mods[0].version.as_deref(), Some("1.2"));
    assert!(e.manager.manifest().unwrap().mods.is_empty());

    // It worked, and then makes way for one that is known, while it is off.
    e.manager
        .update_ran(crate::undo::UpdateRun::Worked)
        .unwrap();
    let off = ["alpha-build.jar".to_owned()];
    e.manager.switch(&off, false).unwrap();
    let jar = fabric_jar("alpha", "2.0", &[], &[]);
    e.jar_version(&e.fake, "A", "a2", &[], jar.clone());
    e.add(&[e.download("new.jar", &jar)]);
    assert_eq!(e.folder(), ["A-a2.jar"]);
    e.go_back();
    assert_eq!(e.folder(), ["alpha-build.jar.disabled"]);
}

#[test]
fn a_file_that_changes_meanwhile_changes_nothing() {
    let e = env();
    let one = e.download("one.jar", &fabric_jar("one", "1.0", &[], &[]));
    let two = e.download("two.jar", &fabric_jar("two", "1.0", &[], &[]));
    let plan = e.plan_files(&e.read(&[one, two])).unwrap();
    e.download("two.jar", b"other");
    let error = e.apply(&plan).unwrap_err();
    assert!(matches!(error, ModsError::FileChanged(_)), "{error}");
    assert!(e.folder().is_empty());
}

#[test]
fn switches_a_mod_on_that_is_there() {
    let e = env();
    let one = e.download("one.jar", &fabric_jar("one", "1.0", &[], &[]));
    e.add(std::slice::from_ref(&one));
    let file = ["one.jar".to_owned()];
    e.manager.switch(&file, false).unwrap();
    let plan = e.add(&[one]);
    assert_eq!(plan.switch_on.len(), 1);
    assert_eq!(e.folder(), ["one.jar"]);
}
