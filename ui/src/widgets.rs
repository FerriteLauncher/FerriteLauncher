//! Small building blocks shared by the views, on top of gpui-component.

use gpui::{
    App, Context, ElementId, Entity, InteractiveElement as _, IntoElement, ParentElement as _,
    Stateful, Styled as _, StyledImage as _, Window, div, prelude::FluentBuilder as _, px,
};
use gpui_component::dialog::Dialog;
use gpui_component::input::{InputEvent, InputState};
use gpui_component::{ActiveTheme as _, Icon, Sizable as _, StyledExt as _, h_flex};
use gpui_kit_assets::IconName;

/// A left-aligned row with an icon and a label, for the sidebar and for
/// disclosure toggles. Add `.on_click` to it.
pub fn nav_item(
    id: impl Into<ElementId>,
    icon: IconName,
    label: impl Into<gpui::SharedString>,
    active: bool,
    disabled: bool,
    cx: &App,
) -> Stateful<gpui::Div> {
    let theme = cx.theme();
    h_flex()
        .id(id)
        .gap_2()
        .px_3()
        .h(px(30.))
        .rounded(theme.radius)
        .text_sm()
        .when(disabled, |d| {
            d.text_color(theme.muted_foreground.opacity(0.6))
        })
        .when(!disabled, |d| {
            d.cursor_pointer().hover(|d| d.bg(theme.sidebar_accent))
        })
        .when(active, |d| {
            d.bg(theme.sidebar_accent)
                .text_color(theme.sidebar_accent_foreground)
        })
        .child(Icon::new(icon).small())
        .child(div().truncate().child(label.into()))
}

/// Leave Enter to what has the focus: a text field (see [`on_enter`]) or a
/// button. A dialog otherwise takes every Enter as its OK and closes,
/// without doing what its own buttons do.
pub fn enter_for_focused(dialog: Dialog) -> Dialog {
    dialog.on_ok(|_, _, cx| {
        cx.propagate();
        false
    })
}

/// Do `act` when Enter is pressed in `field`.
pub fn on_enter<V: 'static>(
    field: &Entity<InputState>,
    window: &Window,
    cx: &mut Context<V>,
    act: impl Fn(&mut V, &mut Window, &mut Context<V>) + 'static,
) {
    cx.subscribe_in(field, window, move |this, _, e: &InputEvent, window, cx| {
        if let InputEvent::PressEnter { .. } = e {
            act(this, window, cx)
        }
    })
    .detach();
}

/// A muted line of help text.
pub fn help(text: impl Into<gpui::SharedString>, cx: &App) -> impl IntoElement {
    div()
        .text_xs()
        .text_color(cx.theme().muted_foreground)
        .child(text.into())
}

/// A mod's or pack's picture as a `size` square: the cached icon when it
/// is loaded, otherwise (while it loads, or when there is none) a tile
/// with the first letter of `title`.
pub fn project_icon(
    request: Option<&crate::icons::IconRequest>,
    title: &str,
    size: gpui::Pixels,
    cx: &mut App,
) -> gpui::AnyElement {
    let icons = crate::state::AppState::get(cx).icons.clone();
    let picture = request.and_then(|r| icons.update(cx, |icons, _| icons.get(r)));
    picture_tile(picture, title, size, cx)
}

/// The picture file `picture` as a `size` square, or without one a tile
/// with the first letter of `title`.
pub fn picture_tile(
    picture: Option<std::path::PathBuf>,
    title: &str,
    size: gpui::Pixels,
    cx: &App,
) -> gpui::AnyElement {
    let letter: gpui::SharedString = title
        .chars()
        .find(|c| c.is_alphanumeric())
        .map(|c| c.to_uppercase().collect::<String>())
        .unwrap_or_default()
        .into();
    let theme = cx.theme();
    let (radius, bg, fg) = (px(6.), theme.muted, theme.muted_foreground);
    let tile = move || {
        div()
            .size(size)
            .flex_none()
            .flex()
            .items_center()
            .justify_center()
            .rounded(radius)
            .bg(bg)
            .text_color(fg)
            .text_sm()
            .font_medium()
            .child(letter.clone())
            .into_any_element()
    };
    match picture {
        Some(path) => gpui::img(path)
            .size(size)
            .flex_none()
            .rounded(radius)
            .with_loading(tile.clone())
            .with_fallback(tile)
            .into_any_element(),
        None => tile(),
    }
}
