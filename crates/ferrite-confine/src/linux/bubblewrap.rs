//! The view of the file system and of other programs that a sandboxed game
//! gets where [bubblewrap](https://github.com/containers/bubblewrap)
//! (`bwrap`) is installed and works.
//!
//! Landlock refuses what the policy does not name. bubblewrap builds a file
//! system that has only what the policy names, so that the rest is not there
//! at all, and a process id namespace, in which the game sees only its own
//! processes. It comes on top: inside, everything is confined as without it
//! ([`super::inside`]).
//!
//! What a rule names keeps its path, and links on the way to it are made
//! again, so the paths of the policy mean the same on both sides.

use std::collections::{BTreeMap, VecDeque};
use std::ffi::OsStr;
use std::os::fd::AsRawFd as _;
use std::path::{Component, Path, PathBuf};
use std::process::{Command, Stdio};

use ferrite_sandbox::{Access, Policy};

use super::inside;

/// Set to `off` to go without bubblewrap, or to the path of the program.
const VARIABLE: &str = "FERRITE_BWRAP";

/// How a path gets into the game's file system. A later one allows more.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Bind {
    ReadOnly,
    Writable,
    Device,
}

impl Bind {
    fn option(self) -> &'static str {
        match self {
            Bind::ReadOnly => "--ro-bind",
            Bind::Writable => "--bind",
            Bind::Device => "--dev-bind",
        }
    }
}

/// bubblewrap with the options for one policy.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Bubblewrap {
    program: PathBuf,
    options: Vec<String>,
}

/// Where the program is, if it is to be used.
fn find() -> Result<PathBuf, String> {
    match std::env::var_os(VARIABLE) {
        Some(v) if v == "off" => return Err(format!("{VARIABLE} is set to off")),
        Some(v) if !v.is_empty() => return Ok(v.into()),
        _ => {}
    }
    std::env::split_paths(&std::env::var_os("PATH").unwrap_or_default())
        .filter(|dir| dir.is_absolute())
        .map(|dir| dir.join("bwrap"))
        .find(|p| p.is_file())
        .ok_or_else(|| "it is not installed".to_owned())
}

impl Bubblewrap {
    /// bubblewrap for `policy`, after trying it. The error says why the game
    /// goes without.
    pub fn new(policy: &Policy) -> Result<Self, String> {
        let options = options(policy).ok_or("a path is not Unicode")?;
        Self::with(options)
    }

    /// Whether it works on this system.
    pub fn support() -> Result<(), String> {
        Self::with(vec!["--ro-bind".into(), "/".into(), "/".into()]).map(drop)
    }

    fn with(options: Vec<String>) -> Result<Self, String> {
        let it = Bubblewrap {
            program: find()?,
            options,
        };
        it.attempt()?;
        Ok(it)
    }

    /// Start this program inside, where it ends at once.
    fn attempt(&self) -> Result<(), String> {
        let me = inside::this_program().map_err(|e| e.to_string())?;
        let fd = me.as_raw_fd();
        let mut command = self.command(&[fd]);
        command.args(inside::arguments(fd, inside::NOTHING));
        let out = command
            .stdin(Stdio::null())
            .output()
            .map_err(|e| format!("{} does not start: {e}", self.program.display()))?;
        if out.status.success() {
            return Ok(());
        }
        let said = String::from_utf8_lossy(&out.stderr);
        Err(match said.lines().rfind(|l| !l.trim().is_empty()) {
            Some(line) => line.trim().to_owned(),
            None => out.status.to_string(),
        })
    }

    /// A command that runs what is added to it inside. That program gets the
    /// file descriptors `keep`.
    pub fn command(&self, keep: &[i32]) -> Command {
        let mut command = ferrite_process::command::command(&self.program);
        command
            // What is inside ends with the helper, and with its first process.
            .args(["--die-with-parent", "--as-pid-1", "--unshare-pid"])
            .args(["--proc", "/proc", "--dev", "/dev"])
            .args(&self.options)
            .args(["--remount-ro", "/", "--"]);
        inside::keep_open(&mut command, keep);
        command
    }
}

/// The options that build the file system for `policy`. `None` when a path
/// cannot be written down.
fn options(policy: &Policy) -> Option<Vec<String>> {
    let mut links = BTreeMap::new();
    let mut binds: BTreeMap<PathBuf, Bind> = BTreeMap::new();
    for rule in &policy.rules {
        let how = match rule.access {
            Access::Read | Access::ReadExec | Access::UnixSocket => Bind::ReadOnly,
            Access::ReadWrite => Bind::Writable,
            Access::Device => Bind::Device,
            // What may be used in the directory has rules of its own.
            Access::List => continue,
        };
        if is_new_inside(&rule.path) {
            continue;
        }
        // What is missing is no error here: if it is required, the
        // confinement inside says so.
        if let Some(real) = follow(&rule.path, &mut links) {
            let bind = binds.entry(real).or_insert(how);
            *bind = how.max(*bind);
        }
    }

    let mut options = Vec::new();
    let mut add = |words: [&OsStr; 3]| {
        for w in words {
            options.push(w.to_str()?.to_owned());
        }
        Some(())
    };
    // Sorted, so a directory comes before what is in it.
    let mut mounted: Vec<(&Path, Bind)> = Vec::new();
    for (path, how) in &binds {
        let around = mounted.iter().rfind(|(dir, _)| path.starts_with(dir));
        if around.is_some_and(|(_, outer)| outer >= how) {
            continue;
        }
        mounted.push((path, *how));
        add([how.option().as_ref(), path.as_ref(), path.as_ref()])?;
    }
    for (link, to) in &links {
        if !mounted.iter().any(|(dir, _)| link.starts_with(dir)) {
            add(["--symlink".as_ref(), to.as_ref(), link.as_ref()])?;
        }
    }
    Some(options)
}

/// Whether bubblewrap makes `path` anew: the processes in the sandbox, the
/// devices that every program may open, and shared memory.
fn is_new_inside(path: &Path) -> bool {
    const NEW: [&str; 7] = [
        "/proc",
        "/dev/shm",
        "/dev/null",
        "/dev/zero",
        "/dev/full",
        "/dev/random",
        "/dev/urandom",
    ];
    NEW.iter().any(|new| path.starts_with(new))
}

/// The real path of `path`, with the links on the way to it in `links`.
/// `None` when there is nothing.
fn follow(path: &Path, links: &mut BTreeMap<PathBuf, PathBuf>) -> Option<PathBuf> {
    // As many as the kernel follows.
    let mut left = 40;
    let parts = |p: &Path| {
        p.components()
            .map(|c| PathBuf::from(c.as_os_str()))
            .collect()
    };
    let mut rest: VecDeque<PathBuf> = parts(path);
    let mut real = PathBuf::from("/");
    while let Some(next) = rest.pop_front() {
        match next.components().next()? {
            Component::RootDir => real = PathBuf::from("/"),
            Component::ParentDir => drop(real.pop()),
            Component::CurDir | Component::Prefix(_) => {}
            Component::Normal(name) => {
                let here = real.join(name);
                if !here.symlink_metadata().ok()?.is_symlink() {
                    real = here;
                    continue;
                }
                left -= 1;
                if left == 0 {
                    return None;
                }
                let to = std::fs::read_link(&here).ok()?;
                let mut ahead: VecDeque<PathBuf> = parts(&to);
                ahead.append(&mut rest);
                rest = ahead;
                links.insert(here, to);
            }
        }
    }
    Some(real)
}

#[cfg(test)]
mod tests {
    use std::fs::{create_dir_all, write};
    use std::os::unix::fs::symlink;

    use ferrite_sandbox::{PathRule, SandboxLevel};

    use super::*;

    fn policy(rules: &[(&Path, Access)]) -> Policy {
        Policy {
            level: SandboxLevel::Filesystem,
            game_dir: "/game".into(),
            rules: rules
                .iter()
                .map(|(path, access)| PathRule {
                    path: (*path).to_owned(),
                    access: *access,
                    required: false,
                })
                .collect(),
            network: true,
            env: vec![],
            jvm_args: vec![],
            private_dirs: vec![],
            home: None,
            abstract_sockets: vec![],
            notes: vec![],
            destinations: None,
        }
    }

    #[test]
    fn only_what_the_policy_names_is_there() {
        let dir = tempfile::tempdir().unwrap();
        let base = dir.path().canonicalize().unwrap();
        let at = |name: &str| base.join(name);
        for d in ["data/game", "data/assets/skins", "data/assets/more", "run"] {
            create_dir_all(at(d)).unwrap();
        }
        write(at("run/wayland-0"), "").unwrap();
        // The way to all of it goes over a link, and one more is on it.
        symlink("data", at("link")).unwrap();
        symlink(at("run"), at("data/run")).unwrap();
        let options = options(&policy(&[
            (&at("link/assets/skins"), Access::ReadWrite),
            (&at("link/assets"), Access::Read),
            (&at("link/assets/more"), Access::Read),
            (&at("link/game"), Access::ReadWrite),
            (&at("link/game"), Access::Read),
            (&at("link/run/wayland-0"), Access::UnixSocket),
            (&at("link/run/pipewire-0"), Access::UnixSocket),
            (&at("run"), Access::List),
            (Path::new("/proc"), Access::Read),
            (Path::new("/dev/null"), Access::Device),
            (Path::new("/dev/shm"), Access::ReadWrite),
        ]))
        .unwrap();
        let text = |name: &str| at(name).to_str().unwrap().to_owned();
        let mount = |how: &str, name: &str| [how.to_owned(), text(name), text(name)];
        let expected = [
            mount("--ro-bind", "data/assets"),
            // Not `more`, which comes with the directory around it.
            mount("--bind", "data/assets/skins"),
            mount("--bind", "data/game"),
            mount("--ro-bind", "run/wayland-0"),
            ["--symlink".into(), text("run"), text("data/run")],
            ["--symlink".into(), "data".into(), text("link")],
        ];
        assert_eq!(options, expected.concat());
    }

    #[test]
    fn links_are_followed_as_the_kernel_does() {
        let dir = tempfile::tempdir().unwrap();
        let base = dir.path().canonicalize().unwrap();
        create_dir_all(base.join("a/b")).unwrap();
        symlink("../a/b", base.join("a/up")).unwrap();
        symlink("circle", base.join("circle")).unwrap();
        let mut links = BTreeMap::new();
        let mut real = |name: &str| follow(&base.join(name), &mut links);
        assert_eq!(real("a/up/../up"), Some(base.join("a/b")));
        assert_eq!(real("circle"), None);
        assert_eq!(real("a/missing"), None);
        assert_eq!(links[&base.join("a/up")], Path::new("../a/b"));
    }
}
