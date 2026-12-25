//! The modpacks of a directory with mods: the one it was made from
//! ([`RECORD_FILE`]) and those added to it later ([`ADDED_FILE`]), each
//! with the mods it brought.
//!
//! A mod belongs to a pack when its record names the pack
//! ([`InstalledMod::pack`]), and a jar that no source knows when the pack's
//! record lists it. Whether a mod is on is a matter of its file alone, so a
//! pack that is switched off is one whose mods are off. Its record keeps
//! which of them were off before, so that switching the pack on again leaves
//! them off. Resource packs, shaders and settings of a pack stay as they are
//! when it is switched off: without its mods nothing reads them.
//!
//! [`add`] adds a pack to a directory that has mods, [`plan_remove`] and
//! [`remove`] take one out, and [`plan_update`] and [`update`] put another
//! version of one in place, which [`undo`] takes back.

mod add;
mod change;
mod update;

use std::collections::{HashMap, HashSet};
use std::fs;
use std::io;
use std::path::Path;

use add::Moving;
pub use add::{AddPlan, Added, AlreadyThere, add, plan_add, target_text};
pub use change::{LastUpdate, LoaderChange, PackUndo, last_update, plan_undo, undo, update_ran};
use ferrite_mods::ModManager;
use ferrite_mods::model::InstalledMod;
use ferrite_mods::switch::{Affected, Place, disk_name, place};
use ferrite_packs::model::{InstalledPack, PackKind};
use ferrite_profile::shared_mod_key;
use serde::{Deserialize, Serialize};
pub use update::{
    Contents, FileChange, ModStep, OwnMod, Take, UpdatePlan, Updated, check_target, plan_update,
    update,
};

use crate::import::{ImportError, RECORD_FILE, io_err, read_record, write_note, write_record};
use crate::{PackOff, PackPath, PackRecord, RECORD_SCHEMA, RecordError};

/// File name of the record of added packs inside the directory.
pub const ADDED_FILE: &str = ".ferrite/added_modpacks.json";

#[derive(Debug, Default, Serialize, Deserialize)]
struct AddedRecord {
    #[serde(default = "crate::default_schema")]
    schema: u32,
    #[serde(default)]
    packs: Vec<PackRecord>,
}

/// The records of the packs in a directory.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PackRecords {
    /// The pack the directory was made from.
    pub origin: Option<PackRecord>,
    /// Those added later, in that order.
    pub added: Vec<PackRecord>,
}

impl PackRecords {
    pub fn read(dir: &Path) -> Result<Self, ImportError> {
        let path = dir.join(ADDED_FILE);
        let added = match ferrite_notes::read(dir, ADDED_FILE).map_err(io_err(&path))? {
            None => Vec::new(),
            Some(bytes) => {
                let bad = |message: String| ImportError::BadRecord {
                    path: path.clone(),
                    message,
                };
                let record: AddedRecord =
                    serde_json::from_slice(&bytes).map_err(|e| bad(e.to_string()))?;
                if record.schema > RECORD_SCHEMA {
                    return Err(bad(
                        RecordError::UnsupportedSchema(record.schema).to_string()
                    ));
                }
                record.packs
            }
        };
        Ok(Self {
            origin: read_record(dir)?,
            added,
        })
    }

    /// Write what differs from `before`.
    pub fn write(&self, dir: &Path, before: &PackRecords) -> Result<(), ImportError> {
        if self.origin != before.origin {
            match &self.origin {
                Some(r) => write_record(dir, r)?,
                None => remove_file(&dir.join(RECORD_FILE))?,
            }
        }
        if self.added != before.added {
            let packs = self.added.clone();
            if packs.is_empty() {
                return remove_file(&dir.join(ADDED_FILE));
            }
            let schema = RECORD_SCHEMA;
            write_note(dir, ADDED_FILE, &AddedRecord { schema, packs })?;
        }
        Ok(())
    }

    pub fn is_empty(&self) -> bool {
        self.origin.is_none() && self.added.is_empty()
    }

    pub fn iter(&self) -> impl Iterator<Item = &PackRecord> {
        self.origin.iter().chain(&self.added)
    }

    pub fn iter_mut(&mut self) -> impl Iterator<Item = &mut PackRecord> {
        self.origin.iter_mut().chain(&mut self.added)
    }

    pub fn get(&self, key: &str) -> Option<&PackRecord> {
        self.iter().find(|r| r.key() == key)
    }

    /// Put `record` in the place of the one of the same pack.
    fn replace(&mut self, record: PackRecord) {
        let key = record.key();
        if let Some(there) = self.iter_mut().find(|r| r.key() == key) {
            *there = record;
        }
    }

    fn take(&mut self, key: &str) -> Option<PackRecord> {
        if self.origin.as_ref().is_some_and(|r| r.key() == key) {
            return self.origin.take();
        }
        let i = self.added.iter().position(|r| r.key() == key)?;
        Some(self.added.remove(i))
    }

    /// The jars of mods that the packs brought, each with the key of its
    /// pack, for [`ModManager::with_pack_files`].
    pub fn jars(&self) -> Vec<(String, String)> {
        let mut out = Vec::new();
        for r in self.iter() {
            let key = r.key();
            let paths = r.files.iter().chain(r.written.iter().map(|w| &w.path));
            let jars = paths.filter(|p| p.is_in("mods"));
            out.extend(jars.map(|p| (p.file_name().to_owned(), key.clone())));
        }
        out
    }
}

fn remove_file(path: &Path) -> Result<(), ImportError> {
    match fs::remove_file(path) {
        Err(e) if e.kind() != io::ErrorKind::NotFound => Err(io_err(path)(e)),
        _ => Ok(()),
    }
}

/// The key that a mod has in [`SharedMod`](crate::SharedMod) and
/// [`PackOff`].
pub fn mod_key(m: &InstalledMod) -> String {
    shared_mod_key(Some((m.source.key(), &m.project_id)), &m.file_name)
}

/// A mod of a pack.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Member {
    /// The name of its jar while it is on.
    pub file: String,
    pub key: String,
    pub title: String,
    pub off: bool,
    /// Its file is not in the mods folder.
    pub missing: bool,
}

/// Whether the mods of a pack are on.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PackState {
    On,
    /// The pack is on, and some of its mods are off by themselves.
    Partly,
    /// The pack is off. Some of its mods may be on all the same: those that
    /// other mods need, or that were switched on since.
    Off,
}

/// A pack of a directory with its mods.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Modpack {
    pub key: String,
    /// The directory was made from this pack.
    pub origin: bool,
    pub record: PackRecord,
    /// Its mods, by title.
    pub members: Vec<Member>,
}

impl Modpack {
    pub fn state(&self) -> PackState {
        let there = || self.members.iter().filter(|m| !m.missing);
        if self.record.off.is_some() || (there().next().is_some() && there().all(|m| m.off)) {
            PackState::Off
        } else if there().any(|m| m.off) {
            PackState::Partly
        } else {
            PackState::On
        }
    }

    pub fn is_off(&self) -> bool {
        self.state() == PackState::Off
    }

    fn files(&self, of: impl Fn(&Member) -> bool) -> Vec<String> {
        let wanted = self.members.iter().filter(|m| !m.missing && of(m));
        wanted.map(|m| m.file.clone()).collect()
    }
}

/// The packs of the directory of `mods`, the one it was made from first.
pub fn modpacks(mods: &ModManager) -> Result<Vec<Modpack>, ImportError> {
    let records = PackRecords::read(mods.game_dir())?;
    if records.is_empty() {
        return Ok(Vec::new());
    }
    let dir = mods.mods_dir();
    let mut by_pack: HashMap<String, Vec<Member>> = HashMap::new();
    for m in mods.manifest()?.mods {
        let Some(pack) = &m.pack else { continue };
        by_pack.entry(pack.clone()).or_default().push(Member {
            key: mod_key(&m),
            missing: place(&dir, &m.file_name) == Place::Missing,
            off: m.off,
            title: m.title,
            file: m.file_name,
        });
    }
    let of: HashMap<String, String> = records
        .jars()
        .into_iter()
        .map(|(file, pack)| (file.to_ascii_lowercase(), pack))
        .collect();
    let on = mods.untracked_files()?.into_iter().map(|f| (f, false));
    let off = mods.untracked_off_files()?.into_iter().map(|f| (f, true));
    for (file, off) in on.chain(off) {
        let Some(pack) = of.get(&file.to_ascii_lowercase()) else {
            continue;
        };
        by_pack.entry(pack.clone()).or_default().push(Member {
            key: shared_mod_key(None, &file),
            title: file.clone(),
            file,
            off,
            missing: false,
        });
    }
    let origin = records.origin.is_some();
    let all = records.origin.into_iter().chain(records.added);
    Ok(all
        .enumerate()
        .map(|(i, record)| {
            let key = record.key();
            let mut members = by_pack.remove(&key).unwrap_or_default();
            members.sort_by_cached_key(|m| m.title.to_lowercase());
            Modpack {
                key,
                origin: origin && i == 0,
                record,
                members,
            }
        })
        .collect())
}

/// The pack that `key` means: a key, a project id, the end of its page's
/// address (the slug), or the pack's name.
pub fn find<'a>(packs: &'a [Modpack], key: &str) -> Option<&'a Modpack> {
    let named = |p: &&Modpack| {
        let page = p.record.page_url.as_deref().unwrap_or_default();
        p.record.project_id.as_deref() == Some(key)
            || page.rsplit('/').next() == Some(key)
            || p.record.name.eq_ignore_ascii_case(key)
            || p.record.title().eq_ignore_ascii_case(key)
    };
    let exact = packs.iter().find(|p| p.key == key);
    exact.or_else(|| packs.iter().find(named))
}

fn pack_of(mods: &ModManager, key: &str) -> Result<Modpack, ImportError> {
    let mut packs = modpacks(mods)?;
    let i = packs.iter().position(|p| p.key == key);
    let i = i.ok_or_else(|| ImportError::NoSuchPack(key.to_owned()))?;
    Ok(packs.swap_remove(i))
}

/// Switch the jars `files` (by their names while they are on) off or on,
/// each by itself. In a pack that is off, that decides whether the mod comes
/// back with the pack. Returns those that changed.
pub fn switch_mods(
    mods: &ModManager,
    files: &[String],
    on: bool,
) -> Result<Vec<String>, ImportError> {
    let changed = mods.switch(files, on)?;
    if PackRecords::read(mods.game_dir())?
        .iter()
        .all(|r| r.off.is_none())
    {
        return Ok(changed);
    }
    let packs = modpacks(mods)?;
    let mut records = PackRecords::read(mods.game_dir())?;
    let before = records.clone();
    for pack in &packs {
        let record = records.iter_mut().find(|r| r.key() == pack.key);
        let Some(record) = record else { continue };
        let Some(off) = &mut record.off else { continue };
        for m in &pack.members {
            if files.iter().any(|f| f.eq_ignore_ascii_case(&m.file)) {
                off.alone.retain(|k| *k != m.key);
                if !on {
                    off.alone.push(m.key.clone());
                }
            }
        }
        let mut rest = pack.members.iter().filter(|m| !off.alone.contains(&m.key));
        if on && rest.all(|m| !m.off) {
            record.off = None;
        }
    }
    records.write(mods.game_dir(), &before)?;
    Ok(changed)
}

/// What switching a whole pack off or on does.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PackSwitch {
    pub key: String,
    pub on: bool,
    /// The jars that change.
    pub files: Vec<String>,
    /// Switching off: the mods of the pack that mods outside of it need.
    /// They stay on, unless the mods that need them go off too.
    pub needed: Vec<Affected>,
    /// Switching off: the mods outside of the pack that need it. Switching
    /// on: mods outside of the pack that are off and that it needs.
    pub outside: Vec<Affected>,
    /// Switching on: titles of the mods that stay off.
    pub stay_off: Vec<String>,
}

/// What to do about the mods outside of a pack that is switched.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Outside {
    /// Leave them as they are. What they need of the pack stays on.
    Leave,
    /// Switch them too.
    Switch,
}

pub fn plan_switch(mods: &ModManager, key: &str, on: bool) -> Result<PackSwitch, ImportError> {
    let pack = pack_of(mods, key)?;
    let alone = pack.record.off.clone().unwrap_or_default().alone;
    let files = pack.files(|m| m.off == on && !(on && alone.contains(&m.key)));
    let mut outside = mods.plan_switch(&files, on)?.also;
    outside.retain(|a| !pack.members.iter().any(|m| m.file == a.file));
    let needed = if on {
        Vec::new()
    } else {
        mods.needed_outside(&files)?
    };
    let stays = |m: &&Member| on && !m.missing && m.off && alone.contains(&m.key);
    let stay_off = pack.members.iter().filter(stays);
    Ok(PackSwitch {
        stay_off: stay_off.map(|m| m.title.clone()).collect(),
        key: pack.key,
        on,
        files,
        needed,
        outside,
    })
}

/// Do what `plan` says. Returns the jars that changed.
pub fn switch(
    mods: &ModManager,
    plan: &PackSwitch,
    outside: Outside,
) -> Result<Vec<String>, ImportError> {
    let pack = pack_of(mods, &plan.key)?;
    let mut files = plan.files.clone();
    match outside {
        Outside::Leave => files.retain(|f| !plan.needed.iter().any(|a| a.file == *f)),
        Outside::Switch => files.extend(plan.outside.iter().map(|a| a.file.clone())),
    }
    let changed = mods.switch(&files, plan.on)?;
    let mut records = PackRecords::read(mods.game_dir())?;
    let before = records.clone();
    for record in records.iter_mut().filter(|r| r.key() == plan.key) {
        record.off = match plan.on {
            true => None,
            // Off already: what was remembered then still holds.
            false => record.off.take().or_else(|| {
                let alone = pack.members.iter().filter(|m| m.off);
                Some(PackOff {
                    alone: alone.map(|m| m.key.clone()).collect(),
                })
            }),
        };
    }
    if let Err(e) = records.write(mods.game_dir(), &before) {
        let _ = mods.switch(&changed, !plan.on);
        return Err(e);
    }
    Ok(changed)
}

/// What taking a pack out does.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RemovePlan {
    pub key: String,
    /// The mods that are deleted.
    pub mods: Vec<Member>,
    /// Mods of the pack that stay because mods outside of it need them.
    pub needed: Vec<Affected>,
    /// The mods that stay because another pack lists them, too.
    pub other_packs: Vec<Member>,
    /// The resource packs and shaders that are deleted, by their paths.
    pub packs: Vec<(PackKind, String)>,
    /// Other files of the pack that are deleted: nobody changed them.
    pub files: Vec<PackPath>,
    /// Files of the pack that were changed since; they stay.
    pub changed: Vec<PackPath>,
    /// The pack is the one the directory was made from, whose settings are
    /// not known apart from the player's own; they stay.
    pub settings_stay: bool,
}

pub fn plan_remove(mods: &ModManager, key: &str) -> Result<RemovePlan, ImportError> {
    let pack = pack_of(mods, key)?;
    let dir = mods.game_dir();
    let records = PackRecords::read(dir)?;
    let listed: HashSet<&str> = records
        .iter()
        .filter(|r| r.key() != key)
        .flat_map(|r| r.shared.iter().map(|s| s.key.as_str()))
        .collect();
    let (shared, own): (Vec<Member>, Vec<Member>) = pack
        .members
        .iter()
        .cloned()
        .partition(|m| listed.contains(m.key.as_str()));
    let files: Vec<String> = own.iter().map(|m| m.file.clone()).collect();
    let needed = mods.needed_outside(&files)?;
    let mut plan = RemovePlan {
        key: pack.key,
        mods: own,
        needed,
        other_packs: shared,
        packs: Vec::new(),
        files: Vec::new(),
        changed: Vec::new(),
        settings_stay: pack.origin,
    };
    plan.mods
        .retain(|m| !plan.needed.iter().any(|a| a.file == m.file));
    let kind_of = |p: &PackPath| PackKind::ALL.into_iter().find(|k| p.is_in(k.folder()));
    let mut seen = HashSet::new();
    for w in &pack.record.written {
        let path = &w.path;
        seen.insert(path.key());
        if path.is_in("mods") && path.key().ends_with(".jar") {
            continue;
        }
        let Ok(sha1) = ferrite_net::download::file_sha1(&path.under(dir)) else {
            continue;
        };
        match kind_of(path) {
            _ if sha1 != w.sha1 => plan.changed.push(path.clone()),
            Some(kind) => plan.packs.push((kind, path.file_name().to_owned())),
            None => plan.files.push(path.clone()),
        }
    }
    for path in &pack.record.files {
        let Some(kind) = kind_of(path) else { continue };
        if seen.insert(path.key()) && path.under(dir).is_file() {
            plan.packs.push((kind, path.file_name().to_owned()));
        }
    }
    Ok(plan)
}

/// Do what `plan` says: delete the files of the pack and its record. Mods
/// that stay belong to nobody or to the other pack afterwards.
pub fn remove(mods: &ModManager, plan: &RemovePlan) -> Result<(), ImportError> {
    let dir = mods.game_dir();
    let mut records = PackRecords::read(dir)?;
    let before = records.clone();
    let record = records.take(&plan.key);
    let mut record = record.ok_or_else(|| ImportError::NoSuchPack(plan.key.clone()))?;
    let mut manifest = mods.manifest()?;
    let mut packs = ferrite_packs::read_manifest(dir)?;

    // A pack that goes only in part keeps its record, so that the rest can
    // still go.
    let result = (|| {
        for m in &plan.mods {
            remove_file(&mods.mods_dir().join(disk_name(&m.file, m.off)))?;
            manifest.mods.retain(|i| i.file_name != m.file);
        }
        for (kind, file) in &plan.packs {
            remove_file(&dir.join(kind.folder()).join(file))?;
            let same = |p: &InstalledPack| p.kind == *kind && p.file_name == *file;
            packs.packs.retain(|p| !same(p));
        }
        for path in &plan.files {
            remove_file(&path.under(dir))?;
            remove_empty_folders(path, dir);
        }
        Ok(())
    })();
    if result.is_ok() {
        let of_pack = |m: &&mut InstalledMod| m.pack.as_deref() == Some(plan.key.as_str());
        manifest
            .mods
            .iter_mut()
            .filter(of_pack)
            .for_each(|m| m.pack = None);
        for m in &plan.other_packs {
            let lists = |r: &&mut PackRecord| r.shared.iter().any(|s| s.key == m.key);
            let Some(other) = records.iter_mut().find(lists) else {
                continue;
            };
            other.shared.retain(|s| s.key != m.key);
            match manifest.mods.iter_mut().find(|i| i.file_name == m.file) {
                Some(i) => i.pack = Some(other.key()),
                None => other
                    .files
                    .push(PackPath::parse(&format!("mods/{}", m.file))?),
            }
        }
    } else {
        record.files.retain(|p| p.under(dir).exists());
        match before.origin.as_ref().map(PackRecord::key) == Some(plan.key.clone()) {
            true => records.origin = Some(record),
            false => records.added.push(record),
        }
    }
    mods.save_manifest(&manifest)?;
    ferrite_packs::write_manifest(dir, &packs)?;
    records.write(dir, &before)?;
    result
}

/// Remove the folders of a deleted file that nothing is left in, apart from
/// those directly in the game directory.
fn remove_empty_folders(path: &PackPath, dir: &Path) {
    let mut folder = path.dir();
    while let Some((parent, _)) = folder.rsplit_once('/') {
        if fs::remove_dir(dir.join(folder)).is_err() {
            return;
        }
        folder = parent;
    }
}

#[cfg(test)]
mod tests;
