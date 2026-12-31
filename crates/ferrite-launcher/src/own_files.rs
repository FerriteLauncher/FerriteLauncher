//! What a sandboxed game may use anyway: its own folder, Ferrite's shared
//! files, its Java, and the folders that the player chose.
//!
//! Where nobody tells which files the sandbox refused, the launcher goes by
//! what the game says (see `ferrite-app`). Java says that access is denied
//! for more reasons than the sandbox, such as a file that is read-only, so
//! what it says of these files is looked at more closely.

use std::fs;
use std::path::{Path, PathBuf};

use ferrite_sandbox::GameFiles;
use ferrite_sandbox::access::Target;

use crate::{Launcher, Prepared};

/// The files that a sandboxed game may use anyway.
#[derive(Debug, Clone)]
pub struct OwnFiles {
    game_dir: PathBuf,
    /// Where they really are, and whether the game may write there.
    folders: Vec<(PathBuf, bool)>,
}

impl Launcher {
    /// The files that a sandboxed game started from `prepared` may use anyway.
    pub fn own_files(&self, prepared: &Prepared) -> OwnFiles {
        OwnFiles::new(self.game_files(prepared))
    }
}

impl OwnFiles {
    fn new(files: GameFiles) -> Self {
        let java = ferrite_sandbox::java_home(&files.java_executable);
        let shared = files.writable.into_iter().map(|path| (path, true));
        let chosen = files.chosen.into_iter().map(|f| (f.path, f.write));
        let read_only = files.read_only.into_iter().chain(java);
        let folders = [(files.game_dir.clone(), true)]
            .into_iter()
            .chain(shared)
            .chain(chosen)
            .chain(read_only.map(|path| (path, false)))
            .map(|(path, write)| (real(&path), write))
            .collect();
        OwnFiles {
            game_dir: files.game_dir,
            folders,
        }
    }

    /// What the sandbox refused when the game says that access to `path` is
    /// denied, or `None` if that was not the sandbox.
    pub fn refused(&self, path: &Path) -> Option<Target> {
        let file = |path: PathBuf, write| Some(Target::File { path, write });
        let real = real(path);
        let own = self.folders.iter().filter(|(own, _)| real.starts_with(own));
        let Some(may_write) = own.map(|(_, write)| *write).max() else {
            // A link in the game's folder can lead out of it. What the player
            // could allow is where it leads.
            return match self.is_in_game_dir(path) {
                true => file(without_prefix(real), false),
                false => file(path.to_owned(), false),
            };
        };
        if !ferrite_confine::is_open_to_game(&self.game_dir, path, may_write) {
            return file(path.to_owned(), false);
        }
        // What may be read is refused only to who wants to change it.
        match may_write {
            true => None,
            false => file(path.to_owned(), true),
        }
    }

    fn is_in_game_dir(&self, path: &Path) -> bool {
        path.starts_with(&self.game_dir)
    }
}

/// `path` with all links followed, also where its end is not there.
fn real(path: &Path) -> PathBuf {
    for folder in path.ancestors() {
        if let Ok(real) = fs::canonicalize(folder) {
            return match path.strip_prefix(folder) {
                Ok(rest) if !rest.as_os_str().is_empty() => real.join(rest),
                _ => real,
            };
        }
    }
    path.to_owned()
}

/// `path` as people write it, without what Windows puts before a real path.
fn without_prefix(path: PathBuf) -> PathBuf {
    let text = path.to_string_lossy();
    match text.strip_prefix(r"\\?\") {
        Some(rest) if rest.as_bytes().get(1) == Some(&b':') => PathBuf::from(rest),
        _ => path,
    }
}

#[cfg(test)]
mod tests {
    use ferrite_sandbox::SharedFolder;

    use super::*;

    #[test]
    fn only_what_the_sandbox_refused_is_told() {
        let dir = tempfile::tempdir().unwrap();
        let at = |path: &str| dir.path().join(path);
        for folder in ["game/config", "libraries", "jdk/bin", "maps", "plans"] {
            fs::create_dir_all(at(folder)).unwrap();
        }
        let own = OwnFiles::new(GameFiles {
            java_executable: at("jdk/bin/java"),
            game_dir: at("game"),
            read_only: vec![at("libraries")],
            writable: vec![at("skins")],
            chosen: vec![
                SharedFolder::read_only(at("maps")),
                SharedFolder::writable(at("plans")),
            ],
        });
        let file = |path: &str, write| {
            Some(Target::File {
                path: at(path),
                write,
            })
        };
        // On Windows nothing here has the sandbox's entry yet, as no game was
        // started: see `ferrite-confine`'s test `escape`.
        if !cfg!(windows) {
            for path in ["game", "game/config/x/.git", "skins/a", "plans/a"] {
                assert_eq!(own.refused(&at(path)), None, "{path}");
            }
            for path in ["libraries/a.jar", "maps", "jdk/lib/modules"] {
                assert_eq!(own.refused(&at(path)), file(path, true), "{path}");
            }
        }
        for path in ["secret", "games", "elsewhere/game"] {
            assert_eq!(own.refused(&at(path)), file(path, false), "{path}");
        }
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink(at("elsewhere"), at("game/saves")).unwrap();
            fs::create_dir(at("elsewhere")).unwrap();
            let Some(Target::File { path, write: false }) = own.refused(&at("game/saves/a")) else {
                panic!("not told");
            };
            assert_eq!(path, fs::canonicalize(at("elsewhere")).unwrap().join("a"));
        }
    }
}
