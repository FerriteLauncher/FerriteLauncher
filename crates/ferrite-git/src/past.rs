//! Looking at earlier commits, and putting files back as they were then.
//!
//! Going back never rewrites a commit: [`Repo::put_back`] changes files
//! of the work tree, and the caller commits the result as a new commit.
//! It only takes [`Change`]s from [`Repo::changes_to`], between the last
//! commit and an earlier one, so everything it replaces or removes is in
//! the last commit. Files that git leaves out (`.gitignore`) and other
//! repositories inside the work tree are never touched.

use std::borrow::Cow;
use std::collections::{BTreeSet, HashSet};
use std::ffi::OsString;
use std::fs;
use std::io::{self, Write as _};
use std::path::{Path, PathBuf};
use std::process::Stdio;

use crate::{COMMIT_FORMAT, CommitInfo, DATE_FORMAT, GitError, Repo, Result, failed, output, run};

/// The mode of another repository inside the work tree, of which git
/// records only the commit.
const GITLINK: u32 = 0o160000;

/// A path in the work tree as git writes it: `/` between the names,
/// and not always Unicode.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct RepoPath(Vec<u8>);

impl RepoPath {
    pub fn new(path: impl Into<Vec<u8>>) -> Self {
        Self(path.into())
    }

    pub fn as_bytes(&self) -> &[u8] {
        &self.0
    }

    /// For showing it.
    pub fn text(&self) -> Cow<'_, str> {
        String::from_utf8_lossy(&self.0)
    }

    /// The path below the work tree.
    fn to_path(&self) -> PathBuf {
        #[cfg(unix)]
        {
            use std::os::unix::ffi::OsStringExt as _;
            PathBuf::from(OsString::from_vec(self.0.clone()))
        }
        // Git for Windows writes Unicode names as UTF-8.
        #[cfg(not(unix))]
        {
            PathBuf::from(OsString::from(self.text().into_owned()))
        }
    }

    /// The directories it lies in, from the outermost, and itself.
    fn and_above(&self) -> impl Iterator<Item = RepoPath> + '_ {
        let ends = self.0.iter().enumerate().filter(|(_, b)| **b == b'/');
        ends.map(|(i, _)| i)
            .chain([self.0.len()])
            .map(|end| RepoPath::new(&self.0[..end]))
    }

    /// The same for two paths that name one file on this system.
    fn key(&self) -> Vec<u8> {
        if cfg!(any(windows, target_os = "macos")) {
            self.text().to_lowercase().into_bytes()
        } else {
            self.0.clone()
        }
    }
}

/// A file as a commit holds it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Object {
    mode: u32,
    /// Zeros for a file that is only in the work tree.
    id: String,
}

/// A file that differs between two states: `old` and `new` are `None`
/// where it does not exist.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Change {
    pub path: RepoPath,
    pub old: Option<Object>,
    pub new: Option<Object>,
}

/// A commit and what it changed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LogEntry {
    pub commit: CommitInfo,
    /// Against the commit before it.
    pub changes: Vec<Change>,
}

/// What going back to a commit changes.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Way {
    /// `old` is how a file is now, `new` how it was in the commit.
    pub changes: Vec<Change>,
    /// Paths of the commit that cannot be put back: a file that the
    /// history leaves out is there now, or it is another repository.
    pub blocked: Vec<RepoPath>,
}

impl Repo {
    /// Up to `count` commits, the newest first, from `from` (`HEAD` for the
    /// last one of the current branch) back, leaving out the first `skip`. Of a merge only the side it
    /// was made on is followed.
    pub fn log(&self, from: &str, skip: usize, count: usize) -> Result<Vec<LogEntry>> {
        if self.head()?.is_none() {
            return Ok(Vec::new());
        }
        // Git's numbers are smaller than ours; -1 is all.
        let count = i32::try_from(count).unwrap_or(-1);
        let (skip, count) = (format!("--skip={skip}"), format!("--max-count={count}"));
        let format = format!("--format=%x01{COMMIT_FORMAT}");
        let out = self.run([
            "-c",
            "log.showRoot=true",
            "log",
            "--first-parent",
            "-m",
            "--raw",
            "-z",
            "--no-renames",
            "--no-abbrev",
            "--no-show-signature",
            DATE_FORMAT,
            &format,
            &skip,
            &count,
            from,
            "--",
        ])?;
        Ok(parse_log(&out.stdout))
    }

    /// The commit that `text` names: a hash or the start of one, or
    /// anything else git understands, such as `HEAD~3`. `None` when there
    /// is no such commit.
    pub fn find_commit(&self, text: &str) -> Result<Option<CommitInfo>> {
        self.require()?;
        let rev = format!("{text}^{{commit}}");
        let cmd = self.git_command([
            "rev-parse",
            "--verify",
            "--quiet",
            "--end-of-options",
            rev.as_str(),
        ]);
        let out = output(cmd, &self.git.program)?;
        if !out.status.success() {
            return Ok(None);
        }
        let hash = String::from_utf8_lossy(&out.stdout).trim().to_owned();
        self.commit_info(&hash)
    }

    /// What the file `path` held in `commit`; `None` when it did not
    /// exist there.
    pub fn file_at(&self, commit: &str, path: &str) -> Result<Option<Vec<u8>>> {
        self.require()?;
        let listed = self.run(["ls-tree", "-z", commit, "--", path])?;
        if !listed.stdout.starts_with(b"100") {
            // Not there, or no plain file.
            return Ok(None);
        }
        let object = format!("{commit}:{path}");
        let out = self.run(["cat-file", "blob", object.as_str()])?;
        Ok(Some(out.stdout))
    }

    /// The files in the directory `dir` of the work tree that the history
    /// leaves out.
    pub fn left_out(&self, dir: &str) -> Result<Vec<RepoPath>> {
        self.require()?;
        let out = self.run([
            "--literal-pathspecs",
            "ls-files",
            "-z",
            "--others",
            "--ignored",
            "--exclude-standard",
            "--",
            dir,
        ])?;
        Ok(tokens(&out.stdout).map(RepoPath::new).collect())
    }

    /// How the work tree differs from `commit`, with what is not
    /// committed yet. Changes nothing, and reads only the files that git
    /// does not know to be unchanged.
    pub fn way_back(&self, commit: &str) -> Result<Way> {
        self.leave_out_own()?;
        let out = self.run([
            "diff",
            "--raw",
            "-z",
            "--no-renames",
            "--no-abbrev",
            "--no-ext-diff",
            "--ignore-submodules=all",
            commit,
            "--",
        ])?;
        let mut changes = parse_raw(&out.stdout);
        // It was asked the other way round.
        for c in &mut changes {
            std::mem::swap(&mut c.old, &mut c.new);
        }
        let out = self.run(["ls-files", "-z", "--others", "--exclude-standard"])?;
        let mut untracked: BTreeSet<RepoPath> = tokens(&out.stdout)
            .filter(|p| !p.ends_with(b"/"))
            .map(RepoPath::new)
            .collect();
        let there = || {
            Some(Object {
                mode: 0o100644,
                id: String::new(),
            })
        };
        for c in &mut changes {
            if untracked.remove(&c.path) {
                c.old = there();
            }
        }
        changes.extend(untracked.into_iter().map(|path| Change {
            path,
            old: there(),
            new: None,
        }));
        changes.sort_by(|a, b| a.path.cmp(&b.path));
        Ok(self.passable(changes))
    }

    /// How the last commit differs from `commit`, for [`Repo::put_back`].
    pub fn changes_to(&self, commit: &str) -> Result<Way> {
        self.require()?;
        let out = self.run([
            "diff-tree",
            "-r",
            "-z",
            "--raw",
            "--no-renames",
            "--no-abbrev",
            "HEAD",
            commit,
        ])?;
        Ok(self.passable(parse_raw(&out.stdout)))
    }

    /// Set aside what cannot be put back.
    fn passable(&self, changes: Vec<Change>) -> Way {
        let known: HashSet<Vec<u8>> = changes
            .iter()
            .filter(|c| c.old.is_some())
            .map(|c| c.path.key())
            .collect();
        let is_link = |o: &Option<Object>| o.as_ref().is_some_and(|o| o.mode == GITLINK);
        let blocked: HashSet<RepoPath> = changes
            .iter()
            .filter(|c| {
                is_link(&c.old)
                    || is_link(&c.new)
                    || (c.old.is_none() && self.is_taken(&c.path, &known))
            })
            .map(|c| c.path.clone())
            .collect();
        let (left, changes): (Vec<Change>, Vec<Change>) = changes
            .into_iter()
            .partition(|c| c.path.and_above().any(|p| blocked.contains(&p)));
        // Where another repository is no more, there is nothing to tell.
        let blocked = left
            .into_iter()
            .filter(|c| c.new.is_some() && blocked.contains(&c.path))
            .map(|c| c.path)
            .collect();
        Way { changes, blocked }
    }

    /// Whether something that the last commit does not hold is where
    /// `path` would go. `known` are the files that it holds and that are
    /// part of the change.
    fn is_taken(&self, path: &RepoPath, known: &HashSet<Vec<u8>>) -> bool {
        for part in path.and_above() {
            let place = self.work_tree.join(part.to_path());
            let Ok(meta) = fs::symlink_metadata(&place) else {
                return false;
            };
            if !meta.is_dir() {
                return !known.contains(&part.key());
            }
            if part == *path {
                return holds_others(&place, &part, known);
            }
        }
        false
    }

    /// Make every file of `changes` (from [`Repo::changes_to`]) as it is
    /// in `new`, and record that for the next commit. Git looks at all of
    /// them first and changes nothing when one was changed since the last
    /// commit. When it fails later, the files of the last commit are put
    /// back.
    pub fn put_back(&self, changes: &[Change]) -> Result<()> {
        self.require()?;
        if changes.is_empty() {
            return Ok(());
        }
        let tree = self.tree_with(changes)?;
        self.run(["update-index", "-q", "--refresh"]).ok();
        self.run(["read-tree", "--dry-run", "-m", "-u", "HEAD", &tree])?;
        let done = self.run(["read-tree", "-m", "-u", "HEAD", &tree]);
        if done.is_err() {
            for c in changes.iter().filter(|c| c.old.is_none()) {
                // It was not there before.
                let _ = fs::remove_file(self.work_tree.join(c.path.to_path()));
            }
            let checkout = ["checkout-index", "--force", "--quiet", "-u"];
            let mut all = self.git_command(checkout);
            all.arg("--all");
            if run(all, &self.git.program, checkout[0]).is_err() {
                // Git can stop at the first one that it cannot write.
                for c in changes.iter().filter(|c| c.old.is_some()) {
                    let mut one = self.git_command(checkout);
                    one.arg("--").arg(c.path.to_path());
                    let _ = output(one, &self.git.program);
                }
            }
        }
        done.map(|_| ())
    }

    /// Write the tree of the last commit with `changes` made, in an index
    /// of its own.
    fn tree_with(&self, changes: &[Change]) -> Result<String> {
        let index = self.git_dir.join("ferrite-index");
        let remove = || match fs::remove_file(&index) {
            Err(e) if e.kind() != io::ErrorKind::NotFound => Err(GitError::Io {
                path: index.clone(),
                source: e,
            }),
            _ => Ok(()),
        };
        remove()?;
        let git = |args: &[&str], input: &[u8]| -> Result<Vec<u8>> {
            let mut cmd = self.git_command(args);
            cmd.env("GIT_INDEX_FILE", &index)
                .stdin(Stdio::piped())
                .stdout(Stdio::piped())
                .stderr(Stdio::piped());
            let mut child = cmd.spawn().map_err(GitError::Spawn)?;
            // Git says itself what is wrong when it stops reading.
            let mut stdin = child.stdin.take().expect("it is piped");
            let _ = stdin.write_all(input);
            drop(stdin);
            let out = child.wait_with_output().map_err(GitError::Spawn)?;
            if out.status.success() {
                Ok(out.stdout)
            } else {
                Err(failed(args[0], &out))
            }
        };
        let result = (|| {
            git(&["read-tree", "HEAD"], b"")?;
            git(
                &["update-index", "-z", "--index-info"],
                &index_info(changes),
            )?;
            let out = git(&["write-tree"], b"")?;
            Ok(String::from_utf8_lossy(&out).trim().to_owned())
        })();
        let _ = remove();
        result
    }
}

/// Whether the directory `dir` (`path` in the repository) holds a file
/// that is not in `known`.
fn holds_others(dir: &Path, path: &RepoPath, known: &HashSet<Vec<u8>>) -> bool {
    let Ok(entries) = fs::read_dir(dir) else {
        return true;
    };
    for entry in entries {
        let Ok(entry) = entry else { return true };
        let name = entry.file_name();
        #[cfg(unix)]
        let name = std::os::unix::ffi::OsStrExt::as_bytes(name.as_os_str()).to_vec();
        #[cfg(not(unix))]
        let name = name.to_string_lossy().into_owned().into_bytes();
        let path = RepoPath::new([path.as_bytes(), b"/", &name].concat());
        let others = match entry.file_type() {
            Ok(t) if t.is_dir() => holds_others(&entry.path(), &path, known),
            _ => !known.contains(&path.key()),
        };
        if others {
            return true;
        }
    }
    false
}

/// `changes` for `git update-index --index-info`, what goes first, to
/// make room for what comes.
fn index_info(changes: &[Change]) -> Vec<u8> {
    let mut out = Vec::new();
    for c in changes.iter().filter(|c| c.new.is_none()) {
        let digits = c.old.as_ref().map_or(40, |o| o.id.len().max(40));
        out.extend(format!("0 {}\t", "0".repeat(digits)).bytes());
        out.extend(c.path.as_bytes());
        out.push(0);
    }
    for c in changes {
        if let Some(o) = &c.new {
            out.extend(format!("{:o} {}\t", o.mode, o.id).bytes());
            out.extend(c.path.as_bytes());
            out.push(0);
        }
    }
    out
}

fn tokens(bytes: &[u8]) -> impl Iterator<Item = &[u8]> {
    bytes.split(|b| *b == 0).filter(|t| !t.is_empty())
}

/// Read what `--raw -z` prints: `:<mode> <mode> <id> <id> <letter>` and
/// the path, each with a NUL behind it.
fn parse_raw(bytes: &[u8]) -> Vec<Change> {
    let mut tokens = tokens(bytes);
    let mut out = Vec::new();
    while let Some(head) = tokens.next() {
        out.extend(raw_change(head, &mut tokens));
    }
    out
}

fn raw_change<'a>(head: &[u8], rest: &mut impl Iterator<Item = &'a [u8]>) -> Option<Change> {
    let head = std::str::from_utf8(head).ok()?;
    let mut fields = head.strip_prefix(':')?.split(' ');
    let mut mode = || u32::from_str_radix(fields.next()?, 8).ok();
    let modes = (mode()?, mode()?);
    let ids = (fields.next()?, fields.next()?);
    let object = |mode: u32, id: &str| {
        (mode != 0).then(|| Object {
            mode,
            id: id.to_owned(),
        })
    };
    Some(Change {
        old: object(modes.0, ids.0),
        new: object(modes.1, ids.1),
        path: RepoPath::new(rest.next()?),
    })
}

/// Read what [`Repo::log`] asks for: for each commit its hash behind a
/// `\x01`, the times and the subject, and then its changes, of which the
/// first begins on a new line.
fn parse_log(bytes: &[u8]) -> Vec<LogEntry> {
    let mut out: Vec<LogEntry> = Vec::new();
    // Not `tokens`: a subject can be empty.
    let mut parts = bytes.split(|b| *b == 0);
    while let Some(part) = parts.next() {
        let part = part.strip_prefix(b"\n").unwrap_or(part);
        if let Some(hash) = part.strip_prefix(b"\x01") {
            let mut text = || String::from_utf8_lossy(parts.next().unwrap_or_default());
            let time = text().parse().unwrap_or(0);
            out.push(LogEntry {
                commit: CommitInfo {
                    hash: String::from_utf8_lossy(hash).into_owned(),
                    time,
                    date: text().into_owned(),
                    subject: text().into_owned(),
                },
                changes: Vec::new(),
            });
        } else if let (Some(entry), Some(change)) = (out.last_mut(), raw_change(part, &mut parts)) {
            entry.changes.push(change);
        }
    }
    out
}

#[cfg(test)]
mod tests;
