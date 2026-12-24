//! Finds game directories again after their folder got another name.
//!
//! Every game directory of a profile holds a small file,
//! [`PROFILE_ID_FILE`], with the id of the profile and nothing else. It goes
//! wherever the folder goes, so a folder with another name is found by it.
//! A folder that several profiles chose has the id of each on a line of its
//! own. Mods can write to a game directory, so an id is a way to find a
//! folder and never a reason to change or delete one.
//!
//! A copy of a folder has the same id. `<root>/profiles/_folders.json`
//! therefore keeps where each folder was the last time and a [`Mark`] that
//! the file system gives it: its inode, or file index on Windows, and when
//! it was created. A new name leaves that as it is and a copy gets its own,
//! which tells the folder from its copies.
//!
//! Only folders beside the old place are looked at. What stays unclear is a
//! [`FolderProblem`] for the user to settle. Nothing here changes anything
//! in a game directory but that file, or deletes one.

use std::collections::BTreeMap;
use std::fs;
use std::io::{self, Read as _, Write as _};
use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard};
use std::time::UNIX_EPOCH;

use ferrite_paths::{IMPORT_DIR_PREFIX, Layout, NOTES_DIR, PROFILE_ID_FILE};
use serde::{Deserialize, Serialize};

use crate::folder::{Folder, FolderCandidate, FolderProblem, FolderProblemKind};
use crate::{GameDir, Profile};

/// The longest id file that is read: room for many profiles.
const MAX_ID_FILE: u64 = 16 * 1024;

/// What the file system knows a folder by, whatever its name is. Used only
/// to tell a folder from others with the same id.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Mark {
    /// The inode, or the file index on Windows.
    inode: u64,
    /// When it was created, in nanoseconds since 1970, where the file
    /// system keeps that.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    created: Option<u64>,
}

impl Mark {
    /// The mark of the folder `path`, or of the folder a link leads to.
    fn of(path: &Path, meta: &fs::Metadata) -> Option<Mark> {
        Some(Mark {
            inode: inode(path, meta)?,
            created: meta
                .created()
                .ok()
                .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
                .and_then(|d| u64::try_from(d.as_nanos()).ok()),
        })
    }

    /// Whether both marks are of one folder. Inodes are used again after
    /// a folder was deleted; the time of creation then tells them apart.
    fn same(&self, other: &Mark) -> bool {
        self.inode == other.inode
            && match (self.created, other.created) {
                (Some(a), Some(b)) => a == b,
                _ => true,
            }
    }
}

#[cfg(unix)]
fn inode(_path: &Path, meta: &fs::Metadata) -> Option<u64> {
    Some(std::os::unix::fs::MetadataExt::ino(meta))
}

#[cfg(windows)]
fn inode(path: &Path, _meta: &fs::Metadata) -> Option<u64> {
    use std::os::windows::fs::OpenOptionsExt as _;
    use std::os::windows::io::AsRawHandle as _;
    use windows_sys::Win32::Storage::FileSystem::{
        BY_HANDLE_FILE_INFORMATION, FILE_FLAG_BACKUP_SEMANTICS, GetFileInformationByHandle,
    };

    // No access is asked for beyond what reading attributes needs, so a
    // folder in use can be opened too. The flag is what opens folders.
    let folder = fs::OpenOptions::new()
        .access_mode(0)
        .custom_flags(FILE_FLAG_BACKUP_SEMANTICS)
        .open(path)
        .ok()?;
    let mut info = BY_HANDLE_FILE_INFORMATION::default();
    // SAFETY: the handle stays open for the call, and `info` is a
    // structure of the kind the call fills.
    let ok = unsafe { GetFileInformationByHandle(folder.as_raw_handle() as _, &mut info) };
    let index = u64::from(info.nFileIndexHigh) << 32 | u64::from(info.nFileIndexLow);
    (ok != 0 && index != 0).then_some(index)
}

#[cfg(not(any(unix, windows)))]
fn inode(_path: &Path, _meta: &fs::Metadata) -> Option<u64> {
    None
}

/// The directory of a profile's own, by its name in `instances`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct Own {
    name: String,
    /// Not known before the folder was seen for the first time.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    mark: Option<Mark>,
}

/// A directory the user chose.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct Chosen {
    /// The path in the profile's settings. For another one, this says
    /// nothing.
    set: PathBuf,
    /// Where the folder is now.
    at: PathBuf,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    mark: Option<Mark>,
}

/// What `_folders.json` holds, by profile id.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
struct Seen {
    #[serde(default)]
    own: BTreeMap<String, Own>,
    #[serde(default)]
    chosen: BTreeMap<String, Chosen>,
}

/// The remembered folders of all profiles, held by one thread at a time.
/// Two programs that write them at the same time keep the last write;
/// what is lost is seen again, or asked for, at the next read.
pub(crate) struct Folders<'a> {
    layout: &'a Layout,
    seen: Seen,
    before: Seen,
    /// Whether what is on disk may be replaced.
    writable: bool,
    /// Id files to write: the folder and what the file is to hold.
    id_files: Vec<(PathBuf, Vec<String>)>,
    _turn: MutexGuard<'static, ()>,
}

/// A folder as it was found.
#[derive(Debug, Clone)]
struct Seat {
    path: PathBuf,
    mark: Option<Mark>,
    /// The ids in its file.
    ids: Vec<String>,
}

impl Seat {
    fn has(&self, id: &str) -> bool {
        self.ids.iter().any(|i| i == id)
    }

    /// Whether it is the folder with `mark`.
    fn is(&self, mark: Option<&Mark>) -> bool {
        matches!((&self.mark, mark), (Some(a), Some(b)) if a.same(b))
    }
}

/// Whether the folder `dir` has a folder for Ferrite's notes. A link in its
/// place could lead anywhere and counts as none.
fn has_notes(dir: &Path) -> bool {
    fs::symlink_metadata(dir.join(NOTES_DIR)).is_ok_and(|m| m.is_dir())
}

/// The ids in the id file of the folder `dir`. A link in its place, or
/// anything that is not a small text file, counts as none.
fn read_ids(dir: &Path) -> Vec<String> {
    let path = dir.join(PROFILE_ID_FILE);
    let is_file = has_notes(dir) && fs::symlink_metadata(&path).is_ok_and(|m| m.is_file());
    let mut text = String::new();
    if !is_file
        || fs::File::open(&path)
            .and_then(|f| f.take(MAX_ID_FILE).read_to_string(&mut text))
            .is_err()
    {
        return Vec::new();
    }
    text.lines()
        .map(str::trim)
        .filter(|l| crate::is_valid_profile_id(l))
        .map(str::to_owned)
        .collect()
}

/// Write the id file of the folder `dir`, or remove it when there are no
/// ids. It is replaced in one step, and a link in its place is replaced
/// rather than followed.
fn write_ids(dir: &Path, ids: &[String]) -> io::Result<()> {
    let path = dir.join(PROFILE_ID_FILE);
    if ids.is_empty() {
        if has_notes(dir) {
            fs::remove_file(path)?;
            // Fails when there are other notes.
            let _ = fs::remove_dir(dir.join(NOTES_DIR));
        }
        return Ok(());
    }
    if !has_notes(dir) {
        // Fails when something else has the name.
        fs::create_dir(dir.join(NOTES_DIR))?;
    }
    let part = path.with_extension("ferrite-part");
    // Left by a program that was stopped.
    let _ = fs::remove_file(&part);
    let mut text = ids.join("\n");
    text.push('\n');
    fs::File::create_new(&part)?.write_all(text.as_bytes())?;
    fs::rename(&part, &path)
}

/// What is at a path.
enum Here {
    Nothing,
    Folder(Seat),
    /// It could not be looked at.
    Unknown,
}

fn look(path: &Path) -> Here {
    match fs::metadata(path) {
        Ok(m) if m.is_dir() => Here::Folder(Seat {
            path: path.to_path_buf(),
            mark: Mark::of(path, &m),
            ids: read_ids(path),
        }),
        Ok(_) => Here::Nothing,
        Err(e)
            if matches!(
                e.kind(),
                io::ErrorKind::NotFound | io::ErrorKind::NotADirectory
            ) =>
        {
            Here::Nothing
        }
        Err(_) => Here::Unknown,
    }
}

/// Where a folder is, or why that is not known.
enum Found {
    There(Seat),
    /// It could not be looked at, or will be made there.
    At(PathBuf),
    Problem(FolderProblem),
}

impl<'a> Folders<'a> {
    pub(crate) fn open(layout: &'a Layout) -> Self {
        static TURN: Mutex<()> = Mutex::new(());
        let turn = TURN.lock().unwrap_or_else(|e| e.into_inner());
        let (seen, writable) = match fs::read(layout.folders_file()) {
            // A damaged file is begun again: at worst the user is asked.
            Ok(bytes) => (serde_json::from_slice(&bytes).unwrap_or_default(), true),
            Err(e) => (Seen::default(), e.kind() == io::ErrorKind::NotFound),
        };
        Self {
            layout,
            before: seen.clone(),
            seen,
            writable,
            id_files: Vec::new(),
            _turn: turn,
        }
    }

    /// Forget the profiles that are gone, so that what was theirs can be
    /// another one's.
    pub(crate) fn drop_deleted(&mut self) {
        let ids = crate::store::profile_ids(self.layout);
        self.seen.own.retain(|id, _| ids.contains(id));
        self.seen.chosen.retain(|id, _| ids.contains(id));
    }

    /// Write what was learned, if anything. A failure is no reason not to
    /// show profiles: the folders are looked for again the next time.
    pub(crate) fn save(self) {
        if self.writable && self.seen != self.before {
            let bytes = serde_json::to_vec_pretty(&self.seen).expect("serializable");
            let _ = crate::store::write_atomic(&self.layout.folders_file(), &bytes);
        }
        // Where nothing can be written, the folder is known by its place.
        for (dir, ids) in &self.id_files {
            let _ = write_ids(dir, ids);
        }
    }

    /// Find the folder of `profile`, and remember it when it is certain.
    pub(crate) fn find(&mut self, profile: &Profile) -> Folder {
        let id = &profile.id;
        let found = match &profile.game_dir {
            GameDir::Shared => return Folder::default(),
            GameDir::Instance => {
                let found = self.find_own(profile);
                match &found {
                    Found::There(seat) => self.settle_own(id, seat),
                    // A folder that was never made has nothing to tell but
                    // the name it will get.
                    Found::At(path) => {
                        let name = path.file_name().and_then(|n| n.to_str());
                        if let Some(name) = name.filter(|n| n != id) {
                            self.seen.own.entry(id.clone()).or_insert_with(|| Own {
                                name: name.to_owned(),
                                mark: None,
                            });
                        }
                    }
                    Found::Problem(_) => {}
                }
                found
            }
            GameDir::Custom { path: set } => {
                let found = self.find_chosen(profile, set);
                if let Found::There(seat) = &found {
                    self.settle_chosen(id, set, seat);
                }
                found
            }
        };
        let usual = profile.game_dir.resolve(self.layout, id);
        let moved = |path: PathBuf| (path != usual).then_some(path);
        match found {
            Found::There(Seat { path, .. }) | Found::At(path) => Folder {
                moved_to: moved(path),
                problem: None,
            },
            Found::Problem(problem) => Folder {
                moved_to: moved(problem.expected.clone()),
                problem: Some(Box::new(problem)),
            },
        }
    }

    /// `seat` is the own folder of the profile `id`: remember it, and give
    /// it the id if it does not have it.
    fn settle_own(&mut self, id: &str, seat: &Seat) {
        // A name that is no text is found by the id every time.
        if let Some(name) = seat.path.file_name().and_then(|n| n.to_str()) {
            let own = Own {
                name: name.to_owned(),
                mark: seat.mark,
            };
            self.seen.own.insert(id.to_owned(), own);
        }
        if !seat.has(id) {
            // An id of another profile came with files copied from there.
            self.id_files.push((seat.path.clone(), vec![id.to_owned()]));
        }
    }

    /// `seat` is the folder that the profile `id` chose as `set`.
    fn settle_chosen(&mut self, id: &str, set: &Path, seat: &Seat) {
        self.seen.chosen.insert(
            id.to_owned(),
            Chosen {
                set: set.to_path_buf(),
                at: seat.path.clone(),
                mark: seat.mark,
            },
        );
        if !seat.has(id) {
            // Others may have chosen it too, also since it was looked at.
            let waiting = self.id_files.iter().position(|(p, _)| *p == seat.path);
            let mut ids = match waiting {
                Some(i) => self.id_files.swap_remove(i).1,
                None => seat.ids.clone(),
            };
            ids.push(id.to_owned());
            self.id_files.push((seat.path.clone(), ids));
        }
    }

    fn find_own(&self, profile: &Profile) -> Found {
        let id = &profile.id;
        let expected = self.own_place(id);
        let mark = self.seen.own.get(id).and_then(|own| own.mark);
        let here = match look(&expected) {
            Here::Unknown => return Found::At(expected),
            Here::Nothing => None,
            Here::Folder(seat) if seat.is(mark.as_ref()) => return Found::There(seat),
            Here::Folder(seat) => Some(seat).filter(|seat| !self.is_of_another(id, seat)),
        };
        let others = |seat: &Seat| {
            // One that another profile is known to have got the id with
            // files that were copied into it.
            seat.has(id) && !self.has_mark_of_another(id, seat)
        };
        if let Some(found) = search(id, &expected, mark.as_ref(), here, others) {
            return found;
        }
        let unclaimed = self.unclaimed(id);
        // When no folder was ever seen, the profile is from before folders
        // were remembered, or was written by hand. When it had a folder,
        // or one could be it, starting an empty one would hide that.
        if mark.is_none() && profile.last_played.is_none() && unclaimed.is_empty() {
            return Found::At(self.free(&expected));
        }
        Found::Problem(FolderProblem {
            kind: FolderProblemKind::Missing,
            expected,
            candidates: unclaimed.iter().map(|s| candidate(s, None)).collect(),
        })
    }

    fn find_chosen(&self, profile: &Profile, set: &Path) -> Found {
        let id = &profile.id;
        let seen = self.seen.chosen.get(id).filter(|c| c.set == *set);
        let expected = seen.map_or(set, |c| &c.at).to_path_buf();
        let mark = seen.and_then(|c| c.mark);
        let here = match look(&expected) {
            Here::Unknown => return Found::At(expected),
            Here::Nothing => None,
            // The first time it is what the user chose, whatever is in it.
            Here::Folder(seat) if seen.is_none() || seat.is(mark.as_ref()) => {
                return Found::There(seat);
            }
            Here::Folder(seat) => Some(seat),
        };
        let others = |seat: &Seat| seat.has(id);
        if let Some(found) = search(id, &expected, mark.as_ref(), here, others) {
            return found;
        }
        if seen.is_none() && profile.last_played.is_none() {
            return Found::At(expected);
        }
        Found::Problem(FolderProblem {
            kind: FolderProblemKind::Missing,
            expected,
            candidates: Vec::new(),
        })
    }

    /// Where the own folder of the profile `id` was the last time.
    fn own_place(&self, id: &str) -> PathBuf {
        match self.seen.own.get(id) {
            Some(own) => self.layout.instances_dir().join(&own.name),
            None => self.layout.instance_dir(id),
        }
    }

    /// Whether `seat` is known as the own folder of another profile than
    /// `id`, whatever its file says.
    fn has_mark_of_another(&self, id: &str, seat: &Seat) -> bool {
        self.seen
            .own
            .iter()
            .any(|(other, own)| other != id && seat.is(own.mark.as_ref()))
    }

    /// Whether `seat` is the own folder of another profile than `id`: it is
    /// known as that, or has the other's id while the other's folder is not
    /// where it was. When it is there, `seat` is only a copy of it.
    fn is_of_another(&self, id: &str, seat: &Seat) -> bool {
        self.has_mark_of_another(id, seat)
            || seat.ids.iter().any(|other| {
                let place = self.own_place(other);
                other != id
                    && self.seen.own.contains_key(other)
                    && self.layout.profile_file(other).exists()
                    && (place == seat.path
                        || !matches!(look(&place), Here::Folder(s) if s.has(other)))
            })
    }

    /// Folders in `instances` that hold something and that no profile
    /// other than `id` uses.
    fn unclaimed(&self, id: &str) -> Vec<Seat> {
        let others: Vec<PathBuf> = crate::store::profile_ids(self.layout)
            .iter()
            .filter(|other| *other != id)
            .map(|other| self.own_place(other))
            .chain(self.seen.chosen.values().map(|c| c.at.clone()))
            .collect();
        children(&self.layout.instances_dir())
            .into_iter()
            .filter(|seat| {
                !others.contains(&seat.path)
                    && !self.is_of_another(id, seat)
                    && !is_empty(&seat.path)
            })
            .collect()
    }

    /// `path`, or the same with a number when something is there.
    fn free(&self, path: &Path) -> PathBuf {
        let name = crate::folder::folder_name(path);
        std::iter::once(path.to_path_buf())
            .chain((2u32..).map(|n| path.with_file_name(format!("{name}-{n}"))))
            .find(|p| fs::symlink_metadata(p).is_err())
            .expect("an unused suffix exists")
    }

    /// Make the own folder of a profile that never had one. It is there
    /// from the beginning so that a new name is noticed from the
    /// beginning.
    pub(crate) fn make_own(&mut self, id: &str) -> io::Result<()> {
        if self.seen.own.contains_key(id) {
            return Ok(());
        }
        match look(&self.layout.instance_dir(id)) {
            Here::Folder(seat) if !self.is_of_another(id, &seat) => Ok(()),
            _ => self.make_empty(id).map(|_| ()),
        }
    }

    /// Give the profile `id` a new, empty folder of its own.
    pub(crate) fn make_empty(&mut self, id: &str) -> io::Result<PathBuf> {
        let path = self.free(&self.layout.instance_dir(id));
        fs::create_dir_all(&path)?;
        self.take_own(id, &path);
        Ok(path)
    }

    /// Whether `path` is a folder in `instances` that the profile `id`
    /// can have as its own.
    pub(crate) fn can_take(&self, id: &str, path: &Path) -> bool {
        let others = crate::store::profile_ids(self.layout);
        children(&self.layout.instances_dir()).iter().any(|seat| {
            seat.path == path
                && !self.is_of_another(id, seat)
                // Nor the place of one whose folder was not looked at yet.
                && !others
                    .iter()
                    .any(|other| other != id && self.own_place(other) == *path)
        })
    }

    /// The folder `path` in `instances` is the own one of `id` from now
    /// on.
    pub(crate) fn take_own(&mut self, id: &str, path: &Path) {
        if let Here::Folder(seat) = look(path) {
            self.settle_own(id, &seat);
        }
    }

    /// Take the folder a profile chose as it is, whatever was there
    /// before.
    pub(crate) fn forget_chosen(&mut self, id: &str) {
        self.seen.chosen.remove(id);
    }

    /// The profile `id` is gone. A folder it chose no longer says that it
    /// belongs to it; its own one keeps the id, which is then not given to
    /// a new profile.
    pub(crate) fn forget(&mut self, id: &str) {
        self.seen.own.remove(id);
        if let Some(chosen) = self.seen.chosen.remove(id) {
            if let Here::Folder(mut seat) = look(&chosen.at) {
                if seat.has(id) {
                    seat.ids.retain(|i| i != id);
                    self.id_files.push((seat.path, seat.ids));
                }
            }
        }
    }
}

/// Look for the folder of the profile `id` when the one at `expected` is
/// not known to be it: among the folders beside it that `others` picks.
/// `here` is what stands there, if that can be it. `None` when there is no
/// folder at all.
fn search(
    id: &str,
    expected: &Path,
    mark: Option<&Mark>,
    here: Option<Seat>,
    others: impl Fn(&Seat) -> bool,
) -> Option<Found> {
    let mut others: Vec<Seat> = expected
        .parent()
        .map(children)
        .unwrap_or_default()
        .into_iter()
        .filter(|seat| seat.path != expected && others(seat))
        .collect();
    let original = others.iter().position(|seat| seat.is(mark));
    let unsure = |mut folders: Vec<Seat>| {
        // The one it used before comes first.
        folders.sort_by_key(|seat| !seat.is(mark));
        Found::Problem(FolderProblem {
            kind: FolderProblemKind::Unsure,
            expected: expected.to_path_buf(),
            candidates: folders.iter().map(|s| candidate(s, mark)).collect(),
        })
    };
    let Some(here) = here else {
        return match (others.len(), original) {
            (0, _) => None,
            (1, _) => others.pop().map(Found::There),
            (_, Some(i)) => Some(Found::There(others.swap_remove(i))),
            (_, None) => Some(unsure(others)),
        };
    };
    // With the id, the others are copies unless one is known to be the
    // original. Without it, something else may stand in its place.
    let doubtful = match here.has(id) {
        true => original.is_some(),
        false => !others.is_empty(),
    };
    Some(if !doubtful {
        Found::There(here)
    } else if is_empty(expected) && (others.len() == 1 || original.is_some()) {
        Found::There(others.swap_remove(original.unwrap_or(0)))
    } else {
        others.push(here);
        unsure(others)
    })
}

/// The folders in `dir`, by name. A link to a folder counts as that folder.
/// Those that are still being put together do not count.
fn children(dir: &Path) -> Vec<Seat> {
    let mut found: Vec<_> = fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .filter(|e| {
            let name = e.file_name();
            !name.to_string_lossy().starts_with(IMPORT_DIR_PREFIX)
        })
        .filter_map(|e| match look(&e.path()) {
            Here::Folder(seat) => Some(seat),
            _ => None,
        })
        .collect();
    found.sort_by(|a, b| a.path.cmp(&b.path));
    found
}

/// The ids that the folders in `instances` have, those of deleted profiles
/// included.
pub(crate) fn ids_in_use(layout: &Layout) -> Vec<String> {
    children(&layout.instances_dir())
        .into_iter()
        .flat_map(|seat| seat.ids)
        .collect()
}

/// Whether the folder `dir` holds nothing but Ferrite's own notes.
pub(crate) fn is_empty(dir: &Path) -> bool {
    fs::read_dir(dir).is_ok_and(|entries| {
        entries
            .into_iter()
            .all(|e| e.is_ok_and(|e| e.file_name() == NOTES_DIR))
    })
}

/// Delete the folder `dir` if it holds nothing but its id file. Other notes
/// keep it.
pub(crate) fn remove_if_empty(dir: &Path) {
    if is_empty(dir) {
        let _ = write_ids(dir, &[]);
        let _ = fs::remove_dir(dir);
    }
}

fn candidate(seat: &Seat, mark: Option<&Mark>) -> FolderCandidate {
    let count = |dir: &str, is: &dyn Fn(&Path) -> bool| {
        fs::read_dir(seat.path.join(dir))
            .into_iter()
            .flatten()
            .flatten()
            .filter(|e| is(&e.path()))
            .count()
    };
    FolderCandidate {
        path: seat.path.clone(),
        used_before: seat.is(mark),
        mods: count("mods", &|p| {
            p.extension().is_some_and(|x| x.eq_ignore_ascii_case("jar"))
        }),
        worlds: count("saves", &|p| p.join("level.dat").is_file()),
    }
}

#[cfg(test)]
mod tests;
