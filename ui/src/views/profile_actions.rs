//! Renaming, copying and deleting a profile.

use ferrite_launcher::{GameDir, Profile, ProfileEdit, ProfilesError};
use gpui::{
    App, AppContext as _, Context, Entity, IntoElement, ParentElement as _, Render, Styled as _,
    Window, div, prelude::FluentBuilder as _, px,
};
use gpui_component::button::{Button, ButtonVariants as _};
use gpui_component::checkbox::Checkbox;
use gpui_component::input::{Input, InputState};
use gpui_component::notification::Notification;
use gpui_component::{ActiveTheme as _, Disableable as _, WindowExt as _, h_flex, v_flex};

use super::profile_icon::profile_icon;
use super::shell::Route;
use crate::background;
use crate::state::AppState;
use crate::strings as s;

pub fn open_rename(profile: &Profile, window: &mut Window, cx: &mut App) {
    let view = cx.new(|cx| RenameView::new(profile, window, cx));
    window.open_dialog(cx, move |d, _, _| {
        let on_enter = view.clone();
        d.title(s::RENAME_PROFILE)
            .w(px(420.))
            .child(view.clone())
            // Enter saves. The dialog closes once that worked.
            .on_ok(move |_, window, cx| {
                on_enter.update(cx, |v, cx| v.save(window, cx));
                false
            })
    });
}

pub fn open_copy(profile: &Profile, window: &mut Window, cx: &mut App) {
    let view = cx.new(|cx| CopyView::new(profile, window, cx));
    window.open_dialog(cx, move |d, _, _| {
        crate::widgets::enter_for_focused(d)
            .title(s::COPY_PROFILE)
            .w(px(460.))
            .child(view.clone())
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

struct RenameView {
    id: String,
    name: Entity<InputState>,
    error: Option<String>,
    busy: bool,
}

impl RenameView {
    fn new(profile: &Profile, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let value = profile.name.clone();
        let name = cx.new(|cx| InputState::new(window, cx).default_value(value));
        name.update(cx, |n, cx| {
            n.focus(window, cx);
            // Typing replaces the old name.
            n.select_all(window, cx);
        });
        Self {
            id: profile.id.clone(),
            name,
            error: None,
            busy: false,
        }
    }

    fn save(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        let name = self.name.read(cx).value().trim().to_owned();
        if name.is_empty() {
            self.error = Some(s::NAME_REQUIRED.into());
            cx.notify();
            return;
        }
        // Only the name: what else changed meanwhile is kept.
        let edit = ProfileEdit {
            name: Some(name),
            ..Default::default()
        };
        let (services, id) = (AppState::services(cx), self.id.clone());
        let work = background::run(move || services.profiles().update(&id, &edit));
        self.busy = true;
        self.error = None;
        cx.notify();
        cx.spawn_in(window, async move |this, cx| {
            let result = work.await;
            this.update_in(cx, |this, window, cx| {
                this.busy = false;
                match result {
                    Ok(Ok(p)) => {
                        let profiles = AppState::get(cx).profiles.clone();
                        profiles.update(cx, |m, cx| m.put(p, cx));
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

impl Render for RenameView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme().clone();
        v_flex()
            .gap_3()
            .child(Input::new(&self.name))
            .child(crate::widgets::help(s::RENAME_PROFILE_HELP, cx))
            .when_some(self.error.clone(), |d, e| {
                d.child(div().text_xs().text_color(theme.danger).child(e))
            })
            .child(
                h_flex().justify_end().child(
                    Button::new("rename-profile")
                        .primary()
                        .label(s::RENAME)
                        .loading(self.busy)
                        .disabled(self.busy)
                        .on_click(cx.listener(|this, _, window, cx| this.save(window, cx))),
                ),
            )
    }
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
        crate::widgets::on_enter(&name, window, cx, Self::copy);
        Self {
            id: profile.id.clone(),
            name,
            error: None,
            busy: false,
        }
    }

    fn copy(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        let name = self.name.read(cx).value().trim().to_owned();
        let (services, id) = (AppState::services(cx), self.id.clone());
        let work = background::run(move || {
            let store = services.profiles();
            Ok::<_, ProfilesError>((store.duplicate(&id, &name)?, store.order()?))
        });
        self.busy = true;
        cx.notify();
        cx.spawn_in(window, async move |this, cx| {
            let result = work.await;
            this.update_in(cx, |this, window, cx| {
                this.busy = false;
                match result {
                    Ok(Ok((p, order))) => {
                        let id = p.id.clone();
                        let profiles = AppState::get(cx).profiles.clone();
                        profiles.update(cx, |m, cx| m.take(vec![p], order, cx));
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
                h_flex()
                    .gap_3()
                    .child(profile_icon(&self.profile, px(36.), cx))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .text_sm()
                            .child(s::delete_question(&self.profile.name)),
                    ),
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

#[cfg(test)]
mod tests {
    use gpui::{TestAppContext, VisualTestContext};

    use super::*;
    use crate::state::testing::{Empty, press, wait_for, window_with};

    #[gpui::test]
    fn a_profile_gets_another_name(cx: &mut TestAppContext) {
        let (dir, _view, mut cx) = window_with(&["Old", "Other"], cx, |_, _| Empty);
        let cx = &mut cx;
        let view = cx.update(|window, cx| {
            let p = AppState::get(cx).profiles.read(cx).get("old").cloned();
            let view = cx.new(|cx| RenameView::new(&p.unwrap(), window, cx));
            let content = view.clone();
            window.open_dialog(cx, move |d, _, _| d.child(content.clone()));
            view
        });
        let save = |name: &str, cx: &mut VisualTestContext| {
            cx.update(|window, cx| {
                view.update(cx, |v, cx| {
                    v.name.update(cx, |n, cx| n.set_value(name, window, cx));
                    v.save(window, cx)
                })
            });
            let done = view.clone();
            wait_for(cx, move |cx| !done.read(cx).busy);
            view.read_with(cx, |v, _| v.error.clone())
        };
        let open = |cx: &mut VisualTestContext| cx.update(|w, cx| w.has_active_dialog(cx));
        let name = |cx: &mut VisualTestContext| {
            cx.update(|_, cx| {
                let profiles = AppState::get(cx).profiles.read(cx);
                profiles.get("old").unwrap().name.clone()
            })
        };

        // Names that cannot be used leave the dialog open and say why.
        assert_eq!(save("  ", cx).as_deref(), Some(s::NAME_REQUIRED));
        assert!(save("OTHER", cx).unwrap().contains("already exists"));
        assert!(save(&"x".repeat(65), cx).unwrap().contains("longer"));
        assert!(open(cx));
        assert_eq!(name(cx), "Old");

        // What changed on disk since the window read it is kept.
        let services = cx.update(|_, cx| AppState::services(cx));
        let edit = ProfileEdit {
            max_memory_mb: Some(Some(3072)),
            ..Default::default()
        };
        services.profiles().update("old", &edit).unwrap();
        assert_eq!(save(" New 名前 ", cx), None);
        assert!(!open(cx));
        assert_eq!(name(cx), "New 名前");
        let stored = services.profiles().get("old").unwrap();
        assert_eq!(stored.name, "New 名前");
        assert_eq!(stored.max_memory_mb, Some(3072));
        assert!(dir.path().join("instances/old").is_dir());

        // A game started before that is still recorded, under the new name.
        let played = services.launcher().record_played("old").unwrap();
        assert_eq!(played.name, "New 名前");
        assert!(played.last_played.is_some());
    }

    #[gpui::test]
    fn enter_copies(cx: &mut TestAppContext) {
        let (_dir, _view, mut cx) = window_with(&["Old"], cx, |_, _| Empty);
        let cx = &mut cx;
        // In the name field, and on the button.
        for (copies, keys) in [(1, "x enter"), (2, "y tab enter")] {
            cx.update(|window, cx| {
                let p = AppState::get(cx).profiles.read(cx).get("old").cloned();
                open_copy(&p.unwrap(), window, cx);
            });
            press(keys, cx);
            let count = move |cx: &App| AppState::get(cx).profiles.read(cx).profiles.len();
            wait_for(cx, move |cx| count(cx) > copies);
            assert_eq!(cx.update(|_, cx| count(cx)), copies + 1);
            assert!(!cx.update(|window, cx| window.has_active_dialog(cx)));
        }
    }
}
