//! The page of one profile: header with the Play button, and its tabs.

use std::time::Instant;

use ferrite_app::LogBuffer;
use ferrite_app::flows::history::HistoryKind;
use ferrite_app::flows::mod_projects::Builds;
use ferrite_app::jobs::JobId;
use ferrite_launcher::{
    CrashBasis, CulpritProblem, ModCheck, PackKind, PackRuns, Profile, ProfileTab,
};
use ferrite_process::crash::StartLog;
use gpui::{
    App, AppContext as _, ClickEvent, Context, Entity, InteractiveElement as _, IntoElement,
    ParentElement as _, Render, SharedString, StatefulInteractiveElement as _, Styled as _,
    Subscription, Window, div, prelude::FluentBuilder as _, px,
};
use gpui_component::button::{Button, ButtonVariants as _};
use gpui_component::menu::{ContextMenuExt as _, DropdownMenu as _};
use gpui_component::notification::Notification;
use gpui_component::progress::Progress;
use gpui_component::tab::{Tab, TabBar};
use gpui_component::{
    ActiveTheme as _, Disableable as _, Icon, Sizable as _, StyledExt as _, WindowExt as _, h_flex,
    v_flex,
};
use gpui_kit_assets::IconName;

use super::advanced_tab::AdvancedTab;
use super::console::Console;
use super::crash::{OnClick, crash_panel};
use super::culprit::{Begin, open_setup};
use super::folder::FolderView;
use super::history_tab::HistoryTab;
use super::mod_fix::{Place, report_list};
use super::mods_tab::ModsTab;
use super::multiplayer_tab::{Join, MultiplayerTab};
use super::packs_tab::PacksTab;
use super::play::{report_lines, start_install, start_play, stop_button, stop_or_cancel};
use super::problem::problem_panel;
use super::profile_actions::{open_copy, open_delete};
use super::profile_icon::profile_icon;
use super::reorder::EdgeScroll;
use super::sandbox_tab::SandboxTab;
use super::server_tab::ServerTab;
use super::shell::{Route, profile_subtitle};
use super::versions_tab::VersionsTab;
use super::worlds_tab::{OpenWorld, WorldsTab};
use super::{add_files, mod_undo, pack_update};
use crate::background;
use crate::models::jobs::{Destination, Job, JobKind, JobState, JobsModel};
use crate::state::AppState;
use crate::strings as s;

/// The icon of the profile `p`, which opens the choice of another one.
fn icon_button(p: &Profile, cx: &App) -> impl IntoElement {
    let icon = profile_icon(p, px(48.), cx);
    let p = p.clone();
    div()
        .id("profile-icon")
        .debug_selector(|| "profile-icon".into())
        .group("profile-icon")
        .relative()
        .flex_none()
        .cursor_pointer()
        .child(icon)
        .child(
            h_flex()
                .absolute()
                .inset_0()
                .justify_center()
                .rounded(px(6.))
                .bg(gpui::black().opacity(0.5))
                .text_color(gpui::white())
                .opacity(0.)
                .group_hover("profile-icon", |d| d.opacity(1.))
                .child(Icon::new(IconName::Pencil).small()),
        )
        .on_click(move |_, window, cx| super::icon_picker::open(&p, window, cx))
}

pub fn tab_label(tab: ProfileTab) -> &'static str {
    match tab {
        ProfileTab::Log => s::TAB_LOG,
        ProfileTab::Mods => s::TAB_MODS,
        ProfileTab::ResourcePacks => s::TAB_RESOURCE_PACKS,
        ProfileTab::Shaders => s::TAB_SHADERS,
        ProfileTab::Worlds => s::TAB_WORLDS,
        ProfileTab::Multiplayer => s::TAB_MULTIPLAYER,
        ProfileTab::Versions => s::TAB_VERSIONS,
        ProfileTab::Sandbox => s::TAB_SANDBOX,
        ProfileTab::Advanced => s::TAB_ADVANCED,
        ProfileTab::History => s::TAB_HISTORY,
        ProfileTab::Server => s::TAB_SERVER,
    }
}

/// The tab a profile's page shows when it is opened: the one chosen for
/// the profile, else `left`, the one it was left on. While a launch or
/// its game runs, a page that shows it stays there.
fn tab_on_open(chosen: Option<ProfileTab>, left: ProfileTab, playing: bool) -> ProfileTab {
    match chosen {
        Some(_) if playing && left == ProfileTab::Log => left,
        Some(tab) => tab,
        None => left,
    }
}

/// What a crash is for a search: whether it came before the title screen.
/// A log that lost lines belongs to a game that ran for a while.
fn started_problem(log: &LogBuffer) -> CulpritProblem {
    let (mut start, now) = (StartLog::default(), Instant::now());
    log.for_each_row(|line| {
        start.line(line, now);
        !start.loaded()
    });
    if log.lost() > 0 || start.loaded() {
        CulpritProblem::Other
    } else {
        CulpritProblem::StartCrash
    }
}

/// Marks the notification of a profile's failed launch, so that the next
/// launch takes it away.
struct UnseenFailure;

pub struct ProfileView {
    id: String,
    tab: ProfileTab,
    versions: Option<Entity<VersionsTab>>,
    mods: Option<Entity<ModsTab>>,
    resource_packs: Option<Entity<PacksTab>>,
    shaders: Option<Entity<PacksTab>>,
    worlds: Option<Entity<WorldsTab>>,
    multiplayer: Option<Entity<MultiplayerTab>>,
    /// The lists with an order scroll while something is dragged in them.
    packs_edges: EdgeScroll,
    servers_edges: EdgeScroll,
    sandbox: Option<Entity<SandboxTab>>,
    advanced: Option<Entity<AdvancedTab>>,
    history: Option<Entity<HistoryTab>>,
    server: Option<Entity<ServerTab>>,
    /// Shown in place of the tabs while the game folder is not known.
    folder: Option<Entity<FolderView>>,
    /// The game folder the tabs were made for, and whether it was known.
    shown_folder: Option<(std::path::PathBuf, bool)>,
    console: Entity<Console>,
    /// Watches a launch that did not go to the Log tab, to tell when it
    /// failed.
    unseen_launch: Option<Subscription>,
    /// The last job that put files of the profile back, once it is done.
    went_back: Option<JobId>,
}

impl ProfileView {
    pub fn new(id: String, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let state = AppState::get(cx);
        let (profiles, jobs) = (state.profiles.clone(), state.jobs.clone());
        let chosen = profiles.read(cx).get(&id).and_then(|p| p.open_tab);
        cx.observe(&profiles, |this, _, cx| {
            this.follow_folder(cx);
            cx.notify();
        })
        .detach();
        cx.observe_keystrokes(|this, e, window, cx| {
            let keys = e.keystroke.modifiers;
            if e.keystroke.key == "f" && keys.secondary(cx) && keys.number_of_modifiers() == 1 {
                this.search_log(window, cx);
            }
        })
        .detach();
        let shown_folder = game_folder(&id, cx);
        cx.observe(&jobs, |this, jobs, cx| {
            this.follow_going_back(&jobs, cx);
            cx.notify();
        })
        .detach();
        Self {
            id,
            tab: chosen.unwrap_or(ProfileTab::Log),
            versions: None,
            mods: None,
            resource_packs: None,
            shaders: None,
            worlds: None,
            multiplayer: None,
            packs_edges: EdgeScroll::default(),
            servers_edges: EdgeScroll::default(),
            sandbox: None,
            advanced: None,
            history: None,
            server: None,
            folder: None,
            shown_folder,
            console: cx.new(|cx| Console::new(window, cx)),
            unseen_launch: None,
            went_back: None,
        }
    }

    /// The version may have gone back with the mods: a form that still has
    /// the one from before would save it again.
    fn follow_going_back(&mut self, jobs: &Entity<JobsModel>, cx: &App) {
        let newest = jobs
            .read(cx)
            .jobs
            .iter()
            .rev()
            .map(|j| j.read(cx))
            .find(|j| {
                j.kind == JobKind::History
                    && j.state == JobState::Succeeded
                    && j.profile.as_deref() == Some(self.id.as_str())
            });
        let newest = newest.map(|j| j.id);
        if newest != self.went_back {
            self.went_back = newest;
            self.versions = None;
        }
    }

    /// What the tabs show is gone when the profile has another game folder
    /// than before, or got one after it was not known: make them again.
    fn follow_folder(&mut self, cx: &mut Context<Self>) {
        let now = game_folder(&self.id, cx);
        if now == self.shown_folder {
            return;
        }
        self.shown_folder = now;
        self.mods = None;
        self.resource_packs = None;
        self.shaders = None;
        self.worlds = None;
        self.multiplayer = None;
        self.history = None;
        self.folder = None;
        if let Some(t) = &self.server {
            t.update(cx, |t, cx| t.reload(cx));
        }
    }

    /// The page is opened again after another one was shown.
    pub fn opened(&mut self, cx: &mut Context<Self>) {
        let chosen = AppState::get(cx)
            .profiles
            .read(cx)
            .get(&self.id)
            .and_then(|p| p.open_tab);
        let playing = self.current_job(cx).is_some_and(|j| {
            let j = j.read(cx);
            j.kind == JobKind::Play && j.is_running()
        });
        let tab = tab_on_open(chosen, self.tab, playing);
        if tab != self.tab {
            self.show_tab(tab, cx);
            cx.notify();
        }
    }

    pub fn tab(&self) -> ProfileTab {
        self.tab
    }

    pub fn show_tab(&mut self, tab: ProfileTab, cx: &mut Context<Self>) {
        self.tab = tab;
        cx.notify();
        // The game folder may have changed while the tab was
        // hidden (the game, another program, the file manager).
        match self.tab {
            ProfileTab::Log => self.console.update(cx, |c, _| c.list_again()),
            ProfileTab::Mods => {
                if let Some(t) = &self.mods {
                    t.update(cx, |t, cx| t.reload(cx));
                }
            }
            ProfileTab::ResourcePacks | ProfileTab::Shaders => {
                let tab = if self.tab == ProfileTab::Shaders {
                    &self.shaders
                } else {
                    &self.resource_packs
                };
                if let Some(t) = tab {
                    t.update(cx, |t, cx| t.reload(cx));
                }
            }
            ProfileTab::Worlds => {
                if let Some(t) = &self.worlds {
                    t.update(cx, |t, cx| t.refresh(cx));
                }
            }
            ProfileTab::Multiplayer => {
                if let Some(t) = &self.multiplayer {
                    t.update(cx, |t, cx| t.refresh(cx));
                }
            }
            ProfileTab::History => {
                if let Some(t) = &self.history {
                    t.update(cx, |t, cx| t.reload(cx));
                }
            }
            ProfileTab::Server => {
                if let Some(t) = &self.server {
                    t.update(cx, |t, cx| t.reload(cx));
                }
            }
            _ => {}
        }
    }

    /// Search the log that shows, wherever the focus is.
    fn search_log(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !AppState::shows_profile(&self.id, cx) || window.has_active_dialog(cx) {
            return;
        }
        match (self.tab, &self.server) {
            (ProfileTab::Log, _) if !self.console.read(cx).is_empty(cx) => {
                self.console.update(cx, |c, cx| c.open_search(window, cx))
            }
            (ProfileTab::Server, Some(tab)) => {
                tab.update(cx, |tab, cx| tab.search_log(window, cx));
            }
            _ => {}
        }
    }

    /// The newest job of this profile that installs or starts the game.
    fn current_job(&self, cx: &App) -> Option<Entity<Job>> {
        let jobs = AppState::get(cx).jobs.read(cx);
        jobs.newest_launch(&self.id, cx)
    }

    /// Start the game, and go straight to `destination` in it if there is
    /// one. The Log tab shows, unless the profile says to stay on the tab.
    pub fn play(
        &mut self,
        destination: Option<Destination>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(p) = AppState::get(cx).profiles.read(cx).get(&self.id).cloned() else {
            return;
        };
        self.unseen_launch = None;
        window.remove_notification1::<UnseenFailure>(SharedString::from(self.id.clone()), cx);
        let job = start_play(&p, None, Builds::Changed, destination, cx);
        if p.log_on_play {
            self.tab = ProfileTab::Log;
        } else {
            self.unseen_launch = Some(cx.observe_in(&job, window, Self::tell_failure));
        }
        cx.notify();
    }

    /// When a launch that did not go to the Log tab has failed, say why:
    /// only that tab shows it otherwise.
    fn tell_failure(&mut self, job: Entity<Job>, window: &mut Window, cx: &mut Context<Self>) {
        let job = job.read(cx);
        if job.is_running() {
            return;
        }
        self.unseen_launch = None;
        let JobState::Failed(problem) = &job.state else {
            return;
        };
        if self.tab == ProfileTab::Log && AppState::shows_profile(&self.id, cx) {
            return;
        }
        let mut text = problem.full_text();
        let cause = job.crash.as_ref().and_then(|c| c.causes.first());
        if let Some(cause) = cause.filter(|c| c.basis == CrashBasis::Record) {
            text.push('\n');
            text.push_str(&cause.message());
        }
        let (view, id) = (cx.weak_entity(), self.id.clone());
        let note = Notification::error(text)
            .title(job.title.clone())
            .id1::<UnseenFailure>(SharedString::from(id.clone()))
            .action(move |_, _, cx| {
                let (view, id) = (view.clone(), id.clone());
                Button::new("show-log-tab")
                    .small()
                    .outline()
                    .label(s::SHOW_LOG_TAB)
                    .on_click(cx.listener(move |note, _, window, cx| {
                        AppState::navigate(Route::Profile(id.clone()), cx);
                        view.update(cx, |v, cx| {
                            v.tab = ProfileTab::Log;
                            cx.notify();
                        })
                        .ok();
                        note.dismiss(window, cx);
                    }))
            });
        window.push_notification(note, cx);
    }

    /// Show the Mods tab, where a search for problem mods is, and offer to
    /// begin one about the crash of `job` unless one is under way.
    fn find_culprit(&mut self, job: &Entity<Job>, window: &mut Window, cx: &mut Context<Self>) {
        self.show_tab(ProfileTab::Mods, cx);
        cx.notify();
        let Some(profile) = AppState::get(cx).profiles.read(cx).get(&self.id).cloned() else {
            return;
        };
        let log = job.read(cx).log.clone();
        let services = AppState::services(cx);
        let work = background::run(move || {
            let search = services.launcher_for(&profile).culprit_search(&profile.id);
            let under_way = matches!(search, Ok(Some(s)) if s.verdict.is_none());
            (!under_way).then(|| started_problem(&log))
        });
        cx.spawn_in(window, async move |this, cx| {
            let Some(problem) = work.await.unwrap_or(Some(CulpritProblem::Other)) else {
                return;
            };
            this.update_in(cx, |this, window, cx| {
                open_setup(&this.id, Begin::New(problem), window, cx)
            })
            .ok();
        })
        .detach();
    }

    /// Put the mods folder back as it was before the sandboxed game of `job`
    /// started.
    fn put_mods_back(&mut self, job: &Entity<Job>, window: &mut Window, cx: &mut Context<Self>) {
        let Some(profile) = AppState::get(cx).profiles.read(cx).get(&self.id).cloned() else {
            return;
        };
        let services = AppState::services(cx);
        let work = background::run(move || {
            let launcher = services.launcher();
            launcher.put_mods_of_profile_back(&profile)
        });
        let job = job.clone();
        cx.spawn_in(window, async move |_, cx| {
            let result = work.await;
            cx.update(|window, cx| {
                let note = match result {
                    Ok(Ok(done)) if done.missing.is_empty() => {
                        job.update(cx, |j, cx| {
                            j.mods_changed = None;
                            cx.notify();
                        });
                        Notification::success(s::MODS_PUT_BACK)
                    }
                    Ok(Ok(done)) => Notification::error(s::mods_not_put_back(&done.missing)),
                    Ok(Err(e)) => {
                        Notification::error(ferrite_app::Problem::from_error(&e).full_text())
                    }
                    Err(e) => Notification::error(e),
                };
                window.push_notification(note, cx);
            })
            .ok();
        })
        .detach();
    }

    fn render_header(
        &self,
        profile: &Profile,
        job: Option<&Entity<Job>>,
        cx: &mut Context<Self>,
    ) -> gpui::AnyElement {
        let theme = cx.theme();
        let mut played = match profile.last_played {
            Some(t) => s::last_played(&s::ago(t, ferrite_accounts::auth::now_unix())),
            None => s::NEVER_PLAYED.to_owned(),
        };
        if profile.play_time.is_some() {
            let time = s::time_played(&profile.play_time.to_string());
            played.push_str(&format!(" · {time}"));
        }
        let running = job.filter(|j| j.read(cx).is_running()).cloned();
        let folder_known = profile.folder.problem.is_none();
        let main_button = match &running {
            Some(job) => {
                let (icon, label, ends_game) = stop_button(job.read(cx));
                let job = job.clone();
                Button::new("play")
                    .large()
                    .min_w(px(132.))
                    .map(|b| if ends_game { b.danger() } else { b.outline() })
                    .icon(Icon::new(icon))
                    .label(label)
                    .on_click(cx.listener(move |_, _, _, cx| stop_or_cancel(&job, cx)))
            }
            None => Button::new("play")
                .primary()
                .large()
                .min_w(px(132.))
                .icon(Icon::new(IconName::Play))
                .label(s::PLAY)
                .disabled(!folder_known)
                .on_click(cx.listener(|this, _, window, cx| this.play(None, window, cx))),
        };
        let (p, for_menu) = (profile.clone(), profile.id.clone());
        h_flex()
            .px_6()
            .pt_5()
            .pb_3()
            .gap_3()
            .child(icon_button(profile, cx))
            .child(
                v_flex()
                    .id("profile-title")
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
                            .child(format!("{} · {played}", profile_subtitle(profile))),
                    )
                    .context_menu(move |menu, window, cx| {
                        super::groups::profile_menu(&for_menu, menu, window, cx)
                    }),
            )
            .child({
                let id = profile.id.clone();
                Button::new("group")
                    .ghost()
                    .large()
                    .icon(Icon::new(IconName::FolderInput))
                    .tooltip(s::GROUP)
                    .dropdown_menu(move |menu, _, cx| super::groups::group_menu(&id, menu, cx))
            })
            .child({
                let p = profile.clone();
                Button::new("copy")
                    .ghost()
                    .large()
                    .icon(Icon::new(IconName::Copy))
                    .tooltip(s::COPY_PROFILE)
                    .on_click(move |_, window, cx| open_copy(&p, window, cx))
            })
            .child({
                let p = profile.clone();
                Button::new("save-as-template")
                    .ghost()
                    .large()
                    .icon(Icon::new(IconName::LayoutTemplate))
                    .tooltip(s::SAVE_AS_TEMPLATE)
                    .disabled(!folder_known)
                    .on_click(move |_, window, cx| super::templates::open_new(Some(&p), window, cx))
            })
            .child({
                let p = profile.clone();
                Button::new("delete")
                    .ghost()
                    .large()
                    .icon(Icon::new(IconName::Trash))
                    .tooltip(s::DELETE_PROFILE)
                    .disabled(running.is_some())
                    .on_click(move |_, window, cx| open_delete(&p, window, cx))
            })
            .child(
                Button::new("install")
                    .ghost()
                    .large()
                    .icon(Icon::new(IconName::Download))
                    .tooltip(s::INSTALL_TOOLTIP)
                    .disabled(running.is_some() || !folder_known)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.tab = ProfileTab::Log;
                        start_install(&p, cx);
                    })),
            )
            .child(main_button)
            .into_any_element()
    }

    fn render_log_tab(
        &mut self,
        profile: &Profile,
        job: Option<Entity<Job>>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> gpui::AnyElement {
        let theme = cx.theme().clone();
        let folder =
            profile.game_dir_path(&ferrite_paths::Layout::new(AppState::get(cx).root.clone()));
        let (empty, past) = self.console.update(cx, |console, cx| {
            console.show(job.as_ref(), &folder, window, cx);
            console.with_folder(folder);
            (console.is_empty(cx), console.shows_past())
        });
        let console = div()
            .flex_1()
            .min_h(px(150.))
            .rounded(theme.radius)
            .border_1()
            .border_color(theme.border)
            .bg(theme.muted.opacity(0.4))
            .child(self.console.clone());
        // It scrolls as a whole when the window is too low for its parts.
        let mut body = v_flex()
            .id("log-scroll")
            .size_full()
            .gap_3()
            .overflow_y_scroll();
        if empty {
            return body.child(empty_console(cx)).into_any_element();
        }
        // What is above the console is about the last game.
        let Some(job) = job.filter(|_| !past) else {
            return body.child(console).into_any_element();
        };
        let crashed = job.clone();
        // Not after the mods changed.
        let mods_changed = AppState::get(cx).jobs.read(cx).jobs.iter().any(|j| {
            let j = j.read(cx);
            matches!(j.kind, JobKind::Mods | JobKind::History)
                && j.profile.as_deref() == Some(self.id.as_str())
                && j.id > job.read(cx).id
        });
        let job = job.read(cx);
        let way_back = job.undo.as_ref().filter(|_| !mods_changed);
        let way_back = way_back.map(|plan| mod_undo::offer(plan, profile));
        let pack = job.undo_pack.as_ref().filter(|_| !mods_changed);
        let way_back = way_back.or_else(|| Some(pack_update::offer(pack?, profile)));

        if job.is_running() && !job.game_running {
            let p = &job.progress;
            let stage = if p.stage.is_empty() {
                s::PREPARING.to_owned()
            } else {
                p.stage.clone()
            };
            body = body.child(
                v_flex()
                    .gap_1p5()
                    .child(h_flex().justify_between().text_sm().child(stage).when_some(
                        p.fraction(),
                        |d, f| {
                            d.child(
                                div()
                                    .text_color(theme.muted_foreground)
                                    .child(format!("{:.0}%", f * 100.0)),
                            )
                        },
                    ))
                    .child(
                        Progress::new("play-progress")
                            .value(p.fraction().map_or(0.0, |f| f * 100.0))
                            .loading(p.fraction().is_none()),
                    ),
            );
        }
        if let JobState::Failed(problem) = &job.state {
            body = body.child(problem_panel(
                format!("job-{}", job.id),
                problem,
                Some(profile),
                cx,
            ));
            let mut way_back = way_back;
            if let Some(crash) = &job.crash {
                let view = cx.weak_entity();
                let open = |tab| -> OnClick {
                    let view = view.clone();
                    Box::new(move |_, _, cx| {
                        view.update(cx, |this, cx| {
                            this.show_tab(tab, cx);
                            cx.notify();
                        })
                        .ok();
                    })
                };
                let find = cx.listener(move |this, _: &ClickEvent, window, cx| {
                    this.find_culprit(&crashed, window, cx)
                });
                body = body.child(crash_panel(
                    crash,
                    profile,
                    way_back.take(),
                    open,
                    Box::new(find),
                    cx,
                ));
            }
            if job.kind == JobKind::Play && job.project.as_ref().is_some_and(|p| p.failed) {
                let (p, destination) = (profile.clone(), job.destination.clone());
                body = body.child(
                    h_flex()
                        .flex_none()
                        .gap_2()
                        .child(
                            Button::new("open-mods-build")
                                .small()
                                .primary()
                                .label(s::OPEN_MODS)
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.tab = ProfileTab::Mods;
                                    cx.notify();
                                })),
                        )
                        .child(
                            Button::new("start-unbuilt")
                                .small()
                                .outline()
                                .label(s::START_ANYWAY)
                                .tooltip(s::START_WITHOUT_BUILD)
                                .on_click(cx.listener(move |_, _, _, cx| {
                                    start_play(&p, None, Builds::None, destination.clone(), cx);
                                })),
                        ),
                );
            }
            // A search has its own way to go on, in the Mods tab. A game that
            // started has what the check found among the causes.
            if job.kind == JobKind::Play
                && job.crash.is_none()
                && let Some(report) = &job.mod_check
            {
                let (p, destination) = (profile.clone(), job.destination.clone());
                let builds = job.builds;
                let place = Place::new(profile, PackRuns::Client, Some(job.id));
                let report = place.now(report, cx);
                let settled = !report.has_errors();
                let offered = way_back.is_some();
                // A long list gives way in a low window, but not to nothing.
                let height = match offered {
                    true => 280.,
                    false => 200.,
                };
                let long = report_lines(report).len() > 3;
                body = body.child(
                    v_flex()
                        .when(long, |d| d.min_h(px(height)))
                        .when(!long, |d| d.flex_none())
                        .p_3()
                        .rounded(theme.radius)
                        .border_1()
                        .border_color(theme.border)
                        .gap_2()
                        // Above the list, to be in sight however long it is.
                        .children(way_back.take())
                        .child(
                            h_flex()
                                .flex_none()
                                .gap_2()
                                .child(
                                    Button::new("open-mods")
                                        .small()
                                        .map(|b| match offered || settled {
                                            true => b.outline(),
                                            false => b.primary(),
                                        })
                                        .label(s::OPEN_MODS)
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.tab = ProfileTab::Mods;
                                            cx.notify();
                                        })),
                                )
                                .child(
                                    Button::new("start-anyway")
                                        .small()
                                        .map(|b| if settled { b.primary() } else { b.outline() })
                                        .label(if settled { s::PLAY } else { s::START_ANYWAY })
                                        .on_click(cx.listener(move |_, _, _, cx| {
                                            let check = (!settled).then_some(ModCheck::Off);
                                            start_play(&p, check, builds, destination.clone(), cx);
                                        })),
                                ),
                        )
                        .when(settled, |d| {
                            d.child(div().text_sm().child(s::MODS_CHECK_SETTLED))
                        })
                        .child(report_list("play-report", report, &place, cx)),
                );
            }
        }
        if let Some(changes) = job.mods_changed.as_ref().filter(|_| !job.is_running()) {
            let entity = AppState::get(cx)
                .jobs
                .read(cx)
                .jobs
                .iter()
                .find(|j| j.read(cx).id == job.id)
                .cloned();
            let lines = [
                (s::MODS_CHANGED_CHANGED, &changes.changed),
                (s::MODS_CHANGED_ADDED, &changes.added),
                (s::MODS_CHANGED_REMOVED, &changes.removed),
            ];
            body = body.child(
                v_flex()
                    .flex_none()
                    .gap_1()
                    .p_3()
                    .rounded(theme.radius)
                    .border_1()
                    .border_color(theme.warning)
                    .child(div().text_sm().font_medium().child(s::MODS_CHANGED_TITLE))
                    .child(div().text_xs().child(s::MODS_CHANGED_HELP))
                    .children(lines.into_iter().filter(|(_, n)| !n.is_empty()).map(
                        |(what, names)| {
                            div()
                                .text_xs()
                                .child(format!("{what}: {}", names.join(", ")))
                        },
                    ))
                    .when_some(entity, |d, entity| {
                        d.child(
                            h_flex().child(
                                Button::new("put-mods-back")
                                    .small()
                                    .primary()
                                    .label(s::PUT_MODS_BACK)
                                    .on_click(cx.listener(move |this, _, window, cx| {
                                        this.put_mods_back(&entity, window, cx)
                                    })),
                            ),
                        )
                    }),
            );
        }
        if !job.warnings.is_empty() {
            body = body.child(
                v_flex()
                    .id("job-warnings")
                    .flex_none()
                    .max_h(px(120.))
                    .overflow_y_scroll()
                    .gap_0p5()
                    .p_2()
                    .rounded(theme.radius)
                    .bg(theme.warning.opacity(0.1))
                    .children(job.warnings.iter().map(|w| {
                        h_flex()
                            .items_start()
                            .gap_2()
                            .text_xs()
                            .child(
                                Icon::new(IconName::TriangleAlert)
                                    .xsmall()
                                    .text_color(theme.warning),
                            )
                            .child(div().flex_1().min_w_0().child(w.clone()))
                    })),
            );
        }
        body.child(console).into_any_element()
    }
}

/// The game folder of the profile `id`, and whether it is known.
fn game_folder(id: &str, cx: &App) -> Option<(std::path::PathBuf, bool)> {
    let state = AppState::get(cx);
    let profile = state.profiles.read(cx).get(id)?;
    let layout = ferrite_paths::Layout::new(state.root.clone());
    Some((
        profile.game_dir_path(&layout),
        profile.folder.problem.is_none(),
    ))
}

fn empty_console(cx: &App) -> impl IntoElement {
    let theme = cx.theme();
    v_flex()
        .flex_1()
        .items_center()
        .justify_center()
        .gap_2()
        .rounded(theme.radius)
        .border_1()
        .border_dashed()
        .border_color(theme.border)
        .text_sm()
        .text_color(theme.muted_foreground)
        .child(Icon::new(IconName::Terminal).large())
        .child(s::CONSOLE_EMPTY)
}

impl Render for ProfileView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let Some(profile) = AppState::get(cx).profiles.read(cx).get(&self.id).cloned() else {
            return div().into_any_element();
        };
        let job = self.current_job(cx);
        let selected = ProfileTab::ALL
            .iter()
            .position(|t| *t == self.tab)
            .unwrap_or(0);
        let header = self.render_header(&profile, job.as_ref(), cx);
        if profile.folder.problem.is_some() {
            let folder = self
                .folder
                .get_or_insert_with(|| cx.new(|_| FolderView::new(profile.id.clone())))
                .clone();
            return v_flex()
                .size_full()
                .child(header)
                .child(
                    div()
                        .id("folder-scroll")
                        .flex_1()
                        .min_h_0()
                        .overflow_y_scroll()
                        .px_6()
                        .py_4()
                        .child(folder),
                )
                .into_any_element();
        }
        let content = match self.tab {
            ProfileTab::Log => self.render_log_tab(&profile, job, window, cx),
            ProfileTab::Versions => {
                let tab = self
                    .versions
                    .get_or_insert_with(|| cx.new(|cx| VersionsTab::new(&profile, window, cx)))
                    .clone();
                div()
                    .id("versions-scroll")
                    .size_full()
                    .overflow_y_scroll()
                    .child(tab)
                    .into_any_element()
            }
            ProfileTab::Mods => {
                let tab = self
                    .mods
                    .get_or_insert_with(|| cx.new(|cx| ModsTab::new(&profile, window, cx)))
                    .clone();
                div()
                    .id("mods-scroll")
                    .size_full()
                    .overflow_y_scroll()
                    .child(tab)
                    .into_any_element()
            }
            ProfileTab::ResourcePacks | ProfileTab::Shaders => {
                let kind = if self.tab == ProfileTab::Shaders {
                    PackKind::Shader
                } else {
                    PackKind::ResourcePack
                };
                let slot = match kind {
                    PackKind::Shader => &mut self.shaders,
                    PackKind::ResourcePack => &mut self.resource_packs,
                };
                let tab = slot
                    .get_or_insert_with(|| cx.new(|cx| PacksTab::new(&profile, kind, window, cx)))
                    .clone();
                self.packs_edges
                    .on(div().id("packs-scroll").size_full().overflow_y_scroll())
                    .child(tab)
                    .into_any_element()
            }
            ProfileTab::Worlds => {
                let tab = self
                    .worlds
                    .get_or_insert_with(|| {
                        let tab = cx.new(|cx| WorldsTab::new(&profile, window, cx));
                        cx.subscribe_in(&tab, window, |this, _, OpenWorld(world), window, cx| {
                            this.play(Some(Destination::World(world.clone())), window, cx);
                        })
                        .detach();
                        tab
                    })
                    .clone();
                div()
                    .id("worlds-scroll")
                    .size_full()
                    .overflow_y_scroll()
                    .child(tab)
                    .into_any_element()
            }
            ProfileTab::Multiplayer => {
                let tab = self
                    .multiplayer
                    .get_or_insert_with(|| {
                        let tab = cx.new(|cx| MultiplayerTab::new(&profile, window, cx));
                        cx.subscribe_in(&tab, window, |this, _, Join(server), window, cx| {
                            this.play(Some(Destination::Server(server.clone())), window, cx);
                        })
                        .detach();
                        tab
                    })
                    .clone();
                self.servers_edges
                    .on(div()
                        .id("multiplayer-scroll")
                        .size_full()
                        .overflow_y_scroll())
                    .child(tab)
                    .into_any_element()
            }
            ProfileTab::Sandbox => {
                let tab = self
                    .sandbox
                    .get_or_insert_with(|| cx.new(|cx| SandboxTab::new(&profile, window, cx)))
                    .clone();
                div()
                    .id("sandbox-scroll")
                    .size_full()
                    .overflow_y_scroll()
                    .child(tab)
                    .into_any_element()
            }
            ProfileTab::Advanced => {
                let tab = self
                    .advanced
                    .get_or_insert_with(|| cx.new(|cx| AdvancedTab::new(&profile, window, cx)))
                    .clone();
                div()
                    .id("advanced-scroll")
                    .size_full()
                    .overflow_y_scroll()
                    .child(tab)
                    .into_any_element()
            }
            ProfileTab::History => {
                let tab = self
                    .history
                    .get_or_insert_with(|| {
                        cx.new(|cx| HistoryTab::new(&profile, HistoryKind::Game, window, cx))
                    })
                    .clone();
                div()
                    .id("history-scroll")
                    .size_full()
                    .overflow_y_scroll()
                    .child(tab)
                    .into_any_element()
            }
            ProfileTab::Server => {
                let tab = self
                    .server
                    .get_or_insert_with(|| cx.new(|cx| ServerTab::new(&profile, window, cx)))
                    .clone();
                div()
                    .id("server-scroll")
                    .size_full()
                    .overflow_y_scroll()
                    .child(tab)
                    .into_any_element()
            }
        };

        let tabs = TabBar::new("profile-tabs")
            .underline()
            .px_4()
            .selected_index(selected)
            .children(
                ProfileTab::ALL
                    .iter()
                    .map(|t| Tab::new().label(tab_label(*t))),
            )
            .on_click(cx.listener(|this, index: &usize, _, cx| {
                this.show_tab(ProfileTab::ALL[*index], cx);
                cx.notify();
            }));

        let page = v_flex()
            .size_full()
            .child(header)
            .child(tabs)
            .child(v_flex().flex_1().min_h_0().px_6().py_4().child(content));
        add_files::page(page, &profile, cx).into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use ferrite_app::LogStream;

    use super::*;

    #[test]
    fn a_crash_after_the_title_screen_is_no_start_crash() {
        let loading = "[12:00:00] [Render thread/INFO]: Reloading ResourceManager: vanilla";
        let title = "[12:00:09] [Render thread/INFO]: Sound engine started";
        let log = LogBuffer::default();
        log.push(LogStream::Stdout, loading);
        assert_eq!(started_problem(&log), CulpritProblem::StartCrash);
        log.push(LogStream::Stdout, title);
        log.push(LogStream::Stdout, "more");
        assert_eq!(started_problem(&log), CulpritProblem::Other);
    }

    #[test]
    fn opens_on_the_chosen_tab() {
        use ProfileTab::{Log, Mods, Worlds};
        assert_eq!(tab_on_open(None, Log, false), Log);
        assert_eq!(tab_on_open(None, Mods, false), Mods);
        assert_eq!(tab_on_open(None, Mods, true), Mods);
        assert_eq!(tab_on_open(Some(Worlds), Log, false), Worlds);
        assert_eq!(tab_on_open(Some(Worlds), Mods, false), Worlds);
        // A running game's log is not taken away.
        assert_eq!(tab_on_open(Some(Worlds), Log, true), Log);
        assert_eq!(tab_on_open(Some(Worlds), Mods, true), Worlds);
    }
}
