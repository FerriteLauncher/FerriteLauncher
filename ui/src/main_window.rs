//! Ferrite's one window: opening it, bringing it to the front, and what
//! goes on without it.

use ferrite_app::settings::WindowSize;
use gpui::{
    App, AppContext as _, Bounds, Entity, Global, QuitMode, Size, Task, Window, WindowBounds,
    WindowDecorations, WindowHandle, WindowOptions, px, size,
};
use gpui_component::{Root, TitleBar};

use crate::background;
use crate::models::jobs::Job;
use crate::raise::raise;
use crate::running_copy::RunningCopy;
use crate::state::AppState;
use crate::strings;
use crate::views::shell::{Route, Shell, confirm_close_while_busy};

#[derive(Default)]
struct MainWindow {
    /// The last one that was opened. It may be closed.
    window: Option<WindowHandle<Root>>,
    opening: bool,
    /// Where it was and what it showed when it closed, for the next one.
    left: Option<(WindowBounds, Route)>,
    /// The games that Ferrite waits for without a window.
    waits_for: Vec<Entity<Job>>,
}

impl Global for MainWindow {}

/// Set up what happens when the window closes.
pub fn init(cx: &mut App) {
    cx.set_global(MainWindow::default());
    cx.set_quit_mode(QuitMode::Explicit);
    cx.on_window_closed(|cx, _| closed(cx)).detach();
    let jobs = AppState::jobs(cx);
    cx.observe(&jobs, |_, cx| quit_when_done(cx)).detach();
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

/// Bring the window to the front, or open it again when it was closed.
/// `token` is what the desktop gave for it, if anything. Resolves to
/// whether the window shows.
pub fn show(token: Option<String>, cx: &mut App) -> Task<bool> {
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
        state.waits_for.clear();
        let (bounds, route) = match state.left.take() {
            Some((bounds, route)) => (Some(bounds), route),
            None => (None, Route::Home),
        };
        open_new(bounds, route, cx);
    }
    cx.spawn(async move |cx| {
        while cx.update(|cx| cx.global::<MainWindow>().opening) {
            let soon = std::time::Duration::from_millis(10);
            cx.background_executor().timer(soon).await;
        }
    })
}

fn open_new(bounds: Option<WindowBounds>, route: Route, cx: &mut App) {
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
        window.set_window_title(strings::APP_NAME);
        // The system may have changed between light and dark meanwhile.
        crate::theme::apply(theme, Some(window), cx);
        let shell = cx.new(|cx| Shell::new(route, window, cx));
        cx.global_mut::<AppState>().shell = Some(shell.downgrade());
        confirm_close_while_busy(window, cx);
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
                    cx.quit();
                }
            }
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

/// Remember where the window is and what it shows, when it is about to
/// close.
pub fn leave(window: &Window, cx: &mut App) {
    let shell = AppState::get(cx).shell.as_ref().and_then(|s| s.upgrade());
    let route = shell.map_or(Route::Home, |s| s.read(cx).route().clone());
    let left = (window.window_bounds(), route);
    if cx.has_global::<MainWindow>() {
        cx.global_mut::<MainWindow>().left = Some(left);
    }
}

/// Without its window Ferrite goes on until the games that are played
/// have ended, because it measures how long that is and commits the
/// history after them. Other work ends with the window. Starting Ferrite
/// again meanwhile opens the window again. (On macOS an app goes on without
/// a window anyway, and its icon in the Dock opens it again.)
fn closed(cx: &mut App) {
    if !cx.windows().is_empty() || cfg!(target_os = "macos") {
        return;
    }
    let jobs = AppState::jobs(cx);
    let playing = jobs.read(cx).playing(cx);
    for job in jobs.read(cx).running(cx) {
        if !playing.contains(job) {
            job.read(cx).cancel.cancel();
        }
    }
    if playing.is_empty() {
        cx.quit();
    } else {
        cx.global_mut::<MainWindow>().waits_for = playing;
    }
}

/// Quit without a window once the games it waits for have ended.
fn quit_when_done(cx: &mut App) {
    let games = &cx.global::<MainWindow>().waits_for;
    if !games.is_empty() && !games.iter().any(|j| j.read(cx).is_running()) {
        cx.quit();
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
