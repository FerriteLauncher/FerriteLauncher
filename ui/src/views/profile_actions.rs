//! Copying and deleting a profile.

use ferrite_launcher::{GameDir, Profile};
use gpui::{
    App, AppContext as _, Context, Entity, IntoElement, ParentElement as _, Render, Styled as _,
    Window, div, prelude::FluentBuilder as _, px,
};
use gpui_component::button::{Button, ButtonVariants as _};
use gpui_component::checkbox::Checkbox;
use gpui_component::input::{Input, InputState};
use gpui_component::notification::Notification;
use gpui_component::{ActiveTheme as _, Disableable as _, WindowExt as _, h_flex, v_flex};

use super::shell::Route;
use crate::background;
use crate::state::AppState;
use crate::strings as s;

pub fn open_copy(profile: &Profile, window: &mut Window, cx: &mut App) {
    let view = cx.new(|cx| CopyView::new(profile, window, cx));
    window.open_dialog(cx, move |d, _, _| {
        d.title(s::COPY_PROFILE).w(px(460.)).child(view.clone())
    });
}

pub fn open_delete(profile: &Profile, window: &mut Window, cx: &mut App) {
    let view = cx.new(|_| DeleteView {
        profile: profile.clone(),
        delete_dir: false,
        error: None,
        busy: false,
    });
    window.open_dialog(cx, move |d, _, _| {
        d.title(s::DELETE_PROFILE).w(px(460.)).child(view.clone())
    });
}

struct CopyView {
    id: String,
    name: Entity<InputState>,
    error: Option<String>,
    busy: bool,
}

impl CopyView {
    fn new(profile: &Profile, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let value = s::copy_of(&profile.name);
        let name = cx.new(|cx| InputState::new(window, cx).default_value(value));
        name.update(cx, |n, cx| n.focus(window, cx));
        Self {
            id: profile.id.clone(),
            name,
            error: None,
            busy: false,
        }
    }

    fn copy(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let name = self.name.read(cx).value().trim().to_owned();
        let (services, id) = (AppState::services(cx), self.id.clone());
        let work = background::run(move || services.profiles().duplicate(&id, &name));
        self.busy = true;
        cx.notify();
        cx.spawn_in(window, async move |this, cx| {
            let result = work.await;
            this.update_in(cx, |this, window, cx| {
                this.busy = false;
                match result {
                    Ok(Ok(p)) => {
                        let id = p.id.clone();
                        let profiles = AppState::get(cx).profiles.clone();
                        profiles.update(cx, |m, cx| m.put(p, cx));
                        AppState::navigate(Route::Profile(id), cx);
                        window.close_dialog(cx);
                    }
                    Ok(Err(e)) => {
                        this.error = Some(ferrite_app::Problem::from_error(&e).full_text())
                    }
                    Err(e) => this.error = Some(e),
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }
}

impl Render for CopyView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme().clone();
        v_flex()
            .gap_3()
            .child(Input::new(&self.name))
            .child(
                div()
                    .text_xs()
                    .text_color(theme.muted_foreground)
                    .child(s::COPY_NAME_HELP),
            )
            .when_some(self.error.clone(), |d, e| {
                d.child(div().text_xs().text_color(theme.danger).child(e))
            })
            .child(
                h_flex().justify_end().child(
                    Button::new("copy-profile")
                        .primary()
                        .label(s::COPY_PROFILE)
                        .loading(self.busy)
                        .disabled(self.busy)
                        .on_click(cx.listener(|this, _, window, cx| this.copy(window, cx))),
                ),
            )
    }
}

struct DeleteView {
    profile: Profile,
    delete_dir: bool,
    error: Option<String>,
    busy: bool,
}

impl DeleteView {
    fn delete(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let services = AppState::services(cx);
        let (id, delete_dir) = (self.profile.id.clone(), self.delete_dir);
        let work = background::run(move || services.profiles().delete(&id, delete_dir));
        self.busy = true;
        cx.notify();
        cx.spawn_in(window, async move |this, cx| {
            let result = work.await;
            this.update_in(cx, |this, window, cx| {
                this.busy = false;
                match result {
                    Ok(Ok(deleted)) => {
                        let profiles = AppState::get(cx).profiles.clone();
                        profiles.update(cx, |m, cx| m.reload(cx));
                        AppState::navigate(Route::Home, cx);
                        window.close_dialog(cx);
                        window.push_notification(
                            Notification::success(s::deleted(&deleted.profile.name)),
                            cx,
                        );
                    }
                    Ok(Err(e)) => {
                        this.error = Some(ferrite_app::Problem::from_error(&e).full_text())
                    }
                    Err(e) => this.error = Some(e),
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }
}

impl Render for DeleteView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme().clone();
        // Only a folder of the profile's own can go with it.
        let known = self.profile.folder.problem.is_none();
        let own_dir = known && self.profile.game_dir == GameDir::Instance;
        v_flex()
            .gap_3()
            .child(
                div()
                    .text_sm()
                    .child(s::delete_question(&self.profile.name)),
            )
            .when(!known, |d| {
                d.child(
                    div()
                        .text_xs()
                        .text_color(theme.muted_foreground)
                        .child(s::DELETE_FOLDER_UNKNOWN),
                )
            })
            .when(own_dir, |d| {
                d.child(
                    Checkbox::new("delete-game-dir")
                        .label(s::ALSO_DELETE_GAME_DIR)
                        .checked(self.delete_dir)
                        .on_click(cx.listener(|this, checked: &bool, _, cx| {
                            this.delete_dir = *checked;
                            cx.notify();
                        })),
                )
            })
            .when_some(self.error.clone(), |d, e| {
                d.child(div().text_xs().text_color(theme.danger).child(e))
            })
            .child(
                h_flex().justify_end().child(
                    Button::new("delete-profile")
                        .danger()
                        .label(s::DELETE)
                        .loading(self.busy)
                        .disabled(self.busy)
                        .on_click(cx.listener(|this, _, window, cx| this.delete(window, cx))),
                ),
            )
    }
}
