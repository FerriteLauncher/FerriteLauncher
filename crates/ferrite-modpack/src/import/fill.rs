//! Put the files of a pack that the user downloaded by hand in place,
//! once ([`fill_blocked`]) or while they arrive ([`Downloads`]).
//!
//! Whether a download is finished shows in the file itself: one with the
//! published SHA-1 is complete, whatever the browser does with names,
//! sizes and temporary files. Hashing is kept rare instead: only files of
//! the right size (or, without a published size, the right name) are read,
//! and each only once while it stays as it is. The folders the files are
//! downloaded to are only read, never changed.

use std::collections::BTreeMap;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

use super::{ImportError, archive, io_err};
use crate::installed::PackRecords;
use crate::{BlockedFile, PackPath, PackRecord};
use ferrite_mods::switch::{Place, disk_name, place as place_of};

/// What putting downloaded files in place did.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct FillReport {
    /// Files put in place, with where they were found.
    pub placed: Vec<(PackPath, PathBuf)>,
    /// Files that were in place already, put there by the user.
    pub already_there: Vec<PackPath>,
    /// Files with the right name but other contents, which were not used.
    pub mismatched: Vec<(PackPath, PathBuf)>,
    /// Files that were found, but not put in place because another file
    /// is there ([`Filling::ByItself`] only).
    pub occupied: Vec<(PackPath, PathBuf)>,
    /// Files that were found but could not be copied, with the reason.
    pub failed: Vec<(PackPath, String)>,
    /// Files still missing.
    pub missing: Vec<BlockedFile>,
}

/// Who wants the files to be put in place.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Filling {
    /// The user, now: what is in the folders counts as downloaded, and a
    /// file in the place of a missing one is replaced.
    Asked,
    /// Nobody in particular, while files may still be arriving. A file
    /// without a published SHA-1 is taken only when its name and size are
    /// right and it did not change since the last look, and nothing in the
    /// game directory is replaced.
    ByItself,
}

/// The files in the folders that the user downloads to, remembered from
/// one look to the next, so that a file is read only when it is new or
/// changed.
#[derive(Debug, Default)]
pub struct Downloads {
    files: BTreeMap<PathBuf, Seen>,
    /// The same for files in the places of missing ones.
    in_place: BTreeMap<PathBuf, Seen>,
}

#[derive(Debug, Clone)]
struct Seen {
    len: u64,
    modified: Option<SystemTime>,
    /// It was the same at the look before.
    settled: bool,
    sha1: Option<String>,
}

impl Seen {
    fn new(meta: &fs::Metadata, before: Option<Seen>) -> Self {
        let (len, modified) = (meta.len(), meta.modified().ok());
        let before = before.filter(|b| (b.len, b.modified) == (len, modified));
        Seen {
            len,
            modified,
            settled: before.is_some(),
            // A hash from the look at which the file was new may be one of
            // a file still being written: clocks of file systems are coarse.
            sha1: before.filter(|b| b.settled).and_then(|b| b.sha1),
        }
    }

    /// `None` when the file cannot be read (now).
    fn sha1(&mut self, path: &Path) -> Option<&str> {
        if self.sha1.is_none() {
            self.sha1 = ferrite_net::download::file_sha1(path).ok();
        }
        self.sha1.as_deref()
    }

    /// Whether this is the file `blocked` stands for, going by its size
    /// and SHA-1, or by its size when no SHA-1 was published.
    fn is(&mut self, blocked: &BlockedFile, path: &Path) -> bool {
        blocked.size.is_none_or(|s| s == self.len)
            && match &blocked.sha1 {
                Some(want) => self
                    .sha1(path)
                    .is_some_and(|have| have.eq_ignore_ascii_case(want)),
                None => true,
            }
    }
}

impl Downloads {
    /// Read the names and sizes of the files in `dirs` (the top level of
    /// each) again. Returns the folders that cannot be read.
    pub fn look(&mut self, dirs: &[PathBuf]) -> Vec<(PathBuf, io::Error)> {
        let mut before = std::mem::take(&mut self.files);
        let mut unreadable = Vec::new();
        for dir in dirs {
            let entries = match fs::read_dir(dir) {
                Ok(e) => e,
                Err(e) => {
                    unreadable.push((dir.clone(), e));
                    continue;
                }
            };
            for entry in entries.flatten() {
                let Ok(meta) = entry.metadata() else { continue };
                // Firefox keeps an empty file at the name of a download
                // until it is finished.
                if meta.is_file() && meta.len() > 0 {
                    let path = entry.path();
                    let seen = Seen::new(&meta, before.remove(&path));
                    self.files.insert(path, seen);
                }
            }
        }
        unreadable
    }

    /// Put the missing files of the packs in `game_dir` in place from the
    /// files of the last [`Downloads::look`]. A file is taken when its
    /// SHA-1 matches the one the source published; when the source
    /// published none, its name and size must match. It is copied (the
    /// original stays), and the pack record is updated. A mod of a pack that
    /// is switched off is put in place switched off.
    pub fn fill(&mut self, game_dir: &Path, filling: Filling) -> Result<FillReport, ImportError> {
        let mut report = FillReport::default();
        let mut records = PackRecords::read(game_dir)?;
        let before = records.clone();
        for record in records.iter_mut() {
            self.fill_one(record, game_dir, filling, &mut report);
        }
        records.write(game_dir, &before)?;
        Ok(report)
    }

    fn fill_one(
        &mut self,
        record: &mut PackRecord,
        game_dir: &Path,
        filling: Filling,
        report: &mut FillReport,
    ) {
        let mut missing = Vec::new();
        for blocked in std::mem::take(&mut record.blocked) {
            let dest = destination(&blocked.path, game_dir, record.off.is_some());
            let there = fs::symlink_metadata(&dest).is_ok();
            if there && self.is_in_place(&blocked, &dest) {
                record.files.push(blocked.path.clone());
                report.already_there.push(blocked.path);
                continue;
            }
            let mut mismatched = Vec::new();
            let Some(src) = self.find(&blocked, filling, &mut mismatched) else {
                report.mismatched.append(&mut mismatched);
                missing.push(blocked);
                continue;
            };
            if there && filling == Filling::ByItself {
                report.occupied.push((blocked.path.clone(), src));
                missing.push(blocked);
                continue;
            }
            match place(&src, &dest, &blocked) {
                Ok(true) => {
                    record.files.push(blocked.path.clone());
                    report.placed.push((blocked.path, src));
                }
                // It changed in between, so it is not finished.
                Ok(false) => missing.push(blocked),
                Err(e) => {
                    report.failed.push((blocked.path.clone(), e.to_string()));
                    missing.push(blocked);
                }
            }
        }
        report.missing.extend(missing.iter().cloned());
        record.blocked = missing;
    }

    fn is_in_place(&mut self, blocked: &BlockedFile, dest: &Path) -> bool {
        // By its name alone it could be any file.
        if blocked.sha1.is_none() && blocked.size.is_none() {
            return false;
        }
        let before = self.in_place.remove(dest);
        let Some(meta) = fs::metadata(dest).ok().filter(|m| m.is_file()) else {
            return false;
        };
        let mut seen = Seen::new(&meta, before);
        let same = seen.is(blocked, dest);
        if !same {
            self.in_place.insert(dest.to_owned(), seen);
        }
        same
    }

    fn find(
        &mut self,
        blocked: &BlockedFile,
        filling: Filling,
        mismatched: &mut Vec<(PackPath, PathBuf)>,
    ) -> Option<PathBuf> {
        for (path, seen) in &mut self.files {
            let same_name = path
                .file_name()
                .is_some_and(|n| n.eq_ignore_ascii_case(blocked.file_name()));
            let finished = filling == Filling::Asked || seen.settled;
            // Browsers rename (`mod (1).jar`), so with a SHA-1 the name
            // only matters when there is no size to go by.
            let candidate = match (&blocked.sha1, blocked.size) {
                (Some(_), Some(_)) => true,
                (Some(_), None) => same_name,
                (None, Some(_)) => same_name && finished,
                (None, None) => same_name && filling == Filling::Asked,
            };
            if candidate && seen.is(blocked, path) {
                return Some(path.clone());
            }
            let is_other = blocked.sha1.is_some() || blocked.size.is_some_and(|s| s != seen.len);
            if same_name && finished && is_other {
                mismatched.push((blocked.path.clone(), path.clone()));
            }
        }
        None
    }
}

/// Where the file belongs. A mod that is off, or whose pack is, has the
/// name of one that is off.
fn destination(path: &PackPath, game_dir: &Path, pack_off: bool) -> PathBuf {
    if !path.is_in("mods") || !path.key().ends_with(".jar") {
        return path.under(game_dir);
    }
    let dir = game_dir.join(path.dir());
    let off = match place_of(&dir, path.file_name()) {
        Place::On => false,
        Place::Off => true,
        Place::Missing => pack_off,
    };
    dir.join(disk_name(path.file_name(), off))
}

/// Copy `src` to `dest` by way of a file beside it. `false` when the copy
/// is not the file it should be.
fn place(src: &Path, dest: &Path, blocked: &BlockedFile) -> Result<bool, ImportError> {
    if let Some(parent) = dest.parent() {
        fs::create_dir_all(parent).map_err(io_err(parent))?;
    }
    let tmp = archive::part_path(dest);
    let result = (|| {
        fs::copy(src, &tmp).map_err(io_err(src))?;
        let meta = fs::metadata(&tmp).map_err(io_err(&tmp))?;
        if !Seen::new(&meta, None).is(blocked, &tmp) {
            return Ok(false);
        }
        archive::replace(&tmp, dest)?;
        Ok(true)
    })();
    if !matches!(result, Ok(true)) {
        let _ = fs::remove_file(&tmp);
    }
    result
}

/// Put the pack's blocked files in place from files the user downloaded
/// into one of `dirs`, as [`Downloads::fill`] with [`Filling::Asked`].
pub fn fill_blocked(game_dir: &Path, dirs: &[PathBuf]) -> Result<FillReport, ImportError> {
    let mut downloads = Downloads::default();
    if let Some((dir, error)) = downloads.look(dirs).into_iter().next() {
        return Err(io_err(&dir)(error));
    }
    downloads.fill(game_dir, Filling::Asked)
}

#[cfg(test)]
mod tests;
