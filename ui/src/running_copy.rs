//! One window at a time for each data folder: a second start brings the
//! first one's window to the front and ends.
//!
//! The copy that runs holds a lock on a file in the data folder. The system
//! takes it away with the process, so a copy that crashed never stands in
//! the way of the next start, whatever files it left behind. Only the copy
//! with the lock listens for others.
//!
//! A second start sends one line, the token its desktop gave it to come to
//! the front with (or an empty line), and waits for the answer that the
//! window shows. When none comes, because the other one hangs, it starts
//! all the same.

use std::fs::{File, TryLockError};
use std::io::{self, BufRead as _, BufReader, Read as _, Write as _};
use std::path::Path;
use std::sync::mpsc;
use std::time::{Duration, Instant};

use async_channel::{Receiver, Sender};
use interprocess::local_socket::prelude::*;
use interprocess::local_socket::{ListenerOptions, Name, Stream};

/// How long a second start waits for the first one's window. A slow
/// computer may still be starting that one.
pub const PATIENCE: Duration = Duration::from_secs(10);
const LOCK_FILE: &str = "window.lock";
const SHOWN: &[u8] = b"shown\n";
/// More than any token a desktop gives.
const LONGEST_LINE: u64 = 4096;

/// What a start finds.
pub enum Start {
    /// No other copy uses the data folder; this one goes on.
    First(RunningCopy),
    /// The window of the copy that runs is at the front.
    Shown,
    /// This copy goes on, but cannot tell or be told of others.
    Alone(String),
}

/// Another start asks for the window.
pub struct Knock {
    /// What its desktop lets a window come to the front with.
    pub token: Option<String>,
    answer: Stream,
}

impl Knock {
    /// Tell the other start that the window shows, so that it can end.
    pub fn shown(mut self) {
        // It may have given up meanwhile.
        let _ = self.answer.write_all(SHOWN);
    }
}

/// Held while this copy is the one that runs.
pub struct RunningCopy {
    knocks: Receiver<Knock>,
    _lock: File,
}

impl RunningCopy {
    /// Wait for the next start that asks for the window. A method, because
    /// a task that used the channel alone would take only that along, and
    /// the lock would end.
    pub async fn next(&self) -> Option<Knock> {
        self.knocks.recv().await.ok()
    }
}

/// Become the copy that runs for the data folder `root`, or have the one
/// that does show its window.
pub fn start(root: &Path, token: Option<&str>, patience: Duration) -> Start {
    let until = Instant::now() + patience;
    let lock = match open_lock(root) {
        Ok(lock) => lock,
        Err(e) => return Start::Alone(format!("cannot open {LOCK_FILE}: {e}")),
    };
    let address = Address::of(root);
    loop {
        match lock.try_lock() {
            Ok(()) => {
                return match listen(&address) {
                    Ok(knocks) => Start::First(RunningCopy {
                        knocks,
                        _lock: lock,
                    }),
                    Err(e) => Start::Alone(format!("cannot listen for other copies: {e}")),
                };
            }
            Err(TryLockError::WouldBlock) => {}
            // Some network drives have no locks.
            Err(TryLockError::Error(e)) => {
                return Start::Alone(format!("cannot lock {LOCK_FILE}: {e}"));
            }
        }
        let left = until.saturating_duration_since(Instant::now());
        if left.is_zero() {
            return Start::Alone("the copy that runs does not answer".into());
        }
        if knock(&address, token, left) {
            return Start::Shown;
        }
        // It is only starting, or just ending.
        std::thread::sleep(Duration::from_millis(50));
    }
}

fn open_lock(root: &Path) -> io::Result<File> {
    std::fs::create_dir_all(root)?;
    let path = root.join(LOCK_FILE);
    File::options()
        .create(true)
        .truncate(false)
        .read(true)
        .write(true)
        .open(path)
}

/// Where the copy that runs for a data folder listens.
struct Address(String);

impl Address {
    fn of(root: &Path) -> Self {
        let root = root.canonicalize().unwrap_or_else(|_| root.to_owned());
        let name = format!(
            "ferrite-{:016x}",
            fnv1a(root.as_os_str().as_encoded_bytes())
        );
        #[cfg(windows)]
        return Self(name);
        #[cfg(not(windows))]
        {
            let folder = std::env::var_os("XDG_RUNTIME_DIR")
                .filter(|d| !d.is_empty())
                .map_or_else(std::env::temp_dir, std::path::PathBuf::from);
            Self(folder.join(name + ".sock").to_string_lossy().into_owned())
        }
    }

    fn name(&self) -> io::Result<Name<'_>> {
        #[cfg(windows)]
        return self
            .0
            .as_str()
            .to_ns_name::<interprocess::local_socket::GenericNamespaced>();
        #[cfg(not(windows))]
        self.0
            .as_str()
            .to_fs_name::<interprocess::local_socket::GenericFilePath>()
    }
}

/// A hash that stays the same in every version of Ferrite.
fn fnv1a(bytes: &[u8]) -> u64 {
    bytes.iter().fold(0xcbf2_9ce4_8422_2325, |hash, b| {
        (hash ^ u64::from(*b)).wrapping_mul(0x0100_0000_01b3)
    })
}

/// Pass on what other starts ask for. Only the copy with the lock may do
/// this: it takes the place of a socket that a crash left behind.
fn listen(address: &Address) -> io::Result<Receiver<Knock>> {
    let listener = ListenerOptions::new()
        .name(address.name()?)
        .try_overwrite(true)
        .create_sync()?;
    let (send, knocks) = async_channel::unbounded();
    std::thread::Builder::new()
        .name("ferrite-other-starts".into())
        .spawn(move || {
            for stream in listener.incoming() {
                let Ok(stream) = stream else {
                    // Out of file handles, for one. Not a reason to spin.
                    std::thread::sleep(Duration::from_millis(100));
                    continue;
                };
                let send = send.clone();
                // One that says nothing must not keep out the next.
                let read = std::thread::Builder::new()
                    .name("ferrite-other-start".into())
                    .spawn(move || pass_on(stream, &send));
                drop(read);
            }
        })?;
    Ok(knocks)
}

fn pass_on(stream: Stream, send: &Sender<Knock>) {
    let mut line = String::new();
    let mut reader = BufReader::new(stream);
    let read = (&mut reader).take(LONGEST_LINE).read_line(&mut line);
    if read.is_err() || !line.ends_with('\n') {
        return;
    }
    let token = line.trim();
    let knock = Knock {
        token: (!token.is_empty()).then(|| token.to_owned()),
        answer: reader.into_inner(),
    };
    let _ = send.send_blocking(knock);
}

/// Ask the copy that listens at `address` for its window. Whether it
/// showed it within `patience`.
fn knock(address: &Address, token: Option<&str>, patience: Duration) -> bool {
    let line = format!("{}\n", token.unwrap_or_default().trim());
    let address = Address(address.0.clone());
    let (done, shown) = mpsc::channel();
    // On a thread of its own, as a named pipe has no time limit for reading.
    let asked = std::thread::Builder::new()
        .name("ferrite-knock".into())
        .spawn(move || {
            let ask = || -> io::Result<bool> {
                let mut stream = Stream::connect(address.name()?)?;
                let_come_to_front();
                stream.write_all(line.as_bytes())?;
                let mut answer = String::new();
                BufReader::new(stream)
                    .take(LONGEST_LINE)
                    .read_line(&mut answer)?;
                Ok(answer.as_bytes() == SHOWN)
            };
            let _ = done.send(ask().unwrap_or(false));
        });
    asked.is_ok() && shown.recv_timeout(patience).unwrap_or(false)
}

/// Windows lets only the program that the user just started come to the
/// front, or another one that it allows to.
fn let_come_to_front() {
    #[cfg(windows)]
    // SAFETY: takes no pointers. If it is refused, the window's button on
    // the taskbar flashes instead.
    unsafe {
        use windows_sys::Win32::UI::WindowsAndMessaging::{ASFW_ANY, AllowSetForegroundWindow};
        AllowSetForegroundWindow(ASFW_ANY);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SOON: Duration = Duration::from_millis(300);

    fn first(root: &Path) -> RunningCopy {
        match start(root, None, PATIENCE) {
            Start::First(copy) => copy,
            Start::Shown => panic!("there is no other copy"),
            Start::Alone(why) => panic!("{why}"),
        }
    }

    #[test]
    fn a_second_start_shows_the_first_ones_window() {
        let dir = tempfile::tempdir().unwrap();
        let copy = first(dir.path());
        let knocks = copy.knocks.clone();
        let window = std::thread::spawn(move || {
            let mut tokens = Vec::new();
            for _ in 0..2 {
                let knock = knocks.recv_blocking().unwrap();
                tokens.push(knock.token.clone());
                knock.shown();
            }
            tokens
        });
        for token in [Some("a token"), None] {
            assert!(matches!(start(dir.path(), token, PATIENCE), Start::Shown));
        }
        assert_eq!(window.join().unwrap(), [Some("a token".to_owned()), None]);
    }

    #[test]
    fn a_copy_that_does_not_answer_is_not_waited_for_forever() {
        let dir = tempfile::tempdir().unwrap();
        let _copy = first(dir.path());
        assert!(matches!(start(dir.path(), None, SOON), Start::Alone(_)));
    }

    #[test]
    fn a_start_while_the_other_one_ends_takes_its_place() {
        let dir = tempfile::tempdir().unwrap();
        let copy = first(dir.path());
        let ends = std::thread::spawn(move || {
            // Asked for its window when it is past showing one.
            let knock = copy.knocks.recv_blocking().unwrap();
            drop(copy);
            drop(knock);
        });
        // The listener of a process ends with it. Here it goes on, and its
        // name is taken over.
        let second = start(dir.path(), None, PATIENCE);
        ends.join().unwrap();
        #[cfg(not(windows))]
        assert!(matches!(second, Start::First(_)));
        #[cfg(windows)]
        assert!(!matches!(second, Start::Shown));
    }

    #[test]
    fn other_data_folders_have_copies_of_their_own() {
        let (a, b) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
        let (_a, _b) = (first(a.path()), first(b.path()));
    }

    #[cfg(unix)]
    #[test]
    fn a_folder_reached_another_way_is_the_same() {
        let dir = tempfile::tempdir().unwrap();
        let link = dir.path().join("link");
        let root = dir.path().join("root");
        std::fs::create_dir(&root).unwrap();
        std::os::unix::fs::symlink(&root, &link).unwrap();
        assert_eq!(Address::of(&root).0, Address::of(&link).0);
    }

    #[cfg(unix)]
    #[test]
    fn a_socket_that_a_crash_left_is_no_obstacle() {
        let dir = tempfile::tempdir().unwrap();
        let address = Address::of(dir.path());
        // Dropping a listener of the standard library leaves its file.
        drop(std::os::unix::net::UnixListener::bind(&address.0).unwrap());
        assert!(Path::new(&address.0).exists());
        let copy = first(dir.path());
        std::thread::spawn(move || copy.knocks.recv_blocking().unwrap().shown());
        assert!(matches!(start(dir.path(), None, PATIENCE), Start::Shown));
        std::fs::remove_file(&address.0).unwrap();
    }

    #[test]
    fn the_name_stays_the_same_between_versions() {
        assert_eq!(fnv1a(b""), 0xcbf2_9ce4_8422_2325);
        assert_eq!(fnv1a(b"a"), 0xaf63_dc4c_8601_ec8c);
    }
}
