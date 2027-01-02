//! Long-running work and its progress, as entities views can watch.
//!
//! A job's closure runs on an OS thread of its own (`ferrite_app::jobs`).
//! It reports through a [`Reporter`]; a task on the main thread drains the
//! channel, folds everything waiting into the [`Job`] entity and redraws
//! once, so 16 download threads reporting per file cost one frame. The
//! `Job` owns that task, so closing a view does not stop the job.

use std::path::PathBuf;
use std::sync::Arc;
use std::time::SystemTime;

use ferrite_app::flows::mod_projects::Builds;
use ferrite_app::jobs::{self, CancelToken, JobId};
use ferrite_app::{JobProgress, LogBuffer, Problem};
use ferrite_launcher::{ListedServer, World};
use gpui::{App, AppContext as _, Context, Entity, Task};

use super::culprit::CulpritRun;

/// What kind of work a job does (for its row in the jobs panel).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum JobKind {
    Install,
    Play,
    SignIn,
    /// Downloading mods into a profile.
    Mods,
    /// Downloading resource packs or shader packs into a profile.
    Packs,
    /// Copying packs and worlds from this computer into a profile.
    Files,
    /// Making new profiles of a modpack or of another launcher's.
    Import,
    /// Installing and running a profile's server.
    Server,
    /// Starting the game with parts of the mods, to find the ones behind a
    /// problem.
    Culprit,
    /// Putting files back as they were in a commit of a history.
    History,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum JobState {
    Running,
    Succeeded,
    Failed(Problem),
    Cancelled,
}

impl JobState {
    pub fn is_running(&self) -> bool {
        matches!(self, JobState::Running)
    }
}

/// Where a game goes straight to when it starts.
#[derive(Debug, Clone)]
pub enum Destination {
    Server(ListedServer),
    World(World),
}

/// A mod that a job builds from its project, or built last.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProjectJob {
    /// The id of the project.
    pub id: String,
    /// What the build command wrote last.
    pub last_line: String,
    pub failed: bool,
}

pub struct Job {
    pub id: JobId,
    pub kind: JobKind,
    pub title: String,
    pub began: SystemTime,
    /// The profile the job works on, if any.
    pub profile: Option<String>,
    pub state: JobState,
    pub progress: JobProgress,
    /// Informational lines (Java chosen, sandbox, history).
    pub notes: Vec<String>,
    pub warnings: Vec<String>,
    /// Game output (play jobs).
    pub log: LogBuffer,
    pub cancel: CancelToken,
    /// Set to stop a running game (play jobs).
    pub stop: Option<CancelToken>,
    /// What the job produced for its view (e.g. the sign-in code).
    pub detail: Option<String>,
    /// Play jobs: the game process is running.
    pub game_running: bool,
    /// Play jobs: what keeps the game in that was started last.
    pub protection: Option<ferrite_launcher::Protection>,
    /// Play jobs: where the game goes when it starts.
    pub destination: Option<Destination>,
    /// Play jobs: the game crashed, and what is known about why.
    pub crash: Option<Box<ferrite_launcher::CrashExplanation>>,
    /// Play jobs: the game failed after mods were updated, and going back
    /// changes this.
    pub undo: Option<Box<ferrite_launcher::UndoPlan>>,
    /// The same for a modpack.
    pub undo_pack: Option<Box<ferrite_launcher::modpacks::LastUpdate>>,
    /// Play jobs: the sandboxed game changed its mods folder while it ran.
    pub mods_changed: Option<Box<ferrite_launcher::ModChanges>>,
    /// Play jobs: the mods check report (warnings, or the errors that
    /// stopped the launch).
    pub mod_check: Option<Box<ferrite_launcher::ModCheckReport>>,
    /// The mod project that is built, or whose build failed.
    pub project: Option<ProjectJob>,
    /// Play and server jobs: whether mod projects that changed are built.
    pub builds: Builds,
    /// Server jobs: commands for the running server and its stop.
    pub server: Option<ferrite_app::flows::server::ServerControl>,
    /// Culprit jobs: how far the search is, and the player's answers to it.
    pub culprit: Option<CulpritRun>,
    /// Play jobs: the Minecraft version that was started.
    pub played_version: Option<String>,
    /// Play jobs: when the game started, for Discord.
    pub playing_since: Option<SystemTime>,
    _drain: Option<Task<()>>,
}

impl Job {
    fn new(id: JobId, spec: JobSpec, cancel: CancelToken, state: JobState, log: LogBuffer) -> Self {
        Job {
            id,
            kind: spec.kind,
            title: spec.title,
            began: SystemTime::now(),
            profile: spec.profile,
            state,
            progress: JobProgress::default(),
            notes: Vec::new(),
            warnings: Vec::new(),
            log,
            cancel,
            stop: spec.stop,
            detail: None,
            game_running: false,
            protection: None,
            destination: None,
            crash: None,
            undo: None,
            undo_pack: None,
            mods_changed: None,
            mod_check: None,
            project: None,
            builds: Builds::Changed,
            server: None,
            culprit: None,
            played_version: None,
            playing_since: None,
            _drain: None,
        }
    }

    pub fn is_running(&self) -> bool {
        self.state.is_running()
    }

    /// Whether this is a server that runs, which saves its world when it is
    /// stopped.
    pub fn serves(&self) -> bool {
        self.kind == JobKind::Server && self.game_running
    }

    /// Whether the job goes on only after an answer of the user.
    pub fn asks_the_user(&self) -> bool {
        self.is_running() && self.culprit.as_ref().is_some_and(|c| c.ask.is_some())
    }
}

/// Sends a job's events to its entity.
pub struct Reporter<E> {
    send: Arc<dyn Fn(E) + Send + Sync>,
    pub cancel: CancelToken,
}

impl<E> Clone for Reporter<E> {
    fn clone(&self) -> Self {
        Self {
            send: self.send.clone(),
            cancel: self.cancel.clone(),
        }
    }
}

impl<E> Reporter<E> {
    pub fn emit(&self, event: E) {
        (self.send)(event)
    }
}

enum Msg<E, T> {
    Event(E),
    Done(Result<T, String>),
}

/// How a job is started; see [`JobsModel::start`].
pub struct JobSpec {
    pub kind: JobKind,
    pub title: String,
    pub profile: Option<String>,
    /// Play jobs: a stop token for the game.
    pub stop: Option<CancelToken>,
}

#[derive(Default)]
pub struct JobsModel {
    /// Newest last.
    pub jobs: Vec<Entity<Job>>,
    /// Where long logs go that do not fit in memory, if anywhere.
    log_folder: Option<PathBuf>,
}

impl JobsModel {
    pub fn new(log_folder: PathBuf) -> Self {
        Self {
            jobs: Vec::new(),
            log_folder: Some(log_folder),
        }
    }

    /// Start `work` on a thread of its own. `on_event` folds each event
    /// into the job; `on_done` turns the result into the final state (and
    /// may reload models).
    pub fn start<E, T>(
        &mut self,
        spec: JobSpec,
        work: impl FnOnce(&Reporter<E>) -> T + Send + 'static,
        on_event: impl Fn(&mut Job, E) + 'static,
        on_done: impl FnOnce(&mut Job, T, &mut Context<Job>) -> JobState + 'static,
        cx: &mut Context<Self>,
    ) -> Entity<Job>
    where
        E: Send + 'static,
        T: Send + 'static,
    {
        let started = jobs::spawn(move |jcx: &jobs::JobContext<Msg<E, T>>| {
            let sender = jcx.clone();
            let reporter = Reporter {
                send: Arc::new(move |e| sender.emit(Msg::Event(e))),
                cancel: jcx.cancel.clone(),
            };
            let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| work(&reporter)))
                .map_err(|p| {
                    p.downcast_ref::<&str>()
                        .map(|s| (*s).to_owned())
                        .or_else(|| p.downcast_ref::<String>().cloned())
                        .unwrap_or_else(|| "the job panicked".to_owned())
                });
            jcx.emit(Msg::Done(result));
        });
        let log = self.log_folder.clone();
        let log = log.map(LogBuffer::new).unwrap_or_default();
        let (id, cancel, events) = match started {
            Ok(h) => (h.id, h.cancel, h.events),
            Err(e) => {
                let failed =
                    JobState::Failed(Problem::new(format!("could not start a thread: {e}")));
                let job = cx.new(|_| Job::new(JobId(0), spec, CancelToken::new(), failed, log));
                self.jobs.push(job.clone());
                cx.notify();
                return job;
            }
        };
        let job = cx.new(|_| Job::new(id, spec, cancel, JobState::Running, log));
        let drain = cx.spawn({
            let job = job.clone();
            async move |this, cx| {
                let mut on_done = Some(on_done);
                while let Ok(first) = events.recv().await {
                    let mut batch = vec![first];
                    batch.extend(jobs::drain(&events));
                    let finished = job.update(cx, |job, cx| {
                        let mut finished = false;
                        for msg in batch {
                            match msg {
                                Msg::Event(e) => on_event(job, e),
                                Msg::Done(result) => {
                                    job.state = match result {
                                        Ok(value) => match on_done.take() {
                                            Some(f) => f(job, value, cx),
                                            None => JobState::Succeeded,
                                        },
                                        Err(panic) => JobState::Failed(Problem::new(panic)),
                                    };
                                    finished = true;
                                }
                            }
                        }
                        cx.notify();
                        finished
                    });
                    if finished {
                        break;
                    }
                }
                this.update(cx, |_, cx| cx.notify()).ok();
            }
        });
        job.update(cx, |j, _| j._drain = Some(drain));
        cx.observe(&job, |_, _, cx| cx.notify()).detach();
        self.jobs.push(job.clone());
        cx.notify();
        job
    }

    pub fn running<'a>(&'a self, cx: &'a App) -> impl Iterator<Item = &'a Entity<Job>> + 'a {
        self.jobs.iter().filter(|j| j.read(cx).is_running())
    }

    /// The jobs of the games that are played now.
    pub fn playing(&self, cx: &App) -> Vec<Entity<Job>> {
        self.running(cx)
            .filter(|j| {
                let j = j.read(cx);
                j.kind == JobKind::Play && j.game_running
            })
            .cloned()
            .collect()
    }

    /// What keeps the running game of `profile` in, if one runs.
    pub fn protection_of(&self, profile: &str, cx: &App) -> Option<ferrite_launcher::Protection> {
        self.running(cx)
            .map(|j| j.read(cx))
            .filter(|j| j.game_running && j.profile.as_deref() == Some(profile))
            .find_map(|j| j.protection)
    }

    /// Whether something of a profile runs or is about to: its game, its
    /// server, or a search for problem mods, which starts the game.
    pub fn a_profile_runs(&self, cx: &App) -> bool {
        self.running(cx).any(|j| {
            let kind = j.read(cx).kind;
            matches!(kind, JobKind::Play | JobKind::Server | JobKind::Culprit)
        })
    }

    /// Whether a job that works on `profile` runs (a game, an install,
    /// mods), so its files must not be changed now.
    pub fn profile_busy(&self, profile: &str, cx: &App) -> bool {
        self.running(cx)
            .any(|j| j.read(cx).profile.as_deref() == Some(profile))
    }

    /// The newest job that installs or starts the game of `profile`.
    pub fn newest_launch(&self, profile: &str, cx: &App) -> Option<Entity<Job>> {
        self.jobs
            .iter()
            .rev()
            .find(|j| {
                let j = j.read(cx);
                j.profile.as_deref() == Some(profile)
                    && matches!(j.kind, JobKind::Play | JobKind::Install | JobKind::Culprit)
            })
            .cloned()
    }

    /// Forget finished jobs.
    pub fn clear_finished(&mut self, cx: &mut Context<Self>) {
        self.jobs.retain(|j| j.read(cx).is_running());
        cx.notify();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::TestAppContext;

    fn spec() -> JobSpec {
        JobSpec {
            kind: JobKind::Install,
            title: "test".into(),
            profile: Some("p".into()),
            stop: None,
        }
    }

    /// Run the executor until `job` has finished (its thread is real).
    fn wait_for(job: &Entity<Job>, cx: &mut TestAppContext) {
        for _ in 0..crate::state::testing::TRIES {
            cx.run_until_parked();
            if !job.read_with(cx, |j, _| j.is_running()) {
                return;
            }
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        panic!("the job did not finish");
    }

    #[gpui::test]
    fn only_games_that_are_played_keep_ferrite_going(cx: &mut TestAppContext) {
        cx.executor().allow_parking();
        let jobs = cx.new(|_| JobsModel::default());
        let mut start = |kind| {
            let spec = JobSpec { kind, ..spec() };
            jobs.update(cx, |m, cx| {
                m.start(
                    spec,
                    |_: &Reporter<()>| (),
                    |_, _| {},
                    |_, _, _| JobState::Succeeded,
                    cx,
                )
            })
        };
        let game = start(JobKind::Play);
        let search = start(JobKind::Culprit);
        for job in [&game, &search] {
            wait_for(job, cx);
            job.update(cx, |j, _| j.state = JobState::Running);
        }
        let playing = |cx: &mut TestAppContext| jobs.read_with(cx, |m, cx| m.playing(cx));
        // Still downloading.
        assert!(playing(cx).is_empty());
        for job in [&game, &search] {
            job.update(cx, |j, _| j.game_running = true);
        }
        assert_eq!(playing(cx), [game]);
    }

    #[gpui::test]
    fn events_and_result_reach_the_job(cx: &mut TestAppContext) {
        // Jobs run on real threads, which wake the drain task from outside
        // the test scheduler.
        cx.executor().allow_parking();
        let jobs = cx.new(|_| JobsModel::default());
        let job = jobs.update(cx, |m, cx| {
            m.start(
                spec(),
                |r: &Reporter<u32>| {
                    for i in 0..5 {
                        r.emit(i);
                    }
                    7
                },
                |job, e| job.notes.push(e.to_string()),
                |job, value, _| {
                    job.detail = Some(value.to_string());
                    JobState::Succeeded
                },
                cx,
            )
        });
        wait_for(&job, cx);
        job.read_with(cx, |j, _| {
            assert_eq!(j.notes, ["0", "1", "2", "3", "4"]);
            assert_eq!(j.detail.as_deref(), Some("7"));
            assert_eq!(j.state, JobState::Succeeded);
        });
        jobs.read_with(cx, |m, cx| assert!(m.running(cx).next().is_none()));
    }

    #[gpui::test]
    fn cancel_and_panics(cx: &mut TestAppContext) {
        cx.executor().allow_parking();
        let jobs = cx.new(|_| JobsModel::default());
        let waits = jobs.update(cx, |m, cx| {
            m.start(
                spec(),
                |r: &Reporter<()>| {
                    while !r.cancel.is_cancelled() {
                        std::thread::sleep(std::time::Duration::from_millis(2));
                    }
                },
                |_, _| {},
                |_, _, _| JobState::Cancelled,
                cx,
            )
        });
        assert!(waits.read_with(cx, |j, _| j.is_running()));
        jobs.read_with(cx, |m, cx| assert_eq!(m.running(cx).count(), 1));
        waits.read_with(cx, |j, _| j.cancel.cancel());
        wait_for(&waits, cx);
        assert_eq!(
            waits.read_with(cx, |j, _| j.state.clone()),
            JobState::Cancelled
        );

        let panics = jobs.update(cx, |m, cx| {
            m.start(
                spec(),
                |_: &Reporter<()>| -> u8 { panic!("boom") },
                |_, _| {},
                |_, _, _| JobState::Succeeded,
                cx,
            )
        });
        wait_for(&panics, cx);
        assert_eq!(
            panics.read_with(cx, |j, _| j.state.clone()),
            JobState::Failed(Problem::new("boom"))
        );
        jobs.update(cx, |m, cx| m.clear_finished(cx));
        jobs.read_with(cx, |m, _| assert!(m.jobs.is_empty()));
    }
}
