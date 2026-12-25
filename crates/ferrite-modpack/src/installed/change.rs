//! Changing many files of a directory with mods at once, all or none, and
//! keeping what goes, so that it can be taken back.
//!
//! What is kept lies in a folder of the launcher for the directory:
//! `last/update.json` with what changed, and beside it the files that were
//! replaced or removed, by numbers. `new` is where the next one is put
//! together. It is written before the first file changes, so that one that
//! ends halfway, with the computer switched off, can be taken back too.

use std::collections::{HashMap, HashSet};
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use ferrite_mods::model::{InstalledMod, ModManifest};
use ferrite_mods::switch::{OFF_SUFFIX, Place, jar_of_off_name, place};
use ferrite_mods::undo::UpdateRun;
use ferrite_mods::{ModManager, ModsError};
use ferrite_net::download::file_sha1;
use ferrite_packs::model::{InstalledPack, PackKind, PackManifest};
use serde::{Deserialize, Serialize};

use super::{Moving, PackRecords, remove_empty_folders, remove_file};
use crate::import::{ImportError, io_err};
use crate::{PackPath, PackRecord};

const SCHEMA: u32 = 1;
const FILE: &str = "update.json";

/// What happens to one file, by the path it really has.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Op {
    pub path: PackPath,
    /// What takes its place. `None`: it goes.
    pub new: Option<PathBuf>,
}

/// The path that a jar in the mods folder has when it is on or `off`; that
/// of any other file.
pub(super) fn disk_path(path: &PackPath, off: bool) -> Result<PackPath, ImportError> {
    if !off || !is_mod_jar(path) {
        return Ok(path.clone());
    }
    Ok(PackPath::parse(&format!("{path}{OFF_SUFFIX}"))?)
}

/// The path without what says that the mod is off, and whether it was.
fn plain_path(path: &PackPath) -> (PackPath, bool) {
    let on = path.is_in("mods").then(|| jar_of_off_name(path.as_str()));
    let on = on.flatten().and_then(|p| PackPath::parse(p).ok());
    on.map_or_else(|| (path.clone(), false), |p| (p, true))
}

pub(super) fn is_mod_jar(path: &PackPath) -> bool {
    path.is_in("mods") && path.key().ends_with(".jar")
}

/// The records of a directory that go with its files.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Notes {
    pub mods: ModManifest,
    pub packs: PackManifest,
    pub records: PackRecords,
}

impl Notes {
    pub fn read(mods: &ModManager) -> Result<Self, ImportError> {
        Ok(Self {
            mods: mods.manifest()?,
            packs: ferrite_packs::read_manifest(mods.game_dir())?,
            records: PackRecords::read(mods.game_dir())?,
        })
    }

    fn write(&self, mods: &ModManager, before: &Notes) -> Result<(), ImportError> {
        if self.mods != before.mods {
            mods.save_manifest(&self.mods)?;
        }
        if self.packs != before.packs {
            ferrite_packs::write_manifest(mods.game_dir(), &self.packs)?;
        }
        self.records.write(mods.game_dir(), &before.records)
    }
}

/// The loader version of a profile that a pack's update changes.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LoaderChange {
    pub from: Option<String>,
    pub to: Option<String>,
}

/// What an update changed about an entry of a record.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct Swap<T> {
    before: Option<T>,
    after: Option<T>,
}

impl<T: Clone + PartialEq> Swap<T> {
    /// Those that differ between two lists, with `same` saying which
    /// entries are about the same thing.
    fn between(before: &[T], after: &[T], same: impl Fn(&T, &T) -> bool) -> Vec<Self> {
        let mut out: Vec<Self> = before
            .iter()
            .map(|b| Swap {
                before: Some(b.clone()),
                after: after.iter().find(|a| same(a, b)).cloned(),
            })
            .collect();
        let new = after
            .iter()
            .filter(|a| !before.iter().any(|b| same(a, b)))
            .map(|a| Swap {
                before: None,
                after: Some(a.clone()),
            });
        out.extend(new);
        out.retain(|s| s.before != s.after);
        out
    }

    fn either(&self) -> Option<&T> {
        self.before.as_ref().or(self.after.as_ref())
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct KeptFile {
    path: PackPath,
    /// The checksum it had. `None`: it was not there.
    before: Option<String>,
    after: Option<String>,
    /// The number of what was there.
    kept: Option<usize>,
}

/// The last update of a pack, as it is kept.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(super) struct Kept {
    schema: u32,
    /// Unix seconds.
    since: u64,
    /// It was taken back; what is kept is the way forward again.
    #[serde(default)]
    undone: bool,
    files: Vec<KeptFile>,
    mods: Vec<Swap<InstalledMod>>,
    packs: Vec<Swap<InstalledPack>>,
    before: PackRecord,
    after: PackRecord,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    loader: Option<LoaderChange>,
    /// `None` while the game has not run with it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    run: Option<UpdateRun>,
}

impl Kept {
    fn read(keep: &Path) -> Result<Option<Self>, ImportError> {
        let (last, new) = (keep.join("last"), keep.join("new"));
        if new.join(FILE).is_file() {
            // It ended halfway, or just before this.
            finish(keep)?;
        }
        let path = last.join(FILE);
        let bytes = match fs::read(&path) {
            Ok(bytes) => bytes,
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
            Err(e) => return Err(io_err(&path)(e)),
        };
        let kept: Kept = serde_json::from_slice(&bytes).map_err(|e| ImportError::BadRecord {
            path: path.clone(),
            message: e.to_string(),
        })?;
        Ok((kept.schema == SCHEMA).then_some(kept))
    }
}

/// What was put together in `new` is now what is kept.
fn finish(keep: &Path) -> Result<(), ImportError> {
    let (last, new) = (keep.join("last"), keep.join("new"));
    remove_folder(&last)?;
    fs::rename(&new, &last).map_err(io_err(&last))
}

fn remove_folder(dir: &Path) -> Result<(), ImportError> {
    match fs::remove_dir_all(dir) {
        Err(e) if e.kind() != io::ErrorKind::NotFound => Err(io_err(dir)(e)),
        _ => Ok(()),
    }
}

/// Say how the game went with the packs as they are now. Once an update has
/// worked, later crashes do not count against it.
pub fn update_ran(keep: &Path, run: UpdateRun) -> Result<(), ImportError> {
    let Some(mut kept) = Kept::read(keep)? else {
        return Ok(());
    };
    if kept.undone || kept.run == Some(UpdateRun::Worked) || kept.run == Some(run) {
        return Ok(());
    }
    kept.run = Some(run);
    let path = keep.join("last").join(FILE);
    let tmp = path.with_extension("json.tmp");
    let bytes = serde_json::to_vec_pretty(&kept).expect("what is kept serializes");
    fs::write(&tmp, bytes).map_err(io_err(&tmp))?;
    fs::rename(&tmp, &path).map_err(io_err(&path))
}

/// Give `to` the contents of `from`. The jars of mods are only linked where
/// the file system can do that: nothing writes into them.
fn put(from: &Path, to: &Path, link: bool) -> Result<(), ImportError> {
    remove_file(to)?;
    let is_link = fs::symlink_metadata(from).is_ok_and(|m| m.is_symlink());
    if link && !is_link && fs::hard_link(from, to).is_ok() {
        return Ok(());
    }
    fs::copy(from, to).map(drop).map_err(io_err(to))
}

/// What a change is, for what is kept of it.
pub(super) struct About {
    pub key: String,
    pub undone: bool,
    pub since: u64,
    pub loader: Option<LoaderChange>,
}

/// Do `ops` and have the records say `after`. When something fails,
/// everything is as it was. What goes is kept in `keep`.
pub(super) fn carry_out(
    mods: &ModManager,
    ops: &[Op],
    before: &Notes,
    after: &Notes,
    about: About,
    keep: &Path,
) -> Result<(), ImportError> {
    let dir = mods.game_dir();
    let new = keep.join("new");
    remove_folder(&new)?;
    fs::create_dir_all(&new).map_err(io_err(&new))?;
    let record = |n: &Notes| {
        let found = n.records.get(&about.key).cloned();
        found.ok_or_else(|| ImportError::NoSuchPack(about.key.clone()))
    };
    let mut kept = Kept {
        schema: SCHEMA,
        since: about.since,
        undone: about.undone,
        files: Vec::new(),
        mods: Swap::between(&before.mods.mods, &after.mods.mods, |a, b| {
            a.is(b.source, &b.project_id)
        }),
        packs: Swap::between(&before.packs.packs, &after.packs.packs, |a, b| {
            a.is(b.kind, b.source, &b.project_id)
        }),
        before: record(before)?,
        after: record(after)?,
        loader: about.loader,
        run: None,
    };
    let mut moving = Moving::default();
    let result = (|| {
        for (i, op) in ops.iter().enumerate() {
            let file = op.path.under(dir);
            let there = file.is_file();
            let sha1 = |p: &Path| file_sha1(p).map_err(io_err(p));
            kept.files.push(KeptFile {
                path: op.path.clone(),
                before: there.then(|| sha1(&file)).transpose()?,
                after: op.new.as_deref().map(sha1).transpose()?,
                kept: there.then_some(i),
            });
            if there {
                put(&file, &new.join(i.to_string()), is_jar(&op.path))?;
            }
        }
        let path = new.join(FILE);
        let bytes = serde_json::to_vec_pretty(&kept).expect("what is kept serializes");
        fs::write(&path, bytes).map_err(io_err(&path))?;

        // On some file systems two of the paths can be one file.
        for op in ops {
            remove_file(&op.path.under(dir))?;
        }
        for op in ops {
            let Some(from) = &op.new else { continue };
            let file = op.path.under(dir);
            if let Some(parent) = file.parent() {
                moving.make_folder(parent)?;
            }
            put(from, &file, is_jar(&op.path))?;
        }
        after.write(mods, before)
    })();
    if let Err(e) = result {
        // As far as it came.
        if kept.files.len() == ops.len() && new.join(FILE).is_file() {
            for op in ops.iter().filter(|op| op.new.is_some()) {
                let _ = fs::remove_file(op.path.under(dir));
            }
            for (i, f) in kept.files.iter().enumerate() {
                if f.kept.is_some() {
                    let _ = put(
                        &new.join(i.to_string()),
                        &f.path.under(dir),
                        is_jar(&f.path),
                    );
                }
            }
            moving.undo();
            let _ = before.write(mods, after);
        }
        let _ = fs::remove_dir_all(&new);
        return Err(e);
    }
    for op in ops.iter().filter(|op| op.new.is_none()) {
        remove_empty_folders(&op.path, dir);
    }
    // The change is made; only the way back could be missing.
    let _ = finish(keep);
    Ok(())
}

fn is_jar(path: &PackPath) -> bool {
    is_mod_jar(&plain_path(path).0)
}

/// The last update of a pack, which can be taken back or made again.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LastUpdate {
    /// See [`PackRecord::key`].
    pub key: String,
    pub name: String,
    /// The version that is there, and the one that comes back.
    pub from: Option<String>,
    pub to: Option<String>,
    /// The update was undone, and this makes it again.
    pub again: bool,
    /// Unix seconds.
    pub since: u64,
    pub run: Option<UpdateRun>,
}

/// What taking back the last update of a pack does.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PackUndo {
    pub update: LastUpdate,
    /// Titles of the mods that were changed since, and stay as they are.
    pub mods_stay: Vec<String>,
    /// Other files that were changed since, and stay.
    pub files_stay: Vec<PackPath>,
    pub loader: Option<LoaderChange>,
    /// Resource packs and shaders whose files get another name or go.
    pub renamed: Vec<(PackKind, String, Option<String>)>,
    ops: Vec<Op>,
    after: Notes,
}

impl Kept {
    /// The record that the directory has of the pack, when it still is one
    /// from this update: in the version from after it or, when it ended
    /// halfway, from before it.
    fn record<'a>(&self, records: &'a PackRecords) -> Option<&'a PackRecord> {
        let is = |a: &PackRecord, b: &PackRecord| {
            (&a.version_id, &a.version) == (&b.version_id, &b.version)
        };
        let there = records.get(&self.after.key());
        there.filter(|r| is(r, &self.after) || is(r, &self.before))
    }

    fn update(&self) -> LastUpdate {
        LastUpdate {
            key: self.after.key(),
            name: self.before.name.clone(),
            from: self.after.version.clone(),
            to: self.before.version.clone(),
            again: self.undone,
            since: self.since,
            run: self.run,
        }
    }
}

/// The last update of a pack of the directory, if it is kept. Unlike
/// [`plan_undo`], this does not look at the files.
pub fn last_update(mods: &ModManager, keep: &Path) -> Result<Option<LastUpdate>, ImportError> {
    let Some(kept) = Kept::read(keep)? else {
        return Ok(None);
    };
    let records = PackRecords::read(mods.game_dir())?;
    Ok(kept.record(&records).map(|_| kept.update()))
}

/// What [`undo`] would do. `None` when there is nothing to take back.
pub fn plan_undo(mods: &ModManager, keep: &Path) -> Result<Option<PackUndo>, ImportError> {
    let Some(kept) = Kept::read(keep)? else {
        return Ok(None);
    };
    let now = Notes::read(mods)?;
    let Some(record) = kept.record(&now.records) else {
        return Ok(None);
    };
    let dir = mods.game_dir();
    let mods_dir = mods.mods_dir();
    let mut after = now.clone();
    let mut undo = PackUndo {
        update: kept.update(),
        mods_stay: Vec::new(),
        files_stay: Vec::new(),
        loader: kept.loader.clone().map(|l| LoaderChange {
            from: l.to,
            to: l.from,
        }),
        renamed: Vec::new(),
        ops: Vec::new(),
        after: now.clone(),
    };

    // The files that belong to an entry which was changed since.
    let mut stay: HashSet<String> = HashSet::new();
    let mut off: HashMap<String, bool> = HashMap::new();
    for swap in &kept.mods {
        let Some(m) = swap.either() else { continue };
        let there = now.mods.get(m.source, &m.project_id);
        let version = |m: Option<&InstalledMod>| m.map(|m| m.version_id.clone());
        let at = |m: &InstalledMod| format!("mods/{}", m.file_name).to_ascii_lowercase();
        if version(there) != version(swap.after.as_ref())
            && version(there) != version(swap.before.as_ref())
        {
            undo.mods_stay.push(m.title.clone());
            stay.extend(swap.before.iter().chain(&swap.after).map(at));
            continue;
        }
        match &swap.before {
            Some(before) => {
                let mut before = before.clone();
                if let Some(there) = there {
                    before.off = there.off;
                }
                off.insert(at(&before), before.off);
                after.mods.upsert(before);
            }
            None => after.mods.mods.retain(|i| !i.is(m.source, &m.project_id)),
        }
    }
    for swap in &kept.packs {
        let Some(p) = swap.either() else { continue };
        let there = now.packs.get(p.kind, p.source, &p.project_id);
        let version = |p: Option<&InstalledPack>| p.map(|p| p.version_id.clone());
        let at = |p: &InstalledPack| {
            let path = format!("{}/{}", p.kind.folder(), p.file_name);
            path.to_ascii_lowercase()
        };
        if version(there) != version(swap.after.as_ref())
            && version(there) != version(swap.before.as_ref())
        {
            undo.mods_stay.push(p.title.clone());
            stay.extend(swap.before.iter().chain(&swap.after).map(at));
            continue;
        }
        let new_name = swap.before.as_ref().map(|p| p.file_name.clone());
        if let Some(there) = there.filter(|t| Some(&t.file_name) != new_name.as_ref()) {
            let renamed = (p.kind, there.file_name.clone(), new_name);
            undo.renamed.push(renamed);
        }
        match &swap.before {
            Some(before) => drop(after.packs.upsert(before.clone())),
            None => after
                .packs
                .packs
                .retain(|i| !i.is(p.kind, p.source, &p.project_id)),
        }
    }

    for f in &kept.files {
        let (path, was_off) = plain_path(&f.path);
        if stay.contains(&path.key()) {
            continue;
        }
        let there = match is_mod_jar(&path) {
            true => match place(&mods_dir, path.file_name()) {
                Place::Missing => None,
                at => Some(disk_path(&path, at == Place::Off)?),
            },
            false => path.under(dir).is_file().then(|| path.clone()),
        };
        let sha1 = there.as_ref().map(|p| file_sha1(&p.under(dir)));
        let sha1 = sha1.transpose().map_err(io_err(dir))?;
        if sha1 == f.before {
            continue;
        }
        if sha1 != f.after {
            undo.files_stay.push(path);
            continue;
        }
        let back = match f.kept {
            Some(n) => {
                let off = off.get(&path.key()).copied().unwrap_or(was_off);
                Some((
                    disk_path(&path, off)?,
                    keep.join("last").join(n.to_string()),
                ))
            }
            None => None,
        };
        if let Some(there) = there.filter(|t| back.as_ref().is_none_or(|(p, _)| p != t)) {
            undo.ops.push(Op {
                path: there,
                new: None,
            });
        }
        undo.ops.extend(back.map(|(path, file)| Op {
            path,
            new: Some(file),
        }));
    }
    // What was downloaded by hand for the version that goes.
    let by_hand = kept.after.blocked.iter().map(|b| &b.path);
    for path in by_hand.filter(|p| record.files.contains(p)) {
        let there = is_mod_jar(path) && place(&mods_dir, path.file_name()) == Place::Off;
        let there = disk_path(path, there)?;
        let known = undo.ops.iter().any(|op| op.path == there);
        if !known && !stay.contains(&path.key()) && there.under(dir).is_file() {
            undo.ops.push(Op {
                path: there,
                new: None,
            });
        }
    }
    let mut back = kept.before;
    back.off = record.off.clone();
    after.records.replace(back);
    undo.after = after;
    if undo.ops.is_empty() && undo.after == now {
        return Ok(None);
    }
    Ok(Some(undo))
}

/// Carry out `plan`. Fails without changing anything when something changed
/// since it was made.
pub fn undo(mods: &ModManager, plan: &PackUndo, keep: &Path) -> Result<(), ImportError> {
    if plan_undo(mods, keep)?.as_ref() != Some(plan) {
        return Err(ModsError::ChangedMeanwhile.into());
    }
    let about = About {
        key: plan.update.key.clone(),
        undone: !plan.update.again,
        since: plan.update.since,
        loader: plan.loader.clone(),
    };
    let before = Notes::read(mods)?;
    carry_out(mods, &plan.ops, &before, &plan.after, about, keep)
}
