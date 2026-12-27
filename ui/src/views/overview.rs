//! The All profiles page: every profile as a card, group by group.

use std::collections::HashMap;

use ferrite_app::flows::mods;
use ferrite_launcher::{Profile, group_key, grouped_in};
use gpui::{
    App, AppContext as _, Context, Entity, InteractiveElement as _, IntoElement,
    ParentElement as _, Render, SharedString, StatefulInteractiveElement as _, Styled as _, Task,
    Window, div, prelude::FluentBuilder as _, px,
};
use gpui_component::button::{Button, ButtonVariants as _};
use gpui_component::input::{Input, InputEvent, InputState};
use gpui_component::menu::{ContextMenuExt as _, DropdownMenu as _};
use gpui_component::{
    ActiveTheme as _, Disableable as _, Icon, Sizable as _, StyledExt as _, h_flex, v_flex,
};
use gpui_kit_assets::IconName;

use super::add_files;
use super::carry;
use super::groups;
use super::play::{stop_button, stop_or_cancel};
use super::profile_icon::profile_icon;
use super::reorder::{self, Along, EdgeScroll, Slots};
use super::shell::{Route, SIDEBAR_WIDTH, profile_subtitle};
use crate::background;
use crate::models::jobs::{Job, JobState};
use crate::models::profiles::List;
use crate::state::AppState;
use crate::strings as s;

/// Space on the left and right of the page, and between two cards.
const MARGIN: f32 = 24.;
const GAP: f32 = 12.;
/// Cards are at least this wide; they share what is left of a row.
const MIN_CARD_WIDTH: f32 = 250.;

pub struct Overview {
    filter: Entity<InputState>,
    /// How many mods the profiles with a mod loader have, by id.
    mods: HashMap<String, usize>,
    counting: Option<Task<()>>,
    jobs_running: usize,
    edges: EdgeScroll,
}

impl Overview {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let profiles = AppState::get(cx).profiles.clone();
        let jobs = AppState::jobs(cx);
        cx.observe(&profiles, |this, _, cx| {
            this.count_mods(cx);
            cx.notify();
        })
        .detach();
        cx.observe(&jobs, |this, jobs, cx| {
            // One that ended may have changed the mods of its profile.
            let running = jobs.read(cx).running(cx).count();
            if running < std::mem::replace(&mut this.jobs_running, running) {
                this.count_mods(cx);
            }
            cx.notify();
        })
        .detach();
        let filter = cx.new(|cx| InputState::new(window, cx).placeholder(s::FILTER_PROFILES));
        cx.subscribe(&filter, |_, _, e: &InputEvent, cx| {
            if matches!(e, InputEvent::Change) {
                cx.notify();
            }
        })
        .detach();
        let mut this = Self {
            filter,
            mods: HashMap::new(),
            counting: None,
            jobs_running: jobs.read(cx).running(cx).count(),
            edges: EdgeScroll::default(),
        };
        this.count_mods(cx);
        this
    }

    /// Count the mods of every profile again, on a worker thread.
    pub fn count_mods(&mut self, cx: &mut Context<Self>) {
        let state = AppState::get(cx);
        let services = state.services.clone();
        let profiles = state.profiles.read(cx).profiles.clone();
        let work = background::run(move || {
            let count = |p: &Profile| {
                let mods = services.launcher_for(p).mods(p).ok()?;
                let list = mods::installed(&mods).ok()?;
                Some(list.rows.len() + list.untracked.len())
            };
            profiles
                .iter()
                .filter(|p| p.loader.is_some() && p.folder.problem.is_none())
                .filter_map(|p| Some((p.id.clone(), count(p)?)))
                .collect()
        });
        self.counting = Some(cx.spawn(async move |this, cx| {
            if let Ok(mods) = work.await {
                this.update(cx, |this, cx| {
                    this.mods = mods;
                    cx.notify();
                })
                .ok();
            }
        }));
    }

    fn render_card(&self, p: &Profile, cx: &App) -> gpui::AnyElement {
        let theme = cx.theme();
        let (id, for_menu) = (p.id.clone(), p.id.clone());
        let jobs = AppState::get(cx).jobs.read(cx);
        let launch = jobs.newest_launch(&p.id, cx);
        let (status, color) = match status(p, launch.as_ref().map(|j| j.read(cx))) {
            Status::Idle(text) => (text, theme.muted_foreground),
            Status::Busy(text) => (text, theme.link),
            Status::Failed => (s::LAST_START_FAILED.to_owned(), theme.danger),
            Status::NoFolder => (s::FOLDER_SIDEBAR.to_owned(), theme.warning),
        };
        let mut subtitle = match &p.loader {
            None => profile_subtitle(p),
            // Which version of the loader it is matters less here than room
            // for the mods.
            Some(loader) => format!("{} · {}", p.version, loader.kind.name()),
        };
        if let Some(n) = self.mods.get(&p.id) {
            subtitle.push_str(&format!(" · {}", s::mods_count(*n)));
        }
        let muted = theme.muted_foreground;
        let card = v_flex()
            .id(SharedString::from(format!("card-{}", p.id)))
            .debug_selector(|| format!("card-{}", p.id))
            .size_full()
            .justify_between()
            .p_3()
            .gap_3()
            .rounded(theme.radius)
            .border_1()
            .border_color(theme.border)
            .cursor_pointer()
            .hover(|d| d.bg(theme.secondary))
            .child(
                h_flex().gap_3().child(profile_icon(p, px(36.), cx)).child(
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
                        .child(div().text_xs().text_color(muted).truncate().child(subtitle)),
                ),
            )
            .child(
                h_flex()
                    .gap_2()
                    .child(
                        v_flex()
                            .flex_1()
                            .min_w_0()
                            .text_xs()
                            .child(div().text_color(color).truncate().child(status))
                            .when(p.play_time.is_some(), |d| {
                                d.child(
                                    div()
                                        .text_color(muted)
                                        .truncate()
                                        .child(s::time_played(&p.play_time.to_string())),
                                )
                            }),
                    )
                    .child(play_button(p, launch, cx)),
            )
            .on_click(move |_, _, cx| AppState::navigate(Route::Profile(id.clone()), cx));
        let card = carry::takes_copies(add_files::takes_files(card, p, cx), p, cx);
        reorder::draggable(card, p)
            .context_menu(move |menu, window, cx| groups::profile_menu(&for_menu, menu, window, cx))
            .into_any_element()
    }

    /// The cards of one group (`None`: of the profiles in no group). A
    /// profile dropped on its title goes into it, and one that is dropped
    /// between two cards goes there.
    fn render_section(
        &self,
        group: Option<&str>,
        titled: bool,
        profiles: &[&Profile],
        columns: u16,
        cx: &App,
    ) -> gpui::AnyElement {
        let slots = Slots {
            list: List::Cards,
            profiles,
            along: match columns {
                1 => Along::Down,
                _ => Along::Across,
            },
            gap: GAP,
        };
        let cards = profiles
            .iter()
            .enumerate()
            .map(|(ix, p)| slots.around(ix, self.render_card(p, cx), cx).min_w_0());
        let in_last_row = profiles.len() as u16 % columns;
        v_flex()
            .gap_2()
            .when(titled, |d| d.child(section_title(group, &slots, cx)))
            .child(
                div()
                    .grid()
                    .grid_cols(columns)
                    .gap(px(GAP))
                    .children(cards)
                    .when(in_last_row > 0, |d| {
                        let space = div().col_span(columns - in_last_row);
                        d.child(slots.rest(space, cx))
                    }),
            )
            .into_any_element()
    }
}

/// What a card says below the profile's name.
#[derive(Debug, PartialEq, Eq)]
enum Status {
    /// When it was last played.
    Idle(String),
    /// What its launch, install or search for problem mods does now.
    Busy(String),
    Failed,
    /// Its page has to be told which folder is its game folder first.
    NoFolder,
}

fn status(p: &Profile, launch: Option<&Job>) -> Status {
    match launch {
        Some(job) if job.is_running() => {
            let stage = match job.progress.stage.as_str() {
                "" => s::PREPARING.to_owned(),
                stage => stage.to_owned(),
            };
            // The number first: a card may have no room for all of the stage.
            Status::Busy(match job.progress.fraction() {
                Some(f) if !job.game_running => format!("{:.0}% · {stage}", f * 100.0),
                _ => stage,
            })
        }
        _ if p.folder.problem.is_some() => Status::NoFolder,
        Some(job) if matches!(job.state, JobState::Failed(_)) => Status::Failed,
        _ => Status::Idle(match p.last_played {
            Some(t) => s::last_played(&s::ago(t, ferrite_accounts::auth::now_unix())),
            None => s::NEVER_PLAYED.to_owned(),
        }),
    }
}

/// Play, or while a launch runs what ends it.
fn play_button(p: &Profile, launch: Option<Entity<Job>>, cx: &App) -> Button {
    let button = Button::new(SharedString::from(format!("play-{}", p.id))).small();
    let id = p.id.clone();
    match launch.filter(|j| j.read(cx).is_running()) {
        Some(job) => {
            let (icon, label, ends_game) = stop_button(job.read(cx));
            button
                .map(|b| if ends_game { b.danger() } else { b.outline() })
                .icon(Icon::new(icon))
                .label(label)
                .on_click(move |_, _, cx| {
                    cx.stop_propagation();
                    stop_or_cancel(&job, cx)
                })
        }
        None => button
            .outline()
            .icon(Icon::new(IconName::Play))
            .label(s::PLAY)
            .disabled(p.folder.problem.is_some())
            .on_click(move |_, window, cx| {
                cx.stop_propagation();
                AppState::play(&id, window, cx)
            }),
    }
}

fn section_title(group: Option<&str>, slots: &Slots, cx: &App) -> gpui::AnyElement {
    let theme = cx.theme();
    let title = h_flex()
        .h(px(28.))
        // The names are in line with the cards.
        .mx(px(-9.))
        .px_2()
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
                .child(slots.profiles.len().to_string()),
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
        });
    let title = reorder::onto_group(title, group.map(str::to_owned), slots, cx);
    let Some(group) = group.map(str::to_owned) else {
        return title.into_any_element();
    };
    let key = group_key(&group);
    let title = title
        .id(SharedString::from(format!("section-{key}")))
        .debug_selector(|| format!("section-{key}"));
    reorder::draggable_group(title, &group, slots.list)
        .context_menu(move |menu, _, _| groups::manage_menu(&group, menu))
        .into_any_element()
}

impl Render for Overview {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let model = AppState::get(cx).profiles.read(cx);
        let query = self.filter.read(cx).value();
        let mut shown = model.cards();
        shown.retain(|p| matches(p, &query));
        let columns = columns(f32::from(window.viewport_size().width) - SIDEBAR_WIDTH);
        let has_groups = model.profiles.iter().any(|p| p.group.is_some());
        let sorted = grouped_in(shown.iter().copied(), model.order.as_ref());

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
                    .pb_3()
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
                self.edges
                    .on(div().id("overview-scroll").overflow_y_scroll())
                    .flex_1()
                    .min_h_0()
                    .px(px(MARGIN))
                    .pt_1()
                    .pb_5()
                    .child(sections)
                    .context_menu(|menu, _, cx| groups::list_menu(menu, cx)),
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
    use ferrite_app::Problem;
    use ferrite_app::jobs::CancelToken;
    use ferrite_launcher::{LoaderSetting, ModLoader};
    use gpui::TestAppContext;

    use super::*;
    use crate::models::jobs::{JobKind, JobSpec, JobsModel, Reporter};

    #[gpui::test]
    fn a_card_tells_what_the_newest_launch_does(cx: &mut TestAppContext) {
        cx.executor().allow_parking();
        let mut p = Profile::new("p", "P", "1.21.1");
        assert_eq!(status(&p, None), Status::Idle(s::NEVER_PLAYED.into()));
        p.last_played = Some(1);
        assert!(matches!(status(&p, None), Status::Idle(t) if t.starts_with("Last played")));

        let jobs = cx.new(|_| JobsModel::default());
        let mut start = |kind, profile: &str| {
            let spec = JobSpec {
                kind,
                title: "test".into(),
                profile: Some(profile.into()),
                stop: Some(CancelToken::new()),
            };
            jobs.update(cx, |m, cx| {
                m.start(
                    spec,
                    |_: &Reporter<()>| (),
                    |_, _| {},
                    |_, _, _| JobState::Succeeded,
                    cx,
                )
            })
        };
        let launch = start(JobKind::Play, "p");
        start(JobKind::Server, "p");
        start(JobKind::Play, "other");
        let newest = jobs.read_with(cx, |m, cx| m.newest_launch("p", cx));
        assert_eq!(newest, Some(launch.clone()));

        launch.update(cx, |job, _| {
            let busy = |job: &Job| match status(&p, Some(job)) {
                Status::Busy(text) => text,
                other => panic!("{other:?}"),
            };
            job.state = JobState::Running;
            assert_eq!(busy(job), s::PREPARING);
            assert_eq!(stop_button(job).1, s::CANCEL);
            job.progress.stage("Downloading");
            (job.progress.done, job.progress.total) = (1, 4);
            assert_eq!(busy(job), "25% · Downloading");
            job.game_running = true;
            assert_eq!(busy(job), "Downloading");
            assert_eq!(stop_button(job).1, s::STOP);
            job.state = JobState::Failed(Problem::new("no"));
            assert_eq!(status(&p, Some(job)), Status::Failed);
            job.state = JobState::Succeeded;
            assert!(matches!(status(&p, Some(job)), Status::Idle(_)));
        });
    }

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
