//! The singleplayer worlds of a game directory, as the game's own list
//! shows them, and adding one from somewhere else ([`new`]). A world that
//! is there is never written to: it is the game's.
//!
//! A world is a folder in `saves`. Its name in the game is a value in the
//! folder's `level.dat` and often another one than the folder's: two
//! worlds called "New World" are in `New World` and `New World (1)`, and
//! renaming a world in the game keeps its folder. The game opens a world
//! by its folder, so that is what identifies a [`World`].

use std::cmp::Reverse;
use std::fs;
use std::io::{self, Read as _};
use std::path::{Path, PathBuf};

use ferrite_nbt::{Document, plain_text};
use flate2::read::GzDecoder;

pub mod new;

/// Folder of the worlds in the game directory.
pub const SAVES_DIR: &str = "saves";
/// What makes a folder a world: its data, or the version before.
const LEVEL_FILES: [&str; 2] = ["level.dat", "level.dat_old"];
/// The game holds a lock on it while the world is open.
const LOCK_FILE: &str = "session.lock";
const ICON_FILE: &str = "icon.png";
/// Most data read from a `level.dat`, unpacked. A usual one has some
/// kilobytes; mods can make it a few megabytes.
const MAX_LEVEL_BYTES: u64 = 64 << 20;
/// Largest icon read. The game's have 64 x 64 pixels.
const MAX_ICON_BYTES: u64 = 1 << 20;

#[derive(Debug, thiserror::Error)]
pub enum WorldsError {
    #[error("{path}: {error}")]
    Io {
        path: PathBuf,
        #[source]
        error: io::Error,
    },
    #[error("no world {world:?} in {saves}")]
    NotFound { world: String, saves: PathBuf },
    #[error("{name:?} is the name of more than one world; use the folder: {}", .folders.join(", "))]
    Ambiguous { name: String, folders: Vec<String> },
    #[error("the world {0:?} is open in a game; close the game first")]
    Open(String),
    #[error("the world {name:?} was not added: {error}")]
    NotAdded {
        name: String,
        #[source]
        error: ferrite_tree::TreeError,
    },
}

/// One world.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct World {
    /// Name of its folder in `saves`.
    pub folder: String,
    /// Its name in the game, without formatting codes; the folder's when
    /// it has none or it cannot be read.
    pub name: String,
    /// When it was last played, in seconds since 1970.
    pub last_played: Option<u64>,
    /// The Minecraft version it was last played in (known since 1.9).
    pub version: Option<String>,
    /// The picture the game took of it (a PNG file).
    pub icon: Option<Vec<u8>>,
    /// Its `level.dat` cannot be read. The game may offer to repair it.
    pub damaged: bool,
}

/// What a `level.dat` tells about its world.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LevelData {
    /// The world's name in the game, without formatting codes.
    pub name: Option<String>,
    /// When it was last played, in seconds since 1970.
    pub last_played: Option<u64>,
}

/// The worlds of `game_dir`, the last played one first, as in the game.
/// Folders without world data are left out, and so are those whose name
/// is not Unicode, which cannot be passed on to the game.
pub fn list(game_dir: &Path) -> Result<Vec<World>, WorldsError> {
    let saves = game_dir.join(SAVES_DIR);
    let io_err = |error| WorldsError::Io {
        path: saves.clone(),
        error,
    };
    let entries = match fs::read_dir(&saves) {
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
        other => other.map_err(io_err)?,
    };
    let mut worlds = Vec::new();
    for entry in entries {
        let entry = entry.map_err(io_err)?;
        let folder = entry.file_name().into_string();
        if let Ok(folder) = folder
            && !folder.starts_with(new::PART_PREFIX)
        {
            worlds.extend(read_world(&entry.path(), folder));
        }
    }
    worlds.sort_by(|a, b| {
        (Reverse(a.last_played), &a.folder).cmp(&(Reverse(b.last_played), &b.folder))
    });
    Ok(worlds)
}

/// Fails unless `game_dir` has a world in the folder `folder`. The game
/// would start and then say that it does not exist.
pub fn check_folder(game_dir: &Path, folder: &str) -> Result<(), WorldsError> {
    let saves = game_dir.join(SAVES_DIR);
    // One name, not a way to a folder elsewhere.
    let one_name = !folder.trim().is_empty()
        && Path::new(folder).file_name().and_then(|n| n.to_str()) == Some(folder);
    if one_name && is_world(&saves.join(folder)) {
        return Ok(());
    }
    Err(WorldsError::NotFound {
        world: folder.to_owned(),
        saves,
    })
}

/// The world of `game_dir` that `text` means: its folder or its name in
/// the game, the latter in any case. The folder wins, because no two
/// worlds share one.
pub fn find(game_dir: &Path, text: &str) -> Result<World, WorldsError> {
    let mut worlds = list(game_dir)?;
    if let Some(i) = worlds.iter().position(|w| w.folder == text) {
        return Ok(worlds.swap_remove(i));
    }
    let wanted = text.trim();
    let lower = wanted.to_lowercase();
    let tests: [&dyn Fn(&World) -> bool; 2] =
        [&|w| w.name == wanted, &|w| w.name.to_lowercase() == lower];
    for test in tests {
        let mut hits: Vec<World> = worlds.iter().filter(|w| test(w)).cloned().collect();
        match hits.len() {
            0 => {}
            1 => return Ok(hits.remove(0)),
            _ => {
                return Err(WorldsError::Ambiguous {
                    name: wanted.to_owned(),
                    folders: hits.into_iter().map(|w| w.folder).collect(),
                });
            }
        }
    }
    Err(WorldsError::NotFound {
        world: text.to_owned(),
        saves: game_dir.join(SAVES_DIR),
    })
}

/// Whether a game or a server has the world in the folder `world` open.
/// Since Minecraft 1.16 it holds a lock on the world's `session.lock`
/// until it closes the world; older ones are not noticed.
pub fn is_open(world: &Path) -> bool {
    let Some(mut file) = open_file(&world.join(LOCK_FILE)) else {
        return false;
    };
    #[cfg(unix)]
    {
        use std::os::fd::AsRawFd as _;
        let _ = &mut file;
        // SAFETY: all zeros is a valid `flock`: the whole file.
        let mut lock: libc::flock = unsafe { std::mem::zeroed() };
        lock.l_type = libc::F_RDLCK as _;
        lock.l_whence = libc::SEEK_SET as _;
        // SAFETY: the descriptor is open, and `lock` lives long enough.
        let asked = unsafe { libc::fcntl(file.as_raw_fd(), libc::F_GETLK, &mut lock) };
        asked == 0 && lock.l_type != libc::F_UNLCK as libc::c_short
    }
    #[cfg(windows)]
    {
        const ERROR_LOCK_VIOLATION: i32 = 33;
        // There nobody else can read what is locked.
        let read = file.read(&mut [0; 1]);
        read.is_err_and(|e| e.raw_os_error() == Some(ERROR_LOCK_VIOLATION))
    }
    #[cfg(not(any(unix, windows)))]
    {
        let _ = &mut file;
        false
    }
}

/// The name and the time of the last game that the `level.dat` in `bytes`
/// tells; `None` when it cannot be read.
pub fn read_level_data(bytes: &[u8]) -> Option<LevelData> {
    let level = parse_level(bytes)?;
    Some(LevelData {
        name: level.name,
        last_played: level.last_played,
    })
}

fn is_world(dir: &Path) -> bool {
    LEVEL_FILES.iter().any(|f| dir.join(f).is_file())
}

fn read_world(dir: &Path, folder: String) -> Option<World> {
    if !is_world(dir) {
        return None;
    }
    let [level, level_before] = LEVEL_FILES.map(|f| read_level(&dir.join(f)));
    let damaged = level.is_none();
    let level = level.or(level_before).unwrap_or_default();
    Some(World {
        name: level.name.unwrap_or_else(|| folder.clone()),
        folder,
        last_played: level.last_played,
        version: level.version,
        icon: read_icon(&dir.join(ICON_FILE)),
        damaged,
    })
}

#[derive(Default)]
struct Level {
    name: Option<String>,
    last_played: Option<u64>,
    version: Option<String>,
}

/// What a `level.dat` says, or `None` when it cannot be read.
fn read_level(path: &Path) -> Option<Level> {
    parse_level(io::BufReader::new(open_file(path)?))
}

fn parse_level(packed: impl io::Read) -> Option<Level> {
    let mut bytes = Vec::new();
    GzDecoder::new(packed)
        .take(MAX_LEVEL_BYTES + 1)
        .read_to_end(&mut bytes)
        .ok()?;
    if bytes.len() as u64 > MAX_LEVEL_BYTES {
        return None;
    }
    let doc = Document::parse(&bytes).ok()?;
    let data = doc.root.compound("Data")?;
    let text = |t: Option<String>| t.map(|t| plain_text(&t)).filter(|t| !t.is_empty());
    Some(Level {
        name: text(data.text("LevelName")),
        last_played: data
            .long("LastPlayed")
            .and_then(|ms| u64::try_from(ms / 1000).ok())
            .filter(|s| *s > 0),
        version: text(data.compound("Version").and_then(|v| v.text("Name"))),
    })
}

fn read_icon(path: &Path) -> Option<Vec<u8>> {
    let mut bytes = Vec::new();
    open_file(path)?
        .take(MAX_ICON_BYTES + 1)
        .read_to_end(&mut bytes)
        .ok()?;
    let fits = bytes.len() as u64 <= MAX_ICON_BYTES;
    (fits && is_png(&bytes)).then_some(bytes)
}

fn is_png(bytes: &[u8]) -> bool {
    bytes.starts_with(b"\x89PNG\r\n\x1a\n")
}

/// Open a regular file. Reading a pipe the game left there would never
/// end.
fn open_file(path: &Path) -> Option<fs::File> {
    path.is_file().then(|| fs::File::open(path).ok()).flatten()
}

#[cfg(test)]
mod tests;
