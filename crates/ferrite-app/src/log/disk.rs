//! The file with the older lines of a log.

use std::fs::File;
use std::io;
use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};

use ferrite_net::disk::free_space;

/// A file only this process knows, that goes away with it. One thread
/// writes it; any number may read what was written.
#[derive(Debug)]
pub(super) struct OverflowFile {
    file: File,
    end: AtomicU64,
}

impl OverflowFile {
    pub fn create(folder: &Path) -> io::Result<Self> {
        std::fs::create_dir_all(folder)?;
        #[cfg(windows)]
        remove_left_over(folder);
        Ok(Self {
            file: tempfile::tempfile_in(folder)?,
            end: AtomicU64::new(0),
        })
    }

    /// Write `bytes` at the end and return where they are, unless less than
    /// `leave` bytes of the disk with `folder` would stay free.
    pub fn append(&self, bytes: &[u8], leave: u64, folder: &Path) -> io::Result<u64> {
        let needed = leave.saturating_add(bytes.len() as u64);
        if free_space(folder).is_some_and(|free| free < needed) {
            return Err(io::ErrorKind::StorageFull.into());
        }
        let at = self.end.load(Ordering::Relaxed);
        write_at(&self.file, bytes, at)?;
        self.end.store(at + bytes.len() as u64, Ordering::Relaxed);
        Ok(at)
    }

    pub fn read(&self, at: u64, size: usize) -> io::Result<Vec<u8>> {
        let mut bytes = vec![0; size];
        read_at(&self.file, &mut bytes, at)?;
        Ok(bytes)
    }
}

/// Why a log could not be written, for people.
pub(super) fn reason(e: &io::Error) -> String {
    match e.kind() {
        io::ErrorKind::StorageFull => "the disk is almost full".to_owned(),
        _ => e.to_string(),
    }
}

/// Windows deletes the files when Ferrite ends or crashes, but not when
/// the computer loses its power. Those that another Ferrite uses cannot be
/// removed.
#[cfg(windows)]
fn remove_left_over(folder: &Path) {
    for entry in std::fs::read_dir(folder).into_iter().flatten().flatten() {
        std::fs::remove_file(entry.path()).ok();
    }
}

#[cfg(unix)]
fn write_at(file: &File, bytes: &[u8], at: u64) -> io::Result<()> {
    std::os::unix::fs::FileExt::write_all_at(file, bytes, at)
}

#[cfg(unix)]
fn read_at(file: &File, bytes: &mut [u8], at: u64) -> io::Result<()> {
    std::os::unix::fs::FileExt::read_exact_at(file, bytes, at)
}

#[cfg(windows)]
fn write_at(file: &File, mut bytes: &[u8], mut at: u64) -> io::Result<()> {
    while !bytes.is_empty() {
        match std::os::windows::fs::FileExt::seek_write(file, bytes, at)? {
            0 => return Err(io::ErrorKind::WriteZero.into()),
            n => (bytes, at) = (&bytes[n..], at + n as u64),
        }
    }
    Ok(())
}

#[cfg(windows)]
fn read_at(file: &File, mut bytes: &mut [u8], mut at: u64) -> io::Result<()> {
    while !bytes.is_empty() {
        match std::os::windows::fs::FileExt::seek_read(file, bytes, at)? {
            0 => return Err(io::ErrorKind::UnexpectedEof.into()),
            n => (bytes, at) = (&mut bytes[n..], at + n as u64),
        }
    }
    Ok(())
}
