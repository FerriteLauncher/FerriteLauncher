//! The new-profile dialog.

use ferrite_app::Problem;
use ferrite_app::flows::profile::{self, SaveError};
use ferrite_launcher::{GameDir, ProfileEdit, VersionCheck};
use gpui::{
    App, AppContext as _, Context, Entity, IntoElement, ParentElement as _, Render, Styled as _,
    Window, div, prelude::FluentBuilder as _, px,
};
use gpui_component::button::{Button, ButtonGroup, ButtonVariants as _};
use gpui_component::input::{Input, InputState};
use gpui_component::notification::Notification;
use gpui_component::{
    ActiveTheme as _, Disableable as _, Selectable as _, Sizable as _, WindowExt as _, h_flex,
    v_flex,
};

use super::problem::problem_panel;
use super::shell::Route;
use super::version_fields::{LATEST_RELEASE, VersionFields, label_row};
use crate::background;
use crate::state::AppState;
use crate::strings as s;

#[derive(Clone, Copy, PartialEq, Eq)]
enum DirChoice {
    Own,
    Shared,
    Folder,
}

pub fn open(window: &mut Window, cx: &mut App) {
    let view = cx.new(|cx| NewProfileView::new(window, cx));
    window.open_dialog(cx, move |d, _, _| {
        d.title(s::NEW_PROFILE).w(px(580.)).child(view.clone())
    });
}

pub struct NewProfileView {
    name: Entity<InputState>,
    fields: Entity<VersionFields>,
    dir: DirChoice,
    folder: Entity<InputState>,
    failed_check: Option<VersionCheck>,
    problem: Option<Problem>,
    saving: bool,
}

impl NewProfileView {
    fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let name =
            cx.new(|cx| InputState::new(window, cx).placeholder(s::PROFILE_NAME_PLACEHOLDER));
        name.update(cx, |n, cx| n.focus(window, cx));
        let fields = cx.new(|cx| VersionFields::new(LATEST_RELEASE.into(), None, None, window, cx));
        let mut last = fields.read(cx).values();
        cx.observe(&fields, move |this, fields, cx| {
            // A changed version makes an earlier check outdated.
            let now = fields.read(cx).values();
            if now != last {
                last = now;
                this.failed_check = None;
                cx.notify();
            }
        })
        .detach();
        Self {
            name,
            fields,
            dir: DirChoice::Own,
            folder: cx.new(|cx| InputState::new(window, cx).placeholder("/path/to/folder")),
            failed_check: None,
            problem: None,
            saving: false,
        }
    }

    fn create(&mut self, force: bool, window: &mut Window, cx: &mut Context<Self>) {
        let name = self.name.read(cx).value().trim().to_owned();
        if name.is_empty() {
            self.problem = Some(Problem::new(s::NAME_REQUIRED));
            cx.notify();
            return;
        }
        let game_dir = match self.dir {
            DirChoice::Own => GameDir::Instance,
            DirChoice::Shared => GameDir::Shared,
            DirChoice::Folder => {
                let path = std::path::PathBuf::from(self.folder.read(cx).value().trim());
                if !path.is_absolute() {
                    self.problem = Some(Problem::new(s::FOLDER_MUST_BE_ABSOLUTE));
                    cx.notify();
                    return;
                }
                GameDir::Custom { path }
            }
        };
        let f = self.fields.read(cx);
        let version = f.version.clone();
        let edit = ProfileEdit {
            loader: Some(f.loader),
            loader_version: f.loader_version.clone().map(Some),
            game_dir: Some(game_dir),
            ..Default::default()
        };
        let services = AppState::services(cx);
        let work = background::run(move || {
            profile::create(&services.launcher(), &name, &version, &edit, force)
        });
        self.saving = true;
        self.problem = None;
        cx.notify();
        cx.spawn_in(window, async move |this, cx| {
            let result = work.await;
            this.update_in(cx, |this, window, cx| {
                this.saving = false;
                match result {
                    Ok(Ok(saved)) => {
                        let id = saved.profile.id.clone();
                        let profiles = AppState::get(cx).profiles.clone();
                        profiles.update(cx, |m, cx| m.put(saved.profile, cx));
                        AppState::navigate(Route::Profile(id), cx);
                        window.close_dialog(cx);
                        for w in saved.check.iter().flat_map(|c| &c.warnings) {
                            window.push_notification(Notification::warning(w.clone()), cx);
                        }
                    }
                    Ok(Err(SaveError::VersionCheckFailed(check))) => {
                        this.failed_check = Some(check)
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
}

impl Render for NewProfileView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme().clone();
        let dirs = [
            (DirChoice::Own, s::DIR_OWN),
            (DirChoice::Shared, s::DIR_SHARED),
            (DirChoice::Folder, s::DIR_FOLDER),
        ];
        v_flex()
            .gap_3()
            .child(label_row(
                s::PROFILE_NAME,
                div().w(px(320.)).child(Input::new(&self.name).small()),
            ))
            .child(self.fields.clone())
            .child(label_row(
                s::GAME_FOLDER,
                ButtonGroup::new("game-dir")
                    .outline()
                    .small()
                    .children(dirs.iter().enumerate().map(|(i, (d, label))| {
                        Button::new(("dir", i))
                            .label(*label)
                            .selected(*d == self.dir)
                    }))
                    .on_click(cx.listener(move |this, sel: &Vec<usize>, _, cx| {
                        if let Some(i) = sel.first() {
                            this.dir = [DirChoice::Own, DirChoice::Shared, DirChoice::Folder][*i];
                            cx.notify();
                        }
                    })),
            ))
            .when(self.dir == DirChoice::Folder, |d| {
                d.child(label_row(
                    "",
                    div().w(px(320.)).child(Input::new(&self.folder).small()),
                ))
            })
            .child(
                div()
                    .text_xs()
                    .text_color(theme.muted_foreground)
                    .child(match self.dir {
                        DirChoice::Own => s::DIR_OWN_HELP,
                        DirChoice::Shared => s::DIR_SHARED_HELP,
                        DirChoice::Folder => s::DIR_FOLDER_HELP,
                    }),
            )
            .when_some(self.failed_check.clone(), |d, check| {
                d.child(check_panel(&check, cx))
            })
            .when_some(self.problem.clone(), |d, p| {
                d.child(problem_panel("new-profile", &p, None, cx))
            })
            .child(
                h_flex()
                    .gap_2()
                    .justify_end()
                    .when(self.failed_check.is_some(), |d| {
                        d.child(
                            Button::new("create-anyway")
                                .outline()
                                .label(s::CREATE_ANYWAY)
                                .disabled(self.saving)
                                .on_click(
                                    cx.listener(|this, _, window, cx| {
                                        this.create(true, window, cx)
                                    }),
                                ),
                        )
                    })
                    .child(
                        Button::new("create")
                            .primary()
                            .label(s::CREATE)
                            .loading(self.saving)
                            .disabled(self.saving || self.failed_check.is_some())
                            .on_click(
                                cx.listener(|this, _, window, cx| this.create(false, window, cx)),
                            ),
                    ),
            )
    }
}

/// The errors and warnings of a version check that failed.
pub fn check_panel(check: &VersionCheck, cx: &App) -> impl IntoElement {
    let theme = cx.theme();
    v_flex()
        .gap_1()
        .p_3()
        .rounded(theme.radius)
        .border_1()
        .border_color(theme.danger.opacity(0.5))
        .bg(theme.danger.opacity(0.08))
        .child(
            div()
                .text_sm()
                .text_color(theme.danger)
                .child(s::VERSIONS_CANNOT_WORK),
        )
        .children(
            check
                .errors
                .iter()
                .map(|e| div().text_xs().child(e.clone())),
        )
        .children(
            check
                .warnings
                .iter()
                .map(|w| div().text_xs().text_color(theme.warning).child(w.clone())),
        )
}
