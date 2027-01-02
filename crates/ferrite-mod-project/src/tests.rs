use std::time::{Duration, SystemTime};

use super::*;

/// Write a jar with `entries` that was made `age` seconds ago.
fn jar(path: &Path, entries: &[(&str, &str)], age: u64) {
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    let mut zip = zip::ZipWriter::new(File::create(path).unwrap());
    for (name, text) in entries {
        let options = zip::write::SimpleFileOptions::default();
        zip.start_file(*name, options).unwrap();
        zip.write_all(text.as_bytes()).unwrap();
    }
    let file = zip.finish().unwrap();
    let made = SystemTime::now() - Duration::from_secs(age);
    file.set_modified(made).unwrap();
}

fn fabric(id: &str, version: &str) -> String {
    format!(r#"{{"schemaVersion":1,"id":"{id}","version":"{version}","name":"My Mod"}}"#)
}

fn mod_jar(path: &Path, version: &str, age: u64) {
    let json = fabric("mymod", version);
    jar(
        path,
        &[("fabric.mod.json", &json), ("a/Main.class", "")],
        age,
    );
}

/// A command that copies a file of the project, in place of a compiler.
fn copy(from: &str, to: &str) -> String {
    match cfg!(windows) {
        true => format!("copy /y {from} {to}")
            .replace("/", "\\")
            .replace("\\y", "/y"),
        false => format!("cp {from} {to}"),
    }
}

struct Fixture {
    dir: tempfile::TempDir,
    store: ModProjects,
    git: Git,
}

impl Fixture {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        fs::create_dir_all(dir.path().join("My Mod/build/libs")).unwrap();
        let empty = dir.path().join("empty-gitconfig");
        fs::write(&empty, "").unwrap();
        Self {
            store: ModProjects::new(dir.path().join("mod-projects/p")),
            git: Git::default()
                .with_env("GIT_CONFIG_GLOBAL", empty)
                .with_env("GIT_CONFIG_NOSYSTEM", "1"),
            dir,
        }
    }

    fn folder(&self) -> PathBuf {
        self.dir.path().join("My Mod")
    }

    fn settings(&self, command: &str, jar: &str) -> ProjectSettings {
        ProjectSettings {
            folder: self.folder(),
            command: command.into(),
            jar: jar.into(),
            auto_build: true,
        }
    }

    fn add(&self, command: &str) -> ModProject {
        let settings = self.settings(command, "build/libs/*.jar");
        self.store.add(settings).unwrap()
    }

    fn build(&self, project: &ModProject) -> Result<Made> {
        let build = Build {
            git: &self.git,
            project,
            loader: ModLoader::Fabric,
            without: &[],
            log: &self.store.log(&project.id),
        };
        build.run(None, &mut |_| {})
    }

    fn newest(&self, pattern: &str, before: &jar::Before) -> Result<String> {
        let pattern = JarPattern::parse(pattern).unwrap();
        let jar = pattern.newest(&self.folder(), ModLoader::Fabric, before)?;
        let name = jar.path.file_name().unwrap();
        Ok(name.to_str().unwrap().to_owned())
    }

    /// `None` without git, and then the test is skipped.
    fn init_git(&self) -> Option<()> {
        let mut cmd = ferrite_process::command::command("git");
        cmd.args(["init", "--quiet"]).current_dir(self.folder());
        cmd.status().ok().filter(|s| s.success()).map(|_| ())
    }
}

#[test]
fn a_build_makes_a_jar_and_keeps_its_output() {
    let f = Fixture::new();
    mod_jar(&f.folder().join("made.jar"), "1.1", 0);
    mod_jar(&f.folder().join("build/libs/mymod-1.0.jar"), "1.0", 100);
    let command = format!(
        "echo building && {}",
        copy("made.jar", "build/libs/mymod-1.1.jar")
    );
    let project = f.add(&command);
    assert_eq!(
        (project.id.as_str(), project.title()),
        ("my-mod", "My Mod".into())
    );
    let made = f.build(&project).unwrap();
    assert!(made.jar.path.ends_with("build/libs/mymod-1.1.jar"));
    assert_eq!(made.jar.scanned.version_of("mymod"), Some(Some("1.1")));
    // Without git there is nothing to tell changes by.
    assert!(made.source.is_empty());
    assert!(matches!(look(&f.git, &project, &[]), Source::NotManaged));
    let log = fs::read_to_string(f.store.log("my-mod")).unwrap();
    assert!(
        log.contains(&command) && log.contains("\nbuilding"),
        "{log}"
    );
}

#[test]
fn changes_are_noticed_with_git() {
    let f = Fixture::new();
    if f.init_git().is_none() {
        return;
    }
    mod_jar(&f.folder().join("made.jar"), "1.0", 0);
    // Nothing says that git leaves `build` out.
    let project = f.add(&copy("made.jar", "build/libs/mymod.jar"));
    assert!(matches!(look(&f.git, &project, &[]), Source::Changed));
    let record = |made: &Made| {
        let built = Built {
            at: 1,
            source: made.source.clone(),
            sha1: String::new(),
            title: None,
            version: None,
        };
        f.store
            .change(&project.id, |p| p.built = Some(built))
            .unwrap()
    };
    let project = record(&f.build(&project).unwrap());
    assert!(matches!(look(&f.git, &project, &[]), Source::Same));
    fs::write(f.folder().join("Main.java"), "new").unwrap();
    assert!(matches!(look(&f.git, &project, &[]), Source::Changed));
    let project = record(&f.build(&project).unwrap());
    assert!(matches!(look(&f.git, &project, &[]), Source::Same));

    // Other settings make another jar, but for when it is built.
    let mut settings = project.settings.clone();
    settings.auto_build = false;
    let same = f.store.set(&project.id, settings.clone()).unwrap();
    assert!(matches!(look(&f.git, &same, &[]), Source::Same));
    settings.command.push_str(" && echo done");
    let other = f.store.set(&project.id, settings).unwrap();
    assert!(matches!(look(&f.git, &other, &[]), Source::Changed));
    fs::remove_dir_all(f.folder()).unwrap();
    assert!(matches!(look(&f.git, &other, &[]), Source::Unknown(_)));
}

#[test]
fn a_build_that_fails_says_why() {
    let f = Fixture::new();
    let project = f.add("echo Main.java:3: error: cannot find symbol && exit 4");
    match f.build(&project) {
        Err(ProjectError::Failed { name, code, why }) => {
            assert_eq!((name.as_str(), code), ("My Mod", Some(4)));
            assert_eq!(why.len(), 1);
            assert!(why[0].contains("cannot find symbol"));
        }
        other => panic!("{other:?}"),
    }
    // It went well, and there is no jar all the same.
    let project = f.store.add(f.settings("echo hi", "out/*.jar")).unwrap();
    assert_eq!(project.id, "my-mod-2");
    assert!(matches!(f.build(&project), Err(ProjectError::NoJar { .. })));
}

#[test]
fn a_build_can_be_cancelled() {
    let f = Fixture::new();
    let wait = if cfg!(windows) {
        "ping -n 60 127.0.0.1"
    } else {
        "sleep 60"
    };
    let project = f.add(wait);
    let build = Build {
        git: &f.git,
        project: &project,
        loader: ModLoader::Fabric,
        without: &[],
        log: &f.store.log("my-mod"),
    };
    let result = build.run(Some(&|| true), &mut |_| {});
    assert!(matches!(result, Err(ProjectError::Cancelled)), "{result:?}");
}

#[test]
fn the_jar_of_this_build_is_the_mod() {
    let f = Fixture::new();
    let libs = f.folder().join("build/libs");
    let pattern = JarPattern::parse("build/libs").unwrap();
    assert_eq!(pattern.to_string(), "build/libs/*.jar");
    let none = jar::Before::default();
    let missing = f.newest("build/libs", &none);
    assert!(matches!(missing, Err(ProjectError::NoJar { .. })));

    mod_jar(&libs.join("mymod-1.0.jar"), "1.0", 50);
    let before = pattern.before(&f.folder());
    let source = [
        ("fabric.mod.json", &*fabric("mymod", "1.1")),
        ("a/Main.java", ""),
    ];
    jar(&libs.join("mymod-1.1-sources.jar"), &source, 0);
    jar(&libs.join("mymod-1.1-SNAPSHOT.jar"), &source, 0);
    // Nothing of this build is the mod: what was there is.
    assert_eq!(f.newest("build/libs", &before).unwrap(), "mymod-1.0.jar");
    mod_jar(&libs.join("mymod-1.1.jar"), "1.1", 3);
    assert_eq!(f.newest("build/libs", &before).unwrap(), "mymod-1.1.jar");
    // A build that had nothing to do.
    let before = pattern.before(&f.folder());
    assert_eq!(f.newest("build/libs", &before).unwrap(), "mymod-1.1.jar");
    assert_eq!(
        f.newest("build/libs/mymod-1.0.jar", &before).unwrap(),
        "mymod-1.0.jar"
    );

    // The same version once more, with its libraries in it.
    mod_jar(&libs.join("mymod-1.1-all.jar"), "1.1", 2);
    for before in [before, pattern.before(&f.folder())] {
        match f.newest("build/libs", &before) {
            // Only one of them was written by this build.
            Ok(name) => assert_eq!(name, "mymod-1.1-all.jar"),
            Err(ProjectError::SeveralJars { files, example }) => {
                assert_eq!(
                    files,
                    ["build/libs/mymod-1.1-all.jar", "build/libs/mymod-1.1.jar"]
                );
                assert_eq!(example, "build/libs/*-all.jar");
                assert_eq!(f.newest(&example, &before).unwrap(), "mymod-1.1-all.jar");
            }
            Err(e) => panic!("{e}"),
        }
    }
}

#[test]
fn jars_that_are_no_mod_for_the_loader_are_named() {
    let f = Fixture::new();
    let none = jar::Before::default();
    let libs = f.folder().join("neoforge/build/libs");
    let toml =
        "modLoader=\"javafml\"\nloaderVersion=\"[1,)\"\nlicense=\"x\"\n[[mods]]\nmodId=\"mymod\"\n";
    jar(
        &libs.join("a.jar"),
        &[("META-INF/neoforge.mods.toml", toml)],
        9,
    );
    let error = f.newest("*/build/libs/*.jar", &none).unwrap_err();
    assert_eq!(
        error.to_string(),
        "neoforge/build/libs/a.jar is not a mod for Fabric, but for NeoForge"
    );
    // The folders of the other loaders are in the way only without one.
    mod_jar(&f.folder().join("fabric/build/libs/b.jar"), "1", 20);
    assert_eq!(f.newest("*/build/libs/*.jar", &none).unwrap(), "b.jar");
    let only_source = f.folder().join("build/libs/mymod-sources.jar");
    jar(
        &only_source,
        &[("fabric.mod.json", &fabric("mymod", "1"))],
        0,
    );
    let error = f.newest("build/libs", &none).unwrap_err();
    assert!(matches!(error, ProjectError::OnlySources(_)), "{error}");
}

#[test]
fn where_the_jar_is_stays_in_the_project() {
    for bad in [
        "../x.jar",
        "a/../../x.jar",
        "/abs/x.jar",
        "\\abs\\x.jar",
        "C:/x.jar",
        "C:\\x",
    ] {
        let parsed = JarPattern::parse(bad);
        assert!(matches!(parsed, Err(PatternError::Outside(_))), "{bad}");
    }
    assert_eq!(JarPattern::parse(" ./ "), Err(PatternError::Empty));
    let same = JarPattern::parse("build\\libs\\*-all.JAR").unwrap();
    assert_eq!(same.to_string(), "build/libs/*-all.JAR");
    let f = Fixture::new();
    let whole = f.folder().join("build").join("libs");
    let inside = JarPattern::parse_in(&f.folder(), whole.to_str().unwrap()).unwrap();
    assert_eq!(inside.to_string(), "build/libs/*.jar");
    let elsewhere = f.dir.path().join("x.jar");
    assert!(JarPattern::parse_in(&f.folder(), elsewhere.to_str().unwrap()).is_err());
}

#[test]
fn the_list_is_kept_and_checked() {
    let f = Fixture::new();
    assert!(f.store.list().unwrap().is_empty());
    let refused = |settings: ProjectSettings| f.store.add(settings).unwrap_err();
    assert!(matches!(
        refused(f.settings("  ", "x")),
        ProjectError::NoCommand
    ));
    assert!(matches!(
        refused(f.settings("a\nb", "x")),
        ProjectError::CommandLines
    ));
    assert!(matches!(
        refused(f.settings("a", "")),
        ProjectError::Pattern(_)
    ));
    let mut elsewhere = f.settings("a", "x");
    elsewhere.folder = "relative".into();
    assert!(matches!(
        refused(elsewhere.clone()),
        ProjectError::NotAbsolute(_)
    ));
    elsewhere.folder = f.folder().join("nothing");
    assert!(matches!(refused(elsewhere), ProjectError::NoFolder(_)));

    let one = f.add(" ./gradlew build ");
    assert_eq!(one.settings.command, "./gradlew build");
    assert!(matches!(
        refused(f.settings("b", "build/libs")),
        ProjectError::Twice(_)
    ));
    let two = f.store.add(f.settings("b", "fabric/build/libs")).unwrap();
    assert!(matches!(
        f.store.find("My mod"),
        Err(ProjectError::Ambiguous(_))
    ));
    assert_eq!(f.store.find(&two.id).unwrap(), two);
    let changed = f
        .store
        .change(&one.id, |p| p.file = Some("mymod-1.jar".into()));
    assert_eq!(f.store.find("mymod-1.jar").unwrap(), changed.unwrap());
    f.store.remove(&one.id).unwrap();
    assert_eq!(f.store.list().unwrap(), [two]);
    assert!(matches!(
        f.store.remove(&one.id),
        Err(ProjectError::NotFound(_))
    ));

    // A name that leads out of the mods folder, and a newer format.
    let path = f.dir.path().join("mod-projects/p/projects.json");
    let text = fs::read_to_string(&path).unwrap();
    let bad = text.replace("\"auto_build\"", "\"file\": \"../x.jar\", \"auto_build\"");
    fs::write(&path, bad).unwrap();
    assert!(matches!(f.store.list(), Err(ProjectError::Damaged { .. })));
    fs::write(&path, r#"{"schema": 99}"#).unwrap();
    assert!(matches!(f.store.list(), Err(ProjectError::Newer(_))));
}

#[test]
fn the_usual_way_to_build_is_suggested() {
    let f = Fixture::new();
    let folder = f.folder();
    let suggested = || suggest(&folder, ModLoader::Fabric).map(|s| (s.command, s.jar));
    let pair = |a: &str, b: &str| Some((a.to_owned(), b.to_owned()));
    assert_eq!(suggested(), None);
    fs::write(folder.join("pom.xml"), "").unwrap();
    assert_eq!(suggested(), pair("mvn package", "target/*.jar"));
    fs::write(folder.join("build.gradle"), "").unwrap();
    assert_eq!(suggested(), pair("gradle build", "build/libs/*.jar"));
    fs::write(folder.join("gradlew"), "").unwrap();
    let command = if cfg!(unix) {
        "sh ./gradlew"
    } else {
        "./gradlew"
    };
    assert_eq!(
        suggested(),
        pair(&format!("{command} build"), "build/libs/*.jar")
    );
    fs::create_dir(folder.join("fabric")).unwrap();
    fs::write(folder.join("fabric/build.gradle.kts"), "").unwrap();
    let whole = format!("{command} :fabric:build");
    assert_eq!(suggested(), pair(&whole, "fabric/build/libs/*.jar"));
}

#[test]
fn the_reason_is_found_in_long_output() {
    let lines = |text: &str| text.lines().map(str::to_owned).collect::<Vec<_>>();
    let gradle = lines(
        "> Task :compileJava FAILED\n\
         /p/Main.java:9: error: ';' expected\n\
         \x20   int a = 1\n\
         \x20            ^\n\
         1 error\n\
         \n\
         FAILURE: Build failed with an exception.\n\
         \n\
         * What went wrong:\n\
         Execution failed for task ':compileJava'.\n\
         > Compilation failed; see the compiler error output for details.\n\
         \n\
         * Try:\n\
         > Run with --info option to get more log output.\n\
         \n\
         BUILD FAILED in 3s",
    );
    let why = what_failed(&gradle);
    assert_eq!(why[..3], gradle[1..4]);
    assert_eq!(why[3..], gradle[9..11]);
    // Without either, its end tells the most.
    let other: Vec<String> = (0..100).map(|n| format!("line {n}")).collect();
    assert_eq!(what_failed(&other), other[88..]);
    assert!(what_failed(&[]).is_empty());
}
