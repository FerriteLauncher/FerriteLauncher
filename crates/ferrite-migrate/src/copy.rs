//! Copying an instance.
//!
//! The files go into a folder of their own beside the profiles' first
//! ([`Staging`]) and get their final place all at once, so nothing half
//! copied is ever taken for a profile. The originals are only read. They
//! can change meanwhile, when somebody plays: files that did are copied
//! again, and a world that does not come to rest is not taken over at all.

use std::collections::BTreeMap;
use std::fs::{self, File, FileTimes};
use std::io::{self, Read as _, Write as _};
use std::path::{Path, PathBuf};
use std::time::Duration;

use ferrite_net::disk::free_space;
use ferrite_net::download::CancelToken;
use ferrite_paths::IMPORT_DIR_PREFIX;
use sha2::Digest as _;

use crate::survey::{Entry, Part};

/// Left free on the disk, so that the system and the game go on working.
pub const RESERVE_BYTES: u64 = 256 << 20;
/// Files take up whole blocks.
const BLOCK_BYTES: u64 = 4096;
const BUFFER_BYTES: usize = 1 << 20;
/// How often a file is read again when it changes meanwhile.
const ROUNDS: usize = 4;

#[derive(Debug, thiserror::Error)]
pub enum CopyError {
    #[error("cancelled")]
    Cancelled,
    #[error("not enough space on the disk: {} are needed, {} are free", size(*needed), size(*free))]
    Space { needed: u64, free: u64 },
    #[error("the world {0:?} is open in a game; close the game first")]
    WorldOpen(String),
    #[error("{path} keeps changing; close the game or the program that uses it")]
    Changing { path: PathBuf },
    #[error("{path} cannot be read: {source}")]
    Read {
        path: PathBuf,
        #[source]
        source: io::Error,
    },
    #[error("{path} cannot be written: {source}")]
    Write {
        path: PathBuf,
        #[source]
        source: io::Error,
    },
}

/// `bytes` for people.
pub fn size(bytes: u64) -> String {
    let mib = bytes as f64 / f64::from(1 << 20);
    match mib {
        m if m >= 1024.0 => format!("{:.1} GiB", m / 1024.0),
        m if m >= 10.0 => format!("{m:.0} MiB"),
        m if m >= 0.1 => format!("{m:.1} MiB"),
        _ => format!("{} KiB", bytes.div_ceil(1024)),
    }
}

/// The space that `entries` take on a disk.
pub fn space_for<'a>(entries: impl IntoIterator<Item = &'a Entry>) -> u64 {
    entries
        .into_iter()
        .map(|e| e.size.max(1).next_multiple_of(BLOCK_BYTES))
        .sum()
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Progress {
    pub files: u64,
    pub total_files: u64,
    pub bytes: u64,
    pub total_bytes: u64,
}

/// The checksums of a copied mod or pack.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Hashes {
    pub sha1: String,
    pub sha512: String,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Copied {
    pub files: u64,
    pub bytes: u64,
    /// Of the files in the folders of mods and packs, by their place in
    /// the game directory.
    pub hashes: BTreeMap<PathBuf, Hashes>,
    /// Files that could not be read, and why. Never one of a world.
    pub unreadable: Vec<(PathBuf, String)>,
}

/// Copy `entries` into `dest`, an empty folder. When it fails, what is in
/// `dest` is to be deleted.
pub fn copy(
    entries: &[&Entry],
    dest: &Path,
    cancel: &CancelToken,
    on_progress: &(dyn Fn(Progress) + Sync),
) -> Result<Copied, CopyError> {
    copy_and_look(entries, dest, cancel, on_progress, &|path| {
        State::of(path).ok()
    })
}

/// `look` tells what a file is like now.
fn copy_and_look(
    entries: &[&Entry],
    dest: &Path,
    cancel: &CancelToken,
    on_progress: &(dyn Fn(Progress) + Sync),
    look: &dyn Fn(&Path) -> Option<State>,
) -> Result<Copied, CopyError> {
    let needed = space_for(entries.iter().copied()) + RESERVE_BYTES;
    if let Some(free) = free_space(dest).filter(|free| *free < needed) {
        return Err(CopyError::Space { needed, free });
    }
    let files: Vec<&Entry> = entries.iter().filter(|e| !e.is_dir).copied().collect();
    let mut progress = Progress {
        total_files: files.len() as u64,
        total_bytes: files.iter().map(|e| e.size).sum(),
        ..Progress::default()
    };
    on_progress(progress);
    for e in entries.iter().filter(|e| e.is_dir) {
        let to = dest.join(&e.to);
        fs::create_dir_all(&to).map_err(|source| CopyError::Write { path: to, source })?;
    }

    let mut out = Copied::default();
    let mut buffer = vec![0; BUFFER_BYTES];
    // What the files were like when they were copied.
    let mut states = Vec::with_capacity(files.len());
    for e in &files {
        let before = progress.bytes;
        let mut on_bytes = |n: u64| {
            progress.bytes = (progress.bytes + n).min(before + e.size);
            on_progress(progress);
        };
        let state = copy_file(e, dest, cancel, &mut buffer, &mut on_bytes, &mut out)?;
        states.push(state);
        progress.bytes = before + e.size;
        progress.files += 1;
        on_progress(progress);
    }

    // The files of a world belong together, so all have to be from the same
    // time.
    for round in 0.. {
        let changed: Vec<usize> = (0..files.len())
            .filter(|&i| states[i].is_some() && look(&files[i].from) != states[i])
            .collect();
        if changed.is_empty() {
            break;
        }
        if round == ROUNDS {
            match changed.iter().find(|&&i| files[i].part == Part::Worlds) {
                Some(&i) => {
                    return Err(CopyError::Changing {
                        path: files[i].from.clone(),
                    });
                }
                // Such as a mod's cache. Each file by itself is whole.
                None => break,
            }
        }
        for i in changed {
            states[i] = copy_file(files[i], dest, cancel, &mut buffer, &mut |_| {}, &mut out)?;
        }
    }
    out.files = states.iter().flatten().count() as u64;
    out.bytes = states.iter().flatten().map(|s| s.size).sum();
    Ok(out)
}

/// By which a change of a file is noticed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct State {
    size: u64,
    modified: Option<std::time::SystemTime>,
}

impl State {
    fn of(path: &Path) -> io::Result<State> {
        Ok(Self::from(&fs::metadata(path)?))
    }
}

impl From<&fs::Metadata> for State {
    fn from(meta: &fs::Metadata) -> Self {
        Self {
            size: meta.len(),
            modified: meta.modified().ok(),
        }
    }
}

fn is_hashed(e: &Entry) -> bool {
    let is_pack = || {
        let name = e.to.to_string_lossy().to_lowercase();
        [".jar", ".jar.disabled", ".zip"]
            .iter()
            .any(|end| name.ends_with(end))
    };
    matches!(e.part, Part::Mods | Part::Packs) && e.to.components().count() == 2 && is_pack()
}

/// Copy one file; `None` when it could not be read, which is noted.
fn copy_file(
    e: &Entry,
    dest: &Path,
    cancel: &CancelToken,
    buffer: &mut [u8],
    on_bytes: &mut dyn FnMut(u64),
    out: &mut Copied,
) -> Result<Option<State>, CopyError> {
    let to = dest.join(&e.to);
    match copy_once(e, &to, cancel, buffer, on_bytes) {
        Ok((state, hashes)) => {
            if let Some(hashes) = hashes {
                out.hashes.insert(e.to.clone(), hashes);
            }
            Ok(Some(state))
        }
        // A file that is gone meanwhile counts as one of these too.
        Err(CopyError::Read { source, .. }) if e.part != Part::Worlds => {
            let _ = fs::remove_file(&to);
            out.hashes.remove(&e.to);
            out.unreadable.push((e.to.clone(), source.to_string()));
            Ok(None)
        }
        Err(e) => Err(e),
    }
}

fn copy_once(
    e: &Entry,
    to: &Path,
    cancel: &CancelToken,
    buffer: &mut [u8],
    on_bytes: &mut dyn FnMut(u64),
) -> Result<(State, Option<Hashes>), CopyError> {
    let read = |source| CopyError::Read {
        path: e.from.clone(),
        source,
    };
    let write = |source| CopyError::Write {
        path: to.to_owned(),
        source,
    };
    let mut from = File::open(&e.from).map_err(read)?;
    let meta = from.metadata().map_err(read)?;
    let mut file = File::create(to).map_err(write)?;
    let mut hashing = is_hashed(e).then(|| (sha1_smol::Sha1::new(), sha2::Sha512::new()));
    loop {
        if cancel.is_cancelled() {
            return Err(CopyError::Cancelled);
        }
        let n = match from.read(buffer) {
            Ok(0) => break,
            Ok(n) => n,
            Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
            Err(e) => return Err(read(e)),
        };
        file.write_all(&buffer[..n]).map_err(write)?;
        if let Some((sha1, sha512)) = &mut hashing {
            sha1.update(&buffer[..n]);
            sha512.update(&buffer[..n]);
        }
        on_bytes(n as u64);
    }
    // Some mods, and people, go by the times of files.
    if let Ok(time) = meta.modified() {
        let _ = file.set_times(FileTimes::new().set_modified(time));
    }
    let hashes = hashing.map(|(sha1, sha512)| Hashes {
        sha1: sha1.digest().to_string(),
        sha512: sha512
            .finalize()
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect(),
    });
    Ok((State::from(&meta), hashes))
}

const LOCK_FILE: &str = "lock";
const GAME_FOLDER: &str = "game";
const SCRATCH_FOLDER: &str = "scratch";

/// A folder in which a game directory is put together. It goes when this
/// is dropped, and when Ferrite was ended before that, the next time.
#[derive(Debug)]
pub struct Staging {
    dir: PathBuf,
    lock: Option<File>,
}

impl Staging {
    /// A new one in `instances`, the folder of the profiles' folders, so
    /// that it is on the same disk as they are.
    pub fn new(instances: &Path) -> io::Result<Self> {
        fs::create_dir_all(instances)?;
        remove_left_over(instances);
        for n in 1.. {
            let dir = instances.join(format!("{IMPORT_DIR_PREFIX}{}-{n}", std::process::id()));
            match fs::create_dir(&dir) {
                Ok(()) => {}
                Err(e) if e.kind() == io::ErrorKind::AlreadyExists => continue,
                Err(e) => return Err(e),
            }
            let mut staging = Self { dir, lock: None };
            staging.lock = lock(&staging.dir.join(LOCK_FILE), true)?;
            fs::create_dir(staging.game_dir())?;
            return Ok(staging);
        }
        unreachable!("some number is free")
    }

    pub fn game_dir(&self) -> PathBuf {
        self.dir.join(GAME_FOLDER)
    }

    /// A folder on the same disk for files that may still go. It does not
    /// exist.
    pub fn scratch_dir(&self) -> PathBuf {
        self.dir.join(SCRATCH_FOLDER)
    }
}

impl Drop for Staging {
    fn drop(&mut self) {
        // Windows does not delete open files.
        self.lock = None;
        let _ = fs::remove_dir_all(&self.dir);
    }
}

/// Delete what is left in `instances` of copying that was ended, by a loss
/// of power for example. What another Ferrite is copying now stays.
pub fn remove_left_over(instances: &Path) {
    for entry in fs::read_dir(instances).into_iter().flatten().flatten() {
        let name = entry.file_name();
        if !name.to_string_lossy().starts_with(IMPORT_DIR_PREFIX) {
            continue;
        }
        let dir = entry.path();
        // Another Ferrite may be about to lock what it just made.
        let is_new = entry
            .metadata()
            .and_then(|m| m.modified())
            .is_ok_and(|t| t.elapsed().is_ok_and(|e| e < Duration::from_secs(60)));
        let unlocked = match lock(&dir.join(LOCK_FILE), false) {
            Ok(Some(_)) => true,
            Ok(None) => false,
            Err(e) => e.kind() == io::ErrorKind::NotFound && !is_new,
        };
        if unlocked {
            let _ = fs::remove_dir_all(dir);
        }
    }
}

/// The file `path` as long as nobody else has it; `None` when somebody has.
#[cfg(unix)]
fn lock(path: &Path, create: bool) -> io::Result<Option<File>> {
    use std::os::fd::AsRawFd as _;
    let file = File::options()
        .read(true)
        .write(true)
        .create(create)
        .truncate(false)
        .open(path)?;
    // SAFETY: the descriptor is open.
    let done = unsafe { libc::flock(file.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) };
    Ok((done == 0).then_some(file))
}

#[cfg(windows)]
fn lock(path: &Path, create: bool) -> io::Result<Option<File>> {
    use std::os::windows::fs::OpenOptionsExt as _;
    const ERROR_SHARING_VIOLATION: i32 = 32;
    let file = File::options()
        .read(true)
        .write(true)
        .create(create)
        .truncate(false)
        .share_mode(0)
        .open(path);
    match file {
        Ok(f) => Ok(Some(f)),
        Err(e) if e.raw_os_error() == Some(ERROR_SHARING_VIOLATION) => Ok(None),
        Err(e) => Err(e),
    }
}

#[cfg(test)]
mod tests;
