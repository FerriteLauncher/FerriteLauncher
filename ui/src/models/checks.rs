//! What the mods check found for each mods folder, and the fix that is being
//! made for one of the findings. What was found is checked again whenever
//! the mods or what runs them change, so that a finding goes once it is
//! settled, wherever it shows.

use std::collections::HashMap;

use ferrite_app::Problem;
use ferrite_app::flows::fixes;
use ferrite_app::jobs::JobId;
use ferrite_launcher::{
    CheckFix, DependencyOverride, JavaSetting, LoaderSetting, ModCheckReport, ModProblem, PackRuns,
    Profile,
};
use gpui::{Context, Entity, EventEmitter};

use super::jobs::{JobKind, JobsModel};
use super::profiles::ProfilesModel;
use crate::background;
use crate::state::AppState;
use crate::views::server_tab::server_key;

type Folder = (String, bool);

fn folder(id: &str, runs: PackRuns) -> Folder {
    (id.to_owned(), runs == PackRuns::Server)
}

fn runs_of(folder: &Folder) -> PackRuns {
    match folder.1 {
        true => PackRuns::Server,
        false => PackRuns::Client,
    }
}

/// What of a profile the check depends on, besides its mods.
#[derive(Debug, Clone, PartialEq)]
struct Setup {
    version: String,
    loader: Option<LoaderSetting>,
    java: Vec<JavaSetting>,
    overrides: Vec<DependencyOverride>,
}

impl Setup {
    fn of(p: &Profile) -> Self {
        let server = p.server.as_ref().map(|s| s.java.clone());
        Self {
            version: p.version.clone(),
            loader: p.loader.clone(),
            java: [p.java.clone()].into_iter().chain(server).collect(),
            overrides: p.dependency_overrides.clone(),
        }
    }
}

/// A fix that is being made.
#[derive(Debug, Clone, PartialEq)]
pub struct Fixing {
    pub problem: ModProblem,
    pub fix: CheckFix,
    /// It was carried out, and the next check tells what came out.
    pub done: bool,
}

#[derive(Default)]
pub struct Entry {
    pub report: Option<ModCheckReport>,
    /// The job whose check found it first.
    job: Option<JobId>,
    setup: Option<Setup>,
    /// The user has seen it and wants no more of it in the Mods tab.
    pub dismissed: bool,
    pub checking: bool,
    /// Something changed while it was being checked.
    again: bool,
    pub fixing: Option<Fixing>,
    /// Why a finding could not be settled.
    pub said: Option<(ModProblem, String)>,
    /// Why there is no report.
    pub problem: Option<Problem>,
    /// Something is being installed that the check depends on.
    installing: bool,
}

#[derive(Default)]
pub struct ChecksModel {
    entries: HashMap<Folder, Entry>,
}

/// The mods of a profile were changed, and lists of them are out of date.
pub struct ModsChanged {
    pub profile: String,
}

impl EventEmitter<ModsChanged> for ChecksModel {}

impl ChecksModel {
    pub fn new(
        profiles: &Entity<ProfilesModel>,
        jobs: &Entity<JobsModel>,
        cx: &mut Context<Self>,
    ) -> Self {
        cx.observe(profiles, |this, profiles, cx| {
            let changed = this.entries.iter().filter_map(|(at, e)| {
                let now = Setup::of(profiles.read(cx).get(&at.0)?);
                let same = e.setup.as_ref().is_none_or(|s| *s == now);
                (e.report.is_some() && !same).then(|| at.clone())
            });
            for at in changed.collect::<Vec<_>>() {
                this.check_folder(at, cx);
            }
        })
        .detach();
        cx.observe(jobs, |this, jobs, cx| {
            let mut ended = Vec::new();
            for (at, e) in &mut this.entries {
                let key = match runs_of(at) {
                    PackRuns::Client => at.0.clone(),
                    PackRuns::Server => server_key(&at.0),
                };
                let mut running = jobs.read(cx).running(cx).map(|j| j.read(cx));
                let installs = running.any(|j| {
                    let installs = matches!(j.kind, JobKind::Install | JobKind::Server);
                    installs && j.profile.as_deref() == Some(key.as_str())
                });
                if e.installing && !installs && e.report.is_some() {
                    ended.push(at.clone());
                }
                e.installing = installs;
            }
            for at in ended {
                this.check_folder(at, cx);
            }
        })
        .detach();
        Self::default()
    }

    pub fn get(&self, id: &str, runs: PackRuns) -> Option<&Entry> {
        self.entries.get(&folder(id, runs))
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

    /// What is left of what the check of `job` found, if that was looked at
    /// since.
    pub fn of_job(&self, id: &str, runs: PackRuns, job: JobId) -> Option<&ModCheckReport> {
        let entry = self.get(id, runs)?;
        entry.report.as_ref().filter(|_| entry.job == Some(job))
    }

    /// The check of `job` found `report`.
    pub fn found(
        &mut self,
        id: &str,
        runs: PackRuns,
        job: Option<JobId>,
        report: ModCheckReport,
        cx: &mut Context<Self>,
    ) {
        let profiles = AppState::get(cx).profiles.clone();
        let setup = profiles.read(cx).get(id).map(Setup::of);
        let entry = self.entries.entry(folder(id, runs)).or_default();
        *entry = Entry {
            report: Some(report),
            job,
            setup,
            installing: entry.installing,
            ..Entry::default()
        };
        cx.notify();
    }

    /// Check the mods of a folder because the user wants to know.
    pub fn check(&mut self, id: &str, runs: PackRuns, cx: &mut Context<Self>) {
        let at = folder(id, runs);
        let entry = self.entries.entry(at.clone()).or_default();
        (entry.report, entry.said, entry.problem) = (None, None, None);
        entry.dismissed = false;
        self.check_folder(at, cx);
    }

    /// The mods of a profile, or those of its server alone, were changed.
    pub fn changed(&mut self, id: &str, cx: &mut Context<Self>) {
        for runs in [PackRuns::Client, PackRuns::Server] {
            let at = folder(id, runs);
            if self.entries.get(&at).is_some_and(|e| e.report.is_some()) {
                self.check_folder(at, cx);
            }
        }
    }

    fn check_folder(&mut self, at: Folder, cx: &mut Context<Self>) {
        let entry = self.entries.entry(at.clone()).or_default();
        if entry.checking {
            entry.again = true;
            return;
        }
        let profiles = AppState::get(cx).profiles.clone();
        let Some(profile) = profiles.read(cx).get(&at.0).cloned() else {
            self.entries.remove(&at);
            return;
        };
        entry.checking = true;
        entry.setup = Some(Setup::of(&profile));
        let done = entry.fixing.as_ref().is_some_and(|f| f.done);
        let (runs, before) = (runs_of(&at), entry.report.clone());
        cx.notify();
        let services = AppState::services(cx);
        let work = background::run(move || {
            let launcher = services.launcher_for(&profile);
            fixes::check_again(&launcher, &profile, runs, before.as_ref())
        });
        cx.spawn(async move |this, cx| {
            let result = work.await;
            this.update(cx, |this, cx| {
                let Some(entry) = this.entries.get_mut(&at) else {
                    return;
                };
                entry.checking = false;
                match result {
                    Ok(Ok(report)) => {
                        entry.report = report;
                        entry.problem = None;
                    }
                    Ok(Err(e)) => entry.problem = Some(Problem::from_error(&e)),
                    Err(e) => entry.problem = Some(Problem::new(e)),
                }
                let left = |p: &ModProblem| {
                    let report = entry.report.as_ref();
                    report.is_some_and(|r| r.problems.contains(p))
                };
                let gone = entry.said.as_ref().is_some_and(|(p, _)| !left(p));
                if gone {
                    entry.said = None;
                }
                if done {
                    entry.fixing = None;
                }
                let again = std::mem::take(&mut entry.again);
                cx.notify();
                if again {
                    this.check_folder(at, cx);
                }
            })
            .ok();
        })
        .detach();
    }

    /// Whether a check or a fix is under way.
    #[cfg(test)]
    pub fn is_working(&self, id: &str, runs: PackRuns) -> bool {
        let entry = self.get(id, runs);
        entry.is_some_and(|e| e.checking || e.fixing.is_some())
    }
}
