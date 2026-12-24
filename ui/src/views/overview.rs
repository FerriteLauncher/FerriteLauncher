//! The All profiles page: every profile as a card, group by group.

use ferrite_launcher::{Profile, group_key, grouped};
use gpui::{
    App, AppContext as _, Context, Entity, InteractiveElement as _, IntoElement,
    ParentElement as _, Render, SharedString, StatefulInteractiveElement as _, Styled as _, Window,
    div, prelude::FluentBuilder as _, px,
};
use gpui_component::button::{Button, ButtonVariants as _};
use gpui_component::input::{Input, InputEvent, InputState};
use gpui_component::menu::{ContextMenuExt as _, DropdownMenu as _};
use gpui_component::{ActiveTheme as _, Icon, Sizable as _, StyledExt as _, h_flex, v_flex};
use gpui_kit_assets::IconName;

use super::groups::{self, DraggedProfile};
use super::shell::{Route, SIDEBAR_WIDTH, drop_target, profile_subtitle};
use crate::state::AppState;
use crate::strings as s;
use crate::widgets::picture_tile;

/// Space on the left and right of the page, and between two cards.
const MARGIN: f32 = 24.;
const GAP: f32 = 12.;
/// Cards are at least this wide; they share what is left of a row.
const MIN_CARD_WIDTH: f32 = 250.;

pub struct Overview {
    filter: Entity<InputState>,
}

impl Overview {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let profiles = AppState::get(cx).profiles.clone();
        cx.observe(&profiles, |_, _, cx| cx.notify()).detach();
        let filter = cx.new(|cx| InputState::new(window, cx).placeholder(s::FILTER_PROFILES));
        cx.subscribe(&filter, |_, _, e: &InputEvent, cx| {
            if matches!(e, InputEvent::Change) {
                cx.notify();
            }
        })
        .detach();
        Self { filter }
    }

    fn render_card(&self, p: &Profile, cx: &App) -> gpui::AnyElement {
        let theme = cx.theme();
        let (id, for_menu) = (p.id.clone(), p.id.clone());
        let dragged = DraggedProfile {
            id: p.id.clone(),
            name: p.name.clone().into(),
        };
        let played = match p.last_played {
            Some(t) => s::last_played(&s::ago(t, ferrite_accounts::auth::now_unix())),
            None => s::NEVER_PLAYED.to_owned(),
        };
        let muted = theme.muted_foreground;
        v_flex()
            .id(SharedString::from(format!("card-{}", p.id)))
            .w_full()
            .p_3()
            .gap_3()
            .rounded(theme.radius)
            .border_1()
            .border_color(theme.border)
            .cursor_pointer()
            .hover(|d| d.bg(theme.secondary))
            .child(
                h_flex()
                    .gap_3()
                    .child(picture_tile(None, &p.name, px(36.), cx))
                    .child(
                        v_flex()
                            .flex_1()
                            .min_w_0()
                            .child(
                                div()
                                    .text_sm()
                                    .font_medium()
                                    .truncate()
                                    .child(p.name.clone()),
                            )
                            .child(
                                div()
                                    .text_xs()
                                    .text_color(muted)
                                    .truncate()
                                    .child(profile_subtitle(p)),
                            ),
                    ),
            )
            .child(div().text_xs().text_color(muted).truncate().child(played))
            .on_click(move |_, _, cx| AppState::navigate(Route::Profile(id.clone()), cx))
            .on_drag(dragged, |dragged, _, _, cx| cx.new(|_| dragged.clone()))
            .context_menu(move |menu, _, cx| groups::group_menu(&for_menu, menu, cx))
            .into_any_element()
    }

    /// The cards of one group (`None`: of the profiles in no group). A
    /// profile dropped on them goes into it.
    fn render_section(
        &self,
        group: Option<&str>,
        titled: bool,
        profiles: &[&Profile],
        columns: u16,
        cx: &App,
    ) -> gpui::AnyElement {
        let cards = profiles
            .iter()
            .map(|p| div().min_w_0().child(self.render_card(p, cx)));
        let section = v_flex()
            .gap_2()
            .when(titled, |d| {
                d.child(section_title(group, profiles.len(), cx))
            })
            .child(div().grid().grid_cols(columns).gap(px(GAP)).children(cards));
        drop_target(section, group.map(str::to_owned), cx).into_any_element()
    }
}

fn section_title(group: Option<&str>, count: usize, cx: &App) -> impl IntoElement {
    let theme = cx.theme();
    h_flex()
        .h(px(24.))
        .gap_2()
        .text_sm()
        .child(
            div()
                .min_w_0()
                .truncate()
                .font_semibold()
                .child(group.unwrap_or(s::NO_GROUP).to_owned()),
        )
        .child(
            div()
                .text_color(theme.muted_foreground)
                .child(count.to_string()),
        )
        .when_some(group.map(str::to_owned), |d, group| {
            let key = group_key(&group);
            d.child(
                Button::new(SharedString::from(format!("section-menu-{key}")))
                    .ghost()
                    .xsmall()
                    .icon(Icon::new(IconName::Ellipsis))
                    .dropdown_menu(move |menu, _, _| groups::manage_menu(&group, menu)),
            )
        })
}

impl Render for Overview {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let model = AppState::get(cx).profiles.read(cx);
        let query = self.filter.read(cx).value();
        let mut shown: Vec<&Profile> = model
            .profiles
            .iter()
            .filter(|p| matches(p, &query))
            .collect();
        // By name, not by when they were played as in the sidebar: a card
        // must not move from under the pointer when a game starts or ends.
        shown.sort_by_cached_key(|p| p.name.to_lowercase());
        let columns = columns(f32::from(window.viewport_size().width) - SIDEBAR_WIDTH);
        let has_groups = model.profiles.iter().any(|p| p.group.is_some());
        let sorted = grouped(shown.iter().copied());

        let mut sections = v_flex().gap_5();
        if !sorted.ungrouped.is_empty() {
            sections = sections.child(self.render_section(
                None,
                has_groups,
                &sorted.ungrouped,
                columns,
                cx,
            ));
        }
        for g in &sorted.groups {
            sections =
                sections.child(self.render_section(Some(&g.name), true, &g.profiles, columns, cx));
        }
        let theme = cx.theme();
        if shown.is_empty() {
            sections = sections.child(
                div()
                    .text_sm()
                    .text_color(theme.muted_foreground)
                    .child(s::no_profile_matches(query.trim())),
            );
        }

        v_flex()
            .size_full()
            .child(
                h_flex()
                    .px(px(MARGIN))
                    .pt_5()
                    .pb_4()
                    .gap_3()
                    .child(
                        div()
                            .text_2xl()
                            .font_semibold()
                            .whitespace_nowrap()
                            .child(s::ALL_PROFILES),
                    )
                    .child(
                        div()
                            .flex_1()
                            .text_color(theme.muted_foreground)
                            .child(s::shown_of(shown.len(), model.profiles.len())),
                    )
                    .child(
                        div().w(px(220.)).flex_shrink_1().child(
                            Input::new(&self.filter)
                                .prefix(
                                    Icon::new(IconName::Search)
                                        .small()
                                        .text_color(theme.muted_foreground),
                                )
                                .cleanable(true),
                        ),
                    ),
            )
            .child(
                div()
                    .id("overview-scroll")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .px(px(MARGIN))
                    .pb_5()
                    .child(sections),
            )
    }
}

/// How many cards fit next to each other on a page this wide.
fn columns(page_width: f32) -> u16 {
    let cards = (page_width - 2. * MARGIN + GAP) / (MIN_CARD_WIDTH + GAP);
    (cards as u16).max(1)
}

/// Whether every word of `query` is in the profile's name, its group, its
/// Minecraft version or its loader.
fn matches(p: &Profile, query: &str) -> bool {
    let group = p.group.as_deref().unwrap_or_default();
    let text = format!("{}\n{group}\n{}", p.name, profile_subtitle(p)).to_lowercase();
    query
        .to_lowercase()
        .split_whitespace()
        .all(|word| text.contains(word))
}

#[cfg(test)]
mod tests {
    use ferrite_launcher::{LoaderSetting, ModLoader};

    use super::*;

    #[test]
    fn every_word_has_to_match() {
        let mut p = Profile::new("p", "Survival 友達", "1.21.1");
        p.group = Some("Friends server".into());
        p.loader = Some(LoaderSetting {
            kind: ModLoader::Fabric,
            version: None,
        });
        for query in ["", "  ", "surv", "FABRIC 1.21", "友達", "friends surv"] {
            assert!(matches(&p, query), "{query:?}");
        }
        for query in ["neoforge", "surv 1.20", "vanilla"] {
            assert!(!matches(&p, query), "{query:?}");
        }
    }

    #[test]
    fn a_row_has_as_many_cards_as_fit() {
        assert_eq!(columns(0.), 1);
        // The smallest window, the one Ferrite starts with, and a wide one.
        assert_eq!(columns(820. - SIDEBAR_WIDTH), 2);
        assert_eq!(columns(1100. - SIDEBAR_WIDTH), 3);
        assert_eq!(columns(1920. - SIDEBAR_WIDTH), 6);
    }
}
