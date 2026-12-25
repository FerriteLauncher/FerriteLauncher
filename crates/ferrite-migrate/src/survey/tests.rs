use std::fs;

use tempfile::TempDir;

use super::*;

fn write(root: &Path, path: &str) {
    let path = root.join(path);
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(&path, path.file_name().unwrap().to_str().unwrap()).unwrap();
}

fn instance(kind: Kind, dir: &Path) -> Instance {
    fs::write(dir.join("options.txt"), "options.txt").unwrap();
    Instance::new(kind, "key", "Name", dir.to_owned())
}

fn look(instance: &Instance, options: &Options) -> Survey {
    survey(instance, options, &CancelToken::new()).unwrap()
}

/// The paths of files as text, and what was left out.
fn paths(survey: &Survey) -> (Vec<String>, Vec<(String, Reason)>) {
    let text = |p: &Path| p.to_string_lossy().replace('\\', "/");
    let mut files: Vec<String> = survey
        .entries
        .iter()
        .filter(|e| !e.is_dir)
        .map(|e| text(&e.to))
        .collect();
    files.sort();
    let left = survey
        .left_out
        .iter()
        .map(|l| (text(&l.path), l.reason.clone()))
        .collect();
    (files, left)
}

#[test]
fn parts_and_what_stays() {
    let dir = TempDir::new().unwrap();
    let root = dir.path().join(".minecraft");
    for path in [
        "saves/New World/level.dat",
        "saves/New World/session.lock",
        "saves/New World/region/r.0.0.mca",
        "mods/a.jar",
        "mods/b.jar.disabled",
        "mods/.index/a.pw.toml",
        "config/x/logs/keep.txt",
        "config/ias.json",
        "resourcepacks/p.zip",
        "screenshots/1.png",
        "schematics/house.litematic",
        "logs/latest.log",
        "hs_err_pid12.log",
        "versions/1.21.1/1.21.1.jar",
        "assets/x",
        "launcher_accounts.json",
        "launcher_profiles.json",
        "ferrite-mods.json",
        ".ferrite/profile_id",
    ] {
        write(&root, path);
    }
    let survey = look(&instance(Kind::Official, &root), &Options::default());
    let (files, left) = paths(&survey);
    assert_eq!(
        files,
        [
            "config/x/logs/keep.txt",
            "mods/a.jar",
            "mods/b.jar.disabled",
            "options.txt",
            "resourcepacks/p.zip",
            "saves/New World/level.dat",
            "saves/New World/region/r.0.0.mca",
            "schematics/house.litematic",
            "screenshots/1.png",
        ]
    );
    let left: Vec<(&str, &Reason)> = left.iter().map(|(p, r)| (&**p, r)).collect();
    assert_eq!(
        left,
        [
            (".ferrite", &Reason::Launchers),
            ("assets", &Reason::Launchers),
            ("config/ias.json", &Reason::Accounts),
            ("ferrite-mods.json", &Reason::Launchers),
            ("hs_err_pid12.log", &Reason::MadeAnew),
            ("launcher_accounts.json", &Reason::Accounts),
            ("launcher_profiles.json", &Reason::Launchers),
            ("logs", &Reason::MadeAnew),
            ("mods/.index", &Reason::Launchers),
            ("saves/New World/session.lock", &Reason::MadeAnew),
            ("versions", &Reason::Launchers),
        ]
    );
    let amounts = survey.amounts();
    assert_eq!(amounts[&Part::Worlds].files, 2);
    assert_eq!(amounts[&Part::Mods].files, 3);
    assert_eq!(amounts[&Part::Settings].files, 1);
    assert_eq!(amounts[&Part::Other].bytes, "house.litematic".len() as u64);

    // For one that keeps nothing of its own in the game directory, a
    // folder of such a name is the user's.
    let survey = look(&instance(Kind::Prism, &root), &Options::default());
    assert!(paths(&survey).0.contains(&"assets/x".to_owned()));
}

#[test]
fn mods_that_atlauncher_switched_off() {
    let dir = TempDir::new().unwrap();
    write(dir.path(), "mods/a.jar");
    write(dir.path(), "mods/twice.jar.disabled");
    write(dir.path(), "disabledmods/b.jar");
    write(dir.path(), "disabledmods/twice.jar");
    let survey = look(&instance(Kind::AtLauncher, dir.path()), &Options::default());
    let (mut files, left) = paths(&survey);
    files.retain(|f| f != "options.txt");
    assert_eq!(
        files,
        [
            "mods/a.jar",
            "mods/b.jar.disabled",
            "mods/twice.jar.disabled"
        ]
    );
    assert_eq!(left.len(), 1);
    assert_eq!(left[0].1, Reason::Twice);
}

#[test]
fn other_instances_and_ferrite_inside() {
    let dir = TempDir::new().unwrap();
    let root = fs::canonicalize(dir.path()).unwrap();
    write(&root, "packs/one/options.txt");
    write(&root, "ferrite-data/x");
    write(&root, "saves/w/level.dat");
    let mut instance = instance(Kind::Folder, &root);
    instance.others = vec![root.join("packs/one")];
    let options = Options {
        never: vec![root.join("ferrite-data")],
        ..Options::default()
    };
    let survey = look(&instance, &options);
    let (files, left) = paths(&survey);
    assert_eq!(files, ["options.txt", "saves/w/level.dat"]);
    assert_eq!(left.len(), 2);
    assert_eq!(left[1].1, Reason::AnotherInstance);
}

#[test]
fn nothing_there() {
    let dir = TempDir::new().unwrap();
    let mut instance = instance(Kind::Folder, dir.path());
    instance.game_dir = dir.path().join("none");
    assert_eq!(look(&instance, &Options::default()), Survey::default());

    instance.game_dir = dir.path().to_owned();
    let cancel = CancelToken::new();
    cancel.cancel();
    let error = survey(&instance, &Options::default(), &cancel).unwrap_err();
    assert_eq!(error.kind(), io::ErrorKind::Interrupted);
}

#[cfg(unix)]
#[test]
fn links() {
    use std::os::unix::fs::symlink;

    let dir = TempDir::new().unwrap();
    let root = fs::canonicalize(dir.path()).unwrap();
    let game = root.join("launcher/instances/a");
    write(&root, "launcher/shared/options.txt");
    write(&root, "launcher/accounts.json");
    write(&root, "elsewhere/saves/w/level.dat");
    write(&root, "elsewhere/secret.txt");
    write(&game, "mods/a.jar");
    symlink("../../../shared", game.join("mods/shared")).unwrap();
    symlink(root.join("elsewhere/saves"), game.join("saves")).unwrap();
    symlink(root.join("elsewhere/secret.txt"), game.join("notes.txt")).unwrap();
    symlink("../../accounts.json", game.join("harmless.json")).unwrap();
    symlink("..", game.join("mods/round")).unwrap();
    symlink("nowhere", game.join("broken")).unwrap();
    let pipe = std::ffi::CString::new(game.join("pipe").to_str().unwrap()).unwrap();
    // SAFETY: the path ends with a zero.
    assert_eq!(unsafe { libc::mkfifo(pipe.as_ptr(), 0o600) }, 0);

    let mut instance = instance(Kind::Prism, &game);
    instance.own = vec![root.join("launcher")];
    let survey = look(&instance, &Options::default());
    let (files, left) = paths(&survey);
    assert_eq!(
        files,
        ["mods/a.jar", "mods/shared/options.txt", "options.txt"]
    );
    assert_eq!(
        left,
        [
            ("broken".to_owned(), Reason::BrokenLink),
            ("harmless.json".to_owned(), Reason::Accounts),
            ("mods/round".to_owned(), Reason::BrokenLink),
            (
                "notes.txt".to_owned(),
                Reason::Link(root.join("elsewhere/secret.txt"))
            ),
            ("pipe".to_owned(), Reason::Special),
            (
                "saves".to_owned(),
                Reason::Link(root.join("elsewhere/saves"))
            ),
        ]
    );
    assert!(survey.has_links());

    let options = Options {
        follow_links: true,
        ..Options::default()
    };
    let survey = look(&instance, &options);
    let (files, left) = paths(&survey);
    assert!(files.contains(&"saves/w/level.dat".to_owned()));
    assert!(files.contains(&"notes.txt".to_owned()));
    // Never these, wherever a link says they are.
    assert!(left.contains(&("harmless.json".to_owned(), Reason::Accounts)));
}

#[test]
fn pandoras_mods_while_a_game_runs() {
    let dir = TempDir::new().unwrap();
    let game = dir.path().join("x/.minecraft");
    write(&game, "mods/copy.jar");
    write(&game, "config/a.txt");
    for name in ["own.jar", ".My pack.aux.json", ".pandora.a.jar", "a.json"] {
        write(&dir.path().join("x/original_mods"), name);
    }
    let mut instance = instance(Kind::Pandora, &game);
    instance.mods_dir = Some(dir.path().join("x/original_mods"));
    let survey = look(&instance, &Options::default());
    let (files, left) = paths(&survey);
    assert_eq!(
        files,
        ["config/a.txt", "mods/a.json", "mods/own.jar", "options.txt"]
    );
    assert_eq!(
        left,
        [
            ("mods/.My pack.aux.json".to_owned(), Reason::Launchers),
            ("mods/.pandora.a.jar".to_owned(), Reason::Launchers),
        ]
    );
    let mods = survey.entries.iter().find(|e| e.to == Path::new("mods"));
    assert_eq!(mods.unwrap().part, Part::Mods);
}

/// Folders that its instances share are links to one place.
#[cfg(unix)]
#[test]
fn pandoras_shared_folders() {
    let dir = TempDir::new().unwrap();
    let root = dir.path();
    let game = root.join("instances/x/.minecraft");
    write(&root.join("synced/saves/World"), "level.dat");
    fs::create_dir_all(&game).unwrap();
    std::os::unix::fs::symlink(root.join("synced/saves"), game.join("saves")).unwrap();
    let mut instance = instance(Kind::Pandora, &game);
    instance.own.push(root.to_owned());
    let (files, left) = paths(&look(&instance, &Options::default()));
    assert_eq!(files, ["options.txt", "saves/World/level.dat"]);
    assert_eq!(left, []);
}
