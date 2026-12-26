use std::io::Write as _;

use flate2::Compression;
use flate2::write::GzEncoder;

use super::*;

pub const PNG: &[u8] = b"\x89PNG\r\n\x1a\npicture";

fn field(kind: u8, name: &str, value: &[u8]) -> Vec<u8> {
    let mut b = vec![kind];
    b.extend((name.len() as u16).to_be_bytes());
    b.extend(name.as_bytes());
    b.extend(value);
    b
}

fn text(name: &str, value: &str) -> Vec<u8> {
    let bytes = ferrite_nbt::encode_text(value);
    let len = (bytes.len() as u16).to_be_bytes();
    field(8, name, &[&len[..], &bytes].concat())
}

fn group(name: &str, fields: &[Vec<u8>]) -> Vec<u8> {
    field(10, name, &[&fields.concat()[..], &[0]].concat())
}

fn gzip(bytes: &[u8]) -> Vec<u8> {
    let mut e = GzEncoder::new(Vec::new(), Compression::fast());
    e.write_all(bytes).unwrap();
    e.finish().unwrap()
}

/// A `level.dat` like the game's, with values this crate does not read.
pub fn level(name: &str, played_ms: i64, version: Option<&str>) -> Vec<u8> {
    let mut data = vec![
        field(3, "GameType", &[0, 0, 0, 1]),
        text("LevelName", name),
        field(4, "LastPlayed", &played_ms.to_be_bytes()),
        group("Player", &[field(5, "Health", &[0x41, 0xa0, 0, 0])]),
    ];
    if let Some(v) = version {
        data.push(group(
            "Version",
            &[field(3, "Id", &[0, 0, 0x0f, 0x3c]), text("Name", v)],
        ));
    }
    gzip(&group("", &[group("Data", &data)]))
}

pub struct Game(tempfile::TempDir);

impl Game {
    pub fn new() -> Self {
        Self(tempfile::tempdir().unwrap())
    }

    pub fn dir(&self) -> &Path {
        self.0.path()
    }

    pub fn put(&self, folder: &str, file: &str, bytes: &[u8]) {
        let dir = self.dir().join(SAVES_DIR).join(folder);
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join(file), bytes).unwrap();
    }

    pub fn folders(&self) -> Vec<String> {
        let worlds = list(self.dir()).unwrap();
        worlds.into_iter().map(|w| w.folder).collect()
    }
}

#[test]
fn a_game_that_never_ran_has_no_worlds() {
    assert_eq!(list(Game::new().dir()).unwrap(), []);
}

#[test]
fn reads_what_the_game_wrote() {
    let game = Game::new();
    game.put(
        "New World (1)",
        "level.dat",
        &level("§aみんなの島§r", 1_700_000_000_999, Some("1.21.1")),
    );
    game.put("New World (1)", "icon.png", PNG);
    assert_eq!(
        list(game.dir()).unwrap(),
        [World {
            folder: "New World (1)".into(),
            name: "みんなの島".into(),
            last_played: Some(1_700_000_000),
            version: Some("1.21.1".into()),
            icon: Some(PNG.to_vec()),
            damaged: false,
        }]
    );
}

#[test]
fn the_last_played_world_is_first() {
    let game = Game::new();
    game.put("b", "level.dat", &level("B", 5_000, None));
    game.put("a", "level.dat", &level("A", 5_000, None));
    game.put("new", "level.dat", &level("New", 9_000, None));
    game.put("never", "level.dat", &level("Never", 0, None));
    assert_eq!(game.folders(), ["new", "a", "b", "never"]);
}

#[test]
fn only_folders_with_world_data_are_worlds() {
    let game = Game::new();
    game.put("notes", "readme.txt", b"x");
    fs::create_dir_all(game.dir().join("saves/odd/level.dat")).unwrap();
    fs::write(game.dir().join("saves/level.dat"), b"x").unwrap();
    assert_eq!(game.folders(), [""; 0]);
}

#[test]
fn a_damaged_world_is_listed_with_what_is_left() {
    let game = Game::new();
    let good = level("Castle", 5_000, Some("1.20.1"));
    game.put("cut", "level.dat", &good[..good.len() / 2]);
    game.put("saved", "level.dat", b"not gzip");
    game.put("saved", "level.dat_old", &good);
    game.put("saved", "icon.png", b"no picture");
    let worlds = list(game.dir()).unwrap();
    assert!(worlds.iter().all(|w| w.damaged && w.icon.is_none()));
    assert_eq!(worlds[0].name, "Castle");
    assert_eq!(worlds[1].name, "cut");
}

#[test]
fn a_world_without_a_name_is_called_like_its_folder() {
    let game = Game::new();
    game.put("plain", "level.dat", &level("", 1_000, None));
    let worlds = list(game.dir()).unwrap();
    assert_eq!(worlds[0].name, "plain");
    assert!(!worlds[0].damaged);
}

#[test]
fn finds_by_folder_then_by_name() {
    let game = Game::new();
    game.put("New World", "level.dat", &level("Castle", 3_000, None));
    game.put(
        "New World (1)",
        "level.dat",
        &level("New World", 2_000, None),
    );
    game.put("x", "level.dat", &level("Farm", 1_000, None));
    game.put("y", "level.dat", &level("farm", 1_000, None));
    let folder = |text: &str| find(game.dir(), text).map(|w| w.folder);
    // A folder's name, though another world is called that in the game.
    assert_eq!(folder("New World").unwrap(), "New World");
    assert_eq!(folder("castle").unwrap(), "New World");
    assert_eq!(folder("Farm").unwrap(), "x");
    assert_eq!(
        folder("FARM").unwrap_err().to_string(),
        "\"FARM\" is the name of more than one world; use the folder: x, y"
    );
    assert!(matches!(folder("Fort"), Err(WorldsError::NotFound { .. })));
}

#[test]
fn a_folder_is_one_name_in_saves() {
    let game = Game::new();
    game.put("World", "level.dat", b"even a damaged one");
    fs::write(game.dir().join("level.dat"), b"x").unwrap();
    assert!(check_folder(game.dir(), "World").is_ok());
    for wrong in [
        "",
        " ",
        ".",
        "..",
        "../saves/World",
        "World/",
        "./World",
        "Other",
    ] {
        assert!(check_folder(game.dir(), wrong).is_err(), "{wrong:?}");
    }
}

#[cfg(unix)]
#[test]
fn a_linked_world_counts_and_a_pipe_is_not_read() {
    let game = Game::new();
    let elsewhere = Game::new();
    elsewhere.put("Real", "level.dat", &level("Real", 1_000, None));
    fs::create_dir_all(game.dir().join(SAVES_DIR)).unwrap();
    let real = elsewhere.dir().join(SAVES_DIR).join("Real");
    std::os::unix::fs::symlink(real, game.dir().join("saves/link")).unwrap();
    std::os::unix::fs::symlink("/dev/zero", game.dir().join("saves/zero")).unwrap();
    game.put("dev", "level.dat_old", b"x");
    std::os::unix::fs::symlink("/dev/zero", game.dir().join("saves/dev/level.dat")).unwrap();
    assert_eq!(game.folders(), ["link", "dev"]);
}

#[cfg(target_os = "linux")]
#[test]
fn a_world_is_open_while_its_lock_is_held() {
    use std::os::fd::AsRawFd as _;
    let dir = tempfile::tempdir().unwrap();
    assert!(!is_open(dir.path()), "no lock file");
    let path = dir.path().join("session.lock");
    fs::write(&path, "\u{2603}").unwrap();
    assert!(!is_open(dir.path()), "left behind by a game that ended");

    let file = fs::File::options().write(true).open(&path).unwrap();
    // One of the same process that behaves like one of another, as Java's.
    // SAFETY: all zeros is a valid `flock`, and the descriptor is open.
    let mut lock: libc::flock = unsafe { std::mem::zeroed() };
    lock.l_type = libc::F_WRLCK as _;
    let locked = unsafe { libc::fcntl(file.as_raw_fd(), libc::F_OFD_SETLK, &lock) };
    assert_eq!(locked, 0);
    assert!(is_open(dir.path()));
    drop(file);
    assert!(!is_open(dir.path()));
}
