//! A problem with its causes and, where one exists, the button that
//! fixes it.

use ferrite_app::{Hint, Problem};
use ferrite_launcher::Profile;
use gpui::{
    App, ClipboardItem, IntoElement, ParentElement as _, SharedString, Styled as _, div,
    prelude::FluentBuilder as _,
};
use gpui_component::button::{Button, ButtonVariants as _};
use gpui_component::{
    ActiveTheme as _, Icon, Sizable as _, StyledExt as _, WindowExt as _, h_flex, v_flex,
};
use gpui_kit_assets::IconName;

use super::shell::Route;
use crate::state::AppState;
use crate::strings as s;

/// `problem` as a panel. `id` keeps the buttons apart when several
/// problems show at once; `profile` is what an "Install" fix installs.
pub fn problem_panel(
    id: impl Into<SharedString>,
    problem: &Problem,
    profile: Option<&Profile>,
    cx: &App,
) -> impl IntoElement {
    let id: SharedString = id.into();
    let theme = cx.theme();
    let text = problem.full_text();
    let mut actions = h_flex().gap_2();
    let mut advice: Option<String> = None;
    match &problem.hint {
        Some(Hint::SignInAgain { .. }) => {
            actions = actions.child(nav_button(&id, s::HINT_SIGN_IN, Route::Accounts));
        }
        Some(Hint::ConfirmOwnership) => {
            actions = actions.child(nav_button(&id, s::HINT_CONFIRM_OWNERSHIP, Route::Accounts));
        }
        Some(Hint::AddAccount) => {
            actions = actions.child(nav_button(&id, s::HINT_ADD_ACCOUNT, Route::Accounts));
        }
        Some(Hint::SetCurseForgeKey) => {
            actions = actions.child(nav_button(&id, s::HINT_SETTINGS, Route::Settings));
        }
        Some(Hint::InstallFirst) => {
            if let Some(p) = profile.cloned() {
                actions = actions.child(
                    Button::new(SharedString::from(format!("{id}-install")))
                        .small()
                        .primary()
                        .label(s::HINT_INSTALL)
                        .on_click(move |_, _, cx| {
                            super::play::start_install(&p, cx);
                        }),
                );
            }
        }
        Some(Hint::OpenPage { url }) => {
            let url = url.clone();
            actions = actions.child(
                Button::new(SharedString::from(format!("{id}-page")))
                    .small()
                    .outline()
                    .icon(Icon::new(IconName::ExternalLink))
                    .label(s::HINT_OPEN_PAGE)
                    .on_click(move |_, _, cx| cx.open_url(&url)),
            );
        }
        Some(Hint::ChooseJava { major }) => advice = Some(s::hint_java(*major)),
        Some(Hint::AddRemote { remote }) => advice = Some(s::hint_remote(remote)),
        Some(Hint::ChooseLoader) => advice = Some(s::HINT_LOADER.to_owned()),
        Some(Hint::ChooseFolder) => advice = Some(s::HINT_FOLDER.to_owned()),
        Some(Hint::FixMods) => advice = Some(s::HINT_FIX_MODS.to_owned()),
        Some(Hint::AgreeToEula) => {
            if let Some(p) = profile.cloned() {
                actions = actions.child(
                    Button::new(SharedString::from(format!("{id}-eula")))
                        .small()
                        .primary()
                        .label(s::HINT_EULA)
                        .on_click(move |_, window, cx| {
                            super::server_tab::open_eula(&p, None, window, cx)
                        }),
                );
            }
        }
        None => {}
    }
    actions = actions.child(
        Button::new(SharedString::from(format!("{id}-copy")))
            .small()
            .ghost()
            .icon(Icon::new(IconName::Copy))
            .label(s::COPY)
            .on_click(move |_, _, cx| {
                cx.write_to_clipboard(ClipboardItem::new_string(text.clone()))
            }),
    );

    v_flex()
        .gap_1p5()
        .p_3()
        .rounded(theme.radius)
        .border_1()
        .border_color(theme.danger.opacity(0.5))
        .bg(theme.danger.opacity(0.08))
        .child(
            h_flex()
                .gap_2()
                .text_sm()
                .font_medium()
                .text_color(theme.danger)
                .items_start()
                .child(Icon::new(IconName::CircleAlert).small().mt_0p5())
                .child(div().flex_1().min_w_0().child(capitalized(&problem.title))),
        )
        .children(problem.causes.iter().map(|c| {
            div()
                .text_xs()
                .text_color(theme.muted_foreground)
                // Lines of a program's output, which marks places by columns.
                .when(c.contains('\n'), |d| {
                    d.font_family(theme.mono_font_family.clone())
                })
                .child(c.clone())
        }))
        .when_some(advice, |d, a| d.child(div().text_xs().child(a)))
        .child(actions)
}

fn nav_button(id: &SharedString, label: &'static str, route: Route) -> Button {
    Button::new(SharedString::from(format!("{id}-{label}")))
        .small()
        .primary()
        .label(label)
        .on_click(move |_, window, cx| {
            // A problem inside a dialog: the page it leads to is behind it.
            window.close_dialog(cx);
            AppState::navigate(route.clone(), cx)
        })
}

/// Core messages start in lower case, as error messages do; a panel
/// shows them as a sentence.
fn capitalized(text: &str) -> String {
    let mut chars = text.chars();
    match chars.next() {
        Some(first) => first.to_uppercase().chain(chars).collect(),
        None => String::new(),
    }
}
