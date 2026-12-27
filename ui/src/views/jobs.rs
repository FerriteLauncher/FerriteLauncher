//! The jobs panel: every job of this session with its state, progress,
//! warnings and problems.

use gpui::{
    App, Context, InteractiveElement as _, IntoElement, ParentElement as _, Render, Styled as _,
    Window, div, prelude::FluentBuilder as _, px,
};
use gpui_component::button::{Button, ButtonVariants as _};
use gpui_component::menu::ContextMenuExt as _;
use gpui_component::progress::Progress;
use gpui_component::{ActiveTheme as _, Icon, Sizable as _, StyledExt as _, h_flex, v_flex};
use gpui_kit_assets::IconName;

use super::menu;
use super::problem::problem_panel;
use super::profile_icon::profile_icon;
use super::shell::Route;
use crate::models::jobs::JobState;
use crate::state::AppState;
use crate::strings as s;

pub struct JobsPanel;

impl JobsPanel {
    pub fn new(cx: &mut Context<Self>) -> Self {
        let jobs = AppState::jobs(cx);
        cx.observe(&jobs, |_, _, cx| cx.notify()).detach();
        JobsPanel
    }
}

impl Render for JobsPanel {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme().clone();
        let jobs = AppState::get(cx).jobs.read(cx);
        let profiles = AppState::get(cx).profiles.read(cx);
        let mut list = v_flex().gap_3();
        if jobs.jobs.is_empty() {
            list = list.child(
                div()
                    .text_sm()
                    .text_color(theme.muted_foreground)
                    .child(s::NO_JOBS),
            );
        }
        for job in jobs.jobs.iter().rev() {
            let job = job.read(cx);
            let (icon, state, color) = match &job.state {
                JobState::Running => (IconName::LoaderCircle, s::RUNNING, theme.primary),
                JobState::Succeeded => (IconName::CircleCheck, s::SUCCEEDED, theme.success),
                JobState::Failed(_) => (IconName::CircleAlert, s::FAILED, theme.danger),
                JobState::Cancelled => (IconName::CircleX, s::CANCELLED, theme.muted_foreground),
            };
            let cancel = job.cancel.clone();
            // A server's job has `server:` before the id.
            let id = job.profile.as_deref();
            let id = id.map(|id| id.strip_prefix("server:").unwrap_or(id));
            let profile = id.and_then(|id| profiles.get(id));
            let can_cancel = job.is_running() && !job.game_running;
            let for_menu = (job.cancel.clone(), profile.map(|p| p.id.clone()));
            list = list.child(
                v_flex()
                    .id(("job", job.id.0 as usize))
                    .context_menu(move |menu, _, _| {
                        let (cancel, profile) = for_menu.clone();
                        menu.when_some(profile, |menu, id| {
                            let open = move |_: &mut Window, cx: &mut App| {
                                AppState::navigate(Route::Profile(id.clone()), cx)
                            };
                            menu.item(menu::entry(IconName::ArrowRight, s::OPEN_PROFILE, open))
                        })
                        .when(can_cancel, |menu| {
                            menu.item(menu::entry(IconName::X, s::CANCEL, move |_, _| {
                                cancel.cancel()
                            }))
                        })
                    })
                    .gap_1p5()
                    .p_3()
                    .rounded(theme.radius)
                    .border_1()
                    .border_color(theme.border)
                    .child(
                        h_flex()
                            .gap_2()
                            .child(Icon::new(icon).small().text_color(color))
                            .children(profile.map(|p| profile_icon(p, px(20.), cx)))
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .text_sm()
                                    .font_medium()
                                    .child(job.title.clone()),
                            )
                            .child(div().text_xs().text_color(color).child(state))
                            .when(can_cancel, |d| {
                                d.child(
                                    Button::new(("cancel-job", job.id.0 as usize))
                                        .xsmall()
                                        .ghost()
                                        .label(s::CANCEL)
                                        .on_click(move |_, _, _| cancel.cancel()),
                                )
                            }),
                    )
                    .when(job.is_running() && !job.progress.stage.is_empty(), |d| {
                        d.child(
                            div()
                                .text_xs()
                                .text_color(theme.muted_foreground)
                                .child(job.progress.stage.clone()),
                        )
                        .when_some(job.progress.fraction(), |d, f| {
                            d.child(
                                Progress::new(("job-progress", job.id.0 as usize)).value(f * 100.0),
                            )
                        })
                    })
                    .children(job.notes.iter().rev().take(3).map(|n| {
                        div()
                            .text_xs()
                            .text_color(theme.muted_foreground)
                            .child(n.clone())
                    }))
                    .children(job.warnings.iter().map(|w| {
                        h_flex()
                            .gap_1p5()
                            .text_xs()
                            .child(
                                Icon::new(IconName::TriangleAlert)
                                    .xsmall()
                                    .text_color(theme.warning),
                            )
                            .child(w.clone())
                    }))
                    .when_some(
                        match &job.state {
                            JobState::Failed(p) => Some(p.clone()),
                            _ => None,
                        },
                        |d, p| d.child(problem_panel(format!("jobs-{}", job.id), &p, None, cx)),
                    ),
            );
        }
        v_flex()
            .gap_3()
            .child(
                h_flex().justify_end().child(
                    Button::new("clear-finished")
                        .xsmall()
                        .ghost()
                        .label(s::CLEAR_FINISHED)
                        .on_click(|_, _, cx| {
                            let jobs = AppState::jobs(cx);
                            jobs.update(cx, |j, cx| j.clear_finished(cx));
                        }),
                ),
            )
            .child(list)
    }
}
