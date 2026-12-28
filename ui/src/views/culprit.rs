//! Finding the mods behind a problem: the dialog that begins a search, and
//! the panel in the Mods tab that shows it, asks the player and names what
//! was found.

use std::collections::BTreeSet;
use std::sync::Arc;

use ferrite_app::flows::culprit::{
    self, CulpritControl, CulpritEnd, CulpritEvent, CulpritRunError, CulpritState, Reply,
};
use ferrite_app::flows::mods;
use ferrite_app::flows::play::PlayEvent;
use ferrite_app::flows::session::{self, SessionError};
use ferrite_app::{Hint, LogStream, Problem};
use ferrite_launcher::{
    CulpritAttempt, CulpritNext, CulpritOptions, CulpritOutcome, CulpritPart, CulpritProblem,
    CulpritPurpose, CulpritRules, CulpritSearch, CulpritVerdict, LauncherError, ModCheck, PackRuns,
    Profile, World,
};
use gpui::{
    App, AppContext as _, Context, Entity, InteractiveElement as _, IntoElement,
    ParentElement as _, Render, SharedString, StatefulInteractiveElement as _, Styled as _,
    WeakEntity, Window, div, prelude::FluentBuilder as _, px,
};
use gpui_component::button::{Button, ButtonVariants as _};
use gpui_component::checkbox::Checkbox;
use gpui_component::input::{Input, InputState};
use gpui_component::progress::Progress;
use gpui_component::radio::{Radio, RadioGroup};
use gpui_component::select::{Select, SelectState};
use gpui_component::{
    ActiveTheme as _, Disableable as _, Icon, IndexPath, Sizable as _, StyledExt as _,
    WindowExt as _, h_flex, v_flex,
};
use gpui_kit_assets::IconName;

use super::mod_fix::{Place, report_list};
use super::mods_tab::{FileState, ModsTab, open_remove};
use super::play::{PlayMsg, fold_play};
use super::problem::problem_panel;
use super::version_fields::label_row;
use crate::background;
use crate::mod_icons::{ModNames, ModsOf};
use crate::models::culprit::{Asked, CulpritRun};
use crate::models::jobs::{Job, JobKind, JobSpec, JobState, JobsModel, Reporter};
use crate::state::AppState;
use crate::strings as s;
use crate::widgets::help;

enum Msg {
    Event(CulpritEvent),
    Line(LogStream, String),
}

enum Failure {
    Session(SessionError),
    Run(CulpritRunError),
}

/// Go on with `search`, which is the saved one of `profile`, as a job.
fn start(profile: &Profile, search: CulpritSearch, mod_check: Option<ModCheck>, cx: &mut App) {
    let services = AppState::services(cx);
    let profile = profile.clone();
    let spec = JobSpec {
        kind: JobKind::Culprit,
        title: s::job_culprit(&profile.name),
        profile: Some(profile.id.clone()),
        // Cancelling pauses the search and closes the game.
        stop: None,
    };
    let (send, replies) = ferrite_app::jobs::channel();
    let name = profile.name.clone();
    let job = AppState::jobs(cx).update(cx, |jobs: &mut JobsModel, cx| {
        jobs.start(
            spec,
            move |r: &Reporter<Msg>| -> Result<CulpritEnd, Failure> {
                let launcher = services.launcher_for(&profile);
                let session = session::resolve(&launcher, None, profile.account.as_deref())
                    .map_err(Failure::Session)?;
                let lines = r.clone();
                culprit::run(
                    &launcher,
                    &profile,
                    &session,
                    mod_check.unwrap_or(profile.mod_check),
                    &CulpritControl {
                        cancel: r.cancel.clone(),
                        replies,
                    },
                    Arc::new(move |stream, line: &str| {
                        lines.emit({
                            let (stream, line) = LogStream::line(stream, line);
                            Msg::Line(stream, line)
                        })
                    }),
                    &|e| r.emit(Msg::Event(e)),
                )
                .map_err(Failure::Run)
            },
            fold,
            move |job, result, _| {
                job.game_running = false;
                match result {
                    Ok(CulpritEnd::Done(_)) => {
                        job.notes.push(s::culprit_done(&name));
                        JobState::Succeeded
                    }
                    Ok(CulpritEnd::Paused) => {
                        job.notes.push(s::CULPRIT_PAUSED.into());
                        JobState::Succeeded
                    }
                    Err(Failure::Session(SessionError::NoAccount)) => JobState::Failed(
                        Problem::new(s::NO_ACCOUNT_TO_PLAY).with_hint(Hint::AddAccount),
                    ),
                    Err(Failure::Session(e)) => JobState::Failed(Problem::from_error(&e)),
                    Err(Failure::Run(CulpritRunError::ModCheckFailed(report))) => {
                        let text = s::culprit_check_stopped(&report.summary());
                        job.mod_check = Some(report);
                        JobState::Failed(Problem::new(text))
                    }
                    Err(Failure::Run(e)) => JobState::Failed(Problem::from_error(&e)),
                }
            },
            cx,
        )
    });
    job.update(cx, |job, _| {
        job.culprit = Some(CulpritRun::new(search, send));
    });
}

fn fold(job: &mut Job, msg: Msg) {
    let event = match msg {
        Msg::Line(stream, line) => return fold_play(job, PlayMsg::Line(stream, line)),
        Msg::Event(event) => event,
    };
    if let Some(run) = &mut job.culprit {
        run.apply(&event);
        if let CulpritEvent::Start { number, attempt } = &event {
            let line = format!(
                "{}: {}",
                s::culprit_start(*number, attempt.starts_left),
                attempt_text(attempt, &run.search)
            );
            job.log.push(LogStream::Launcher, line);
            job.progress.stage(s::PREPARING);
            job.game_running = false;
        }
    }
    match event {
        CulpritEvent::Copying(copied) => job.progress.stage(s::culprit_copying(copied.bytes)),
        CulpritEvent::Play(event) => {
            let (notes, warnings) = (job.notes.len(), job.warnings.len());
            let started = matches!(event, PlayEvent::Started { .. });
            fold_play(job, PlayMsg::Event(event));
            // Every start says the same as the first one.
            drop_repeated(&mut job.notes, notes);
            drop_repeated(&mut job.warnings, warnings);
            let run = job.culprit.as_ref();
            if started && run.is_some_and(|r| r.search.problem == CulpritProblem::StartCrash) {
                job.progress.stage(s::CULPRIT_WATCHING);
            }
        }
        CulpritEvent::Ask { running, .. } => job.game_running = running,
        CulpritEvent::Answered(start) => {
            job.game_running = false;
            if let Some(crash) = &start.crash {
                job.log
                    .push(LogStream::Launcher, s::culprit_crashed(&crash.summary));
            }
        }
        CulpritEvent::TakenBack(_) => job.game_running = false,
        CulpritEvent::Start { .. } => {}
    }
}

/// Take out of `lines` what was added after the first `old` ones and is
/// in there already.
fn drop_repeated(lines: &mut Vec<String>, old: usize) {
    let added = lines.split_off(old);
    for line in added {
        if !lines.contains(&line) {
            lines.push(line);
        }
    }
}

/// Which mods a start has, and why.
fn attempt_text(attempt: &CulpritAttempt, search: &CulpritSearch) -> String {
    let (mods, all) = (attempt.mods.len(), search.jars.len());
    match attempt.purpose {
        CulpritPurpose::Reproduce => s::culprit_with_all(all),
        CulpritPurpose::WithoutMods => s::culprit_without(mods),
        CulpritPurpose::Narrow => s::culprit_narrow(mods, all, attempt.suspects.len()),
        CulpritPurpose::Alone => s::culprit_alone(attempt.suspects.len()),
        CulpritPurpose::Confirm => s::CULPRIT_CONFIRM.to_owned(),
    }
}

/// Whether [`attempt_text`] is about the suspects themselves.
fn names_suspects(attempt: &CulpritAttempt) -> bool {
    matches!(
        attempt.purpose,
        CulpritPurpose::Alone | CulpritPurpose::Confirm
    )
}

fn outcome_text(outcome: CulpritOutcome) -> &'static str {
    match outcome {
        CulpritOutcome::Happens => s::WAS_THERE,
        CulpritOutcome::Gone => s::WAS_GONE,
        CulpritOutcome::Unclear => s::WAS_UNCLEAR,
    }
}

/// What the panel shows of a running job.
struct Running {
    stage: String,
    fraction: Option<f32>,
    search: Option<CulpritSearch>,
    start: Option<(usize, CulpritAttempt)>,
    ask: Option<Asked>,
}

impl Running {
    fn of(job: &Job) -> Self {
        let run = job.culprit.as_ref();
        Self {
            stage: job.progress.stage.clone(),
            fraction: job.progress.fraction().filter(|_| !job.game_running),
            search: run.map(|r| r.search.clone()),
            start: run.and_then(|r| r.start.clone()),
            ask: run.and_then(|r| r.ask.clone()),
        }
    }
}

/// The search of a profile at the top of its Mods tab. Empty without one.
pub struct CulpritPanel {
    id: String,
    /// For the installed mods and their Remove dialog.
    tab: WeakEntity<ModsTab>,
    /// The saved search. Not read while a job runs, which knows more.
    state: Option<CulpritState>,
    problem: Option<Problem>,
    /// A search ran at the last look.
    running: bool,
    show_starts: bool,
}

impl CulpritPanel {
    pub fn new(id: String, tab: WeakEntity<ModsTab>, cx: &mut Context<Self>) -> Self {
        let jobs = AppState::jobs(cx);
        cx.observe(&jobs, |this, _, cx| {
            let running = this.job(cx).is_some_and(|j| j.read(cx).is_running());
            if this.running != running {
                this.running = running;
                this.reload(cx);
            }
            cx.notify();
        })
        .detach();
        Self {
            id,
            tab,
            state: None,
            problem: None,
            running: false,
            show_starts: false,
        }
    }

    /// Whether a search has not come to its end yet. The panel says how to
    /// go on with it, or give it up.
    pub fn unfinished(&self) -> bool {
        let done = |s: &CulpritState| matches!(s.next, Ok(CulpritNext::Done(_)));
        self.running || self.state.as_ref().is_some_and(|s| !done(s))
    }

    /// Whether the panel has something to show.
    pub fn shows(&self) -> bool {
        self.running || self.state.is_some() || self.problem.is_some()
    }

    fn profile(&self, cx: &App) -> Option<Profile> {
        AppState::get(cx).profiles.read(cx).get(&self.id).cloned()
    }

    /// The newest search job of the profile.
    fn job(&self, cx: &App) -> Option<Entity<Job>> {
        let jobs = &AppState::get(cx).jobs.read(cx).jobs;
        jobs.iter()
            .rev()
            .find(|j| {
                let j = j.read(cx);
                j.kind == JobKind::Culprit && j.profile.as_deref() == Some(self.id.as_str())
            })
            .cloned()
    }

    /// Read the saved search again.
    pub fn reload(&mut self, cx: &mut Context<Self>) {
        self.read(|_, _| Ok(()), cx);
    }

    /// Do `change` to the saved search, then read it again.
    fn read(
        &mut self,
        change: impl FnOnce(&ferrite_launcher::Launcher, &Profile) -> Result<(), LauncherError>
        + Send
        + 'static,
        cx: &mut Context<Self>,
    ) {
        let Some(profile) = self.profile(cx).filter(|p| p.loader.is_some()) else {
            return;
        };
        let services = AppState::services(cx);
        let work = background::run(move || {
            let launcher = services.launcher_for(&profile);
            change(&launcher, &profile)?;
            culprit::state(&launcher, &profile)
        });
        cx.spawn(async move |this, cx| {
            let result = work.await;
            this.update(cx, |this, cx| {
                this.problem = None;
                match result {
                    Ok(Ok(state)) => this.state = state,
                    Ok(Err(e)) => {
                        this.state = None;
                        this.problem = Some(Problem::from_error(&e));
                    }
                    Err(e) => this.problem = Some(Problem::new(e)),
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    fn go_on(&mut self, mod_check: Option<ModCheck>, cx: &mut Context<Self>) {
        if let (Some(profile), Some(state)) = (self.profile(cx), &self.state) {
            start(&profile, state.search.clone(), mod_check, cx);
            cx.notify();
        }
    }

    fn undo(&mut self, cx: &mut Context<Self>) {
        self.read(|l, p| culprit::undo(l, p).map(|_| ()), cx);
    }

    fn discard(&mut self, cx: &mut Context<Self>) {
        self.read(|l, p| l.delete_culprit_search(&p.id), cx);
    }

    /// Discard a search that has answers of the player, after asking.
    fn confirm_discard(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let panel = cx.entity().downgrade();
        window.open_alert_dialog(cx, move |alert, _, _| {
            let panel = panel.clone();
            alert
                .icon(Icon::new(IconName::Trash))
                .title(s::DISCARD_SEARCH_TITLE)
                .description(s::DISCARD_SEARCH)
                .show_cancel(true)
                .ok_text(s::DISCARD)
                .on_ok(move |_, _, cx| {
                    panel.update(cx, |p, cx| p.discard(cx)).ok();
                    true
                })
        });
    }

    fn reply(&mut self, reply: Reply, cx: &mut Context<Self>) {
        let Some(job) = self.job(cx) else {
            return;
        };
        job.update(cx, |job, cx| {
            if let Some(run) = &mut job.culprit {
                run.reply(reply);
            }
            if job.game_running {
                job.progress.stage(s::CULPRIT_CLOSING);
            }
            cx.notify();
        });
    }

    fn mods(&self) -> ModsOf {
        ModsOf {
            profile: self.id.clone(),
            server: false,
        }
    }

    /// The mods in `files`.
    fn names(&self, files: &BTreeSet<String>, search: &CulpritSearch) -> ModNames {
        let of = self.mods();
        let icon = |f: &String| {
            let title = search.jar(f).map_or(f.as_str(), |j| j.title());
            of.icon(f).titled(title.to_owned())
        };
        ModNames::new(files.iter().map(icon).collect())
    }

    /// Which mods a start has, and why.
    fn render_attempt(
        &self,
        text: String,
        attempt: &CulpritAttempt,
        search: &CulpritSearch,
    ) -> gpui::Div {
        let named = names_suspects(attempt).then(|| self.names(&attempt.suspects, search));
        v_flex()
            .gap_1()
            .child(div().text_sm().child(text))
            .children(named)
    }

    fn render_running(&self, run: &Running, cx: &Context<Self>) -> gpui::Div {
        let muted = cx.theme().muted_foreground;
        let Some(search) = &run.search else {
            return v_flex();
        };
        let step = run
            .start
            .as_ref()
            .map(|(n, attempt)| s::culprit_start(*n, attempt.starts_left));
        let mut body =
            v_flex()
                .gap_2()
                .child(self.title(IconName::Search, s::CULPRIT_RUNNING, step, cx));
        if let Some((_, attempt)) = &run.start {
            let text = attempt_text(attempt, search);
            body = body.child(self.render_attempt(text, attempt, search));
        }
        body = match &run.ask {
            Some(ask) => body.child(self.render_ask(ask, search, cx)),
            None => {
                let stage = if run.stage.is_empty() {
                    s::PREPARING.to_owned()
                } else {
                    run.stage.clone()
                };
                body.child(div().text_sm().text_color(muted).child(stage))
                    .child(
                        Progress::new("culprit-progress")
                            .value(run.fraction.map_or(0.0, |f| f * 100.0))
                            .loading(run.fraction.is_none()),
                    )
            }
        };
        if run.ask.is_some() {
            let again = self.small("culprit-again", s::CULPRIT_AGAIN, cx, |t, _, cx| {
                t.reply(Reply::Again, cx)
            });
            let undo = self.small("culprit-undo", s::CULPRIT_UNDO, cx, |t, _, cx| {
                t.reply(Reply::Undo, cx)
            });
            body = body.child(
                h_flex()
                    .gap_2()
                    .child(again)
                    .when(!search.starts.is_empty(), |d| d.child(undo)),
            );
        }
        body.child(self.render_starts(search, cx))
    }

    fn render_ask(
        &self,
        ask: &Asked,
        search: &CulpritSearch,
        cx: &Context<Self>,
    ) -> impl IntoElement {
        let why = match &ask.crash {
            Some(crash) => s::culprit_crashed(&crash.summary),
            None if !ask.running => s::CULPRIT_ASK_CLOSED.to_owned(),
            None if search.problem == CulpritProblem::StartCrash => {
                s::CULPRIT_ASK_SILENT.to_owned()
            }
            None => s::CULPRIT_ASK_RUNNING.to_owned(),
        };
        let answer = |id: &'static str, label, outcome| {
            Button::new(id)
                .outline()
                .label(label)
                .on_click(cx.listener(move |this, _, _, cx| this.reply(Reply::Answer(outcome), cx)))
        };
        v_flex()
            .gap_2()
            .child(div().text_sm().font_medium().child(s::CULPRIT_ASK))
            .child(help(why, cx))
            .child(
                h_flex()
                    .gap_2()
                    .flex_wrap()
                    .child(answer(
                        "culprit-there",
                        s::CULPRIT_THERE,
                        CulpritOutcome::Happens,
                    ))
                    .child(answer(
                        "culprit-gone",
                        s::CULPRIT_GONE,
                        CulpritOutcome::Gone,
                    ))
                    .child(answer(
                        "culprit-unclear",
                        s::CULPRIT_UNCLEAR,
                        CulpritOutcome::Unclear,
                    )),
            )
    }

    fn render_saved(&self, state: &CulpritState, cx: &Context<Self>) -> gpui::Div {
        let search = &state.search;
        let answered = !search.starts.is_empty();
        let undo = |this: &Self, cx: &Context<Self>| {
            this.small("culprit-undo", s::CULPRIT_UNDO, cx, |this, _, cx| {
                this.undo(cx)
            })
        };
        let discard = |this: &Self, cx: &Context<Self>| {
            this.small(
                "culprit-discard",
                s::DISCARD,
                cx,
                move |this, window, cx| {
                    if answered {
                        this.confirm_discard(window, cx);
                    } else {
                        this.discard(cx);
                    }
                },
            )
        };
        let mut body = v_flex().gap_2();
        // What stopped the last try to go on.
        let job = self.job(cx);
        let job = job.as_ref().map(|j| j.read(cx));
        let (stopped, report) = match job.map(|j| (&j.state, &j.mod_check, j.id)) {
            Some((JobState::Failed(p), report, id)) => {
                (Some(p.clone()), report.clone().map(|r| (r, id)))
            }
            _ => (None, None),
        };
        match &state.next {
            Err(change) => {
                body = body
                    .child(self.title(IconName::CircleAlert, s::CULPRIT_MODS_CHANGED, None, cx))
                    .child(
                        div()
                            .text_sm()
                            .child(s::culprit_mods_changed(&change.to_string())),
                    )
                    .child(
                        h_flex()
                            .gap_2()
                            .child({
                                let (id, search) = (self.id.clone(), search.clone());
                                Button::new("culprit-over")
                                    .small()
                                    .primary()
                                    .label(s::START_OVER)
                                    .on_click(move |_, window, cx| {
                                        open_setup(&id, Begin::Again(search.clone()), window, cx)
                                    })
                            })
                            .child(discard(self, cx)),
                    );
            }
            Ok(CulpritNext::Try(attempt)) => {
                body = if answered || stopped.is_none() {
                    let step = s::culprit_start(search.starts.len() + 1, attempt.starts_left);
                    let next = s::culprit_next(&attempt_text(attempt, search));
                    body.child(self.title(IconName::Search, s::CULPRIT_PAUSED, Some(step), cx))
                        .child(self.render_attempt(next, attempt, search))
                } else {
                    body.child(self.title(IconName::Search, s::CULPRIT_NOT_STARTED, None, cx))
                };
                if let Some(problem) = &stopped {
                    let profile = self.profile(cx);
                    body = body.child(problem_panel("culprit", problem, profile.as_ref(), cx));
                }
                let mut actions = h_flex().gap_2();
                actions = match &report {
                    // Only a search that has not begun is checked.
                    Some((report, id)) => {
                        body = body.children(self.profile(cx).map(|p| {
                            let place = Place::new(&p, PackRuns::Client, Some(*id));
                            report_list("culprit-report", place.now(report, cx), &place, cx)
                        }));
                        actions.child(
                            Button::new("culprit-anyway")
                                .small()
                                .outline()
                                .label(s::SEARCH_ANYWAY)
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.go_on(Some(ModCheck::Off), cx)
                                })),
                        )
                    }
                    None => actions.child(
                        Button::new("culprit-continue")
                            .small()
                            .primary()
                            .label(s::CONTINUE)
                            .disabled(self.busy(cx))
                            .on_click(cx.listener(|this, _, _, cx| this.go_on(None, cx))),
                    ),
                };
                if answered {
                    actions = actions.child(undo(self, cx));
                }
                body = body.child(actions.child(discard(self, cx)));
            }
            Ok(CulpritNext::Done(verdict)) => {
                body = self.render_verdict(body, verdict, search, cx).child(
                    h_flex()
                        .gap_2()
                        .child(
                            Button::new("culprit-close")
                                .small()
                                .outline()
                                .label(s::CLOSE)
                                .on_click(cx.listener(|this, _, _, cx| this.discard(cx))),
                        )
                        .child(undo(self, cx)),
                );
            }
        }
        body.child(self.render_starts(search, cx))
    }

    fn render_verdict(
        &self,
        body: gpui::Div,
        verdict: &CulpritVerdict,
        search: &CulpritSearch,
        cx: &Context<Self>,
    ) -> gpui::Div {
        let text = |text: String| div().text_sm().child(text);
        match verdict {
            CulpritVerdict::NotReproduced => body
                .child(self.title(IconName::CircleCheck, s::CULPRIT_NOT_REPRODUCED, None, cx))
                .child(text(s::CULPRIT_NOT_REPRODUCED_HELP.into())),
            CulpritVerdict::NotMods { kept } if kept.is_empty() => body
                .child(self.title(IconName::CircleAlert, s::CULPRIT_NOT_MODS, None, cx))
                .child(text(s::CULPRIT_NOT_MODS_HELP.into())),
            CulpritVerdict::NotMods { kept } => body
                .child(self.title(IconName::CircleAlert, s::CULPRIT_KEPT_ONLY, None, cx))
                .child(text(s::CULPRIT_KEPT_ONLY_HELP.into()))
                .children(kept.iter().map(|f| self.render_mod(f, None, search, cx))),
            CulpritVerdict::Found {
                culprits,
                leave_out,
                confirmed,
            } => {
                let n: usize = culprits.iter().map(|c| c.parts.len()).sum();
                let title = s::culprit_found(n);
                let mut body = body.child(self.title(IconName::CircleCheck, title, None, cx));
                for (i, culprit) in culprits.iter().enumerate() {
                    if i > 0 {
                        body = body.child(text(s::CULPRIT_ANOTHER.into()));
                    }
                    if culprit.parts.len() > 1 {
                        body = body.child(text(s::CULPRIT_TOGETHER.into()));
                    }
                    for part in &culprit.parts {
                        if part.files.len() > 1 {
                            body = body.child(text(s::CULPRIT_ONE_OF.into()));
                        }
                        let rows = part.files.iter();
                        body =
                            body.children(rows.map(|f| self.render_mod(f, Some(part), search, cx)));
                    }
                }
                // With one mod it is plain which one.
                let all = n > 1 || !confirmed;
                body.when(all, |d| {
                    d.child(text(s::culprit_gone_without(*confirmed).into()))
                        .child(self.names(leave_out, search))
                })
                .child(help(s::CULPRIT_UNCHANGED, cx))
            }
        }
    }

    /// A mod that was found, with what can be done about it.
    fn render_mod(
        &self,
        file: &str,
        part: Option<&CulpritPart>,
        search: &CulpritSearch,
        cx: &Context<Self>,
    ) -> gpui::AnyElement {
        let theme = cx.theme().clone();
        let jar = search.jar(file);
        let title = jar.map_or(file, |j| j.title()).to_owned();
        let version = jar.and_then(|j| j.version.clone()).unwrap_or_default();
        let required_by = part
            .map(|p| &p.required_by)
            .filter(|mods| !mods.is_empty())
            .map(|mods| self.names(mods, search));
        let busy = self.busy(cx);
        let installed = self.tab.upgrade().and_then(|t| t.read(cx).find_file(file));
        let id = |what: &str| SharedString::from(format!("culprit-{what}-{file}"));
        let action = match installed {
            Some(FileState::Installed(row)) => {
                let (tab, profile) = (self.tab.clone(), self.profile(cx));
                Button::new(id("remove"))
                    .small()
                    .outline()
                    .icon(Icon::new(IconName::Trash))
                    .label(s::REMOVE)
                    .disabled(busy)
                    .on_click(move |_, window, cx| {
                        if let Some(p) = &profile {
                            open_remove(p, (*row).clone(), tab.clone(), window, cx);
                        }
                    })
                    .into_any_element()
            }
            Some(FileState::AddedByHand(dir)) => Button::new(id("folder"))
                .small()
                .outline()
                .icon(Icon::new(IconName::FolderOpen))
                .label(s::OPEN_MODS_FOLDER)
                .on_click(move |_, _, cx| cx.open_with_system(&dir))
                .into_any_element(),
            Some(FileState::Gone) => help(s::CULPRIT_REMOVED, cx).into_any_element(),
            None => div().into_any_element(),
        };
        let icon = self.mods().icon(file.to_owned()).titled(title.clone());
        h_flex()
            .gap_3()
            .p_2()
            .rounded(theme.radius)
            .bg(theme.background)
            .border_1()
            .border_color(theme.border)
            .child(icon.size(px(32.)))
            .child(
                v_flex()
                    .flex_1()
                    .min_w_0()
                    .child(
                        h_flex()
                            .gap_2()
                            .text_sm()
                            .child(div().font_medium().child(title))
                            .child(div().text_color(theme.muted_foreground).child(version)),
                    )
                    .child(help(file.to_owned(), cx))
                    .when_some(required_by, |d, by| {
                        d.child(
                            v_flex()
                                .pt_1()
                                .gap_0p5()
                                .child(help(s::NEEDED_BY, cx))
                                .child(by),
                        )
                    }),
            )
            .child(action)
            .into_any_element()
    }

    /// The starts already made, behind a toggle.
    fn render_starts(&self, search: &CulpritSearch, cx: &Context<Self>) -> impl IntoElement {
        let open = self.show_starts;
        let all = search.jars.len();
        let lines: Vec<String> = search
            .starts
            .iter()
            .enumerate()
            .map(|(i, start)| {
                let outcome = outcome_text(start.trial.outcome);
                let line = s::earlier_start(i + 1, start.trial.mods.len(), all, outcome);
                match &start.crash {
                    Some(crash) => format!("{line} ({})", crash.summary),
                    None => line,
                }
            })
            .collect();
        v_flex().when(!lines.is_empty(), |d| {
            d.gap_1()
                .items_start()
                .child(
                    Button::new("culprit-starts")
                        .xsmall()
                        .ghost()
                        .icon(Icon::new(if open {
                            IconName::ChevronDown
                        } else {
                            IconName::ChevronRight
                        }))
                        .label(s::earlier_starts(lines.len()))
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.show_starts = !this.show_starts;
                            cx.notify();
                        })),
                )
                .when(open, |d| {
                    d.children(lines.into_iter().map(|line| help(line, cx)))
                })
        })
    }

    fn title(
        &self,
        icon: IconName,
        title: impl Into<SharedString>,
        right: Option<String>,
        cx: &App,
    ) -> impl IntoElement {
        let theme = cx.theme();
        h_flex()
            .gap_2()
            .child(Icon::new(icon).small().text_color(theme.primary))
            .child(div().flex_1().text_sm().font_medium().child(title.into()))
            .when_some(right, |d, text| d.child(help(text, cx)))
    }

    fn small(
        &self,
        id: &'static str,
        label: &'static str,
        cx: &Context<Self>,
        on_click: impl Fn(&mut Self, &mut Window, &mut Context<Self>) + 'static,
    ) -> Button {
        Button::new(id)
            .small()
            .ghost()
            .label(label)
            .disabled(self.busy(cx) && !self.running)
            .on_click(cx.listener(move |this, _, window, cx| on_click(this, window, cx)))
    }

    fn busy(&self, cx: &App) -> bool {
        AppState::get(cx).jobs.read(cx).profile_busy(&self.id, cx)
    }
}

impl Render for CulpritPanel {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme().clone();
        let job = self.job(cx).filter(|j| j.read(cx).is_running());
        let body = match (job, self.state.clone()) {
            (Some(job), _) => self.render_running(&Running::of(job.read(cx)), cx),
            (None, Some(state)) => self.render_saved(&state, cx),
            (None, None) => {
                return match &self.problem {
                    Some(p) => problem_panel("culprit-read", p, None, cx).into_any_element(),
                    None => div().into_any_element(),
                };
            }
        };
        body.p_3()
            .rounded(theme.radius)
            .border_1()
            .border_color(theme.primary.opacity(0.5))
            .bg(theme.primary.opacity(0.06))
            .into_any_element()
    }
}

/// What the dialog that begins a search starts with.
pub enum Begin {
    /// Nothing chosen but the problem.
    New(CulpritProblem),
    /// The choices of an earlier search, as far as they still fit.
    Again(CulpritSearch),
}

/// The dialog that begins a search in the profile `id`. It replaces an
/// earlier search.
pub fn open_setup(id: &str, begin: Begin, window: &mut Window, cx: &mut App) {
    let Some(profile) = AppState::get(cx).profiles.read(cx).get(id).cloned() else {
        return;
    };
    let view = cx.new(|cx| SetupView::new(profile, begin, window, cx));
    window.open_dialog(cx, move |d, _, _| {
        crate::widgets::enter_for_focused(d)
            .title(s::FIND_CULPRIT)
            .w(px(560.))
            .child(view.clone())
    });
}

/// What the dialog offers to choose from.
struct Choices {
    worlds: Vec<World>,
    /// The Minecraft version cannot open a world by itself.
    too_old: bool,
    /// File name and title of each mod, by title.
    mods: Vec<(String, String)>,
}

struct SetupView {
    profile: Profile,
    problem: CulpritProblem,
    choices: Option<Choices>,
    world: Entity<SelectState<Vec<SharedString>>>,
    more: bool,
    keep: BTreeSet<String>,
    needs: Vec<(String, Vec<String>)>,
    needs_input: Entity<InputState>,
    needs_error: Option<String>,
    starting: bool,
    error: Option<Problem>,
}

impl SetupView {
    fn new(profile: Profile, begin: Begin, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let (problem, earlier) = match begin {
            Begin::New(problem) => (problem, None),
            Begin::Again(search) => (search.problem, Some(search)),
        };
        let none = vec![SharedString::from(s::CULPRIT_NO_WORLD)];
        let world = cx.new(|cx| SelectState::new(none, Some(IndexPath::new(0)), window, cx));
        let needs_input =
            cx.new(|cx| InputState::new(window, cx).placeholder(s::CULPRIT_NEEDS_PLACEHOLDER));
        crate::widgets::on_enter(&needs_input, window, cx, |this, window, cx| {
            this.add_needs(window, cx);
        });
        cx.observe(&world, |_, _, cx| cx.notify()).detach();
        let mut this = Self {
            profile,
            problem,
            choices: None,
            world,
            more: false,
            keep: BTreeSet::new(),
            needs: Vec::new(),
            needs_input,
            needs_error: None,
            starting: false,
            error: None,
        };
        this.load(earlier, window, cx);
        this
    }

    /// Read what there is to choose from, then choose as `earlier` did.
    fn load(
        &mut self,
        earlier: Option<CulpritSearch>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let (services, profile) = (AppState::services(cx), self.profile.clone());
        let work = background::run(move || -> Result<Choices, LauncherError> {
            let launcher = services.launcher_for(&profile);
            let installed = mods::installed(&launcher.mods(&profile)?)?;
            // A mod that is switched off is not in the search.
            let runs = |r: &mods::InstalledRow| !r.file_missing && !r.installed.off;
            let recorded = installed.rows.into_iter().filter(runs);
            let untracked = installed.untracked.into_iter().filter(|u| !u.off);
            let mut mods: Vec<(String, String)> = recorded
                .map(|r| (r.installed.file_name, r.installed.title))
                .chain(untracked.map(|u| (u.file.clone(), u.file)))
                .collect();
            mods.sort_by_key(|(_, title)| title.to_lowercase());
            Ok(Choices {
                worlds: launcher.worlds()?,
                too_old: launcher.opens_worlds(&profile.version) == Some(false),
                mods,
            })
        });
        cx.spawn_in(window, async move |this, cx| {
            let result = work.await;
            this.update_in(cx, |this, window, cx| {
                match result {
                    Ok(Ok(choices)) => {
                        let mut names = vec![SharedString::from(s::CULPRIT_NO_WORLD)];
                        names.extend(choices.worlds.iter().map(|w| w.name.clone().into()));
                        let world = earlier.as_ref().and_then(|s| s.world.as_ref());
                        let chosen = world.and_then(|folder| {
                            choices.worlds.iter().position(|w| w.folder == *folder)
                        });
                        let row = chosen.map_or(0, |i| i + 1);
                        this.world.update(cx, |w, cx| {
                            w.set_items(names, window, cx);
                            w.set_selected_index(Some(IndexPath::new(row)), window, cx);
                        });
                        if let Some(earlier) = &earlier {
                            this.choose_rules(&earlier.rules, &choices);
                        }
                        this.choices = Some(choices);
                    }
                    Ok(Err(e)) => this.error = Some(Problem::from_error(&e)),
                    Err(e) => this.error = Some(Problem::new(e)),
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// Take over the rules of an earlier search about mods that are still
    /// there.
    fn choose_rules(&mut self, rules: &CulpritRules, choices: &Choices) {
        let there = |file: &&String| choices.mods.iter().any(|(f, _)| f == *file);
        self.keep = rules.keep.iter().filter(there).cloned().collect();
        for (one, needed) in rules.needs.iter().filter(|(one, _)| there(one)) {
            let needed: Vec<String> = needed.iter().filter(there).cloned().collect();
            if !needed.is_empty() {
                self.needs.push((one.clone(), needed));
            }
        }
        self.more = !self.keep.is_empty() || !self.needs.is_empty();
    }

    /// The chosen world; the first row is "None".
    fn chosen_world(&self, cx: &App) -> Option<&World> {
        let row = self.world.read(cx).selected_index(cx)?.row;
        self.choices.as_ref()?.worlds.get(row.checked_sub(1)?)
    }

    /// Take in the requirement that was typed. False if it is not one.
    fn add_needs(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let text = self.needs_input.read(cx).value().trim().to_owned();
        self.needs_error = None;
        if !text.is_empty() {
            match culprit::parse_needs(&text) {
                Ok(needs) => {
                    self.needs.push(needs);
                    self.needs_input
                        .update(cx, |i, cx| i.set_value("", window, cx));
                }
                Err(e) => self.needs_error = Some(e),
            }
        }
        cx.notify();
        self.needs_error.is_none()
    }

    fn start(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        // One that was typed but not added is meant too.
        if !self.add_needs(window, cx) {
            return;
        }
        let options = CulpritOptions {
            problem: self.problem,
            world: match self.problem {
                CulpritProblem::StartCrash => None,
                CulpritProblem::Other => self.chosen_world(cx).map(|w| w.folder.clone()),
            },
            keep: self.keep.iter().cloned().collect(),
            needs: self.needs.clone(),
        };
        let (services, profile) = (AppState::services(cx), self.profile.clone());
        let work = background::run(move || {
            services
                .launcher_for(&profile)
                .new_culprit_search(&profile, &options)
        });
        self.starting = true;
        self.error = None;
        cx.notify();
        cx.spawn_in(window, async move |this, cx| {
            let result = work.await;
            this.update_in(cx, |this, window, cx| {
                this.starting = false;
                match result {
                    Ok(Ok(search)) => {
                        start(&this.profile, search, None, cx);
                        window.close_dialog(cx);
                    }
                    Ok(Err(e)) => this.error = Some(Problem::from_error(&e)),
                    Err(e) => this.error = Some(Problem::new(e)),
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    fn render_more(&self, cx: &Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        let of = ModsOf::new(&self.profile, PackRuns::Client);
        let mods = self.choices.iter().flat_map(|c| &c.mods).enumerate();
        let keep = mods.map(|(i, (file, title))| {
            let kept = file.clone();
            Checkbox::new(("culprit-keep", i))
                .child(of.icon(file).titled(title.clone()).with_title())
                .accessibility_label(title.clone())
                .checked(self.keep.contains(file))
                .on_click(cx.listener(move |this, checked: &bool, _, cx| {
                    if *checked {
                        this.keep.insert(kept.clone());
                    } else {
                        this.keep.remove(&kept);
                    }
                    cx.notify();
                }))
        });
        let needs = self.needs.iter().enumerate().map(|(i, (one, needed))| {
            h_flex()
                .gap_2()
                .child(
                    div()
                        .text_sm()
                        .font_family("monospace")
                        .child(format!("{one}={}", needed.join(","))),
                )
                .child(
                    Button::new(("culprit-needs", i))
                        .xsmall()
                        .ghost()
                        .icon(Icon::new(IconName::X))
                        .tooltip(s::REMOVE)
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.needs.remove(i);
                            cx.notify();
                        })),
                )
        });
        v_flex()
            .gap_2()
            .child(div().text_sm().font_medium().child(s::CULPRIT_KEEP))
            .child(help(s::CULPRIT_KEEP_HELP, cx))
            .child(
                v_flex()
                    .id("culprit-keep-list")
                    .gap_1p5()
                    .p_2()
                    .max_h(px(160.))
                    .overflow_y_scroll()
                    .rounded(theme.radius)
                    .border_1()
                    .border_color(theme.border)
                    .children(keep),
            )
            .child(div().pt_2().text_sm().font_medium().child(s::CULPRIT_NEEDS))
            .child(help(s::CULPRIT_NEEDS_HELP, cx))
            .children(needs)
            .child(
                h_flex()
                    .gap_2()
                    .child(div().flex_1().child(Input::new(&self.needs_input).small()))
                    .child(
                        Button::new("culprit-add-needs")
                            .small()
                            .outline()
                            .label(s::ADD)
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.add_needs(window, cx);
                            })),
                    ),
            )
            .when_some(self.needs_error.clone(), |d, e| {
                d.child(div().text_xs().text_color(theme.danger).child(e))
            })
    }
}

impl Render for SetupView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let problems = [CulpritProblem::StartCrash, CulpritProblem::Other];
        let chosen = problems.iter().position(|p| *p == self.problem);
        let world_help = self.chosen_world(cx).map(|_| {
            if self.choices.as_ref().is_some_and(|c| c.too_old) {
                s::CULPRIT_WORLD_TOO_OLD
            } else {
                s::CULPRIT_WORLD_HELP
            }
        });
        v_flex()
            .gap_4()
            .child(div().text_sm().child(s::CULPRIT_HELP))
            .child(
                v_flex()
                    .gap_2()
                    .child(div().text_sm().font_medium().child(s::CULPRIT_PROBLEM))
                    .child(
                        RadioGroup::vertical("culprit-problem")
                            .child(
                                Radio::new("culprit-start-crash")
                                    .label(s::CULPRIT_START_CRASH)
                                    .child(help(s::CULPRIT_START_CRASH_HELP, cx)),
                            )
                            .child(
                                Radio::new("culprit-other")
                                    .label(s::CULPRIT_OTHER)
                                    .child(help(s::CULPRIT_OTHER_HELP, cx)),
                            )
                            .selected_index(chosen)
                            .on_click(cx.listener(move |this, i: &usize, _, cx| {
                                this.problem = problems[*i];
                                cx.notify();
                            })),
                    ),
            )
            // Before its title screen the game opens no world.
            .when(self.problem == CulpritProblem::Other, |d| {
                d.child(
                    v_flex()
                        .gap_1()
                        .child(label_row(
                            s::CULPRIT_WORLD,
                            div().w(px(320.)).child(Select::new(&self.world).small()),
                        ))
                        .children(world_help.map(|text| help(text, cx))),
                )
            })
            .child(
                h_flex().child(
                    Button::new("culprit-more")
                        .small()
                        .ghost()
                        .icon(Icon::new(if self.more {
                            IconName::ChevronDown
                        } else {
                            IconName::ChevronRight
                        }))
                        .label(s::MORE_OPTIONS)
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.more = !this.more;
                            cx.notify();
                        })),
                ),
            )
            .when(self.more, |d| d.child(self.render_more(cx)))
            .when_some(self.error.clone(), |d, p| {
                d.child(problem_panel("culprit-setup", &p, None, cx))
            })
            .child(
                h_flex().justify_end().child(
                    Button::new("culprit-start")
                        .primary()
                        .label(s::START_SEARCH)
                        .loading(self.starting)
                        .disabled(self.starting || self.choices.is_none())
                        .on_click(cx.listener(|this, _, window, cx| this.start(window, cx))),
                ),
            )
    }
}
