//! Which mods and modpacks have a newer version, for each mods folder, and
//! what the user is about to do with that. The sources are asked in the
//! background when a list of mods shows and the last answer is no longer
//! fresh, or when the user says so.

use std::collections::HashMap;
use std::time::{Duration, Instant};

use ferrite_app::Problem;
use ferrite_app::flows::modpack::mods_of;
use ferrite_app::flows::mods::{FoundUpdates, InstalledMods};
use ferrite_launcher::{
    InstalledMod, LauncherError, ModVersion, PackRuns, Profile, ShownVersions, Target,
};
use gpui::Context;

use crate::background;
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

/// What is being prepared.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Preparing {
    /// The update of the mod in this jar.
    Mod(String),
    AllMods,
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
    pub problem: Option<Problem>,
}

impl Entry {
    /// The installed mod of a project.
    #[cfg(test)]
    pub fn installed(
        &self,
        source: ferrite_launcher::ModSource,
        project_id: &str,
    ) -> Option<&InstalledMod> {
        let mut rows = self.list.iter().flat_map(|l| &l.rows);
        let row = rows.find(|r| r.installed.is(source, project_id));
        row.map(|r| &r.installed)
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
