//! Updating a modpack as a whole: the dialog that says what changes and what
//! stays as the user has it, and the line that takes the update back.

use std::collections::HashMap;
use std::ops::Range;
use std::sync::PoisonError;

use ferrite_app::Problem;
use ferrite_app::flows::modpack::{self, PreparedUpdate};
use ferrite_app::jobs::CancelToken;
use ferrite_launcher::modpacks::{FileChange, LastUpdate, PackUndo, Take, UpdatePlan, Updated};
use ferrite_launcher::{
    ImportEvent, LauncherError, ModpackError, ModpackUpdate, PackRuns, PackSource, Profile,
    UpdateRun,
};
use gpui::{
    AnyElement, App, AppContext as _, Context, Entity, InteractiveElement as _, IntoElement,
    ParentElement as _, Render, StatefulInteractiveElement as _, Styled as _, Window, div,
    prelude::FluentBuilder as _, px,
};
use gpui_component::button::{Button, ButtonVariants as _};
use gpui_component::checkbox::Checkbox;
use gpui_component::notification::Notification;
use gpui_component::scroll::ScrollableElement as _;
use gpui_component::{
    ActiveTheme as _, Disableable as _, Icon, Sizable as _, StyledExt as _, WindowExt as _, h_flex,
    v_flex,
};
use gpui_kit_assets::IconName;

use super::installed_mods::affected;
use super::mod_change::{is_busy, made_for};
use super::problem::problem_panel;
use super::server_tab::server_key;
use crate::background;
use crate::mod_icons::{ModIcon, ModNames, ModsOf, dialog_title};
use crate::models::jobs::{Job, JobKind, JobSpec, JobState, Reporter};
use crate::models::updates::Item;
use crate::rows::rows;
use crate::state::AppState;
use crate::strings as s;
use crate::widgets::help;

/// How high a line of what changes is, and how many show before they
/// scroll. The half one says that there are more.
const LINE: f32 = 24.;
const LINES: f32 = 10.5;

fn key(profile: &Profile, runs: PackRuns) -> String {
    match runs {
        PackRuns::Client => profile.id.clone(),
        PackRuns::Server => server_key(&profile.id),
    }
}

fn place(profile: &Profile, runs: PackRuns) -> String {
    match runs {
        PackRuns::Client => profile.name.clone(),
        PackRuns::Server => s::server_of(&profile.name),
    }
}

/// Say what the newer version that was found of the modpack `key` changes,
/// and put it in place when the user says so.
pub fn open(profile: &Profile, runs: PackRuns, key: &str, window: &mut Window, cx: &mut App) {
    let updates = AppState::updates(cx);
    let entry = updates.read(cx).get(&profile.id, runs);
    let Some(update) = entry.and_then(|e| e.found.of_pack(key)).cloned() else {
        return;
    };
    let version = update.latest.version_number.clone();
    let title = s::update_pack_to(&update.name, &version);
    let icon = ModsOf::new(profile, runs).icon(&update.name);
    let view = cx.new(|cx| UpdateView::new(profile.clone(), runs, update, cx));
    window.open_dialog(cx, move |d, _, _| {
        crate::widgets::enter_for_focused(d)
            .title(dialog_title(icon.clone(), title.clone()))
            .w(px(620.))
            .child(view.clone())
    });
}

struct UpdateView {
    profile: Profile,
    runs: PackRuns,
    update: ModpackUpdate,
    /// Stops the downloads when the dialog closes.
    cancel: CancelToken,
    loading: bool,
    prepared: Option<PreparedUpdate>,
    take: Take,
    problem: Option<Problem>,
    /// The version is for another Minecraft version or loader.
    unfit: bool,
}

impl Drop for UpdateView {
    fn drop(&mut self) {
        self.cancel.cancel();
    }
}

/// A line of what changes: its sign, what it says, and the mod it is about.
fn line(plan: &UpdatePlan, i: usize) -> (IconName, String, Option<&str>) {
    let icon = |change: FileChange| match change {
        FileChange::Added => IconName::Plus,
        FileChange::Changed => IconName::ArrowUp,
        FileChange::Removed => IconName::Minus,
    };
    let Some(m) = plan.mods.get(i) else {
        let (path, change) = &plan.files[i - plan.mods.len()];
        return (icon(*change), path.to_string(), None);
    };
    let (change, text) = match (&m.from, &m.to) {
        (Some(from), Some(to)) => (FileChange::Changed, s::from_to(&m.title, from, to)),
        (None, _) => (FileChange::Added, m.name()),
        (Some(_), None) => (FileChange::Removed, m.name()),
    };
    (icon(change), text, Some(&m.title))
}

/// How many mods are updated, added and removed, and how many other files
/// change.
fn counts(plan: &UpdatePlan) -> String {
    let mods = |of: fn(bool, bool) -> bool| {
        let is = plan.mods.iter();
        is.filter(|m| of(m.from.is_some(), m.to.is_some())).count()
    };
    s::pack_changes(
        mods(|from, to| from && to),
        mods(|from, _| !from),
        mods(|_, to| !to),
        plan.files.len(),
    )
}

impl UpdateView {
    fn new(
        profile: Profile,
        runs: PackRuns,
        update: ModpackUpdate,
        cx: &mut Context<Self>,
    ) -> Self {
        let mut this = Self {
            profile,
            runs,
            unfit: !update.fits,
            update,
            cancel: CancelToken::new(),
            loading: false,
            prepared: None,
            take: Take::default(),
            problem: None,
        };
        if !this.unfit {
            this.prepare(cx);
        }
        this
    }

    fn prepare(&mut self, cx: &mut Context<Self>) {
        let (services, profile, runs) = (AppState::services(cx), self.profile.clone(), self.runs);
        let (key, version) = (self.update.key.clone(), self.update.latest.id.clone());
        let cancel = self.cancel.clone();
        let work = background::run(move || {
            let launcher = services.launcher_for(&profile);
            modpack::prepare_update(&launcher, &profile, runs, &key, &version, &cancel, &|_| {})
        });
        self.loading = true;
        self.problem = None;
        cx.notify();
        cx.spawn(async move |this, cx| {
            let result = work.await;
            this.update(cx, |this, cx| {
                this.loading = false;
                match result {
                    Ok(Ok(prepared)) => this.prepared = Some(prepared),
                    // The pack itself may say something else than its page.
                    Ok(Err(LauncherError::Modpack(ModpackError::OtherTarget { .. }))) => {
                        this.unfit = true
                    }
                    Ok(Err(e)) => this.problem = Some(Problem::from_error(&e)),
                    Err(e) => this.problem = Some(Problem::new(e)),
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    fn start(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(prepared) = self.prepared.take() {
            start_update(&self.profile, prepared, self.take, cx);
            window.close_dialog(cx);
        }
    }

    /// It would need another profile.
    fn render_unfit(&self, cx: &App) -> AnyElement {
        let made_for = made_for(&self.update.latest);
        let source = PackSource::version(
            self.update.source,
            self.update.project_id.clone(),
            self.update.latest.id.clone(),
        );
        let here = AppState::updates(cx);
        let here = here.read(cx).target(&self.profile.id, self.runs);
        let here = here.map(|t| t.to_string()).unwrap_or_default();
        v_flex()
            .gap_3()
            .child(div().text_sm().child(s::pack_for_other(&made_for, &here)))
            .child(
                h_flex().justify_end().gap_2().child(cancel_button()).child(
                    Button::new("profile-from-pack")
                        .primary()
                        .label(s::PROFILE_FROM_PACK)
                        .on_click(move |_, window, cx| {
                            window.close_dialog(cx);
                            super::add_profile::open_with_pack(source.clone(), window, cx);
                        }),
                ),
            )
            .into_any_element()
    }

    fn render_changes(
        &self,
        plan: &UpdatePlan,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let theme = cx.theme().clone();
        let n = plan.mods.len() + plan.files.len();
        if n == 0 {
            return help(s::PACK_CHANGES_NOTHING, cx).into_any_element();
        }
        let build = cx.processor(|this, range: Range<usize>, _, cx| {
            let theme = cx.theme().clone();
            let Some(prepared) = &this.prepared else {
                return Vec::new();
            };
            let of = ModsOf::new(&this.profile, this.runs);
            let lines = range.map(|i| line(&prepared.plan, i));
            lines
                .map(|(icon, text, title)| {
                    let color = match icon {
                        IconName::Minus => theme.danger,
                        _ => theme.success,
                    };
                    h_flex()
                        .h(px(LINE))
                        .gap_2()
                        .pr_4()
                        .text_sm()
                        .child(Icon::new(icon).xsmall().flex_none().text_color(color))
                        .children(title.map(|t| of.icon(t.to_owned())))
                        .child(div().min_w_0().truncate().child(text))
                        .into_any_element()
                })
                .collect::<Vec<_>>()
        });
        let height = (window.viewport_size().height - px(420.)).clamp(px(96.), px(LINE * LINES));
        div()
            .rounded(theme.radius)
            .border_1()
            .border_color(theme.border)
            .py_1()
            .pl_2()
            .child(
                v_flex()
                    .h(px(LINE * n as f32).min(height))
                    .overflow_y_scrollbar()
                    .id("pack-changes")
                    .child(rows(n, px(LINE), build)),
            )
            .into_any_element()
    }

    /// What stays as the user has it, with the way to have it otherwise.
    fn render_own(&self, plan: &UpdatePlan, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme().clone();
        let muted = |text: String| {
            let small = div().text_xs().text_color(theme.muted_foreground);
            small.child(text)
        };
        let of = ModsOf::new(&self.profile, self.runs);
        let own_mods: Vec<ModIcon> = plan
            .own_mods
            .iter()
            .map(|m| {
                of.icon(&m.title)
                    .titled(s::own_mod(&m.title, &m.version, &m.of_pack))
            })
            .collect();
        let own_files: Vec<String> = plan.own_files.iter().map(|p| p.to_string()).collect();
        let anything = !own_mods.is_empty() || !own_files.is_empty() || !plan.gone.is_empty();
        let take = |id: &'static str, label: String, on: bool, set: fn(&mut Take, bool)| {
            Checkbox::new(id)
                .label(label)
                .checked(on)
                .on_click(cx.listener(move |this, on: &bool, _, cx| {
                    set(&mut this.take, *on);
                    cx.notify();
                }))
        };
        v_flex()
            .gap_2()
            .when(anything, |d| {
                d.child(div().text_sm().font_medium().child(s::PACK_YOURS_STAYS))
            })
            .when(!own_mods.is_empty(), |d| {
                d.child(
                    v_flex()
                        .gap_0p5()
                        .child(ModNames::new(own_mods.clone()))
                        .child(take(
                            "take-mods",
                            s::take_pack_mods(own_mods.len()),
                            self.take.mods,
                            |t, on| t.mods = on,
                        )),
                )
            })
            .when(!own_files.is_empty(), |d| {
                d.child(
                    v_flex()
                        .gap_0p5()
                        .child(muted(s::some_of(&own_files)))
                        .child(take(
                            "take-files",
                            s::take_pack_files(own_files.len()),
                            self.take.files,
                            |t, on| t.files = on,
                        )),
                )
            })
            .when(!plan.gone.is_empty(), |d| {
                let words = muted(s::PACK_GONE.into());
                d.child(v_flex().gap_0p5().child(words).child(of.names(&plan.gone)))
            })
            .when(!plan.needed.is_empty(), |d| {
                let needed = ModNames::new(affected(&of, &plan.needed));
                let words = muted(s::STAYS_NEEDED.into());
                d.child(v_flex().gap_0p5().child(words).child(needed))
            })
    }

    fn render_plan(
        &self,
        plan: &UpdatePlan,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let theme = cx.theme().clone();
        let busy = is_busy(&self.profile, self.runs, cx);
        let mut notes = Vec::new();
        if let Some(l) = &plan.loader {
            let name = self.profile.loader.as_ref().map(|l| l.kind.name());
            let [from, to] = [&l.from, &l.to].map(|v| v.as_deref().unwrap_or_default());
            notes.push(s::from_to(name.unwrap_or_default(), from, to));
        }
        if !plan.by_hand.is_empty() {
            notes.push(s::pack_by_hand(plan.by_hand.len()));
        }
        if plan.guessed {
            let from = plan.from.as_deref().unwrap_or_default();
            notes.push(s::pack_guessed(from));
        }
        let warn = |text: &str| {
            let small = div().text_xs().text_color(theme.warning);
            small.child(text.to_owned())
        };
        v_flex()
            .gap_3()
            .child(div().text_sm().font_medium().child(counts(plan)))
            .child(self.render_changes(plan, window, cx))
            .child(
                div()
                    .id("pack-own")
                    .max_h(px(220.))
                    .overflow_y_scroll()
                    .child(
                        v_flex()
                            .gap_2()
                            .children(notes.into_iter().map(|n| div().text_sm().child(n)))
                            .child(self.render_own(plan, cx)),
                    ),
            )
            .child(help(s::PACK_UPDATE_HELP, cx))
            .when(busy, |d| d.child(warn(s::MODS_LOCKED)))
            .child(
                h_flex().justify_end().gap_2().child(cancel_button()).child(
                    Button::new("update-pack-now")
                        .primary()
                        .icon(Icon::new(IconName::ArrowUp))
                        .label(s::UPDATE)
                        .disabled(busy)
                        .on_click(cx.listener(|this, _, window, cx| this.start(window, cx))),
                ),
            )
            .into_any_element()
    }
}

fn cancel_button() -> Button {
    Button::new("pack-update-cancel")
        .ghost()
        .label(s::CANCEL)
        .on_click(|_, window, cx| window.close_dialog(cx))
}

impl Render for UpdateView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if self.unfit {
            return self.render_unfit(cx);
        }
        if let Some(prepared) = self.prepared.take() {
            let body = self.render_plan(&prepared.plan, window, cx);
            self.prepared = Some(prepared);
            return body;
        }
        let problem = self.problem.as_ref();
        let problem = problem
            .map(|p| problem_panel("pack-update", p, Some(&self.profile), cx).into_any_element());
        let failed = problem.is_some();
        v_flex()
            .gap_3()
            .children(problem)
            .when(self.loading, |d| {
                let version = &self.update.latest.version_number;
                d.child(help(s::comparing_pack(version), cx))
            })
            .child(
                h_flex()
                    .justify_end()
                    .gap_2()
                    .child(cancel_button())
                    .when(failed, |d| {
                        d.child(
                            Button::new("pack-update-again")
                                .outline()
                                .label(s::TRY_AGAIN)
                                .on_click(cx.listener(|this, _, _, cx| this.prepare(cx))),
                        )
                    }),
            )
            .into_any_element()
    }
}

/// Make the update, as a job.
fn start_update(profile: &Profile, mut prepared: PreparedUpdate, take: Take, cx: &mut App) {
    let services = AppState::services(cx);
    let downloads = AppState::downloads(cx).read(cx).lock();
    let runs = prepared.runs;
    let version = prepared.plan.to.clone().unwrap_or_default();
    let pack = format!("{} {version}", prepared.plan.name);
    let spec = JobSpec {
        kind: JobKind::Mods,
        title: s::job_update_pack(&pack, &place(profile, runs)),
        profile: Some(key(profile, runs)),
        stop: None,
    };
    let to = HashMap::from([(Item::Pack(prepared.plan.key.clone()), version)]);
    let id = profile.id.clone();
    let profile = profile.clone();
    let job = AppState::jobs(cx).update(cx, |jobs, cx| {
        jobs.start(
            spec,
            move |r: &Reporter<ImportEvent>| -> Result<(Updated, usize), LauncherError> {
                let launcher = services.launcher_for(&profile);
                let (updated, _) = modpack::update(
                    &launcher,
                    &mut prepared,
                    take,
                    &profile,
                    &[],
                    &r.cancel,
                    &|e| r.emit(e),
                )?;
                let mut missing = updated.record.blocked.len();
                if missing > 0 {
                    // Not while the watch does the same.
                    let _one = downloads.lock().unwrap_or_else(PoisonError::into_inner);
                    let folders = modpack::default_downloads();
                    if let Ok(filled) = launcher.fill_modpack(&profile, &folders) {
                        missing = filled.missing.len();
                    }
                }
                Ok((updated, missing))
            },
            |job, e| match e {
                ImportEvent::Download(p) => job.progress.download(s::DOWNLOADING_PACK_FILES, &p),
                ImportEvent::Overrides { done, total } => {
                    job.progress.stage(s::COPYING_PACK_FILES);
                    job.progress.done = done as u64;
                    job.progress.total = total as u64;
                }
            },
            move |job, result, cx| {
                // The loader version may be another one, too.
                AppState::reload_from_disk(cx);
                match result {
                    Ok((updated, missing)) => {
                        job.notes.push(s::pack_updated(&pack));
                        if !updated.already.is_empty() {
                            job.notes.push(s::already_there(&updated.already));
                        }
                        if !updated.client_only.is_empty() {
                            job.notes
                                .push(s::client_only_left_out(&updated.client_only));
                        }
                        if missing > 0 {
                            job.warnings.push(s::missing_files(missing));
                            AppState::downloads(cx).update(cx, |d, cx| d.watch(cx));
                        }
                        JobState::Succeeded
                    }
                    Err(LauncherError::Modpack(ModpackError::Cancelled))
                    | Err(LauncherError::Cancelled) => JobState::Cancelled,
                    Err(e) => JobState::Failed(Problem::from_error(&e)),
                }
            },
            cx,
        )
    });
    AppState::updates(cx).update(cx, |m, cx| m.work(&id, runs, to, &job, cx));
}

/// Whether the game failed after the update.
pub fn has_failed(last: &LastUpdate) -> bool {
    !last.again && last.run == Some(UpdateRun::Failed)
}

/// The way back or forward again, for beside the list.
pub fn undo_beside(last: &LastUpdate, profile: &Profile, runs: PackRuns, busy: bool) -> Button {
    let label = match last.again {
        true => s::REDO_PACK_UPDATE,
        false => s::UNDO_PACK_UPDATE,
    };
    undo_button("undo-pack-update", last.again, profile, runs)
        .ghost()
        .label(label)
        .tooltip(last_text(last))
        .disabled(busy)
}

fn last_text(last: &LastUpdate) -> String {
    let ago = s::ago(last.since, ferrite_accounts::auth::now_unix());
    let [from, to] = [&last.from, &last.to].map(|v| v.as_deref().unwrap_or_default());
    match (last.again, has_failed(last)) {
        (true, _) => s::pack_update_undone(&last.name, from),
        (_, true) => s::pack_update_failed(&last.name, from, &ago),
        _ => s::last_pack_update(&last.name, to, from, &ago),
    }
}

/// The last update of a modpack, with the way back or forward again.
pub fn last_update(
    last: &LastUpdate,
    profile: &Profile,
    runs: PackRuns,
    busy: bool,
    cx: &App,
) -> impl IntoElement {
    let theme = cx.theme();
    let failed = has_failed(last);
    let text = last_text(last);
    let button = undo_button("undo-pack-update", last.again, profile, runs).disabled(busy);
    h_flex()
        .gap_2()
        .px_3()
        .py_1p5()
        .rounded(theme.radius)
        .border_1()
        .border_color(theme.border)
        .when(failed, |d| {
            d.border_color(theme.warning.opacity(0.5))
                .bg(theme.warning.opacity(0.1))
        })
        .text_sm()
        .child(div().flex_1().min_w_0().child(text))
        .child(if failed {
            button.primary()
        } else {
            button.outline()
        })
}

fn undo_label(again: bool) -> &'static str {
    if again {
        s::REDO_UPDATE
    } else {
        s::UNDO_UPDATE
    }
}

fn undo_button(id: &'static str, again: bool, profile: &Profile, runs: PackRuns) -> Button {
    let profile = profile.clone();
    let icon = match again {
        true => IconName::Redo2,
        false => IconName::Undo2,
    };
    Button::new(id)
        .small()
        .icon(Icon::new(icon))
        .label(undo_label(again))
        .on_click(move |_, window, cx| open_undo(&profile, runs, window, cx))
}

/// What a failed launch says when a modpack was updated before it.
pub fn offer(last: &LastUpdate, profile: &Profile) -> AnyElement {
    let version = last.from.as_deref().unwrap_or_default();
    let text = s::pack_updated_before_failure(&last.name, version);
    h_flex()
        .gap_2()
        .text_sm()
        .child(div().flex_1().min_w_0().child(text))
        .child(undo_button("offer-undo-pack", false, profile, PackRuns::Client).primary())
        .into_any_element()
}

/// Say what taking the last update of a modpack back changes, and do it
/// when the player says so.
fn open_undo(profile: &Profile, runs: PackRuns, window: &mut Window, cx: &mut App) {
    let services = AppState::services(cx);
    let p = profile.clone();
    let work = background::run(move || services.launcher_for(&p).plan_modpack_undo(runs, &p));
    let view = cx.new(|cx: &mut Context<UndoView>| {
        cx.spawn(async move |this, cx| {
            let result = work.await;
            this.update(cx, |this, cx| {
                this.loading = false;
                match result {
                    Ok(Ok(undo)) => this.undo = undo,
                    Ok(Err(e)) => this.problem = Some(Problem::from_error(&e)),
                    Err(e) => this.problem = Some(Problem::new(e)),
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
        UndoView {
            profile: profile.clone(),
            runs,
            loading: true,
            undo: None,
            problem: None,
            job: None,
        }
    });
    window.open_dialog(cx, move |d, _, cx| {
        let undo = view.read(cx).undo.as_ref();
        let again = undo.is_some_and(|u| u.update.again);
        d.title(undo_label(again)).w(px(560.)).child(view.clone())
    });
}

struct UndoView {
    profile: Profile,
    runs: PackRuns,
    loading: bool,
    undo: Option<PackUndo>,
    problem: Option<Problem>,
    job: Option<Entity<Job>>,
}

impl UndoView {
    fn start(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(undo) = self.undo.clone() else {
            return;
        };
        let (services, profile, runs) = (AppState::services(cx), self.profile.clone(), self.runs);
        let again = undo.update.again;
        let version = undo.update.to.clone().unwrap_or_default();
        let done = s::pack_updated(&format!("{} {version}", undo.update.name));
        let spec = JobSpec {
            kind: JobKind::Mods,
            title: s::job_undo(&place(&profile, runs), again),
            profile: Some(key(&profile, runs)),
            stop: None,
        };
        let note = done.clone();
        let job = AppState::jobs(cx).update(cx, |jobs, cx| {
            jobs.start(
                spec,
                move |_: &Reporter<()>| -> Result<(), LauncherError> {
                    let launcher = services.launcher_for(&profile);
                    launcher.undo_modpack_update(runs, &profile, &undo)
                },
                |_, ()| {},
                move |job, result, cx| {
                    AppState::reload_from_disk(cx);
                    match result {
                        Ok(()) => {
                            job.notes.push(note.clone());
                            JobState::Succeeded
                        }
                        Err(e) => JobState::Failed(Problem::from_error(&e)),
                    }
                },
                cx,
            )
        });
        cx.observe_in(&job, window, move |this, job, window, cx| {
            match &job.read(cx).state {
                JobState::Succeeded => {
                    window.push_notification(Notification::success(done.clone()), cx);
                    window.close_dialog(cx);
                }
                JobState::Failed(problem) => {
                    this.problem = Some(problem.clone());
                    this.undo = None;
                }
                _ => return,
            }
            this.job = None;
            cx.notify();
        })
        .detach();
        self.job = Some(job);
        cx.notify();
    }
}

impl Render for UndoView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let busy = is_busy(&self.profile, self.runs, cx);
        let nothing = !self.loading && self.undo.is_none() && self.problem.is_none();
        let again = self.undo.as_ref().is_some_and(|u| u.update.again);
        let of = ModsOf::new(&self.profile, self.runs);
        let muted = cx.theme().muted_foreground;
        let stay = |what: AnyElement| {
            let words = div().text_sm().text_color(muted).child(s::CHANGED_SINCE);
            v_flex().gap_1().child(words).child(what).into_any_element()
        };
        let lines = self.undo.as_ref().map(|undo| {
            let [from, to] =
                [&undo.update.from, &undo.update.to].map(|v| v.as_deref().unwrap_or_default());
            let text = s::from_to(&undo.update.name, from, to);
            let icon = of.icon(&undo.update.name).titled(text);
            let mut lines = vec![icon.with_title().text_sm().into_any_element()];
            if !undo.mods_stay.is_empty() {
                lines.push(stay(of.names(&undo.mods_stay).into_any_element()));
            }
            if !undo.files_stay.is_empty() {
                let files: Vec<String> = undo.files_stay.iter().map(|p| p.to_string()).collect();
                let files = div().text_sm().child(s::some_of(&files));
                lines.push(stay(files.into_any_element()));
            }
            lines
        });
        v_flex()
            .gap_3()
            .when(self.loading, |d| d.child(help(s::LOADING, cx)))
            .when(nothing, |d| d.child(help(s::NOTHING_TO_UNDO, cx)))
            .children(lines.into_iter().flatten())
            .when(self.undo.is_some(), |d| {
                d.child(help(s::UNDO_PACK_HELP, cx))
            })
            .when_some(self.problem.as_ref(), |d, p| {
                d.child(problem_panel("undo-pack", p, Some(&self.profile), cx))
            })
            .child(
                h_flex().justify_end().gap_2().child(cancel_button()).child(
                    Button::new("undo-pack-confirm")
                        .primary()
                        .label(undo_label(again))
                        .loading(self.job.is_some())
                        .disabled(busy || self.undo.is_none())
                        .on_click(cx.listener(|this, _, window, cx| this.start(window, cx))),
                ),
            )
    }
}
