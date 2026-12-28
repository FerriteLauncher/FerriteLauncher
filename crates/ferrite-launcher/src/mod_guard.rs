//! Mods that changed while a sandboxed game ran.
//!
//! A sandboxed game may write to its game directory, so a mod could change
//! the jars of the other mods there, or add jars of its own, to stay after
//! it was removed. Before a sandboxed game starts, the launcher notes every
//! file directly in its `mods` folder with the SHA-256 of what is in it, and
//! keeps a copy of each outside the game directory (`mod-guard/copies`, once
//! for each content, whichever profile has it). After the game has exited it
//! looks again ([`Launcher::mods_changed_by_game`]).
//! [`Launcher::put_mods_back`] then restores what the game changed or
//! removed from the copies, and moves what it added to
//! `mod-guard/taken-out/<id>/<time>`, where it can be looked at.
//!
//! On Unix a file whose size, times, inode and change time (which no program
//! can set) are those that were noted is taken to be the same and not read
//! again. Elsewhere every file is read each time.

use std::collections::{BTreeMap, BTreeSet};
use std::fs::{self, File};
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use ferrite_profile::Profile;

use crate::{Launcher, LauncherError};

/// What the `mods` folder of a profile held when its game started.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
struct Record {
    files: BTreeMap<String, Noted>,
}

/// One file of a [`Record`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct Noted {
    sha256: String,
    stamp: Stamp,
}

/// What the file system says of a file without reading it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
struct Stamp {
    len: u64,
    modified: u128,
    /// Inode and change time, on Unix only.
    unix: Option<(u64, i64, i64)>,
}

impl Stamp {
    fn of(meta: &fs::Metadata) -> Self {
        let modified = meta
            .modified()
            .ok()
            .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
            .map_or(0, |d| d.as_nanos());
        #[cfg(unix)]
        let unix = {
            use std::os::unix::fs::MetadataExt as _;
            Some((meta.ino(), meta.ctime(), meta.ctime_nsec()))
        };
        #[cfg(not(unix))]
        let unix = None;
        Stamp {
            len: meta.len(),
            modified,
            unix,
        }
    }

    /// Whether a file with this stamp is the one that had `noted`, without
    /// reading it.
    fn same_as(&self, noted: &Stamp) -> bool {
        self.unix.is_some() && self == noted
    }
}

/// How the mods of a profile differ from when its game started, by file
/// name in `mods`.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ModChanges {
    pub profile_id: String,
    /// There before and there now, with other contents.
    pub changed: Vec<String>,
    /// There now and not before.
    pub added: Vec<String>,
    /// There before and not now.
    pub removed: Vec<String>,
}

impl ModChanges {
    pub fn is_empty(&self) -> bool {
        self.changed.is_empty() && self.added.is_empty() && self.removed.is_empty()
    }

    /// All file names, changed, added and removed.
    pub fn names(&self) -> impl Iterator<Item = &str> {
        (self.changed.iter())
            .chain(&self.added)
            .chain(&self.removed)
            .map(String::as_str)
    }
}

/// What [`Launcher::put_mods_back`] did.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PutBack {
    /// Files written again from the copies.
    pub restored: Vec<String>,
    /// Files that the game had added, moved to this folder.
    pub taken_out: Option<PathBuf>,
    pub moved: Vec<String>,
    /// Files whose copy is gone, so they could not be put back.
    pub missing: Vec<String>,
}

#[derive(Debug, thiserror::Error)]
pub enum ModGuardError {
    #[error("I/O error on {path}")]
    Io {
        path: PathBuf,
        #[source]
        source: io::Error,
    },
    #[error("nothing was noted of the mods of profile {0} before its game started")]
    NoRecord(String),
}

fn io_at(path: &Path) -> impl FnOnce(io::Error) -> ModGuardError + '_ {
    move |source| ModGuardError::Io {
        path: path.to_owned(),
        source,
    }
}

/// The files directly in `dir` that a loader could load: regular files,
/// also those whose name ends in `.disabled`, and links, which the player
/// may have put there. Hidden files and folders are left out.
fn files_in(dir: &Path) -> Result<Vec<(String, fs::Metadata)>, ModGuardError> {
    let entries = match fs::read_dir(dir) {
        Ok(e) => e,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(e) => return Err(io_at(dir)(e)),
    };
    let mut out = Vec::new();
    for entry in entries {
        let entry = entry.map_err(io_at(dir))?;
        let Ok(name) = entry.file_name().into_string() else {
            continue;
        };
        if name.starts_with('.') {
            continue;
        }
        // Through a link, as the loader reads it.
        let Ok(meta) = fs::metadata(entry.path()) else {
            continue;
        };
        if meta.is_file() {
            out.push((name, meta));
        }
    }
    out.sort_by(|a, b| a.0.cmp(&b.0));
    Ok(out)
}

/// Read `file` once, write what was read to `copy` if given, and return its
/// SHA-256.
fn hash(file: &Path, mut copy: Option<&mut File>) -> io::Result<String> {
    let mut reader = File::open(file)?;
    let mut digest = Sha256::new();
    let mut buffer = vec![0u8; 1 << 16];
    loop {
        let n = reader.read(&mut buffer)?;
        if n == 0 {
            break;
        }
        digest.update(&buffer[..n]);
        if let Some(copy) = copy.as_mut() {
            copy.write_all(&buffer[..n])?;
        }
    }
    Ok(hex(&digest.finalize()))
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

fn read_record(path: &Path) -> Option<Record> {
    serde_json::from_slice(&fs::read(path).ok()?).ok()
}

fn write_atomic(path: &Path, bytes: &[u8]) -> io::Result<()> {
    if let Some(dir) = path.parent() {
        fs::create_dir_all(dir)?;
    }
    let tmp = path.with_extension("tmp");
    fs::write(&tmp, bytes)?;
    fs::rename(&tmp, path)
}

impl Launcher {
    fn mods_dir_of_game(&self) -> PathBuf {
        self.game_dir().join("mods")
    }

    /// [`Launcher::put_mods_back`] for `profile`, with this launcher
    /// configured for any profile.
    pub fn put_mods_of_profile_back(&self, profile: &Profile) -> Result<PutBack, LauncherError> {
        let mods = self.game_dir_of(profile)?.join("mods");
        Ok(self.put_back(&profile.id, &mods)?)
    }

    /// [`Launcher::mods_changed_by_game`] for `profile`, with this launcher
    /// configured for any profile.
    pub fn mods_of_profile_changed(
        &self,
        profile: &Profile,
    ) -> Result<Option<ModChanges>, LauncherError> {
        let mods = self.game_dir_of(profile)?.join("mods");
        Ok(self.changed(&profile.id, &mods)?)
    }

    /// Note what is in the `mods` folder of profile `profile_id`, whose game
    /// is about to start sandboxed, and keep a copy of each file. Call it
    /// before [`Launcher::launch`], with this launcher configured for the
    /// profile. Files that are as they were at the last note are not read
    /// again (on Unix).
    pub fn note_mods_before_game(&self, profile_id: &str) -> Result<(), ModGuardError> {
        let record_path = self.layout.mod_guard_record(profile_id);
        // An older note would be taken for this one.
        self.note_mods(&record_path).inspect_err(|_| {
            let _ = fs::remove_file(&record_path);
        })
    }

    fn note_mods(&self, record_path: &Path) -> Result<(), ModGuardError> {
        let layout = &self.layout;
        let before = read_record(record_path).unwrap_or_default();
        let copies = layout.mod_guard_copies();
        fs::create_dir_all(&copies).map_err(io_at(&copies))?;
        let dir = self.mods_dir_of_game();
        let mut record = Record::default();
        for (name, meta) in files_in(&dir)? {
            let path = dir.join(&name);
            let stamp = Stamp::of(&meta);
            let known = before
                .files
                .get(&name)
                .filter(|n| stamp.same_as(&n.stamp) && copies.join(&n.sha256).is_file());
            let sha256 = match known {
                Some(n) => n.sha256.clone(),
                None => keep_copy(&path, &copies)?,
            };
            record.files.insert(name, Noted { sha256, stamp });
        }
        let bytes = serde_json::to_vec_pretty(&record).expect("serializable");
        write_atomic(record_path, &bytes).map_err(io_at(record_path))?;
        self.drop_unused_copies();
        Ok(())
    }

    /// How the `mods` folder of profile `profile_id` differs from what was
    /// noted before its game started. `None` when nothing was noted.
    pub fn mods_changed_by_game(
        &self,
        profile_id: &str,
    ) -> Result<Option<ModChanges>, ModGuardError> {
        self.changed(profile_id, &self.mods_dir_of_game())
    }

    fn changed(&self, profile_id: &str, dir: &Path) -> Result<Option<ModChanges>, ModGuardError> {
        let Some(record) = read_record(&self.layout.mod_guard_record(profile_id)) else {
            return Ok(None);
        };
        let mut changes = ModChanges {
            profile_id: profile_id.to_owned(),
            ..ModChanges::default()
        };
        let mut seen = BTreeSet::new();
        for (name, meta) in files_in(dir)? {
            seen.insert(name.clone());
            let Some(noted) = record.files.get(&name) else {
                changes.added.push(name);
                continue;
            };
            if Stamp::of(&meta).same_as(&noted.stamp) {
                continue;
            }
            let path = dir.join(&name);
            if hash(&path, None).map_err(io_at(&path))? != noted.sha256 {
                changes.changed.push(name);
            }
        }
        changes.removed = (record.files.keys())
            .filter(|n| !seen.contains(*n))
            .cloned()
            .collect();
        Ok(Some(changes))
    }

    /// Put the `mods` folder of profile `profile_id` back as it was when its
    /// game started: files that changed or went are written again from their
    /// copies, and files that were added are moved out of it. Call it with
    /// this launcher configured for the profile, and not while its game
    /// runs.
    pub fn put_mods_back(&self, profile_id: &str) -> Result<PutBack, ModGuardError> {
        self.put_back(profile_id, &self.mods_dir_of_game())
    }

    fn put_back(&self, profile_id: &str, dir: &Path) -> Result<PutBack, ModGuardError> {
        let layout = &self.layout;
        let record = read_record(&layout.mod_guard_record(profile_id))
            .ok_or_else(|| ModGuardError::NoRecord(profile_id.to_owned()))?;
        let changes = self.changed(profile_id, dir)?.unwrap_or_default();
        fs::create_dir_all(dir).map_err(io_at(dir))?;
        let mut done = PutBack::default();
        for name in changes.changed.iter().chain(&changes.removed) {
            let noted = &record.files[name];
            let copy = layout.mod_guard_copies().join(&noted.sha256);
            let target = dir.join(name);
            let tmp = dir.join(format!(".{name}.ferrite-put-back"));
            let restored = File::create(&tmp)
                .and_then(|mut out| hash(&copy, Some(&mut out)))
                .map_err(|e| (e.kind() == io::ErrorKind::NotFound, e));
            match restored {
                Ok(sha) if sha == noted.sha256 => {
                    // A link the player put there stays, and gets the file.
                    let into = fs::canonicalize(&target).unwrap_or(target);
                    fs::rename(&tmp, &into).map_err(io_at(&into))?;
                    done.restored.push(name.clone());
                }
                Ok(_) | Err((true, _)) => {
                    let _ = fs::remove_file(&tmp);
                    done.missing.push(name.clone());
                }
                Err((false, e)) => {
                    let _ = fs::remove_file(&tmp);
                    return Err(io_at(&copy)(e));
                }
            }
        }
        if !changes.added.is_empty() {
            let secs = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map_or(0, |d| d.as_secs());
            let out = layout
                .mod_guard_taken_out(profile_id)
                .join(secs.to_string());
            fs::create_dir_all(&out).map_err(io_at(&out))?;
            for name in &changes.added {
                let from = dir.join(name);
                fs::rename(&from, out.join(name)).map_err(io_at(&from))?;
                done.moved.push(name.clone());
            }
            done.taken_out = Some(out);
        }
        Ok(done)
    }

    /// Delete the copies that no profile's note names any more.
    fn drop_unused_copies(&self) {
        let records = self.layout.mod_guard_dir().join("profiles");
        let mut used = BTreeSet::new();
        let Ok(entries) = fs::read_dir(&records) else {
            return;
        };
        for entry in entries.flatten() {
            match read_record(&entry.path()) {
                Some(r) => used.extend(r.files.into_values().map(|n| n.sha256)),
                // What is not understood may name any of them.
                None => return,
            }
        }
        let copies = self.layout.mod_guard_copies();
        for entry in fs::read_dir(&copies).into_iter().flatten().flatten() {
            let name = entry.file_name().to_string_lossy().into_owned();
            if !used.contains(&name) {
                let _ = fs::remove_file(entry.path());
            }
        }
    }
}

/// Copy `file` into `copies` under its SHA-256, unless a copy is there, and
/// return the SHA-256. The copy is made from the same reading as the hash.
fn keep_copy(file: &Path, copies: &Path) -> Result<String, ModGuardError> {
    let tmp = copies.join(format!(".new-{}", std::process::id()));
    let made = File::create(&tmp).and_then(|mut out| {
        let sha = hash(file, Some(&mut out))?;
        out.sync_all()?;
        Ok(sha)
    });
    let sha = match made {
        Ok(sha) => sha,
        Err(e) => {
            let _ = fs::remove_file(&tmp);
            return Err(io_at(file)(e));
        }
    };
    let copy = copies.join(&sha);
    if copy.is_file() {
        let _ = fs::remove_file(&tmp);
    } else {
        fs::rename(&tmp, &copy).map_err(io_at(&copy))?;
    }
    Ok(sha)
}

impl From<ModGuardError> for LauncherError {
    fn from(e: ModGuardError) -> Self {
        LauncherError::ModGuard(e)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::LauncherConfig;

    fn launcher(dir: &Path) -> Launcher {
        let mut config = LauncherConfig::new(dir.join("root"));
        config.game_dir = Some(dir.join("game"));
        Launcher::new(config)
    }

    fn put(dir: &Path, name: &str, text: &str) {
        fs::create_dir_all(dir.join("game/mods")).unwrap();
        fs::write(dir.join("game/mods").join(name), text).unwrap();
    }

    fn read(dir: &Path, name: &str) -> Option<String> {
        fs::read_to_string(dir.join("game/mods").join(name)).ok()
    }

    #[test]
    fn what_the_game_changed_is_found_and_put_back() {
        let d = tempfile::tempdir().unwrap();
        let l = launcher(d.path());
        assert_eq!(l.mods_changed_by_game("p").unwrap(), None);
        put(d.path(), "a.jar", "mod a");
        put(d.path(), "b.jar", "mod b");
        put(d.path(), "c.jar.disabled", "mod c, off");
        put(d.path(), ".hidden", "not a mod");
        l.note_mods_before_game("p").unwrap();
        let nothing = l.mods_changed_by_game("p").unwrap().unwrap();
        assert!(nothing.is_empty(), "{nothing:?}");

        // The game writes into one, drops one and plants one.
        put(d.path(), "a.jar", "mod a with something more");
        fs::remove_file(d.path().join("game/mods/c.jar.disabled")).unwrap();
        put(d.path(), "planted.jar", "spreads");
        let changes = l.mods_changed_by_game("p").unwrap().unwrap();
        assert_eq!(changes.changed, ["a.jar"]);
        assert_eq!(changes.added, ["planted.jar"]);
        assert_eq!(changes.removed, ["c.jar.disabled"]);
        assert_eq!(changes.names().count(), 3);

        let done = l.put_mods_back("p").unwrap();
        assert_eq!(done.restored, ["a.jar", "c.jar.disabled"]);
        assert_eq!(done.moved, ["planted.jar"]);
        assert!(done.missing.is_empty());
        assert_eq!(read(d.path(), "a.jar").as_deref(), Some("mod a"));
        assert_eq!(
            read(d.path(), "c.jar.disabled").as_deref(),
            Some("mod c, off")
        );
        assert_eq!(read(d.path(), "planted.jar"), None);
        let out = done.taken_out.unwrap();
        assert_eq!(
            fs::read_to_string(out.join("planted.jar")).unwrap(),
            "spreads"
        );
        assert!(l.mods_changed_by_game("p").unwrap().unwrap().is_empty());
    }

    #[test]
    fn same_contents_written_again_are_no_change() {
        let d = tempfile::tempdir().unwrap();
        let l = launcher(d.path());
        put(d.path(), "a.jar", "mod a");
        l.note_mods_before_game("p").unwrap();
        std::thread::sleep(std::time::Duration::from_millis(20));
        fs::remove_file(d.path().join("game/mods/a.jar")).unwrap();
        put(d.path(), "a.jar", "mod a");
        assert!(l.mods_changed_by_game("p").unwrap().unwrap().is_empty());
    }

    #[cfg(unix)]
    #[test]
    fn a_change_with_the_old_times_is_found() {
        let d = tempfile::tempdir().unwrap();
        let l = launcher(d.path());
        put(d.path(), "a.jar", "mod a");
        let path = d.path().join("game/mods/a.jar");
        let modified = fs::metadata(&path).unwrap().modified().unwrap();
        l.note_mods_before_game("p").unwrap();
        std::thread::sleep(std::time::Duration::from_millis(20));
        fs::write(&path, "mod A").unwrap();
        File::options()
            .write(true)
            .open(&path)
            .unwrap()
            .set_modified(modified)
            .unwrap();
        let changes = l.mods_changed_by_game("p").unwrap().unwrap();
        assert_eq!(changes.changed, ["a.jar"]);
    }

    #[test]
    fn copies_are_kept_once_and_dropped_when_unused() {
        let d = tempfile::tempdir().unwrap();
        let l = launcher(d.path());
        put(d.path(), "a.jar", "same");
        put(d.path(), "b.jar", "same");
        l.note_mods_before_game("p").unwrap();
        l.note_mods_before_game("q").unwrap();
        let copies = || fs::read_dir(l.layout.mod_guard_copies()).unwrap().count();
        assert_eq!(copies(), 1);
        put(d.path(), "a.jar", "new");
        put(d.path(), "b.jar", "new");
        l.note_mods_before_game("p").unwrap();
        assert_eq!(copies(), 2, "q still has the old one");
        l.note_mods_before_game("q").unwrap();
        assert_eq!(copies(), 1);
    }

    #[test]
    fn a_lost_copy_is_said() {
        let d = tempfile::tempdir().unwrap();
        let l = launcher(d.path());
        put(d.path(), "a.jar", "mod a");
        l.note_mods_before_game("p").unwrap();
        fs::remove_file(d.path().join("game/mods/a.jar")).unwrap();
        fs::remove_dir_all(l.layout.mod_guard_copies()).unwrap();
        let done = l.put_mods_back("p").unwrap();
        assert_eq!(done.missing, ["a.jar"]);
        assert!(matches!(
            l.put_mods_back("other"),
            Err(ModGuardError::NoRecord(_))
        ));
    }
}
