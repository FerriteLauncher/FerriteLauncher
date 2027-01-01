//! App-wide state: the services every flow uses, the settings, and the
//! model entities views observe.

use std::path::PathBuf;

use ferrite_app::{AppSettings, Mirrors, Services};
use ferrite_launcher::{ProfileTab, ShownVersions};
use gpui::{App, AppContext as _, Entity, Global, WeakEntity, Window};

use crate::models::{
    accounts::AccountsModel, catalog::CatalogModel, checks::ChecksModel, downloads::DownloadsModel,
    icons::IconsModel, jobs::JobsModel, profiles::ProfilesModel, servers::ServersModel,
    templates::TemplatesModel, updates::UpdatesModel,
};
use crate::views::shell::{Route, Shell};

pub struct AppState {
    pub root: PathBuf,
    pub services: Services,
    pub settings: AppSettings,
    /// Mirrors from `FERRITE_*` variables; they win over the settings.
    pub env_mirrors: Mirrors,
    pub profiles: Entity<ProfilesModel>,
    pub templates: Entity<TemplatesModel>,
    pub accounts: Entity<AccountsModel>,
    pub jobs: Entity<JobsModel>,
    pub catalog: Entity<CatalogModel>,
    pub icons: Entity<IconsModel>,
    pub servers: Entity<ServersModel>,
    /// The files of modpacks that are downloaded by hand.
    pub downloads: Entity<DownloadsModel>,
    /// Mods and modpacks with a newer version.
    pub updates: Entity<UpdatesModel>,
    /// What the mods check found, for each mods folder.
    pub checks: Entity<ChecksModel>,
    /// The main window's layout, for navigation from anywhere.
    pub shell: Option<WeakEntity<Shell>>,
}

impl Global for AppState {}

impl AppState {
    pub fn init(root: PathBuf, settings: AppSettings, services: Services, cx: &mut App) {
        let profiles = cx.new(|_| ProfilesModel::default());
        let templates = cx.new(|_| TemplatesModel::default());
        let accounts = cx.new(|_| AccountsModel::default());
        let layout = ferrite_paths::Layout::new(root.clone());
        let jobs = cx.new(|_| JobsModel::new(layout.log_overflow_dir()));
        let catalog = cx.new(|_| CatalogModel::default());
        let icon_cache = layout.icon_cache_dir();
        let servers = cx.new(|_| ServersModel::new(icon_cache.clone()));
        let client = services.client().clone();
        let icons = cx.new(|cx| IconsModel::new(client, icon_cache, cx));
        let downloads = cx.new(|cx| DownloadsModel::new(&profiles, cx));
        let updates = cx.new(|_| UpdatesModel::default());
        let checks = cx.new(|cx| ChecksModel::new(&profiles, &jobs, cx));
        let launcher = services.launcher();
        drop(crate::background::run(move || {
            launcher.remove_half_copies()
        }));
        cx.set_global(AppState {
            root,
            services,
            settings,
            env_mirrors: Mirrors::from_env(),
            profiles: profiles.clone(),
            templates: templates.clone(),
            accounts: accounts.clone(),
            jobs,
            catalog,
            icons,
            servers,
            downloads,
            updates,
            checks,
            shell: None,
        });
        profiles.update(cx, |m, cx| m.reload(cx));
        templates.update(cx, |m, cx| m.reload(cx));
        accounts.update(cx, |m, cx| m.reload(cx));
    }

    pub fn get(cx: &App) -> &AppState {
        cx.global::<AppState>()
    }

    pub fn services(cx: &App) -> Services {
        cx.global::<AppState>().services.clone()
    }

    /// Show `route` in the main window.
    pub fn navigate(route: Route, cx: &mut App) {
        if let Some(shell) = AppState::get(cx).shell.as_ref().and_then(|s| s.upgrade()) {
            shell.update(cx, |shell, cx| shell.navigate(route, cx));
        }
    }

    /// Start the profile `id` from outside its page.
    pub fn play(id: &str, window: &mut Window, cx: &mut App) {
        if let Some(shell) = AppState::get(cx).shell.as_ref().and_then(|s| s.upgrade()) {
            shell.update(cx, |shell, cx| shell.play(id, window, cx));
        }
    }

    /// Whether the main window shows the page of the profile `id`.
    pub fn shows_profile(id: &str, cx: &App) -> bool {
        let shell = AppState::get(cx).shell.as_ref().and_then(|s| s.upgrade());
        shell.is_some_and(|s| s.read(cx).shows_profile(id, cx))
    }

    /// Show the tab `tab` of the page of the profile `id`.
    pub fn show_tab(id: &str, tab: ProfileTab, window: &mut Window, cx: &mut App) {
        if let Some(shell) = AppState::get(cx).shell.as_ref().and_then(|s| s.upgrade()) {
            shell.update(cx, |shell, cx| shell.show_tab(id, tab, window, cx));
        }
    }

    /// Whether the main window shows the tab `tab` of the profile `id`.
    pub fn shows_tab(id: &str, tab: ProfileTab, cx: &App) -> bool {
        let shell = AppState::get(cx).shell.as_ref().and_then(|s| s.upgrade());
        shell.is_some_and(|s| s.read(cx).shows_tab(id, tab, cx))
    }

    pub fn downloads(cx: &App) -> Entity<DownloadsModel> {
        AppState::get(cx).downloads.clone()
    }

    pub fn jobs(cx: &App) -> Entity<JobsModel> {
        AppState::get(cx).jobs.clone()
    }

    /// Reload what other programs (the `ferrite` command) may have
    /// changed: profiles and their defaults, templates and accounts.
    pub fn reload_from_disk(cx: &mut App) {
        let (profiles, templates, accounts, services) = {
            let s = AppState::get(cx);
            let services = s.services.clone();
            let (templates, accounts) = (s.templates.clone(), s.accounts.clone());
            (s.profiles.clone(), templates, accounts, services)
        };
        let defaults = crate::background::run(move || services.profiles().defaults());
        cx.spawn(async move |cx| {
            // What cannot be read is told where it is set.
            if let Ok(Ok(defaults)) = defaults.await {
                cx.update(|cx| Self::set_default_memory(defaults.max_memory_mb, cx));
            }
        })
        .detach();
        profiles.update(cx, |m, cx| m.reload(cx));
        templates.update(cx, |m, cx| m.reload(cx));
        accounts.update(cx, |m, cx| m.reload(cx));
    }

    /// Take the memory of the profiles that have no amount of their own.
    pub fn set_default_memory(mb: Option<u32>, cx: &mut App) {
        if AppState::get(cx).services.base_config().default_memory_mb == mb {
            return;
        }
        let state = cx.global_mut::<AppState>();
        let mut config = state.services.base_config().clone();
        config.default_memory_mb = mb;
        state.services = state.services.reconfigured(config);
        cx.refresh_windows();
    }

    /// Take new settings and the services built from them.
    pub fn set_settings(settings: AppSettings, services: Services, cx: &mut App) {
        let state = cx.global_mut::<AppState>();
        let mirrors_changed = state.settings.mirrors != settings.mirrors;
        state.settings = settings;
        state.services = services;
        if mirrors_changed {
            let catalog = state.catalog.clone();
            catalog.update(cx, |c, cx| c.clear(cx));
        }
        cx.refresh_windows();
    }

    pub fn updates(cx: &App) -> Entity<UpdatesModel> {
        AppState::get(cx).updates.clone()
    }

    pub fn checks(cx: &App) -> Entity<ChecksModel> {
        AppState::get(cx).checks.clone()
    }

    /// Which versions of mods there are to choose from.
    pub fn shown_versions(cx: &App) -> ShownVersions {
        AppState::get(cx).settings.shown_versions
    }

    /// Remember which versions to show, for every mod from now on.
    pub fn show_versions(shown: ShownVersions, cx: &mut App) {
        let state = cx.global_mut::<AppState>();
        if state.settings.shown_versions == shown {
            return;
        }
        state.settings.shown_versions = shown;
        if let Err(e) = state.settings.save(&state.root) {
            eprintln!("warning: {}", ferrite_app::Problem::from_error(&e));
        }
        let mut config = state.services.base_config().clone();
        config.shown_versions = shown;
        state.services = state.services.reconfigured(config);
        // Another version may be the newest now.
        let updates = state.updates.clone();
        updates.update(cx, |_, cx| cx.notify());
        cx.refresh_windows();
    }

    pub fn catalog(cx: &App) -> Entity<CatalogModel> {
        AppState::get(cx).catalog.clone()
    }
}

#[cfg(test)]
pub mod testing {
    use std::sync::Arc;

    use ferrite_launcher::LauncherConfig;
    use gpui::{TestAppContext, VisualTestContext};
    use gpui_component::Root;

    use super::*;

    /// How often to look for what a test waits for, every 5 ms. That is half
    /// a minute, and only a test that fails takes it: git needs more than five
    /// seconds for a few commits while many other programs run.
    pub const TRIES: usize = 6000;

    /// The app with these profiles in a folder of its own, and a window
    /// around the view that `build` makes.
    pub fn window_with<V: gpui::Render>(
        profiles: &[&str],
        cx: &mut TestAppContext,
        build: impl FnOnce(&mut Window, &mut gpui::Context<V>) -> V,
    ) -> (tempfile::TempDir, Entity<V>, VisualTestContext) {
        window_with_net(profiles, ferrite_app::services::default_client(), cx, build)
    }

    /// Where the Modrinth of [`window_with_net`] is.
    pub const MODRINTH: &str = "http://127.0.0.1:9/modrinth";

    /// The same, with `net` for what it asks the network.
    pub fn window_with_net<V: gpui::Render>(
        profiles: &[&str],
        net: ferrite_net::Client,
        cx: &mut TestAppContext,
        build: impl FnOnce(&mut Window, &mut gpui::Context<V>) -> V,
    ) -> (tempfile::TempDir, Entity<V>, VisualTestContext) {
        let dir = app_with(profiles, net, cx);
        let mut view = None;
        let window = cx.add_window(|window, cx| {
            let v = cx.new(|cx| build(window, cx));
            view = Some(v.clone());
            Root::new(v, window, cx)
        });
        let cx = VisualTestContext::from_window(window.into(), cx);
        (dir, view.unwrap(), cx)
    }

    /// The app with these profiles, without a window.
    pub fn app_with(
        profiles: &[&str],
        net: ferrite_net::Client,
        cx: &mut TestAppContext,
    ) -> tempfile::TempDir {
        cx.executor().allow_parking();
        let dir = tempfile::tempdir().unwrap();
        let mut config = LauncherConfig::new(dir.path());
        // Nothing answers there.
        config.endpoints.manifest_url = "http://127.0.0.1:9/manifest.json".into();
        config.mod_endpoints.modrinth_url = MODRINTH.into();
        let services = Services::with_stores(
            config,
            net,
            Arc::new(ferrite_accounts::MemoryStore::new()),
            Arc::new(ferrite_app::MemorySecrets::new()),
        );
        for name in profiles {
            let edit = Default::default();
            services.profiles().create(name, "1.21.1", &edit).unwrap();
        }
        cx.update(|cx| {
            gpui_component::init(cx);
            AppState::init(dir.path().into(), AppSettings::default(), services, cx);
        });
        wait_for(cx, |cx| {
            let state = AppState::get(cx);
            state.profiles.read(cx).loaded && state.accounts.read(cx).loaded
        });
        dir
    }

    /// A window with nothing in it but the dialogs that are opened.
    pub struct Empty;

    impl gpui::Render for Empty {
        fn render(
            &mut self,
            _: &mut Window,
            _: &mut gpui::Context<Self>,
        ) -> impl gpui::IntoElement {
            gpui::div()
        }
    }

    /// Press `keys` one after the other and release the last one, then say
    /// whether a dialog shows.
    pub fn press(keys: &'static str, cx: &mut VisualTestContext) -> bool {
        cx.run_until_parked();
        cx.simulate_keystrokes(keys);
        let last = keys.split(' ').next_back().unwrap();
        let keystroke = gpui::Keystroke::parse(last).unwrap();
        cx.simulate_event(gpui::KeyUpEvent { keystroke });
        cx.update(gpui_component::WindowExt::has_active_dialog)
    }

    /// Right-click `what` and press `keys` in the menu that opens.
    #[track_caller]
    pub fn in_menu_of(what: &'static str, keys: &'static str, cx: &mut VisualTestContext) {
        cx.run_until_parked();
        let at = cx.debug_bounds(what).unwrap_or_else(|| panic!("no {what}"));
        // Not on a button at its end.
        let at = at.origin + gpui::point(gpui::px(30.), gpui::px(12.));
        let (right, none) = (gpui::MouseButton::Right, gpui::Modifiers::none());
        cx.simulate_mouse_down(at, right, none);
        cx.simulate_mouse_up(at, right, none);
        cx.run_until_parked();
        cx.simulate_keystrokes(keys);
        cx.run_until_parked();
    }

    /// Wait until `what` shows.
    #[track_caller]
    pub fn wait_to_see(what: &'static str, cx: &mut VisualTestContext) {
        for _ in 0..TRIES {
            cx.run_until_parked();
            if cx.debug_bounds(what).is_some() {
                return;
            }
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        panic!("no {what}");
    }

    /// Wait until `rows` show in this order, from the top down. A change is
    /// on the disk before the list with it is read and shown again, and what
    /// is clicked until then is where it was before.
    #[track_caller]
    pub fn wait_for_order(rows: &[&'static str], cx: &mut VisualTestContext) {
        let mut tops = Vec::new();
        for _ in 0..TRIES {
            cx.run_until_parked();
            let places = rows.iter().map(|row| cx.debug_bounds(row));
            tops = places.map(|b| b.map(|b| b.top())).collect();
            if tops.iter().all(Option::is_some) && tops.is_sorted_by(|a, b| a < b) {
                return;
            }
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        panic!("not in the order {rows:?}: {tops:?}");
    }

    /// Drag `what` by its left end to `to` and let go there.
    #[track_caller]
    pub fn drag_to(what: &'static str, to: gpui::Point<gpui::Pixels>, cx: &mut VisualTestContext) {
        cx.run_until_parked();
        let from = cx.debug_bounds(what).unwrap_or_else(|| panic!("no {what}"));
        // Not on a switch or a button.
        let near = gpui::point(gpui::px(3.), gpui::px(3.));
        let from = from.origin + near;
        let (left, none) = (gpui::MouseButton::Left, gpui::Modifiers::none());
        cx.simulate_mouse_down(from, left, none);
        cx.simulate_mouse_move(from + near + near, left, none);
        cx.simulate_mouse_move(to, left, none);
        cx.simulate_mouse_up(to, left, none);
        cx.run_until_parked();
    }

    /// Drag `what` onto the middle of `onto`.
    #[track_caller]
    pub fn drag_onto(what: &'static str, onto: &'static str, cx: &mut VisualTestContext) {
        cx.run_until_parked();
        let to = cx.debug_bounds(onto).unwrap_or_else(|| panic!("no {onto}"));
        drag_to(what, to.center(), cx);
    }

    /// Wait for work on other threads until `done`.
    #[track_caller]
    pub fn wait_for(cx: &mut TestAppContext, done: impl Fn(&App) -> bool) {
        for _ in 0..TRIES {
            cx.run_until_parked();
            if cx.read(&done) {
                return;
            }
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        panic!("nothing happened");
    }
}
