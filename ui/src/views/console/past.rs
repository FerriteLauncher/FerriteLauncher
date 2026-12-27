//! The logs of earlier games, and their crash reports, in a console.
//!
//! A list in the bar of the console has them, the newest first. The one that
//! is chosen shows in place of the running or last game, until another game
//! starts.

use std::path::{Path, PathBuf};

use ferrite_app::log::files::{self, LogFile, LogKind};
use ferrite_app::{JobId, LogBuffer, LogStream};
use ferrite_net::download::CancelToken;
use gpui::{
    AnyElement, App, AppContext as _, Context, Entity, IntoElement, MouseButton,
    ParentElement as _, SharedString, Styled as _, Task, Window, div, prelude::*, px,
};
use gpui_component::searchable_list::{SearchableListItem, SearchableVec};
use gpui_component::select::{Select, SelectEvent, SelectState};
use gpui_component::{ActiveTheme as _, Icon, Sizable as _, h_flex};
use gpui_kit_assets::IconName;

use super::viewport::Scroll;
use super::{Console, Live};
use crate::background;
use crate::state::AppState;
use crate::strings as s;

pub(super) struct Past {
    /// Whose logs are listed, once it is known.
    game_dir: Option<PathBuf>,
    files: Vec<LogFile>,
    /// The list has been read once.
    listed: bool,
    listing: Option<Task<()>>,
    /// The game that the list was read for, and whether it ran.
    seen: Option<(JobId, bool)>,
    /// The list may be out of date.
    stale: bool,
    open: Option<Open>,
    choices: Entity<SelectState<SearchableVec<Choice>>>,
    /// The rows of the list.
    offered: Vec<Choice>,
}

/// The log that shows.
struct Open {
    file: LogFile,
    log: LogBuffer,
    stop: CancelToken,
    _redraw: Task<()>,
}

impl Drop for Open {
    fn drop(&mut self) {
        self.stop.cancel();
    }
}

/// A row of the list.
#[derive(Clone, PartialEq)]
struct Choice {
    /// `None` for the running or last game.
    path: Option<PathBuf>,
    kind: Option<LogKind>,
    title: SharedString,
    note: SharedString,
}

impl Choice {
    fn live() -> Self {
        Self {
            path: None,
            kind: None,
            title: s::LATEST_LOG.into(),
            note: SharedString::default(),
        }
    }

    fn of(file: &LogFile) -> Self {
        let name = file.name();
        let note = match file.kind {
            LogKind::Game => "",
            LogKind::Other => &name,
            LogKind::CrashReport => s::CRASH_REPORT,
            LogKind::JavaCrash => s::JAVA_CRASH,
        };
        Self {
            path: Some(file.path.clone()),
            kind: Some(file.kind),
            note: note.to_owned().into(),
            title: file.time.clone().unwrap_or(name).into(),
        }
    }

    fn icon(&self, cx: &App) -> Icon {
        let (icon, color) = match self.kind {
            None => (IconName::Play, cx.theme().primary),
            Some(LogKind::CrashReport | LogKind::JavaCrash) => {
                (IconName::TriangleAlert, cx.theme().danger)
            }
            Some(_) => (IconName::Terminal, cx.theme().muted_foreground),
        };
        Icon::new(icon).xsmall().text_color(color)
    }
}

impl SearchableListItem for Choice {
    type Value = Option<PathBuf>;

    fn title(&self) -> SharedString {
        self.title.clone()
    }

    fn display_title(&self) -> Option<AnyElement> {
        // The colors need the theme.
        let choice = self.clone();
        Some(Row(choice).into_any_element())
    }

    fn render(&self, _: &mut Window, _: &mut App) -> impl IntoElement {
        Row(self.clone())
    }

    fn value(&self) -> &Self::Value {
        &self.path
    }

    fn matches(&self, query: &str) -> bool {
        let has = |text: &str| text.to_lowercase().contains(&query.to_lowercase());
        has(&self.title) || has(&self.note)
    }
}

#[derive(IntoElement)]
struct Row(Choice);

impl RenderOnce for Row {
    fn render(self, _: &mut Window, cx: &mut App) -> impl IntoElement {
        let note = cx.theme().muted_foreground;
        h_flex()
            .w_full()
            .gap_1p5()
            .child(self.0.icon(cx))
            .child(self.0.title)
            .child(div().truncate().text_color(note).child(self.0.note))
    }
}

impl Past {
    pub fn new(window: &mut Window, cx: &mut Context<Console>) -> Self {
        let none = SearchableVec::new(Vec::new());
        let choices = cx.new(|cx| SelectState::new(none, None, window, cx).searchable(true));
        let on_choice = |this: &mut Console,
                         _: &Entity<_>,
                         e: &SelectEvent<SearchableVec<Choice>>,
                         window: &mut Window,
                         cx: &mut Context<Console>| {
            let SelectEvent::Confirm(Some(path)) = e else {
                return;
            };
            match path {
                Some(path) => this.open_past(path, cx),
                None => this.close_past(cx),
            }
            window.focus(&this.focus, cx);
        };
        cx.subscribe_in(&choices, window, on_choice).detach();
        Self {
            game_dir: None,
            files: Vec::new(),
            listed: false,
            listing: None,
            seen: None,
            stale: true,
            open: None,
            choices,
            offered: Vec::new(),
        }
    }

    pub fn log(&self) -> Option<&LogBuffer> {
        self.open.as_ref().map(|o| &o.log)
    }

    /// Whether what shows is finished: no lines are added to it any more.
    pub fn is_finished(&self) -> bool {
        self.open.as_ref().is_some_and(|o| !o.file.is_latest())
    }
}

impl Console {
    /// Whether a log of an earlier game shows.
    pub fn shows_past(&self) -> bool {
        self.past.open.is_some()
    }

    pub(super) fn has_past(&self) -> bool {
        !self.past.files.is_empty()
    }

    /// Offer the logs in `game_dir`. Reads them again when the game started
    /// or ended.
    pub(super) fn offer_past(
        &mut self,
        game_dir: &Path,
        live: Option<&Live>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.past.game_dir.as_deref() != Some(game_dir) {
            self.past.game_dir = Some(game_dir.to_owned());
            self.past.files = Vec::new();
            self.past.listed = false;
            self.past.stale = true;
            self.close_past(cx);
        }
        let seen = live.map(|l| (l.id, l.running));
        if self.past.seen != seen {
            self.past.seen = seen;
            self.past.stale = true;
        }
        if std::mem::take(&mut self.past.stale) {
            self.list_past(window, cx);
        }
    }

    /// Read the list anew when the console shows next.
    pub fn list_again(&mut self) {
        self.past.stale = true;
    }

    pub(super) fn list_past(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(game_dir) = self.past.game_dir.clone() else {
            return;
        };
        let files = background::run(move || files::log_files(&game_dir));
        self.past.listing = Some(cx.spawn_in(window, async move |this, cx| {
            let files = files.await.unwrap_or_default();
            this.update_in(cx, |this, window, cx| {
                let first = !std::mem::replace(&mut this.past.listed, true);
                this.past.files = files;
                // Without a game since Ferrite started, the log of the last
                // one before.
                if first && this.live(cx).is_none() && this.past.open.is_none() {
                    let game = this.past.files.iter().find(|f| f.kind == LogKind::Game);
                    if let Some(path) = game.map(|f| f.path.clone()) {
                        this.open_past(&path, cx);
                    }
                }
                this.follow_latest(cx);
                this.fill_choices(window, cx);
                cx.notify();
            })
            .ok();
        }));
    }

    /// Another game, that Ferrite did not start, may have replaced the
    /// latest.log that shows.
    fn follow_latest(&mut self, cx: &mut Context<Self>) {
        let open = self.past.open.as_ref().map(|o| &o.file);
        let Some(open) = open.filter(|f| f.is_latest()) else {
            return;
        };
        let now = self.past.files.iter().find(|f| f.path == open.path);
        if now.is_some_and(|f| f.time != open.time) {
            let path = open.path.clone();
            self.past.open = None;
            self.open_past(&path, cx);
        }
    }

    fn fill_choices(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let live = self.live(cx);
        let open = self.past.open.as_ref().map(|o| o.file.path.clone());
        // What the game of the console writes to its latest.log shows already.
        let shown = |f: &&LogFile| {
            let same = |l: &Live| l.has_lines && f.written >= l.began;
            let twice = f.is_latest() && live.as_ref().is_some_and(same);
            !twice || open.as_ref() == Some(&f.path)
        };
        let files = self.past.files.iter().filter(shown).map(Choice::of);
        let choices: Vec<_> = live.iter().map(|_| Choice::live()).chain(files).collect();
        let new = choices != self.past.offered;
        self.past.offered = choices.clone();
        self.past.choices.update(cx, |state, cx| {
            if new {
                state.set_items(SearchableVec::new(choices), window, cx);
            }
            if new || state.selected_value() != Some(&open) {
                state.set_selected_value(&open, window, cx);
            }
        });
    }

    fn open_past(&mut self, path: &Path, cx: &mut Context<Self>) {
        let already = |o: &Open| o.file.path == path;
        if self.past.open.as_ref().is_some_and(already) {
            return;
        }
        let Some(file) = self.past.files.iter().find(|f| f.path == path).cloned() else {
            return;
        };
        let layout = ferrite_paths::Layout::new(AppState::get(cx).root.clone());
        let log = LogBuffer::new(layout.log_overflow_dir());
        let stop = CancelToken::new();
        // One waiting signal is enough to draw everything that is there.
        let (more, lines) = async_channel::bounded(1);
        let reading = {
            let (file, log, stop) = (file.clone(), log.clone(), stop.clone());
            background::run(move || {
                let more = || {
                    more.try_send(()).ok();
                };
                let read = files::read(&file.path, file.is_latest(), &log, &stop, &more);
                if let Err(e) = read {
                    log.push(LogStream::Launcher, s::log_not_read(&e));
                    more();
                }
            })
        };
        let redraw = cx.spawn(async move |this, cx| {
            while lines.recv().await.is_ok() {
                if this.update(cx, |_, cx| cx.notify()).is_err() {
                    return;
                }
            }
            reading.await.ok();
        });
        let from_the_top = matches!(file.kind, LogKind::CrashReport | LogKind::JavaCrash);
        self.past.open = Some(Open {
            file,
            log,
            stop,
            _redraw: redraw,
        });
        self.start_over(cx);
        if from_the_top {
            self.scroll.0.borrow_mut().stay();
        }
    }

    pub(super) fn close_past(&mut self, cx: &mut Context<Self>) {
        if self.past.open.take().is_some() {
            self.start_over(cx);
        }
    }

    /// Another log shows: from its newest line on, with nothing selected.
    pub(super) fn start_over(&mut self, cx: &mut Context<Self>) {
        self.scroll = Scroll::default();
        self.show_aside = None;
        self.selection = None;
        self.dragging = None;
        self.search_from_start(cx);
        cx.notify();
    }

    pub(super) fn render_past(&self, cx: &mut Context<Self>) -> Option<impl IntoElement + use<>> {
        if self.past.files.is_empty() {
            return None;
        }
        let list = Select::new(&self.past.choices)
            .xsmall()
            .menu_width(px(300.))
            .search_placeholder(s::SEARCH);
        Some(
            div()
                .w(px(260.))
                .min_w(px(150.))
                // There may be new ones.
                .capture_any_mouse_down(cx.listener(
                    |this, e: &gpui::MouseDownEvent, window, cx| {
                        if e.button == MouseButton::Left {
                            this.list_past(window, cx)
                        }
                    },
                ))
                .child(list),
        )
    }
}

#[cfg(test)]
mod tests {
    use gpui::{TestAppContext, VisualTestContext};

    use super::super::tests::{first_shown, start_job};
    use super::*;
    use crate::models::jobs::Job;
    use crate::state::testing::{wait_for, window_with};

    #[gpui::test]
    fn opens_the_logs_of_earlier_games(cx: &mut TestAppContext) {
        let (dir, console, mut cx) = window_with(&[], cx, Console::new);
        let cx = &mut cx;
        let write = |name: &str, text: &str| {
            let path = dir.path().join("game").join(name);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, text).unwrap();
        };
        let lines = |what: &str| -> String { (0..300).map(|i| format!("{what} {i}\n")).collect() };
        write("logs/latest.log", &lines("last"));
        write("logs/2020-01-02-1.log", &lines("older"));
        write(
            "crash-reports/crash-2020-01-02_03.04.05-client.txt",
            &lines("crash"),
        );
        let folder = dir.path().join("game");
        let show = |job: Option<&Entity<Job>>, cx: &mut VisualTestContext| {
            cx.update(|window, cx| console.update(cx, |c, cx| c.show(job, &folder, window, cx)))
        };
        let shows = |line: &'static str, cx: &mut VisualTestContext| {
            let c = console.clone();
            wait_for(cx, move |cx| {
                let log = c.read(cx).log(cx);
                log.is_some_and(|log| {
                    log.rows() == 300 && log.get(0..1)[0].as_ref().unwrap().text() == line
                })
            });
        };
        let titles = |cx: &mut VisualTestContext| {
            let offered = |c: &Console, _: &App| {
                let titles = c.past.offered.iter().map(|o| o.title.to_string());
                titles.collect::<Vec<_>>()
            };
            console.read_with(cx, offered)
        };
        // Nothing ran yet: the last game, at its end.
        assert!(console.read_with(cx, |c, cx| c.is_empty(cx)));
        show(None, cx);
        shows("last 0", cx);
        assert_ne!(first_shown(&console, cx), "last 0");
        assert_eq!(titles(cx)[1..], ["2020-01-02 03:04", "2020-01-02"]);

        // A crash report from its start.
        let open = |name: &str, cx: &mut VisualTestContext| {
            let path = folder.join(name);
            console.update(cx, |c, cx| c.open_past(&path, cx));
        };
        open("crash-reports/crash-2020-01-02_03.04.05-client.txt", cx);
        shows("crash 0", cx);
        assert_eq!(first_shown(&console, cx), "crash 0");
        open("logs/2020-01-02-1.log", cx);
        shows("older 0", cx);

        // A game starts, and shows. Its own latest.log is not offered.
        let job = start_job(cx);
        std::thread::sleep(std::time::Duration::from_millis(20));
        write("logs/latest.log", "new\n");
        job.read_with(cx, |j, _| j.log.push(LogStream::Stdout, "new"));
        show(Some(&job), cx);
        assert!(!console.read_with(cx, |c, _| c.shows_past()));
        let done = job.clone();
        wait_for(cx, move |cx| !done.read(cx).is_running());
        show(Some(&job), cx);
        // The list from before has as many rows, until the new one is read.
        let c = console.clone();
        wait_for(cx, move |cx| {
            let offered = &c.read(cx).past.offered;
            offered.first().is_some_and(|o| o.path.is_none())
        });
        let expected = [s::LATEST_LOG, "2020-01-02 03:04", "2020-01-02"];
        assert_eq!(titles(cx), expected);
    }
}
