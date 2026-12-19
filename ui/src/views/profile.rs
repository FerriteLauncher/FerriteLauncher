//! The page of one profile: header with the Play button, and its tabs.

use gpui::{
    Context, IntoElement, ParentElement as _, Render, Styled as _, Window, div,
    prelude::FluentBuilder as _, px,
};
use gpui_component::button::{Button, ButtonVariants as _};
use gpui_component::tab::{Tab, TabBar};
use gpui_component::{
    ActiveTheme as _, Disableable as _, Icon, Sizable as _, StyledExt as _, h_flex, v_flex,
};
use gpui_kit_assets::IconName;

use super::shell::profile_subtitle;
use crate::state::AppState;
use crate::strings as s;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProfileTab {
    Play,
    Mods,
    ResourcePacks,
    Shaders,
    Versions,
    Advanced,
    History,
}

impl ProfileTab {
    pub const ALL: [ProfileTab; 7] = [
        ProfileTab::Play,
        ProfileTab::Mods,
        ProfileTab::ResourcePacks,
        ProfileTab::Shaders,
        ProfileTab::Versions,
        ProfileTab::Advanced,
        ProfileTab::History,
    ];

    pub fn label(self) -> &'static str {
        match self {
            ProfileTab::Play => s::TAB_PLAY,
            ProfileTab::Mods => s::TAB_MODS,
            ProfileTab::ResourcePacks => s::TAB_RESOURCE_PACKS,
            ProfileTab::Shaders => s::TAB_SHADERS,
            ProfileTab::Versions => s::TAB_VERSIONS,
            ProfileTab::Advanced => s::TAB_ADVANCED,
            ProfileTab::History => s::TAB_HISTORY,
        }
    }
}

pub struct ProfileView {
    id: String,
    tab: ProfileTab,
}

impl ProfileView {
    pub fn new(id: String, _window: &mut Window, cx: &mut Context<Self>) -> Self {
        let profiles = AppState::get(cx).profiles.clone();
        cx.observe(&profiles, |_, _, cx| cx.notify()).detach();
        Self {
            id,
            tab: ProfileTab::Play,
        }
    }
}

impl Render for ProfileView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme().clone();
        let Some(profile) = AppState::get(cx).profiles.read(cx).get(&self.id).cloned() else {
            return div().into_any_element();
        };
        let played = match profile.last_played {
            Some(t) => s::last_played(&s::ago(t, ferrite_auth::now_unix())),
            None => s::NEVER_PLAYED.to_owned(),
        };
        let selected = ProfileTab::ALL
            .iter()
            .position(|t| *t == self.tab)
            .unwrap_or(0);

        let header = h_flex()
            .px_6()
            .pt_5()
            .pb_3()
            .gap_4()
            .child(
                v_flex()
                    .flex_1()
                    .min_w_0()
                    .gap_1()
                    .child(
                        div()
                            .text_2xl()
                            .font_semibold()
                            .truncate()
                            .child(profile.name.clone()),
                    )
                    .child(
                        div()
                            .text_sm()
                            .text_color(theme.muted_foreground)
                            .child(format!("{} · {played}", profile_subtitle(&profile))),
                    ),
            )
            .child(
                Button::new("play")
                    .primary()
                    .large()
                    .icon(Icon::new(IconName::Play))
                    .label(s::PLAY)
                    .disabled(true)
                    .min_w(px(132.)),
            );

        let tabs = TabBar::new("profile-tabs")
            .underline()
            .px_4()
            .selected_index(selected)
            .children(ProfileTab::ALL.iter().map(|t| Tab::new().label(t.label())))
            .on_click(cx.listener(|this, index: &usize, _, cx| {
                this.tab = ProfileTab::ALL[*index];
                cx.notify();
            }));

        v_flex()
            .size_full()
            .child(header)
            .child(tabs)
            .child(div().flex_1().min_h_0().p_6().when(true, |d| {
                d.child(
                    div()
                        .text_sm()
                        .text_color(theme.muted_foreground)
                        .child(s::NOT_YET),
                )
            }))
            .into_any_element()
    }
}
