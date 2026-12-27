//! The window layout: title bar, sidebar with the profiles, the page of
//! the current route, and the status bar.

use std::collections::HashMap;

use ferrite_launcher::{Profile, ProfileTab, grouped_in};
use gpui::{
    App, AppContext as _, Context, Entity, ExternalPaths, InteractiveElement as _, IntoElement,
    ParentElement as _, Render, SharedString, StatefulInteractiveElement as _, Styled as _,
    Subscription, Window, div, img, prelude::FluentBuilder as _, px,
};
use gpui_component::button::{Button, ButtonVariants as _};
use gpui_component::menu::ContextMenuExt as _;
use gpui_component::notification::Notification;
use gpui_component::{
    ActiveTheme as _, Icon, Sizable as _, StyledExt as _, TitleBar, WindowExt as _, h_flex, v_flex,
};
use gpui_kit_assets::IconName;

use super::accounts::{self, AccountsView};
use super::add_files;
use super::add_profile::{self, Way};
use super::appearance::AppearanceView;
use super::carry;
use super::groups;
use super::jobs::JobsPanel;
use super::overview::Overview;
use super::profile::ProfileView;
use super::profile_icon::profile_icon;
use super::reorder::{self, Along, EdgeScroll, Slots};
use super::settings::SettingsView;
use super::template_edit::TemplateView;
use super::templates::{self, TemplatesPage};
use crate::assets;
use crate::main_window;
use crate::models::downloads::FilesPlaced;
use crate::models::jobs::{Job, JobKind, JobState, JobsModel};
use crate::models::profiles::List;
use crate::state::AppState;
use crate::strings as s;
use crate::widgets::nav_item;

pub const SIDEBAR_WIDTH: f32 = 248.;
/// Space between two profiles in the sidebar.
const ROW_GAP: f32 = 2.;

/// What the main area shows.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Route {
    /// The first profile once they are loaded (or the empty state).
    Home,
    /// Every profile as a card.
    Overview,
    Profile(String),
    Settings,
    Accounts,
    /// The skin and cape of the account with this id.
    Appearance(String),
    /// The list of profile templates.
    Templates,
    /// The template with this id.
    Template(String),
}

pub struct Shell {
    route: Route,
    overview: Option<Entity<Overview>>,
    profile_views: HashMap<String, Entity<ProfileView>>,
    settings_view: Option<Entity<SettingsView>>,
    accounts_view: Option<Entity<AccountsView>>,
    appearance_view: Option<Entity<AppearanceView>>,
    templates_page: Option<Entity<TemplatesPage>>,
    template_views: HashMap<String, Entity<TemplateView>>,
    /// The last word about each profile whose modpack got files while the
    /// window was not in use.
    placed_while_away: HashMap<String, FilesPlaced>,
    /// Of the list of profiles in the sidebar.
    edges: EdgeScroll,
    _escape: Subscription,
}

/// Say that files of a modpack arrived. The user is likely looking at
/// their browser, so it stays until they are back.
fn tell_placed(placed: &FilesPlaced, window: &mut Window, cx: &mut App) {
    let note = Notification::success(s::files_placed(&placed.files, placed.left))
        .id1::<FilesPlaced>(SharedString::from(placed.profile.clone()))
        .title(placed.name.clone())
        .autohide(window.is_window_active());
    window.push_notification(note, cx);
}

impl Shell {
    pub fn new(route: Route, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let state = AppState::get(cx);
        let (profiles, accounts, jobs) = (
            state.profiles.clone(),
            state.accounts.clone(),
            state.jobs.clone(),
        );
        cx.observe(&profiles, |this, profiles, cx| {
            // Drop views of profiles that are gone.
            let ids: Vec<String> = profiles
                .read(cx)
                .profiles
                .iter()
                .map(|p| p.id.clone())
                .collect();
            this.profile_views.retain(|id, _| ids.contains(id));
            if let Route::Profile(id) = &this.route
                && profiles.read(cx).loaded
                && !ids.contains(id)
            {
                this.show(Route::Home, cx);
            }
            cx.notify();
        })
        .detach();
        cx.observe(&accounts, |_, _, cx| cx.notify()).detach();
        cx.observe(&jobs, |_, _, cx| cx.notify()).detach();
        cx.subscribe_in(
            &AppState::downloads(cx),
            window,
            |this, downloads, placed: &FilesPlaced, window, cx| {
                if downloads.read(cx).is_shown(&placed.profile) {
                    return;
                }
                tell_placed(placed, window, cx);
                if !window.is_window_active() {
                    this.placed_while_away
                        .insert(placed.profile.clone(), placed.clone());
                }
            },
        )
        .detach();
        // Changes made with the `ferrite` command meanwhile show up when
        // the window is used again.
        cx.observe_window_activation(window, |this, window, cx| {
            if window.is_window_active() {
                AppState::reload_from_disk(cx);
                // From now on these go away by themselves.
                for (_, placed) in this.placed_while_away.drain() {
                    tell_placed(&placed, window, cx);
                }
            }
        })
        .detach();
        cx.observe_window_appearance(window, |_, window, cx| {
            let setting = AppState::get(cx).settings.theme;
            crate::theme::apply(setting, Some(window), cx);
        })
        .detach();
        Self {
            route,
            overview: None,
            profile_views: HashMap::new(),
            settings_view: None,
            accounts_view: None,
            appearance_view: None,
            templates_page: None,
            template_views: HashMap::new(),
            placed_while_away: HashMap::new(),
            edges: EdgeScroll::default(),
            _escape: reorder::escape_ends_drag(cx),
        }
    }

    /// What the main area shows.
    pub fn route(&self) -> &Route {
        &self.route
    }

    pub fn navigate(&mut self, route: Route, cx: &mut Context<Self>) {
        if let Route::Profile(id) = &route {
            let profiles = AppState::get(cx).profiles.clone();
            profiles.update(cx, |m, cx| m.select(id, cx));
        }
        // The skin page reads the account again each time it opens.
        if matches!(route, Route::Appearance(_)) {
            self.appearance_view = None;
        }
        // A template's page starts from the saved template each time.
        if let Route::Template(id) = &route
            && self.route != route
        {
            self.template_views.remove(id);
        }
        self.show(route, cx);
        cx.notify();
    }

    /// Start the profile `id`, as Play on its page does: its page shows,
    /// unless the profile says not to go to the Log tab.
    pub fn play(&mut self, id: &str, window: &mut Window, cx: &mut Context<Self>) {
        let Some(shows_log) = AppState::get(cx)
            .profiles
            .read(cx)
            .get(id)
            .map(|p| p.log_on_play)
        else {
            return;
        };
        let view = self.profile_view(id, window, cx);
        view.update(cx, |v, cx| v.play(None, window, cx));
        if shows_log {
            self.navigate(Route::Profile(id.to_owned()), cx);
        }
    }

    /// The profile whose page shows, and the tab of that.
    pub fn tab(&self, cx: &App) -> Option<(String, ProfileTab)> {
        let id = &self.current_profile(cx)?.id;
        let view = self.profile_views.get(id)?;
        Some((id.clone(), view.read(cx).tab()))
    }

    /// Show what became of `job` in a window that opened for it.
    pub fn show_job(job: &Entity<Job>, window: &mut Window, cx: &mut App) {
        let (kind, profile, title, state) = {
            let job = job.read(cx);
            let (profile, title) = (job.profile.clone(), job.title.clone());
            (job.kind, profile, title, job.state.clone())
        };
        let tab = match kind {
            JobKind::Play | JobKind::Install => Some(ProfileTab::Log),
            JobKind::Server => Some(ProfileTab::Server),
            JobKind::Culprit => Some(ProfileTab::Mods),
            _ => None,
        };
        let shell = AppState::get(cx).shell.as_ref().and_then(|s| s.upgrade());
        if let (Some(shell), Some(tab), Some(id)) = (shell, tab, profile) {
            let id = id.strip_prefix("server:").unwrap_or(&id).to_owned();
            shell.update(cx, |shell, cx| {
                shell.show_tab(&id, tab, window, cx);
            });
        } else if let JobState::Failed(problem) = state {
            // The tabs above say it themselves.
            let note = Notification::error(problem.full_text())
                .title(title)
                .autohide(false);
            window.push_notification(note, cx);
        }
    }

    /// Whether the main area shows the page of the profile `id`.
    pub fn shows_profile(&self, id: &str, cx: &App) -> bool {
        self.current_profile(cx).is_some_and(|p| p.id == id)
    }

    /// Set the route, and tell a profile's page when that opens it. (A
    /// page that was not built yet starts opened.)
    fn show(&mut self, route: Route, cx: &mut Context<Self>) {
        let before = self.current_profile(cx).map(|p| p.id.clone());
        self.route = route;
        let now = self.current_profile(cx).map(|p| p.id.clone());
        if now != before
            && let Some(view) = now.and_then(|id| self.profile_views.get(&id))
        {
            view.update(cx, |v, cx| v.opened(cx));
        }
        if self.route == Route::Overview
            && let Some(view) = &self.overview
        {
            view.update(cx, |v, cx| v.count_mods(cx));
        }
    }

    /// The profile the main area shows, if any.
    fn current_profile<'a>(&self, cx: &'a App) -> Option<&'a Profile> {
        let model = AppState::get(cx).profiles.read(cx);
        match &self.route {
            Route::Profile(id) => model.get(id),
            Route::Home => model
                .selected
                .as_deref()
                .and_then(|id| model.get(id))
                .or_else(|| model.profiles.first()),
            Route::Overview
            | Route::Settings
            | Route::Accounts
            | Route::Appearance(_)
            | Route::Templates
            | Route::Template(_) => None,
        }
    }

    pub fn show_tab(
        &mut self,
        id: &str,
        tab: ProfileTab,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.navigate(Route::Profile(id.to_owned()), cx);
        let view = self.profile_view(id, window, cx);
        view.update(cx, |v, cx| v.show_tab(tab, cx));
    }

    pub fn shows_tab(&self, id: &str, tab: ProfileTab, cx: &App) -> bool {
        let view = self.profile_views.get(id);
        self.shows_profile(id, cx) && view.is_some_and(|v| v.read(cx).tab() == tab)
    }

    fn profile_view(
        &mut self,
        id: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Entity<ProfileView> {
        if let Some(v) = self.profile_views.get(id) {
            return v.clone();
        }
        let id_owned = id.to_owned();
        let view = cx.new(|cx| ProfileView::new(id_owned, window, cx));
        self.profile_views.insert(id.to_owned(), view.clone());
        view
    }

    fn render_sidebar(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        let state = AppState::get(cx);
        let model = state.profiles.read(cx);
        let current = self.current_profile(cx).map(|p| p.id.clone());
        let on_overview = self.route == Route::Overview;
        let on_settings = self.route == Route::Settings;
        let on_accounts = matches!(self.route, Route::Accounts | Route::Appearance(_));
        let on_templates = matches!(self.route, Route::Templates | Route::Template(_));

        let mut list = self
            .edges
            .on(v_flex().id("profile-list").overflow_y_scroll())
            // Room for the lines above the first and below the last one.
            .py(px(ROW_GAP))
            .gap(px(ROW_GAP))
            .flex_1()
            .min_h_0();
        if !model.loaded {
            list = list.child(
                div()
                    .px_3()
                    .py_2()
                    .text_sm()
                    .text_color(theme.muted_foreground)
                    .child(s::LOADING),
            );
        }
        let on_profile = !on_overview && !on_settings && !on_accounts && !on_templates;
        let is_active = |p: &Profile| on_profile && current.as_deref() == Some(p.id.as_str());
        let grouped = grouped_in(&model.profiles, model.order.as_ref());
        let slots = |profiles| Slots {
            list: List::Sidebar,
            profiles,
            along: Along::Down,
            gap: ROW_GAP,
        };
        let ungrouped = slots(&grouped.ungrouped);
        for (ix, p) in grouped.ungrouped.iter().enumerate() {
            let row = self.render_profile_row(p, is_active(p), false, cx);
            list = list.child(ungrouped.around(ix, row, cx));
        }
        for g in &grouped.groups {
            let folded = groups::is_folded(&g.name, cx);
            let holds_active = folded && g.profiles.iter().any(|p| is_active(p));
            let header = groups::group_header(&g.name, g.profiles.len(), folded, holds_active, cx);
            let slots = slots(&g.profiles);
            list = list.child(
                reorder::onto_group(div(), Some(g.name.clone()), &slots, cx)
                    .mt_1()
                    .child(header),
            );
            if folded {
                continue;
            }
            for (ix, p) in g.profiles.iter().enumerate() {
                let row = self.render_profile_row(p, is_active(p), true, cx);
                list = list.child(slots.around(ix, row, cx));
            }
        }
        if !model.skipped.is_empty() {
            list = list.child(
                div()
                    .px_3()
                    .py_1()
                    .text_xs()
                    .text_color(theme.warning)
                    .child(s::skipped_profiles(model.skipped.len())),
            );
        }

        if grouped.groups.is_empty() {
            list = list.child(ungrouped.rest(div().flex_1().min_h_0(), cx));
        }

        let title = reorder::onto_group(
            h_flex()
                .h(px(28.))
                .pl(px(11.))
                .pr_1()
                .text_xs()
                .font_semibold()
                .text_color(theme.muted_foreground)
                .child(div().flex_1().child(s::PROFILES))
                .children(reorder::sort_again_button(cx)),
            None,
            &ungrouped,
            cx,
        );

        let account = state
            .accounts
            .read(cx)
            .selected()
            .map(|a| a.name().to_owned())
            .unwrap_or_else(|| s::NO_ACCOUNT.to_owned());

        v_flex()
            .w(px(SIDEBAR_WIDTH))
            .h_full()
            .flex_shrink_0()
            .bg(theme.sidebar)
            .border_r_1()
            .border_color(theme.sidebar_border)
            .p_2()
            .gap_2()
            .child(
                nav_item(
                    "overview",
                    IconName::LayoutGrid,
                    s::ALL_PROFILES,
                    on_overview,
                    false,
                    cx,
                )
                .on_click(cx.listener(|this, _, _, cx| this.navigate(Route::Overview, cx))),
            )
            .child(
                v_flex()
                    .id("profiles")
                    .flex_1()
                    .min_h_0()
                    .child(title)
                    .child(list)
                    .context_menu(|menu, _, cx| groups::list_menu(menu, cx)),
            )
            .child(
                v_flex()
                    .gap_0p5()
                    .child(
                        nav_item(
                            "new-profile",
                            IconName::Plus,
                            s::NEW_PROFILE,
                            false,
                            false,
                            cx,
                        )
                        .on_click(|_, window, cx| add_profile::open(Way::New, window, cx)),
                    )
                    .child(reorder::takes_profiles(
                        nav_item(
                            "templates",
                            IconName::LayoutTemplate,
                            s::TEMPLATES,
                            on_templates,
                            false,
                            cx,
                        )
                        .debug_selector(|| "nav-templates".into())
                        .on_click(
                            cx.listener(|this, _, _, cx| this.navigate(Route::Templates, cx)),
                        ),
                        // Asks for the name of the new template.
                        |p, window, cx| templates::open_new(Some(p), window, cx),
                        cx,
                    )),
            )
            .child(div().h(px(1.)).bg(theme.sidebar_border))
            .child(
                v_flex()
                    .gap_0p5()
                    .child(
                        nav_item(
                            "account",
                            IconName::CircleUser,
                            account,
                            on_accounts,
                            false,
                            cx,
                        )
                        .on_click(cx.listener(|this, _, _, cx| this.navigate(Route::Accounts, cx)))
                        .debug_selector(|| "nav-account".into())
                        .context_menu(|menu, _, cx| accounts::switch_menu(menu, cx)),
                    )
                    .child(
                        nav_item(
                            "settings",
                            IconName::Settings,
                            s::SETTINGS,
                            on_settings,
                            false,
                            cx,
                        )
                        .on_click(cx.listener(|this, _, _, cx| this.navigate(Route::Settings, cx))),
                    ),
            )
    }

    fn render_profile_row(
        &self,
        p: &Profile,
        active: bool,
        in_group: bool,
        cx: &Context<Self>,
    ) -> gpui::AnyElement {
        let theme = cx.theme();
        let (id, for_menu) = (p.id.clone(), p.id.clone());
        let names = v_flex()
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
                    .text_color(if p.folder.problem.is_some() {
                        theme.warning
                    } else {
                        theme.muted_foreground
                    })
                    .truncate()
                    .child(if p.folder.problem.is_some() {
                        s::FOLDER_SIDEBAR.to_owned()
                    } else {
                        profile_subtitle(p)
                    }),
            );
        let row = h_flex()
            .id(SharedString::from(format!("profile-{}", p.id)))
            .debug_selector(|| format!("profile-{}", p.id))
            .gap_2()
            .px_2()
            .when(in_group, |d| d.pl_4())
            .py_1p5()
            .rounded(theme.radius)
            .cursor_pointer()
            .when(active, |d| {
                d.bg(theme.sidebar_accent)
                    .text_color(theme.sidebar_accent_foreground)
            })
            .hover(|d| d.bg(theme.sidebar_accent))
            .child(profile_icon(p, px(30.), cx))
            .child(names)
            .on_click(
                cx.listener(move |this, _, _, cx| this.navigate(Route::Profile(id.clone()), cx)),
            );
        let row = carry::takes_copies(add_files::takes_files(row, p, cx), p, cx);
        reorder::draggable(row, p)
            .context_menu(move |menu, window, cx| groups::profile_menu(&for_menu, menu, window, cx))
            .into_any_element()
    }

    fn render_status_bar(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        let jobs: &JobsModel = AppState::get(cx).jobs.read(cx);
        let running: Vec<_> = jobs.running(cx).cloned().collect();
        let text = match running.last() {
            None => s::READY.to_owned(),
            Some(job) => {
                let job = job.read(cx);
                let mut t = s::jobs_running(running.len());
                if !job.progress.stage.is_empty() {
                    t.push_str(" · ");
                    t.push_str(&job.progress.stage);
                    if let Some(f) = job.progress.fraction() {
                        t.push_str(&format!(" {:.0}%", f * 100.0));
                    }
                }
                t
            }
        };
        h_flex()
            .h(px(28.))
            .px_3()
            .gap_2()
            .flex_shrink_0()
            .bg(theme.status_bar)
            .border_t_1()
            .border_color(theme.status_bar_border)
            .text_xs()
            .text_color(theme.muted_foreground)
            .child(div().flex_1().truncate().child(text))
            .child(
                Button::new("jobs")
                    .xsmall()
                    .ghost()
                    .icon(Icon::new(IconName::ListChecks))
                    .label(s::JOBS)
                    .on_click(cx.listener(|_, _, window, cx| {
                        let panel = cx.new(JobsPanel::new);
                        window.open_sheet(cx, move |sheet, _, _| {
                            sheet.title(s::JOBS).child(panel.clone())
                        });
                    })),
            )
    }
}

/// "1.21.1 · Fabric" and the like.
pub fn profile_subtitle(p: &Profile) -> String {
    match &p.loader {
        None => format!("{} · {}", p.version, s::VANILLA),
        Some(_) => format!("{} · {}", p.version, p.loader_label()),
    }
}

impl Render for Shell {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme().clone();
        let main: gpui::AnyElement = match &self.route {
            Route::Overview if AppState::get(cx).profiles.read(cx).profiles.is_empty() => {
                self.render_empty(cx).into_any_element()
            }
            Route::Overview => {
                let view = self
                    .overview
                    .get_or_insert_with(|| cx.new(|cx| Overview::new(window, cx)))
                    .clone();
                view.into_any_element()
            }
            Route::Settings => {
                let view = self
                    .settings_view
                    .get_or_insert_with(|| cx.new(|cx| SettingsView::new(window, cx)))
                    .clone();
                view.into_any_element()
            }
            Route::Accounts => {
                let view = self
                    .accounts_view
                    .get_or_insert_with(|| cx.new(|cx| AccountsView::new(window, cx)))
                    .clone();
                view.into_any_element()
            }
            Route::Appearance(id) => {
                let id = id.clone();
                let view = self
                    .appearance_view
                    .get_or_insert_with(|| cx.new(|cx| AppearanceView::new(id, window, cx)))
                    .clone();
                view.into_any_element()
            }
            Route::Templates => {
                let view = self
                    .templates_page
                    .get_or_insert_with(|| cx.new(TemplatesPage::new))
                    .clone();
                view.into_any_element()
            }
            Route::Template(id) => {
                let id = id.clone();
                let view = self
                    .template_views
                    .entry(id.clone())
                    .or_insert_with(|| cx.new(|cx| TemplateView::new(id, window, cx)))
                    .clone();
                view.into_any_element()
            }
            Route::Home | Route::Profile(_) => match self.current_profile(cx).map(|p| p.id.clone())
            {
                Some(id) => self.profile_view(&id, window, cx).into_any_element(),
                None => self.render_empty(cx).into_any_element(),
            },
        };

        v_flex()
            .size_full()
            .bg(theme.background)
            .text_color(theme.foreground)
            // What a page or a profile in the list took does not get here.
            .on_drop(|paths: &ExternalPaths, window, cx| {
                add_files::dropped_elsewhere(paths, window, cx)
            })
            .child(
                TitleBar::new()
                    // The button that the window draws itself (Linux).
                    .on_close_window(|_, window, cx| {
                        if main_window::may_close(window, cx) {
                            window.remove_window();
                        }
                    })
                    .child(
                        h_flex()
                            .gap_2()
                            .child(img(assets::ICON).size(px(18.)))
                            .child(div().text_sm().font_medium().child(s::APP_NAME)),
                    ),
            )
            .child(
                h_flex()
                    .flex_1()
                    .min_h_0()
                    .items_start()
                    .child(self.render_sidebar(cx))
                    .child(div().flex_1().h_full().min_w_0().child(main)),
            )
            .child(self.render_status_bar(cx))
    }
}

impl Shell {
    fn render_empty(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        let loaded = AppState::get(cx).profiles.read(cx).loaded;
        v_flex()
            .size_full()
            .items_center()
            .justify_center()
            .gap_3()
            .when(loaded, |d| {
                d.child(img(assets::MARK).size(px(96.)))
                    .child(div().text_xl().font_semibold().child(s::EMPTY_TITLE))
                    .child(
                        div()
                            .max_w(px(420.))
                            .text_center()
                            .text_sm()
                            .text_color(theme.muted_foreground)
                            .child(s::EMPTY_TEXT),
                    )
                    .child(
                        Button::new("empty-new")
                            .primary()
                            .icon(Icon::new(IconName::Plus))
                            .label(s::NEW_PROFILE)
                            .on_click(|_, window, cx| add_profile::open(Way::New, window, cx)),
                    )
                    .child(
                        // Who comes from another launcher decides here, but
                        // it is a way of the same dialog.
                        Button::new("empty-launcher")
                            .link()
                            .small()
                            .label(s::EMPTY_LAUNCHER)
                            .on_click(|_, window, cx| add_profile::open(Way::Launcher, window, cx)),
                    )
            })
    }
}
