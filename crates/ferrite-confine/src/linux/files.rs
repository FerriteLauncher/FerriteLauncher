//! Tells what a watched game looks for outside its own files.
//!
//! The kernel holds the calls that open, look for or create a file until the
//! runner has read the path, and then does them as if nothing had been. What
//! the game may use is Landlock's to decide, not this module's: another
//! thread of the game could change a path after it was read here.

use std::ffi::OsStr;
use std::os::unix::ffi::OsStrExt as _;
use std::path::{Component, Path, PathBuf};
use std::sync::Arc;
use std::sync::mpsc::{Receiver, SyncSender, sync_channel};
use std::time::Duration;

use ferrite_sandbox::access::Target;
use ferrite_sandbox::{Access, Policy, SharedFolder};

use super::report::Reporter;

/// Where there are no files of the user's. Programs look around there without
/// a reason that a player could judge.
const OF_THE_SYSTEM: &[&str] = &[
    "/bin", "/boot", "/dev", "/etc", "/lib", "/lib32", "/lib64", "/libx32", "/nix", "/proc",
    "/run", "/sbin", "/sys", "/usr", "/var",
];

/// In these there are files of the user's all the same: disks that were
/// plugged in, and the home folders of some systems.
const OF_THE_USER: &[&str] = &["/run/media", "/var/home"];

/// In `/tmp`: what the display and other Java programs leave there.
const OF_PROGRAMS: &[&str] = &[".X", ".ICE", "hsperfdata_", ".java_pid"];

/// How long the end of a game waits for what it did just before.
const LAST_WORDS: Duration = Duration::from_secs(1);

/// Paths that wait to be told. When there are more, some are left out.
const MAX_WAITING: usize = 4096;

/// A path that the game used, from the root and without `..`.
struct Used {
    path: PathBuf,
    write: bool,
}

enum Message {
    Used(Used),
    /// Everything before this has been told.
    End(SyncSender<()>),
}

/// Waits until everything is told that the game used.
pub struct Rest(SyncSender<Message>);

impl Rest {
    pub fn wait(self) {
        let (told, wait) = sync_channel(1);
        if self.0.try_send(Message::End(told)).is_ok() {
            let _ = wait.recv_timeout(LAST_WORDS);
        }
    }
}

#[derive(Debug)]
pub struct Files {
    /// What the game may use anyway.
    own: Vec<PathBuf>,
    /// The folders that the player let it use.
    chosen: Vec<SharedFolder>,
    told: SyncSender<Message>,
}

/// `path` without `.` and `..`, which are taken as they are written.
fn plain(path: &Path) -> PathBuf {
    let mut plain = PathBuf::new();
    for part in path.components() {
        match part {
            Component::ParentDir => {
                plain.pop();
            }
            Component::CurDir => {}
            other => plain.push(other),
        }
    }
    plain
}

impl Files {
    pub fn start(policy: &Policy, reporter: Arc<Reporter>) -> std::io::Result<Self> {
        let chosen: Vec<SharedFolder> = (policy.watch.iter().flat_map(|w| &w.folders))
            .flat_map(|f| {
                let write = f.write;
                with_real_paths(std::iter::once(&f.path))
                    .map(move |path| SharedFolder { path, write })
            })
            .collect();
        let own = with_real_paths(
            (policy.rules.iter())
                .filter(|r| r.access != Access::List)
                .map(|r| &r.path),
        )
        .filter(|p| !chosen.iter().any(|c| c.path == *p))
        .collect();
        let (told, waiting) = sync_channel(MAX_WAITING);
        let folders = chosen.clone();
        // Looking whether a file is there can take long, for example on
        // another computer's disk.
        std::thread::Builder::new().spawn(move || tell(&waiting, &folders, &reporter))?;
        Ok(Files { own, chosen, told })
    }

    pub fn rest(&self) -> Rest {
        Rest(self.told.clone())
    }

    /// The game used `path` as seen from `from`, which is only asked for when
    /// it matters.
    pub fn used(&self, path: &[u8], write: bool, from: impl FnOnce() -> Option<PathBuf>) {
        if path.is_empty() {
            return;
        }
        let path = Path::new(OsStr::from_bytes(path));
        let path = match path.is_absolute() {
            true => plain(path),
            false => match from() {
                Some(from) => plain(&from.join(path)),
                None => return,
            },
        };
        if chosen_for(&self.chosen, &path).is_some() || self.is_of_interest(&path) {
            let _ = self.told.try_send(Message::Used(Used { path, write }));
        }
    }

    fn is_of_interest(&self, path: &Path) -> bool {
        let of_programs = path.strip_prefix("/tmp").is_ok_and(|rest| {
            let name = rest.as_os_str().to_string_lossy();
            name.is_empty() || OF_PROGRAMS.iter().any(|p| name.starts_with(p))
        });
        let is_in = |folders: &[&str]| folders.iter().any(|f| path.starts_with(f));
        !of_programs
            && (!is_in(OF_THE_SYSTEM) || is_in(OF_THE_USER))
            && !(self.own.iter())
                .chain(self.chosen.iter().map(|c| &c.path))
                // What leads to a file of the game's is looked at on the way.
                .any(|own| path.starts_with(own) || own.starts_with(path))
    }
}

/// The narrowest of the `folders` that `path` is in.
fn chosen_for<'a>(folders: &'a [SharedFolder], path: &Path) -> Option<&'a SharedFolder> {
    let around = folders.iter().filter(|f| path.starts_with(&f.path));
    around.max_by_key(|f| f.path.as_os_str().len())
}

/// `paths`, and where they really are if there is a link on the way.
fn with_real_paths<'a>(paths: impl Iterator<Item = &'a PathBuf>) -> impl Iterator<Item = PathBuf> {
    paths.flat_map(|p| {
        let real = std::fs::canonicalize(p).ok().filter(|real| real != p);
        std::iter::once(p.clone()).chain(real)
    })
}

fn tell(waiting: &Receiver<Message>, folders: &[SharedFolder], reporter: &Reporter) {
    for message in waiting {
        let Used { path, write } = match message {
            Message::Used(used) => used,
            Message::End(told) => {
                let _ = told.send(());
                continue;
            }
        };
        if let Some(folder) = chosen_for(folders, &path) {
            // One line for the folder, not one for each file in it.
            let path = folder.path.clone();
            reporter.tried(Target::File { path, write }, folder.write || !write);
            continue;
        }
        // Programs look for files in many places. Where there is none, there
        // is nothing to allow.
        let is_there = |p: &Path| p.symlink_metadata().is_ok();
        if is_there(&path) || (write && path.parent().is_some_and(is_there)) {
            reporter.tried(Target::File { path, write }, false);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_what_is_not_the_games_is_of_interest() {
        let (told, waiting) = sync_channel(10);
        let files = Files {
            own: vec!["/home/u/ferrite/instances/a".into(), "/usr".into()],
            chosen: vec![SharedFolder::read_only("/home/u/schematics")],
            told,
        };
        let cwd = || Some(PathBuf::from("/home/u/ferrite/instances/a"));
        for path in [
            "/home/u/ferrite/instances/a/mods/x.jar",
            "saves/x",
            "/home/u/ferrite/instances/a/../a/x",
            // On the way to its own.
            "/home/u",
            "/usr/lib/x",
            "/etc/passwd",
            "/tmp/.X11-unix/X0",
            "/tmp",
            "",
        ] {
            files.used(path.as_bytes(), false, cwd);
        }
        for path in [
            "/home/u/.ssh/id_ed25519",
            "../b/options.txt",
            "/home/u/ferrite/instances/a/../../accounts.json",
            "/tmp/other",
            "/run/media/u/disk/x",
            "/home/u/schematics/x",
            "/home/u/schematics",
        ] {
            files.used(path.as_bytes(), false, cwd);
        }
        drop(files);
        let told: Vec<_> = waiting
            .iter()
            .map(|m| match m {
                Message::Used(used) => used.path,
                Message::End(_) => unreachable!(),
            })
            .collect();
        assert_eq!(
            told,
            [
                "/home/u/.ssh/id_ed25519",
                "/home/u/ferrite/instances/b/options.txt",
                "/home/u/ferrite/accounts.json",
                "/tmp/other",
                "/run/media/u/disk/x",
                "/home/u/schematics/x",
                "/home/u/schematics",
            ]
            .map(PathBuf::from)
        );
    }

    #[test]
    fn a_folder_that_was_chosen_is_told_as_one() {
        let folders = [
            SharedFolder::read_only("/ferrite/a"),
            SharedFolder::writable("/ferrite/a/b"),
        ];
        let told = |path: &str| {
            chosen_for(&folders, Path::new(path)).map(|f| (f.path.to_str().unwrap(), f.write))
        };
        assert_eq!(told("/ferrite/a/x"), Some(("/ferrite/a", false)));
        assert_eq!(told("/ferrite/a/b/x"), Some(("/ferrite/a/b", true)));
        assert_eq!(told("/ferrite/ab"), None);
    }
}
