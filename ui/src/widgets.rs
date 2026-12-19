//! Small building blocks shared by the views, on top of gpui-component.

use gpui::{
    App, ElementId, InteractiveElement as _, IntoElement, ParentElement as _, Stateful,
    Styled as _, div, prelude::FluentBuilder as _, px,
};
use gpui_component::{ActiveTheme as _, Icon, Sizable as _, h_flex};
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

/// A muted line of help text.
pub fn help(text: impl Into<gpui::SharedString>, cx: &App) -> impl IntoElement {
    div()
        .text_xs()
        .text_color(cx.theme().muted_foreground)
        .child(text.into())
}
