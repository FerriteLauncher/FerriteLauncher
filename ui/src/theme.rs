//! Ferrite's colours on top of gpui-component's themes. Views never name
//! colours; they read the theme.
//!
//! The palette comes from the app icon: the rust orange of the block,
//! its darker pressed shade, the glowing notch for focus and progress, and
//! the dark tile for surfaces.

use ferrite_app::ThemeSetting;
use gpui::{App, Hsla, Rgba, Window, rgb};
use gpui_component::{Theme, ThemeColor, ThemeMode};

const ACCENT: u32 = 0xE8914A;
const ACCENT_PRESSED: u32 = 0xCF6223;
const ACCENT_LIGHT: u32 = 0xF4AE6C;
const HIGHLIGHT: u32 = 0xFFC766;
const TILE_DARK: u32 = 0x16171B;
const TILE_LIGHT: u32 = 0x30323A;
const SURFACE_DARK: u32 = 0x1E1F24;
const SURFACE_DARK_RAISED: u32 = 0x26272D;

// The black theme: every surface is pure black and thin lines part them.
// Only what lies on a surface (cards, buttons, menus, the row under the
// pointer) is lighter, in the hue of the dark tile.
const BLACK: u32 = 0x000000;
const BLACK_MENU: u32 = 0x0E0F12;
const BLACK_RAISED: u32 = 0x16171B;
const BLACK_HOVER: u32 = 0x212228;
const BLACK_PRESSED: u32 = 0x2B2D34;
const BLACK_LINE: u32 = 0x2E3038;
const BLACK_INPUT_LINE: u32 = 0x42454F;

// What someone allowed or blocked. The same in every theme: white can be read
// on both, and both stand out from every surface.
const ALLOWED: u32 = 0x15803D;
const BLOCKED: u32 = 0xC42B2B;
const ON_DECIDED: u32 = 0xFFFFFF;

fn c(hex: u32) -> Hsla {
    rgb(hex).into()
}

/// The color of a choice that allows or blocks something, and of the text on it.
pub fn decided(allows: bool) -> (Hsla, Hsla) {
    let color = if allows { ALLOWED } else { BLOCKED };
    (c(color), c(ON_DECIDED))
}

/// The theme mode for `setting`, following the system for `System`.
pub fn mode(setting: ThemeSetting, cx: &App) -> ThemeMode {
    match setting {
        ThemeSetting::System => ThemeMode::from(cx.window_appearance()),
        ThemeSetting::Light => ThemeMode::Light,
        ThemeSetting::Dark | ThemeSetting::Black => ThemeMode::Dark,
    }
}

/// Switch to `setting`'s mode and apply Ferrite's colours.
pub fn apply(setting: ThemeSetting, window: Option<&mut Window>, cx: &mut App) {
    let mode = mode(setting, cx);
    Theme::change(mode, window, cx);
    // Colours are edited after the mode switch: switching loads the
    // mode's theme over them.
    Theme::update(cx, |t| {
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
        t.slider_bar = c(ACCENT);
        t.sidebar_primary = c(ACCENT);
        t.sidebar_primary_foreground = on_accent;
        t.link = c(ACCENT_PRESSED);
        t.link_hover = c(ACCENT);
        if mode.is_dark() {
            dark(t);
        }
        if setting == ThemeSetting::Black {
            black(t);
        }
    });
}

fn dark(t: &mut ThemeColor) {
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

/// On top of [`dark`]. gpui-component's own dark theme fills in what `dark`
/// leaves alone, with greys made for a grey window, so more is named here.
fn black(t: &mut ThemeColor) {
    for surface in [
        &mut t.background,
        &mut t.sidebar,
        &mut t.title_bar,
        &mut t.status_bar,
        &mut t.tab_active,
        &mut t.tab_bar,
        &mut t.list,
        &mut t.table,
        &mut t.accordion,
        &mut t.group_box,
    ] {
        *surface = c(BLACK);
    }
    for line in [
        &mut t.border,
        &mut t.sidebar_border,
        &mut t.title_bar_border,
        &mut t.status_bar_border,
        &mut t.table_row_border,
        &mut t.window_border,
    ] {
        *line = c(BLACK_LINE);
    }
    for raised in [
        &mut t.muted,
        &mut t.secondary,
        &mut t.button_secondary,
        &mut t.tab_bar_segmented,
        &mut t.skeleton,
        &mut t.description_list_label,
        &mut t.list_head,
        &mut t.table_head,
        &mut t.table_foot,
    ] {
        *raised = c(BLACK_RAISED);
    }
    for hover in [
        &mut t.accent,
        &mut t.sidebar_accent,
        &mut t.list_hover,
        &mut t.table_hover,
        &mut t.secondary_hover,
        &mut t.button_secondary_hover,
    ] {
        *hover = c(BLACK_HOVER);
    }
    for pressed in [&mut t.secondary_active, &mut t.button_secondary_active] {
        *pressed = c(BLACK_PRESSED);
    }
    t.popover = c(BLACK_MENU);
    t.input = c(BLACK_INPUT_LINE);
    // A dialog is as black as the window behind it, so that is dimmed more.
    t.overlay = c(BLACK).opacity(0.6);
}

fn luminance(color: Hsla) -> f32 {
    let c = Rgba::from(color);
    let linear = |v: f32| {
        if v <= 0.04045 {
            v / 12.92
        } else {
            ((v + 0.055) / 1.055).powf(2.4)
        }
    };
    0.2126 * linear(c.r) + 0.7152 * linear(c.g) + 0.0722 * linear(c.b)
}

/// WCAG contrast, 1 to 21.
fn contrast(a: Hsla, b: Hsla) -> f32 {
    let (a, b) = (luminance(a), luminance(b));
    (a.max(b) + 0.05) / (a.min(b) + 0.05)
}

/// Contrast from which small text can be read.
const READABLE: f32 = 4.5;

/// `color`, which someone chose for another background (red, green and
/// blue), made darker or lighter until it can be read on `background`.
pub fn readable([r, g, b]: [u8; 3], background: Hsla) -> Hsla {
    let mut color = c(u32::from_be_bytes([0, r, g, b]));
    let step = if luminance(background) < 0.18 {
        0.02
    } else {
        -0.02
    };
    while contrast(color, background) < READABLE && (0.0..=1.0).contains(&(color.l + step)) {
        color.l += step;
    }
    color
}

#[cfg(test)]
mod tests {
    use gpui::TestAppContext;

    use super::*;

    fn colors(setting: ThemeSetting, cx: &mut App) -> ThemeColor {
        apply(setting, None, cx);
        **Theme::global(cx)
    }

    #[gpui::test]
    fn black_is_black_and_readable(cx: &mut TestAppContext) {
        cx.update(|cx| {
            gpui_component::init(cx);
            let t = colors(ThemeSetting::Black, cx);
            for surface in [t.background, t.sidebar, t.title_bar, t.status_bar, t.list] {
                assert_eq!(surface, c(BLACK));
            }
            for under in [t.background, t.muted, t.popover, t.accent, t.sidebar_accent] {
                for text in [t.foreground, t.muted_foreground, t.link, t.danger] {
                    let ratio = contrast(text, under);
                    assert!(ratio >= 4.5, "{text:?} on {under:?}: {ratio}");
                }
            }
        });
    }

    #[gpui::test]
    fn what_is_decided_can_be_read_in_every_theme(cx: &mut TestAppContext) {
        cx.update(|cx| {
            gpui_component::init(cx);
            for setting in [ThemeSetting::Light, ThemeSetting::Dark, ThemeSetting::Black] {
                let t = colors(setting, cx);
                for allows in [true, false] {
                    let (color, text) = decided(allows);
                    let ratio = contrast(text, color);
                    assert!(ratio >= READABLE, "{allows}: {ratio}");
                    let ratio = contrast(color, t.background);
                    assert!(ratio >= 3.0, "{allows} in {setting:?}: {ratio}");
                }
                // The choices beside it.
                let ratio = contrast(t.muted_foreground, t.background);
                assert!(ratio >= READABLE, "{setting:?}: {ratio}");
            }
        });
    }

    #[gpui::test]
    fn colors_from_elsewhere_can_be_read(cx: &mut TestAppContext) {
        cx.update(|cx| {
            gpui_component::init(cx);
            for setting in [ThemeSetting::Light, ThemeSetting::Dark, ThemeSetting::Black] {
                let under = colors(setting, cx).background;
                for level in [0, 0x55, 0xaa, 0xff] {
                    for color in [
                        [level; 3],
                        [level, 0, 0],
                        [0, level, 0],
                        [0, 0, level],
                        [255, 255, level],
                    ] {
                        let ratio = contrast(readable(color, under), under);
                        assert!(ratio >= READABLE, "{color:?} in {setting:?}: {ratio}");
                    }
                }
            }
            // One that can be read stays.
            assert_eq!(readable([0xff, 0xaa, 0], c(BLACK)), c(0xFFAA00));
        });
    }

    #[gpui::test]
    fn dark_is_the_same_after_black(cx: &mut TestAppContext) {
        cx.update(|cx| {
            gpui_component::init(cx);
            let dark = colors(ThemeSetting::Dark, cx);
            let black = colors(ThemeSetting::Black, cx);
            assert!(dark != black);
            assert!(colors(ThemeSetting::Dark, cx) == dark);
        });
    }
}
