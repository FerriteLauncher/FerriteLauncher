use super::*;
use std::io::Write as _;

use ferrite_mods::culprit::{Purpose, Verdict};
use ferrite_profile::LoaderSetting;

fn write(path: &Path, text: &str) {
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, text).unwrap();
}

fn write_mod(game: &Path, id: &str, needs: &[&str]) {
    let depends: serde_json::Map<String, serde_json::Value> = needs
        .iter()
        .map(|n| ((*n).to_owned(), "*".into()))
        .collect();
    let json = serde_json::json!({
        "schemaVersion": 1, "id": id, "version": "1.0.0", "name": id.to_uppercase(),
        "depends": depends,
    });
    let path = game.join("mods").join(format!("{id}.jar"));
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    let mut zip = zip::ZipWriter::new(fs::File::create(path).unwrap());
    zip.start_file::<_, ()>("fabric.mod.json", Default::default())
        .unwrap();
    zip.write_all(json.to_string().as_bytes()).unwrap();
    zip.finish().unwrap();
}

/// A Fabric profile with the mods a to e (`c` requires `a`), a config, a
/// log and two worlds.
fn setup() -> (tempfile::TempDir, Launcher, Profile, PathBuf) {
    let dir = tempfile::tempdir().unwrap();
    let launcher = Launcher::new(LauncherConfig::new(dir.path()));
    let mut profile = Profile::new("p", "P", "1.21.1");
    profile.loader = Some(LoaderSetting {
        kind: ModLoader::Fabric,
        version: Some("0.16.10".into()),
    });
    let game = profile.game_dir_path(launcher.layout());
    for id in ["a", "b", "d", "e"] {
        write_mod(&game, id, &[]);
    }
    write_mod(&game, "c", &["a"]);
    write(&game.join("mods/notes.txt"), "mine");
    write(&game.join("config/a.json"), "{}");
    write(&game.join("logs/latest.log"), "log");
    write(&game.join("screenshots/1.png"), "png");
    write(&game.join(".ferrite/profile_id"), "p\n");
    write(&game.join(".ferrite/mods.json"), "{}");
    write(&game.join(".ferrite/sandbox/home/x"), "the profile's");
    for world in ["One", "Two"] {
        write(&game.join("saves").join(world).join("level.dat"), world);
        write(&game.join("saves").join(world).join("session.lock"), "x");
    }
    (dir, launcher, profile, game)
}

fn options(problem: CulpritProblem) -> CulpritOptions {
    CulpritOptions {
        problem,
        world: None,
        keep: Vec::new(),
        needs: Vec::new(),
    }
}

/// Every file in `dir`, with its content and time of change.
fn snapshot(dir: &Path) -> BTreeMap<PathBuf, (Vec<u8>, std::time::SystemTime)> {
    let mut out = BTreeMap::new();
    let mut todo = vec![dir.to_owned()];
    while let Some(d) = todo.pop() {
        for e in fs::read_dir(d).unwrap() {
            let path = e.unwrap().path();
            if path.is_dir() {
                todo.push(path);
            } else {
                let changed = fs::metadata(&path).unwrap().modified().unwrap();
                out.insert(path.clone(), (fs::read(&path).unwrap(), changed));
            }
        }
    }
    out
}

fn names(dir: &Path) -> Vec<String> {
    snapshot(dir)
        .into_keys()
        .map(|p| {
            let inside = p.strip_prefix(dir).unwrap();
            inside.to_string_lossy().replace('\\', "/")
        })
        .collect()
}

fn set(files: &[&str]) -> BTreeSet<String> {
    files.iter().map(|f| (*f).to_owned()).collect()
}

#[test]
fn a_whole_search_reads_the_game_directory_only() {
    let (_dir, launcher, profile, game) = setup();
    let before = snapshot(&game);
    let mut search = launcher
        .new_culprit_search(&profile, &options(CulpritProblem::Other))
        .unwrap();
    assert_eq!(search.jar("a.jar").unwrap().title(), "A");
    let copy = launcher.layout().culprit_game_dir("p");
    let mut purposes = Vec::new();
    let verdict = loop {
        // As if the launcher had been closed after every start.
        assert_eq!(launcher.culprit_search("p").unwrap().unwrap(), search);
        let suspects = launcher.culprit_suspects(&profile, &search).unwrap();
        let attempt = match search.next(&suspects) {
            Next::Done(v) => break v,
            Next::Try(a) => a,
        };
        purposes.push(attempt.purpose);
        launcher
            .set_up_culprit_start(
                &profile,
                &search,
                &attempt.mods,
                &CancelToken::new(),
                &|_| {},
            )
            .unwrap();
        let there: BTreeSet<String> = names(&copy.join("mods")).into_iter().collect();
        let mut expected = attempt.mods.clone();
        expected.insert("notes.txt".into());
        assert_eq!(there, expected);
        assert!(!there.contains("c.jar") || there.contains("a.jar"));
        assert!(!copy.join("saves/One").exists());
        assert_eq!(
            names(&copy.join(".ferrite")),
            match purposes.len() {
                1 => vec!["mods.json"],
                _ => vec!["mods.json", "sandbox/home/own"],
            }
        );
        assert_eq!(
            fs::read_to_string(copy.join("config/a.json")).unwrap(),
            "{}"
        );

        // The game changes and deletes what it likes.
        write(&copy.join("config/a.json"), "broken");
        write(&copy.join(".ferrite/sandbox/home/own"), "the copy's");
        write(&copy.join("saves/New/level.dat"), "x");
        for jar in &attempt.mods {
            fs::remove_file(copy.join("mods").join(jar)).unwrap();
        }
        let there = attempt.mods.contains("c.jar") && attempt.mods.contains("d.jar");
        search.starts.push(CulpritStart {
            trial: Trial {
                mods: attempt.mods,
                outcome: if there {
                    Outcome::Happens
                } else {
                    Outcome::Gone
                },
            },
            by: AnsweredBy::Player,
            crash: None,
        });
        launcher.save_culprit_search("p", &search).unwrap();
        assert_eq!(snapshot(&game), before);
    };
    let Verdict::Found {
        culprits,
        leave_out,
        confirmed,
    } = verdict
    else {
        panic!("{verdict:?}")
    };
    let parts: BTreeSet<String> = culprits[0]
        .parts
        .iter()
        .flat_map(|p| p.files.clone())
        .collect();
    assert_eq!(parts, set(&["c.jar", "d.jar"]));
    assert!(confirmed && leave_out.len() == 1);
    assert_eq!(purposes[..2], [Purpose::Reproduce, Purpose::WithoutMods]);

    launcher.delete_culprit_copy("p").unwrap();
    assert!(!copy.exists() && launcher.culprit_search("p").unwrap().is_some());
    launcher.delete_culprit_search("p").unwrap();
    assert_eq!(launcher.culprit_search("p").unwrap(), None);
    launcher.delete_culprit_search("p").unwrap();
    assert_eq!(snapshot(&game), before);
}

#[test]
fn the_world_of_the_search_is_copied_afresh() {
    let (_dir, launcher, profile, game) = setup();
    let before = snapshot(&game);
    let search = launcher
        .new_culprit_search(
            &profile,
            &CulpritOptions {
                world: Some("Two".into()),
                ..options(CulpritProblem::Other)
            },
        )
        .unwrap();
    let copy = launcher.layout().culprit_game_dir("p");
    for _ in 0..2 {
        launcher
            .set_up_culprit_start(
                &profile,
                &search,
                &set(&["a.jar"]),
                &CancelToken::new(),
                &|_| {},
            )
            .unwrap();
        assert_eq!(
            names(&copy),
            [
                ".ferrite/mods.json",
                "config/a.json",
                "mods/a.jar",
                "mods/notes.txt",
                "saves/Two/level.dat"
            ]
        );
        assert_eq!(
            fs::read_to_string(copy.join("saves/Two/level.dat")).unwrap(),
            "Two"
        );
        write(&copy.join("saves/Two/level.dat"), "without its blocks");
        write(&copy.join("saves/Two/region/r.0.0.mca"), "x");
    }
    assert_eq!(snapshot(&game), before);
    let gone = CulpritOptions {
        world: Some("Three".into()),
        ..options(CulpritProblem::Other)
    };
    assert!(launcher.new_culprit_search(&profile, &gone).is_err());
}

#[test]
fn changed_mods_end_a_search() {
    let (_dir, launcher, profile, game) = setup();
    let search = launcher
        .new_culprit_search(&profile, &options(CulpritProblem::StartCrash))
        .unwrap();
    launcher.culprit_suspects(&profile, &search).unwrap();
    write_mod(&game, "f", &[]);
    fs::remove_file(game.join("mods/a.jar")).unwrap();
    write_mod(&game, "b", &["d", "e"]);
    let error = launcher.culprit_suspects(&profile, &search).unwrap_err();
    let LauncherError::Culprit(CulpritError::ModsChanged(change)) = &error else {
        panic!("{error:?}")
    };
    assert_eq!(
        *change,
        ModsChange {
            added: vec!["f.jar".into()],
            removed: vec!["a.jar".into()],
            replaced: vec!["b.jar".into()],
        }
    );
    assert_eq!(
        error.to_string(),
        "the mods changed since the search began (f.jar added, a.jar removed, b.jar replaced)"
    );
}

#[test]
fn mods_are_named_by_id_or_file() {
    let (_dir, launcher, profile, _) = setup();
    let search = launcher
        .new_culprit_search(
            &profile,
            &CulpritOptions {
                keep: vec!["A.JAR".into(), "d".into()],
                needs: vec![("b".into(), vec!["e.jar".into(), " d ".into()])],
                ..options(CulpritProblem::Other)
            },
        )
        .unwrap();
    assert_eq!(search.rules.keep, set(&["a.jar", "d.jar"]));
    assert_eq!(search.rules.needs["b.jar"], set(&["d.jar", "e.jar"]));
    let unknown = CulpritOptions {
        keep: vec!["zzz".into()],
        ..options(CulpritProblem::Other)
    };
    let error = launcher.new_culprit_search(&profile, &unknown).unwrap_err();
    assert_eq!(
        error.to_string(),
        "no installed mod has the id or file name \"zzz\""
    );
}

#[test]
fn a_profile_without_mods_and_a_damaged_search_say_so() {
    let (_dir, launcher, mut profile, game) = setup();
    write(&launcher.layout().culprit_file("p"), "{");
    assert!(matches!(
        launcher.culprit_search("p"),
        Err(LauncherError::Culprit(CulpritError::Damaged { .. }))
    ));
    // Starting over replaces it.
    let o = options(CulpritProblem::StartCrash);
    launcher.new_culprit_search(&profile, &o).unwrap();
    assert!(launcher.culprit_search("p").unwrap().is_some());

    fs::remove_dir_all(game.join("mods")).unwrap();
    assert!(matches!(
        launcher.new_culprit_search(&profile, &o),
        Err(LauncherError::Culprit(CulpritError::NoMods(_)))
    ));
    profile.loader = None;
    assert!(matches!(
        launcher.new_culprit_search(&profile, &o),
        Err(LauncherError::NoModLoader(_))
    ));
}
