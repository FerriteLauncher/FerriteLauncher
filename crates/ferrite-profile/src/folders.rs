//! Finds game directories again after their folder got another name.
//!
//! `<root>/profiles/_folders.json` keeps, for every profile, where its
//! folder was the last time and a [`Mark`] that the file system gives a
//! folder: its inode, or file index on Windows, and when it was created.
//! A new name leaves the mark as it is, while a copy gets a mark of its
//! own, so a renamed folder can be told from a copied one, and nothing has
//! to be written into game directories, which a sandboxed game may change.
//!
//! Only folders beside the old place are looked at. A folder is taken
//! without asking when its mark says it is the one; everything else is a
//! [`FolderProblem`] for the user to settle. Nothing here changes or
//! deletes a game directory.

use std::collections::BTreeMap;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard};
use std::time::UNIX_EPOCH;

use ferrite_paths::Layout;
use serde::{Deserialize, Serialize};

use crate::folder::{Folder, FolderCandidate, FolderProblem, FolderProblemKind};
use crate::{GameDir, Profile};

/// What the file system knows a folder by, whatever its name is.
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
    _turn: MutexGuard<'static, ()>,
}

/// What is at a path.
enum Here {
    Nothing,
    Folder(Option<Mark>),
    /// It could not be looked at.
    Unknown,
}

fn look(path: &Path) -> Here {
    match fs::metadata(path) {
        Ok(m) if m.is_dir() => Here::Folder(Mark::of(path, &m)),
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
    /// It is there, with this mark, or (without one) will be made there.
    At(PathBuf, Option<Mark>),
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
    }

    /// Find the folder of `profile`, and remember it when it is certain.
    pub(crate) fn find(&mut self, profile: &Profile) -> Folder {
        let id = &profile.id;
        let found = match &profile.game_dir {
            GameDir::Shared => return Folder::default(),
            GameDir::Instance => {
                let found = self.find_own(profile);
                if let Found::At(path, mark) = &found {
                    if let Some(name) = path.file_name().and_then(|n| n.to_str()) {
                        let own = Own {
                            name: name.to_owned(),
                            mark: *mark,
                        };
                        // A folder that was never made has nothing to tell.
                        if mark.is_some() || own.name != *id {
                            self.seen.own.insert(id.clone(), own);
                        }
                    }
                }
                found
            }
            GameDir::Custom { path: set } => {
                let found = self.find_chosen(profile, set);
                if let Found::At(at, Some(mark)) = &found {
                    self.seen.chosen.insert(
                        id.clone(),
                        Chosen {
                            set: set.clone(),
                            at: at.clone(),
                            mark: Some(*mark),
                        },
                    );
                }
                found
            }
        };
        let usual = profile.game_dir.resolve(self.layout, id);
        match found {
            Found::At(path, _) => Folder {
                moved_to: (path != usual).then_some(path),
                problem: None,
            },
            Found::Problem(problem) => Folder {
                moved_to: (problem.expected != usual).then(|| problem.expected.clone()),
                problem: Some(Box::new(problem)),
            },
        }
    }

    fn find_own(&self, profile: &Profile) -> Found {
        let instances = self.layout.instances_dir();
        let (name, mark) = match self.seen.own.get(&profile.id) {
            Some(own) => (own.name.clone(), own.mark),
            None => (profile.id.clone(), None),
        };
        let expected = instances.join(name);
        let theirs = |m: &Mark| self.is_of_another(&profile.id, m);
        match search(&expected, mark.as_ref(), &theirs) {
            Search::At(mark) => Found::At(expected, mark),
            Search::Renamed(path, mark) => Found::At(path, Some(mark)),
            Search::Unsure(paths) => {
                unsure(expected.clone(), paths.iter().map(|p| (p, *p != expected)))
            }
            Search::Gone => {
                let others = self.unclaimed(&profile.id);
                Found::Problem(FolderProblem {
                    kind: FolderProblemKind::Missing,
                    candidates: others.iter().map(|p| candidate(p, false)).collect(),
                    expected,
                })
            }
            // No folder was ever seen. Profiles get theirs when they are
            // made; this one is from before folders were remembered, or
            // was written by hand. When it had a folder, or one could be
            // it, starting an empty one would hide that.
            Search::NeverSeen => {
                let others = self.unclaimed(&profile.id);
                if profile.last_played.is_some() || !others.is_empty() {
                    return Found::Problem(FolderProblem {
                        kind: FolderProblemKind::Missing,
                        candidates: others.iter().map(|p| candidate(p, false)).collect(),
                        expected,
                    });
                }
                Found::At(self.free(&expected), None)
            }
        }
    }

    fn find_chosen(&self, profile: &Profile, set: &Path) -> Found {
        let seen = self
            .seen
            .chosen
            .get(&profile.id)
            .filter(|c| c.set == *set)
            .cloned();
        let expected = seen.as_ref().map_or(set, |c| &c.at).to_path_buf();
        let mark = seen.and_then(|c| c.mark);
        // Several profiles may use one chosen folder, so only the mark of
        // another folder says that this one belongs to somebody else.
        let theirs = |m: &Mark| {
            !mark.is_some_and(|mine| mine.same(m))
                && self
                    .seen
                    .chosen
                    .iter()
                    .any(|(id, c)| *id != profile.id && c.mark.is_some_and(|x| x.same(m)))
        };
        // Without a mark of its own there is nothing to compare with.
        let nobody = |_: &Mark| false;
        let theirs: &dyn Fn(&Mark) -> bool = if mark.is_some() { &theirs } else { &nobody };
        match search(&expected, mark.as_ref(), theirs) {
            Search::At(mark) => Found::At(expected, mark),
            Search::Renamed(path, mark) => Found::At(path, Some(mark)),
            Search::Unsure(paths) => {
                unsure(expected.clone(), paths.iter().map(|p| (p, *p != expected)))
            }
            Search::NeverSeen if profile.last_played.is_none() => Found::At(expected, None),
            Search::Gone | Search::NeverSeen => Found::Problem(FolderProblem {
                kind: FolderProblemKind::Missing,
                expected,
                candidates: Vec::new(),
            }),
        }
    }

    /// Whether the folder with `mark` is the own one of another profile
    /// than `id`.
    fn is_of_another(&self, id: &str, mark: &Mark) -> bool {
        self.seen
            .own
            .iter()
            .any(|(other, own)| other != id && own.mark.is_some_and(|m| m.same(mark)))
    }

    /// Folders in `instances` that hold something and that no profile
    /// other than `id` uses.
    fn unclaimed(&self, id: &str) -> Vec<PathBuf> {
        let others: Vec<PathBuf> = crate::store::profile_ids(self.layout)
            .into_iter()
            .filter(|other| other != id)
            .map(|other| match self.seen.own.get(&other) {
                Some(own) => self.layout.instances_dir().join(&own.name),
                None => self.layout.instance_dir(&other),
            })
            .chain(self.seen.chosen.values().map(|c| c.at.clone()))
            .collect();
        children(&self.layout.instances_dir())
            .into_iter()
            .filter(|(path, mark)| {
                !others.contains(path)
                    && !mark.is_some_and(|m| self.is_of_another(id, &m))
                    && !is_empty(path)
            })
            .map(|(path, _)| path)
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
        let usual = self.layout.instance_dir(id);
        if let Here::Folder(mark) = look(&usual) {
            if !mark.is_some_and(|m| self.is_of_another(id, &m)) {
                return Ok(());
            }
        }
        self.make_empty(id).map(|_| ())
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
        let instances = self.layout.instances_dir();
        children(&instances).iter().any(|(p, mark)| {
            p == path && !mark.is_some_and(|m| self.is_of_another(id, &m)) && {
                // The place of a profile whose folder was not looked at yet.
                !crate::store::profile_ids(self.layout).iter().any(|other| {
                    other != id
                        && !self.seen.own.contains_key(other)
                        && self.layout.instance_dir(other) == *path
                })
            }
        })
    }

    /// The folder `path` in `instances` is the own one of `id` from now
    /// on.
    pub(crate) fn take_own(&mut self, id: &str, path: &Path) {
        let name = crate::folder::folder_name(path);
        let mark = match look(path) {
            Here::Folder(mark) => mark,
            _ => None,
        };
        self.seen.own.insert(id.to_owned(), Own { name, mark });
    }

    /// Take the folder a profile chose as it is, whatever was there
    /// before.
    pub(crate) fn forget_chosen(&mut self, id: &str) {
        self.seen.chosen.remove(id);
    }

    /// The profile `id` is gone.
    pub(crate) fn forget(&mut self, id: &str) {
        self.seen.own.remove(id);
        self.seen.chosen.remove(id);
    }
}

/// What looking for a folder came to.
enum Search {
    /// It is where it was, or another one was put in its place and it is
    /// nowhere beside it.
    At(Option<Mark>),
    /// It has another name now.
    Renamed(PathBuf, Mark),
    /// It is one of these.
    Unsure(Vec<PathBuf>),
    /// It was there once.
    Gone,
    /// No folder with this name was seen yet, and none is there.
    NeverSeen,
}

/// Look for the folder with `mark` at `expected`, then beside it.
/// `theirs` tells the folders known to be somebody else's.
fn search(expected: &Path, mark: Option<&Mark>, theirs: &dyn Fn(&Mark) -> bool) -> Search {
    let here = match look(expected) {
        Here::Unknown => return Search::At(mark.copied()),
        Here::Nothing => None,
        Here::Folder(None) => return Search::At(None),
        Here::Folder(Some(m)) => Some(m),
    };
    let Some(mark) = mark else {
        return match here {
            Some(m) if !theirs(&m) => Search::At(Some(m)),
            _ => Search::NeverSeen,
        };
    };
    if here.is_some_and(|h| h.same(mark)) {
        return Search::At(here);
    }
    let renamed: Vec<(PathBuf, Mark)> = expected
        .parent()
        .map(children)
        .unwrap_or_default()
        .into_iter()
        .filter_map(|(path, m)| m.filter(|m| m.same(mark)).map(|m| (path, m)))
        .collect();
    let in_its_place = here.filter(|h| !theirs(h));
    match (in_its_place, renamed.as_slice()) {
        (Some(h), []) => Search::At(Some(h)),
        (None, []) => Search::Gone,
        (None, [(path, m)]) => Search::Renamed(path.clone(), *m),
        (Some(_), [(path, m)]) if is_empty(expected) => Search::Renamed(path.clone(), *m),
        (at, several) => Search::Unsure(
            several
                .iter()
                .map(|(path, _)| path.clone())
                .chain(at.map(|_| expected.to_path_buf()))
                .collect(),
        ),
    }
}

/// The folders in `dir` with their marks, by name. A link to a folder
/// counts as that folder.
fn children(dir: &Path) -> Vec<(PathBuf, Option<Mark>)> {
    let mut found: Vec<_> = fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|e| match look(&e.path()) {
            Here::Folder(mark) => Some((e.path(), mark)),
            _ => None,
        })
        .collect();
    found.sort_by(|a, b| a.0.cmp(&b.0));
    found
}

fn is_empty(dir: &Path) -> bool {
    fs::read_dir(dir).is_ok_and(|mut e| e.next().is_none())
}

fn unsure<'p>(expected: PathBuf, folders: impl Iterator<Item = (&'p PathBuf, bool)>) -> Found {
    Found::Problem(FolderProblem {
        kind: FolderProblemKind::Unsure,
        expected,
        candidates: folders
            .map(|(path, used_before)| candidate(path, used_before))
            .collect(),
    })
}

fn candidate(path: &Path, used_before: bool) -> FolderCandidate {
    let count = |dir: &str, is: &dyn Fn(&Path) -> bool| {
        fs::read_dir(path.join(dir))
            .into_iter()
            .flatten()
            .flatten()
            .filter(|e| is(&e.path()))
            .count()
    };
    FolderCandidate {
        path: path.to_path_buf(),
        used_before,
        mods: count("mods", &|p| {
            p.extension().is_some_and(|x| x.eq_ignore_ascii_case("jar"))
        }),
        worlds: count("saves", &|p| p.join("level.dat").is_file()),
    }
}

#[cfg(test)]
mod tests;
