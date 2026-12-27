//! Undoing the last update of a profile's mods, and making it again: the
//! line that offers it in the Mods tab and after the game failed, and the
//! dialog that says what changes before anything does.

use ferrite_app::Problem;
use ferrite_app::flows::undo;
use ferrite_launcher::{LauncherError, ModUndo, PackRuns, Profile, UndoPlan, UndoStep, UpdateRun};
use gpui::{
    AnyElement, App, AppContext as _, Context, Entity, InteractiveElement as _, IntoElement,
    ParentElement as _, Render, StatefulInteractiveElement as _, Styled as _, Window, div,
    prelude::FluentBuilder as _, px,
};
use gpui_component::button::{Button, ButtonVariants as _};
use gpui_component::notification::Notification;
use gpui_component::{
    ActiveTheme as _, Disableable as _, Icon, Sizable as _, WindowExt as _, h_flex, v_flex,
};
use gpui_kit_assets::IconName;

use super::problem::problem_panel;
use crate::background;
use crate::mod_icons::{Line, ModIcon, ModsOf, lines_panel};
use crate::models::jobs::{Job, JobKind, JobSpec, JobState, Reporter};
use crate::state::AppState;
use crate::strings as s;
use crate::widgets::help;

fn label(again: bool) -> &'static str {
    if again {
        s::REDO_UPDATE
    } else {
        s::UNDO_UPDATE
    }
}

fn icon(again: bool) -> IconName {
    if again {
        IconName::Redo2
    } else {
        IconName::Undo2
    }
}

/// Whether the game failed after the update.
pub fn has_failed(plan: &UndoPlan) -> bool {
    !plan.again && plan.run == Some(UpdateRun::Failed)
}

/// The way back or forward again, for beside the list. It does not take a
/// line of its own: the list would move under the pointer when the first
/// update was made.
pub fn undo_button(plan: &UndoPlan, profile: &Profile, busy: bool) -> Button {
    let ago = s::ago(plan.since, ferrite_accounts::auth::now_unix());
    let text = match plan.again {
        true => s::update_undone(undo::updated(plan)),
        false => s::last_update(undo::updated(plan), &ago),
    };
    let p = profile.clone();
    Button::new("undo-update")
        .small()
        .ghost()
        .icon(Icon::new(icon(plan.again)))
        .label(label(plan.again))
        .tooltip(text)
        .disabled(busy)
        .on_click(move |_, window, cx| open(&p, window, cx))
}

/// The last update in the Mods tab, with the way back or forward again.
pub fn last_update(plan: &UndoPlan, profile: &Profile, busy: bool, cx: &App) -> impl IntoElement {
    let theme = cx.theme();
    let ago = s::ago(plan.since, ferrite_accounts::auth::now_unix());
    let failed = has_failed(plan);
    let text = match (plan.again, failed) {
        (true, _) => s::update_undone(undo::updated(plan)),
        (_, true) => s::update_failed(undo::updated(plan), &ago),
        _ => s::last_update(undo::updated(plan), &ago),
    };
    let p = profile.clone();
    let button = Button::new("undo-update")
        .small()
        .icon(Icon::new(icon(plan.again)))
        .label(label(plan.again))
        .disabled(busy)
        .on_click(move |_, window, cx| open(&p, window, cx));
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

/// What a failed launch says when mods were updated before it.
pub fn offer(plan: &UndoPlan, profile: &Profile) -> AnyElement {
    let p = profile.clone();
    h_flex()
        .gap_2()
        .text_sm()
        .child(
            div()
                .flex_1()
                .min_w_0()
                .child(s::updated_before_failure(undo::updated(plan))),
        )
        .child(
            Button::new("offer-undo-update")
                .small()
                .primary()
                .icon(Icon::new(IconName::Undo2))
                .label(s::UNDO_UPDATE)
                .on_click(move |_, window, cx| open(&p, window, cx)),
        )
        .into_any_element()
}

/// Say what undoing the last update of `profile` (or making it again)
/// changes, and do it when the player says so.
pub fn open(profile: &Profile, window: &mut Window, cx: &mut App) {
    let services = AppState::services(cx);
    let p = profile.clone();
    let work = background::run(move || services.launcher_for(&p).plan_mod_undo(&p));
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
            loading: true,
            undo: None,
            problem: None,
            job: None,
        }
    });
    window.open_dialog(cx, move |d, _, cx| {
        let again = view.read(cx).undo.as_ref().is_some_and(|u| u.plan.again);
        d.title(label(again)).w(px(560.)).child(view.clone())
    });
}

struct UndoView {
    profile: Profile,
    loading: bool,
    undo: Option<ModUndo>,
    problem: Option<Problem>,
    /// Doing it.
    job: Option<Entity<Job>>,
}

/// What changes and what the player should know. The changes come first.
fn lines(undo: &ModUndo, of: &ModsOf, cx: &App) -> Vec<Line> {
    let plan = &undo.plan;
    let icon = |step: &UndoStep| ModIcon::from_url(&step.title, step.icon_url()).or_of(of);
    let mut out: Vec<Line> = Vec::new();
    for step in &plan.steps {
        let text = match (&step.from, &step.to) {
            (Some(from), Some(to)) => s::undo_changes(&step.title, from, to),
            (None, Some(to)) => s::undo_comes_back(&step.title, to),
            (from, None) => s::undo_goes(&step.title, from.as_deref().unwrap_or_default()),
        };
        out.push(Line::new(icon(step), text));
    }
    let warn = |line: Line| line.warning(true);
    for step in plan.steps.iter().filter(|s| s.changed_by_hand) {
        let file = step.takes_out.as_deref().unwrap_or(&step.title);
        let text = s::undo_changed_by_hand(file);
        out.push(warn(Line::new(icon(step), text)));
    }
    for title in &plan.not_kept {
        out.push(warn(Line::new(of.icon(title), s::undo_not_kept(title))));
    }
    if let Some(target) = &plan.other_target {
        let text = s::undo_other_target(&target.to_string());
        out.push(warn(Line::text(text)));
    }
    for p in &undo.problems {
        let id = p.mod_id.as_deref().unwrap_or(&p.file);
        let (icon, who) = (of.icon(&p.file).or_named(id.to_owned()), of.title(id, cx));
        let text = s::undo_problem(&who, &s::finding(p, |id| of.title(id, cx)));
        out.push(warn(Line::new(icon.titled(who), text)));
    }
    if !undo.worlds.is_empty() {
        out.push(warn(Line::text(s::undo_worlds(&undo.worlds))));
    }
    for (title, by) in &plan.still_needed {
        let text = s::undo_still_needed(title, by);
        out.push(Line::new(of.icon(title), text));
    }
    out
}

/// The mods that an undo leaves as they are, after a few words.
fn stays(words: &'static str, titles: &[String], of: &ModsOf, cx: &App) -> Option<gpui::Div> {
    let muted = cx.theme().muted_foreground;
    (!titles.is_empty()).then(|| {
        v_flex()
            .gap_1()
            .child(div().text_sm().text_color(muted).child(words))
            .child(of.names(titles))
    })
}

impl UndoView {
    fn start(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(undo) = self.undo.clone() else {
            return;
        };
        let services = AppState::services(cx);
        let profile = self.profile.clone();
        let again = undo.plan.again;
        let spec = JobSpec {
            kind: JobKind::Mods,
            title: s::job_undo(&profile.name, again),
            profile: Some(profile.id.clone()),
            stop: None,
        };
        let job = AppState::jobs(cx).update(cx, |jobs, cx| {
            jobs.start(
                spec,
                move |_: &Reporter<()>| -> Result<(), LauncherError> {
                    undo::undo(&services.launcher_for(&profile), &profile, &undo)
                },
                |_, ()| {},
                move |job, result, _| match result {
                    Ok(()) => {
                        job.notes.push(s::undo_done(again).into());
                        JobState::Succeeded
                    }
                    Err(e) => JobState::Failed(Problem::from_error(&e)),
                },
                cx,
            )
        });
        cx.observe_in(&job, window, move |this, job, window, cx| {
            match &job.read(cx).state {
                JobState::Succeeded => {
                    window.push_notification(Notification::success(s::undo_done(again)), cx);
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
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let of = ModsOf::new(&self.profile, PackRuns::Client);
        let again = self.undo.as_ref().is_some_and(|u| u.plan.again);
        let busy = AppState::get(cx)
            .jobs
            .read(cx)
            .profile_busy(&self.profile.id, cx);
        let nothing = !self.loading && self.undo.is_none() && self.problem.is_none();
        v_flex()
            .gap_3()
            .when(self.loading, |d| d.child(help(s::LOADING, cx)))
            .when(nothing, |d| d.child(help(s::NOTHING_TO_UNDO, cx)))
            .when_some(self.undo.as_ref(), |d, undo| {
                let text = if again {
                    s::REDO_UPDATE_HELP
                } else {
                    s::UNDO_UPDATE_HELP
                };
                d.child(div().text_sm().child(text)).child(
                    v_flex()
                        .id("undo-lines")
                        .gap_3()
                        .max_h(px(320.))
                        .overflow_y_scroll()
                        .child(lines_panel(lines(undo, &of, cx), cx))
                        .children(stays(s::ADDED_SINCE, &undo.plan.added_since, &of, cx))
                        .children(stays(s::REMOVED_SINCE, &undo.plan.removed_since, &of, cx)),
                )
            })
            .when_some(self.problem.as_ref(), |d, p| {
                d.child(problem_panel("undo-update", p, Some(&self.profile), cx))
            })
            .child(
                h_flex()
                    .justify_end()
                    .gap_2()
                    .child(
                        Button::new("undo-cancel")
                            .ghost()
                            .label(s::CANCEL)
                            .on_click(|_, window, cx| window.close_dialog(cx)),
                    )
                    .child(
                        Button::new("undo-confirm")
                            .primary()
                            .icon(Icon::new(icon(again)))
                            .label(label(again))
                            .loading(self.job.is_some())
                            .disabled(busy || self.undo.is_none())
                            .on_click(cx.listener(|this, _, window, cx| this.start(window, cx))),
                    ),
            )
    }
}
