//! Putting another version of a pack in the place of the one that a
//! directory has.
//!
//! Three things are compared, file by file: what the version that is there
//! brought ([`Contents`] of its archive), what the new one brings, and what
//! the directory has now. Where the directory has what the old version
//! brought, the new one takes its place. Everything else is something the
//! user did, and stays: mods they switched to another version, removed, or
//! had before, and settings that they or the game changed. What another
//! version would have brought there is told ([`UpdatePlan::own_mods`],
//! [`UpdatePlan::own_files`]) and can be asked for ([`Take`]).
//!
//! The new files are downloaded into a folder of their own first, so that
//! nothing has changed when that fails or is stopped.

use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::Path;

use ferrite_mods::model::{ModSource, Target};
use ferrite_mods::scan::scan_dir;
use ferrite_mods::switch::{Affected, Place, place};
use ferrite_mods::{ModManager, ModsError};
use ferrite_net::download::{CancelToken, Downloader, file_sha1};
use ferrite_packs::model::PackKind;
use ferrite_profile::shared_mod_key;

use super::add::{staged_mods, target_text};
use super::change::{About, LoaderChange, Notes, Op, carry_out, disk_path, is_mod_jar};
use super::mod_key;
use crate::import::{ImportError, ImportEvent, ImportPlan, Limits, PackArchive, apply, io_err};
use crate::{
    BlockedFile, FileOrigin, PackFile, PackPath, PackRecord, Runs, SharedMod, WrittenFile,
};

/// Files at the top of a game directory that hold what the player chose.
/// They stay even when the settings of the pack are asked for.
const OF_THE_PLAYER: &[&str] = &[
    "options.txt",
    "optionsof.txt",
    "optionsshaders.txt",
    "servers.dat",
];

/// What a version of a pack brings.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Contents {
    pub import: ImportPlan,
    /// The files in its overrides, each once.
    pub overrides: Vec<WrittenFile>,
}

impl Contents {
    pub fn new(
        archive: &mut PackArchive,
        import: ImportPlan,
        limits: &Limits,
        cancel: &CancelToken,
    ) -> Result<Self, ImportError> {
        let overrides = archive.override_sums(&import.override_dirs, limits, cancel)?;
        Ok(Self { import, overrides })
    }

    /// Its files, those that go over others last.
    fn items(&self) -> Vec<Item> {
        let mut known: HashMap<String, (Project, String, String)> = HashMap::new();
        for m in &self.import.records {
            let about = (
                (m.source, m.project_id.clone()),
                m.title.clone(),
                m.version_number.clone(),
            );
            known.insert(format!("mods/{}", m.file_name).to_ascii_lowercase(), about);
        }
        for p in &self.import.pack_records {
            let about = (
                (p.source, p.project_id.clone()),
                p.title.clone(),
                p.version_number.clone(),
            );
            let path = format!("{}/{}", p.kind.folder(), p.file_name);
            known.insert(path.to_ascii_lowercase(), about);
        }
        let item = |f: &PackFile| {
            let known = known.get(&f.path.key()).cloned();
            let project = match (&known, &f.origin) {
                (Some((project, ..)), _) => Some(project.clone()),
                (None, FileOrigin::CurseForge { project_id, .. }) => {
                    Some((ModSource::CurseForge, project_id.to_string()))
                }
                (None, FileOrigin::Modrinth) => None,
            };
            let title = known.as_ref().map(|k| k.1.clone()).or(f.title.clone());
            Item {
                path: f.path.clone(),
                sha1: f.sha1.as_ref().map(|s| s.to_ascii_lowercase()),
                project,
                title: title.unwrap_or_else(|| f.path.file_name().to_owned()),
                version: known.map(|k| k.2),
                written: false,
            }
        };
        let listed = self.import.files.iter().chain(&self.import.blocked);
        let mut items: Vec<Item> = listed.map(item).collect();
        let mut at: HashMap<String, usize> = HashMap::new();
        for (i, item) in items.iter().enumerate() {
            at.insert(item.path.key(), i);
        }
        for w in &self.overrides {
            match at.get(&w.path.key()).map(|i| &mut items[*i]) {
                Some(there) if there.sha1.as_ref() == Some(&w.sha1) => {}
                Some(there) => *there = Item::written(w),
                None => items.push(Item::written(w)),
            }
        }
        // A server has no use for them.
        let for_game = |p: &PackPath| p.is_in("resourcepacks") || p.is_in("shaderpacks");
        if self.import.runs == Runs::Server {
            items.retain(|i| !for_game(&i.path));
        }
        items
    }
}

type Project = (ModSource, String);

/// A file that a version of a pack brings.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Item {
    path: PackPath,
    sha1: Option<String>,
    project: Option<Project>,
    title: String,
    version: Option<String>,
    /// It comes from the overrides, and not from a source.
    written: bool,
}

impl Item {
    fn written(w: &WrittenFile) -> Self {
        Item {
            path: w.path.clone(),
            sha1: Some(w.sha1.clone()),
            project: None,
            title: w.path.file_name().to_owned(),
            version: None,
            written: true,
        }
    }

    /// Both are the same thing, maybe in other versions.
    fn is_like(&self, other: &Item) -> bool {
        let same_project = self.project.is_some() && self.project == other.project;
        self.path.key() == other.path.key()
            || (same_project && self.path.dir().eq_ignore_ascii_case(other.path.dir()))
    }

    /// See [`SharedMod::key`].
    fn key(&self) -> String {
        let project = self.project.as_ref();
        let project = project.map(|(source, id)| (source.key(), id.as_str()));
        shared_mod_key(project, self.path.file_name())
    }

    fn kind(&self) -> Option<PackKind> {
        kind_of(&self.path)
    }
}

fn kind_of(path: &PackPath) -> Option<PackKind> {
    PackKind::ALL.into_iter().find(|k| path.is_in(k.folder()))
}

/// The world a file is in.
fn world(path: &PackPath) -> Option<String> {
    let rest = path.as_str().split_once('/');
    let rest = rest.filter(|(top, _)| top.eq_ignore_ascii_case("saves"))?.1;
    rest.split('/').next().map(str::to_owned)
}

/// What the directory has of an item.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Local {
    /// Without what says that a mod is off.
    path: PackPath,
    off: bool,
    sha1: String,
    /// What the record of mods or packs knows it as.
    entry: Option<Project>,
    title: Option<String>,
    version: Option<String>,
    /// It is not from this pack.
    of_others: bool,
}

impl Local {
    fn disk(&self) -> Result<PackPath, ImportError> {
        disk_path(&self.path, self.off)
    }

    /// Its version, or its name when that is not known.
    fn what(&self) -> String {
        let version = self.version.clone();
        version.unwrap_or_else(|| self.path.file_name().to_owned())
    }
}

/// Looks up what a directory has.
struct Looking<'a> {
    mods: &'a ModManager,
    now: &'a Notes,
    record: &'a PackRecord,
    key: &'a str,
    origin: bool,
}

impl Looking<'_> {
    fn find(&self, item: &Item) -> Result<Option<Local>, ImportError> {
        let dir = self.mods.game_dir();
        let of_pack = |path: &PackPath| {
            let written = self.record.written.iter().map(|w| &w.path);
            let mut all = self.record.files.iter().chain(written);
            all.any(|p| p.key() == path.key())
        };
        let project = item.project.as_ref();
        if is_mod_jar(&item.path) {
            let by_project = project.and_then(|(source, id)| self.now.mods.get(*source, id));
            let by_name = || {
                let same = |n: &str| n.eq_ignore_ascii_case(item.path.file_name());
                self.now.mods.mods.iter().find(|m| same(&m.file_name))
            };
            let entry = by_project.or_else(by_name);
            let file = entry.map_or(item.path.file_name(), |m| &m.file_name);
            let off = match place(&self.mods.mods_dir(), file) {
                Place::Missing => return Ok(None),
                at => at == Place::Off,
            };
            let path = PackPath::parse(&format!("mods/{file}"))?;
            let there = disk_path(&path, off)?.under(dir);
            return Ok(Some(Local {
                off,
                sha1: file_sha1(&there).map_err(io_err(&there))?,
                entry: entry.map(|m| (m.source, m.project_id.clone())),
                title: entry.map(|m| m.title.clone()),
                version: entry.map(|m| m.version_number.clone()),
                of_others: match entry {
                    Some(m) => m.pack.as_deref() != Some(self.key),
                    None => !of_pack(&path),
                },
                path,
            }));
        }
        let entry = item.kind().and_then(|kind| {
            let packs = &self.now.packs;
            let by_project = project.and_then(|(source, id)| packs.get(kind, *source, id));
            by_project.or_else(|| packs.by_file(kind, item.path.file_name()))
        });
        let path = match entry {
            Some(p) => PackPath::parse(&format!("{}/{}", p.kind.folder(), p.file_name))?,
            None => item.path.clone(),
        };
        let there = path.under(dir);
        if !there.is_file() {
            return Ok(None);
        }
        Ok(Some(Local {
            off: false,
            sha1: file_sha1(&there).map_err(io_err(&there))?,
            entry: entry.map(|p| (p.source, p.project_id.clone())),
            title: entry.map(|p| p.title.clone()),
            version: entry.map(|p| p.version_number.clone()),
            // Of the pack that the directory was made from not all files are
            // recorded.
            of_others: !self.origin && !of_pack(&path) && !of_pack(&item.path),
            path,
        }))
    }
}

/// What becomes of a file of the new version.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Step {
    Add,
    Replace(Local),
    /// It is there already.
    Same(Local),
    /// The user has something else there, and the pack changed it too.
    Own(Local),
    /// The user has something else there, and the pack has what it had, or it
    /// is the player's in any case.
    Leave(Local),
    /// The user had it before the pack, or has it from another one.
    Shared(Local),
    /// The user removed it.
    Gone,
}

/// What becomes of a file that the new version does not have.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Rest {
    Remove(Local),
    /// Mods outside of the pack need it: it is the user's now.
    Stay(Local),
    /// The pack with this key has it, too.
    OtherPack(Local, String),
}

/// A mod that changes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ModStep {
    pub title: String,
    /// Its version, or the name of its file. `None`: it is new.
    pub from: Option<String>,
    /// `None`: it is removed.
    pub to: Option<String>,
}

impl ModStep {
    /// The mod with the version that comes or goes, or its file.
    pub fn name(&self) -> String {
        match self.to.as_ref().or(self.from.as_ref()) {
            Some(version) if *version != self.title => format!("{} {version}", self.title),
            _ => self.title.clone(),
        }
    }
}

/// A mod that stays as the user has it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OwnMod {
    pub title: String,
    pub version: String,
    /// The version that the pack has.
    pub of_pack: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum FileChange {
    Added,
    Changed,
    Removed,
}

/// What [`update`] will do.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UpdatePlan {
    /// See [`PackRecord::key`].
    pub key: String,
    pub name: String,
    pub from: Option<String>,
    pub to: Option<String>,
    /// The mods that are updated, added and removed.
    pub mods: Vec<ModStep>,
    /// Mods that the user changed to another version than the pack had.
    pub own_mods: Vec<OwnMod>,
    /// Titles of mods of the pack that the user removed. They stay so.
    pub gone: Vec<String>,
    /// Mods that the new version no longer has, and that stay for those that
    /// need them.
    pub needed: Vec<Affected>,
    /// Settings, resource packs and other files.
    pub files: Vec<(PackPath, FileChange)>,
    /// Such files that are not as the pack had them, and that the new version
    /// has another one for.
    pub own_files: Vec<PackPath>,
    /// Titles of the files to be downloaded by hand.
    pub by_hand: Vec<BlockedFile>,
    /// How much there is to download.
    pub download_bytes: u64,
    /// The archive of the version that is there could not be had, so that
    /// what the user changed is not known for every file.
    pub guessed: bool,
    /// The loader version that the pack asks for, when that is another now.
    pub loader: Option<LoaderChange>,
    new: Contents,
    old: Option<Contents>,
    steps: Vec<(Item, Step)>,
    rest: Vec<Rest>,
}

/// What the user wants to have from the new version though they changed it.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Take {
    /// [`UpdatePlan::own_mods`]
    pub mods: bool,
    /// [`UpdatePlan::own_files`]
    pub files: bool,
}

/// What [`update`] did.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Updated {
    pub record: PackRecord,
    /// Mods left out of a server because they only run on the client.
    pub client_only: Vec<String>,
    /// Titles of mods that are new in the pack and that the user has.
    pub already: Vec<String>,
    /// Resource packs and shaders whose files have another name now or are
    /// gone.
    pub renamed: Vec<(PackKind, String, Option<String>)>,
}

/// Say no to a pack for another Minecraft version or loader than `target`.
pub fn check_target(import: &ImportPlan, target: &Target) -> Result<(), ImportError> {
    let wanted = import.loader.as_ref().map(|l| l.kind);
    if import.info.minecraft == target.game_version && wanted.is_none_or(|l| l == target.loader) {
        return Ok(());
    }
    Err(ImportError::OtherTarget {
        pack: import.info.title(),
        wanted: target_text(&import.info.minecraft, wanted.map(|l| l.name())),
        present: target_text(&target.game_version, Some(target.loader.name())),
    })
}

/// Find out what putting `new` in the place of the version that the
/// directory of `mods` has of the pack `key` changes. `old` is what that one
/// brought, if it can still be had.
pub fn plan_update(
    mods: &ModManager,
    key: &str,
    new: Contents,
    old: Option<Contents>,
) -> Result<UpdatePlan, ImportError> {
    check_target(&new.import, mods.target())?;
    let now = Notes::read(mods)?;
    let record = now.records.get(key);
    let record = record.ok_or_else(|| ImportError::NoSuchPack(key.to_owned()))?;
    let origin = now.records.origin.as_ref().map(PackRecord::key).as_deref() == Some(key);
    let looking = Looking {
        mods,
        now: &now,
        record,
        key,
        origin,
    };
    let old_items = match &old {
        Some(old) => old.items(),
        None => recorded_items(record, &now),
    };
    let steps = new_steps(&looking, new.items(), &old_items)?;
    let rest = rest(&looking, &steps, &old_items)?;
    let loader = |l: &Option<crate::LoaderSetting>| l.as_ref().and_then(|l| l.version.clone());
    let (from, to) = (loader(&record.loader), loader(&new.import.loader));
    let mut plan = UpdatePlan {
        key: key.to_owned(),
        name: new.import.info.name.clone(),
        from: record.version.clone(),
        to: new.import.info.version.clone(),
        mods: Vec::new(),
        own_mods: Vec::new(),
        gone: Vec::new(),
        needed: Vec::new(),
        files: Vec::new(),
        own_files: Vec::new(),
        by_hand: Vec::new(),
        download_bytes: 0,
        guessed: old.is_none(),
        loader: (origin && from != to).then_some(LoaderChange { from, to }),
        new,
        old,
        steps,
        rest: Vec::new(),
    };
    plan.needed = rest.1;
    plan.rest = rest.0;
    plan.tell();
    Ok(plan)
}

/// What a pack brought as far as its record tells.
fn recorded_items(record: &PackRecord, now: &Notes) -> Vec<Item> {
    let listed = record.files.iter().map(|path| {
        let name = path.file_name();
        let same = |n: &str| n.eq_ignore_ascii_case(name);
        let entry = match (is_mod_jar(path), kind_of(path)) {
            (true, _) => {
                let m = now.mods.mods.iter().find(|m| same(&m.file_name));
                m.map(|m| ((m.source, m.project_id.clone()), m.sha1.clone()))
            }
            (_, Some(kind)) => {
                let p = now.packs.by_file(kind, name);
                p.map(|p| ((p.source, p.project_id.clone()), p.sha1.clone()))
            }
            _ => None,
        };
        let (project, sha1) = entry.unzip();
        Item {
            path: path.clone(),
            sha1: sha1.flatten(),
            project,
            title: name.to_owned(),
            version: None,
            written: false,
        }
    });
    listed
        .chain(record.written.iter().map(Item::written))
        .collect()
}

fn new_steps(
    looking: &Looking<'_>,
    items: Vec<Item>,
    old: &[Item],
) -> Result<Vec<(Item, Step)>, ImportError> {
    let saves = looking.mods.game_dir().join("saves");
    let old_worlds: HashSet<String> = old.iter().filter_map(|i| world(&i.path)).collect();
    let mut steps = Vec::with_capacity(items.len());
    for item in items {
        if let Some(world) = world(&item.path) {
            // A world is the player's once it is there, and once it was.
            if old_worlds.contains(&world) || saves.join(&world).exists() {
                continue;
            }
        }
        let before = old.iter().find(|o| o.path.key() == item.path.key());
        let before = before.or_else(|| old.iter().find(|o| o.is_like(&item)));
        let step = step(looking, &item, before)?;
        steps.push((item, step));
    }
    Ok(steps)
}

fn step(looking: &Looking<'_>, item: &Item, before: Option<&Item>) -> Result<Step, ImportError> {
    let record = looking.record;
    let is_mod = is_mod_jar(&item.path);
    let mut there = looking.find(item)?;
    if let (None, Some(before)) = (&there, before) {
        there = looking.find(before)?;
    }
    let Some(there) = there else {
        let Some(before) = before else {
            return Ok(Step::Add);
        };
        let listed = |paths: &[PackPath]| paths.iter().any(|p| p.key() == before.path.key());
        let waiting = record.blocked.iter().any(|b| b.path == before.path);
        // A server got only what runs on it.
        let came = looking.origin
            || !is_mod
            || listed(&record.files)
            || record.written.iter().any(|w| w.path == before.path)
            || record.shared.iter().any(|s| s.key == before.key());
        return Ok(match waiting || !came {
            true => Step::Add,
            false => Step::Gone,
        });
    };
    if there.of_others {
        return Ok(match is_mod || item.sha1.as_ref() == Some(&there.sha1) {
            true => Step::Shared(there),
            false => Step::Leave(there),
        });
    }
    if item.sha1.as_ref() == Some(&there.sha1) {
        return Ok(Step::Same(there));
    }
    let as_before = before.is_some_and(|b| b.sha1.as_ref() == Some(&there.sha1));
    if as_before {
        return Ok(Step::Replace(there));
    }
    let unchanged = before.is_some_and(|b| b.sha1.is_some() && b.sha1 == item.sha1);
    let of_the_player = OF_THE_PLAYER.contains(&item.path.key().as_str());
    Ok(match unchanged || of_the_player {
        true => Step::Leave(there),
        false => Step::Own(there),
    })
}

/// What becomes of the files of the old version that the new one does not
/// have, and the mods that stay for others.
fn rest(
    looking: &Looking<'_>,
    steps: &[(Item, Step)],
    old: &[Item],
) -> Result<(Vec<Rest>, Vec<Affected>), ImportError> {
    let mut goes = Vec::new();
    for item in old.iter().filter(|i| world(&i.path).is_none()) {
        if steps.iter().any(|(new, _)| new.is_like(item)) {
            continue;
        }
        let there = looking.find(item)?;
        goes.extend(there.filter(|l| !l.of_others && item.sha1.as_ref() == Some(&l.sha1)));
    }
    let name = |l: &Local| l.path.file_name().to_owned();
    let is_mod = |l: &&Local| is_mod_jar(&l.path);
    // What needs them may be replaced itself.
    let replaced = steps.iter().filter_map(|(_, step)| match step {
        Step::Replace(l) => Some(l),
        _ => None,
    });
    let files: Vec<String> = goes
        .iter()
        .chain(replaced)
        .filter(is_mod)
        .map(name)
        .collect();
    let mut needed = looking.mods.needed_outside(&files)?;
    needed.retain(|a| goes.iter().any(|l| l.path.file_name() == a.file));

    let others = looking
        .now
        .records
        .iter()
        .filter(|r| r.key() != looking.key);
    let others: Vec<&PackRecord> = others.collect();
    let rest = goes.into_iter().map(|l| {
        let key = match &l.entry {
            Some((source, id)) => shared_mod_key(Some((source.key(), id)), l.path.file_name()),
            None => shared_mod_key(None, l.path.file_name()),
        };
        let lists = |r: &&&PackRecord| r.shared.iter().any(|s| s.key == key);
        if let Some(other) = others.iter().find(lists).filter(|_| is_mod_jar(&l.path)) {
            return Rest::OtherPack(l, other.key());
        }
        match needed
            .iter()
            .any(|a| is_mod_jar(&l.path) && a.file == l.path.file_name())
        {
            true => Rest::Stay(l),
            false => Rest::Remove(l),
        }
    });
    let rest: Vec<Rest> = rest.collect();
    needed.retain(|a| {
        let stays = |r: &Rest| matches!(r, Rest::Stay(l) if l.path.file_name() == a.file);
        rest.iter().any(stays)
    });
    Ok((rest, needed))
}

impl UpdatePlan {
    /// Fill in what there is to see.
    fn tell(&mut self) {
        for (item, step) in &self.steps {
            let is_mod = is_mod_jar(&item.path);
            let to = || {
                let version = item.version.clone();
                version.unwrap_or_else(|| item.path.file_name().to_owned())
            };
            let title = |l: &Local| l.title.clone().unwrap_or_else(|| item.title.clone());
            match (step, is_mod) {
                (Step::Add, true) => self.mods.push(ModStep {
                    title: item.title.clone(),
                    from: None,
                    to: Some(to()),
                }),
                (Step::Replace(l), true) => self.mods.push(ModStep {
                    title: title(l),
                    from: Some(l.what()),
                    to: Some(to()),
                }),
                (Step::Own(l), true) => self.own_mods.push(OwnMod {
                    title: title(l),
                    version: l.what(),
                    of_pack: to(),
                }),
                (Step::Gone, true) => self.gone.push(item.title.clone()),
                (Step::Add, false) => self.files.push((item.path.clone(), FileChange::Added)),
                (Step::Replace(_), false) => {
                    self.files.push((item.path.clone(), FileChange::Changed));
                }
                (Step::Own(l), false) => self.own_files.push(l.path.clone()),
                (Step::Same(_) | Step::Leave(_) | Step::Shared(_), _) | (Step::Gone, false) => {}
            }
        }
        for l in self.rest.iter().filter_map(|r| match r {
            Rest::Remove(l) => Some(l),
            _ => None,
        }) {
            match is_mod_jar(&l.path) {
                true => self.mods.push(ModStep {
                    title: l.title.clone().unwrap_or_else(|| l.what()),
                    from: Some(l.what()),
                    to: None,
                }),
                false => self.files.push((l.path.clone(), FileChange::Removed)),
            }
        }
        self.mods.sort_by_cached_key(|m| m.title.to_lowercase());
        self.own_mods.sort_by_cached_key(|m| m.title.to_lowercase());
        self.gone.sort_by_cached_key(|t| t.to_lowercase());
        self.files.sort();
        self.own_files.sort();
        let import = self.import(Take::default());
        self.download_bytes = import.download_bytes();
        self.by_hand = import.blocked.iter().map(BlockedFile::from_file).collect();
    }

    /// Nothing that the user would notice changes.
    pub fn is_empty(&self) -> bool {
        self.mods.is_empty() && self.files.is_empty()
    }

    fn comes(item: &Item, step: &Step, take: Take) -> bool {
        match step {
            Step::Add | Step::Replace(_) => true,
            Step::Own(_) if is_mod_jar(&item.path) => take.mods,
            Step::Own(_) => take.files,
            _ => false,
        }
    }

    /// The new version without what is not needed of it.
    fn import(&self, take: Take) -> ImportPlan {
        let coming = self.steps.iter();
        let coming = coming.filter(|(item, step)| Self::comes(item, step, take));
        let paths: HashSet<String> = coming.map(|(item, _)| item.path.key()).collect();
        let mut import = self.new.import.clone();
        import.files.retain(|f| paths.contains(&f.path.key()));
        import.blocked.retain(|f| paths.contains(&f.path.key()));
        let listed = |folder: &str, file: &str| {
            paths.contains(&format!("{folder}/{file}").to_ascii_lowercase())
        };
        import.records.retain(|m| listed("mods", &m.file_name));
        let packs = &mut import.pack_records;
        packs.retain(|p| listed(p.kind.folder(), &p.file_name));
        import
    }
}

/// Do what `plan` says, by way of `staging`, a folder of its own that is
/// removed again. What goes is kept in `keep`, for [`super::undo`].
#[allow(clippy::too_many_arguments)]
pub fn update(
    archive: &mut PackArchive,
    plan: &UpdatePlan,
    take: Take,
    mods: &ModManager,
    staging: &Path,
    keep: &Path,
    downloader: &Downloader,
    limits: &Limits,
    cancel: &CancelToken,
    on_event: &(dyn Fn(ImportEvent) + Sync),
) -> Result<Updated, ImportError> {
    let _ = fs::remove_dir_all(staging);
    let import = plan.import(take);
    let staged = apply(
        archive, &import, staging, downloader, limits, cancel, on_event,
    );
    let result = staged.and_then(|record| {
        if cancel.is_cancelled() {
            return Err(ImportError::Cancelled);
        }
        // The downloads may have taken a while.
        let again = plan_update(mods, &plan.key, plan.new.clone(), plan.old.clone())?;
        if (&again.steps, &again.rest) != (&plan.steps, &plan.rest) {
            return Err(ModsError::ChangedMeanwhile.into());
        }
        replace(plan, take, record, mods, staging, keep)
    });
    let _ = fs::remove_dir_all(staging);
    result
}

/// The files that change, each once.
#[derive(Default)]
struct Ops(Vec<Op>);

impl Ops {
    fn remove(&mut self, path: PackPath) {
        if !self.0.iter().any(|op| op.path == path) {
            self.0.push(Op { path, new: None });
        }
    }

    fn write(&mut self, path: PackPath, from: std::path::PathBuf) {
        self.0.retain(|op| op.path != path);
        let new = Some(from);
        self.0.push(Op { path, new });
    }
}

fn replace(
    plan: &UpdatePlan,
    take: Take,
    mut record: PackRecord,
    mods: &ModManager,
    staging: &Path,
    keep: &Path,
) -> Result<Updated, ImportError> {
    let key = plan.key.as_str();
    let before = Notes::read(mods)?;
    let mut after = before.clone();
    let there = before.records.get(key);
    let there = there.ok_or_else(|| ImportError::NoSuchPack(key.to_owned()))?;
    let origin = before.records.origin.as_ref() == Some(there);
    let server = plan.new.import.runs == Runs::Server;
    let mut client_only = Vec::new();
    let mut already = Vec::new();
    let mut renamed = Vec::new();
    let mut ops = Ops::default();
    record.files.clear();
    record.written.clear();

    for r in &plan.rest {
        let (Rest::Remove(l) | Rest::Stay(l) | Rest::OtherPack(l, _)) = r;
        let entry = l.entry.as_ref();
        let is_entry = |s: ModSource, id: &str| entry.is_some_and(|e| e.0 == s && e.1 == id);
        match r {
            Rest::Remove(l) => {
                ops.remove(l.disk()?);
                match kind_of(&l.path) {
                    Some(kind) => {
                        let packs = &mut after.packs.packs;
                        packs.retain(|p| p.kind != kind || !is_entry(p.source, &p.project_id));
                        renamed.push((kind, l.path.file_name().to_owned(), None));
                    }
                    None if is_mod_jar(&l.path) => {
                        let mods = &mut after.mods.mods;
                        mods.retain(|m| !is_entry(m.source, &m.project_id));
                    }
                    None => {}
                }
            }
            // It loses its pack below.
            Rest::Stay(_) => {}
            Rest::OtherPack(l, other) => {
                let Some(other) = after.records.iter_mut().find(|r| r.key() == *other) else {
                    continue;
                };
                let of = other.key();
                let mut mods = after.mods.mods.iter_mut();
                match mods.find(|m| is_entry(m.source, &m.project_id)) {
                    Some(m) => {
                        other.shared.retain(|s| s.key != mod_key(m));
                        m.pack = Some(of);
                    }
                    None => {
                        let key = shared_mod_key(None, l.path.file_name());
                        other.shared.retain(|s| s.key != key);
                        other.files.push(l.path.clone());
                    }
                }
            }
        }
    }

    // The mods that stay, by what they provide.
    let loader = mods.target().loader;
    let scan = |dir: &Path| scan_dir(dir, loader).map_err(io_err(dir));
    let (present, _) = scan(&mods.mods_dir())?;
    let (new, _) = scan(&staging.join("mods"))?;
    let mut goes: HashSet<String> = HashSet::new();
    for (item, step) in &plan.steps {
        if let (Step::Replace(l) | Step::Own(l), true) = (step, UpdatePlan::comes(item, step, take))
        {
            goes.insert(l.path.key());
        }
    }
    goes.extend(plan.rest.iter().filter_map(|r| match r {
        Rest::Remove(l) => Some(l.path.key()),
        _ => None,
    }));
    let mut owners: HashMap<&str, &str> = HashMap::new();
    for j in present.jars().iter().chain(present.off_jars()) {
        if !goes.contains(&format!("mods/{}", j.file).to_ascii_lowercase()) {
            owners.extend(j.jar.own_ids().map(|id| (id, j.file.as_str())));
        }
    }

    let mut entries = staged_mods(staging)?.mods;
    let staged_packs = ferrite_packs::read_manifest(staging)?.packs;
    // The mods of the pack from here on, which keep it as their pack.
    let mut members: HashSet<Project> = HashSet::new();
    let mut written = |path: &PackPath, item: &Item| {
        if item.written && (!origin || is_mod_jar(path)) {
            record.written.push(WrittenFile {
                path: path.clone(),
                sha1: item.sha1.clone().unwrap_or_default(),
            });
        }
        !item.written
    };
    for (item, step) in &plan.steps {
        let is_mod = is_mod_jar(&item.path);
        let coming = UpdatePlan::comes(item, step, take);
        let replaced = match step {
            Step::Replace(l) | Step::Own(l) if coming => Some(l),
            Step::Add => None,
            Step::Shared(l) => {
                if is_mod {
                    let entry = l.entry.as_ref();
                    let entry = entry.and_then(|(s, id)| before.mods.get(*s, id));
                    let file = l.path.file_name();
                    record.shared.push(SharedMod {
                        key: entry.map_or_else(|| shared_mod_key(None, file), mod_key),
                        title: l.title.clone().unwrap_or_else(|| file.to_owned()),
                    });
                }
                continue;
            }
            Step::Same(l) | Step::Own(l) | Step::Leave(l) => {
                members.extend(l.entry.clone());
                let kept = matches!(step, Step::Same(_)) || is_mod;
                if !l.of_others && written(&l.path, item) && kept {
                    record.files.push(l.path.clone());
                }
                continue;
            }
            Step::Gone => continue,
            _ => continue,
        };
        if let Some(l) = replaced {
            ops.remove(l.disk()?);
            if let (true, Some((source, id))) = (is_mod, &l.entry) {
                after.mods.mods.retain(|m| !m.is(*source, id));
            }
        }
        let from = item.path.under(staging);
        let name = item.path.file_name();
        let jar = new.jars().iter().find(|j| is_mod && j.file == name);
        if let Some(j) = jar {
            if server && j.jar.is_client_only() {
                client_only.push(item.title.clone());
                continue;
            }
            if let Some(file) = j.jar.own_ids().find_map(|id| owners.get(id)) {
                let entry = before.mods.mods.iter().find(|m| m.file_name == *file);
                let title = entry.map_or_else(|| (*file).to_owned(), |m| m.title.clone());
                record.shared.push(SharedMod {
                    key: entry.map_or_else(|| shared_mod_key(None, file), mod_key),
                    title: title.clone(),
                });
                already.push(title);
                continue;
            }
        }
        if !from.is_file() {
            // To be downloaded by hand.
            continue;
        }
        let off = is_mod && replaced.map_or(there.off.is_some(), |l| l.off);
        ops.write(disk_path(&item.path, off)?, from);
        if written(&item.path, item) {
            record.files.push(item.path.clone());
        }
        if is_mod {
            if let Some(i) = entries.iter().position(|m| m.file_name == name) {
                let mut entry = entries.swap_remove(i);
                entry.pack = Some(key.to_owned());
                entry.off = off;
                members.insert((entry.source, entry.project_id.clone()));
                after.mods.upsert(entry);
            }
        } else if let Some(kind) = item.kind() {
            if let Some((source, id)) = replaced.and_then(|l| l.entry.as_ref()) {
                after.packs.packs.retain(|p| !p.is(kind, *source, id));
            }
            let entry = staged_packs.iter();
            let entry = entry
                .filter(|p| p.kind == kind)
                .find(|p| p.file_name == name);
            entry.map(|p| after.packs.upsert(p.clone()));
            let old = replaced.map(|l| l.path.file_name());
            if let Some(old) = old.filter(|old| *old != name) {
                renamed.push((kind, old.to_owned(), Some(name.to_owned())));
            }
        }
    }
    // What the pack no longer lists is the user's.
    for m in &mut after.mods.mods {
        let is_member = members.contains(&(m.source, m.project_id.clone()));
        if m.pack.as_deref() == Some(key) && !is_member {
            m.pack = None;
        }
    }
    record.off = there.off.clone();
    record.extra = there.extra.clone();
    after.records.replace(record.clone());

    let about = About {
        key: key.to_owned(),
        undone: false,
        since: record.imported_at,
        loader: plan.loader.clone(),
    };
    carry_out(mods, &ops.0, &before, &after, about, keep)?;
    Ok(Updated {
        record,
        client_only,
        already,
        renamed,
    })
}
