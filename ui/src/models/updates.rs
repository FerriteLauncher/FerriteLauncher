//! Which mods and modpacks have a newer version, for each mods folder, and
//! what the user is about to do with that. The sources are asked in the
//! background when a list of mods shows and the last answer is no longer
//! fresh, or when the user says so.

use std::collections::HashMap;
use std::time::{Duration, Instant};

use ferrite_app::Problem;
use ferrite_app::flows::modpack::mods_of;
use ferrite_app::flows::mods::{FoundUpdates, InstalledMods, is_downloadable};
use ferrite_launcher::{
    InstalledMod, LauncherError, ModSource, ModVersion, PackRuns, Profile, ShownVersions, Target,
    Update,
};
use gpui::{App, Context, Entity, Subscription};

use crate::background;
use crate::models::jobs::{Job, JobState};
use crate::state::AppState;

/// How old an answer may be before showing the list asks again.
const FRESH: Duration = Duration::from_secs(30 * 60);

/// A folder: the id of a profile, and whether its server's is meant.
type Folder = (String, bool);

fn folder(id: &str, runs: PackRuns) -> Folder {
    (id.to_owned(), runs == PackRuns::Server)
}

/// What the sources were asked for.
type Asked = (Target, ShownVersions);

/// Something that has a version.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum Item {
    Mod(ModSource, String),
    /// The modpack with this key.
    Pack(String),
}

impl Item {
    pub fn of(m: &InstalledMod) -> Self {
        Item::Mod(m.source, m.project_id.clone())
    }
}

/// What is being prepared.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Preparing {
    /// The updates of these mods.
    Mods(Vec<Item>),
    AllMods,
}

/// How long the list may still show that a version has changed.
pub const JUST: Duration = Duration::from_secs(2);

/// Something got another version.
#[derive(Debug, Clone)]
pub struct Changed {
    pub from: String,
    /// The version that it got was shown below that one.
    pub from_below: bool,
    /// No two changes have the same.
    pub nth: usize,
    at: Instant,
}

/// Versions that a job puts in place.
struct Work {
    to: HashMap<Item, String>,
    /// How much of it was there before.
    fetched: f32,
    job: Entity<Job>,
    _watch: Subscription,
}

/// How far something is on its way to another version.
#[derive(Debug, Clone, PartialEq)]
pub struct OnItsWay {
    /// `None` for the newer version that was found.
    pub to: Option<String>,
    /// From 0 to 1.
    pub part: f32,
}

/// The version of everything in a folder.
fn versions(list: &InstalledMods) -> impl Iterator<Item = (Item, &str)> {
    let mods = list.rows.iter().map(|r| {
        let m = &r.installed;
        (Item::of(m), m.version_number.as_str())
    });
    let packs = list.packs.iter().map(|p| {
        let version = p.record.version.as_deref();
        (Item::Pack(p.key.clone()), version.unwrap_or_default())
    });
    mods.chain(packs)
}

#[derive(Default)]
pub struct Entry {
    pub found: FoundUpdates,
    /// The mods as they were read last.
    list: Option<InstalledMods>,
    answered: Option<(Asked, Instant)>,
    asking: Option<Asked>,
    /// The user asked, and wants to know what came out.
    by_user: bool,
    /// Whether the list of what was found is open.
    pub open: bool,
    /// The user has seen what was found and wants no more of it.
    pub dismissed: bool,
    pub preparing: Option<Preparing>,
    /// How much of what is prepared was downloaded, from 0 to 1.
    pub fetched: f32,
    pub problem: Option<Problem>,
    /// Mods whose updates the user asked for while others are being made.
    pub waiting: Vec<Item>,
    work: Option<Work>,
    changed: HashMap<Item, Changed>,
    nth: usize,
}

impl Entry {
    /// The installed mod of a project.
    pub fn installed(&self, source: ModSource, project_id: &str) -> Option<&InstalledMod> {
        let mut rows = self.list.iter().flat_map(|l| &l.rows);
        let row = rows.find(|r| r.installed.is(source, project_id));
        row.map(|r| &r.installed)
    }

    /// The installed mod in the jar `file`.
    pub fn of_file(&self, file: &str) -> Option<&InstalledMod> {
        let mut rows = self.list.iter().flat_map(|l| &l.rows);
        let row = rows.find(|r| r.installed.file_name.eq_ignore_ascii_case(file));
        row.map(|r| &r.installed)
    }

    /// Whether `item` is on its way to another version.
    pub fn on_its_way(&self, item: &Item, cx: &App) -> Option<OnItsWay> {
        if let Some(work) = &self.work
            && let Some(to) = work.to.get(item)
        {
            let job = work.job.read(cx);
            let part = match job.state {
                JobState::Running => {
                    let part = job.progress.fraction().unwrap_or(0.);
                    part.max(work.fetched)
                }
                // Until the list was read again.
                _ => 1.,
            };
            let to = Some(to.clone());
            return Some(OnItsWay { to, part });
        }
        let can = |u: &Update| is_downloadable(u) && Item::of(&u.installed) == *item;
        let prepared = match &self.preparing {
            Some(Preparing::Mods(some)) => some.contains(item),
            Some(Preparing::AllMods) => self.found.mods.iter().any(can),
            None => false,
        };
        if prepared {
            let part = self.fetched;
            return Some(OnItsWay { to: None, part });
        }
        let waits = self.waiting.contains(item);
        waits.then_some(OnItsWay { to: None, part: 0. })
    }

    /// What `item` was before, when it got another version just now.
    pub fn just_changed(&self, item: &Item) -> Option<&Changed> {
        let changed = self.changed.get(item);
        changed.filter(|c| c.at.elapsed() < JUST)
    }

    /// Whether something got another version just now.
    pub fn has_just_changed(&self) -> bool {
        self.changed.values().any(|c| c.at.elapsed() < JUST)
    }

    /// Whether versions are being put in place, which their rows show.
    pub fn is_working(&self) -> bool {
        self.work.is_some()
    }

    /// Whether what the user asks for now is done after something else.
    pub fn has_to_wait(&self) -> bool {
        self.preparing.is_some() || self.is_working()
    }

    /// Note what has another version in `list` than it had.
    fn compare(&mut self, list: &InstalledMods) {
        self.changed.retain(|_, c| c.at.elapsed() < JUST);
        let Some(before) = &self.list else { return };
        let before: HashMap<Item, &str> = versions(before).collect();
        for (item, version) in versions(list) {
            let Some(from) = before.get(&item).filter(|v| **v != version) else {
                continue;
            };
            let below = match &item {
                Item::Pack(key) => self.found.of_pack(key).is_some(),
                item => {
                    let mut found = self.found.mods.iter();
                    found.any(|u| Item::of(&u.installed) == *item)
                }
            };
            self.nth += 1;
            let changed = Changed {
                from: (*from).to_owned(),
                from_below: below,
                nth: self.nth,
                at: Instant::now(),
            };
            self.changed.insert(item, changed);
        }
    }

    /// The sources are being asked because the user said so.
    pub fn is_checking(&self) -> bool {
        self.by_user && self.asking.is_some()
    }

    #[cfg(test)]
    pub fn has_answer(&self) -> bool {
        self.answered.is_some() && self.asking.is_none()
    }

    /// The user asked, and this is the answer.
    pub fn is_answer(&self) -> bool {
        self.by_user && self.asking.is_none()
    }
}

#[derive(Default)]
pub struct UpdatesModel {
    entries: HashMap<Folder, Entry>,
}

impl UpdatesModel {
    pub fn get(&self, id: &str, runs: PackRuns) -> Option<&Entry> {
        self.entries.get(&folder(id, runs))
    }

    /// What the mods of a folder have to fit.
    pub fn target(&self, id: &str, runs: PackRuns) -> Option<Target> {
        let list = self.get(id, runs)?.list.as_ref()?;
        Some(list.target.clone())
    }

    /// Change the entry of a folder.
    pub fn with(
        &mut self,
        id: &str,
        runs: PackRuns,
        change: impl FnOnce(&mut Entry),
        cx: &mut Context<Self>,
    ) {
        change(self.entries.entry(folder(id, runs)).or_default());
        cx.notify();
    }

    /// The mods of a folder were read. What was found is held against them,
    /// and the sources are asked when that is too old or does not cover them.
    pub fn read(
        &mut self,
        profile: &Profile,
        runs: PackRuns,
        list: &InstalledMods,
        cx: &mut Context<Self>,
    ) {
        let entry = self.entries.entry(folder(&profile.id, runs)).or_default();
        entry.compare(list);
        if let Some(work) = &entry.work
            && !work.job.read(cx).state.is_running()
        {
            entry.work = None;
        }
        entry.found.look_at(list);
        entry.list = Some(list.clone());
        cx.notify();
        self.ask_if_old(profile, runs, cx);
    }

    /// Ask the sources unless their answer is fresh and to the question that
    /// would be asked now.
    pub fn ask_if_old(&mut self, profile: &Profile, runs: PackRuns, cx: &mut Context<Self>) {
        let shown = AppState::get(cx).settings.shown_versions;
        let Some(entry) = self.entries.get(&folder(&profile.id, runs)) else {
            return;
        };
        let Some(list) = &entry.list else { return };
        let nothing_there = list.rows.is_empty() && list.packs.is_empty();
        let now = (list.target.clone(), shown);
        let fresh = |(asked, at): &(Asked, Instant)| *asked == now && at.elapsed() < FRESH;
        let covered = entry.found.covers(list) || !entry.found.failed.is_empty();
        let answered = entry.answered.as_ref().is_some_and(fresh) && covered;
        if !nothing_there && !answered && entry.asking.as_ref() != Some(&now) {
            self.start(profile, runs, now, cx);
        }
    }

    /// Ask the sources because the user wants to know.
    pub fn check(&mut self, profile: &Profile, runs: PackRuns, cx: &mut Context<Self>) {
        let shown = AppState::get(cx).settings.shown_versions;
        let entry = self.entries.entry(folder(&profile.id, runs)).or_default();
        let Some(list) = &entry.list else { return };
        let now = (list.target.clone(), shown);
        (entry.by_user, entry.open, entry.dismissed) = (true, true, false);
        entry.problem = None;
        cx.notify();
        if entry.asking.as_ref() != Some(&now) {
            self.start(profile, runs, now, cx);
        }
    }

    fn start(&mut self, profile: &Profile, runs: PackRuns, asked: Asked, cx: &mut Context<Self>) {
        let at = folder(&profile.id, runs);
        self.entries.entry(at.clone()).or_default().asking = Some(asked.clone());
        cx.notify();
        let (services, profile) = (AppState::services(cx), profile.clone());
        let work = background::run(move || -> Result<FoundUpdates, LauncherError> {
            let launcher = services.launcher_for(&profile);
            FoundUpdates::find(&launcher, &mods_of(&launcher, &profile, runs)?)
        });
        cx.spawn(async move |this, cx| {
            let result = work.await;
            this.update(cx, |this, cx| {
                let entry = this.entries.entry(at).or_default();
                if entry.asking.as_ref() != Some(&asked) {
                    // Something else was asked since.
                    return;
                }
                entry.asking = None;
                entry.answered = Some((asked, Instant::now()));
                let problem = match result {
                    Ok(Ok(found)) => {
                        entry.dismissed &= found == entry.found;
                        entry.found = found;
                        if let Some(list) = &entry.list {
                            entry.found.look_at(list);
                        }
                        None
                    }
                    Ok(Err(e)) => Some(Problem::from_error(&e)),
                    Err(e) => Some(Problem::new(e)),
                };
                // Nobody waits for it otherwise.
                if entry.by_user {
                    entry.problem = problem;
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// `job` puts the versions `to` in place in a folder.
    pub fn work(
        &mut self,
        id: &str,
        runs: PackRuns,
        to: HashMap<Item, String>,
        job: &Entity<Job>,
        cx: &mut Context<Self>,
    ) {
        let at = folder(id, runs);
        let watch = cx.observe(job, {
            let at = at.clone();
            move |this, job, cx| this.follow(&at, &job, cx)
        });
        let entry = self.entries.entry(at.clone()).or_default();
        entry.problem = None;
        entry.work = Some(Work {
            to,
            fetched: std::mem::take(&mut entry.fetched),
            job: job.clone(),
            _watch: watch,
        });
        self.follow(&at, job, cx);
    }

    /// Where `job` is has changed.
    fn follow(&mut self, at: &Folder, job: &Entity<Job>, cx: &mut Context<Self>) {
        let entry = self.entries.entry(at.clone()).or_default();
        if entry.work.as_ref().is_none_or(|w| w.job != *job) {
            return;
        }
        match &job.read(cx).state {
            // Nothing changes before the list is read again.
            JobState::Running | JobState::Succeeded => {}
            JobState::Cancelled => {
                entry.work = None;
                entry.waiting.clear();
            }
            JobState::Failed(problem) => {
                entry.problem = Some(problem.clone());
                entry.work = None;
                entry.waiting.clear();
            }
        }
        cx.notify();
    }

    /// Whether the user asked and nothing newer was found. Says so once.
    pub fn take_answer(&mut self, id: &str, runs: PackRuns) -> bool {
        let Some(entry) = self.entries.get_mut(&folder(id, runs)) else {
            return false;
        };
        if !entry.is_answer() {
            return false;
        }
        entry.by_user = false;
        entry.found.is_empty() && entry.found.failed.is_empty() && entry.problem.is_none()
    }

    /// Have the update of a mod lead to `version`.
    pub fn choose(
        &mut self,
        id: &str,
        runs: PackRuns,
        installed: &InstalledMod,
        version: ModVersion,
        cx: &mut Context<Self>,
    ) {
        self.with(id, runs, |e| e.found.choose(installed, version), cx);
    }
}
