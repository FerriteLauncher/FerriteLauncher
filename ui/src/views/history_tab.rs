//! The History tab: the git history of the profile's game folder,
//! its remote, committing or pushing by hand, and the commits, to go back
//! to one (see [`super::going_back`]). The Server tab shows the
//! same view for the server's own history ([`HistoryKind::Server`]).

use ferrite_app::Problem;
use ferrite_app::flows::history::{self, HistoryKind, HistoryStatus};
use ferrite_launcher::{GitSetting, LauncherError, Profile};
use gpui::{
    App, AppContext as _, Context, Entity, IntoElement, ParentElement as _, Render, Styled as _,
    Window, div, prelude::FluentBuilder as _, px,
};
use gpui_component::button::{Button, ButtonVariants as _};
use gpui_component::input::{Input, InputState};
use gpui_component::notification::Notification;
use gpui_component::switch::Switch;
use gpui_component::{
    ActiveTheme as _, Disableable as _, Icon, Sizable as _, StyledExt as _, WindowExt as _, h_flex,
    v_flex,
};
use gpui_kit_assets::IconName;

use super::going_back::CommitList;
use super::problem::problem_panel;
use super::version_fields::label_row;
use crate::background;
use crate::state::AppState;
use crate::strings as s;
use crate::widgets::help;

pub struct HistoryTab {
    id: String,
    kind: HistoryKind,
    status: Option<HistoryStatus>,
    commits: Entity<CommitList>,
    remote_url: Entity<InputState>,
    message: Entity<InputState>,
    busy: bool,
    problem: Option<Problem>,
    /// A game, server or install of this profile (or its server) was
    /// running at the last look.
    job_running: bool,
}

/// What a running job of the profile (or its server) is filed under.
pub fn busy_key(id: &str, kind: HistoryKind) -> String {
    match kind {
        HistoryKind::Game => id.to_owned(),
        HistoryKind::Server => super::server_tab::server_key(id),
    }
}

/// What a history action reports when it is done.
type Outcome = Result<Option<String>, LauncherError>;

impl HistoryTab {
    pub fn new(
        profile: &Profile,
        kind: HistoryKind,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let jobs = AppState::get(cx).jobs.clone();
        // A launch (or a server's start) commits before and after the
        // game; show the result.
        cx.observe(&jobs, |this, jobs, cx| {
            let running = jobs
                .read(cx)
                .profile_busy(&busy_key(&this.id, this.kind), cx);
            if this.job_running && !running {
                this.reload(cx);
            }
            this.job_running = running;
        })
        .detach();
        let input = |placeholder: &'static str, window: &mut Window, cx: &mut Context<Self>| {
            cx.new(|cx| InputState::new(window, cx).placeholder(placeholder))
        };
        let mut this = Self {
            id: profile.id.clone(),
            kind,
            status: None,
            commits: cx.new(|cx| CommitList::new(profile.id.clone(), kind, cx)),
            remote_url: input(s::REMOTE_URL_PLACEHOLDER, window, cx),
            message: input(s::COMMIT_MESSAGE_PLACEHOLDER, window, cx),
            busy: false,
            problem: None,
            job_running: false,
        };
        this.reload(cx);
        this
    }

    #[cfg(test)]
    pub fn commits(&self) -> &Entity<CommitList> {
        &self.commits
    }

    fn profile(&self, cx: &App) -> Option<Profile> {
        AppState::get(cx).profiles.read(cx).get(&self.id).cloned()
    }

    pub fn reload(&mut self, cx: &mut Context<Self>) {
        let Some(p) = self.profile(cx) else { return };
        let services = AppState::services(cx);
        let kind = self.kind;
        let work =
            background::run(move || history::status_of(&services.launcher_for(&p), &p, kind));
        cx.spawn(async move |this, cx| {
            let result = work.await;
            this.update(cx, |this, cx| {
                match result {
                    Ok(Ok(st)) => {
                        if st.repository.is_some() {
                            this.commits.update(cx, |c, cx| c.reload(cx));
                        }
                        this.status = Some(st);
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

    /// Run a history action on a worker thread, then read the profiles and
    /// the status again.
    fn act(
        &mut self,
        work: impl FnOnce(&ferrite_launcher::Launcher, &Profile) -> Outcome + Send + 'static,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(p) = self.profile(cx) else { return };
        let services = AppState::services(cx);
        let task = background::run(move || work(&services.launcher_for(&p), &p));
        self.busy = true;
        self.problem = None;
        cx.notify();
        cx.spawn_in(window, async move |this, cx| {
            let result = task.await;
            this.update_in(cx, |this, window, cx| {
                this.busy = false;
                match result {
                    Ok(Ok(text)) => {
                        if let Some(text) = text {
                            window.push_notification(Notification::success(text), cx);
                        }
                        this.remote_url
                            .update(cx, |i, cx| i.set_value("", window, cx));
                    }
                    Ok(Err(e)) => this.problem = Some(Problem::from_error(&e)),
                    Err(e) => this.problem = Some(Problem::new(e)),
                }
                let profiles = AppState::get(cx).profiles.clone();
                profiles.update(cx, |m, cx| m.reload(cx));
                this.reload(cx);
            })
            .ok();
        })
        .detach();
    }

    fn set_enabled(&mut self, on: bool, window: &mut Window, cx: &mut Context<Self>) {
        let kind = self.kind;
        self.act(
            move |l, p| {
                if on {
                    let setting = kind.setting(p).cloned().unwrap_or_default();
                    let start = l.enable_history_of(&p.id, kind, setting, None)?;
                    Ok(start.commit.map(|c| s::committed(c.short_hash())))
                } else {
                    l.disable_history_of(&p.id, kind)?;
                    Ok(None)
                }
            },
            window,
            cx,
        );
    }

    fn set_remote(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let url = self.remote_url.read(cx).value().trim().to_owned();
        if url.is_empty() {
            return;
        }
        let kind = self.kind;
        self.act(
            move |l, p| {
                let setting = kind.setting(p).cloned().unwrap_or_default();
                l.enable_history_of(&p.id, kind, setting, Some(&url))?;
                Ok(None)
            },
            window,
            cx,
        );
    }

    fn set_push(&mut self, push: bool, window: &mut Window, cx: &mut Context<Self>) {
        let kind = self.kind;
        self.act(
            move |l, p| {
                let setting = GitSetting {
                    push,
                    ..kind.setting(p).cloned().unwrap_or_default()
                };
                l.enable_history_of(&p.id, kind, setting, None)?;
                Ok(None)
            },
            window,
            cx,
        );
    }

    fn commit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let typed = self.message.read(cx).value().trim().to_owned();
        self.message.update(cx, |i, cx| i.set_value("", window, cx));
        let kind = self.kind;
        self.act(
            move |l, p| {
                let message = match kind {
                    _ if !typed.is_empty() => typed,
                    HistoryKind::Game => s::commit_by_hand(&p.name),
                    HistoryKind::Server => s::server_commit_by_hand(&p.name),
                };
                Ok(Some(match l.commit_history_of(p, kind, &message)? {
                    Some(c) => s::committed(c.short_hash()),
                    None => s::NOTHING_TO_COMMIT.to_owned(),
                }))
            },
            window,
            cx,
        );
    }

    fn push(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let kind = self.kind;
        self.act(
            move |l, p| Ok(Some(s::pushed_to(&l.push_history_of(p, kind)?))),
            window,
            cx,
        );
    }
}

impl Render for HistoryTab {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme().clone();
        let Some(profile) = self.profile(cx) else {
            return div().into_any_element();
        };
        let kind = self.kind;
        let setting = kind.setting(&profile);
        let on = setting.is_some();
        let push = setting.is_some_and(|g| g.push);
        let busy = self.busy || self.job_running;
        let (switch, help_text, folder) = match kind {
            HistoryKind::Game => (s::HISTORY_SWITCH, s::HISTORY_HELP, s::GAME_FOLDER),
            HistoryKind::Server => (
                s::SERVER_HISTORY_SWITCH,
                s::SERVER_HISTORY_HELP,
                s::SERVER_FOLDER,
            ),
        };
        let mut body =
            v_flex()
                .gap_3()
                .child(
                    Switch::new("history-on")
                        .checked(on)
                        .label(switch)
                        .disabled(busy)
                        .on_click(cx.listener(|this, on: &bool, window, cx| {
                            this.set_enabled(*on, window, cx)
                        })),
                )
                .child(help(help_text, cx))
                .when(kind == HistoryKind::Game && profile.server.is_some(), |d| {
                    d.child(help(s::HISTORY_HAS_SERVER, cx))
                });
        if let Some(st) = &self.status {
            body = body.child(label_row(
                folder,
                div().text_sm().child(st.dir.display().to_string()),
            ));
            if !on && st.repository.is_some() {
                body = body.child(help(s::HISTORY_OFF_KEPT, cx));
            }
            if on {
                let current = match &st.remote_url {
                    Some(url) => format!("{} {url}", st.remote),
                    None => s::NO_REMOTE.to_owned(),
                };
                body = body
                    .child(label_row(s::REMOTE_URL, div().text_sm().child(current)))
                    .child(label_row(
                        "",
                        h_flex()
                            .gap_2()
                            .child(
                                div()
                                    .w(px(360.))
                                    .child(Input::new(&self.remote_url).small()),
                            )
                            .child(
                                Button::new("set-remote")
                                    .small()
                                    .outline()
                                    .label(s::SET_REMOTE)
                                    .disabled(busy)
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.set_remote(window, cx)
                                    })),
                            ),
                    ))
                    .child(label_row(
                        "",
                        Switch::new("history-push")
                            .small()
                            .checked(push)
                            .label(s::PUSH_AFTER_COMMIT)
                            .disabled(busy)
                            .on_click(cx.listener(|this, on: &bool, window, cx| {
                                this.set_push(*on, window, cx)
                            })),
                    ))
                    .child(div().h(px(1.)).bg(theme.border))
                    .child(
                        h_flex()
                            .gap_2()
                            .child(div().w(px(360.)).child(Input::new(&self.message).small()))
                            .child(
                                Button::new("commit-now")
                                    .small()
                                    .primary()
                                    .icon(Icon::new(IconName::GitCommitHorizontal))
                                    .label(s::COMMIT_NOW)
                                    .loading(self.busy)
                                    .disabled(busy)
                                    .on_click(
                                        cx.listener(|this, _, window, cx| this.commit(window, cx)),
                                    ),
                            )
                            .child(
                                Button::new("push-now")
                                    .small()
                                    .outline()
                                    .icon(Icon::new(IconName::Upload))
                                    .label(s::PUSH_NOW)
                                    .disabled(busy || st.remote_url.is_none())
                                    .on_click(
                                        cx.listener(|this, _, window, cx| this.push(window, cx)),
                                    ),
                            ),
                    );
            }
            if st.repository.is_some() {
                body = body.child(
                    v_flex()
                        .gap_1()
                        .child(div().text_sm().child(if st.changes.is_empty() {
                            s::NO_CHANGES.to_owned()
                        } else {
                            s::changes_count(st.changes.len())
                        }))
                        .children(st.changes.iter().take(20).map(|line| {
                            div()
                                .text_xs()
                                .text_color(theme.muted_foreground)
                                .child(line.clone())
                        })),
                );
                body = body.child(div().h(px(1.)).bg(theme.border)).child(
                    v_flex()
                        .gap_1()
                        .child(div().text_sm().font_medium().child(match &st.last {
                            Some(_) => s::commits_count(st.commits),
                            None => s::NO_COMMITS.to_owned(),
                        }))
                        .child(self.commits.clone()),
                );
            }
        }
        if let Some(problem) = &self.problem {
            body = body.child(problem_panel("history", problem, Some(&profile), cx));
        }
        body.into_any_element()
    }
}
