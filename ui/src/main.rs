//! `ferrite-ui`: Ferrite's desktop window.
//!
//! Only views, view state and wiring live here; the launcher logic is in
//! `ferrite-app` and below, shared with the `ferrite` command.

// Release builds on Windows open no console window next to the app.
#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

mod assets;
mod background;
mod icons;
mod models;
mod rows;
mod state;
mod strings;
mod theme;
mod views;
mod widgets;

use std::path::PathBuf;

use ferrite_app::{AppSettings, MemorySecrets, Mirrors, Services};
use gpui::{
    App, AppContext as _, Bounds, QuitMode, Size, WindowBounds, WindowDecorations, WindowOptions,
    px, size,
};
use gpui_component::{Root, TitleBar};

use crate::state::AppState;

fn main() {
    #[cfg(target_os = "linux")]
    if let Err(why) = wayland_available() {
        eprintln!("{} ({why})", strings::NEEDS_WAYLAND);
        std::process::exit(1);
    }

    let root = match data_root() {
        Ok(r) => r,
        Err(e) => {
            eprintln!("error: {e}");
            std::process::exit(1);
        }
    };
    let settings = AppSettings::load(&root).unwrap_or_else(|e| {
        eprintln!(
            "warning: {}; using the default settings",
            ferrite_app::Problem::from_error(&e)
        );
        AppSettings::default()
    });
    // The keychain is not read before the window shows (it can be slow,
    // or ask the user); the CurseForge key is filled in afterwards.
    let mut config = Services::config_from_settings(
        &root,
        &settings,
        &Mirrors::from_env(),
        &MemorySecrets::new(),
    );
    if let Err(e) = config.read_profile_defaults() {
        eprintln!("warning: {}", ferrite_app::Problem::from_error(&e));
    }
    let services = Services::new(config);

    gpui_platform::application()
        .with_assets(assets::Assets)
        .run(move |cx: &mut App| {
            gpui_component::init(cx);
            theme::apply(settings.theme, None, cx);
            let window_size = settings
                .window
                .map(|w| size(px(w.width as f32), px(w.height as f32)))
                .unwrap_or(size(px(1100.), px(720.)));
            AppState::init(root.clone(), settings.clone(), services, cx);
            views::settings::load_curseforge_key(cx);
            stay_while_playing(cx);
            open_main_window(window_size, cx);
        });
}

/// Without its window Ferrite goes on until the games that are played
/// have ended, because it measures how long that is and commits the
/// history after them. Other work ends with the window. (On macOS an app
/// goes on without a window anyway.)
fn stay_while_playing(cx: &mut App) {
    cx.on_window_closed(|cx, _| {
        let jobs = AppState::jobs(cx);
        let playing = jobs.read(cx).playing(cx);
        if cfg!(target_os = "macos") || playing.is_empty() {
            return;
        }
        cx.set_quit_mode(QuitMode::Explicit);
        for job in jobs.read(cx).running(cx) {
            if !playing.contains(job) {
                job.read(cx).cancel.cancel();
            }
        }
        cx.observe(&jobs, move |_, cx| {
            if !playing.iter().any(|j| j.read(cx).is_running()) {
                cx.quit();
            }
        })
        .detach();
    })
    .detach();
}

/// Whether a Wayland compositor can be reached, checked before gpui
/// starts (gpui panics when it cannot connect). There is no X11 fallback.
#[cfg(target_os = "linux")]
fn wayland_available() -> Result<(), String> {
    if std::env::var_os("WAYLAND_SOCKET").is_some() {
        return Ok(());
    }
    let display = std::env::var_os("WAYLAND_DISPLAY")
        .filter(|v| !v.is_empty())
        .ok_or("WAYLAND_DISPLAY is not set")?;
    let mut path = PathBuf::from(display);
    if path.is_relative() {
        let runtime = std::env::var_os("XDG_RUNTIME_DIR")
            .filter(|v| !v.is_empty())
            .ok_or("XDG_RUNTIME_DIR is not set")?;
        path = PathBuf::from(runtime).join(path);
    }
    std::os::unix::net::UnixStream::connect(&path)
        .map(drop)
        .map_err(|e| format!("cannot connect to {}: {e}", path.display()))
}

/// `FERRITE_ROOT`, or the platform's data directory.
fn data_root() -> Result<PathBuf, String> {
    match std::env::var_os("FERRITE_ROOT") {
        Some(r) if !r.is_empty() => Ok(PathBuf::from(r)),
        _ => ferrite_paths::Layout::default_root()
            .ok_or_else(|| "cannot determine a data directory; set FERRITE_ROOT".to_owned()),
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

fn open_main_window(window_size: Size<gpui::Pixels>, cx: &mut App) {
    let options = WindowOptions {
        window_bounds: Some(WindowBounds::Windowed(Bounds::centered(
            None,
            window_size,
            cx,
        ))),
        window_min_size: Some(size(px(820.), px(560.))),
        app_id: Some("ferrite".into()),
        // GNOME draws no title bars for Wayland clients; the window draws
        // its own everywhere, so it looks the same on every compositor.
        window_decorations: Some(WindowDecorations::Client),
        ..TitleBar::window_options()
    };
    cx.open_window(options, |window, cx| {
        window.set_window_title(strings::APP_NAME);
        let shell = cx.new(|cx| views::shell::Shell::new(window, cx));
        cx.global_mut::<AppState>().shell = Some(shell.downgrade());
        views::shell::confirm_close_while_busy(window, cx);
        // Once the window shows, so that it does not open later for this.
        window.on_next_frame(|_, cx| look_at_javas(cx));
        cx.new(|cx| Root::new(shell, window, cx))
    })
    .detach();
}
