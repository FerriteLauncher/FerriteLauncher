//! The output of a game or a server: the console of the Log tab and of
//! the Server tab.
//!
//! It follows the newest line until the person scrolls up. From then on it
//! stays where they read, and a button brings them back. Long lines are not
//! wrapped, but scrolled sideways.

mod search;
mod viewport;

use std::ops::Range;
use std::path::PathBuf;

use ferrite_app::log::Match;
use ferrite_app::{LogBuffer, LogStream};
use gpui::{
    App, BorderStyle, Bounds, ClipboardItem, ContentMask, Context, Entity, FocusHandle,
    InteractiveElement as _, IntoElement, KeyDownEvent, MouseButton, ParentElement as _, Pixels,
    Point, Render, ScrollEvent, ShapedLine, SharedString, Styled as _, TextAlign, WeakEntity,
    Window, canvas, div, point, prelude::FluentBuilder as _, px, quad, size,
};
use gpui_component::button::Button;
use gpui_component::button::ButtonVariants as _;
use gpui_component::notification::Notification;
use gpui_component::scroll::Scrollbar;
use gpui_component::{ActiveTheme as _, Icon, Sizable as _, WindowExt as _, h_flex, v_flex};
use gpui_kit_assets::IconName;

use self::search::Search;
use self::viewport::{ROW, Scroll};
use crate::background;
use crate::models::jobs::Job;
use crate::strings as s;

/// The space left of the lines.
const MARGIN: Pixels = px(12.);
/// How far the arrow keys scroll a long line.
const SIDE_STEP: Pixels = px(60.);
/// The bytes of a log that Copy takes. More would only make the program it
/// is pasted into hang.
const MOST_COPIED: usize = 256 << 20;

pub struct Console {
    /// Not kept alive by this: a job that is cleared away takes its log
    /// along.
    job: Option<WeakEntity<Job>>,
    /// Shown by a button, if any.
    folder: Option<PathBuf>,
    scroll: Scroll,
    focus: FocusHandle,
    /// The text for the clipboard is put together.
    copying: bool,
    search: Option<Search>,
    /// A match to scroll to sideways, once its line is laid out.
    show_aside: Option<Match>,
}

/// A row, ready to be painted.
struct Row {
    line: ShapedLine,
    at: Point<Pixels>,
    /// Where the words are that are looked for, and whether it is the match
    /// that was gone to.
    marks: Vec<(Range<Pixels>, bool)>,
}

impl Console {
    pub fn new(cx: &mut Context<Self>) -> Self {
        Self {
            job: None,
            folder: None,
            scroll: Scroll::default(),
            focus: cx.focus_handle(),
            copying: false,
            search: None,
            show_aside: None,
        }
    }

    /// Show the output of `job`, from its newest line on if it is another
    /// job than before.
    pub fn show(&mut self, job: &Entity<Job>, folder: Option<PathBuf>, cx: &mut Context<Self>) {
        let job = Some(job.downgrade());
        if self.job != job {
            self.job = job;
            self.scroll = Scroll::default();
            self.show_aside = None;
            self.search_from_start(cx);
        }
        self.folder = folder;
    }

    fn log<'a>(&self, cx: &'a App) -> Option<&'a LogBuffer> {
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
            shown.push(Row { line, at, marks });
        }
        view.scroll_aside(px(0.));
        for row in &mut shown {
            row.at.x -= view.aside();
        }
        shown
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

    fn on_key(&mut self, event: &KeyDownEvent, _: &mut Window, cx: &mut Context<Self>) {
        if event.keystroke.modifiers.modified() {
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

    /// Put the whole log on the clipboard, or the newest part of a huge
    /// one.
    fn copy(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(log) = self.log(cx).cloned() else {
            return;
        };
        self.copying = true;
        let text = background::run(move || log.text(MOST_COPIED));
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
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .when(trouble, |d| d.text_color(theme.warning))
                    .child(about),
            )
            .when_some(self.folder.clone(), |d, folder| {
                d.child(
                    Button::new("console-folder")
                        .xsmall()
                        .ghost()
                        .icon(Icon::new(IconName::FolderOpen))
                        .label(s::OPEN_GAME_FOLDER)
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
                    .label(s::COPY)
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
            view.behind()
        };
        let rows = canvas(
            move |bounds, window, cx| this.update(cx, |this, cx| this.lay_out(bounds, window, cx)),
            |bounds, rows, window, cx| {
                window.with_content_mask(Some(ContentMask { bounds }), |window| {
                    let color = cx.theme().warning;
                    for Row { line, at, marks } in rows {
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
                    .font_family(cx.theme().mono_font_family.clone())
                    .text_xs()
                    .track_focus(&self.focus)
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|this, _, window, cx| window.focus(&this.focus, cx)),
                    )
                    .on_scroll(cx.listener(Self::on_wheel))
                    .on_key_down(cx.listener(Self::on_key))
                    .child(rows.size_full())
                    .child(div().absolute().inset_0().child(Scrollbar::new(&scroll)))
                    .when_some(behind, |d, new| {
                        d.child(
                            div()
                                .absolute()
                                .bottom_5()
                                .right_5()
                                .font_family(cx.theme().font_family.clone())
                                .child(
                                    Button::new("console-newest")
                                        .small()
                                        .primary()
                                        .icon(Icon::new(IconName::ArrowDown))
                                        .label(s::newest_lines(new))
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.scroll.0.borrow_mut().go_to_newest();
                                            cx.notify();
                                        })),
                                ),
                        )
                    }),
            )
    }
}

#[cfg(test)]
mod tests {
    use gpui::{TestAppContext, VisualTestContext};

    use super::*;
    use crate::models::jobs::{JobKind, JobSpec, JobState, Reporter};
    use crate::state::AppState;
    use crate::state::testing::{press, wait_for, window_with};

    /// The first line that shows.
    fn first_shown(console: &Entity<Console>, cx: &mut VisualTestContext) -> String {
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

    /// A console with the output of a job that logs nothing itself.
    fn with_job(cx: &mut TestAppContext) -> (tempfile::TempDir, Entity<Console>, LogBuffer) {
        let (dir, console, mut cx) = window_with(&[], cx, |_, cx| Console::new(cx));
        let job = cx.update(|_, cx| {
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
        });
        console.update(&mut cx, |c, cx| c.show(&job, None, cx));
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
