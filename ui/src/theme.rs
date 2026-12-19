//! Ferrite's colours on top of gpui-component's themes. Views never name
//! colours; they read the theme.
//!
//! The palette comes from the app icon: the rust orange of the block,
//! its darker pressed shade, the glowing notch for focus and progress, and
//! the dark tile for surfaces.

use ferrite_app::ThemeSetting;
use gpui::{App, Hsla, Window, rgb};
use gpui_component::{Theme, ThemeMode};

const ACCENT: u32 = 0xE8914A;
const ACCENT_PRESSED: u32 = 0xCF6223;
const ACCENT_LIGHT: u32 = 0xF4AE6C;
const HIGHLIGHT: u32 = 0xFFC766;
const TILE_DARK: u32 = 0x16171B;
const TILE_LIGHT: u32 = 0x30323A;
const SURFACE_DARK: u32 = 0x1E1F24;
const SURFACE_DARK_RAISED: u32 = 0x26272D;

fn c(hex: u32) -> Hsla {
    rgb(hex).into()
}

/// The theme mode for `setting`, following the system for `System`.
pub fn mode(setting: ThemeSetting, cx: &App) -> ThemeMode {
    match setting {
        ThemeSetting::System => ThemeMode::from(cx.window_appearance()),
        ThemeSetting::Light => ThemeMode::Light,
        ThemeSetting::Dark => ThemeMode::Dark,
    }
}

/// Switch to `setting`'s mode and apply Ferrite's colours.
pub fn apply(setting: ThemeSetting, window: Option<&mut Window>, cx: &mut App) {
    let mode = mode(setting, cx);
    Theme::change(mode, window, cx);
    // Colours are edited after the mode switch: switching loads the
    // mode's theme over them.
    Theme::update(cx, |t| {
        let dark = mode.is_dark();
        let on_accent = c(TILE_DARK);
        t.primary = c(ACCENT);
        t.primary_hover = c(ACCENT_LIGHT);
        t.primary_active = c(ACCENT_PRESSED);
        t.primary_foreground = on_accent;
        t.button_primary = c(ACCENT);
        t.button_primary_hover = c(ACCENT_LIGHT);
        t.button_primary_active = c(ACCENT_PRESSED);
        t.button_primary_foreground = on_accent;
        t.ring = c(HIGHLIGHT);
        t.progress_bar = c(ACCENT);
        t.caret = c(ACCENT);
        t.switch = c(ACCENT);
        t.slider_bar = c(ACCENT);
        t.sidebar_primary = c(ACCENT);
        t.sidebar_primary_foreground = on_accent;
        t.link = c(ACCENT_PRESSED);
        t.link_hover = c(ACCENT);
        if dark {
            t.background = c(TILE_DARK);
            t.sidebar = c(SURFACE_DARK);
            t.title_bar = c(SURFACE_DARK);
            t.status_bar = c(SURFACE_DARK);
            t.border = c(TILE_LIGHT);
            t.sidebar_border = c(TILE_LIGHT);
            t.title_bar_border = c(TILE_LIGHT);
            t.status_bar_border = c(TILE_LIGHT);
            t.muted = c(SURFACE_DARK_RAISED);
            t.popover = c(SURFACE_DARK);
            t.link = c(ACCENT_LIGHT);
        }
    });
}
