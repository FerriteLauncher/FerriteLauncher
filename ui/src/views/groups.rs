//! Groups of the profile list: the menus of profiles and groups, and the
//! name dialog.

use ferrite_launcher::{Order, Profile, ProfilesError, group_key, grouped, grouped_in};
use gpui::{
    App, AppContext as _, Context, Entity, InteractiveElement as _, IntoElement,
    ParentElement as _, Render, SharedString, Styled as _, Window, div,
    prelude::FluentBuilder as _, px,
};
use gpui_component::button::{Button, ButtonVariants as _};
use gpui_component::input::{Input, InputState};
use gpui_component::menu::{PopupMenu, PopupMenuItem};
use gpui_component::notification::Notification;
use gpui_component::{
    ActiveTheme as _, Disableable as _, Icon, Sizable as _, StyledExt as _, WindowExt as _, h_flex,
    v_flex,
};
use gpui_kit_assets::IconName;

use super::play::{stop_button, stop_or_cancel};
use super::{add_profile, menu, profile_actions, reorder};
use crate::background;
use crate::models::profiles::List;
use crate::state::AppState;
use crate::strings as s;

/// The names of all groups, as the list has them.
pub fn group_names(cx: &App) -> Vec<String> {
    let model = AppState::get(cx).profiles.read(cx);
    grouped_in(&model.profiles, model.order.as_ref())
        .groups
        .into_iter()
        .map(|g| g.name)
        .collect()
}

pub fn is_folded(name: &str, cx: &App) -> bool {
    AppState::get(cx).settings.is_group_folded(name)
}

/// Fold the group `name` in the sidebar, or unfold it, and remember that.
pub fn set_folded(name: &str, folded: bool, cx: &mut App) {
    let names = group_names(cx);
    change_folded(cx, |settings| {
        settings.set_group_folded(name, folded);
        // Groups that are gone need not be remembered.
        settings
            .folded_groups
            .retain(|k| names.iter().any(|n| group_key(n) == *k));
    });
}

fn change_folded(cx: &mut App, change: impl FnOnce(&mut ferrite_app::AppSettings)) {
    let state = cx.global_mut::<AppState>();
    let before = state.settings.folded_groups.clone();
    change(&mut state.settings);
    if state.settings.folded_groups != before
        && let Err(e) = state.settings.save(&state.root)
    {
        eprintln!("warning: {}", ferrite_app::Problem::from_error(&e));
    }
}

/// Put the profile `id` into `group`, or into none.
pub fn move_profile(id: &str, group: Option<String>, window: &mut Window, cx: &mut App) {
    let id = id.to_owned();
    change(
        move |store| store.set_group(&[id], group.as_deref()),
        window,
        cx,
    );
}

/// Change groups or the order on a worker thread, then show the result, or
/// say why it did not work.
pub fn change(
    work: impl FnOnce(ferrite_launcher::ProfileStore) -> Result<Vec<Profile>, ProfilesError>
    + Send
    + 'static,
    window: &mut Window,
    cx: &mut App,
) {
    let services = AppState::services(cx);
    let work = background::run(move || {
        let store = services.profiles();
        Ok::<_, ProfilesError>((work(services.profiles())?, store.order()?))
    });
    window
        .spawn(cx, async move |cx| {
            let result = work.await;
            cx.update(|window, cx| match result {
                Ok(Ok((profiles, order))) => take(profiles, order, cx),
                Ok(Err(e)) => {
                    let text = ferrite_app::Problem::from_error(&e).full_text();
                    window.push_notification(Notification::error(text), cx);
                    // Some profiles may have changed, and what shows
                    // already may not have.
                    let model = AppState::get(cx).profiles.clone();
                    model.update(cx, |m, cx| m.reload(cx));
                }
                Err(e) => window.push_notification(Notification::error(e), cx),
            })
            .ok();
        })
        .detach();
}

fn take(profiles: Vec<Profile>, order: Option<Order>, cx: &mut App) {
    let model = AppState::get(cx).profiles.clone();
    model.update(cx, |m, cx| m.take(profiles, order, cx));
}

/// The right-click menu of the profile `id`: what the buttons of its page
/// do, its name and its icon.
pub fn profile_menu(
    id: &str,
    menu: PopupMenu,
    window: &mut Window,
    cx: &mut Context<PopupMenu>,
) -> PopupMenu {
    let state = AppState::get(cx);
    let Some(profile) = state.profiles.read(cx).get(id).cloned() else {
        return menu;
    };
    let launch = state.jobs.read(cx).newest_launch(id, cx);
    let launch = launch.filter(|j| j.read(cx).is_running());
    let folder_known = profile.folder.problem.is_none();
    let is_running = launch.is_some();
    let play = match launch {
        Some(job) => {
            let (icon, label, _) = stop_button(job.read(cx));
            menu::entry(icon, label, move |_, cx| stop_or_cancel(&job, cx))
        }
        None => {
            let id = profile.id.clone();
            menu::entry(IconName::Play, s::PLAY, move |window, cx| {
                AppState::play(&id, window, cx)
            })
            .disabled(!folder_known)
        }
    };
    let layout = ferrite_paths::Layout::new(state.root.clone());
    let folder = menu::open_folder(profile.game_dir_path(&layout));
    let about = |icon, label, open: fn(&Profile, &mut Window, &mut App)| {
        let profile = profile.clone();
        menu::entry(icon, label, move |window, cx| open(&profile, window, cx))
    };
    let of_group = profile.id.clone();
    let group = Some(Icon::new(IconName::FolderInput));
    menu.item(play)
        .item(folder.disabled(!folder_known))
        .separator()
        .item(about(
            IconName::Pencil,
            s::RENAME_MENU,
            profile_actions::open_rename,
        ))
        .item(about(
            IconName::Image,
            s::CHANGE_ICON_MENU,
            super::icon_picker::open,
        ))
        .submenu_with_icon(group, s::GROUP, window, cx, move |menu, _, cx| {
            group_menu(&of_group, menu, cx)
        })
        .item(about(
            IconName::Copy,
            s::COPY_MENU,
            profile_actions::open_copy,
        ))
        .item(
            about(
                IconName::LayoutTemplate,
                s::SAVE_AS_TEMPLATE_MENU,
                |p, window, cx| super::templates::open_new(Some(p), window, cx),
            )
            .disabled(!folder_known),
        )
        .separator()
        .item(
            about(
                IconName::Trash,
                s::DELETE_MENU,
                profile_actions::open_delete,
            )
            .danger()
            .disabled(is_running),
        )
}

/// The menu of the room around the profiles.
pub fn list_menu(menu: PopupMenu, cx: &App) -> PopupMenu {
    let ordered = AppState::get(cx).profiles.read(cx).order.is_some();
    let new = menu::entry(IconName::Plus, s::NEW_PROFILE_MENU, |window, cx| {
        add_profile::open(add_profile::Way::New, window, cx)
    });
    let sort = menu::entry(
        IconName::ListRestart,
        s::SORT_AGAIN_MENU,
        reorder::ask_to_sort_again,
    );
    menu.item(new).when(ordered, |m| m.item(sort))
}

/// The menu that puts the profile `id` into a group: every group, none,
/// and a new one.
pub fn group_menu(id: &str, menu: PopupMenu, cx: &App) -> PopupMenu {
    let Some(profile) = AppState::get(cx).profiles.read(cx).get(id).cloned() else {
        return menu;
    };
    let names = group_names(cx);
    let current = profile.group.as_deref().map(group_key);
    let mut menu = menu.max_h(px(360.)).scrollable(names.len() > 8);
    for name in names {
        let checked = current.as_deref() == Some(group_key(&name).as_str());
        let (id, to) = (profile.id.clone(), name.clone());
        menu = menu.item(PopupMenuItem::new(name).checked(checked).on_click(
            move |_, window, cx| {
                if !checked {
                    move_profile(&id, Some(to.clone()), window, cx)
                }
            },
        ));
    }
    let id = profile.id.clone();
    menu.item(
        PopupMenuItem::new(s::NO_GROUP)
            .checked(current.is_none())
            .on_click(move |_, window, cx| move_profile(&id, None, window, cx)),
    )
    .separator()
    .item(
        PopupMenuItem::new(s::NEW_GROUP_MENU)
            .icon(Icon::new(IconName::FolderPlus))
            .on_click(move |_, window, cx| open_new(&profile, window, cx)),
    )
}

/// The menu of the group `name` itself.
pub fn manage_menu(name: &str, menu: PopupMenu) -> PopupMenu {
    let (rename, dissolve) = (name.to_owned(), name.to_owned());
    menu.item(
        PopupMenuItem::new(s::RENAME_MENU)
            .icon(Icon::new(IconName::Pencil))
            .on_click(move |_, window, cx| open_rename(&rename, window, cx)),
    )
    .item(
        PopupMenuItem::new(s::DISSOLVE_GROUP_MENU)
            .icon(Icon::new(IconName::FolderX))
            .on_click(move |_, window, cx| open_dissolve(&dissolve, window, cx)),
    )
}

fn open_new(profile: &Profile, window: &mut Window, cx: &mut App) {
    let job = NameFor::NewGroup {
        id: profile.id.clone(),
        name: profile.name.clone(),
    };
    open_name_dialog(s::NEW_GROUP, job, String::new(), window, cx);
}

fn open_rename(name: &str, window: &mut Window, cx: &mut App) {
    let job = NameFor::Rename(name.to_owned());
    open_name_dialog(s::RENAME_GROUP, job, name.to_owned(), window, cx);
}

fn open_name_dialog(
    title: &'static str,
    job: NameFor,
    value: String,
    window: &mut Window,
    cx: &mut App,
) {
    let view = cx.new(|cx| NameView::new(job, value, window, cx));
    window.open_dialog(cx, move |d, _, _| {
        let on_enter = view.clone();
        d.title(title)
            .w(px(420.))
            .child(view.clone())
            // Enter saves. The dialog closes once that worked.
            .on_ok(move |_, window, cx| {
                on_enter.update(cx, |v, cx| v.save(window, cx));
                false
            })
    });
}

fn open_dissolve(name: &str, window: &mut Window, cx: &mut App) {
    let name = name.to_owned();
    let model = AppState::get(cx).profiles.read(cx);
    let profiles = grouped(&model.profiles)
        .get(&name)
        .map_or(0, |g| g.profiles.len());
    window.open_alert_dialog(cx, move |alert, _, _| {
        let name = name.clone();
        alert
            .icon(Icon::new(IconName::FolderX))
            .title(s::DISSOLVE_GROUP)
            .description(s::dissolve_group_question(&name, profiles))
            .show_cancel(true)
            .ok_text(s::DISSOLVE)
            .on_ok(move |_, window, cx| {
                let name = name.clone();
                change(move |store| store.dissolve_group(&name), window, cx);
                true
            })
    });
}

/// What the name dialog asks a name for.
#[derive(Clone)]
enum NameFor {
    /// A new group that begins with this profile.
    NewGroup {
        id: String,
        name: String,
    },
    Rename(String),
}

struct NameView {
    job: NameFor,
    name: Entity<InputState>,
    error: Option<String>,
    busy: bool,
}

impl NameView {
    fn new(job: NameFor, value: String, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let name = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder(s::GROUP_NAME_PLACEHOLDER)
                .default_value(value)
        });
        name.update(cx, |n, cx| n.focus(window, cx));
        Self {
            job,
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
            self.error = Some(s::GROUP_NAME_REQUIRED.into());
            cx.notify();
            return;
        }
        let (services, job) = (AppState::services(cx), self.job.clone());
        let new_name = name.clone();
        let work = background::run(move || {
            let store = services.profiles();
            let profiles = match job {
                NameFor::NewGroup { id, .. } => store.set_group(&[id], Some(&new_name)),
                NameFor::Rename(old) => store.rename_group(&old, &new_name),
            }?;
            Ok::<_, ProfilesError>((profiles, store.order()?))
        });
        self.busy = true;
        self.error = None;
        cx.notify();
        cx.spawn_in(window, async move |this, cx| {
            let result = work.await;
            this.update_in(cx, |this, window, cx| {
                this.busy = false;
                match result {
                    Ok(Ok((profiles, order))) => {
                        take(profiles, order, cx);
                        change_folded(cx, |settings| match &this.job {
                            // An earlier group of that name may have been
                            // folded; the new one shows its profile.
                            NameFor::NewGroup { .. } => settings.set_group_folded(&name, false),
                            NameFor::Rename(old) => {
                                let folded = settings.is_group_folded(old);
                                settings.set_group_folded(old, false);
                                settings.set_group_folded(&name, folded);
                            }
                        });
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

impl Render for NameView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme().clone();
        let (help, label) = match &self.job {
            NameFor::NewGroup { name, .. } => (Some(s::new_group_help(name)), s::CREATE),
            NameFor::Rename(_) => (None, s::RENAME),
        };
        v_flex()
            .gap_3()
            .child(Input::new(&self.name))
            .when_some(help, |d, help| d.child(crate::widgets::help(help, cx)))
            .when_some(self.error.clone(), |d, e| {
                d.child(div().text_xs().text_color(theme.danger).child(e))
            })
            .child(
                h_flex().justify_end().child(
                    Button::new("save-group")
                        .primary()
                        .label(label)
                        .loading(self.busy)
                        .disabled(self.busy)
                        .on_click(cx.listener(|this, _, window, cx| this.save(window, cx))),
                ),
            )
    }
}

/// The row of a group in the sidebar: click it to fold or unfold. `active`
/// marks a folded group that holds the profile on show.
pub fn group_header(
    name: &str,
    count: usize,
    folded: bool,
    active: bool,
    cx: &App,
) -> gpui::AnyElement {
    use gpui::StatefulInteractiveElement as _;
    use gpui_component::menu::{ContextMenuExt as _, DropdownMenu as _};

    let theme = cx.theme();
    let key = group_key(name);
    let row = SharedString::from(format!("group-{key}"));
    let selector = row.to_string();
    let (toggled, for_button, for_row) = (name.to_owned(), name.to_owned(), name.to_owned());
    let line = h_flex().id(row.clone()).debug_selector(|| selector);
    reorder::draggable_group(line, name, List::Sidebar)
        .group(row.clone())
        .h(px(28.))
        .pl_1()
        .pr_1()
        .gap_1()
        .rounded(theme.radius)
        .cursor_pointer()
        .text_xs()
        .text_color(theme.muted_foreground)
        .when(active, |d| {
            d.bg(theme.sidebar_accent)
                .text_color(theme.sidebar_accent_foreground)
        })
        .hover(|d| d.bg(theme.sidebar_accent))
        .child(
            Icon::new(if folded {
                IconName::ChevronRight
            } else {
                IconName::ChevronDown
            })
            .xsmall(),
        )
        .child(
            div()
                .min_w_0()
                .truncate()
                .font_semibold()
                .child(SharedString::from(name.to_owned())),
        )
        .child(div().flex_1().flex_shrink_0().child(count.to_string()))
        .child(
            div().invisible().group_hover(row, |d| d.visible()).child(
                Button::new(SharedString::from(format!("group-menu-{key}")))
                    .ghost()
                    .xsmall()
                    .icon(Icon::new(IconName::Ellipsis))
                    .dropdown_menu(move |menu, _, _| manage_menu(&for_button, menu)),
            ),
        )
        .on_click(move |_, _, cx| {
            set_folded(&toggled, !folded, cx);
            cx.refresh_windows();
        })
        .context_menu(move |menu, _, _| manage_menu(&for_row, menu))
        .into_any_element()
}

#[cfg(test)]
mod tests {
    use gpui::TestAppContext;

    use super::*;
    use crate::state::testing::{in_menu_of, wait_for, window_with};
    use crate::views::shell::{Route, Shell};

    #[gpui::test]
    fn the_menu_of_a_profile(cx: &mut TestAppContext) {
        let (_dir, shell, mut cx) = window_with(&["A", "B"], cx, |window, cx| {
            Shell::new(Route::Home, window, cx)
        });
        let cx = &mut cx;
        // Play, the folder, then the name.
        in_menu_of("profile-b", "down down down enter", cx);
        assert!(cx.update(|window, cx| window.has_active_dialog(cx)));
        cx.update(|window, cx| window.close_all_dialogs(cx));

        // The last entry deletes, after a question.
        shell.update(cx, |s, cx| s.navigate(Route::Overview, cx));
        in_menu_of("card-b", "up enter", cx);
        assert!(cx.update(|window, cx| window.has_active_dialog(cx)));
        let there = |cx: &App| AppState::get(cx).profiles.read(cx).profiles.len();
        assert_eq!(cx.read(there), 2);
        cx.update(|window, cx| window.close_all_dialogs(cx));

        // The menu inside of it: a new group, which asks for a name, and
        // no group.
        let store = cx.read(AppState::services).profiles();
        store.set_group(&["a"], Some("Mods")).unwrap();
        cx.update(|_, cx| AppState::reload_from_disk(cx));
        let group = |id: &str, cx: &App| {
            let model = AppState::get(cx).profiles.read(cx);
            model.get(id).unwrap().group.clone()
        };
        wait_for(cx, |cx| group("a", cx).is_some());
        in_menu_of("card-b", "down down down down down right enter", cx);
        wait_for(cx, |cx| group("b", cx).as_deref() == Some("Mods"));
    }
}
