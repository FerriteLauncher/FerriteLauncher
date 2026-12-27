//! Dragging what a profile has: onto another profile, which gets a copy of
//! it, and to another place in its own list.
//!
//! A copy goes the way of a file that is dropped from outside: what is
//! there already stays, and what has to be known first is asked. The menus
//! have "Copy to profile" for the same.

use std::path::PathBuf;

use ferrite_app::Problem;
use ferrite_launcher::{LauncherError, ListedServer, Profile};
use gpui::{
    App, AppContext as _, Context, Div, EntityId, InteractiveElement, IntoElement,
    ParentElement as _, Pixels, Point, Render, SharedString, Stateful,
    StatefulInteractiveElement as _, Styled as _, Window, div, prelude::FluentBuilder as _, px,
};
use gpui_component::menu::PopupMenu;
use gpui_component::notification::Notification;
use gpui_component::{ActiveTheme as _, Icon, WindowExt as _};
use gpui_kit_assets::IconName;

use super::multiplayer_tab::shown_name;
use super::reorder::{Along, half_of, name_at_pointer};
use super::{add_files, menu};
use crate::background;
use crate::icons::IconRequest;
use crate::state::AppState;
use crate::strings as s;
use crate::widgets::{picture_tile, project_icon};

/// What another profile can get a copy of.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CopyOf {
    /// A mod, a pack or the folder of a world.
    File(PathBuf),
    /// An entry of the list of multiplayer servers.
    Server(ListedServer),
}

/// Something that is being dragged.
#[derive(Debug, Clone)]
pub struct Carried {
    name: SharedString,
    icon: Option<Picture>,
    /// The profile that has it, and what another one gets.
    copy: Option<(String, CopyOf)>,
    /// The list in which it can be moved.
    list: Option<InList>,
    /// Where the pointer was on what is dragged.
    grabbed: Point<Pixels>,
}

/// The picture beside a name. Without one that has the first letter.
#[derive(Debug, Clone)]
pub enum Picture {
    /// The icon of a mod or a pack.
    Icon(Option<IconRequest>),
    /// A picture on the disk.
    File(Option<PathBuf>),
}

#[derive(Debug, Clone)]
struct InList {
    /// The view that shows the list.
    view: EntityId,
    /// What the view knows it by.
    key: SharedString,
    /// Its place. Without one it can come into the list.
    at: Option<usize>,
}

impl Carried {
    pub fn new(name: impl Into<SharedString>) -> Self {
        Self {
            name: name.into(),
            icon: None,
            copy: None,
            list: None,
            grabbed: Point::default(),
        }
    }

    /// Its name shows with `picture`.
    pub fn picture(mut self, picture: Picture) -> Self {
        self.icon = Some(picture);
        self
    }

    /// Other profiles than `profile` can get a copy.
    pub fn copy(mut self, profile: &str, copy: Option<CopyOf>) -> Self {
        self.copy = copy.map(|c| (profile.to_owned(), c));
        self
    }

    /// It can be moved in the list of `view`, which knows it by `key`.
    pub fn within(
        mut self,
        view: EntityId,
        key: impl Into<SharedString>,
        at: Option<usize>,
    ) -> Self {
        let key = key.into();
        self.list = Some(InList { view, key, at });
        self
    }

    /// What the profile `id` gets when this is dropped on it.
    fn for_profile(&self, id: &str) -> Option<&CopyOf> {
        self.copy
            .as_ref()
            .filter(|(from, _)| from != id)
            .map(|(_, c)| c)
    }

    /// Its key and its place, when it is from the list of `view`.
    pub fn key_in(&self, view: EntityId) -> Option<(&SharedString, Option<usize>)> {
        let list = self.list.as_ref().filter(|l| l.view == view)?;
        Some((&list.key, list.at))
    }
}

impl Render for Carried {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let icon = self.icon.clone();
        let icon = icon.map(|i| match i {
            Picture::Icon(request) => project_icon(request.as_ref(), &self.name, px(20.), cx),
            Picture::File(file) => picture_tile(file, &self.name, px(20.), cx),
        });
        name_at_pointer(icon, self.name.clone(), self.grabbed, cx)
    }
}

/// Let the user drag `element`, which stands for `what`.
pub fn draggable(element: Stateful<Div>, what: Carried) -> Stateful<Div> {
    if what.copy.is_none() && what.list.is_none() {
        return element;
    }
    element.on_drag(what, |what, grabbed, _, cx| {
        cx.new(|_| Carried {
            grabbed,
            ..what.clone()
        })
    })
}

/// Let `element`, which stands for `profile`, get copies of what is dropped
/// on it.
pub fn takes_copies<E: InteractiveElement>(element: E, profile: &Profile, cx: &App) -> E {
    let over = cx.theme().drop_target;
    let (id, to) = (profile.id.clone(), profile.id.clone());
    element
        .drag_over::<Carried>(move |d, what, _, _| match what.for_profile(&id) {
            Some(_) => d.bg(over),
            None => d,
        })
        .on_drop(move |what: &Carried, window, cx| {
            if let Some(copy) = what.for_profile(&to) {
                give(copy, &to, window, cx)
            }
        })
}

/// Copy `copy` into the profile `to`.
fn give(copy: &CopyOf, to: &str, window: &mut Window, cx: &mut App) {
    let Some(profile) = AppState::get(cx).profiles.read(cx).get(to).cloned() else {
        return;
    };
    match copy.clone() {
        CopyOf::File(path) => add_files::add(&profile, vec![path], window, cx),
        CopyOf::Server(server) => give_server(server, profile, window, cx),
    }
}

fn give_server(server: ListedServer, profile: Profile, window: &mut Window, cx: &mut App) {
    if AppState::get(cx)
        .jobs
        .read(cx)
        .profile_busy(&profile.id, cx)
    {
        let note = Notification::warning(s::LISTED_SERVERS_LOCKED).title(profile.name);
        return window.push_notification(note, cx);
    }
    let services = AppState::services(cx);
    let (to, title) = (profile.clone(), shown_name(&server));
    let work = background::run(move || -> Result<bool, LauncherError> {
        let mut list = services.launcher().server_list(&to)?;
        let mut there = list.servers().into_iter();
        if there.any(|s| s.address.eq_ignore_ascii_case(&server.address)) {
            return Ok(false);
        }
        list.add(&server.name, &server.address)?;
        list.save()?;
        Ok(true)
    });
    window
        .spawn(cx, async move |cx| {
            let result = work.await;
            cx.update(|window, cx| {
                let note = match result {
                    Ok(Ok(true)) => Notification::success(s::server_copied(&title, &profile.name)),
                    Ok(Ok(false)) => {
                        Notification::info(s::server_there_already(&title, &profile.name))
                    }
                    Ok(Err(e)) => Notification::error(Problem::from_error(&e).full_text()),
                    Err(e) => Notification::error(e),
                };
                window.push_notification(note, cx)
            })
            .ok();
        })
        .detach();
}

/// The entry with which one of the other profiles gets a copy of what
/// `profile` has.
pub fn copy_to_menu(
    menu: PopupMenu,
    profile: &str,
    copy: Option<CopyOf>,
    window: &mut Window,
    cx: &mut Context<PopupMenu>,
) -> PopupMenu {
    let model = AppState::get(cx).profiles.read(cx);
    let others = model.profiles.iter().filter(|p| p.id != profile);
    let others: Vec<(String, String)> = others.map(|p| (p.id.clone(), p.name.clone())).collect();
    let Some(copy) = copy.filter(|_| !others.is_empty()) else {
        return menu;
    };
    let icon = Some(Icon::new(IconName::Copy));
    menu.submenu_with_icon(icon, s::COPY_TO_PROFILE, window, cx, move |menu, _, _| {
        let menu = menu.max_h(px(360.)).scrollable(others.len() > 10);
        others.iter().fold(menu, |menu, (id, name)| {
            let (copy, id) = (copy.clone(), id.clone());
            let give = move |window: &mut Window, cx: &mut App| give(&copy, &id, window, cx);
            menu.item(menu::plain_entry(name.clone(), give))
        })
    })
}

/// `row`, number `ix` in the list of `view` with `gap` between rows: what is dropped on its upper
/// half goes before it, on the lower half after it. `moved` gets its key
/// and the place at which it is then.
pub fn slot(
    ix: usize,
    row: impl IntoElement,
    gap: f32,
    view: EntityId,
    moved: impl Fn(&SharedString, usize, &mut Window, &mut App) + Clone + 'static,
    cx: &App,
) -> Div {
    let color = cx.theme().drag_border;
    let half = |first: bool| {
        let (area, edge) = half_of(Along::Down, first, gap);
        let before = if first { ix } else { ix + 1 };
        let moved = moved.clone();
        area.drag_over::<Carried>(move |d, what, _, _| match new_place(what, view, before) {
            Some(_) => edge.line(d, color),
            None => d,
        })
        .on_drop(move |what: &Carried, window, cx| {
            if let Some((key, _)) = what.key_in(view)
                && let Some(to) = new_place(what, view, before)
            {
                moved(key, to, window, cx)
            }
        })
    };
    div().relative().child(row).when(cx.has_active_drag(), |d| {
        d.child(half(true)).child(half(false))
    })
}

/// The place that `what` has in the list of `view` once it is dropped
/// before the row `before`. None when it is there already or cannot go
/// there.
fn new_place(what: &Carried, view: EntityId, before: usize) -> Option<usize> {
    match what.key_in(view)?.1 {
        Some(at) if before == at || before == at + 1 => None,
        Some(at) if at < before => Some(before - 1),
        _ => Some(before),
    }
}

/// Move the item at `from` in `list` to the place `to`.
pub fn moved<T>(mut list: Vec<T>, from: usize, to: usize) -> Vec<T> {
    if from < list.len() && to < list.len() {
        let item = list.remove(from);
        list.insert(to, item);
    }
    list
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn places_after_a_drop() {
        let (view, other) = (EntityId::from(1), EntityId::from(2));
        let at = |at| Carried::new("a").within(view, "a", at);
        let places = |what: &Carried| -> Vec<Option<usize>> {
            (0..=3).map(|i| new_place(what, view, i)).collect()
        };
        assert_eq!(places(&at(Some(0))), [None, None, Some(1), Some(2)]);
        assert_eq!(places(&at(Some(1))), [Some(0), None, None, Some(2)]);
        // From outside of the list.
        assert_eq!(places(&at(None)), [Some(0), Some(1), Some(2), Some(3)]);
        assert_eq!(new_place(&at(Some(1)), other, 0), None);
        assert_eq!(moved(vec!['a', 'b', 'c'], 0, 2), ['b', 'c', 'a']);
        assert_eq!(moved(vec!['a', 'b', 'c'], 2, 0), ['c', 'a', 'b']);
    }
}
