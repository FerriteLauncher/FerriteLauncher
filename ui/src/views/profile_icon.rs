//! The icon of a profile, as every place that names the profile shows it.

use ferrite_launcher::{ICON_SYMBOLS, IconColor, Profile, ProfileIcon};
use ferrite_paths::Layout;
use gpui::{
    AnyElement, App, Hsla, IntoElement as _, ParentElement as _, Pixels, Styled as _, div, px, rgb,
};
use gpui_component::{Icon, Sizable as _};

use crate::state::AppState;
use crate::widgets::picture_tile;

/// The tile of `color`. The symbol on it is white, in every theme.
pub fn tile_color(color: IconColor) -> Hsla {
    let hex = match color {
        IconColor::Gray => 0x64748b,
        IconColor::Brown => 0x8b5e3c,
        IconColor::Red => 0xdc2626,
        IconColor::Orange => 0xd9651f,
        IconColor::Yellow => 0xb7860b,
        IconColor::Green => 0x2f9e44,
        IconColor::Teal => 0x0d9488,
        IconColor::Blue => 0x2563eb,
        IconColor::Purple => 0x7c3aed,
        IconColor::Pink => 0xdb2777,
    };
    rgb(hex).into()
}

/// The icon of `p` as a `size` square: what was chosen for it, else a tile
/// with the first letter of its name.
pub fn profile_icon(p: &Profile, size: Pixels, cx: &App) -> AnyElement {
    match &p.icon {
        Some(ProfileIcon::Symbol { symbol, color }) if ICON_SYMBOLS.contains(&symbol.as_str()) => {
            symbol_tile(symbol, *color, size)
        }
        // A picture that is gone shows as the letter, too.
        icon => {
            let layout = Layout::new(AppState::get(cx).root.clone());
            let picture = icon.as_ref().and_then(|i| i.picture(&layout));
            picture_tile(picture, &p.name, size, cx)
        }
    }
}

pub fn symbol_tile(symbol: &str, color: IconColor, size: Pixels) -> AnyElement {
    div()
        .size(size)
        .flex_none()
        .flex()
        .items_center()
        .justify_center()
        .rounded(px(6.))
        .bg(tile_color(color))
        .text_color(gpui::white())
        .child(
            Icon::empty()
                .path(format!("icons/{symbol}.svg"))
                .with_size(size * 0.62),
        )
        .into_any_element()
}

#[cfg(test)]
mod tests {
    use gpui::AssetSource as _;

    use super::*;

    #[test]
    fn every_symbol_has_a_picture() {
        for symbol in ICON_SYMBOLS {
            let path = format!("icons/{symbol}.svg");
            let svg = crate::assets::Assets.load(&path).unwrap();
            assert!(svg.is_some(), "{path}");
        }
    }
}
