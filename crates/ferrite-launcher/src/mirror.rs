//! Making one directory a copy of another, again and again.
//!
//! A file whose size and time of change are those of the original is not
//! copied again, so bringing a copy up to date after a game wrote into it
//! costs only what the game changed. The original is only read.

use std::collections::BTreeSet;
use std::ffi::OsString;
use std::fs::{self, File, Metadata};
use std::io;
use std::path::{Path, PathBuf};

/// What to do with an entry of the original or the copy.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Rule {
    /// The copy has it as the original does.
    Copy,
    /// The copy does not have it.
    LeaveOut,
    /// Not copied, and one that the copy has stays as it is.
    Ignore,
}

/// Bytes and files copied so far.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Copied {
    pub files: u64,
    pub bytes: u64,
}

#[derive(Debug, thiserror::Error)]
pub enum MirrorError {
    #[error("could not copy {path}")]
    Io {
        path: PathBuf,
        #[source]
        source: io::Error,
    },
    #[error("cancelled")]
    Cancelled,
}

fn at(path: &Path) -> impl FnOnce(io::Error) -> MirrorError + '_ {
    move |source| MirrorError::Io {
        path: path.to_owned(),
        source,
    }
}

/// Make `to` a copy of `from`. `rule` is asked about each entry, by its
/// path inside `from`. Links in `from` are followed: the copy gets what
/// they lead to, so writing into it reaches nothing else.
pub fn mirror(
    from: &Path,
    to: &Path,
    rule: &dyn Fn(&Path) -> Rule,
    is_cancelled: &dyn Fn() -> bool,
    on_copied: &dyn Fn(Copied),
) -> Result<(), MirrorError> {
    fs::create_dir_all(to).map_err(at(to))?;
    let mut mirror = Mirror {
        // `to` may lie inside `from`.
        open: vec![fs::canonicalize(to).map_err(at(to))?],
        rule,
        is_cancelled,
        on_copied,
        copied: Copied::default(),
    };
    mirror.directory(from, to, Path::new(""))
}

struct Mirror<'a> {
    rule: &'a dyn Fn(&Path) -> Rule,
    is_cancelled: &'a dyn Fn() -> bool,
    on_copied: &'a dyn Fn(Copied),
    copied: Copied,
    /// The directories being copied, from the outermost, to notice a link
    /// that leads back into one of them.
    open: Vec<PathBuf>,
}

impl Mirror<'_> {
    fn directory(&mut self, from: &Path, to: &Path, inside: &Path) -> Result<(), MirrorError> {
        let real = match fs::canonicalize(from) {
            Ok(real) => real,
            // The game makes a game directory that is not there yet.
            Err(e) if e.kind() == io::ErrorKind::NotFound && inside.as_os_str().is_empty() => {
                return self.clean(to, inside, &BTreeSet::new());
            }
            Err(e) => return Err(at(from)(e)),
        };
        if self.open.contains(&real) {
            return Ok(());
        }
        self.open.push(real);
        let mut names = BTreeSet::new();
        for entry in fs::read_dir(from).map_err(at(from))? {
            if (self.is_cancelled)() {
                return Err(MirrorError::Cancelled);
            }
            let name = entry.map_err(at(from))?.file_name();
            let (source, target, path) = (from.join(&name), to.join(&name), inside.join(&name));
            if (self.rule)(&path) != Rule::Copy {
                continue;
            }
            // A link to nothing, or a file that has just gone.
            let Ok(meta) = fs::metadata(&source) else {
                continue;
            };
            if meta.is_dir() {
                make_directory(&target)?;
                self.directory(&source, &target, &path)?;
            } else if meta.is_file() {
                self.file(&source, &meta, &target)?;
            } else {
                // Pipes and sockets.
                continue;
            }
            names.insert(name);
        }
        self.open.pop();
        self.clean(to, inside, &names)
    }

    /// Remove what is in `to` besides `names`.
    fn clean(
        &self,
        to: &Path,
        inside: &Path,
        names: &BTreeSet<OsString>,
    ) -> Result<(), MirrorError> {
        for entry in fs::read_dir(to).map_err(at(to))? {
            let name = entry.map_err(at(to))?.file_name();
            if !names.contains(&name) && (self.rule)(&inside.join(&name)) != Rule::Ignore {
                remove(&to.join(&name))?;
            }
        }
        Ok(())
    }

    fn file(&mut self, from: &Path, meta: &Metadata, to: &Path) -> Result<(), MirrorError> {
        let changed = meta.modified().map_err(at(from))?;
        if let Ok(have) = fs::symlink_metadata(to) {
            if have.is_file() && have.len() == meta.len() && have.modified().ok() == Some(changed) {
                return Ok(());
            }
            remove(to)?;
        }
        // The system's own copy shares the data where the disk can.
        fs::copy(from, to).map_err(at(from))?;
        make_writable(to).map_err(at(to))?;
        // Last, so that a copy cut short is made again.
        File::options()
            .write(true)
            .open(to)
            .and_then(|f| f.set_modified(changed))
            .map_err(at(to))?;
        self.copied.files += 1;
        self.copied.bytes += meta.len();
        (self.on_copied)(self.copied);
        Ok(())
    }
}

/// Make `path` a directory, whatever a game left there (a link would lead
/// out of the copy).
fn make_directory(path: &Path) -> Result<(), MirrorError> {
    match fs::symlink_metadata(path) {
        Ok(meta) if meta.is_dir() => return Ok(()),
        Ok(_) => remove(path)?,
        Err(_) => {}
    }
    fs::create_dir(path).map_err(at(path))
}

/// Remove a file, a link (not what it leads to) or a directory.
fn remove(path: &Path) -> Result<(), MirrorError> {
    let meta = fs::symlink_metadata(path).map_err(at(path))?;
    let result = if meta.is_dir() {
        fs::remove_dir_all(path)
    } else {
        // Windows removes links to directories as directories.
        fs::remove_file(path).or_else(|e| fs::remove_dir(path).map_err(|_| e))
    };
    result.map_err(at(path))
}

/// The copy of a read-only file can be changed and replaced.
fn make_writable(path: &Path) -> io::Result<()> {
    let mut permissions = fs::metadata(path)?.permissions();
    if !permissions.readonly() {
        return Ok(());
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        permissions.set_mode(permissions.mode() | 0o200);
    }
    #[cfg(not(unix))]
    #[allow(clippy::permissions_set_readonly_false)] // The lint is about Unix.
    permissions.set_readonly(false);
    fs::set_permissions(path, permissions)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::Cell;

    fn write(path: &Path, text: &str) {
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, text).unwrap();
    }

    fn run(from: &Path, to: &Path, rule: &dyn Fn(&Path) -> Rule) -> Copied {
        let copied = Cell::new(Copied::default());
        mirror(from, to, rule, &|| false, &|c| copied.set(c)).unwrap();
        copied.get()
    }

    /// Every file in `dir` with its text.
    fn files(dir: &Path) -> Vec<(String, String)> {
        fn walk(dir: &Path, base: &Path, out: &mut Vec<(String, String)>) {
            for e in fs::read_dir(dir).unwrap() {
                let path = e.unwrap().path();
                if path.is_dir() {
                    walk(&path, base, out);
                } else {
                    let name = path.strip_prefix(base).unwrap().to_string_lossy();
                    out.push((name.replace('\\', "/"), fs::read_to_string(&path).unwrap()));
                }
            }
        }
        let mut out = Vec::new();
        walk(dir, dir, &mut out);
        out.sort();
        out
    }

    #[test]
    fn a_copy_is_brought_back_by_copying_only_what_changed() {
        let dir = tempfile::tempdir().unwrap();
        let (from, to) = (dir.path().join("from"), dir.path().join("to"));
        write(&from.join("options.txt"), "a");
        write(&from.join("config/one.json"), "one");
        write(&from.join("config/sub/two.json"), "two");
        let all = |_: &Path| Rule::Copy;
        assert_eq!(run(&from, &to, &all), Copied { files: 3, bytes: 7 });
        assert_eq!(files(&from), files(&to));
        assert_eq!(run(&from, &to, &all), Copied::default());

        // The game changes a file (even to the same size), adds and
        // removes some, and puts a directory where a file was.
        write(&to.join("options.txt"), "b");
        write(&to.join("new/file"), "x");
        fs::remove_dir_all(to.join("config/sub")).unwrap();
        fs::remove_file(to.join("config/one.json")).unwrap();
        fs::create_dir(to.join("config/one.json")).unwrap();
        let before = files(&from);
        assert_eq!(run(&from, &to, &all).files, 3);
        assert_eq!(files(&to), before);
        assert_eq!(files(&from), before);
    }

    #[test]
    fn rules_leave_out_and_leave_alone() {
        let dir = tempfile::tempdir().unwrap();
        let (from, to) = (dir.path().join("from"), dir.path().join("to"));
        for f in ["keep/a", "logs/latest.log", "saves/w/level.dat"] {
            write(&from.join(f), f);
        }
        write(&to.join("logs/mine.log"), "mine");
        write(&to.join("saves/other/level.dat"), "other");
        let rule = |p: &Path| match p.to_str().unwrap() {
            "logs" => Rule::Ignore,
            "saves" => Rule::LeaveOut,
            _ => Rule::Copy,
        };
        run(&from, &to, &rule);
        let names: Vec<String> = files(&to).into_iter().map(|(n, _)| n).collect();
        assert_eq!(names, ["keep/a", "logs/mine.log"]);
    }

    #[test]
    fn a_missing_original_is_an_empty_one() {
        let dir = tempfile::tempdir().unwrap();
        let to = dir.path().join("to");
        write(&to.join("a"), "a");
        run(&dir.path().join("none"), &to, &|_| Rule::Copy);
        assert!(files(&to).is_empty());
    }

    #[test]
    fn a_copy_inside_the_original_is_not_copied_into_itself() {
        let dir = tempfile::tempdir().unwrap();
        let to = dir.path().join("culprit/p/game");
        write(&dir.path().join("options.txt"), "a");
        for _ in 0..2 {
            run(dir.path(), &to, &|_| Rule::Copy);
            assert_eq!(files(&to), [("options.txt".to_owned(), "a".to_owned())]);
        }
    }

    #[test]
    fn it_stops_when_cancelled() {
        let dir = tempfile::tempdir().unwrap();
        write(&dir.path().join("from/a"), "a");
        let result = mirror(
            &dir.path().join("from"),
            &dir.path().join("to"),
            &|_| Rule::Copy,
            &|| true,
            &|_| {},
        );
        assert!(matches!(result, Err(MirrorError::Cancelled)));
    }

    #[cfg(unix)]
    #[test]
    fn links_are_followed_and_never_written_through() {
        use std::os::unix::fs::{PermissionsExt as _, symlink};
        let dir = tempfile::tempdir().unwrap();
        let (from, to) = (dir.path().join("from"), dir.path().join("to"));
        write(&dir.path().join("elsewhere/pack.zip"), "pack");
        write(&from.join("a"), "a");
        fs::set_permissions(from.join("a"), fs::Permissions::from_mode(0o444)).unwrap();
        symlink(dir.path().join("elsewhere"), from.join("packs")).unwrap();
        symlink(&from, from.join("loop")).unwrap();
        symlink("nowhere", from.join("broken")).unwrap();
        run(&from, &to, &|_| Rule::Copy);
        assert!(!to.join("packs").is_symlink());
        let expected = [
            ("a".to_owned(), "a".to_owned()),
            ("packs/pack.zip".to_owned(), "pack".to_owned()),
        ];
        assert_eq!(files(&to), expected);
        // The copy of a read-only file can be written.
        write(&to.join("a"), "b");

        // The game leaves links out of the copy where files were.
        fs::remove_dir_all(to.join("packs")).unwrap();
        symlink(dir.path().join("elsewhere"), to.join("packs")).unwrap();
        fs::remove_file(to.join("a")).unwrap();
        write(&dir.path().join("precious"), "p");
        symlink(dir.path().join("precious"), to.join("a")).unwrap();
        symlink(dir.path().join("elsewhere"), to.join("more")).unwrap();
        run(&from, &to, &|_| Rule::Copy);
        assert_eq!(files(&to), expected);
        assert!(!to.join("packs").is_symlink() && !to.join("a").is_symlink());
        assert_eq!(
            fs::read_to_string(dir.path().join("precious")).unwrap(),
            "p"
        );
        assert!(dir.path().join("elsewhere/pack.zip").exists());
    }
}
