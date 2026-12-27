//! The output of a game or a server: the console of the Log tab and of
//! the Server tab.
//!
//! It follows the newest line until the person scrolls up. From then on it
//! stays where they read, and a button brings them back. Long lines are not
//! wrapped, but scrolled sideways. Text is selected with the mouse. The logs
//! of earlier games can be opened in it.

mod past;
mod search;
mod selection;
mod viewport;

use std::ops::Range;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

use ferrite_app::log::{Match, Spot};
use ferrite_app::{JobId, LogBuffer, LogStream};
use gpui::{
    App, BorderStyle, Bounds, ClipboardItem, ContentMask, Context, Entity, FocusHandle,
    InteractiveElement as _, IntoElement, KeyDownEvent, MouseButton, MouseDownEvent,
    MouseMoveEvent, MouseUpEvent, ParentElement as _, Pixels, Point, Render, ScrollEvent,
    ShapedLine, SharedString, Styled as _, Task, TextAlign, WeakEntity, Window, canvas, div, fill,
    point, prelude::FluentBuilder as _, px, quad, size,
};
use gpui_component::button::Button;
use gpui_component::button::ButtonVariants as _;
use gpui_component::menu::{ContextMenuExt as _, PopupMenuItem};
use gpui_component::notification::Notification;
use gpui_component::scroll::Scrollbar;
use gpui_component::{ActiveTheme as _, Icon, Sizable as _, WindowExt as _, h_flex, v_flex};
use gpui_kit_assets::IconName;

use self::past::Past;
use self::search::Search;
use self::selection::{Selection, Unit};
use self::viewport::{ROW, Scroll};
use crate::background;
use crate::models::jobs::Job;
use crate::strings as s;

/// The space left of the lines.
const MARGIN: Pixels = px(12.);
/// How far the arrow keys scroll a long line.
const SIDE_STEP: Pixels = px(60.);
/// How much of the space behind a line shows as selected when the selection
/// goes on in the next one.
const LINE_END: Pixels = px(5.);
/// How often the console scrolls while the mouse selects beyond its edge.
const SCROLL_ON: Duration = Duration::from_millis(30);
/// The bytes of a log that Copy takes. More would only make the program it
/// is pasted into hang.
const MOST_COPIED: usize = 256 << 20;

pub struct Console {
    /// Not kept alive by this: a job that is cleared away takes its log
    /// along.
    job: Option<WeakEntity<Job>>,
    past: Past,
    /// Shown by a button, if any.
    folder: Option<PathBuf>,
    scroll: Scroll,
    focus: FocusHandle,
    /// The text for the clipboard is put together.
    copying: bool,
    search: Option<Search>,
    /// A match to scroll to sideways, once its line is laid out.
    show_aside: Option<Match>,
    selection: Option<Selection>,
    /// The mouse button is down, and the selection goes to where it is.
    dragging: Option<Drag>,
    /// The lines that show, to find the letter at a place.
    shown: Vec<Row>,
}

/// The running or last game of a console.
struct Live {
    id: JobId,
    running: bool,
    began: SystemTime,
    has_lines: bool,
}

struct Drag {
    mouse: Point<Pixels>,
    /// Scrolls while the mouse is beyond the edge.
    scrolling: Option<Task<()>>,
}

/// A row, ready to be painted.
#[derive(Clone)]
struct Row {
    row: u64,
    line: ShapedLine,
    at: Point<Pixels>,
    /// Where the words are that are looked for, and whether it is the match
    /// that was gone to.
    marks: Vec<(Range<Pixels>, bool)>,
    selected: Option<Range<Pixels>>,
}

impl Console {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        Self {
            job: None,
            past: Past::new(window, cx),
            folder: None,
            scroll: Scroll::default(),
            focus: cx.focus_handle(),
            copying: false,
            search: None,
            show_aside: None,
            selection: None,
            dragging: None,
            shown: Vec::new(),
        }
    }

    /// Show the output of `job`, from its newest line on if it is another
    /// job than before, and offer the logs that earlier ones left in
    /// `game_dir`.
    pub fn show(
        &mut self,
        job: Option<&Entity<Job>>,
        game_dir: &Path,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let job = job.map(Entity::downgrade);
        if self.job != job {
            self.job = job;
            self.close_past(cx);
            self.start_over(cx);
        }
        let live = self.live(cx);
        self.offer_past(game_dir, live.as_ref(), window, cx);
    }

    /// Have a button that opens `folder`.
    pub fn with_folder(&mut self, folder: PathBuf) {
        self.folder = Some(folder);
    }

    /// Whether there is no log to show, nor one to choose.
    pub fn is_empty(&self, cx: &App) -> bool {
        self.log(cx).is_none() && !self.has_past()
    }

    fn live(&self, cx: &App) -> Option<Live> {
        let job = self.job.as_ref()?.upgrade()?;
        let job = job.read(cx);
        Some(Live {
            id: job.id,
            running: job.is_running(),
            began: job.began,
            has_lines: job.log.lines() > 0,
        })
    }

    fn log<'a>(&'a self, cx: &'a App) -> Option<&'a LogBuffer> {
        if let Some(log) = self.past.log() {
            return Some(log);
        }
        let job = self.job.as_ref()?.upgrade()?;
        Some(&job.read(cx).log)
    }

    fn rows(&self, cx: &App) -> u64 {
        self.log(cx).map_or(0, LogBuffer::rows)
    }

    fn lay_out(
        &mut self,
        bounds: Bounds<Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Vec<Row> {
        let Some(log) = self.log(cx) else {
            return Vec::new();
        };
        let mut view = self.scroll.0.borrow_mut();
        view.settle(bounds, 0..self.rows(cx));
        let (visible, above) = view.visible();
        let theme = cx.theme();
        let style = window.text_style();
        let size = style.font_size.to_pixels(window.rem_size());
        let search = self.search.as_ref();
        let current = search.and_then(Search::current);
        let matches = search
            .and_then(Search::query)
            .map(|query| log.matches(query, visible.clone()))
            .unwrap_or_default();
        let mut shown = Vec::new();
        for (i, row) in log.get(visible.clone()).iter().enumerate() {
            let (text, color) = match row {
                Some(row) => {
                    let color = match row.stream() {
                        LogStream::Stdout => theme.foreground,
                        LogStream::Stderr => theme.warning,
                        LogStream::Launcher => theme.primary,
                    };
                    (SharedString::new(row.text()), color)
                }
                None => (SharedString::from(s::LINE_LOST), theme.muted_foreground),
            };
            let mut run = style.to_run(text.len());
            run.color = color;
            let line = window.text_system().shape_line(text, size, &[run], None);
            view.show_row(line.width() + MARGIN * 2.);
            let at = bounds.origin + point(MARGIN, ROW * i as f32 - above);
            let in_row = matches.iter().filter(|m| m.row == visible.start + i as u64);
            let marks: Vec<_> = in_row
                .map(|m| {
                    let part = line.x_for_index(m.bytes.start)..line.x_for_index(m.bytes.end);
                    if self.show_aside == Some(m.part_of) {
                        self.show_aside = None;
                        view.show_aside(part.start + MARGIN..part.end + MARGIN, MARGIN);
                    }
                    (part, current == Some(m.part_of))
                })
                .collect();
            shown.push(Row {
                row: visible.start + i as u64,
                line,
                at,
                marks,
                selected: None,
            });
        }
        view.scroll_aside(px(0.));
        for row in &mut shown {
            row.at.x -= view.aside();
        }
        drop(view);
        self.shown = shown;
        // The lines under the mouse are others when it scrolled.
        if let Some(mouse) = self.dragging.as_ref().map(|d| d.mouse) {
            self.select_to(mouse);
        }
        if let Some(selection) = &self.selection {
            for row in &mut self.shown {
                row.selected = selection.in_row(row.row).map(|(part, goes_on)| {
                    let end = row.line.x_for_index(part.end.min(row.line.len()));
                    let more = if goes_on { LINE_END } else { px(0.) };
                    row.line.x_for_index(part.start)..end + more
                });
            }
        }
        self.shown.clone()
    }

    /// The place in the log at `place` on the screen, or the closest one
    /// that shows: between two letters, or for a larger unit, the letter
    /// there. Comes with the text of its row.
    fn spot_at(&self, place: Point<Pixels>, unit: Unit) -> Option<(Spot, SharedString)> {
        let below = self.shown.iter().position(|r| place.y < r.at.y + ROW);
        let Row { row, line, at, .. } = match below {
            Some(i) => &self.shown[i],
            None => self.shown.last()?,
        };
        let x = place.x - at.x;
        let byte = match unit {
            Unit::Letter => line.closest_index_for_x(x),
            _ => line.index_for_x(x.max(px(0.))).unwrap_or(line.len()),
        };
        Some((Spot { row: *row, byte }, line.text.clone()))
    }

    fn select_to(&mut self, mouse: Point<Pixels>) {
        let Some(unit) = self.selection.as_ref().map(Selection::unit) else {
            return;
        };
        if let (Some((spot, text)), Some(selection)) =
            (self.spot_at(mouse, unit), &mut self.selection)
        {
            selection.extend(spot, &text);
        }
    }

    /// Whether some text is selected.
    fn has_selection(&self) -> bool {
        self.selection.as_ref().is_some_and(|s| !s.is_empty())
    }

    fn on_mouse_down(&mut self, e: &MouseDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        window.focus(&self.focus, cx);
        let unit = Unit::of_click(e.click_count);
        let Some((spot, text)) = self.spot_at(e.position, unit) else {
            return;
        };
        match &mut self.selection {
            Some(selection) if e.modifiers.shift => selection.extend(spot, &text),
            _ => self.selection = Some(Selection::new(spot, &text, unit)),
        }
        self.dragging = Some(Drag {
            mouse: e.position,
            scrolling: None,
        });
        self.keep_in_place();
        cx.notify();
    }

    /// New lines do not carry away what is being selected.
    fn keep_in_place(&self) {
        if self.has_selection() {
            self.scroll.0.borrow_mut().stay();
        }
    }

    fn on_drag(&mut self, mouse: Point<Pixels>, cx: &mut Context<Self>) {
        self.select_to(mouse);
        self.keep_in_place();
        let outside = !self.scroll.0.borrow().bounds.contains(&mouse);
        let Some(drag) = &mut self.dragging else {
            return;
        };
        drag.mouse = mouse;
        if !outside {
            drag.scrolling = None;
        } else if drag.scrolling.is_none() {
            drag.scrolling = Some(cx.spawn(async move |this, cx| {
                while this.update(cx, Self::scroll_to_mouse).is_ok() {
                    cx.background_executor().timer(SCROLL_ON).await;
                }
            }));
        }
        cx.notify();
    }

    /// The further the mouse is beyond the edge, the faster.
    fn scroll_to_mouse(&mut self, cx: &mut Context<Self>) {
        let Some(mouse) = self.dragging.as_ref().map(|d| d.mouse) else {
            return;
        };
        let mut view = self.scroll.0.borrow_mut();
        let bounds = view.bounds;
        let beyond =
            |at: Pixels, from: Pixels, to: Pixels| (at - to).max(px(0.)) + (at - from).min(px(0.));
        let aside = beyond(mouse.x, bounds.left(), bounds.right());
        let down = f64::from(beyond(mouse.y, bounds.top(), bounds.bottom()) / ROW);
        let moved = view.scroll_aside(aside / 2.) | view.scroll_by(down);
        drop(view);
        if moved {
            cx.notify();
        }
    }

    fn select_all(&mut self, cx: &mut Context<Self>) {
        self.selection = match self.rows(cx) {
            0 => None,
            rows => Some(Selection::all(rows)),
        };
        cx.notify();
    }

    fn on_wheel(&mut self, event: &ScrollEvent, _: &mut Window, cx: &mut Context<Self>) {
        let mut delta = event.delta.pixel_delta(ROW);
        if event.modifiers.shift && delta.x == px(0.) {
            delta = point(delta.y, px(0.));
        }
        let mut view = self.scroll.0.borrow_mut();
        // One way at a time, as nobody moves two fingers quite straight.
        let moved = if delta.x.abs() > delta.y.abs() {
            view.scroll_aside(-delta.x)
        } else {
            view.scroll_by(-f64::from(delta.y / ROW))
        };
        drop(view);
        // At its end the console leaves the wheel to the page around it.
        if moved {
            cx.stop_propagation();
            cx.notify();
        }
    }

    fn on_key(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let keys = event.keystroke.modifiers;
        if keys.secondary(cx) && keys.number_of_modifiers() == 1 {
            match event.keystroke.key.as_str() {
                "a" => self.select_all(cx),
                "c" if self.has_selection() => self.copy(window, cx),
                _ => return,
            }
            cx.stop_propagation();
            return;
        }
        if keys.modified() {
            return;
        }
        let mut view = self.scroll.0.borrow_mut();
        let page = view.page();
        match event.keystroke.key.as_str() {
            "up" => drop(view.scroll_by(-1.)),
            "down" => drop(view.scroll_by(1.)),
            "left" => drop(view.scroll_aside(-SIDE_STEP)),
            "right" => drop(view.scroll_aside(SIDE_STEP)),
            "pageup" => drop(view.scroll_by(-page)),
            "pagedown" => drop(view.scroll_by(page)),
            "home" => view.go_to_first(),
            "end" => view.go_to_newest(),
            _ => return,
        }
        cx.stop_propagation();
        cx.notify();
    }

    /// Put what is selected on the clipboard, or else the whole log. Of a
    /// huge one, it is the newest part.
    fn copy(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(log) = self.log(cx).cloned() else {
            return;
        };
        self.copying = true;
        let selected = self.selection.as_ref().filter(|s| !s.is_empty());
        let part = selected.map(Selection::range);
        let text = background::run(move || match part {
            Some(part) => log.text_between(part.start, part.end, MOST_COPIED),
            None => log.text(MOST_COPIED),
        });
        cx.spawn_in(window, async move |this, cx| {
            let text = text.await;
            this.update_in(cx, |this, window, cx| {
                this.copying = false;
                cx.notify();
                let note = match text {
                    Ok((text, complete)) => {
                        cx.write_to_clipboard(ClipboardItem::new_string(text));
                        if complete {
                            return;
                        }
                        Notification::warning(s::log_copied_in_part(MOST_COPIED >> 20))
                    }
                    Err(why) => Notification::error(why),
                };
                window.push_notification(note, cx);
            })
            .ok();
        })
        .detach();
        cx.notify();
    }

    fn render_bar(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let past = self.render_past(cx);
        let theme = cx.theme();
        let (mut about, mut trouble) = (String::new(), false);
        if let Some(log) = self.log(cx) {
            about = s::log_lines(log.lines());
            let why = log.trouble().map(|why| s::log_not_written(&why));
            let lost = (log.lost() > 0).then(|| s::lines_lost(log.lost()));
            for problem in [why, lost].into_iter().flatten() {
                about.push_str(" · ");
                about.push_str(&problem);
                trouble = true;
            }
        }
        h_flex()
            .px_3()
            .py_1()
            .gap_2()
            .border_b_1()
            .border_color(theme.border)
            .text_xs()
            .text_color(theme.muted_foreground)
            .children(past)
            .child(
                div()
                    .flex_1()
                    .min_w(px(80.))
                    .when(trouble, |d| d.text_color(theme.warning))
                    .child(about),
            )
            .when_some(self.folder.clone(), |d, folder| {
                d.child(
                    Button::new("console-folder")
                        .xsmall()
                        .ghost()
                        .icon(Icon::new(IconName::FolderOpen))
                        .tooltip(s::OPEN_GAME_FOLDER)
                        .on_click(move |_, _, cx| cx.open_with_system(&folder)),
                )
            })
            .child(
                Button::new("console-search")
                    .xsmall()
                    .ghost()
                    .icon(Icon::new(IconName::Search))
                    .label(s::SEARCH)
                    .on_click(cx.listener(|this, _, window, cx| this.open_search(window, cx))),
            )
            .child(
                Button::new("console-copy")
                    .xsmall()
                    .ghost()
                    .icon(Icon::new(IconName::Copy))
                    .label(if self.has_selection() {
                        s::COPY_SELECTION
                    } else {
                        s::COPY_ALL
                    })
                    .loading(self.copying)
                    .on_click(cx.listener(|this, _, window, cx| this.copy(window, cx))),
            )
    }
}

impl Render for Console {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let (this, scroll) = (cx.entity(), self.scroll.clone());
        let behind = {
            let mut view = scroll.0.borrow_mut();
            let bounds = view.bounds;
            view.settle(bounds, 0..self.rows(cx));
            // No lines come after those of an earlier game.
            let finished = self.past.is_finished();
            view.behind().map(|new| match finished {
                true => s::LOG_END.to_owned(),
                false => s::newest_lines(new),
            })
        };
        let (menu, console) = (cx.weak_entity(), this.clone());
        let rows = canvas(
            move |bounds, window, cx| this.update(cx, |this, cx| this.lay_out(bounds, window, cx)),
            move |bounds, rows, window, cx| {
                follow_mouse(&console, window, cx);
                window.with_content_mask(Some(ContentMask { bounds }), |window| {
                    let (color, selection) = (cx.theme().warning, cx.theme().selection);
                    for row in rows {
                        let Row {
                            line, at, marks, ..
                        } = row;
                        if let Some(part) = row.selected {
                            let size = size(part.end - part.start, ROW);
                            let place = Bounds::new(at + point(part.start, px(0.)), size);
                            window.paint_quad(fill(place, selection));
                        }
                        for (part, current) in marks {
                            let size = size(part.end - part.start, ROW);
                            let place = Bounds::new(at + point(part.start, px(0.)), size);
                            let (border, inside) = if current { (1., 0.35) } else { (0., 0.2) };
                            window.paint_quad(quad(
                                place,
                                px(2.),
                                color.opacity(inside),
                                px(border),
                                color,
                                BorderStyle::Solid,
                            ));
                        }
                        // A glyph that cannot be drawn leaves a gap.
                        line.paint(at, ROW, TextAlign::Left, None, window, cx).ok();
                    }
                })
            },
        );
        v_flex()
            .size_full()
            .child(self.render_bar(cx))
            .children(self.render_search(cx))
            .child(
                div()
                    .id("console")
                    .relative()
                    .flex_1()
                    .min_h_0()
                    .py_1()
                    .track_focus(&self.focus)
                    .cursor_text()
                    .on_mouse_down(MouseButton::Left, cx.listener(Self::on_mouse_down))
                    .on_scroll(cx.listener(Self::on_wheel))
                    .on_key_down(cx.listener(Self::on_key))
                    .child(
                        div()
                            .size_full()
                            .font_family(cx.theme().mono_font_family.clone())
                            .text_xs()
                            .child(rows.size_full()),
                    )
                    .child(div().absolute().inset_0().child(Scrollbar::new(&scroll)))
                    .when_some(behind, |d, way_back| {
                        d.child(
                            div().absolute().bottom_5().right_5().occlude().child(
                                Button::new("console-newest")
                                    .small()
                                    .primary()
                                    .icon(Icon::new(IconName::ArrowDown))
                                    .label(way_back)
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.scroll.0.borrow_mut().go_to_newest();
                                        cx.notify();
                                    })),
                            ),
                        )
                    })
                    .context_menu(move |popup, _, cx| {
                        let Some(console) = menu.upgrade() else {
                            return popup;
                        };
                        let nothing = !console.read(cx).has_selection();
                        let (copy, all) = (console.clone(), console);
                        popup
                            .item(
                                PopupMenuItem::new(s::COPY)
                                    .icon(Icon::new(IconName::Copy))
                                    .disabled(nothing)
                                    .on_click(move |_, window, cx| {
                                        copy.update(cx, |c, cx| c.copy(window, cx))
                                    }),
                            )
                            .item(
                                PopupMenuItem::new(s::SELECT_ALL).on_click(move |_, _, cx| {
                                    all.update(cx, |c, cx| c.select_all(cx))
                                }),
                            )
                    }),
            )
    }
}

/// While the button is down, the selection follows the mouse wherever it
/// goes, also out of the console.
fn follow_mouse(console: &Entity<Console>, window: &mut Window, cx: &App) {
    if console.read(cx).dragging.is_none() {
        return;
    }
    let on_move = console.downgrade();
    window.on_mouse_event(move |e: &MouseMoveEvent, phase, _, cx| {
        if phase.capture() {
            let update = |c: &mut Console, cx: &mut Context<Console>| match e.dragging() {
                true => c.on_drag(e.position, cx),
                // The button went up where the window did not hear of it.
                false => c.dragging = None,
            };
            on_move.update(cx, update).ok();
        }
    });
    let on_up = console.downgrade();
    window.on_mouse_event(move |e: &MouseUpEvent, phase, _, cx| {
        if phase.capture() && e.button == MouseButton::Left {
            on_up
                .update(cx, |c, cx| {
                    c.dragging = None;
                    cx.notify();
                })
                .ok();
        }
    });
}

#[cfg(test)]
pub(super) mod tests {
    use gpui::{TestAppContext, VisualTestContext};

    use super::*;
    use crate::models::jobs::{JobKind, JobSpec, JobState, Reporter};
    use crate::state::AppState;
    use crate::state::testing::{press, wait_for, window_with};

    /// The first line that shows.
    pub fn first_shown(console: &Entity<Console>, cx: &mut VisualTestContext) -> String {
        cx.update(|window, cx| {
            window.refresh();
            window.draw(cx).clear(cx);
        });
        console.read_with(cx, |c, cx| {
            let row = c.scroll.0.borrow().visible().0.start;
            let row = &c.log(cx).unwrap().get(row..row + 1)[0];
            row.as_ref().unwrap().text().to_owned()
        })
    }

    /// A job that does nothing.
    pub fn start_job(cx: &mut VisualTestContext) -> Entity<Job> {
        cx.update(|_, cx| {
            AppState::jobs(cx).update(cx, |jobs, cx| {
                let spec = JobSpec {
                    kind: JobKind::Play,
                    title: "test".into(),
                    profile: None,
                    stop: None,
                };
                let work = |_: &Reporter<()>| ();
                jobs.start(spec, work, |_, _| {}, |_, _, _| JobState::Succeeded, cx)
            })
        })
    }

    /// A console with the output of a job that logs nothing itself.
    fn with_job(cx: &mut TestAppContext) -> (tempfile::TempDir, Entity<Console>, LogBuffer) {
        let (dir, console, mut cx) = window_with(&[], cx, Console::new);
        let job = start_job(&mut cx);
        let folder = dir.path().join("game");
        cx.update(|window, cx| {
            console.update(cx, |c, cx| c.show(Some(&job), &folder, window, cx));
        });
        let log = job.read_with(&cx, |j, _| j.log.clone());
        (dir, console, log)
    }

    fn add(log: &LogBuffer, lines: Range<u32>) {
        for i in lines {
            log.push(LogStream::Stdout, format!("line {i}"));
        }
    }

    #[gpui::test]
    fn new_lines_do_not_move_what_is_read(cx: &mut TestAppContext) {
        let (_dir, console, log) = with_job(cx);
        let mut cx = VisualTestContext::from_window(cx.windows()[0], cx);
        let cx = &mut cx;
        let wheel = |rows: f32, cx: &mut VisualTestContext| {
            cx.simulate_event(ScrollEvent {
                position: point(px(300.), px(300.)),
                delta: gpui::ScrollDelta::Lines(point(0., rows)),
                ..Default::default()
            })
        };

        add(&log, 0..500);
        let newest = first_shown(&console, cx);
        assert_ne!(newest, "line 0");
        add(&log, 500..1000);
        assert_ne!(first_shown(&console, cx), newest);

        wheel(100., cx);
        let read = first_shown(&console, cx);
        add(&log, 1000..2000);
        assert_eq!(first_shown(&console, cx), read);
        let behind = console.read_with(cx, |c, _| c.scroll.0.borrow().behind());
        assert_eq!(behind, Some(1000));

        // Copying takes all of it, not only what shows.
        cx.update(|window, cx| console.update(cx, |c, cx| c.copy(window, cx)));
        let done = console.clone();
        wait_for(cx, move |cx| !done.read(cx).copying);
        let copied = cx.read_from_clipboard().unwrap().text().unwrap();
        assert_eq!(copied.lines().count(), 2000);

        // Down again, it goes on with the newest lines.
        wheel(-5000., cx);
        let newest = first_shown(&console, cx);
        add(&log, 2000..2001);
        assert_ne!(first_shown(&console, cx), newest);
    }

    /// The keys that copy, and those that take all of it before.
    const COPY: &str = if cfg!(target_os = "macos") {
        "cmd-c"
    } else {
        "ctrl-c"
    };
    const COPY_ALL: &str = if cfg!(target_os = "macos") {
        "cmd-a cmd-c"
    } else {
        "ctrl-a ctrl-c"
    };

    #[gpui::test]
    fn selects_with_the_mouse(cx: &mut TestAppContext) {
        let (_dir, console, log) = with_job(cx);
        let mut cx = VisualTestContext::from_window(cx.windows()[0], cx);
        let cx = &mut cx;
        add(&log, 0..500);
        first_shown(&console, cx);
        // In the middle of the row `row` on the screen, `x` from its start.
        let at = |row: usize, x: f32, cx: &mut VisualTestContext| {
            console.read_with(cx, |c, _| c.shown[row].at + point(px(x), ROW / 2.))
        };
        let copied = |keys: &'static str, cx: &mut VisualTestContext| {
            press(keys, cx);
            let done = console.clone();
            wait_for(cx, move |cx| !done.read(cx).copying);
            cx.read_from_clipboard().unwrap().text().unwrap()
        };
        let click =
            |count: usize, place: Point<Pixels>, shift: bool, cx: &mut VisualTestContext| {
                let modifiers = gpui::Modifiers {
                    shift,
                    ..Default::default()
                };
                cx.simulate_event(MouseDownEvent {
                    button: MouseButton::Left,
                    position: place,
                    modifiers,
                    click_count: count,
                    first_mouse: false,
                });
                first_shown(&console, cx);
            };
        let release = |place: Point<Pixels>, cx: &mut VisualTestContext| {
            cx.simulate_mouse_up(place, MouseButton::Left, Default::default());
            first_shown(&console, cx);
        };
        let left = MouseButton::Left;
        let (first, end) = (at(0, 0., cx), at(2, 500., cx));
        let line = first_shown(&console, cx);
        let number: u32 = line[5..].parse().unwrap();

        // From the start of a line to the end of the next but one, with new
        // lines coming meanwhile.
        click(1, first, false, cx);
        cx.simulate_mouse_move(end, Some(left), Default::default());
        add(&log, 500..700);
        first_shown(&console, cx);
        cx.simulate_mouse_move(end, Some(left), Default::default());
        release(end, cx);
        let three = format!("{line}\nline {}\nline {}", number + 1, number + 2);
        assert_eq!(copied(COPY, cx), three);
        assert_eq!(first_shown(&console, cx), line);

        // A word, a line, and more with Shift.
        click(2, first, false, cx);
        release(first, cx);
        assert_eq!(copied(COPY, cx), "line");
        click(3, first, false, cx);
        release(first, cx);
        assert_eq!(copied(COPY, cx), line);
        click(1, first, false, cx);
        release(first, cx);
        assert!(!console.read_with(cx, |c, _| c.has_selection()));
        click(1, end, true, cx);
        release(end, cx);
        assert_eq!(copied(COPY, cx), three);

        // Beyond the upper edge it scrolls there, as long as the button is
        // down.
        click(1, end, false, cx);
        let above = point(first.x, px(-2000.));
        cx.simulate_mouse_move(above, Some(left), Default::default());
        for _ in 0..20 {
            cx.executor().advance_clock(SCROLL_ON);
            cx.run_until_parked();
            first_shown(&console, cx);
        }
        assert_eq!(first_shown(&console, cx), "line 0");
        release(above, cx);
        let text = copied(COPY, cx);
        assert!(text.starts_with("line 0\nline 1\n") && text.ends_with(&three));
        assert!(console.read_with(cx, |c, _| c.dragging.is_none()));

        assert_eq!(copied(COPY_ALL, cx).lines().count(), 700);
    }

    #[gpui::test]
    fn goes_from_match_to_match(cx: &mut TestAppContext) {
        let (_dir, console, log) = with_job(cx);
        let mut cx = VisualTestContext::from_window(cx.windows()[0], cx);
        let cx = &mut cx;
        // The match is far to the right.
        let long = format!("{} NEEDLE", "x".repeat(500));
        for part in [0..1000, 1000..2000, 2000..3000] {
            add(&log, part);
            log.push(LogStream::Stderr, &long);
        }
        first_shown(&console, cx);
        cx.update(|window, cx| console.update(cx, |c, cx| c.open_search(window, cx)));
        let status = |cx: &mut VisualTestContext| {
            first_shown(&console, cx);
            console.read_with(cx, |c, _| {
                let view = c.scroll.0.borrow();
                let at = c.search.as_ref().unwrap().current();
                let row = at.and_then(|at| log.row_of(at));
                let shows = row.is_some_and(|row| view.visible().0.contains(&row));
                (c.search.as_ref().unwrap().status(), shows)
            })
        };
        let counted = |text: &'static str, cx: &mut VisualTestContext| {
            let console = console.clone();
            wait_for(cx, move |cx| {
                let search = console.read(cx).search.as_ref().unwrap();
                search.status() == text
            });
        };
        press("n e e d l e", cx);
        // The one after the lines that showed, which are at the end.
        counted("3 of 3", cx);
        assert!(status(cx).1);
        let aside = console.read_with(cx, |c, _| c.scroll.0.borrow().aside());
        assert!(aside > px(1000.), "{aside:?}");
        for (keys, place) in [
            ("enter", "1 of 3"),
            ("enter", "2 of 3"),
            ("shift-enter", "1 of 3"),
            ("shift-enter", "3 of 3"),
        ] {
            press(keys, cx);
            assert_eq!(status(cx), (place.to_owned(), true));
        }

        // New lines are searched too, and do not move the match.
        let before = first_shown(&console, cx);
        add(&log, 3000..4000);
        log.push(LogStream::Stdout, "Needle");
        cx.executor()
            .advance_clock(std::time::Duration::from_secs(1));
        counted("3 of 4", cx);
        assert_eq!(first_shown(&console, cx), before);

        press("x", cx);
        counted(s::NO_MATCHES, cx);
        press("escape", cx);
        assert!(console.read_with(cx, |c, _| c.search.is_none()));
        assert_eq!(first_shown(&console, cx), before);
    }
}
