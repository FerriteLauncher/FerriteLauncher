//! What is known about a crash of the game: its causes, each marked as
//! said by the crash or as a guess, and what to try, with the way there.

use ferrite_launcher::{
    CrashBasis, CrashCause, CrashExplanation, FixPlace, PackRuns, Profile, ProfileTab,
};
use gpui::{
    AnyElement, App, ClickEvent, InteractiveElement as _, IntoElement, ParentElement as _,
    SharedString, StatefulInteractiveElement as _, Styled as _, Window, div,
    prelude::FluentBuilder as _, px,
};
use gpui_component::button::{Button, ButtonVariants as _};
use gpui_component::{ActiveTheme as _, Icon, Sizable as _, StyledExt as _, h_flex, v_flex};
use gpui_kit_assets::IconName;

use crate::mod_icons::ModsOf;
use crate::strings as s;
use crate::widgets::help;

/// Causes shown; the mods check has them all.
const MAX_CAUSES: usize = 8;

pub type OnClick = Box<dyn Fn(&ClickEvent, &mut Window, &mut App)>;

/// `way_back` is the offer to undo an update of mods, when there was one.
/// `open` makes the button's action for a tab of the profile page, and
/// `find` is the one of "Find problem mod".
pub fn crash_panel(
    crash: &CrashExplanation,
    profile: &Profile,
    way_back: Option<AnyElement>,
    open: impl Fn(ProfileTab) -> OnClick,
    find: OnClick,
    cx: &App,
) -> impl IntoElement {
    let theme = cx.theme();
    let of = ModsOf::new(profile, PackRuns::Client);
    let certain = crash.is_certain();
    let title = match (certain, crash.causes.is_empty()) {
        (true, _) => s::CRASH_WHY,
        (false, false) => s::CRASH_MAYBE,
        (false, true) => s::CRASH_UNKNOWN,
    };
    let more = crash.causes.len().saturating_sub(MAX_CAUSES);
    let searchable = profile.loader.is_some();
    // One button stands out.
    let offered = way_back.is_some();

    v_flex()
        .gap_2()
        .p_3()
        .rounded(theme.radius)
        .border_1()
        .border_color(theme.border)
        .child(div().text_sm().font_medium().child(title))
        .when(!crash.causes.is_empty(), |d| {
            d.child(
                v_flex()
                    .id("crash-causes")
                    .gap_2()
                    .max_h(px(260.))
                    .overflow_y_scroll()
                    .children(
                        crash
                            .causes
                            .iter()
                            .take(MAX_CAUSES)
                            .map(|c| cause(c, &of, cx)),
                    )
                    .when(more > 0, |d| d.child(help(s::more_causes(more), cx))),
            )
        })
        // A cause that the crash tells holds the error itself.
        .when_some(crash.error_line().filter(|_| !certain), |d, error| {
            d.child(
                div()
                    .text_xs()
                    .text_color(theme.muted_foreground)
                    .child(error),
            )
        })
        .children(way_back)
        .child(
            h_flex()
                .flex_wrap()
                .gap_2()
                .children(tabs(&crash.causes).into_iter().enumerate().map(|(i, tab)| {
                    let label = match tab {
                        ProfileTab::Mods => s::OPEN_MODS,
                        _ => super::profile::tab_label(tab),
                    };
                    let button = Button::new(SharedString::from(format!("crash-{label}")))
                        .small()
                        .label(label)
                        .on_click(open(tab));
                    if i == 0 && certain && !offered {
                        button.primary()
                    } else {
                        button.outline()
                    }
                }))
                .when(searchable, |d| {
                    let button = Button::new("find-culprit")
                        .small()
                        .icon(Icon::new(IconName::Search))
                        .label(s::FIND_CULPRIT)
                        .on_click(find);
                    d.child(if certain || offered {
                        button.outline()
                    } else {
                        button.primary()
                    })
                })
                .when_some(crash.report.clone(), |d, path| {
                    d.child(
                        Button::new("crash-report")
                            .small()
                            .ghost()
                            .icon(Icon::new(IconName::FileText))
                            .label(s::OPEN_CRASH_REPORT)
                            .on_click(move |_, _, cx| cx.open_with_system(&path)),
                    )
                }),
        )
        .when(searchable && !certain, |d| {
            d.child(help(s::FIND_CULPRIT_HELP, cx))
        })
}

fn cause(cause: &CrashCause, of: &ModsOf, cx: &App) -> impl IntoElement {
    let theme = cx.theme();
    // The warning color is too light for text on its own tint.
    let (label, color, text) = match cause.basis {
        CrashBasis::Record => (s::CRASH_SAID, theme.danger, theme.danger),
        CrashBasis::Guess => (s::CRASH_GUESS, theme.warning, theme.foreground),
    };
    h_flex()
        .items_start()
        .gap_2()
        .child(
            div()
                .flex_none()
                .w(px(84.))
                .py_0p5()
                .rounded(theme.radius)
                .bg(color.opacity(0.12))
                .text_xs()
                .text_center()
                .text_color(text)
                .child(label),
        )
        .children(cause.who.as_ref().map(|m| {
            let icon = of.icon(m.file.clone().unwrap_or_else(|| m.name.clone()));
            let icon = icon.or_named(m.name.clone()).titled(m.name.clone());
            div().flex_none().mt(px(1.)).child(icon)
        }))
        .child(
            v_flex()
                .flex_1()
                .min_w_0()
                .gap_0p5()
                .child(div().text_sm().child(cause.message()))
                .children(cause.fixes.iter().map(|fix| {
                    div()
                        .text_xs()
                        .text_color(theme.muted_foreground)
                        .child(format!("• {}", fix.message()))
                })),
        )
}

/// The tabs where the fixes are made, those of the first causes first.
fn tabs(causes: &[CrashCause]) -> Vec<ProfileTab> {
    let mut out = Vec::new();
    for place in causes
        .iter()
        .flat_map(|c| &c.fixes)
        .filter_map(|f| f.place())
    {
        let tab = match place {
            FixPlace::Mods => ProfileTab::Mods,
            FixPlace::Versions => ProfileTab::Versions,
            FixPlace::JavaOptions => ProfileTab::Advanced,
        };
        if !out.contains(&tab) {
            out.push(tab);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use ferrite_launcher::{CauseKind, Fix};

    use super::*;

    #[test]
    fn the_way_to_the_first_fix_comes_first() {
        let cause = |fixes| CrashCause {
            basis: CrashBasis::Record,
            who: None,
            also: Vec::new(),
            what: CauseKind::OutOfMemory,
            fixes,
        };
        let update = Fix::Update { name: "A".into() };
        let causes = [
            cause(vec![Fix::MoreMemory, update.clone()]),
            cause(vec![update, Fix::GraphicsDriver]),
        ];
        assert_eq!(tabs(&causes), [ProfileTab::Versions, ProfileTab::Mods]);
        assert_eq!(tabs(&[cause(vec![Fix::FreeSpace])]), []);
    }
}
