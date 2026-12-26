//! Adding a world that somebody has as a folder or a zip file, such as a
//! downloaded map or a backup.
//!
//! [`find`] says which worlds are in it, wherever they are: a zip has the
//! world itself, or its folder, or several. [`add`] copies one into `saves`,
//! always as a new folder. It shows up there once all of it is copied.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::time::Duration;

use ferrite_tree::{Step, Tree, TreeError, is_windows_name};

use crate::{
    ICON_FILE, LEVEL_FILES, LOCK_FILE, Level, MAX_ICON_BYTES, MAX_LEVEL_BYTES, SAVES_DIR, World,
    WorldsError, is_open, is_png, list, parse_level, read_world,
};

/// Begins the name of the folder in `saves` that a world is copied into
/// first.
pub(crate) const PART_PREFIX: &str = ".ferrite-part-";
/// How many folders down a world is looked for, as in
/// `.minecraft/saves/World`.
pub const DEPTH: usize = 3;
const LEFT_OVER_AFTER: Duration = Duration::from_secs(24 * 60 * 60);
/// Most characters of a new world's folder. The game takes as many.
const MAX_NAME: usize = 100;

/// A world that is not in a game directory yet.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NewWorld {
    /// Its name in the game, or the one of its folder.
    pub name: String,
    /// What its folder is to be called, if that is free.
    pub folder: String,
    pub last_played: Option<u64>,
    /// The Minecraft version it was last played in (known since 1.9).
    pub version: Option<String>,
    /// The picture the game took of it (a PNG file).
    pub icon: Option<Vec<u8>>,
    /// How much its files hold.
    pub bytes: u64,
    /// The zip file or folder it is in.
    path: PathBuf,
    tree: Tree,
}

/// The folders of `tree` that are worlds, with `/` between their parts, and
/// empty when the tree is one itself. Folders inside a world are its own.
pub fn folders(tree: &Tree) -> Vec<String> {
    let mut found: Vec<&str> = tree
        .files()
        .filter_map(|f| {
            let (dir, name) = f.rsplit_once('/').unwrap_or(("", f));
            let deep = dir.split('/').filter(|part| !part.is_empty()).count();
            (LEVEL_FILES.contains(&name) && deep <= DEPTH).then_some(dir)
        })
        .collect();
    found.sort_unstable();
    found.dedup();
    let all = found.clone();
    let is_in = |dir: &str, other: &str| {
        let rest = dir.strip_prefix(other);
        rest.is_some_and(|rest| other.is_empty() || rest.starts_with('/')) && dir != other
    };
    found.retain(|dir| !all.iter().any(|other| is_in(dir, other)));
    found.into_iter().map(str::to_owned).collect()
}

/// The world in the folder `folder` of `tree`, one of [`folders`].
pub fn read(tree: &Tree, folder: &str) -> Result<NewWorld, TreeError> {
    let world = tree.sub(folder)?.only(|name| name != LOCK_FILE);
    let level = |file: &str| {
        let bytes = world.read_file(file, MAX_LEVEL_BYTES).ok()?;
        parse_level(&bytes[..])
    };
    let level: Level = LEVEL_FILES.into_iter().find_map(level).unwrap_or_default();
    let icon = world.read_file(ICON_FILE, MAX_ICON_BYTES).ok();
    let path = match tree.is_zip() || folder.is_empty() {
        true => tree.path().to_owned(),
        false => tree.path().join(folder),
    };
    let own = folder.rsplit('/').next().filter(|f| !f.is_empty());
    let own = own.map(str::to_owned).unwrap_or_else(|| {
        let name = match tree.is_zip() {
            true => path.file_stem(),
            false => path.file_name(),
        };
        name.unwrap_or_default().to_string_lossy().into_owned()
    });
    Ok(NewWorld {
        name: level.name.unwrap_or_else(|| own.clone()),
        folder: folder_name(&own),
        last_played: level.last_played,
        version: level.version,
        icon: icon.filter(|bytes| is_png(bytes)),
        bytes: world.bytes(),
        path,
        tree: world,
    })
}

/// All worlds in the folder or zip file `path`.
pub fn find(path: &Path) -> Result<Vec<NewWorld>, TreeError> {
    let tree = Tree::look(path, DEPTH)?;
    folders(&tree).iter().map(|f| read(&tree, f)).collect()
}

/// `name` as a folder that every system can have.
fn folder_name(name: &str) -> String {
    let is_bad = |c: char| !is_windows_name(&format!("x{c}x"));
    let name: String = name
        .chars()
        .map(|c| if is_bad(c) { '_' } else { c })
        .take(MAX_NAME)
        .collect();
    let name = name.trim_end_matches([' ', '.']).trim_start();
    match (name, is_windows_name(name) && !name.starts_with('.')) {
        ("", _) => "World".into(),
        (name, true) => name.into(),
        (name, false) => format!("_{name}"),
    }
}

impl NewWorld {
    /// Whether it is a folder that a game has open. What is copied then may
    /// not fit together.
    pub fn is_open(&self) -> bool {
        self.path.is_dir() && is_open(&self.path)
    }

    /// Whether it is one of the worlds of `game_dir` already.
    pub fn is_in(&self, game_dir: &Path) -> bool {
        let real = |path: &Path| fs::canonicalize(path).ok();
        let saves = real(&game_dir.join(SAVES_DIR));
        let parent = self.path.parent().and_then(real);
        self.path.is_dir() && saves.is_some() && saves == parent
    }

    /// The worlds of `game_dir` that one may take it for: with the same name
    /// or folder.
    pub fn like(&self, game_dir: &Path) -> Result<Vec<World>, WorldsError> {
        let lower = |s: &str| s.to_lowercase();
        let mut worlds = list(game_dir)?;
        worlds.retain(|w| {
            lower(&w.name) == lower(&self.name) || lower(&w.folder) == lower(&self.folder)
        });
        Ok(worlds)
    }
}

/// Copy `world` into `game_dir` as a new world, and tell how far that is.
/// When a folder of its name is there, it gets a number behind it, as the
/// game does it.
pub fn add(game_dir: &Path, world: &NewWorld, step: Step<'_>) -> Result<World, WorldsError> {
    let saves = game_dir.join(SAVES_DIR);
    let io_err = |error| WorldsError::Io {
        path: saves.clone(),
        error,
    };
    if world.is_open() {
        return Err(WorldsError::Open(world.name.clone()));
    }
    fs::create_dir_all(&saves).map_err(io_err)?;
    remove_left_over(&saves).map_err(io_err)?;
    let part = saves.join(format!("{PART_PREFIX}{}", std::process::id()));
    let _ = fs::remove_dir_all(&part);
    // What makes it a world comes last, so that no game lists it before.
    let copied = world.tree.copy_to(&part, &LEVEL_FILES, step);
    let result = match copied {
        Ok(()) => put_in_place(&part, &saves, &world.folder).map_err(io_err),
        Err(error) => Err(WorldsError::NotAdded {
            name: world.name.clone(),
            error,
        }),
    };
    if result.is_err() {
        let _ = fs::remove_dir_all(&part);
    }
    let folder = result?;
    let added = read_world(&saves.join(&folder), folder.clone());
    added.ok_or(WorldsError::NotFound {
        world: folder,
        saves,
    })
}

/// Folders of a copy that was ended with the program. One that is newer may
/// be the copy of another Ferrite.
fn remove_left_over(saves: &Path) -> io::Result<()> {
    for entry in fs::read_dir(saves)? {
        let entry = entry?;
        let name = entry.file_name();
        if !name.to_string_lossy().starts_with(PART_PREFIX) || !entry.file_type()?.is_dir() {
            continue;
        }
        let age = entry.metadata()?.modified()?.elapsed();
        if age.is_ok_and(|age| age > LEFT_OVER_AFTER) {
            fs::remove_dir_all(entry.path())?;
        }
    }
    Ok(())
}

/// Give the folder `part` the name `name` in `saves`, or the next free one
/// after it.
fn put_in_place(part: &Path, saves: &Path, name: &str) -> io::Result<String> {
    let mut taken = Vec::new();
    for entry in fs::read_dir(saves)? {
        // Also where two names may differ in their case alone.
        taken.push(entry?.file_name().to_string_lossy().to_lowercase());
    }
    let numbered = (1..).map(|n| format!("{name} ({n})"));
    let folder = std::iter::once(name.to_owned())
        .chain(numbered)
        .find(|f| !taken.contains(&f.to_lowercase()))
        .expect("some number is free");
    fs::rename(part, saves.join(&folder))?;
    Ok(folder)
}

#[cfg(test)]
mod tests;
