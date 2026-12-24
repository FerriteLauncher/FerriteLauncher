//! Ferrite's own folder in a game or server directory.
//!
//! Everything that Ferrite keeps in such a directory for itself is in
//! [`NOTES_DIR`]: the id of the profile, the records of what it installed,
//! the private directories of the sandbox. The rest of the directory
//! belongs to the game, its mods and the user. Each file has its name in
//! the crate that knows what is in it, as a path from the game directory
//! (`.ferrite/mods.json`), and is read and written here.
//!
//! The game can write to its directory and Ferrite is not sandboxed, so a
//! link in the place of the folder or of a file is never followed: it reads
//! as nothing, and writing replaces a file's link and refuses the folder's.

use std::fs;
use std::io::{self, Write as _};
use std::path::Path;

use ferrite_paths::{NOTES_DIR, PROFILE_ID_FILE};

/// Whether the directory `dir` has the folder, and no link in its place.
pub fn exist(dir: &Path) -> bool {
    fs::symlink_metadata(dir.join(NOTES_DIR)).is_ok_and(|m| m.is_dir())
}

/// What the file `file` (a path from `dir`, inside [`NOTES_DIR`]) holds.
/// `None` when it does not exist.
pub fn read(dir: &Path, file: &str) -> io::Result<Option<Vec<u8>>> {
    check(file);
    let path = dir.join(file);
    if !exist(dir) || !fs::symlink_metadata(&path).is_ok_and(|m| m.is_file()) {
        return Ok(None);
    }
    match fs::read(&path) {
        Ok(bytes) => Ok(Some(bytes)),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e),
    }
}

/// Write the file `file` in one step, so that it is never half written, and
/// make the folder (and `dir`) when it is missing.
pub fn write(dir: &Path, file: &str, bytes: &[u8]) -> io::Result<()> {
    check(file);
    make(dir)?;
    let path = dir.join(file);
    let mut part = path.clone().into_os_string();
    part.push(".ferrite-part");
    // Left by a program that was stopped, or a link.
    match fs::remove_file(&part) {
        Err(e) if e.kind() != io::ErrorKind::NotFound => return Err(e),
        _ => {}
    }
    let written = fs::File::create_new(&part)
        .and_then(|mut f| f.write_all(bytes))
        .and_then(|()| fs::rename(&part, &path));
    if written.is_err() {
        let _ = fs::remove_file(&part);
    }
    written
}

/// Make the folder in `dir`. Fails when something else has its name.
fn make(dir: &Path) -> io::Result<()> {
    if exist(dir) {
        return Ok(());
    }
    fs::create_dir_all(dir)?;
    match fs::create_dir(dir.join(NOTES_DIR)) {
        // Another thread can have made it.
        Err(_) if exist(dir) => Ok(()),
        Err(e) if e.kind() == io::ErrorKind::AlreadyExists => Err(io::Error::new(
            e.kind(),
            format!("{NOTES_DIR} is a link or a file, not a folder"),
        )),
        made => made,
    }
}

/// Whether `dir` holds nothing but the id of its profile: a directory that
/// Ferrite made and nobody has used yet.
pub fn only_id(dir: &Path) -> bool {
    let all = |dir: &Path, is: &dyn Fn(&std::ffi::OsStr) -> bool| {
        fs::read_dir(dir)
            .is_ok_and(|mut entries| entries.all(|e| e.is_ok_and(|e| is(&e.file_name()))))
    };
    let id = Path::new(PROFILE_ID_FILE).file_name();
    all(dir, &|name| name == NOTES_DIR)
        && (fs::symlink_metadata(dir.join(NOTES_DIR)).is_err()
            || exist(dir) && all(&dir.join(NOTES_DIR), &|name| Some(name) == id))
}

fn check(file: &str) {
    debug_assert!(
        file.strip_prefix(NOTES_DIR)
            .is_some_and(|f| f.starts_with('/')),
        "{file} is not in {NOTES_DIR}"
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    const FILE: &str = ".ferrite/mods.json";

    #[test]
    fn files_are_written_and_read() {
        let root = tempfile::tempdir().unwrap();
        let dir = root.path().join("game");
        assert_eq!(read(&dir, FILE).unwrap(), None);
        write(&dir, FILE, b"one").unwrap();
        write(&dir, FILE, b"two").unwrap();
        assert_eq!(read(&dir, FILE).unwrap().unwrap(), b"two");
        assert_eq!(read(&dir, ".ferrite/other").unwrap(), None);
        let left: Vec<_> = fs::read_dir(dir.join(NOTES_DIR)).unwrap().collect();
        assert_eq!(left.len(), 1, "{left:?}");

        // What a stopped program left is in nobody's way.
        fs::write(dir.join(".ferrite/mods.json.ferrite-part"), "half").unwrap();
        write(&dir, FILE, b"three").unwrap();
        assert_eq!(read(&dir, FILE).unwrap().unwrap(), b"three");
    }

    #[cfg(unix)]
    #[test]
    fn links_are_not_followed() {
        use std::os::unix::fs::symlink;

        let root = tempfile::tempdir().unwrap();
        let (dir, outside) = (root.path().join("game"), root.path().join("outside"));
        fs::create_dir_all(&dir).unwrap();
        fs::create_dir_all(&outside).unwrap();
        fs::write(outside.join("mods.json"), "theirs").unwrap();

        symlink(&outside, dir.join(NOTES_DIR)).unwrap();
        assert!(!exist(&dir));
        assert_eq!(read(&dir, FILE).unwrap(), None);
        assert!(write(&dir, FILE, b"ours").is_err());
        assert!(!only_id(&dir));

        fs::remove_file(dir.join(NOTES_DIR)).unwrap();
        fs::create_dir(dir.join(NOTES_DIR)).unwrap();
        for name in ["mods.json", "mods.json.ferrite-part"] {
            symlink(outside.join("mods.json"), dir.join(NOTES_DIR).join(name)).unwrap();
        }
        assert_eq!(read(&dir, FILE).unwrap(), None);
        write(&dir, FILE, b"ours").unwrap();
        assert_eq!(read(&dir, FILE).unwrap().unwrap(), b"ours");
        let theirs = fs::read_to_string(outside.join("mods.json")).unwrap();
        assert_eq!(theirs, "theirs");
    }

    #[test]
    fn a_directory_with_its_id_alone_is_unused() {
        let root = tempfile::tempdir().unwrap();
        let dir = root.path();
        assert!(only_id(dir));
        write(dir, PROFILE_ID_FILE, b"p\n").unwrap();
        assert!(only_id(dir));
        write(dir, FILE, b"{}").unwrap();
        assert!(!only_id(dir));
        fs::remove_file(dir.join(FILE)).unwrap();
        assert!(only_id(dir));
        fs::create_dir(dir.join("saves")).unwrap();
        assert!(!only_id(dir));
        assert!(!only_id(&dir.join("missing")));
    }
}
