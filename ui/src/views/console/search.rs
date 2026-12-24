//! Searching the lines of a console.
//!
//! The whole log is searched, off the UI thread where that takes long. The
//! matches show among the lines around them, and one of them after the
//! other can be gone to.

use std::time::Duration;

use ferrite_app::log::{Counted, Cursor, Direction, Found, Match, Query};
use gpui::{
    AppContext as _, Context, Entity, InteractiveElement as _, IntoElement, KeyDownEvent,
    ParentElement as _, SharedString, Styled as _, Subscription, Task, Window, div, px,
};
use gpui_component::button::{Button, ButtonVariants as _};
use gpui_component::input::{Input, InputEvent, InputState};
use gpui_component::{ActiveTheme as _, Disableable as _, Icon, Sizable as _, h_flex};
use gpui_kit_assets::IconName;

use super::Console;
use crate::background;
use crate::strings as s;

/// Chunks of 64 KiB that are looked through at once: so few that nobody
/// waits for it, or as many as a thread of their own is worth.
const FEW: usize = 8;
const MANY: usize = 512;

/// How often new lines are counted.
const COUNT_AGAIN: Duration = Duration::from_millis(300);

pub struct Search {
    input: Entity<InputState>,
    /// What is looked for.
    text: SharedString,
    query: Option<Query>,
    counted: Counted,
    complete: bool,
    /// The match that was gone to, and which one it is.
    current: Option<Match>,
    place: Option<u64>,
    counting: Option<Task<()>>,
    /// The way to a match that is far away.
    seeking: Option<(Direction, Task<()>)>,
    _input: Subscription,
}

impl Search {
    pub fn query(&self) -> Option<&Query> {
        self.query.as_ref()
    }

    pub fn current(&self) -> Option<Match> {
        self.current
    }

    pub fn status(&self) -> String {
        let total = self.counted.total();
        match (&self.query, self.place) {
            (None, _) => String::new(),
            (Some(_), _) if total == 0 && self.complete => s::NO_MATCHES.to_owned(),
            (Some(_), _) if self.seeking.is_some() || total == 0 => s::SEARCHING.to_owned(),
            (Some(_), place) => s::matches(place, total, self.complete),
        }
    }
}

impl Console {
    pub fn open_search(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.search.is_none() {
            let input = cx.new(|cx| InputState::new(window, cx).placeholder(s::SEARCH_LOG));
            let on_input = cx.subscribe(&input, |this, _, e: &InputEvent, cx| match e {
                InputEvent::Change => this.search_changed(cx),
                InputEvent::PressEnter { shift: true, .. } => this.go_on(Direction::Up, cx),
                InputEvent::PressEnter { .. } => this.go_on(Direction::Down, cx),
                _ => {}
            });
            self.search = Some(Search {
                input,
                text: SharedString::default(),
                query: None,
                counted: Counted::default(),
                complete: false,
                current: None,
                place: None,
                counting: None,
                seeking: None,
                _input: on_input,
            });
        }
        if let Some(search) = &self.search {
            search.input.update(cx, |input, cx| input.focus(window, cx));
        }
        cx.notify();
    }

    fn close_search(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.search = None;
        window.focus(&self.focus, cx);
        cx.notify();
    }

    fn search_changed(&mut self, cx: &mut Context<Self>) {
        // The field also tells of a change when Enter is pressed.
        let Some(search) = &self.search else { return };
        if search.input.read(cx).value() == search.text {
            return;
        }
        // While a word is typed, the view stays at the match it has.
        let at = self.search.as_ref().and_then(|s| s.current);
        self.search_from_start(cx);
        let Some(log) = self.log(cx) else { return };
        let row = at.and_then(|at| log.row_of(at));
        let row = row.unwrap_or_else(|| self.scroll.0.borrow().visible().0.start);
        if let Some(cursor) = log.cursor_at(row, Direction::Down) {
            self.seek(cursor, Direction::Down, cx);
        }
    }

    /// Look for what is typed in, with nothing known about it yet.
    pub(super) fn search_from_start(&mut self, cx: &mut Context<Self>) {
        let Some(search) = &mut self.search else {
            return;
        };
        search.text = search.input.read(cx).value();
        search.query = Query::new(&search.text);
        search.counted = Counted::default();
        search.complete = false;
        search.current = None;
        search.place = None;
        search.seeking = None;
        search.counting = search.query.is_some().then(|| cx.spawn(Self::count));
        cx.notify();
    }

    /// Count the matches, and then those in the lines that are added.
    async fn count(this: gpui::WeakEntity<Self>, cx: &mut gpui::AsyncApp) {
        loop {
            let next = this.read_with(cx, |this, cx| {
                let search = this.search.as_ref()?;
                let (log, query) = (this.log(cx)?.clone(), search.query.clone()?);
                let complete = search.counted.is_complete(&log);
                Some((log, query, search.counted.next(), complete))
            });
            let Ok(Some((log, query, from, complete))) = next else {
                return;
            };
            if complete {
                cx.background_executor().timer(COUNT_AGAIN).await;
                continue;
            }
            let more = background::run(move || log.count_on(&query, from, MANY)).await;
            let Ok(more) = more else { return };
            let counted = this.update(cx, |this, cx| {
                let Some(log) = this.log(cx).cloned() else {
                    return;
                };
                if let Some(search) = &mut this.search {
                    search.counted.add(more);
                    search.complete = search.counted.has_seen_the_end();
                    if let (None, Some(at), Some(query)) =
                        (search.place, search.current, &search.query)
                    {
                        search.place = search.counted.place(&log, query, at);
                    }
                    cx.notify();
                }
            });
            if counted.is_err() {
                return;
            }
        }
    }

    /// Go to the next match in this direction.
    pub(super) fn go_on(&mut self, direction: Direction, cx: &mut Context<Self>) {
        let (Some(search), Some(log)) = (&self.search, self.log(cx)) else {
            return;
        };
        // Already on the way there.
        if matches!(&search.seeking, Some((way, _)) if *way == direction) {
            return;
        }
        let cursor = match search.current {
            Some(at) => Some(log.cursor_from(at, direction)),
            None => log.cursor_at(self.scroll.0.borrow().visible().0.start, direction),
        };
        if let Some(cursor) = cursor {
            self.seek(cursor, direction, cx);
        }
    }

    fn seek(&mut self, cursor: Cursor, direction: Direction, cx: &mut Context<Self>) {
        let Some(log) = self.log(cx).cloned() else {
            return;
        };
        let Some(search) = &mut self.search else {
            return;
        };
        let Some(query) = search.query.clone() else {
            return;
        };
        search.seeking = None;
        match log.find(&query, cursor, &search.counted, FEW) {
            Found::Match(at) => self.go_to(at, cx),
            Found::Nothing => {}
            Found::NotYet(cursor) => {
                let counted = search.counted.clone();
                let task = cx.spawn(async move |this, cx| {
                    let mut cursor = cursor;
                    loop {
                        let (log, query, counted) = (log.clone(), query.clone(), counted.clone());
                        let found =
                            background::run(move || log.find(&query, cursor, &counted, MANY));
                        let found = match found.await {
                            Ok(Found::NotYet(on)) => {
                                cursor = on;
                                continue;
                            }
                            Ok(Found::Match(at)) => Some(at),
                            Ok(Found::Nothing) | Err(_) => None,
                        };
                        this.update(cx, |this, cx| {
                            if let Some(search) = &mut this.search {
                                search.seeking = None;
                            }
                            if let Some(at) = found {
                                this.go_to(at, cx);
                            }
                            cx.notify();
                        })
                        .ok();
                        return;
                    }
                });
                search.seeking = Some((direction, task));
            }
        }
        cx.notify();
    }

    fn go_to(&mut self, at: Match, cx: &mut Context<Self>) {
        let Some(log) = self.log(cx).cloned() else {
            return;
        };
        let Some(row) = log.row_of(at) else { return };
        self.scroll.0.borrow_mut().show(row);
        self.show_aside = Some(at);
        if let Some(search) = &mut self.search {
            search.current = Some(at);
            let query = search.query.as_ref();
            search.place = query.and_then(|q| search.counted.place(&log, q, at));
        }
        cx.notify();
    }

    pub(super) fn render_search(&self, cx: &mut Context<Self>) -> Option<impl IntoElement + use<>> {
        let search = self.search.as_ref()?;
        let theme = cx.theme();
        let nothing = search.counted.total() == 0 && search.current.is_none();
        let step = |id, icon, tooltip| {
            Button::new(id)
                .xsmall()
                .ghost()
                .icon(Icon::new(icon))
                .tooltip(tooltip)
                .disabled(nothing)
        };
        let up = step("match-up", IconName::ChevronUp, s::PREVIOUS_MATCH);
        let down = step("match-down", IconName::ChevronDown, s::NEXT_MATCH);
        Some(
            h_flex()
                .px_3()
                .py_1()
                .gap_1()
                .border_b_1()
                .border_color(theme.border)
                .on_key_down(cx.listener(|this, e: &KeyDownEvent, window, cx| {
                    if e.keystroke.key == "escape" {
                        cx.stop_propagation();
                        this.close_search(window, cx);
                    }
                }))
                .child(
                    div().w(px(280.)).child(
                        Input::new(&search.input).small().prefix(
                            Icon::new(IconName::Search)
                                .small()
                                .text_color(theme.muted_foreground),
                        ),
                    ),
                )
                .child(up.on_click(cx.listener(|this, _, _, cx| this.go_on(Direction::Up, cx))))
                .child(down.on_click(cx.listener(|this, _, _, cx| this.go_on(Direction::Down, cx))))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .px_1()
                        .text_xs()
                        .text_color(theme.muted_foreground)
                        .child(search.status()),
                )
                .child(
                    Button::new("close-search")
                        .xsmall()
                        .ghost()
                        .icon(Icon::new(IconName::X))
                        .tooltip(s::CLOSE_SEARCH)
                        .on_click(cx.listener(|this, _, window, cx| this.close_search(window, cx))),
                ),
        )
    }
}
