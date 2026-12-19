#![allow(dead_code)] // The jobs panel and the Play tab (step 2c) use the rest.

//! Long-running work and its progress, as entities views can watch.
//!
//! A job's closure runs on an OS thread of its own (`ferrite_app::jobs`).
//! It reports through a [`Reporter`]; a task on the main thread drains the
//! channel, folds everything waiting into the [`Job`] entity and redraws
//! once, so 16 download threads reporting per file cost one frame. The
//! `Job` owns that task, so closing a view does not stop the job.

use std::sync::Arc;
use std::time::Instant;

use ferrite_app::jobs::{self, CancelToken, JobId};
use ferrite_app::{JobProgress, LogBuffer, Problem};
use gpui::{App, AppContext as _, Context, Entity, Task};

/// What kind of work a job does (for its row in the jobs panel).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum JobKind {
    Install,
    Play,
    SignIn,
    Other,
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

pub struct Job {
    pub id: JobId,
    pub kind: JobKind,
    pub title: String,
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
    pub started: Instant,
    /// What the job produced for its view (e.g. the sign-in code).
    pub detail: Option<String>,
    _drain: Option<Task<()>>,
}

impl Job {
    pub fn is_running(&self) -> bool {
        self.state.is_running()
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
}

impl JobsModel {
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
        let (id, cancel, events) = match started {
            Ok(h) => (h.id, h.cancel, h.events),
            Err(e) => {
                let job = cx.new(|_| Job {
                    id: JobId(0),
                    kind: spec.kind,
                    title: spec.title,
                    profile: spec.profile,
                    state: JobState::Failed(Problem::new(format!("could not start a thread: {e}"))),
                    progress: JobProgress::default(),
                    notes: Vec::new(),
                    warnings: Vec::new(),
                    log: LogBuffer::default(),
                    cancel: CancelToken::new(),
                    stop: spec.stop,
                    started: Instant::now(),
                    detail: None,
                    _drain: None,
                });
                self.jobs.push(job.clone());
                cx.notify();
                return job;
            }
        };
        let job = cx.new(|_| Job {
            id,
            kind: spec.kind,
            title: spec.title,
            profile: spec.profile,
            state: JobState::Running,
            progress: JobProgress::default(),
            notes: Vec::new(),
            warnings: Vec::new(),
            log: LogBuffer::default(),
            cancel,
            stop: spec.stop,
            started: Instant::now(),
            detail: None,
            _drain: None,
        });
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

    /// The newest job of `kind` for `profile`.
    pub fn latest(&self, profile: &str, kind: JobKind, cx: &App) -> Option<Entity<Job>> {
        self.jobs
            .iter()
            .rev()
            .find(|j| {
                let j = j.read(cx);
                j.kind == kind && j.profile.as_deref() == Some(profile)
            })
            .cloned()
    }

    /// Whether a job that changes `profile` is running.
    pub fn profile_busy(&self, profile: &str, cx: &App) -> bool {
        self.running(cx)
            .any(|j| j.read(cx).profile.as_deref() == Some(profile))
    }

    /// Forget finished jobs.
    pub fn clear_finished(&mut self, cx: &mut Context<Self>) {
        self.jobs.retain(|j| j.read(cx).is_running());
        cx.notify();
    }
}
