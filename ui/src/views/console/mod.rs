//! The output of a game or a server: the console of the Log tab and of
//! the Server tab.
//!
//! It follows the newest line until the person scrolls up. From then on it
//! stays where they read, and a button brings them back. Long lines are not
//! wrapped, but scrolled sideways.

mod viewport;

use std::ops::Range;
use std::path::PathBuf;

use ferrite_app::{LogLine, LogStream};
use gpui::{
    App, Bounds, ClipboardItem, ContentMask, Context, Entity, FocusHandle, InteractiveElement as _,
    IntoElement, KeyDownEvent, MouseButton, ParentElement as _, Pixels, Point, Render, ScrollEvent,
    ShapedLine, SharedString, Styled as _, TextAlign, Window, canvas, div, point,
    prelude::FluentBuilder as _, px,
};
use gpui_component::button::Button;
use gpui_component::button::ButtonVariants as _;
use gpui_component::scroll::Scrollbar;
use gpui_component::{ActiveTheme as _, Icon, Sizable as _, h_flex, v_flex};
use gpui_kit_assets::IconName;

use self::viewport::{ROW, Scroll};
use crate::models::jobs::Job;
use crate::strings as s;

/// The space left of the lines.
const MARGIN: Pixels = px(12.);
/// How far the arrow keys scroll a long line.
const SIDE_STEP: Pixels = px(60.);

pub struct Console {
    job: Option<Entity<Job>>,
    /// Shown by a button, if any.
    folder: Option<PathBuf>,
    scroll: Scroll,
    focus: FocusHandle,
}

/// A row, ready to be painted.
struct Row {
    line: ShapedLine,
    at: Point<Pixels>,
}

impl Console {
    pub fn new(cx: &mut Context<Self>) -> Self {
        Self {
            job: None,
            folder: None,
            scroll: Scroll::default(),
            focus: cx.focus_handle(),
        }
    }

    /// Show the output of `job`, from its newest line on if it is another
    /// job than before.
    pub fn show(&mut self, job: &Entity<Job>, folder: Option<PathBuf>) {
        if self.job.as_ref() != Some(job) {
            self.job = Some(job.clone());
            self.scroll = Scroll::default();
        }
        self.folder = folder;
    }

    /// The rows that are kept, counted from the first of the log.
    fn rows(&self, cx: &App) -> Range<u64> {
        let Some(job) = &self.job else {
            return 0..0;
        };
        let log = &job.read(cx).log;
        log.dropped()..log.dropped() + log.len() as u64
    }

    fn lay_out(
        &mut self,
        bounds: Bounds<Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Vec<Row> {
        let Some(job) = &self.job else {
            return Vec::new();
        };
        let log = &job.read(cx).log;
        let first = log.dropped();
        let mut view = self.scroll.0.borrow_mut();
        view.settle(bounds, self.rows(cx));
        let (visible, above) = view.visible();
        let theme = cx.theme();
        let style = window.text_style();
        let size = style.font_size.to_pixels(window.rem_size());
        let mut shown = Vec::new();
        for (i, row) in visible.enumerate() {
            let Some(LogLine { stream, text }) = log.get((row - first) as usize) else {
                continue;
            };
            let mut run = style.to_run(text.len());
            run.color = match stream {
                LogStream::Stdout => theme.foreground,
                LogStream::Stderr => theme.warning,
                LogStream::Launcher => theme.primary,
            };
            // Some of the launcher's own lines have more than one.
            let text = SharedString::from(text.replace('\n', " "));
            let line = window.text_system().shape_line(text, size, &[run], None);
            view.show_row(line.width() + MARGIN * 2.);
            let at = bounds.origin + point(MARGIN, ROW * i as f32 - above);
            shown.push(Row { line, at });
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

    fn copy(&self, cx: &mut Context<Self>) {
        if let Some(job) = &self.job {
            let text = job.read(cx).log.text();
            cx.write_to_clipboard(ClipboardItem::new_string(text));
        }
    }

    fn render_bar(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let theme = cx.theme();
        let job = self.job.as_ref().map(|job| job.read(cx));
        let dropped = job.map_or(0, |j| j.log.dropped());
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
                    .when(dropped > 0, |d| d.child(s::lines_dropped(dropped))),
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
                Button::new("console-copy")
                    .xsmall()
                    .ghost()
                    .icon(Icon::new(IconName::Copy))
                    .label(s::COPY)
                    .on_click(cx.listener(|this, _, _, cx| this.copy(cx))),
            )
    }
}

impl Render for Console {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let (this, scroll) = (cx.entity(), self.scroll.clone());
        let behind = {
            let mut view = scroll.0.borrow_mut();
            let bounds = view.bounds;
            view.settle(bounds, self.rows(cx));
            view.behind()
        };
        let rows = canvas(
            move |bounds, window, cx| this.update(cx, |this, cx| this.lay_out(bounds, window, cx)),
            |bounds, rows, window, cx| {
                window.with_content_mask(Some(ContentMask { bounds }), |window| {
                    for Row { line, at } in rows {
                        // A glyph that cannot be drawn leaves a gap.
                        line.paint(at, ROW, TextAlign::Left, None, window, cx).ok();
                    }
                })
            },
        );
        v_flex().size_full().child(self.render_bar(cx)).child(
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
                            .bottom_2()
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
    use crate::state::testing::window_with;

    /// The first line that shows.
    fn first_shown(console: &Entity<Console>, cx: &mut VisualTestContext) -> String {
        cx.update(|window, cx| {
            window.refresh();
            window.draw(cx).clear(cx);
        });
        console.read_with(cx, |c, cx| {
            let row = c.scroll.0.borrow().visible().0.start;
            let log = &c.job.as_ref().unwrap().read(cx).log;
            log.get((row - log.dropped()) as usize)
                .unwrap()
                .text
                .clone()
        })
    }

    #[gpui::test]
    fn new_lines_do_not_move_what_is_read(cx: &mut TestAppContext) {
        let (_dir, console, mut cx) = window_with(&[], cx, |_, cx| Console::new(cx));
        let cx = &mut cx;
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
        console.update(cx, |c, _| c.show(&job, None));
        let add = |lines: Range<u32>, cx: &mut VisualTestContext| {
            job.update(cx, |j, _| {
                for i in lines {
                    j.log.push(LogStream::Stdout, format!("line {i}"));
                }
            })
        };
        let wheel = |rows: f32, cx: &mut VisualTestContext| {
            cx.simulate_event(ScrollEvent {
                position: point(px(300.), px(300.)),
                delta: gpui::ScrollDelta::Lines(point(0., rows)),
                ..Default::default()
            })
        };

        add(0..500, cx);
        let newest = first_shown(&console, cx);
        assert_ne!(newest, "line 0");
        add(500..1000, cx);
        assert_ne!(first_shown(&console, cx), newest);

        wheel(100., cx);
        let read = first_shown(&console, cx);
        add(1000..2000, cx);
        assert_eq!(first_shown(&console, cx), read);
        let behind = console.read_with(cx, |c, _| c.scroll.0.borrow().behind());
        assert_eq!(behind, Some(1000));

        // Copying takes all of it, not only what shows.
        console.update(cx, |c, cx| c.copy(cx));
        let copied = cx.read_from_clipboard().unwrap().text().unwrap();
        assert_eq!(copied.lines().count(), 2000);

        // Down again, it goes on with the newest lines.
        wheel(-5000., cx);
        let newest = first_shown(&console, cx);
        add(2000..2001, cx);
        assert_ne!(first_shown(&console, cx), newest);
    }
}
