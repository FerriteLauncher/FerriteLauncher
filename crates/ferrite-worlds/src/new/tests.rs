use std::fs::File;
use std::io::Write as _;

use ferrite_tree::Progress;

use super::*;
use crate::tests::{Game, PNG, level};

fn go_on(_: Progress) -> bool {
    true
}

/// A zip with these files, those of `worlds` being worlds of these names.
fn zip(path: &Path, worlds: &[(&str, &str)], others: &[&str]) {
    let mut zip = zip::ZipWriter::new(File::create(path).unwrap());
    let mut put = |name: String, bytes: &[u8]| {
        zip.start_file::<_, ()>(name, Default::default()).unwrap();
        zip.write_all(bytes).unwrap();
    };
    for (folder, name) in worlds {
        put(
            format!("{folder}level.dat"),
            &level(name, 5000, Some("1.20.4")),
        );
        put(format!("{folder}region/r.0.0.mca"), b"chunks");
        put(format!("{folder}session.lock"), b"x");
        put(format!("{folder}icon.png"), PNG);
    }
    for other in others {
        put((*other).to_owned(), b"x");
    }
    drop(put);
    zip.finish().unwrap();
}

#[test]
fn worlds_are_found_wherever_they_are_in_a_zip() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("My map.zip");
    let folders = |worlds: &[(&str, &str)], others: &[&str]| {
        zip(&path, worlds, others);
        let found = find(&path).unwrap();
        let both = found.into_iter().map(|w| (w.folder, w.name));
        both.collect::<Vec<_>>()
    };
    let pair = |a: &str, b: &str| (a.to_owned(), b.to_owned());
    // Without a folder, the zip gives it its name.
    assert_eq!(folders(&[("", "Map")], &[]), [pair("My map", "Map")]);
    let nested = folders(&[("Map v2/The world/", "Map")], &["Map v2/read me.txt"]);
    assert_eq!(nested, [pair("The world", "Map")]);
    let two = [("a/", "A"), ("saves/b/", "B")];
    assert_eq!(folders(&two, &[]), [pair("a", "A"), pair("b", "B")]);
    // A world inside another one is part of that.
    assert_eq!(folders(&[("a/", "A"), ("a/old/", "B")], &[]).len(), 1);
    assert_eq!(folders(&[("1/2/3/4/", "A")], &["level.txt"]), []);
}

#[test]
fn a_world_is_added_beside_the_ones_that_are_there() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("map.zip");
    zip(&path, &[("Map/", "The map")], &["Map/read me.txt"]);
    let game = Game::new();
    let found = find(&path).unwrap();
    let [world] = &found[..] else {
        panic!("{found:?}")
    };
    assert_eq!(world.version.as_deref(), Some("1.20.4"));
    assert_eq!(world.last_played, Some(5));
    assert_eq!(world.icon.as_deref(), Some(PNG));
    assert_eq!(world.like(game.dir()).unwrap(), []);
    let added = add(game.dir(), world, &go_on).unwrap();
    assert_eq!((&added.folder[..], &added.name[..]), ("Map", "The map"));
    let saves = game.dir().join(SAVES_DIR);
    assert_eq!(
        fs::read(saves.join("Map/region/r.0.0.mca")).unwrap(),
        b"chunks"
    );
    // The lock belongs to the game that had it open.
    assert!(!saves.join("Map/session.lock").exists());

    fs::write(saves.join("Map/mine"), "x").unwrap();
    assert_eq!(world.like(game.dir()).unwrap()[0].folder, "Map");
    let again = add(game.dir(), world, &go_on).unwrap();
    assert_eq!(again.folder, "Map (1)");
    assert!(saves.join("Map/mine").exists() && !saves.join("Map (1)/mine").exists());
    assert_eq!(fs::read_dir(&saves).unwrap().count(), 2);
}

#[test]
fn a_folder_is_a_world_too() {
    let (game, other) = (Game::new(), Game::new());
    other.put("Home", "level.dat", &level("My home", 7000, None));
    other.put("Home/data", "a.dat", b"a");
    let folder = other.dir().join(SAVES_DIR).join("Home");
    // The world, and a folder of worlds.
    for path in [&folder, folder.parent().unwrap()] {
        let found = find(path).unwrap();
        assert_eq!(found.len(), 1);
        assert_eq!(
            (&found[0].folder[..], &found[0].name[..]),
            ("Home", "My home")
        );
        assert!(found[0].is_in(other.dir()) && !found[0].is_in(game.dir()));
        assert!(!found[0].is_open());
        add(game.dir(), &found[0], &go_on).unwrap();
    }
    let mut folders = game.folders();
    folders.sort();
    assert_eq!(folders, ["Home", "Home (1)"]);
    let copied = game.dir().join(SAVES_DIR).join("Home/data/a.dat");
    assert_eq!(fs::read(copied).unwrap(), b"a");
}

#[test]
fn nothing_is_left_of_a_world_that_was_not_added() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("map.zip");
    let game = Game::new();
    game.put(".ferrite-part-1", "region", b"now");
    zip(&path, &[("Map/", "Map")], &[]);
    let world = find(&path).unwrap().remove(0);
    let stopped = add(game.dir(), &world, &|p| {
        // While it is copied it is no world yet.
        assert!(game.folders().is_empty());
        p.files < 3
    });
    assert!(matches!(
        stopped,
        Err(WorldsError::NotAdded {
            error: TreeError::Cancelled,
            ..
        })
    ));
    zip(&path, &[("Map/", "Map")], &["Map/../../out"]);
    let world = find(&path).unwrap().remove(0);
    assert!(add(game.dir(), &world, &go_on).is_err());
    assert!(!game.dir().join("out").exists());
    // The part of another Ferrite, which may be at work.
    let saves = game.dir().join(SAVES_DIR);
    assert_eq!(fs::read_dir(&saves).unwrap().count(), 1);
    let mut open = File::options();
    #[cfg(not(windows))]
    open.read(true);
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt as _;
        // Without this flag Windows opens no folders.
        const FILE_FLAG_BACKUP_SEMANTICS: u32 = 0x0200_0000;
        open.write(true).custom_flags(FILE_FLAG_BACKUP_SEMANTICS);
    }
    let part = open.open(saves.join(".ferrite-part-1")).unwrap();
    let long_ago = std::time::SystemTime::now() - 2 * LEFT_OVER_AFTER;
    let is_old = part.set_modified(long_ago).is_ok();
    drop(part);
    if is_old {
        remove_left_over(&saves).unwrap();
        assert_eq!(fs::read_dir(&saves).unwrap().count(), 0);
    }
}

#[test]
fn every_system_can_have_the_folder() {
    let names = [
        ("Map: the end?", "Map_ the end_"),
        ("..", "World"),
        ("nul", "_nul"),
        (".hidden", "_.hidden"),
        (" 日本 ", "日本"),
        ("", "World"),
    ];
    for (name, folder) in names {
        assert_eq!(folder_name(name), folder, "{name}");
    }
    assert_eq!(folder_name(&"x".repeat(500)).len(), MAX_NAME);
}
