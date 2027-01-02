//! What is in a repository of the user's own, such as the source of a mod,
//! told without changing anything in it.
//!
//! [`Contents::read`] gives the work tree as git would commit it right now:
//! the commit that is checked out, with every change on top that is not
//! committed yet and every new file that `.gitignore` does not name. Two
//! times with the same [`Contents::tree`] had the same files, whether or not
//! something was committed between them.
//!
//! Git finds that out with an index and an object store of its own in a
//! temporary folder, so the user's index, and what they have staged, stays as
//! it is. The index starts as a copy of theirs: git then reads only the files
//! that changed since.

use std::collections::{BTreeMap, HashSet};
use std::ffi::{OsStr, OsString};
use std::fs::{self, File};
use std::io;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicU64, Ordering};

use crate::{Git, GitError, Result, output, run};

/// The files of a work tree at one time.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Contents {
    /// The id of git's tree object for them.
    pub tree: String,
    /// The mode and the blob of each file.
    files: BTreeMap<Vec<u8>, Vec<u8>>,
    /// Those that the user's index knew, so not the new ones.
    known: HashSet<Vec<u8>>,
}

impl Contents {
    /// What is in the work tree that `folder` belongs to, but for the folders
    /// `without`. `None` when `folder` is not under version control: no
    /// repository holds it, or one that knows no file in it, like one of the
    /// whole home folder.
    pub fn read(git: &Git, folder: &Path, without: &[PathBuf]) -> Result<Option<Contents>> {
        let Some(top) = top_of(git, folder)? else {
            return Ok(None);
        };
        let at = |args: &[&OsStr]| {
            let mut cmd = plain(git);
            cmd.current_dir(&top).args(args);
            cmd
        };
        let text = |args: [&str; 3]| -> Result<PathBuf> {
            let out = run(at(&args.map(OsStr::new)), git.program(), args[0])?;
            // Relative to the folder that git was started in.
            Ok(top.join(path_from(&out.stdout)))
        };
        let index = text(["rev-parse", "--git-path", "index"])?;
        let objects = text(["rev-parse", "--git-path", "objects"])?;

        let temp = TempDir::new()?;
        let own_index = temp.0.join("index");
        let own_objects = temp.0.join("objects");
        fs::create_dir(&own_objects).map_err(io_at(&own_objects))?;
        let known = match copy_index(&index, &own_index).map_err(io_at(&index))? {
            true => list(at(&["ls-files", "--stage", "-z"].map(OsStr::new)), git)?,
            false => BTreeMap::new(),
        };

        let real = |p: &Path| fs::canonicalize(p).unwrap_or_else(|_| p.to_owned());
        let real_top = real(&top);
        let mut others: Vec<OsString> = Vec::new();
        for folder in without {
            let Ok(inside) = real(folder).strip_prefix(&real_top).map(Path::to_owned) else {
                continue;
            };
            if inside.as_os_str().is_empty() {
                continue;
            }
            let mut spec = OsString::from(":(top,exclude,literal)");
            // Git wants `/` on Windows too.
            for (i, part) in inside.iter().enumerate() {
                if i > 0 {
                    spec.push("/");
                }
                spec.push(part);
            }
            others.push(spec);
        }
        let own = |args: &[&OsStr]| {
            let mut cmd = at(args);
            cmd.env("GIT_INDEX_FILE", &own_index)
                .env("GIT_OBJECT_DIRECTORY", &own_objects)
                .env("GIT_ALTERNATE_OBJECT_DIRECTORIES", &objects);
            cmd
        };
        let mut add = own(&["add", "--all", "--", "."].map(OsStr::new));
        add.args(&others);
        run(add, git.program(), "add")?;
        // Blobs that a partial clone did not fetch are no reason to fail.
        let tree = own(&["write-tree", "--missing-ok"].map(OsStr::new));
        let tree = run(tree, git.program(), "write-tree")?;
        let files = list(own(&["ls-files", "--stage", "-z"].map(OsStr::new)), git)?;
        Ok(Some(Contents {
            tree: String::from_utf8_lossy(&tree.stdout).trim().to_owned(),
            files,
            known: known.into_keys().collect(),
        }))
    }

    /// Whether all that became different since `before` are files that git
    /// did not know then, nor does now. That is what a build leaves that
    /// writes into a folder which no `.gitignore` names.
    pub fn differs_in_new_files_only(&self, before: &Contents) -> bool {
        let changed = |a: &Contents, b: &Contents| {
            let changed = a.files.iter().filter(|(p, f)| b.files.get(*p) != Some(f));
            changed.map(|(p, _)| p.clone()).collect::<Vec<_>>()
        };
        let mut paths = changed(self, before)
            .into_iter()
            .chain(changed(before, self));
        paths.all(|p| !self.known.contains(&p) && !before.known.contains(&p))
    }
}

/// Whether `folder` is under version control, as [`Contents::read`] means it.
pub fn is_managed(git: &Git, folder: &Path) -> Result<bool> {
    Ok(top_of(git, folder)?.is_some())
}

/// The folder at the top of the work tree that `folder` is in.
fn top_of(git: &Git, folder: &Path) -> Result<Option<PathBuf>> {
    let asked = |args: &[&str]| {
        let mut cmd = plain(git);
        cmd.current_dir(folder).args(args);
        output(cmd, git.program())
    };
    if !folder.is_dir() {
        return Err(GitError::NoWorkTree(folder.to_owned()));
    }
    let out = asked(&["rev-parse", "--show-toplevel"])?;
    if !out.status.success() {
        let message = String::from_utf8_lossy(&out.stderr);
        // In the folder `.git` itself there is no work tree.
        let none = ["not a git repository", "must be run in a work tree"];
        if none.iter().any(|m| message.contains(m)) {
            return Ok(None);
        }
        return Err(crate::failed("rev-parse", &out));
    }
    let top = path_from(&out.stdout);
    if top.as_os_str().is_empty() {
        return Ok(None);
    }
    let prefix = asked(&["rev-parse", "--show-prefix"])?;
    if !path_from(&prefix.stdout).as_os_str().is_empty() {
        let files = asked(&["ls-files", "--", "."])?;
        if files.stdout.is_empty() {
            return Ok(None);
        }
    }
    Ok(Some(top))
}

/// A `git` command that changes nothing in the repository that it looks at.
fn plain(git: &Git) -> Command {
    let mut cmd = git.base();
    // Its messages are read, so they have to be the English ones.
    cmd.env("LC_ALL", "C").env("GIT_OPTIONAL_LOCKS", "0");
    // A line end that it would complain about is no reason to fail, and a
    // program that watches the files is not needed for one look.
    cmd.args(["-c", "core.safecrlf=false", "-c", "core.fsmonitor=false"]);
    cmd
}

/// The entries that `ls-files --stage -z` lists: the path of each, and what
/// is in front of it.
fn list(cmd: Command, git: &Git) -> Result<BTreeMap<Vec<u8>, Vec<u8>>> {
    let out = run(cmd, git.program(), "ls-files")?;
    let entries = out.stdout.split(|b| *b == 0);
    let entry = |e: &[u8]| {
        let tab = e.iter().position(|b| *b == b'\t')?;
        Some((e[tab + 1..].to_vec(), e[..tab].to_vec()))
    };
    Ok(entries.filter_map(entry).collect())
}

/// Copy the index with its time: git takes a file that changed in the same
/// moment as the index for one that it has to read again.
fn copy_index(from: &Path, to: &Path) -> io::Result<bool> {
    let changed = match fs::metadata(from) {
        Ok(meta) => meta.modified()?,
        // Nothing was ever added to the repository.
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(false),
        Err(e) => return Err(e),
    };
    fs::write(to, fs::read(from)?)?;
    File::options()
        .write(true)
        .open(to)?
        .set_modified(changed)?;
    Ok(true)
}

/// The path that git printed on a line of its own.
fn path_from(line: &[u8]) -> PathBuf {
    let line = line.strip_suffix(b"\n").unwrap_or(line);
    let line = line.strip_suffix(b"\r").unwrap_or(line);
    #[cfg(unix)]
    {
        use std::os::unix::ffi::OsStrExt as _;
        PathBuf::from(OsStr::from_bytes(line))
    }
    #[cfg(not(unix))]
    PathBuf::from(String::from_utf8_lossy(line).into_owned())
}

fn io_at(path: &Path) -> impl FnOnce(io::Error) -> GitError + '_ {
    move |source| GitError::Io {
        path: path.to_owned(),
        source,
    }
}

/// A folder that only this user can look into, and that goes when it is
/// dropped.
struct TempDir(PathBuf);

impl TempDir {
    fn new() -> Result<Self> {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        loop {
            let n = NEXT.fetch_add(1, Ordering::Relaxed);
            let name = format!("ferrite-contents-{}-{n}", std::process::id());
            let path = std::env::temp_dir().join(name);
            let dir = &mut fs::DirBuilder::new();
            #[cfg(unix)]
            std::os::unix::fs::DirBuilderExt::mode(dir, 0o700);
            match dir.create(&path) {
                Ok(()) => return Ok(Self(path)),
                Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {}
                Err(e) => return Err(io_at(&path)(e)),
            }
        }
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        // Git makes its objects read-only, which Windows does not delete.
        #[cfg(windows)]
        make_writable(&self.0);
        let _ = fs::remove_dir_all(&self.0);
    }
}

#[cfg(windows)]
#[allow(clippy::permissions_set_readonly_false)]
fn make_writable(dir: &Path) {
    for entry in fs::read_dir(dir).into_iter().flatten().flatten() {
        let Ok(meta) = entry.metadata() else { continue };
        if meta.is_dir() {
            make_writable(&entry.path());
        } else if meta.permissions().readonly() {
            let mut permissions = meta.permissions();
            permissions.set_readonly(false);
            let _ = fs::set_permissions(entry.path(), permissions);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tests::git;

    struct Project {
        _dir: tempfile::TempDir,
        git: Git,
        root: PathBuf,
    }

    impl Project {
        fn new() -> Option<Self> {
            let dir = tempfile::tempdir().unwrap();
            let git = git(dir.path())?
                .with_env("GIT_AUTHOR_NAME", "a")
                .with_env("GIT_AUTHOR_EMAIL", "a@b")
                .with_env("GIT_COMMITTER_NAME", "a")
                .with_env("GIT_COMMITTER_EMAIL", "a@b");
            let root = dir.path().join("my mod é");
            fs::create_dir(&root).unwrap();
            let project = Self {
                _dir: dir,
                git,
                root,
            };
            project.git(&["init", "--quiet"]);
            project.write(".gitignore", "/build/\n");
            project.write("src/Main.java", "one");
            project.git(&["add", "."]);
            project.git(&["commit", "--quiet", "-m", "first"]);
            Some(project)
        }

        fn git(&self, args: &[&str]) -> String {
            let mut cmd = self.git.base();
            cmd.current_dir(&self.root).args(args);
            let out = run(cmd, self.git.program(), args[0]).unwrap();
            String::from_utf8(out.stdout).unwrap()
        }

        fn write(&self, file: &str, text: &str) {
            let path = self.root.join(file);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, text).unwrap();
        }

        fn read(&self) -> Contents {
            self.read_in(&self.root, &[]).unwrap()
        }

        fn read_in(&self, folder: &Path, without: &[PathBuf]) -> Option<Contents> {
            Contents::read(&self.git, folder, without).unwrap()
        }
    }

    #[test]
    fn what_is_not_committed_counts_and_a_commit_alone_does_not() {
        let Some(p) = Project::new() else { return };
        let first = p.read();
        assert_eq!(first, p.read());
        assert_eq!(first.tree, p.git(&["rev-parse", "HEAD^{tree}"]).trim());

        p.write("src/Main.java", "two");
        let changed = p.read();
        assert_ne!(changed.tree, first.tree);
        p.write("src/New.java", "new");
        let with_new = p.read();
        assert_ne!(with_new.tree, changed.tree);
        // Staged and committed, the files are still the same.
        p.git(&["add", "."]);
        assert_eq!(p.read().tree, with_new.tree);
        p.git(&["commit", "--quiet", "-m", "second"]);
        assert_eq!(p.read().tree, with_new.tree);

        // What git is told to leave out does not count.
        p.write("build/libs/mod.jar", "jar");
        assert_eq!(p.read().tree, with_new.tree);
        // Going back to how it was is the same as before.
        p.git(&["checkout", "--quiet", "HEAD~"]);
        assert_eq!(p.read().tree, first.tree);
        fs::remove_file(p.root.join("src/Main.java")).unwrap();
        assert_ne!(p.read().tree, first.tree);
    }

    #[test]
    fn looking_changes_nothing_in_the_repository() {
        let Some(p) = Project::new() else { return };
        p.write("src/Main.java", "staged");
        p.git(&["add", "."]);
        p.write("src/Main.java", "not staged");
        p.write("new.txt", "new");
        let all = |p: &Project| {
            let mut out = Vec::new();
            let mut left = vec![p.root.join(".git")];
            while let Some(dir) = left.pop() {
                for e in fs::read_dir(dir).unwrap() {
                    let path = e.unwrap().path();
                    match path.is_dir() {
                        true => left.push(path),
                        false => out.push((fs::read(&path).unwrap(), path)),
                    }
                }
            }
            out.sort();
            out
        };
        let before = (all(&p), p.git(&["status", "--porcelain"]));
        p.read();
        // Asked first: `git status` itself may write the index.
        let files = all(&p);
        assert_eq!((files, p.git(&["status", "--porcelain"])), before);
    }

    #[test]
    fn a_repository_without_a_commit_counts() {
        let Some(p) = Project::new() else { return };
        fs::remove_dir_all(p.root.join(".git")).unwrap();
        assert_eq!(p.read_in(&p.root, &[]), None);
        assert!(!is_managed(&p.git, &p.root).unwrap());
        p.git(&["init", "--quiet"]);
        assert!(is_managed(&p.git, &p.root).unwrap());
        let first = p.read();
        p.write("src/Main.java", "two");
        assert_ne!(p.read().tree, first.tree);
    }

    #[test]
    fn a_folder_that_its_repository_does_not_know_is_not_managed() {
        let Some(p) = Project::new() else { return };
        // As with a repository of the whole home folder.
        p.write("elsewhere/mod/Main.java", "one");
        let folder = p.root.join("elsewhere/mod");
        assert_eq!(p.read_in(&folder, &[]), None);
        p.git(&["add", "elsewhere"]);
        // The whole repository counts then: a mod may need what is beside it.
        let first = p.read_in(&folder, &[]).unwrap();
        p.write("src/Main.java", "two");
        assert_ne!(p.read_in(&folder, &[]).unwrap().tree, first.tree);
        let missing = p.root.join("nothing");
        assert!(Contents::read(&p.git, &missing, &[]).is_err());
    }

    #[test]
    fn folders_can_be_left_out() {
        let Some(p) = Project::new() else { return };
        let run = p.root.join("run [a]");
        let without = [run.clone(), p.root.clone(), "/elsewhere".into()];
        let first = p.read_in(&p.root, &without).unwrap();
        p.write("run [a]/options.txt", "fov:1");
        assert_eq!(p.read_in(&p.root, &without).unwrap().tree, first.tree);
        assert_ne!(p.read().tree, first.tree);
    }

    #[test]
    fn what_a_build_leaves_is_told_from_changes() {
        let Some(p) = Project::new() else { return };
        let before = p.read();
        p.write("out/mod.jar", "jar");
        let built = p.read();
        assert_ne!(built.tree, before.tree);
        assert!(built.differs_in_new_files_only(&before));
        assert!(before.differs_in_new_files_only(&built));
        p.write("src/Main.java", "changed while it was built");
        assert!(!p.read().differs_in_new_files_only(&before));
        p.write("src/Main.java", "one");
        p.git(&["add", "out/mod.jar"]);
        assert!(!p.read().differs_in_new_files_only(&before));
    }
}
