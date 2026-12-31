//! `ferrite-ui`: Ferrite's desktop window.
//!
//! Only views, view state and wiring live here; the launcher logic is in
//! `ferrite-app` and below, shared with the `ferrite` command.

// Release builds on Windows open no console window next to the app.
#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

mod assets;
mod background;
mod icons;
mod main_window;
mod mod_icons;
mod models;
mod presence;
mod raise;
mod rows;
mod running_copy;
mod state;
mod strings;
mod theme;
mod tray;
mod views;
mod widgets;

use std::path::PathBuf;

use ferrite_app::{AppSettings, MemorySecrets, Mirrors, Services};
use gpui::App;

use crate::running_copy::Start;
use crate::state::AppState;

fn main() {
    // The helper of a sandboxed game is this program too.
    ferrite_launcher::run_sandbox_helper_if_asked();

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
    let token = raise::token_of_this_start();
    let copy = match running_copy::start(&root, token.as_deref(), running_copy::PATIENCE) {
        Start::First(copy) => Some(copy),
        // Its window is at the front now.
        Start::Shown => return,
        Start::Alone(why) => {
            eprintln!("warning: another copy of Ferrite may be open: {why}");
            None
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

    let app = gpui_platform::application().with_assets(assets::Assets);
    // macOS: a click on the icon in the Dock.
    app.on_reopen(|cx| main_window::show(None, cx).detach());
    app.run(move |cx: &mut App| {
        gpui_component::init(cx);
        theme::apply(settings.theme, None, cx);
        AppState::init(root.clone(), settings.clone(), services, cx);
        views::settings::load_curseforge_key(cx);
        presence::init(cx);
        main_window::init(cx);
        main_window::open(cx).detach();
        if let Some(copy) = copy {
            main_window::follow_other_starts(copy, cx);
        }
    });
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
