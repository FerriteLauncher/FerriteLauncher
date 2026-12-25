//! The modpacks of Pandora Launcher.
//!
//! It keeps a modpack as one file in the folder of mods, and puts what the
//! pack names and holds into the game directory at each start. No loader
//! knows such a file, so here a pack is taken apart: its mods become files
//! of their own, and Ferrite's record of modpacks says that they belong
//! together ([`ferrite_modpack::installed`]).

use std::collections::{BTreeSet, HashSet};
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use ferrite_migrate::copy::{CopyError, Staging};
use ferrite_migrate::launchers::pandora::{Store, Switched};
use ferrite_migrate::launchers::{Instance, Kind};
use ferrite_migrate::survey::{Entry, LeftOut, Part, Reason, Survey};
use ferrite_modpack::import::{Limits, Pack, PackArchive};
use ferrite_modpack::installed::PackRecords;
use ferrite_modpack::{PackOff, PackPath, PackRecord, Runs, SharedMod, Side, WrittenFile};
use ferrite_mods::scan::read_jar;
use ferrite_mods::switch::off_name;
use ferrite_net::download::{CancelToken, file_sha1};
use ferrite_packs::check_contents;
use ferrite_packs::model::PackKind;
use ferrite_profile::store::now_unix;
use ferrite_profile::{ModLoader, shared_mod_key};

use crate::LauncherError;
use crate::modpack::ModpackError;

const OFF: &str = ".disabled";

/// A modpack of an instance, and what becomes of it.
#[derive(Debug, Clone, PartialEq)]
pub struct TakenApart {
    file: PathBuf,
    /// The pack is switched off as a whole.
    is_off: bool,
    switched: Switched,
    /// What it names and is there. The mods among it are copied with those
    /// of the instance.
    files: Vec<Named>,
    /// How many of the files it names were never downloaded.
    pub missing: usize,
    /// The space that the files take which are in the pack itself.
    pub bytes: u64,
    record: PackRecord,
}

#[derive(Debug, Clone, PartialEq)]
struct Named {
    path: PackPath,
    /// What Pandora notes it by when it is switched off.
    noted: String,
    off_at_first: bool,
}

impl TakenApart {
    /// Its name and version.
    pub fn title(&self) -> String {
        self.record.title()
    }
}

/// `path` without a `.disabled` at its end, and whether it had one.
fn on_path(path: &str) -> (&str, bool) {
    match path.strip_suffix(OFF) {
        Some(on) => (on, true),
        None => (path, false),
    }
}

fn part_of(path: &PackPath) -> Part {
    Part::of(path.key().split('/').next().unwrap_or_default())
}

fn is_mod(path: &PackPath) -> bool {
    path.key().starts_with("mods/") && path.key().ends_with(".jar")
}

/// The modpacks among the mods in `survey`. In their place come the files
/// they name.
pub fn take_apart(instance: &Instance, survey: &mut Survey) -> Vec<TakenApart> {
    if instance.kind != Kind::Pandora {
        return Vec::new();
    }
    let is_pack = |e: &Entry| {
        let name = e.to.to_string_lossy().to_lowercase();
        let (name, _) = on_path(&name);
        let ends = name.ends_with(".mrpack") || name.ends_with(".zip");
        !e.is_dir && e.part == Part::Mods && ends && e.to.parent() == Some(Path::new("mods"))
    };
    let files: Vec<Entry> = survey
        .entries
        .iter()
        .filter(|e| is_pack(e))
        .cloned()
        .collect();
    if files.is_empty() {
        return Vec::new();
    }
    let store = Store::of(instance);
    let mut out = Vec::new();
    for file in files {
        let pack = match open(&file.from) {
            // Some other zip, which Pandora does not touch either.
            Err(ModpackError::NotAPack { .. }) => continue,
            other => other,
        };
        survey.entries.retain(|e| e.to != file.to);
        match pack {
            Ok((archive, bytes)) => out.push(names(&file, &archive, bytes, &store, survey)),
            Err(e) => survey.left_out.push(LeftOut {
                path: file.to,
                part: Part::Mods,
                reason: Reason::Unreadable(e.to_string()),
            }),
        }
    }
    out
}

/// The pack, and the size of the files in it that go into the game
/// directory. Their paths are safe.
fn open(file: &Path) -> Result<(PackArchive, u64), ModpackError> {
    let mut archive = PackArchive::open(file)?;
    let dirs = archive.pack().override_dirs(Runs::Client);
    let files = archive.overrides(&dirs, &Limits::default())?;
    Ok((archive, files.iter().map(|f| f.size).sum()))
}

/// Put what `archive` names into `survey`.
fn names(
    file: &Entry,
    archive: &PackArchive,
    bytes: u64,
    store: &Store,
    survey: &mut Survey,
) -> TakenApart {
    let info = archive.info();
    let file_name = file.to.file_name().unwrap_or_default().to_string_lossy();
    let mods = file.from.parent().unwrap_or(Path::new(""));
    let mut out = TakenApart {
        file: file.from.clone(),
        is_off: on_path(&file_name).1,
        switched: Switched::read(mods, &info.name, &file_name),
        files: Vec::new(),
        missing: 0,
        bytes,
        record: PackRecord::new(info, None),
    };
    // Where each file is, unless it was not downloaded.
    let mut found: Vec<(Named, Option<PathBuf>)> = Vec::new();
    let mut lost: Vec<(String, Reason)> = Vec::new();
    match archive.pack() {
        Pack::Modrinth(pack) => {
            for f in pack.files.iter().filter(|f| f.side != Side::Unsupported) {
                let (path, off_at_first) = on_path(f.path.as_str());
                let Ok(path) = PackPath::parse(path) else {
                    continue;
                };
                let sha1 = f.sha1.as_deref().unwrap_or_default();
                let from = store.file(sha1, path.file_name());
                let noted = path.to_string();
                found.push((
                    Named {
                        path,
                        noted,
                        off_at_first,
                    },
                    from,
                ));
            }
        }
        Pack::CurseForge(pack) => {
            for f in &pack.files {
                let Some(known) = store.by_number(f.file_id) else {
                    lost.push((
                        format!("CurseForge file {}", f.file_id),
                        Reason::NotDownloaded,
                    ));
                    continue;
                };
                let (name, off_at_first) = on_path(&known.name);
                let from = store.file(&known.sha1, name);
                // The pack does not say what kind of file it is.
                let folder = match (&from, name.to_lowercase().ends_with(".zip")) {
                    (_, false) | (None, _) => Some("mods"),
                    (Some(from), true) => PackKind::ALL
                        .into_iter()
                        .find(|k| check_contents(from, *k).is_none())
                        .map(PackKind::folder),
                };
                let path = folder.and_then(|f| PackPath::parse(&format!("{f}/{name}")).ok());
                let Some(path) = path else {
                    let why = "it is not known what kind of file it is".to_owned();
                    lost.push((known.name.clone(), Reason::Unreadable(why)));
                    continue;
                };
                let noted = name.to_owned();
                found.push((
                    Named {
                        path,
                        noted,
                        off_at_first,
                    },
                    from,
                ));
            }
        }
    }
    for (named, from) in found {
        match from {
            Some(from) => add(named, from, &mut out, survey),
            None => lost.push((named.path.to_string(), Reason::NotDownloaded)),
        }
    }
    let not_there = |r: &Reason| matches!(r, Reason::NotDownloaded);
    out.missing = lost.iter().filter(|(_, r)| not_there(r)).count();
    let part = Part::Mods;
    survey
        .left_out
        .extend(lost.into_iter().map(|(name, reason)| LeftOut {
            path: name.into(),
            part,
            reason,
        }));
    out
}

/// Put the file `from` into `survey` in the place that `named` has.
fn add(named: Named, from: PathBuf, pack: &mut TakenApart, survey: &mut Survey) {
    let to = PathBuf::from(named.path.as_str());
    let part = part_of(&named.path);
    let key = named.path.key();
    let place_of = |e: &Entry| e.to.to_string_lossy().replace('\\', "/").to_lowercase();
    if is_mod(&named.path) {
        let twice = LeftOut {
            path: to.clone(),
            part,
            reason: Reason::Twice,
        };
        if survey.entries.iter().any(|e| place_of(e) == key) {
            pack.record.shared.push(shared(&named.path));
            survey.left_out.push(twice);
            return;
        }
        // One of its own that is off does not keep the pack's from being on.
        let off = off_name(&key);
        let before = survey.entries.len();
        survey.entries.retain(|e| place_of(e) != off);
        if survey.entries.len() < before {
            survey.left_out.push(twice);
        }
    } else if survey.entries.iter().any(|e| place_of(e) == key) {
        // Pandora put it there, and perhaps somebody changed it.
        pack.files.push(named);
        return;
    } else if !pack
        .switched
        .is_on(named.off_at_first, &[], &[], &named.noted)
    {
        return;
    }
    let Ok(meta) = fs::metadata(&from) else {
        pack.missing += 1;
        return;
    };
    let dir = to.parent().filter(|d| !d.as_os_str().is_empty());
    if let Some(dir) = dir.filter(|d| survey.entries.iter().all(|e| e.to != **d)) {
        survey.entries.push(Entry {
            part,
            from: from.parent().unwrap_or(&from).to_owned(),
            to: dir.to_owned(),
            is_dir: true,
            size: 0,
            modified: None,
        });
    }
    survey.entries.push(Entry {
        part,
        from,
        to,
        is_dir: false,
        size: meta.len(),
        modified: meta.modified().ok(),
    });
    pack.files.push(named);
}

/// Once the files are in the game directory of `staging`: add those that are
/// in the packs themselves, switch off what was off, and note which mods
/// belong to which pack.
pub fn put_together(
    packs: &[TakenApart],
    parts: &BTreeSet<Part>,
    loader: Option<ModLoader>,
    staging: &Staging,
    cancel: &CancelToken,
) -> Result<(), LauncherError> {
    let game_dir = staging.game_dir();
    let mut records = PackRecords::default();
    for pack in packs {
        let record = finish(pack, parts, loader, staging, cancel).map_err(|e| match e {
            ModpackError::Cancelled => super::MigrateError::Copy(CopyError::Cancelled).into(),
            e => LauncherError::from(e),
        })?;
        records.added.push(record);
    }
    // Without its mods there is no pack.
    if parts.contains(&Part::Mods) {
        records.write(&game_dir, &PackRecords::default())?;
    }
    Ok(())
}

fn finish(
    pack: &TakenApart,
    parts: &BTreeSet<Part>,
    loader: Option<ModLoader>,
    staging: &Staging,
    cancel: &CancelToken,
) -> Result<PackRecord, ModpackError> {
    let game_dir = staging.game_dir();
    let failed = |path: &Path, error: io::Error| ModpackError::Io {
        path: path.to_owned(),
        error,
    };
    let is_there = |p: &PackPath| p.under(&game_dir).is_file();
    let mut files: Vec<Named> = pack.files.clone();
    files.retain(|f| is_there(&f.path));
    let mut record = pack.record.clone();
    record.imported_at = now_unix();
    record.files = files.iter().map(|f| f.path.clone()).collect();

    let unpacked = staging.scratch_dir();
    let _ = fs::remove_dir_all(&unpacked);
    let mut archive = PackArchive::open(&pack.file)?;
    let dirs = archive.pack().override_dirs(Runs::Client);
    let mut seen = HashSet::new();
    for from in
        archive.extract_overrides(&dirs, &unpacked, &Limits::default(), cancel, &|_, _| {})?
    {
        let (path, off_at_first) = on_path(from.as_str());
        let path = PackPath::parse(path)?;
        if !parts.contains(&part_of(&path)) || !seen.insert(path.key()) {
            continue;
        }
        let from = from.under(&unpacked);
        let sha1 = file_sha1(&from).map_err(|e| failed(&from, e))?;
        let to = path.under(&game_dir);
        // What is there is newer: Pandora put it there, and the game or the
        // user changed it.
        let is_off = || off_file(&to).is_file();
        let is_taken = to.exists() || (is_mod(&path) && is_off());
        if is_taken && is_mod(&path) {
            record.shared.push(shared(&path));
            continue;
        }
        if !is_taken {
            let dir = to.parent().unwrap_or(&game_dir);
            fs::create_dir_all(dir).map_err(|e| failed(dir, e))?;
            fs::rename(&from, &to).map_err(|e| failed(&to, e))?;
            files.push(Named {
                noted: path.to_string(),
                path: path.clone(),
                off_at_first,
            });
        }
        record.written.push(WrittenFile { path, sha1 });
    }
    let _ = fs::remove_dir_all(&unpacked);

    let mut alone = Vec::new();
    for f in files.iter().filter(|f| is_mod(&f.path)) {
        let path = f.path.under(&game_dir);
        let jar = loader.and_then(|l| read_jar(&path, l).ok());
        let mods = || jar.iter().flat_map(|j| &j.mods);
        let ids: Vec<&str> = mods().map(|m| m.id.as_str()).collect();
        let names: Vec<&str> = mods().filter_map(|m| m.name.as_deref()).collect();
        let is_on = pack.switched.is_on(f.off_at_first, &ids, &names, &f.noted);
        if !is_on {
            alone.push(shared_mod_key(None, f.path.file_name()));
        }
        if pack.is_off || !is_on {
            let off = off_file(&path);
            fs::rename(&path, &off).map_err(|e| failed(&off, e))?;
        }
    }
    record.off = pack.is_off.then_some(PackOff { alone });
    Ok(record)
}

/// A mod of a pack that is there anyway: the user's own, or that of a pack
/// before it.
fn shared(jar: &PackPath) -> SharedMod {
    SharedMod {
        key: shared_mod_key(None, jar.file_name()),
        title: jar.file_name().to_owned(),
    }
}

fn off_file(jar: &Path) -> PathBuf {
    let name = jar.file_name().unwrap_or_default().to_string_lossy();
    jar.with_file_name(off_name(&name))
}

#[cfg(test)]
mod tests;
