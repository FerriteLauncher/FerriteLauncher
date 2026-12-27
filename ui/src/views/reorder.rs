//! Dragging profiles, in the sidebar and on All profiles: between two
//! others, onto a group, and along a list that is longer than the window.
//!
//! What a drop would do shows while dragging: a line where the profile
//! will be, or the name of the group it will go into highlighted. Where a
//! drop would change nothing, nothing shows.

use std::cell::Cell;
use std::cmp::Ordering;
use std::rc::Rc;
use std::time::Duration;

use ferrite_launcher::{Profile, Spot, group_key};
use gpui::{
    AnyElement, App, AppContext as _, Bounds, Context, Div, Hsla, InteractiveElement, IntoElement,
    ParentElement as _, Pixels, Point, Render, ScrollHandle, SharedString, Stateful,
    StatefulInteractiveElement, StyleRefinement, Styled as _, Subscription, Window, div, point,
    prelude::FluentBuilder as _, px,
};
use gpui_component::button::{Button, ButtonVariants as _};
use gpui_component::{
    ActiveTheme as _, Icon, Sizable as _, StyledExt as _, WindowExt as _, h_flex,
};
use gpui_kit_assets::IconName;

use super::carry::Carried;
use super::groups;
use super::profile_icon::profile_icon;
use crate::models::profiles::List;
use crate::state::AppState;
use crate::strings as s;

/// How thick the line is.
const LINE: f32 = 2.;

/// A profile being dragged. It draws its icon and name beside the pointer,
/// where it covers no line.
#[derive(Clone)]
pub struct DraggedProfile {
    id: String,
    group: Option<String>,
    profile: Rc<Profile>,
    /// Where the pointer was on what is dragged.
    grabbed: Point<Pixels>,
}

impl DraggedProfile {
    fn is_in(&self, group: Option<&str>) -> bool {
        self.group == group.map(group_key)
    }
}

impl Render for DraggedProfile {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let icon = profile_icon(&self.profile, px(20.), cx).into_any_element();
        let name = self.profile.name.clone().into();
        name_at_pointer(Some(icon), name, self.grabbed, cx)
    }
}

/// The title of a group being dragged.
#[derive(Clone)]
pub struct DraggedGroup {
    name: SharedString,
    /// The list it is dragged in.
    list: List,
    grabbed: Point<Pixels>,
}

impl DraggedGroup {
    /// Where it goes when it is dropped on the title of `other`: to the
    /// place of that one, which makes room.
    fn spot(&self, other: &str, cx: &App) -> Option<Spot> {
        let names = groups::group_names(cx);
        let place = |name: &str| {
            let key = group_key(name);
            names.iter().position(|n| group_key(n) == key)
        };
        let (from, to) = (place(&self.name)?, place(other)?);
        match from.cmp(&to) {
            Ordering::Less => Some(Spot::After(other.to_owned())),
            Ordering::Greater => Some(Spot::Before(other.to_owned())),
            Ordering::Equal => None,
        }
    }
}

impl Render for DraggedGroup {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        name_at_pointer(None, self.name.clone(), self.grabbed, cx)
    }
}

/// Let the user drag `title`, the one of the group `name` in `list`.
pub fn draggable_group(title: Stateful<Div>, name: &str, list: List) -> Stateful<Div> {
    let dragged = DraggedGroup {
        name: name.to_owned().into(),
        list,
        grabbed: Point::default(),
    };
    title.on_drag(dragged, |dragged, grabbed, _, cx| {
        cx.new(|_| DraggedGroup {
            grabbed,
            ..dragged.clone()
        })
    })
}

/// Put a group beside another one. The lists show it at once.
fn place_group(dragged: &DraggedGroup, onto: &str, window: &mut Window, cx: &mut App) {
    let Some(spot) = dragged.spot(onto, cx) else {
        return;
    };
    let model = AppState::get(cx).profiles.clone();
    let shown = model.read(cx).shown(dragged.list);
    model.update(cx, |m, cx| m.place_group(&dragged.name, &spot, &shown, cx));
    let name = dragged.name.clone();
    groups::change(
        move |store| {
            store.place_group(&name, &spot, &shown)?;
            Ok(vec![])
        },
        window,
        cx,
    );
}

/// What is drawn while something is dragged: its icon and its name.
pub(super) fn name_at_pointer(
    icon: Option<AnyElement>,
    name: SharedString,
    grabbed: Point<Pixels>,
    cx: &App,
) -> Div {
    let theme = cx.theme();
    div().pl(grabbed.x + px(12.)).pt(grabbed.y + px(12.)).child(
        h_flex()
            .max_w(px(220.))
            .gap_2()
            .px_2()
            .py_1p5()
            .rounded(theme.radius)
            .border_1()
            .border_color(theme.border)
            .bg(theme.popover)
            .text_color(theme.popover_foreground)
            .text_sm()
            .font_medium()
            .children(icon)
            .child(div().min_w_0().truncate().child(name)),
    )
}

/// Let the user drag `element`, which stands for the profile `p`.
pub fn draggable(element: Stateful<Div>, p: &Profile) -> Stateful<Div> {
    let dragged = DraggedProfile {
        id: p.id.clone(),
        group: p.group.as_deref().map(group_key),
        profile: Rc::new(p.clone()),
        grabbed: Point::default(),
    };
    element.on_drag(dragged, |dragged, grabbed, _, cx| {
        cx.new(|_| DraggedProfile {
            grabbed,
            ..dragged.clone()
        })
    })
}

/// Let `element` get profiles that are dropped on it, for `act`.
pub fn takes_profiles<E: InteractiveElement>(
    element: E,
    act: impl Fn(&Profile, &mut Window, &mut App) + 'static,
    cx: &App,
) -> E {
    let over = cx.theme().drop_target;
    element
        .drag_over::<DraggedProfile>(move |d, _, _, _| d.bg(over))
        .on_drop(move |dragged: &DraggedProfile, window, cx| {
            let profiles = AppState::get(cx).profiles.clone();
            if let Some(p) = profiles.read(cx).get(&dragged.id).cloned() {
                act(&p, window, cx)
            }
        })
}

/// Escape ends a drag, and nothing is moved, as long as the subscription
/// is kept.
pub fn escape_ends_drag(cx: &mut App) -> Subscription {
    cx.intercept_keystrokes(|e, window, cx| {
        if e.keystroke.key == "escape" && cx.stop_active_drag(window) {
            cx.stop_propagation()
        }
    })
}

/// How the profiles of a list follow each other.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Along {
    Down,
    Across,
}

/// The profiles of one group as a list shows them, for dropping others
/// between them.
pub struct Slots<'a> {
    pub list: List,
    pub profiles: &'a [&'a Profile],
    pub along: Along,
    /// The space between two of them.
    pub gap: f32,
}

impl Slots<'_> {
    /// `element`, which shows the profile number `ix`: what is dropped on
    /// its first half goes before that profile, on the other half after it.
    pub fn around(&self, ix: usize, element: impl IntoElement, cx: &App) -> Div {
        let id = |ix: usize| self.profiles.get(ix).map(|p| p.id.clone());
        let this = self.profiles[ix].id.clone();
        let half = |spot: Spot, neighbour: Option<String>| {
            let first = matches!(spot, Spot::Before(_));
            let (area, edge) = half_of(self.along, first, self.gap);
            self.place_on_drop(area, edge, spot, neighbour, cx)
        };
        div()
            .relative()
            .child(element)
            .when(cx.has_active_drag(), |d| {
                d.child(half(
                    Spot::Before(this.clone()),
                    ix.checked_sub(1).and_then(id),
                ))
                .child(half(Spot::After(this), id(ix + 1)))
            })
    }

    /// The empty space after the last profile: what is dropped there goes
    /// after it.
    pub fn rest(&self, space: Div, cx: &App) -> Div {
        let Some(last) = self.profiles.last().filter(|_| cx.has_active_drag()) else {
            return space;
        };
        let out = px(-(self.gap + LINE) / 2.);
        let area = div().size_full();
        let (area, edge) = match self.along {
            Along::Down => (area.left_0().top(out), Edge::Top),
            Along::Across => (area.top_0().left(out), Edge::Left),
        };
        let spot = Spot::After(last.id.clone());
        space
            .relative()
            .child(self.place_on_drop(area, edge, spot, None, cx))
    }

    /// `area` takes a dropped profile to `spot`. It has the line at `edge`.
    /// The profile `neighbour`, if any, is there already.
    fn place_on_drop(
        &self,
        area: Div,
        edge: Edge,
        spot: Spot,
        neighbour: Option<String>,
        cx: &App,
    ) -> Div {
        let list = self.list;
        let color = cx.theme().drag_border;
        let moves = move |dragged: &DraggedProfile, spot: &Spot| {
            dragged.id != spot.beside() && Some(&dragged.id) != neighbour.as_ref()
        };
        let (shows, to) = (moves.clone(), spot.clone());
        area.absolute()
            .drag_over::<DraggedProfile>(move |d, dragged, _, _| {
                if !shows(dragged, &to) {
                    return d;
                }
                edge.line(d, color)
            })
            .on_drop(move |dragged: &DraggedProfile, window, cx| {
                if moves(dragged, &spot) {
                    place(&dragged.id, spot.clone(), list, window, cx)
                }
            })
    }
}

#[derive(Debug, Clone, Copy)]
pub(super) enum Edge {
    Top,
    Bottom,
    Left,
    Right,
}

impl Edge {
    /// The line that says where something will be.
    pub(super) fn line(self, d: StyleRefinement, color: Hsla) -> StyleRefinement {
        let line = px(LINE);
        let d = d.border_color(color);
        match self {
            Edge::Top => d.border_t(line),
            Edge::Bottom => d.border_b(line),
            Edge::Left => d.border_l(line),
            Edge::Right => d.border_r(line),
        }
    }
}

/// The first half of something in a list, or the other one, and its edge
/// that is away from the middle.
pub(super) fn half_of(along: Along, first: bool, gap: f32) -> (Div, Edge) {
    // Half of the space around it is its own, and half of the line.
    let out = px(-(gap + LINE) / 2.);
    let middle = gpui::relative(0.5);
    let area = match along {
        Along::Down => div().absolute().left_0().right_0(),
        Along::Across => div().absolute().top(out).bottom(out),
    };
    match (along, first) {
        (Along::Down, true) => (area.top(out).bottom(middle), Edge::Top),
        (Along::Down, false) => (area.top(middle).bottom(out), Edge::Bottom),
        (Along::Across, true) => (area.left(out).right(middle), Edge::Left),
        (Along::Across, false) => (area.left(middle).right(out), Edge::Right),
    }
}

/// Put the profile `id` to `spot`. The lists show it at once.
fn place(id: &str, spot: Spot, list: List, window: &mut Window, cx: &mut App) {
    let model = AppState::get(cx).profiles.clone();
    let shown = model.read(cx).shown(list);
    model.update(cx, |m, cx| m.place(id, &spot, &shown, cx));
    let id = id.to_owned();
    groups::change(
        move |store| Ok(vec![store.place(&id, &spot, &shown)?]),
        window,
        cx,
    );
}

/// `title`, the one of `group` (`None`: of the profiles in no group) above
/// its profiles `slots`. A profile that is dropped on it goes into that
/// group, or to the front when it is in there already. A group that is
/// dropped on it takes its place.
pub fn onto_group(title: Div, group: Option<String>, slots: &Slots, cx: &App) -> Div {
    let theme = cx.theme();
    let (over, color) = (theme.drop_target, theme.drag_border);
    let first = slots.profiles.first().map(|p| p.id.clone());
    let list = slots.list;
    let (into, front, goes_first) = (group.clone(), group.clone(), first.clone());
    let title = match group.clone() {
        Some(name) => {
            let onto = name.clone();
            title
                .drag_over::<DraggedGroup>(move |d, dragged, _, cx| match dragged.spot(&onto, cx) {
                    Some(Spot::Before(_)) => Edge::Top.line(d, color),
                    Some(Spot::After(_)) => Edge::Bottom.line(d, color),
                    None => d,
                })
                .on_drop(move |dragged: &DraggedGroup, window, cx| {
                    place_group(dragged, &name, window, cx)
                })
        }
        None => title,
    };
    title
        .relative()
        .rounded(theme.radius)
        .border_1()
        .border_color(gpui::transparent_black())
        .drag_over::<DraggedProfile>(move |d, dragged, _, _| {
            if dragged.is_in(into.as_deref()) {
                d
            } else {
                d.bg(over).border_color(color)
            }
        })
        .when(cx.has_active_drag(), |d| {
            d.child(
                div()
                    .absolute()
                    .top_0()
                    .left_0()
                    .right_0()
                    // Where the line above the first profile is.
                    .bottom(px(-LINE - 1.))
                    .drag_over::<DraggedProfile>(move |d, dragged, _, _| {
                        let is_first = goes_first.as_ref() == Some(&dragged.id);
                        if dragged.is_in(front.as_deref()) && !is_first {
                            d.border_color(color).border_b(px(LINE))
                        } else {
                            d
                        }
                    }),
            )
        })
        .on_drop(move |dragged: &DraggedProfile, window, cx| {
            if !dragged.is_in(group.as_deref()) {
                groups::move_profile(&dragged.id, group.clone(), window, cx)
            } else if let Some(first) = first.clone().filter(|f| *f != dragged.id) {
                place(&dragged.id, Spot::Before(first), list, window, cx)
            }
        })
}

/// While the profiles are in the user's own order: the button that sorts
/// them by themselves again.
pub fn sort_again_button(cx: &App) -> Option<Button> {
    let model = AppState::get(cx).profiles.read(cx);
    model.order.is_some().then(|| {
        Button::new("sort-again")
            .ghost()
            .xsmall()
            .icon(Icon::new(IconName::ListRestart))
            .tooltip(s::SORT_AGAIN_TOOLTIP)
            .on_click(|_, window, cx| ask_to_sort_again(window, cx))
    })
}

pub fn ask_to_sort_again(window: &mut Window, cx: &mut App) {
    window.open_alert_dialog(cx, |alert, _, _| {
        alert
            .icon(Icon::new(IconName::ListRestart))
            .title(s::SORT_AGAIN)
            .description(s::SORT_AGAIN_QUESTION)
            .show_cancel(true)
            .ok_text(s::SORT_AGAIN_OK)
            .on_ok(|_, window, cx| {
                groups::change(|store| store.forget_order().map(|()| vec![]), window, cx);
                true
            })
    });
}

/// Scrolls a list while a profile is dragged near its upper or lower edge,
/// also when the pointer rests there.
#[derive(Clone, Default)]
pub struct EdgeScroll {
    handle: ScrollHandle,
    /// Pixels per step, down when positive.
    speed: Rc<Cell<f32>>,
    running: Rc<Cell<bool>>,
}

/// How near the edge the list begins to scroll, inside and outside it.
const EDGE: f32 = 40.;
const FASTEST: f32 = 14.;
const STEP: Duration = Duration::from_millis(16);

impl EdgeScroll {
    /// Make `list` scroll. It has to be one that can.
    pub fn on(&self, list: Stateful<Div>) -> Stateful<Div> {
        let (of_profiles, of_groups, of_others) = (self.clone(), self.clone(), self.clone());
        list.track_scroll(&self.handle)
            .on_drag_move::<DraggedGroup>(move |e, window, cx| {
                of_groups.follow(e.event.position, e.bounds, window, cx)
            })
            .on_drag_move::<DraggedProfile>(move |e, window, cx| {
                of_profiles.follow(e.event.position, e.bounds, window, cx)
            })
            .on_drag_move::<Carried>(move |e, window, cx| {
                of_others.follow(e.event.position, e.bounds, window, cx)
            })
    }

    /// The pointer is at `at`, and the list takes up `area`.
    fn follow(&self, at: Point<Pixels>, area: Bounds<Pixels>, window: &mut Window, cx: &mut App) {
        let beside = at.x < area.left() || at.x > area.right();
        self.speed.set(if beside {
            0.
        } else {
            speed(at.y.into(), area.top().into(), area.bottom().into())
        });
        self.run(window, cx);
    }

    fn run(&self, window: &mut Window, cx: &mut App) {
        if self.speed.get() == 0. || self.running.replace(true) {
            return;
        }
        let this = self.clone();
        window
            .spawn(cx, async move |cx| {
                while cx
                    .update(|window, cx| this.step(window, cx))
                    .unwrap_or(false)
                {
                    cx.background_executor().timer(STEP).await;
                }
                this.running.set(false);
            })
            .detach();
    }

    /// Scroll a little. Whether there is more to do.
    fn step(&self, window: &mut Window, cx: &mut App) -> bool {
        let speed = self.speed.get();
        if speed == 0. || !cx.has_active_drag() {
            return false;
        }
        let offset = self.handle.offset();
        let y = (offset.y - px(speed)).clamp(-self.handle.max_offset().y, px(0.));
        if y != offset.y {
            self.handle.set_offset(point(offset.x, y));
            window.refresh();
        }
        true
    }
}

/// How far a list from `top` to `bottom` scrolls at each step with the
/// pointer at `y`: faster the nearer it is to the edge.
fn speed(y: f32, top: f32, bottom: f32) -> f32 {
    // A low list keeps a part that does not scroll.
    let edge = EDGE.min((bottom - top) / 4.);
    let near = |inside: f32| {
        if inside >= edge || inside < -EDGE {
            0.
        } else {
            FASTEST * ((edge - inside) / edge).min(1.)
        }
    };
    near(bottom - y) - near(y - top)
}

#[cfg(test)]
mod tests {
    use ferrite_launcher::grouped_in;
    use gpui::{Modifiers, MouseButton, TestAppContext, VisualTestContext};

    use super::*;
    use crate::state::testing::{wait_for, window_with};
    use crate::views::shell::{Route, Shell};

    fn bounds(what: &'static str, cx: &mut VisualTestContext) -> Bounds<Pixels> {
        cx.run_until_parked();
        cx.debug_bounds(what).unwrap_or_else(|| panic!("no {what}"))
    }

    /// Drag `what` to `to`.
    fn drag(what: &'static str, to: Point<Pixels>, cx: &mut VisualTestContext) {
        let from = bounds(what, cx).center();
        let (left, none) = (MouseButton::Left, Modifiers::none());
        cx.simulate_mouse_down(from, left, none);
        cx.simulate_mouse_move(from + point(px(5.), px(5.)), left, none);
        cx.simulate_mouse_move(to, left, none);
        cx.simulate_mouse_up(to, left, none);
    }

    /// The names in the sidebar, or on All profiles, from the model.
    fn names(list: List, cx: &App) -> String {
        let model = AppState::get(cx).profiles.read(cx);
        let profiles = match list {
            List::Sidebar => model.profiles.iter().collect(),
            List::Cards => model.cards(),
        };
        let names: Vec<_> = profiles.iter().map(|p| p.name.as_str()).collect();
        names.join("")
    }

    fn on_disk(cx: &App) -> String {
        let list = AppState::services(cx).profiles().list().unwrap();
        list.profiles.into_iter().map(|p| p.name).collect()
    }

    fn home(window: &mut Window, cx: &mut Context<Shell>) -> Shell {
        Shell::new(Route::Home, window, cx)
    }

    #[gpui::test]
    fn dragged_between_others(cx: &mut TestAppContext) {
        let profiles = ["A", "B", "C", "D"];
        let (_dir, shell, mut cx) = window_with(&profiles, cx, home);
        let cx = &mut cx;
        let store = cx.read(AppState::services).profiles();
        store.mark_played("c", 5).unwrap();
        cx.update(|_, cx| AppState::reload_from_disk(cx));
        wait_for(cx, |cx| names(List::Sidebar, cx) == "CABD");
        assert_eq!(cx.read(|cx| names(List::Cards, cx)), "ABCD");

        // Where it is already: still no order.
        let a = bounds("profile-a", cx);
        drag("profile-c", a.origin + point(px(40.), px(3.)), cx);
        cx.run_until_parked();
        assert!(cx.read(|cx| AppState::get(cx).profiles.read(cx).order.is_none()));

        // Given up with Escape.
        let b = bounds("profile-b", cx);
        let (left, none) = (MouseButton::Left, Modifiers::none());
        cx.simulate_mouse_down(a.center(), left, none);
        cx.simulate_mouse_move(b.center(), left, none);
        cx.simulate_mouse_move(b.center() + point(px(0.), px(9.)), left, none);
        assert!(cx.update(|_, cx| cx.has_active_drag()));
        cx.simulate_keystrokes("escape");
        assert!(!cx.update(|_, cx| cx.has_active_drag()));
        cx.simulate_mouse_up(b.center() + point(px(0.), px(9.)), left, none);
        cx.run_until_parked();
        assert!(cx.read(|cx| AppState::get(cx).profiles.read(cx).order.is_none()));

        // Just below the middle of B: after it. It shows at once.
        let b = bounds("profile-b", cx);
        drag("profile-c", b.center() + point(px(0.), px(1.)), cx);
        for list in [List::Sidebar, List::Cards] {
            assert_eq!(cx.read(|cx| names(list, cx)), "ABCD");
        }
        wait_for(cx, |cx| {
            on_disk(cx) == "ABCD" && store.order().unwrap().is_some()
        });

        // Playing does not move it.
        store.mark_played("d", 9).unwrap();
        cx.update(|_, cx| AppState::reload_from_disk(cx));
        wait_for(cx, |cx| {
            let model = AppState::get(cx).profiles.read(cx);
            model.get("d").unwrap().last_played == Some(9)
        });
        assert_eq!(cx.read(|cx| names(List::Sidebar, cx)), "ABCD");

        // The empty space below the last one, and a card.
        let d = bounds("profile-d", cx);
        drag("profile-a", d.bottom_left() + point(px(40.), px(60.)), cx);
        wait_for(cx, |cx| on_disk(cx) == "BCDA");
        shell.update(cx, |s, cx| s.navigate(Route::Overview, cx));
        let b = bounds("card-b", cx);
        drag("card-d", b.origin + point(px(9.), px(30.)), cx);
        wait_for(cx, |cx| on_disk(cx) == "DBCA");
    }

    #[gpui::test]
    fn dragged_into_groups(cx: &mut TestAppContext) {
        let (_dir, _, mut cx) = window_with(&["A", "B", "C", "D"], cx, home);
        let cx = &mut cx;
        let store = cx.read(AppState::services).profiles();
        store.set_group(&["c", "d"], Some("Modded")).unwrap();
        cx.update(|_, cx| AppState::reload_from_disk(cx));
        let group = |id: &str, cx: &App| {
            let model = AppState::get(cx).profiles.read(cx);
            model.get(id).unwrap().group.clone()
        };
        wait_for(cx, |cx| group("d", cx).is_some());

        // On its name: only into it.
        let c = bounds("profile-c", cx);
        drag("profile-a", c.origin + point(px(40.), px(-15.)), cx);
        wait_for(cx, |cx| group("a", cx).is_some());
        assert_eq!(store.order().unwrap(), None);

        // Between two of its profiles, and out again.
        let d = bounds("profile-d", cx);
        drag("profile-b", d.origin + point(px(40.), px(3.)), cx);
        wait_for(cx, |cx| on_disk(cx) == "ACBD");
        assert_eq!(cx.read(|cx| group("b", cx)).as_deref(), Some("Modded"));
        let a = bounds("profile-a", cx);
        // The title of those in no group is above the group's.
        drag("profile-c", a.origin + point(px(40.), px(-55.)), cx);
        wait_for(cx, |cx| group("c", cx).is_none() && on_disk(cx) == "ABDC");
    }

    #[gpui::test]
    fn groups_dragged_onto_others(cx: &mut TestAppContext) {
        let (_dir, shell, mut cx) = window_with(&["A", "B", "C"], cx, home);
        let cx = &mut cx;
        let store = cx.read(AppState::services).profiles();
        for (id, group) in [("a", "1"), ("b", "2"), ("c", "3")] {
            store.set_group(&[id], Some(group)).unwrap();
        }
        cx.update(|_, cx| AppState::reload_from_disk(cx));
        let names = |cx: &App| groups::group_names(cx).concat();
        wait_for(cx, |cx| names(cx) == "123");

        // Down it goes below the other one, up above it.
        let three = bounds("group-3", cx);
        drag("group-1", three.center(), cx);
        assert_eq!(cx.read(names), "231");
        let saved = || {
            let list = store.list().unwrap();
            let groups = grouped_in(&list.profiles, list.order.as_ref()).groups;
            groups.into_iter().map(|g| g.name).collect::<String>()
        };
        wait_for(cx, |_| saved() == "231");
        shell.update(cx, |s, cx| s.navigate(Route::Overview, cx));
        let two = bounds("section-2", cx);
        drag("section-3", two.center(), cx);
        assert_eq!(cx.read(names), "321");
        wait_for(cx, |_| saved() == "321");
        // Nothing about the profiles changed.
        assert_eq!(cx.read(on_disk), "ABC");
        assert_eq!(cx.read(|cx| group_of("a", cx)), Some("1".into()));
    }

    fn group_of(id: &str, cx: &App) -> Option<String> {
        let model = AppState::get(cx).profiles.read(cx);
        model.get(id).unwrap().group.clone()
    }

    #[test]
    fn scrolls_only_near_the_edges() {
        for y in [140., 300., 460., 20., 580.] {
            assert_eq!(speed(y, 100., 500.), 0., "{y}");
        }
        assert_eq!(speed(500., 100., 500.), FASTEST);
        assert_eq!(speed(530., 100., 500.), FASTEST);
        assert_eq!(speed(480., 100., 500.), FASTEST / 2.);
        assert_eq!(speed(120., 100., 500.), -FASTEST / 2.);
        // Hardly any room, and none.
        assert_eq!(speed(110., 100., 120.), 0.);
        assert_eq!(speed(100., 100., 100.), 0.);
    }
}
