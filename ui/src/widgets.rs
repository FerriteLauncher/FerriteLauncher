//! Small building blocks shared by the views, on top of gpui-component.

use gpui::{
    App, AppContext as _, Context, ElementId, Entity, InteractiveElement as _, IntoElement,
    ParentElement as _, Stateful, Styled as _, StyledImage as _, Window, div,
    prelude::FluentBuilder as _, px,
};
use gpui_component::dialog::Dialog;
use gpui_component::input::{Input, InputEvent, InputState};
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

/// The field above a list that says which of its rows to show. All lists of
/// a profile have the same one.
pub struct Filter {
    field: Entity<InputState>,
}

impl Filter {
    /// `what` is what the list has, as `mods`.
    pub fn new<V: 'static>(what: &str, window: &mut Window, cx: &mut Context<V>) -> Self {
        let placeholder = crate::strings::filter_placeholder(what);
        let field = cx.new(|cx| InputState::new(window, cx).placeholder(placeholder));
        cx.subscribe(&field, |_, _, e: &InputEvent, cx| {
            if let InputEvent::Change = e {
                cx.notify()
            }
        })
        .detach();
        Self { field }
    }

    /// What is typed, as the words that a row has to have.
    pub fn words(&self, cx: &App) -> Vec<String> {
        let typed = self.field.read(cx).value().to_lowercase();
        typed.split_whitespace().map(str::to_owned).collect()
    }

    /// The field, and `count` beside it.
    pub fn render(&self, count: impl Into<gpui::SharedString>, cx: &App) -> impl IntoElement {
        let search = Icon::new(IconName::Search)
            .small()
            .text_color(cx.theme().muted_foreground);
        let field = Input::new(&self.field).small().cleanable(true);
        h_flex()
            .gap_3()
            .child(
                div()
                    .flex_1()
                    .min_w(px(120.))
                    .max_w(px(320.))
                    .child(field.prefix(search)),
            )
            .child(help(count, cx))
    }
}

/// Whether each of `words` (in lower case) is somewhere in `texts`. The
/// ending of a file name only counts for a word with a dot: all files have
/// the same one, and "j" would find each jar.
pub fn has_words(words: &[String], texts: &[&str]) -> bool {
    let texts: Vec<String> = texts.iter().map(|t| t.to_lowercase()).collect();
    let bare = |t: &str| {
        let t = t.strip_suffix(".disabled").unwrap_or(t);
        let ending = [".jar", ".zip"].iter().find_map(|e| t.strip_suffix(e));
        ending.unwrap_or(t).to_owned()
    };
    let has = |w: &String, t: &String| match w.contains('.') {
        true => t.contains(w),
        false => bare(t).contains(w),
    };
    words.iter().all(|w| texts.iter().any(|t| has(w, t)))
}

/// Said in place of a list's rows when none has the words.
pub fn nothing_matches(cx: &App) -> impl IntoElement {
    div()
        .p_4()
        .text_sm()
        .text_color(cx.theme().muted_foreground)
        .child(crate::strings::NOTHING_MATCHES)
}

/// A few words about a row, beside its name.
pub fn badge(text: impl Into<gpui::SharedString>, color: gpui::Hsla) -> gpui::Div {
    div()
        .flex_none()
        .px_1p5()
        .rounded(px(4.))
        .text_xs()
        .text_color(color)
        .bg(color.opacity(0.12))
        .child(text.into())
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
    let (bg, fg) = (theme.muted, theme.muted_foreground);
    let in_text = size < px(24.);
    let radius = if in_text { px(4.) } else { px(6.) };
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
            .map(|d| if in_text { d.text_xs() } else { d.text_sm() })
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

#[cfg(test)]
mod tests {
    use super::has_words;

    #[test]
    fn words_can_be_in_any_text_and_order() {
        let words = |s: &str| -> Vec<String> { s.split(' ').map(str::to_owned).collect() };
        let texts = ["Fabric API", "fabric-api-0.1.jar"];
        assert!(has_words(&words("api fab"), &texts));
        assert!(has_words(&words("0.1"), &texts));
        assert!(has_words(&[], &texts));
        assert!(!has_words(&words("fabric sodium"), &texts));
        assert!(!has_words(&words("j"), &texts));
        assert!(has_words(&words("0.1.jar"), &texts));
    }
}
