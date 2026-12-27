//! Taking back the last update of mods.
//!
//! Before [`ModManager::apply`] replaces a mod, the jars it takes out are
//! kept in a directory of the launcher ([`ModManager::with_update_dir`]),
//! with what the record said about them. [`ModManager::plan_undo`] says
//! what going back changes, and [`ModManager::undo`] does it. That needs
//! no download, and touches nothing but the updated mods: worlds, settings
//! and mods added since stay.
//!
//! One update is kept. Updates made before the game ran well again
//! ([`ModManager::update_ran`]) are kept as one, so going back leads to
//! the mods that worked and not to a state between two broken ones.
//!
//! Jars that the user added as files ([`crate::jars`]) have no record, so what
//! became of them is kept by their names.
//!
//! Going back keeps the jars it takes out in the same way, so it can be
//! taken back too ([`KeptUpdate::undone`]).
//!
//! `<update dir>/last` holds `update.json` and the jars, `<update dir>/new`
//! is where the next one is put together.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use ferrite_net::download::{DownloadTask, file_sha1, is_up_to_date};
use serde::{Deserialize, Serialize};

use crate::jars::{LeavingJar, PlannedJar};
use crate::model::is_safe_jar_name;
use crate::switch::{Place, disk_name, place, same_contents};
use crate::{
    InstallPlan, InstalledMod, ModManager, ModManifest, ModRef, ModsError, Result, Target, io_err,
    now_unix,
};

/// Version of `update.json`.
const SCHEMA: u32 = 1;
const FILE: &str = "update.json";

/// How the game went with the updated mods.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum UpdateRun {
    /// It ran and ended without a crash.
    Worked,
    /// It crashed, or the mods check stopped it.
    Failed,
}

/// What an update did to one mod.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct Change {
    /// Its record before. `None`: the update added it.
    before: Option<InstalledMod>,
    /// Its record after. `None`: it was taken out.
    after: Option<InstalledMod>,
    /// The kept jar of `before`. `None` when it was not in the mods folder.
    jar: Option<String>,
}

impl Change {
    fn either(&self) -> Option<&InstalledMod> {
        self.before.as_ref().or(self.after.as_ref())
    }

    fn is_about(&self, m: &InstalledMod) -> bool {
        self.either().is_some_and(|c| c.is(m.source, &m.project_id))
    }
}

/// A jar without a record that an update put in or took out: one that the
/// user added as a file.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct OwnJar {
    /// Its name in the mods folder while it is on.
    file: String,
    title: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    version: Option<String>,
    sha1: String,
    /// The kept jar, when it was taken out. `None`: it was put in.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    jar: Option<String>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    off: bool,
}

/// A mod that an update left alone.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct Other {
    #[serde(flatten)]
    project: ModRef,
    title: String,
}

impl Other {
    fn is(&self, m: &InstalledMod) -> bool {
        m.is(self.project.source, &self.project.project_id)
    }
}

/// The last update, as it is kept.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct KeptUpdate {
    schema: u32,
    /// Unix seconds. The time of the first one when several are kept as one.
    pub since: u64,
    /// It was taken back; what is kept is the way forward again.
    #[serde(default)]
    pub undone: bool,
    /// `None` while the game has not run with it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub run: Option<UpdateRun>,
    /// The mods were put back to a time before it or after it in another
    /// way ([`ModManager::mods_put_back`]), so there is nothing to undo.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    aside: bool,
    changes: Vec<Change>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    own_jars: Vec<OwnJar>,
    others: Vec<Other>,
}

/// What going back does to one mod.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UndoStep {
    pub title: String,
    /// The version that is installed now. `None`: it was removed since.
    pub from: Option<String>,
    /// The version that comes back. `None`: the update added the mod, and
    /// it goes.
    pub to: Option<String>,
    /// The jar in the mods folder is not the one the launcher put there.
    pub changed_by_hand: bool,
    /// The jar that leaves the mods folder, if it is there.
    pub takes_out: Option<String>,
    /// The kept jar and its name in the mods folder.
    pub puts_in: Option<(PathBuf, String)>,
    /// The mod is switched off, and so is the one that comes back.
    pub off: bool,
    /// The update took the mod out for another copy of it, which goes.
    pub made_way: bool,
    now: Option<InstalledMod>,
    then: Option<InstalledMod>,
    /// It is about a jar without a record.
    own: Option<OwnJar>,
}

impl UndoStep {
    /// Address of the project's icon, if it is recorded.
    pub fn icon_url(&self) -> Option<&str> {
        let sides = [&self.then, &self.now];
        sides
            .into_iter()
            .flatten()
            .find_map(|m| m.icon_url.as_deref())
    }
}

/// What going back does, or what keeps a mod out of it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UndoPlan {
    /// See [`KeptUpdate::since`].
    pub since: u64,
    /// The update was undone, and this plan makes it again.
    pub again: bool,
    pub run: Option<UpdateRun>,
    pub steps: Vec<UndoStep>,
    /// Titles of the mods that were added since and stay.
    pub added_since: Vec<String>,
    /// Titles of the mods that were removed since, though the update did
    /// not touch them, and stay removed: their jars are gone.
    pub removed_since: Vec<String>,
    /// Mods that the update added and that stay, with the titles of those
    /// that need them now. Nobody needs one that was asked for since.
    pub still_needed: Vec<(String, Vec<String>)>,
    /// Mods that stay updated, because their old jar was missing when they
    /// were updated.
    pub not_kept: Vec<String>,
    /// What the mods that come back were picked for, when that is not the
    /// game they are put into.
    pub other_target: Option<Target>,
}

/// The jars of an update that is being made.
pub(crate) struct Keeping {
    dir: PathBuf,
    last: PathBuf,
    kept: KeptUpdate,
    /// Jars that the update writes over: the kept one and its place.
    overwritten: Vec<(PathBuf, PathBuf)>,
}

impl KeptUpdate {
    /// Read the update kept in `update_dir`, and say where its jars are.
    fn read(update_dir: &Path) -> Result<Option<(PathBuf, KeptUpdate)>> {
        let (dir, new) = (update_dir.join("last"), update_dir.join("new"));
        if !dir.exists() && new.join(FILE).is_file() {
            // An earlier run ended just before it could do this.
            finish(&new, &dir)?;
        }
        let path = dir.join(FILE);
        let bytes = match fs::read(&path) {
            Ok(bytes) => bytes,
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
            Err(e) => return Err(io_err(&path)(e)),
        };
        let bad = |message: String| ModsError::BadKeptUpdate {
            path: path.clone(),
            message,
        };
        let kept: KeptUpdate = serde_json::from_slice(&bytes).map_err(|e| bad(e.to_string()))?;
        if kept.schema != SCHEMA {
            return Err(bad(format!("its version is {}", kept.schema)));
        }
        // The names are used as paths.
        let names = kept.changes.iter().flat_map(|c| {
            let file = |m: &Option<InstalledMod>| m.as_ref().map(|m| m.file_name.clone());
            [c.jar.clone(), file(&c.before), file(&c.after)]
        });
        let own = kept.own_jars.iter();
        let names = names.chain(own.flat_map(|o| [o.jar.clone(), Some(o.file.clone()), None]));
        if let Some(name) = names.flatten().find(|n| !is_safe_jar_name(n)) {
            return Err(bad(format!("unsafe file name {name:?}")));
        }
        Ok(Some((dir, kept)))
    }

    fn write(&self, dir: &Path) -> Result<()> {
        let path = dir.join(FILE);
        let tmp = path.with_extension("json.tmp");
        let bytes = serde_json::to_vec_pretty(self).expect("kept update serializes");
        fs::write(&tmp, bytes).map_err(io_err(&tmp))?;
        fs::rename(&tmp, &path).map_err(io_err(&path))
    }

    /// Whether another update is kept together with this one: nobody would
    /// want to go back to where the game did not work, or was not tried.
    fn goes_on(&self) -> bool {
        !self.undone && !self.aside && self.run != Some(UpdateRun::Worked)
    }

    /// The names of the kept jars.
    fn jars(&self) -> impl Iterator<Item = &String> {
        let own = self.own_jars.iter().filter_map(|o| o.jar.as_ref());
        self.changes
            .iter()
            .filter_map(|c| c.jar.as_ref())
            .chain(own)
    }

    /// Note what became of a jar without a record. One that comes and goes
    /// again, or the other way round, is as it was.
    fn note_own(&mut self, own: OwnJar) {
        let undoes = |o: &OwnJar| {
            o.jar.is_some() != own.jar.is_some()
                && o.sha1 == own.sha1
                && o.file.eq_ignore_ascii_case(&own.file)
        };
        match self.own_jars.iter().position(undoes) {
            Some(i) => drop(self.own_jars.remove(i)),
            None => self.own_jars.push(own),
        }
    }
}

/// Give `to` the contents of `from`, without copying them where the file
/// system can do that. Nothing writes into a jar that lies in both places:
/// downloads replace a file instead.
fn link_or_copy(from: &Path, to: &Path) -> Result<()> {
    remove_file(to)?;
    let is_link = fs::symlink_metadata(from).is_ok_and(|m| m.is_symlink());
    if !is_link && fs::hard_link(from, to).is_ok() {
        return Ok(());
    }
    fs::copy(from, to).map(|_| ()).map_err(io_err(to))
}

fn remove_file(path: &Path) -> Result<()> {
    match fs::remove_file(path) {
        Err(e) if e.kind() != io::ErrorKind::NotFound => Err(io_err(path)(e)),
        _ => Ok(()),
    }
}

fn empty_dir(dir: &Path) -> Result<()> {
    match fs::remove_dir_all(dir) {
        Err(e) if e.kind() != io::ErrorKind::NotFound => return Err(io_err(dir)(e)),
        _ => {}
    }
    fs::create_dir_all(dir).map_err(io_err(dir))
}

/// Make the update that was put together in `new` the one that is kept.
fn finish(new: &Path, last: &Path) -> Result<()> {
    match fs::remove_dir_all(last) {
        Err(e) if e.kind() != io::ErrorKind::NotFound => return Err(io_err(last)(e)),
        _ => {}
    }
    fs::rename(new, last).map_err(io_err(last))
}

/// Whether `path` holds what the record says about `m`. A jar without a
/// known checksum counts as such.
fn is_as_recorded(path: &Path, m: &InstalledMod) -> bool {
    is_up_to_date(&DownloadTask::new("", path).sha1(m.sha1.clone()))
}

impl Keeping {
    /// Keep the update, which is about to be recorded. `installed` are the
    /// new entries and `jars` those without one. Puts back what the update
    /// wrote over when this fails.
    pub(crate) fn finish(mut self, installed: &[InstalledMod], jars: &[PlannedJar]) -> Result<()> {
        let result = self.try_finish(installed, jars);
        if result.is_err() {
            self.give_up();
        }
        result
    }

    fn try_finish(&mut self, installed: &[InstalledMod], jars: &[PlannedJar]) -> Result<()> {
        for jar in jars {
            self.kept.note_own(OwnJar {
                file: jar.file_name.clone(),
                title: jar.title.clone(),
                version: jar.version.clone(),
                sha1: jar.sha1.clone(),
                jar: None,
                off: false,
            });
        }
        for m in installed {
            if let Some(c) = self.kept.changes.iter_mut().find(|c| c.is_about(m)) {
                c.after = Some(m.clone());
            } else if !self.kept.others.iter().any(|o| o.is(m)) {
                // Not one that was downloaded again in the same version.
                self.kept.changes.push(Change {
                    before: None,
                    after: Some(m.clone()),
                    jar: None,
                });
            }
        }
        // Two updates can lead back to where the first began.
        self.kept.changes.retain(|c| match (&c.before, &c.after) {
            (Some(b), Some(a)) => b.version_id != a.version_id,
            (None, None) => false,
            _ => true,
        });
        self.kept.write(&self.dir)?;
        finish(&self.dir, &self.last)?;
        // Versions that came and went between the updates kept as one.
        for (jar, _) in &self.overwritten {
            let name = jar.file_name().and_then(|n| n.to_str());
            if !self.kept.jars().any(|jar| Some(jar.as_str()) == name) {
                if let Some(name) = name {
                    let _ = fs::remove_file(self.last.join(name));
                }
            }
        }
        Ok(())
    }

    /// The update failed: put back the jars it wrote over.
    pub(crate) fn give_up(self) {
        for (kept, place) in &self.overwritten {
            let _ = link_or_copy(kept, place);
        }
        let _ = fs::remove_dir_all(&self.dir);
    }
}

impl ModManager {
    /// Keep the jars that updates take out in `dir`, so that the last
    /// update can be undone. Without it nothing is kept.
    pub fn with_update_dir(mut self, dir: impl Into<PathBuf>) -> Self {
        self.update_dir = Some(dir.into());
        self
    }

    /// Before `plan` changes the mods folder: keep the jars it replaces.
    /// `None` when it replaces no mod with another version or copy, or when
    /// no place to keep them is set.
    pub(crate) fn keep_replaced(
        &self,
        plan: &InstallPlan,
        manifest: &ModManifest,
    ) -> Result<Option<Keeping>> {
        let replaced: Vec<&InstalledMod> = plan
            .mods
            .iter()
            .filter_map(|m| {
                let old = manifest.get(m.version.source, &m.version.project_id)?;
                (old.version_id != m.version.id).then_some(old)
            })
            .collect();
        // Those that leave have a record, or are the user's own.
        let recorded = |file: &str| {
            let mut mods = manifest.mods.iter();
            mods.find(|m| m.file_name.eq_ignore_ascii_case(file))
        };
        let left: Vec<&InstalledMod> = plan
            .leaving
            .iter()
            .filter_map(|l| recorded(&l.file))
            .filter(|m| !replaced.iter().any(|r| r.is(m.source, &m.project_id)))
            .collect();
        let own: Vec<&LeavingJar> = plan
            .leaving
            .iter()
            .filter(|l| recorded(&l.file).is_none())
            .collect();
        let nothing = replaced.is_empty() && plan.leaving.is_empty();
        let Some(update_dir) = self.update_dir.as_ref().filter(|_| !nothing) else {
            return Ok(None);
        };
        let replaced: Vec<&InstalledMod> = replaced.into_iter().chain(left.clone()).collect();
        let (dir, last) = (update_dir.join("new"), update_dir.join("last"));
        // One that cannot be read is given up for the new one.
        let earlier = KeptUpdate::read(update_dir)
            .ok()
            .flatten()
            .filter(|(_, kept)| kept.goes_on());
        empty_dir(&dir)?;
        let mut kept = match &earlier {
            Some((_, kept)) => KeptUpdate {
                run: None,
                ..kept.clone()
            },
            None => KeptUpdate {
                schema: SCHEMA,
                since: now_unix(),
                undone: false,
                run: None,
                aside: false,
                changes: Vec::new(),
                own_jars: Vec::new(),
                others: others(manifest, &replaced),
            },
        };
        let mut overwritten = Vec::new();
        let result = (|| -> Result<()> {
            if let Some((from, _)) = &earlier {
                for jar in kept.jars() {
                    link_or_copy(&from.join(jar), &dir.join(jar))?;
                }
            }
            for old in replaced {
                let place = self.mods_dir().join(old.disk_name());
                let known = kept.changes.iter().any(|c| c.is_about(old));
                let jar = if place.is_file() {
                    let jar = format!("{}.jar", free_number(&dir));
                    link_or_copy(&place, &dir.join(&jar))?;
                    overwritten.push((dir.join(&jar), place));
                    Some(jar)
                } else {
                    None
                };
                if !known {
                    kept.others.retain(|o| !o.is(old));
                    kept.changes.push(Change {
                        before: Some(old.clone()),
                        after: None,
                        jar,
                    });
                }
            }
            for old in left {
                let mut changes = kept.changes.iter_mut();
                if let Some(c) = changes.find(|c| c.is_about(old)) {
                    c.after = None;
                }
            }
            for old in own {
                let place = self.mods_dir().join(old.disk_name());
                let jar = format!("{}.jar", free_number(&dir));
                link_or_copy(&place, &dir.join(&jar))?;
                overwritten.push((dir.join(&jar), place.clone()));
                kept.note_own(OwnJar {
                    file: old.file.clone(),
                    title: old.title.clone(),
                    version: old.version.clone(),
                    sha1: file_sha1(&place).map_err(io_err(&place))?,
                    jar: Some(jar),
                    off: old.off,
                });
            }
            Ok(())
        })();
        if let Err(e) = result {
            let _ = fs::remove_dir_all(&dir);
            return Err(e);
        }
        Ok(Some(Keeping {
            dir,
            last,
            kept,
            overwritten,
        }))
    }

    /// The last update, if it is kept.
    pub fn kept_update(&self) -> Result<Option<KeptUpdate>> {
        match &self.update_dir {
            Some(dir) => Ok(KeptUpdate::read(dir)?.map(|(_, kept)| kept)),
            None => Ok(None),
        }
    }

    /// Say how the game went with the mods as they are now. Once an update
    /// has worked, later crashes do not count against it.
    pub fn update_ran(&self, run: UpdateRun) -> Result<()> {
        let Some(dir) = &self.update_dir else {
            return Ok(());
        };
        match KeptUpdate::read(dir)? {
            Some((dir, mut kept)) if kept.goes_on() && kept.run != Some(run) => {
                kept.run = Some(run);
                kept.write(&dir)
            }
            _ => Ok(()),
        }
    }

    /// The mods folder and its record were put back as they were at another
    /// time, not by [`Self::undo`]. The kept update is set aside unless a
    /// mod is as that update left it: undoing it would lead to mods from
    /// another time again. It counts again once such a mod is back.
    pub fn mods_put_back(&self) -> Result<()> {
        let Some(dir) = &self.update_dir else {
            return Ok(());
        };
        let Some((dir, mut kept)) = KeptUpdate::read(dir)? else {
            return Ok(());
        };
        let manifest = self.manifest()?;
        let dir_of_mods = self.mods_dir();
        let is_there = |o: &OwnJar| o.jar.is_none() && self.has_own(&dir_of_mods, o);
        // A mod that the update left at a version.
        let aside = !kept.changes.iter().any(|c| {
            c.after.as_ref().is_some_and(|after| {
                manifest
                    .get(after.source, &after.project_id)
                    .is_some_and(|now| now.version_id == after.version_id)
            })
        }) && !kept.own_jars.iter().any(is_there);
        if aside == kept.aside {
            return Ok(());
        }
        kept.aside = aside;
        kept.write(&dir)
    }

    /// What [`Self::undo`] would do. `None` when no update is kept, or when
    /// the mods are already as they were before it.
    pub fn plan_undo(&self) -> Result<Option<UndoPlan>> {
        let Some(dir) = &self.update_dir else {
            return Ok(None);
        };
        let kept = KeptUpdate::read(dir)?.filter(|(_, kept)| !kept.aside);
        let Some((dir, kept)) = kept else {
            return Ok(None);
        };
        let manifest = self.manifest()?;
        let mods_dir = self.mods_dir();
        let mut plan = UndoPlan {
            since: kept.since,
            again: kept.undone,
            run: kept.run,
            steps: Vec::new(),
            added_since: Vec::new(),
            removed_since: Vec::new(),
            still_needed: Vec::new(),
            not_kept: Vec::new(),
            other_target: None,
        };
        for change in &kept.changes {
            let Some(either) = change.either() else {
                continue;
            };
            let now = manifest.get(either.source, &either.project_id);
            let then = change.before.as_ref();
            if now.map(|m| &m.version_id) == then.map(|m| &m.version_id) {
                continue;
            }
            // Without its record, a jar that is still there counts as added
            // by hand: it stays, and the old one beside it would be a second
            // copy of the mod.
            let left = |m: &InstalledMod| place(&mods_dir, &m.file_name) != Place::Missing;
            if now.is_none() && change.after.as_ref().is_some_and(left) {
                continue;
            }
            let puts_in = match (then, &change.jar) {
                (Some(then), Some(jar)) => Some((dir.join(jar), then.file_name.clone())),
                (Some(then), None) => {
                    plan.not_kept.push(then.title.clone());
                    continue;
                }
                (None, _) => None,
            };
            let place = now.map(|m| mods_dir.join(m.disk_name()));
            let there = place.as_ref().is_some_and(|p| p.is_file());
            plan.steps.push(UndoStep {
                title: either.title.clone(),
                from: now.map(|m| m.version_number.clone()),
                to: then.map(|m| m.version_number.clone()),
                changed_by_hand: there
                    && now
                        .zip(place.as_ref())
                        .is_some_and(|(m, p)| !is_as_recorded(p, m)),
                takes_out: now.filter(|_| there).map(|m| m.file_name.clone()),
                puts_in,
                off: now.is_some_and(|m| m.off),
                made_way: now.is_none() && change.after.is_none(),
                now: now.cloned(),
                then: then.cloned(),
                own: None,
            });
        }
        for own in &kept.own_jars {
            let there = self.has_own(&mods_dir, own);
            let place = place(&mods_dir, &own.file);
            let step = |from, to| UndoStep {
                title: own.title.clone(),
                from,
                to,
                changed_by_hand: false,
                takes_out: None,
                puts_in: None,
                off: own.off,
                made_way: own.jar.is_some(),
                now: None,
                then: None,
                own: Some(own.clone()),
            };
            let version = Some(own.version.clone().unwrap_or_else(|| own.file.clone()));
            match &own.jar {
                None if place != Place::Missing => plan.steps.push(UndoStep {
                    changed_by_hand: !there,
                    takes_out: Some(own.file.clone()),
                    off: place == Place::Off,
                    ..step(version, None)
                }),
                Some(jar) if !there => plan.steps.push(UndoStep {
                    puts_in: Some((dir.join(jar), own.file.clone())),
                    ..step(None, version)
                }),
                _ => {}
            }
        }
        keep_needed(&mut plan, &kept, &manifest);
        for m in &manifest.mods {
            let known =
                kept.changes.iter().any(|c| c.is_about(m)) || kept.others.iter().any(|o| o.is(m));
            if !known {
                plan.added_since.push(m.title.clone());
            }
        }
        for o in &kept.others {
            if !manifest.mods.iter().any(|m| o.is(m)) {
                plan.removed_since.push(o.title.clone());
            }
        }
        plan.other_target = plan
            .steps
            .iter()
            .filter_map(|s| s.then.as_ref())
            .map(|m| &m.target)
            .find(|t| **t != self.target)
            .cloned();
        Ok((!plan.steps.is_empty()).then_some(plan))
    }

    /// Carry out `plan`, from [`Self::plan_undo`]. Fails without changing
    /// anything when the mods changed since it was made.
    pub fn undo(&self, plan: &UndoPlan) -> Result<()> {
        let Some(update_dir) = &self.update_dir else {
            return Err(ModsError::NothingToUndo);
        };
        let current = self.plan_undo()?.ok_or(ModsError::NothingToUndo)?;
        if current != *plan {
            return Err(ModsError::ChangedMeanwhile);
        }
        self.check_places(plan)?;
        let mut manifest = self.manifest()?;
        let (last, new) = (update_dir.join("last"), update_dir.join("new"));
        let mods_dir = self.mods_dir();
        fs::create_dir_all(&mods_dir).map_err(io_err(&mods_dir))?;
        empty_dir(&new)?;

        let mut back = KeptUpdate {
            schema: SCHEMA,
            since: plan.since,
            undone: !plan.again,
            run: None,
            aside: false,
            changes: Vec::new(),
            own_jars: Vec::new(),
            others: others(&manifest, &[]),
        };
        for step in &plan.steps {
            if let Some(m) = step.now.as_ref().or(step.then.as_ref()) {
                back.others.retain(|o| !o.is(m));
            }
        }
        // First everything that can fail for want of space or rights.
        let parts: Vec<Option<(PathBuf, PathBuf)>> = plan
            .steps
            .iter()
            .map(|s| {
                let (kept, name) = s.puts_in.as_ref()?;
                let part = mods_dir.join(format!("{name}.ferrite-part"));
                Some((kept.clone(), part))
            })
            .collect();
        let prepared = (|| -> Result<()> {
            for (i, step) in plan.steps.iter().enumerate() {
                let jar = match &step.takes_out {
                    Some(name) => {
                        let jar = format!("{i}.jar");
                        link_or_copy(&mods_dir.join(disk_name(name, step.off)), &new.join(&jar))?;
                        Some(jar)
                    }
                    None => None,
                };
                match &step.own {
                    Some(own) => back.own_jars.push(OwnJar {
                        // Someone may have put another one there.
                        sha1: match &jar {
                            Some(jar) => {
                                let path = new.join(jar);
                                file_sha1(&path).map_err(io_err(&path))?
                            }
                            None => own.sha1.clone(),
                        },
                        jar,
                        off: step.off,
                        ..own.clone()
                    }),
                    None => back.changes.push(Change {
                        before: step.now.clone(),
                        after: step.then.clone(),
                        jar,
                    }),
                }
                if let Some((kept, part)) = &parts[i] {
                    link_or_copy(kept, part)?;
                }
            }
            Ok(())
        })();
        let moved = prepared.and_then(|()| {
            for step in &plan.steps {
                if let Some(name) = &step.takes_out {
                    remove_file(&mods_dir.join(disk_name(name, step.off)))?;
                }
            }
            for (step, part) in plan.steps.iter().zip(&parts) {
                if let (Some((_, name)), Some((_, part))) = (&step.puts_in, part) {
                    let place = mods_dir.join(disk_name(name, step.off));
                    fs::rename(part, &place).map_err(io_err(&place))?;
                }
            }
            for step in &plan.steps {
                match (&step.now, &step.then) {
                    (_, Some(then)) => {
                        let mut entry = then.clone();
                        entry.explicit |= step.now.as_ref().is_some_and(|m| m.explicit);
                        let pack = step.now.as_ref().and_then(|m| m.pack.clone());
                        entry.pack = pack.or(entry.pack);
                        manifest.upsert(entry);
                    }
                    (Some(now), None) => {
                        manifest.remove(now.source, &now.project_id);
                    }
                    (None, None) => {}
                }
            }
            self.save_manifest(&manifest)
        });
        if let Err(e) = moved {
            for (step, part) in plan.steps.iter().zip(&parts) {
                if let (Some((_, name)), Some((_, part))) = (&step.puts_in, part) {
                    // Placed, or not yet.
                    if fs::remove_file(part).is_err() {
                        let _ = fs::remove_file(mods_dir.join(disk_name(name, step.off)));
                    }
                }
            }
            for (i, step) in plan.steps.iter().enumerate() {
                if let Some(name) = &step.takes_out {
                    let place = mods_dir.join(disk_name(name, step.off));
                    let _ = link_or_copy(&new.join(format!("{i}.jar")), &place);
                }
            }
            let _ = fs::remove_dir_all(&new);
            return Err(e);
        }
        // The mods are back; only the way forward again could be missing.
        if back.write(&new).is_ok() {
            let _ = finish(&new, &last);
        }
        Ok(())
    }

    /// Whether the jar without a record is in the mods folder as it was put
    /// in or taken out.
    fn has_own(&self, mods_dir: &Path, own: &OwnJar) -> bool {
        let off = place(mods_dir, &own.file) == Place::Off;
        let path = mods_dir.join(disk_name(&own.file, off));
        file_sha1(&path).is_ok_and(|sha1| sha1 == own.sha1)
    }

    /// The names of the jars that come back are free, or taken by the very
    /// same file.
    fn check_places(&self, plan: &UndoPlan) -> Result<()> {
        for step in &plan.steps {
            let Some((kept, name)) = &step.puts_in else {
                continue;
            };
            let leaves = plan.steps.iter().any(|s| {
                s.takes_out
                    .as_ref()
                    .is_some_and(|n| n.eq_ignore_ascii_case(name))
            });
            let there = [false, true]
                .map(|off| self.mods_dir().join(disk_name(name, off)))
                .into_iter()
                .find(|p| p.exists());
            if !leaves && there.is_some_and(|there| !same_contents(kept, &there)) {
                return Err(ModsError::FileConflict {
                    file_name: name.clone(),
                    owner: "not the one from before the update".into(),
                });
            }
        }
        Ok(())
    }
}

/// The mods of `manifest` besides those of `except`.
fn others(manifest: &ModManifest, except: &[&InstalledMod]) -> Vec<Other> {
    let rest = |m: &&InstalledMod| !except.iter().any(|e| e.is(m.source, &m.project_id));
    manifest
        .mods
        .iter()
        .filter(rest)
        .map(|m| Other {
            project: ModRef::new(m.source, m.project_id.clone()),
            title: m.title.clone(),
        })
        .collect()
}

/// A number that no jar in `dir` has.
fn free_number(dir: &Path) -> usize {
    (0..)
        .find(|n| !dir.join(format!("{n}.jar")).exists())
        .unwrap_or_default()
}

/// Leave mods in that the update added and that are needed otherwise now.
fn keep_needed(plan: &mut UndoPlan, kept: &KeptUpdate, manifest: &ModManifest) {
    loop {
        let mut after = manifest.clone();
        for step in &plan.steps {
            match (&step.now, &step.then) {
                (_, Some(then)) => {
                    after.upsert(then.clone());
                }
                (Some(now), None) => {
                    after.remove(now.source, &now.project_id);
                }
                (None, None) => {}
            }
        }
        let stays = plan.steps.iter().position(|step| {
            let (Some(now), None) = (&step.now, &step.then) else {
                return false;
            };
            let asked_for = now.explicit
                && kept
                    .changes
                    .iter()
                    .filter(|c| c.is_about(now))
                    .any(|c| c.after.as_ref().is_some_and(|a| !a.explicit));
            asked_for || !after.dependents(now.source, &now.project_id).is_empty()
        });
        let Some(i) = stays else { return };
        let step = plan.steps.remove(i);
        let now = step.now.as_ref().expect("it is installed");
        let by = after
            .dependents(now.source, &now.project_id)
            .into_iter()
            .map(|m| m.title.clone())
            .collect();
        plan.still_needed.push((step.title, by));
    }
}
