//! Git history of a game directory.
//!
//! A [`Repo`] is a git repository whose work tree is a profile's game
//! directory and whose git directory lives somewhere else (Ferrite uses
//! `<root>/repos/<id>.git`). Keeping the git directory out of the game
//! directory matters for sandboxed profiles: the game may write to its
//! game directory, and git runs hooks and reads settings from the git
//! directory, outside the sandbox.
//!
//! Everything goes through the `git` command, so the user's own git
//! configuration (identity, credential helpers, SSH keys, signing)
//! applies, and nothing here links a git implementation. Every command
//! names the git directory and work tree explicitly and drops the `GIT_*`
//! variables that would point git elsewhere.
//!
//! [`Contents`] is about other repositories, those that the user has: it
//! tells whether the files in one changed.

use std::ffi::{OsStr, OsString};
use std::fs;
use std::io::{self, Write as _};
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};

mod contents;
mod past;

pub use contents::{Contents, is_managed};
pub use past::{Change, LogEntry, Object, RepoPath, Way};

/// `.gitignore` written into a game directory that has none when its
/// history is turned on. It leaves out files that change on every start
/// and caches the game or the loader rebuild.
pub const DEFAULT_GITIGNORE: &str = "\
# Written by Ferrite when git history was turned on for this profile.
# Files that change on every start, and caches the game rebuilds.
/logs/
/crash-reports/
/debug/
/.fabric/
/.mixin.out/
/.cache/
/usercache.json
/usernamecache.json
/.ferrite/sandbox/
session.lock
*.tmp
*.ferrite-part
.DS_Store
Thumbs.db
";

/// What Ferrite keeps in the directory for itself and no history holds, also
/// where a `.gitignore` that was there before does not name it. The home
/// directory of a sandboxed game can hold anything, and commits may be
/// pushed.
const NEVER_KEPT: &[&str] = &[
    "/.ferrite/sandbox/",
    "/.ferrite/mod-cache/",
    "/.ferrite/*.ferrite-part",
];

/// Identity used for commits when git has no `user.name` / `user.email`
/// configured.
pub const FALLBACK_NAME: &str = "Ferrite";
pub const FALLBACK_EMAIL: &str = "ferrite@localhost";

/// Branch a new repository starts on, unless git's `init.defaultBranch`
/// says otherwise.
pub const DEFAULT_BRANCH: &str = "main";

/// Environment variables that would make git use another repository,
/// index or object store than the one named on the command line.
const REDIRECTING_ENV: &[&str] = &[
    "GIT_DIR",
    "GIT_WORK_TREE",
    "GIT_INDEX_FILE",
    "GIT_OBJECT_DIRECTORY",
    "GIT_ALTERNATE_OBJECT_DIRECTORIES",
    "GIT_COMMON_DIR",
    "GIT_NAMESPACE",
    "GIT_PREFIX",
];

#[derive(Debug, thiserror::Error)]
pub enum GitError {
    #[error("git is not installed (could not run {program:?})")]
    NotInstalled { program: OsString },
    #[error("could not run git")]
    Spawn(#[source] io::Error),
    #[error("git {action} failed ({status}): {message}")]
    Failed {
        action: String,
        status: String,
        message: String,
    },
    #[error("I/O error on {path}")]
    Io {
        path: PathBuf,
        #[source]
        source: io::Error,
    },
    #[error("no git history at {0} yet")]
    NoRepository(PathBuf),
    #[error("the game directory {0} does not exist")]
    NoWorkTree(PathBuf),
    #[error("no git remote {0:?}; set one first")]
    NoRemote(String),
    #[error("nothing is committed yet, so there is nothing to push")]
    NothingCommitted,
}

type Result<T, E = GitError> = std::result::Result<T, E>;

/// The git program to run.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Git {
    program: OsString,
    env: Vec<(OsString, OsString)>,
}

impl Default for Git {
    fn default() -> Self {
        Self::new("git")
    }
}

impl Git {
    pub fn new(program: impl Into<OsString>) -> Self {
        Self {
            program: program.into(),
            env: Vec::new(),
        }
    }

    /// Set an environment variable for every git command.
    pub fn with_env(mut self, key: impl Into<OsString>, value: impl Into<OsString>) -> Self {
        self.env.push((key.into(), value.into()));
        self
    }

    pub fn program(&self) -> &OsStr {
        &self.program
    }

    /// `git --version`, e.g. `git version 2.43.0`.
    pub fn version(&self) -> Result<String> {
        let mut cmd = self.base();
        cmd.arg("--version");
        let out = run(cmd, &self.program, "--version")?;
        Ok(String::from_utf8_lossy(&out.stdout).trim().to_owned())
    }

    fn base(&self) -> Command {
        let mut cmd = ferrite_process::command::command(&self.program);
        for var in REDIRECTING_ENV {
            cmd.env_remove(var);
        }
        cmd.env("GIT_TERMINAL_PROMPT", "0").stdin(Stdio::null());
        if ferrite_process::command::hides_console() {
            // ssh asks for passphrases and about unknown hosts on the
            // console, where nobody could see or answer it. With this it
            // asks through SSH_ASKPASS, or fails when there is none.
            cmd.env("SSH_ASKPASS_REQUIRE", "force");
        }
        cmd.envs(self.env.iter().map(|(k, v)| (k, v)));
        cmd
    }
}

/// A commit.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CommitInfo {
    pub hash: String,
    pub subject: String,
    /// Unix time (seconds) of the commit.
    pub time: u64,
    /// The same on this computer's clock: `2026-12-24 20:15`.
    pub date: String,
}

/// How git is asked for a commit: hash, both times and the subject.
const COMMIT_FORMAT: &str = "%H%x00%ct%x00%cd%x00%s";
const DATE_FORMAT: &str = "--date=format-local:%Y-%m-%d %H:%M";

impl CommitInfo {
    pub fn short_hash(&self) -> &str {
        self.hash.get(..10).unwrap_or(&self.hash)
    }
}

/// A repository with a separate git directory and work tree.
#[derive(Debug, Clone)]
pub struct Repo {
    git: Git,
    git_dir: PathBuf,
    work_tree: PathBuf,
    gitignore: &'static str,
}

impl Repo {
    pub fn new(git: Git, git_dir: impl Into<PathBuf>, work_tree: impl Into<PathBuf>) -> Self {
        Self {
            git,
            git_dir: git_dir.into(),
            work_tree: work_tree.into(),
            gitignore: DEFAULT_GITIGNORE,
        }
    }

    /// Use `text` instead of [`DEFAULT_GITIGNORE`] as the `.gitignore`
    /// [`Repo::init`] writes into a work tree that has none.
    pub fn with_gitignore(mut self, text: &'static str) -> Self {
        self.gitignore = text;
        self
    }

    pub fn git_dir(&self) -> &Path {
        &self.git_dir
    }

    pub fn work_tree(&self) -> &Path {
        &self.work_tree
    }

    /// Whether the repository has been created.
    pub fn exists(&self) -> bool {
        self.git_dir.join("HEAD").is_file()
    }

    /// Create the repository if it does not exist yet, and write
    /// [`DEFAULT_GITIGNORE`] (or the text given to
    /// [`Repo::with_gitignore`]) into the work tree if it has no
    /// `.gitignore`. Returns whether the repository was created. The work
    /// tree is created when missing.
    pub fn init(&self) -> Result<bool> {
        fs::create_dir_all(&self.work_tree).map_err(|source| GitError::Io {
            path: self.work_tree.clone(),
            source,
        })?;
        let ignore = self.work_tree.join(".gitignore");
        if fs::symlink_metadata(&ignore).is_err() {
            fs::write(&ignore, self.gitignore).map_err(|source| GitError::Io {
                path: ignore.clone(),
                source,
            })?;
        }
        if self.exists() {
            return Ok(false);
        }
        if let Some(parent) = self.git_dir.parent() {
            fs::create_dir_all(parent).map_err(|source| GitError::Io {
                path: parent.to_path_buf(),
                source,
            })?;
        }
        self.run(["init", "--quiet"])?;
        if self.config_value("init.defaultBranch")?.is_none() {
            let head = format!("refs/heads/{DEFAULT_BRANCH}");
            self.run(["symbolic-ref", "HEAD", head.as_str()])?;
        }
        Ok(true)
    }

    /// Name [`NEVER_KEPT`] in the repository's own list of what git leaves
    /// out, which the user may have added to.
    fn leave_out_own(&self) -> Result<()> {
        self.require()?;
        let path = self.git_dir.join("info").join("exclude");
        let error = |source| GitError::Io {
            path: path.clone(),
            source,
        };
        let mut text = match fs::read(&path) {
            Ok(text) => text,
            Err(e) if e.kind() == io::ErrorKind::NotFound => Vec::new(),
            Err(e) => return Err(error(e)),
        };
        let missing: Vec<&str> = NEVER_KEPT
            .iter()
            .copied()
            .filter(|own| !text.split(|b| *b == b'\n').any(|l| l == own.as_bytes()))
            .collect();
        if missing.is_empty() {
            return Ok(());
        }
        if !text.is_empty() && !text.ends_with(b"\n") {
            text.push(b'\n');
        }
        text.extend(missing.join("\n").bytes());
        text.push(b'\n');
        fs::create_dir_all(self.git_dir.join("info")).map_err(error)?;
        fs::write(&path, text).map_err(error)
    }

    /// Take other repositories inside the work tree out of the index, where
    /// `git add` puts them as links without their files.
    ///
    /// For each one it finds there, git runs itself again *in* that
    /// repository, to see whether it was changed. It then follows the
    /// settings in it, which can name programs to start. A mod could put a
    /// repository into the game directory and so start programs outside the
    /// sandbox. The commands used here only read and write the index.
    fn forget_repositories(&self) -> Result<()> {
        self.require()?;
        let listed = self.run(["ls-files", "--stage", "-z"])?;
        let link = format!("{:o} ", past::GITLINK);
        let mut links = Vec::new();
        for entry in listed.stdout.split(|b| *b == 0) {
            if entry.starts_with(link.as_bytes()) {
                if let Some(tab) = entry.iter().position(|b| *b == b'\t') {
                    links.extend(&entry[tab + 1..]);
                    links.push(0);
                }
            }
        }
        if links.is_empty() {
            return Ok(());
        }
        let args = ["update-index", "--force-remove", "-z", "--stdin"];
        run_with_input(self.git_command(args), args[0], &links).map(drop)
    }

    /// Paths that differ from the last commit, as `git status --short`
    /// prints them.
    pub fn changes(&self) -> Result<Vec<String>> {
        self.leave_out_own()?;
        self.forget_repositories()?;
        let out = self.run(["status", "--porcelain=v1", "--untracked-files=all"])?;
        Ok(String::from_utf8_lossy(&out.stdout)
            .lines()
            // The only directories that are named are other repositories.
            .filter(|l| !l.is_empty() && !(l.ends_with('/') || l.ends_with("/\"")))
            .map(str::to_owned)
            .collect())
    }

    /// Commit everything in the work tree that is not ignored, if
    /// anything changed. Returns the new commit, or `None` when there was
    /// nothing to commit.
    pub fn commit_all(&self, message: &str) -> Result<Option<CommitInfo>> {
        self.leave_out_own()?;
        self.forget_repositories()?;
        self.run(["add", "--all"])?;
        self.forget_repositories()?;
        let staged = self.run(["status", "--porcelain=v1", "--untracked-files=no"])?;
        if staged.stdout.iter().all(u8::is_ascii_whitespace) {
            return Ok(None);
        }
        let mut args: Vec<OsString> = Vec::new();
        if self.config_value("user.name")?.is_none() {
            args.extend(["-c".into(), format!("user.name={FALLBACK_NAME}").into()]);
        }
        if self.config_value("user.email")?.is_none() {
            args.extend(["-c".into(), format!("user.email={FALLBACK_EMAIL}").into()]);
        }
        args.extend(["commit", "--quiet", "--no-edit", "-m"].map(OsString::from));
        args.push(message.into());
        self.run_os(&args, "commit")?;
        self.head()
    }

    /// The last commit, if there is one.
    pub fn head(&self) -> Result<Option<CommitInfo>> {
        self.commit_info("HEAD")
    }

    /// The commit `rev`; `None` when it does not exist.
    fn commit_info(&self, rev: &str) -> Result<Option<CommitInfo>> {
        self.require()?;
        let format = format!("--format={COMMIT_FORMAT}");
        let cmd = self.git_command([
            "log",
            "-1",
            "--no-show-signature",
            DATE_FORMAT,
            &format,
            rev,
            "--",
        ]);
        let out = output(cmd, &self.git.program)?;
        if !out.status.success() {
            // An unborn branch has no log.
            return Ok(None);
        }
        let text = String::from_utf8_lossy(&out.stdout);
        let mut parts = text.trim_end_matches('\n').splitn(4, '\0');
        let mut part = || parts.next().map(str::to_owned);
        let (Some(hash), Some(time), Some(date), Some(subject)) = (part(), part(), part(), part())
        else {
            return Ok(None);
        };
        Ok(Some(CommitInfo {
            hash,
            subject,
            time: time.parse().unwrap_or(0),
            date,
        }))
    }

    /// Number of commits on the current branch.
    pub fn commit_count(&self) -> Result<u64> {
        if self.head()?.is_none() {
            return Ok(0);
        }
        let out = self.run(["rev-list", "--count", "HEAD"])?;
        Ok(String::from_utf8_lossy(&out.stdout)
            .trim()
            .parse()
            .unwrap_or(0))
    }

    /// URL of remote `name`, if it is set.
    pub fn remote_url(&self, name: &str) -> Result<Option<String>> {
        self.require()?;
        self.config_value(&format!("remote.{name}.url"))
    }

    /// Point remote `name` at `url`, adding it if needed.
    pub fn set_remote(&self, name: &str, url: &str) -> Result<()> {
        self.require()?;
        if self.remote_url(name)?.is_some() {
            self.run(["remote", "set-url", "--", name, url])?;
        } else {
            self.run(["remote", "add", "--", name, url])?;
        }
        Ok(())
    }

    /// Remove remote `name`. Returns whether it existed.
    pub fn remove_remote(&self, name: &str) -> Result<bool> {
        self.require()?;
        if self.remote_url(name)?.is_none() {
            return Ok(false);
        }
        self.run(["remote", "remove", "--", name])?;
        Ok(true)
    }

    /// Push the current branch to the branch of the same name on
    /// `remote`. Git is told never to ask for a password on the terminal;
    /// pushes need credentials git can use without asking (an SSH agent
    /// or a credential helper).
    pub fn push(&self, remote: &str) -> Result<()> {
        self.require()?;
        if self.remote_url(remote)?.is_none() {
            return Err(GitError::NoRemote(remote.to_owned()));
        }
        if self.head()?.is_none() {
            return Err(GitError::NothingCommitted);
        }
        self.run(["push", "--quiet", "--", remote, "HEAD"])?;
        Ok(())
    }

    /// A `git` command for this repository, for running any git command
    /// on it (`ferrite profile git run`). The caller adds the arguments.
    pub fn command(&self) -> Command {
        let mut cmd = self.base();
        cmd.current_dir(&self.work_tree);
        cmd
    }

    fn base(&self) -> Command {
        let mut cmd = self.git.base();
        cmd.arg(prefixed("--git-dir=", &self.git_dir))
            .arg(prefixed("--work-tree=", &self.work_tree))
            // Git for Windows turns line ends into others by default. What
            // comes back out of a history has to be what went in.
            .args(["-c", "core.autocrlf=false"]);
        cmd
    }

    fn require(&self) -> Result<()> {
        if !self.exists() {
            return Err(GitError::NoRepository(self.git_dir.clone()));
        }
        if !self.work_tree.is_dir() {
            return Err(GitError::NoWorkTree(self.work_tree.clone()));
        }
        Ok(())
    }

    /// A git setting as git sees it for this repository (its own config,
    /// then the user's and the system's).
    fn config_value(&self, key: &str) -> Result<Option<String>> {
        let out = output(
            self.git_command(["config", "--get", key]),
            &self.git.program,
        )?;
        match out.status.code() {
            Some(0) => Ok(Some(
                String::from_utf8_lossy(&out.stdout)
                    .trim_end_matches(['\n', '\r'])
                    .to_owned(),
            )),
            // 1: the key is not set.
            Some(1) => Ok(None),
            _ => Err(failed("config", &out)),
        }
    }

    fn git_command<I, S>(&self, args: I) -> Command
    where
        I: IntoIterator<Item = S>,
        S: AsRef<OsStr>,
    {
        let mut cmd = self.base();
        cmd.args(args);
        if self.work_tree.is_dir() {
            cmd.current_dir(&self.work_tree);
        }
        cmd
    }

    fn run<const N: usize>(&self, args: [&str; N]) -> Result<Output> {
        let action = args.first().copied().unwrap_or_default();
        run(self.git_command(args), &self.git.program, action)
    }

    fn run_os(&self, args: &[OsString], action: &str) -> Result<Output> {
        run(self.git_command(args), &self.git.program, action)
    }
}

/// `url` with any password or token in it replaced by `***`, for showing
/// a remote URL.
pub fn redact_url(url: &str) -> String {
    let Some(scheme_end) = url.find("://") else {
        return url.to_owned();
    };
    let rest = &url[scheme_end + 3..];
    let authority_end = rest.find('/').unwrap_or(rest.len());
    match rest[..authority_end].rfind('@') {
        Some(at) => format!("{}***@{}", &url[..scheme_end + 3], &rest[at + 1..]),
        None => url.to_owned(),
    }
}

fn prefixed(prefix: &str, path: &Path) -> OsString {
    let mut s = OsString::from(prefix);
    s.push(path.as_os_str());
    s
}

fn output(mut cmd: Command, program: &OsStr) -> Result<Output> {
    cmd.output().map_err(|e| {
        if e.kind() == io::ErrorKind::NotFound {
            GitError::NotInstalled {
                program: program.to_owned(),
            }
        } else {
            GitError::Spawn(e)
        }
    })
}

fn run(cmd: Command, program: &OsStr, action: &str) -> Result<Output> {
    let out = output(cmd, program)?;
    if out.status.success() {
        Ok(out)
    } else {
        Err(failed(action, &out))
    }
}

/// Run `cmd` with `input` as its stdin.
fn run_with_input(mut cmd: Command, action: &str, input: &[u8]) -> Result<Output> {
    cmd.stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let mut child = cmd.spawn().map_err(GitError::Spawn)?;
    // Git says itself what is wrong when it stops reading.
    let mut stdin = child.stdin.take().expect("it is piped");
    let _ = stdin.write_all(input);
    drop(stdin);
    let out = child.wait_with_output().map_err(GitError::Spawn)?;
    if !out.status.success() {
        return Err(failed(action, &out));
    }
    Ok(out)
}

fn failed(action: &str, out: &Output) -> GitError {
    let stderr = String::from_utf8_lossy(&out.stderr);
    let stdout = String::from_utf8_lossy(&out.stdout);
    let message = [stderr.trim(), stdout.trim()]
        .into_iter()
        .find(|s| !s.is_empty())
        .unwrap_or("no output")
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .take(8)
        .collect::<Vec<_>>()
        .join(" / ");
    GitError::Failed {
        action: action.to_owned(),
        status: out.status.to_string(),
        message,
    }
}

#[cfg(test)]
mod tests;
