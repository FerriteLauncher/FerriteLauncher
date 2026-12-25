//! Switching mods off and on again.
//!
//! A mod that is off stays in the `mods` folder under the name of its jar
//! with [`OFF_SUFFIX`] behind it, which the loaders pass over. Other
//! launchers do the same, so a mod that one of them switched off is off
//! here too, and the other way round. Nothing else says that a mod is off:
//! the name of the file is the only record, so the two cannot disagree, and
//! a git history of the folder brings the state back with the files.
//!
//! [`ModManager::plan_switch`] says which other mods it matters to: those
//! that need a mod that goes off, and those that a mod that goes on needs.
//! [`ModManager::switch`] renames the files, all or none.

use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::Path;

use crate::model::{InstalledMod, is_safe_jar_name};
use crate::scan::{IndexedJar, ModIndex, builtin_ids, is_mod_file_name, scan_dir};
use crate::{ModManager, ModManifest, ModsError, Result, io_err};

/// What the name of a jar ends with while the mod is off.
pub const OFF_SUFFIX: &str = ".disabled";

/// The name `file` has while the mod is off.
pub fn off_name(file: &str) -> String {
    format!("{file}{OFF_SUFFIX}")
}

/// `x.jar` for the name of a mod that is off, `x.jar.disabled`.
pub fn jar_of_off_name(name: &str) -> Option<&str> {
    name.strip_suffix(OFF_SUFFIX)
        .filter(|n| is_mod_file_name(n))
}

/// The name of the jar `file` in the folder: as it is, or as that of a mod
/// that is off.
pub fn disk_name(file: &str, off: bool) -> String {
    if off { off_name(file) } else { file.to_owned() }
}

/// Where the jar of a mod is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Place {
    On,
    Off,
    Missing,
}

/// Where the jar `file` is in the mods folder `dir`. One that is there
/// twice is on: the loader loads it.
pub fn place(dir: &Path, file: &str) -> Place {
    if dir.join(file).is_file() {
        Place::On
    } else if dir.join(off_name(file)).is_file() {
        Place::Off
    } else {
        Place::Missing
    }
}

/// Another mod that a switch matters to.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Affected {
    /// The name of its jar while it is on.
    pub file: String,
    pub title: String,
    /// Titles of the mods it needs, or that need it.
    pub because: Vec<String>,
}

/// What switching mods off or on means for the others.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SwitchPlan {
    pub on: bool,
    /// The jars that change, by their names while they are on.
    pub files: Vec<String>,
    /// Switching off: the mods that are on and need one of them, those that
    /// need such a mod included. Switching on: the mods that are off and
    /// that one of them needs, with what those need.
    pub also: Vec<Affected>,
    /// Switching on: mod ids that are needed and that no jar has, with the
    /// title of the mod that needs each.
    pub missing: Vec<(String, String)>,
}

impl SwitchPlan {
    /// Nobody has to be asked.
    pub fn is_plain(&self) -> bool {
        self.also.is_empty()
    }

    /// The jars of the plan and those of [`Self::also`].
    pub fn all_files(&self) -> Vec<String> {
        let also = self.also.iter().map(|a| a.file.clone());
        self.files.iter().cloned().chain(also).collect()
    }
}

fn key(file: &str) -> String {
    file.to_ascii_lowercase()
}

/// Which jars need which, as far as the jars and the record say.
pub(crate) struct Needs<'a> {
    jars: Vec<&'a IndexedJar>,
    /// Jars that provide a mod id, by place in `jars`.
    providers: HashMap<&'a str, Vec<usize>>,
    /// For each jar what it needs: a mod id, or the jar of a project.
    needs: Vec<Vec<Need<'a>>>,
    titles: Vec<String>,
}

enum Need<'a> {
    Id(&'a str),
    /// What only the source of the mod says.
    Jar(usize),
}

impl<'a> Needs<'a> {
    pub(crate) fn new(index: &'a ModIndex, manifest: &ModManifest, builtin: &[&str]) -> Self {
        let jars: Vec<&IndexedJar> = index.jars().iter().chain(index.off_jars()).collect();
        let mut providers: HashMap<&str, Vec<usize>> = HashMap::new();
        let mut by_file: HashMap<String, usize> = HashMap::new();
        for (i, j) in jars.iter().enumerate() {
            by_file.insert(key(&j.file), i);
            for id in j.jar.ids() {
                let list = providers.entry(id).or_default();
                if list.last() != Some(&i) {
                    list.push(i);
                }
            }
        }
        let recorded: HashMap<String, &InstalledMod> = manifest
            .mods
            .iter()
            .map(|m| (key(&m.file_name), m))
            .collect();
        let titles = jars.iter().map(|j| title(j, &recorded)).collect();
        let needs = jars
            .iter()
            .map(|j| {
                let mut out: Vec<Need> = Vec::new();
                for r in &j.jar.requires {
                    if !builtin.contains(&r.id.as_str()) {
                        out.push(Need::Id(&r.id));
                    }
                }
                let Some(m) = recorded.get(&key(&j.file)) else {
                    return out;
                };
                let named = manifest
                    .mods
                    .iter()
                    .filter(|d| m.depends_on(d.source, &d.project_id))
                    .filter(|d| !d.is(m.source, &m.project_id));
                out.extend(
                    named
                        .filter_map(|d| by_file.get(&key(&d.file_name)))
                        .map(|&i| Need::Jar(i)),
                );
                out
            })
            .collect();
        Self {
            jars,
            providers,
            needs,
            titles,
        }
    }

    /// The jars that could meet `need`.
    fn meets(&self, need: &Need<'a>) -> Vec<usize> {
        match need {
            Need::Id(id) => self.providers.get(id).cloned().unwrap_or_default(),
            Need::Jar(i) => {
                // The same mod from elsewhere, or bundled in another, does.
                let mut out = vec![*i];
                for m in &self.jars[*i].jar.mods {
                    out.extend(self.providers.get(m.id.as_str()).into_iter().flatten());
                }
                out
            }
        }
    }

    fn find(&self, file: &str) -> Option<usize> {
        self.jars
            .iter()
            .position(|j| j.file.eq_ignore_ascii_case(file))
    }

    /// The jars among `candidates` that are needed by one outside of them
    /// that is on, those they need themselves included, each with the titles
    /// of those that need it. `is_on` are the jars that are on.
    pub(crate) fn needed_by_others(
        &self,
        candidates: &HashSet<String>,
        is_on: &dyn Fn(&str) -> bool,
    ) -> Vec<Affected> {
        let on: Vec<bool> = self.jars.iter().map(|j| is_on(&j.file)).collect();
        let inside: Vec<bool> = self
            .jars
            .iter()
            .map(|j| candidates.contains(&key(&j.file)))
            .collect();
        let mut out: Vec<Affected> = Vec::new();
        let mut open: Vec<usize> = (0..self.jars.len())
            .filter(|&i| on[i] && !inside[i])
            .collect();
        while let Some(i) = open.pop() {
            for need in &self.needs[i] {
                let found = self.meets(need);
                if found.iter().any(|&p| on[p] && !inside[p]) {
                    continue;
                }
                let Some(&p) = found.iter().find(|&&p| on[p] && p != i) else {
                    continue;
                };
                let file = &self.jars[p].file;
                let because = self.titles[i].clone();
                match out.iter_mut().find(|a| &a.file == file) {
                    Some(a) if a.because.contains(&because) => {}
                    Some(a) => a.because.push(because),
                    None => {
                        out.push(Affected {
                            file: file.clone(),
                            title: self.titles[p].clone(),
                            because: vec![because],
                        });
                        open.push(p);
                    }
                }
            }
        }
        out.sort_by_key(|a| a.title.to_lowercase());
        out
    }

    fn plan(&self, files: Vec<String>, on: bool, now_on: &dyn Fn(&str) -> bool) -> SwitchPlan {
        let mut state: Vec<bool> = self.jars.iter().map(|j| now_on(&j.file)).collect();
        let before = state.clone();
        let mut open: Vec<usize> = files.iter().filter_map(|f| self.find(f)).collect();
        let asked: HashSet<usize> = open.iter().copied().collect();
        for &i in &open {
            state[i] = on;
        }
        let mut also: Vec<(usize, Vec<String>)> = Vec::new();
        let mut missing: Vec<(String, String)> = Vec::new();
        if on {
            while let Some(i) = open.pop() {
                for need in &self.needs[i] {
                    let found = self.meets(need);
                    if found.iter().any(|&p| before[p] || asked.contains(&p)) {
                        continue;
                    }
                    let title = self.titles[i].clone();
                    match found.first() {
                        Some(&p) => match also.iter_mut().find(|(k, _)| *k == p) {
                            Some((_, because)) if because.contains(&title) => {}
                            Some((_, because)) => because.push(title),
                            None => {
                                also.push((p, vec![title]));
                                state[p] = true;
                                open.push(p);
                            }
                        },
                        None => {
                            if let Need::Id(id) = need {
                                let entry = ((*id).to_owned(), title);
                                if !missing.contains(&entry) {
                                    missing.push(entry);
                                }
                            }
                        }
                    }
                }
            }
        } else {
            loop {
                let mut changed = false;
                for i in 0..self.jars.len() {
                    if !state[i] {
                        continue;
                    }
                    let mut because: Vec<String> = Vec::new();
                    for need in &self.needs[i] {
                        let found = self.meets(need);
                        if found.iter().any(|&p| state[p]) {
                            continue;
                        }
                        // What it had to do without before is nothing new.
                        if let Some(&p) = found.iter().find(|&&p| before[p]) {
                            if !because.contains(&self.titles[p]) {
                                because.push(self.titles[p].clone());
                            }
                        }
                    }
                    if !because.is_empty() {
                        also.push((i, because));
                        state[i] = false;
                        changed = true;
                    }
                }
                if !changed {
                    break;
                }
            }
        }
        let mut also: Vec<Affected> = also
            .into_iter()
            .map(|(i, because)| Affected {
                file: self.jars[i].file.clone(),
                title: self.titles[i].clone(),
                because,
            })
            .collect();
        also.sort_by_key(|a| a.title.to_lowercase());
        SwitchPlan {
            on,
            files,
            also,
            missing,
        }
    }
}

/// What a jar is called: as the record says, or as the jar does.
fn title(jar: &IndexedJar, recorded: &HashMap<String, &InstalledMod>) -> String {
    if let Some(m) = recorded.get(&key(&jar.file)) {
        return m.title.clone();
    }
    let own = jar.jar.mods.first();
    own.and_then(|m| m.name.clone())
        .unwrap_or_else(|| jar.file.clone())
}

impl ModManager {
    /// What switching the jars `files` (by their names while they are on)
    /// means for the other mods. Jars that are so already, or not there, are
    /// left out of the plan.
    pub fn plan_switch(&self, files: &[String], on: bool) -> Result<SwitchPlan> {
        let dir = self.mods_dir();
        let from = if on { Place::Off } else { Place::On };
        let mut changing: Vec<String> = Vec::new();
        for f in files {
            if place(&dir, f) == from && !changing.contains(f) {
                changing.push(f.clone());
            }
        }
        let loader = self.target().loader;
        let (index, _) = scan_dir(&dir, loader).map_err(io_err(&dir))?;
        let manifest = self.manifest()?;
        let needs = Needs::new(&index, &manifest, builtin_ids(loader));
        let is_on = |f: &str| index.get(f).is_some();
        Ok(needs.plan(changing, on, &is_on))
    }

    /// The jars among `files` that have to stay on for mods outside of them,
    /// with the titles of the mods that need them.
    pub fn needed_outside(&self, files: &[String]) -> Result<Vec<Affected>> {
        let dir = self.mods_dir();
        let loader = self.target().loader;
        let (index, _) = scan_dir(&dir, loader).map_err(io_err(&dir))?;
        let manifest = self.manifest()?;
        let needs = Needs::new(&index, &manifest, builtin_ids(loader));
        let inside = files.iter().map(|f| key(f)).collect();
        Ok(needs.needed_by_others(&inside, &|f| index.get(f).is_some()))
    }

    /// Switch the jars `files` (by their names while they are on) off or on.
    /// All or none: when one cannot be, the others are as before. Returns
    /// those that changed.
    pub fn switch(&self, files: &[String], on: bool) -> Result<Vec<String>> {
        let dir = self.mods_dir();
        let mut done: Vec<String> = Vec::new();
        for file in files {
            match switch_one(&dir, file, on) {
                Ok(true) => done.push(file.clone()),
                Ok(false) => {}
                Err(e) => {
                    for file in &done {
                        let _ = switch_one(&dir, file, !on);
                    }
                    return Err(e);
                }
            }
        }
        Ok(done)
    }
}

/// Rename the jar `file` in `dir`. `false` when it is so already or not
/// there.
fn switch_one(dir: &Path, file: &str, on: bool) -> Result<bool> {
    if !is_safe_jar_name(file) {
        return Err(ModsError::UnsafeFileName {
            title: file.to_owned(),
            file_name: file.to_owned(),
        });
    }
    let (from, to) = (
        dir.join(disk_name(file, on)),
        dir.join(disk_name(file, !on)),
    );
    if !from.is_file() {
        return Ok(false);
    }
    if to.exists() {
        if on {
            // The jar is there twice, and the loader loads the other one.
            return Ok(false);
        }
        // Left behind by hand; of two different files none is thrown away.
        if !same_contents(&from, &to) {
            return Err(ModsError::FileConflict {
                file_name: off_name(file),
                owner: "another file with that name".into(),
            });
        }
        fs::remove_file(&to).map_err(io_err(&to))?;
    }
    fs::rename(&from, &to).map_err(io_err(&from))?;
    Ok(true)
}

pub(crate) fn same_contents(a: &Path, b: &Path) -> bool {
    match (fs::read(a), fs::read(b)) {
        (Ok(a), Ok(b)) => a == b,
        _ => false,
    }
}
