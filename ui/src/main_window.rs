//! Ferrite's one window: opening it, bringing it to the front, closing it,
//! and what goes on without it.
//!
//! The window is really closed when Ferrite stays in the system tray, and a
//! new one is opened later. What it shows comes from the models in
//! [`AppState`], which stay, so little is lost: what was typed and not
//! saved, and how far a list was scrolled.

use async_channel::Sender;
use ferrite_app::settings::WindowSize;
use ferrite_app::{AppSettings, OnClose};
use ferrite_launcher::ProfileTab;
use gpui::{
    App, AppContext as _, AsyncApp, Bounds, Entity, Global, QuitMode, Size, Task, Window,
    WindowBounds, WindowDecorations, WindowHandle, WindowOptions, px, size,
};
use gpui_component::{Icon, Root, TitleBar, WindowExt as _};
use gpui_kit_assets::IconName;

use crate::background;
use crate::models::jobs::{Job, JobState};
use crate::presence;
use crate::raise::raise;
use crate::running_copy::RunningCopy;
use crate::state::AppState;
use crate::strings as s;
use crate::tray;
use crate::views::shell::{Route, Shell};

struct Left {
    bounds: WindowBounds,
    route: Route,
    /// The profile whose page it showed, and the tab of that.
    tab: Option<(String, ProfileTab)>,
}

#[derive(Default)]
struct MainWindow {
    /// The last one that was opened. It may be closed.
    window: Option<WindowHandle<Root>>,
    opening: bool,
    /// Where it was and what it showed when it closed, for the next one.
    left: Option<Left>,
    /// The user agreed that closing it ends the work that runs.
    confirmed: bool,
    /// The icon in the system tray, while Ferrite stays there. It shows a
    /// moment before the window is closed.
    tray: Option<tray::Shown>,
    /// The icon was asked for and does not show yet.
    going_to_tray: bool,
    tray_events: Option<Sender<tray::Event>>,
    /// What ran when Ferrite went to the tray, and whether it was waiting
    /// for an answer then.
    watched: Vec<(Entity<Job>, bool)>,
    /// What Ferrite waits for before it quits, without a window.
    waits_for: Vec<Entity<Job>>,
    /// The user chose to quit, not only to close the window, which is not
    /// the same on macOS.
    quit_chosen: bool,
    /// The program is about to end.
    quitting: bool,
}

impl Global for MainWindow {}

/// Set up what happens when the window closes.
pub fn init(cx: &mut App) {
    let (send, events) = async_channel::unbounded();
    cx.set_global(MainWindow {
        tray_events: Some(send),
        ..Default::default()
    });
    cx.set_quit_mode(QuitMode::Explicit);
    cx.on_window_closed(|cx, _| closed(cx)).detach();
    let jobs = AppState::jobs(cx);
    cx.observe(&jobs, |_, cx| follow_jobs(cx)).detach();
    cx.spawn(async move |cx| {
        while let Ok(event) = events.recv().await {
            cx.update(|cx| match event {
                tray::Event::Open(token) => show(token, cx).detach(),
                tray::Event::Quit(token) => quit_from_tray(token, cx),
            });
        }
    })
    .detach();
}

/// Show the window when another copy of Ferrite is started, which then
/// ends.
pub fn follow_other_starts(copy: RunningCopy, cx: &App) {
    cx.spawn(async move |cx| {
        while let Some(knock) = copy.next().await {
            let showing = cx.update(|cx| show(knock.token.clone(), cx));
            if showing.await {
                knock.shown();
            }
        }
    })
    .detach();
}

/// Whether the window is there, also when it is minimized.
pub fn is_open(cx: &App) -> bool {
    cx.try_global::<MainWindow>()
        .and_then(|state| state.window)
        .is_some_and(|window| cx.windows().contains(&window.into()))
}

/// Bring the window to the front, or open it again when it was closed.
/// `token` is what the desktop gave for it, if anything. Resolves to
/// whether the window shows.
pub fn show(token: Option<String>, cx: &mut App) -> Task<bool> {
    // Another start that asks now takes the place of this one.
    if cx.global::<MainWindow>().quitting {
        return Task::ready(false);
    }
    let token = token.as_deref();
    if raise_window(token, cx) {
        return Task::ready(true);
    }
    let opening = open(cx);
    let token = token.map(str::to_owned);
    cx.spawn(async move |cx| {
        opening.await;
        cx.update(|cx| raise_window(token.as_deref(), cx))
    })
}

/// Whether there is a window to bring to the front.
fn raise_window(token: Option<&str>, cx: &mut App) -> bool {
    let Some(window) = cx.global::<MainWindow>().window else {
        return false;
    };
    let raised = window.update(cx, |_, window, _| raise(window, token));
    // On macOS the window alone does not bring its app to the front.
    cx.activate(true);
    raised.is_ok()
}

/// Open the window, as it was when it was closed before.
pub fn open(cx: &mut App) -> Task<()> {
    let state = cx.global_mut::<MainWindow>();
    // Another call may have come just before.
    if !state.opening {
        state.opening = true;
        state.confirmed = false;
        state.tray = None;
        state.watched.clear();
        state.waits_for.clear();
        let left = state.left.take();
        open_new(left, cx);
    }
    cx.spawn(async move |cx| {
        while cx.update(|cx| cx.global::<MainWindow>().opening) {
            let soon = std::time::Duration::from_millis(10);
            cx.background_executor().timer(soon).await;
        }
    })
}

fn open_new(left: Option<Left>, cx: &mut App) {
    let (bounds, route, tab) = match left {
        Some(left) => (Some(left.bounds), left.route, left.tab),
        None => (None, Route::Home, None),
    };
    let settings = &AppState::get(cx).settings;
    let (theme, last_size) = (settings.theme, settings.window);
    let bounds = bounds
        .filter(|b| on_a_screen(b, cx))
        .unwrap_or_else(|| centered(last_size, cx));
    let options = WindowOptions {
        window_bounds: Some(bounds),
        window_min_size: Some(size(px(820.), px(560.))),
        app_id: Some("ferrite".into()),
        // GNOME draws no title bars for Wayland clients; the window draws
        // its own everywhere, so it looks the same on every compositor.
        window_decorations: Some(WindowDecorations::Client),
        ..TitleBar::window_options()
    };
    let opening = cx.open_window(options, move |window, cx| {
        window.set_window_title(s::APP_NAME);
        // The system may have changed between light and dark meanwhile.
        crate::theme::apply(theme, Some(window), cx);
        let shell = cx.new(|cx| {
            let mut shell = Shell::new(route, window, cx);
            if let Some((profile, tab)) = tab {
                shell.show_tab(&profile, tab, window, cx);
            }
            shell
        });
        cx.global_mut::<AppState>().shell = Some(shell.downgrade());
        window.on_window_should_close(cx, may_close);
        // Once the window shows, so that it does not open later for this.
        window.on_next_frame(|_, cx| look_at_javas(cx));
        cx.new(|cx| Root::new(shell, window, cx))
    });
    cx.spawn(async move |cx| {
        let opened = opening.await;
        cx.update(|cx| {
            let state = cx.global_mut::<MainWindow>();
            state.opening = false;
            match opened {
                Ok(window) => state.window = Some(window),
                Err(e) => {
                    eprintln!("error: could not open the window: {e:#}");
                    // Nothing would ever show.
                    quit(cx);
                }
            }
            presence::update(cx);
        });
    })
    .detach();
}

fn centered(saved: Option<WindowSize>, cx: &App) -> WindowBounds {
    let size: Size<gpui::Pixels> = saved
        .map(|w| size(px(w.width as f32), px(w.height as f32)))
        .unwrap_or(size(px(1100.), px(720.)));
    WindowBounds::Windowed(Bounds::centered(None, size, cx))
}

/// Whether the middle of the window is on a screen: the one it was on may
/// be gone.
fn on_a_screen(bounds: &WindowBounds, cx: &App) -> bool {
    let middle = bounds.get_bounds().center();
    cx.displays().iter().any(|d| d.bounds().contains(&middle))
}

/// Whether the window may close now. If not, it closes later by itself, or
/// asks the user something first.
pub fn may_close(window: &mut Window, cx: &mut App) -> bool {
    remember(window, cx);
    if cx.global::<MainWindow>().confirmed {
        return true;
    }
    cx.global_mut::<MainWindow>().quit_chosen = false;
    if stays_in_tray(cx) {
        go_to_tray(window, cx);
        return false;
    }
    !asks_first(window, cx)
}

/// Remember where the window is and what it shows.
fn remember(window: &Window, cx: &mut App) {
    let shell = AppState::get(cx).shell.as_ref().and_then(|s| s.upgrade());
    let bounds = window.window_bounds();
    let left = Left {
        bounds,
        route: shell
            .as_ref()
            .map_or(Route::Home, |s| s.read(cx).route().clone()),
        tab: shell.and_then(|s| s.read(cx).tab(cx)),
    };
    cx.global_mut::<MainWindow>().left = Some(left);
    let size = bounds.get_bounds().size;
    change_settings(cx, |settings| {
        settings.window = Some(WindowSize {
            width: f32::from(size.width).round() as u32,
            height: f32::from(size.height).round() as u32,
        });
    });
}

/// Written right away: the process may end with the window.
fn change_settings(cx: &mut App, change: impl FnOnce(&mut AppSettings)) {
    let state = cx.global_mut::<AppState>();
    let before = state.settings.clone();
    change(&mut state.settings);
    if state.settings != before
        && let Err(e) = state.settings.save(&state.root)
    {
        eprintln!("warning: {}", ferrite_app::Problem::from_error(&e));
    }
}

/// Whether the settings say that Ferrite stays when its window closes now.
fn stays_in_tray(cx: &App) -> bool {
    match AppState::get(cx).settings.on_close {
        OnClose::Quit => false,
        OnClose::StayWhileRunning => AppState::jobs(cx).read(cx).a_profile_runs(cx),
        OnClose::Stay => true,
    }
}

/// Show the icon in the tray, then close the window. On a desktop without
/// a tray the window closes as if Ferrite was not to stay.
fn go_to_tray(window: &mut Window, cx: &mut App) {
    let state = cx.global_mut::<MainWindow>();
    let Some(events) = state.tray_events.clone() else {
        return;
    };
    if state.going_to_tray || state.tray.is_some() {
        return;
    }
    state.going_to_tray = true;
    window
        .spawn(cx, async move |cx| {
            let shown = tray::show(events).await;
            cx.update(|window, cx| {
                let state = cx.global_mut::<MainWindow>();
                state.going_to_tray = false;
                match shown {
                    Ok(shown) => {
                        state.tray = Some(shown);
                        if AppState::get(cx).settings.tray_explained {
                            window.remove_window();
                        } else {
                            explain_tray(window, cx);
                        }
                    }
                    Err(e) => {
                        eprintln!("warning: no icon in the system tray: {e}");
                        if !asks_first(window, cx) {
                            window.remove_window();
                        }
                    }
                }
            })
            .ok();
        })
        .detach();
}

/// The first time, say where Ferrite is going to be. Its icon shows
/// already.
fn explain_tray(window: &mut Window, cx: &mut App) {
    let until_done = AppState::get(cx).settings.on_close == OnClose::StayWhileRunning;
    window.open_alert_dialog(cx, move |alert, _, _| {
        alert
            .icon(Icon::new(IconName::Info))
            .title(s::TRAY_EXPLAINED_TITLE)
            .description(s::tray_explained(until_done))
            .show_cancel(true)
            .ok_text(s::CLOSE_WINDOW)
            .cancel_text(s::KEEP_OPEN)
            .on_ok(|_, window, cx| {
                change_settings(cx, |settings| settings.tray_explained = true);
                // "Quit" in its menu took it away, and was then cancelled.
                if cx.global::<MainWindow>().tray.is_some() {
                    window.remove_window();
                } else {
                    go_to_tray(window, cx);
                }
                true
            })
            .on_cancel(|_, _, cx| {
                cx.global_mut::<MainWindow>().tray = None;
                true
            })
    });
}

/// Ask before work ends with the window. Whether there is any.
fn asks_first(window: &mut Window, cx: &mut App) -> bool {
    let jobs = AppState::jobs(cx);
    let busy = |j: &Entity<Job>| !j.read(cx).game_running || j.read(cx).serves();
    if !jobs.read(cx).running(cx).any(busy) {
        return false;
    }
    window.open_alert_dialog(cx, |alert, _, _| {
        alert
            .icon(Icon::new(IconName::TriangleAlert))
            .title(s::QUIT_WHILE_RUNNING_TITLE)
            .description(s::QUIT_WHILE_RUNNING)
            .show_cancel(true)
            .ok_text(s::CLOSE_ANYWAY)
            .on_ok(|_, window, cx| {
                end_work(cx);
                cx.global_mut::<MainWindow>().confirmed = true;
                window.remove_window();
                true
            })
    });
    true
}

/// End everything but the games that are played. What is returned has to
/// come to its end before Ferrite may quit: the games, because it measures
/// how long they are played and commits the history after them, and the
/// servers, which save their worlds.
fn end_work(cx: &App) -> Vec<Entity<Job>> {
    let jobs = AppState::jobs(cx);
    let mut wait = jobs.read(cx).playing(cx);
    for job in jobs.read(cx).running(cx) {
        if wait.contains(job) {
            continue;
        }
        let serves = job.read(cx).serves();
        match &job.read(cx).stop {
            Some(stop) if serves => stop.cancel(),
            _ => job.read(cx).cancel.cancel(),
        }
        if serves {
            wait.push(job.clone());
        }
    }
    wait
}

/// The window is closed. In the tray everything goes on, else only what
/// [`end_work`] leaves. Starting Ferrite again opens the window again.
/// (On macOS an app goes on without a window anyway, and its icon in the
/// Dock opens it again.)
fn closed(cx: &mut App) {
    presence::update(cx);
    if !cx.windows().is_empty() {
        return;
    }
    if cx.global::<MainWindow>().tray.is_some() {
        let jobs = AppState::jobs(cx);
        let running = jobs.read(cx).running(cx);
        let watched = running
            .map(|j| (j.clone(), j.read(cx).asks_the_user()))
            .collect();
        cx.global_mut::<MainWindow>().watched = watched;
    } else if cx.global::<MainWindow>().quit_chosen || !cfg!(target_os = "macos") {
        quit_after_games(cx);
    }
}

fn quit_after_games(cx: &mut App) {
    let wait = end_work(cx);
    if wait.is_empty() {
        quit(cx);
    } else {
        cx.global_mut::<MainWindow>().waits_for = wait;
    }
}

fn quit(cx: &mut App) {
    let state = cx.global_mut::<MainWindow>();
    state.tray = None;
    state.quitting = true;
    tray::remove();
    cx.quit();
}

/// "Quit" in the menu of the tray. The question about work that runs needs
/// the window.
fn quit_from_tray(token: Option<String>, cx: &mut App) {
    let jobs = AppState::jobs(cx);
    let playing = jobs.read(cx).playing(cx);
    let only_games = jobs.read(cx).running(cx).all(|j| playing.contains(j));
    let state = cx.global_mut::<MainWindow>();
    // Also when the window is still there, with the note about the tray.
    state.tray = None;
    state.quit_chosen = true;
    if only_games && cx.windows().is_empty() {
        quit_after_games(cx);
        return;
    }
    let showing = show(token, cx);
    cx.spawn(async move |cx| {
        showing.await;
        in_window(cx, |window, cx| {
            if !asks_first(window, cx) {
                cx.global_mut::<MainWindow>().confirmed = true;
                window.remove_window();
            }
        });
    })
    .detach();
}

fn in_window(cx: &mut AsyncApp, work: impl FnOnce(&mut Window, &mut App)) {
    cx.update(|cx| {
        if let Some(window) = cx.global::<MainWindow>().window {
            window.update(cx, |_, window, cx| work(window, cx)).ok();
        }
    });
}

/// Without a window: quit when there is nothing left to stay for, and open
/// the window again when something failed or needs an answer.
fn follow_jobs(cx: &mut App) {
    let state = cx.global::<MainWindow>();
    if state.opening || state.quitting || !cx.windows().is_empty() {
        return;
    }
    let ended = |jobs: &[Entity<Job>]| !jobs.iter().any(|j| j.read(cx).is_running());
    if !state.waits_for.is_empty() {
        if ended(&state.waits_for) {
            quit(cx);
        }
        return;
    }
    if state.tray.is_none() {
        return;
    }
    let needs_window = state.watched.iter().find(|(job, asked)| {
        let job = job.read(cx);
        matches!(job.state, JobState::Failed(_)) || (!asked && job.asks_the_user())
    });
    if let Some((job, _)) = needs_window {
        let job = job.clone();
        let showing = show(None, cx);
        cx.spawn(async move |cx| {
            showing.await;
            in_window(cx, |window, cx| Shell::show_job(&job, window, cx));
        })
        .detach();
        return;
    }
    let until_done = AppState::get(cx).settings.on_close == OnClose::StayWhileRunning;
    if until_done && AppState::jobs(cx).read(cx).running(cx).next().is_none() {
        quit(cx);
    }
}

/// Read the versions of the installed Javas on a thread of its own, so
/// that a launch does not have to. Nothing waits for it or reports how it
/// went; a launch reads what is missing itself.
fn look_at_javas(cx: &App) {
    let services = AppState::services(cx);
    drop(background::run(move || {
        services.launcher().remember_javas()
    }));
}

#[cfg(test)]
mod tests {
    use ferrite_app::jobs::CancelToken;
    use ferrite_app::{DiscordPresence, Problem};
    use gpui::{ExternalPaths, FileDropEvent, TestAppContext, VisualTestContext};
    use tempfile::TempDir;

    use super::*;
    use crate::models::jobs::{JobKind, JobSpec, JobsModel, Reporter};
    use crate::state::testing::{app_with, wait_for};

    /// Ferrite with its window, a profile, and `on_close` in its settings.
    fn ferrite(on_close: OnClose, cx: &mut TestAppContext) -> TempDir {
        let dir = app_with(&["A"], ferrite_app::services::default_client(), cx);
        cx.update(|cx| {
            change_settings(cx, |s| (s.on_close, s.tray_explained) = (on_close, true));
            init(cx);
            open(cx).detach();
        });
        wait_for(cx, |cx| !cx.global::<MainWindow>().opening);
        assert_eq!(windows(cx), 1);
        dir
    }

    fn windows(cx: &mut TestAppContext) -> usize {
        cx.run_until_parked();
        cx.update(|cx| cx.windows().len())
    }

    /// Click the button that closes the window.
    fn close(cx: &mut TestAppContext) {
        let window = cx.read(|cx| cx.global::<MainWindow>().window).unwrap();
        let mut cx = VisualTestContext::from_window(window.into(), cx);
        if cx.simulate_close() {
            cx.update(|window, _| window.remove_window());
        }
        cx.run_until_parked();
    }

    fn asks(cx: &mut TestAppContext) -> bool {
        let window = cx.read(|cx| cx.global::<MainWindow>().window).unwrap();
        let asks = window.update(cx, |_, window, cx| window.has_active_dialog(cx));
        asks.unwrap()
    }

    /// Whether the icon is in the tray, and whether Ferrite is ending.
    fn state(cx: &mut TestAppContext) -> (bool, bool) {
        cx.run_until_parked();
        cx.read(|cx| {
            let state = cx.global::<MainWindow>();
            (state.tray.is_some(), state.quitting)
        })
    }

    /// A job of the profile that seems to run until it is told otherwise.
    fn job(kind: JobKind, running: bool, cx: &mut TestAppContext) -> Entity<Job> {
        let jobs = cx.update(|cx| AppState::jobs(cx));
        let spec = JobSpec {
            kind,
            title: "Play A".into(),
            profile: Some("a".into()),
            stop: Some(CancelToken::new()),
        };
        let job = cx.update(|cx| {
            jobs.update(cx, |jobs: &mut JobsModel, cx| {
                let work = |_: &Reporter<()>| ();
                jobs.start(spec, work, |_, ()| {}, |_, (), _| JobState::Succeeded, cx)
            })
        });
        wait_for(cx, |cx| !job.read(cx).is_running());
        job.update(cx, |job, cx| {
            (job.state, job.game_running) = (JobState::Running, running);
            cx.notify();
        });
        cx.run_until_parked();
        job
    }

    fn end(job: &Entity<Job>, state: JobState, cx: &mut TestAppContext) {
        job.update(cx, |job, cx| {
            (job.state, job.game_running) = (state, false);
            cx.notify();
        });
        cx.run_until_parked();
    }

    #[cfg(not(target_os = "macos"))]
    #[gpui::test]
    fn without_the_tray_only_games_go_on(cx: &mut TestAppContext) {
        let _dir = ferrite(OnClose::Quit, cx);
        let game = job(JobKind::Play, true, cx);
        close(cx);
        assert_eq!((windows(cx), state(cx)), (0, (false, false)));
        // Another start brings the window back, and the game may end.
        cx.update(|cx| show(None, cx).detach());
        assert_eq!(windows(cx), 1);
        end(&game, JobState::Succeeded, cx);
        assert_eq!((windows(cx), state(cx)), (1, (false, false)));

        let download = job(JobKind::Install, false, cx);
        close(cx);
        assert!(asks(cx));
        end(&download, JobState::Succeeded, cx);
        close(cx);
        assert_eq!((windows(cx), state(cx)), (0, (false, true)));
        // Too late to show it.
        cx.update(|cx| show(None, cx).detach());
        assert_eq!(windows(cx), 0);
    }

    /// Discord says that Ferrite is open only while its window is, and only
    /// when that was turned on.
    #[gpui::test]
    fn discord_tells_of_the_open_window(cx: &mut TestAppContext) {
        let _dir = ferrite(OnClose::Stay, cx);
        let line = |cx: &mut TestAppContext| {
            cx.run_until_parked();
            cx.read(presence::wanted).and_then(|a| a.details)
        };
        assert_eq!(line(cx), None);
        cx.update(|cx| change_settings(cx, |s| s.discord_while_open = true));
        assert_eq!(line(cx).as_deref(), Some("In the launcher"));
        let game = job(JobKind::Play, true, cx);
        assert_eq!(line(cx).as_deref(), Some("A"));
        end(&game, JobState::Succeeded, cx);
        assert_eq!(line(cx).as_deref(), Some("In the launcher"));

        cx.update(|cx| change_settings(cx, |s| s.discord_presence = DiscordPresence::Off));
        assert_eq!(line(cx), None);
        cx.update(|cx| change_settings(cx, |s| s.discord_presence = DiscordPresence::Game));
        assert!(line(cx).is_some());

        close(cx);
        assert_eq!((windows(cx), state(cx)), (0, (true, false)));
        assert_eq!(line(cx), None);
        cx.update(|cx| show(None, cx).detach());
        assert_eq!(windows(cx), 1);
        assert_eq!(line(cx).as_deref(), Some("In the launcher"));
    }

    #[gpui::test]
    fn it_stays_in_the_tray_while_a_profile_runs(cx: &mut TestAppContext) {
        let _dir = ferrite(OnClose::StayWhileRunning, cx);
        let server = job(JobKind::Server, true, cx);
        let download = job(JobKind::Mods, false, cx);
        close(cx);
        assert_eq!((windows(cx), state(cx)), (0, (true, false)));
        assert!(!download.read_with(cx, |j, _| j.cancel.is_cancelled()));
        end(&server, JobState::Succeeded, cx);
        assert_eq!(state(cx), (true, false));
        end(&download, JobState::Succeeded, cx);
        assert_eq!(state(cx), (false, true));
    }

    #[gpui::test]
    fn a_failure_opens_the_window_again(cx: &mut TestAppContext) {
        let _dir = ferrite(OnClose::Stay, cx);
        let game = job(JobKind::Play, true, cx);
        close(cx);
        assert_eq!((windows(cx), state(cx)), (0, (true, false)));
        end(&game, JobState::Failed(Problem::new("It crashed")), cx);
        assert_eq!((windows(cx), state(cx)), (1, (false, false)));
        assert!(cx.read(|cx| AppState::shows_profile("a", cx)));
        // It was told, so it does not open it once more.
        close(cx);
        assert_eq!((windows(cx), state(cx)), (0, (true, false)));
    }

    #[gpui::test]
    fn quitting_in_the_tray_asks_about_a_server(cx: &mut TestAppContext) {
        let _dir = ferrite(OnClose::Stay, cx);
        let server = job(JobKind::Server, true, cx);
        close(cx);
        cx.update(|cx| quit_from_tray(None, cx));
        assert_eq!((windows(cx), state(cx)), (1, (false, false)));
        assert!(asks(cx));
        // What "Close anyway" does.
        let window = cx.read(|cx| cx.global::<MainWindow>().window).unwrap();
        window
            .update(cx, |_, window, cx| {
                cx.global_mut::<MainWindow>().confirmed = true;
                window.remove_window();
            })
            .unwrap();
        assert_eq!((windows(cx), state(cx)), (0, (false, false)));
        let stopped = server.read_with(cx, |j, _| j.stop.as_ref().unwrap().is_cancelled());
        assert!(stopped);
        end(&server, JobState::Succeeded, cx);
        assert_eq!(state(cx), (false, true));
    }

    #[gpui::test]
    fn the_first_time_says_where_ferrite_is(cx: &mut TestAppContext) {
        let _dir = ferrite(OnClose::Stay, cx);
        cx.update(|cx| change_settings(cx, |s| s.tray_explained = false));
        close(cx);
        assert_eq!((windows(cx), state(cx)), (1, (true, false)));
        assert!(asks(cx));
        // The icon shows already, and so does its menu.
        cx.update(|cx| quit_from_tray(None, cx));
        assert_eq!((windows(cx), state(cx)), (0, (false, true)));
    }

    #[gpui::test]
    fn a_window_that_came_back_shows_the_same_and_takes_files(cx: &mut TestAppContext) {
        let dir = ferrite(OnClose::Stay, cx);
        let tab = ProfileTab::Worlds;
        let window = cx.read(|cx| cx.global::<MainWindow>().window).unwrap();
        window
            .update(cx, |_, window, cx| AppState::show_tab("a", tab, window, cx))
            .unwrap();
        close(cx);
        assert_eq!(windows(cx), 0);
        cx.update(|cx| show(None, cx).detach());
        assert_eq!(windows(cx), 1);
        assert!(cx.read(|cx| AppState::shows_tab("a", tab, cx)));

        let pack = dir.path().join("look.zip");
        let mut zip = zip::ZipWriter::new(std::fs::File::create(&pack).unwrap());
        for name in ["pack.mcmeta", "assets/a.txt"] {
            zip.start_file::<_, ()>(name, Default::default()).unwrap();
        }
        zip.finish().unwrap();
        let window = cx.read(|cx| cx.global::<MainWindow>().window).unwrap();
        let mut cx = VisualTestContext::from_window(window.into(), cx);
        let (position, paths) = (gpui::point(px(700.), px(500.)), vec![pack]);
        let paths = ExternalPaths(paths.into_iter().collect());
        cx.simulate_event(FileDropEvent::Entered { position, paths });
        cx.simulate_event(FileDropEvent::Submit { position });
        let there = dir.path().join("instances/a/resourcepacks/look.zip");
        wait_for(&mut cx, |_| there.exists());
    }
}
