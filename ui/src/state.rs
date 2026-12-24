//! App-wide state: the services every flow uses, the settings, and the
//! model entities views observe.

use std::path::PathBuf;

use ferrite_app::{AppSettings, Mirrors, Services};
use gpui::{App, AppContext as _, Entity, Global, WeakEntity, Window};

use crate::models::{
    accounts::AccountsModel, catalog::CatalogModel, downloads::DownloadsModel, icons::IconsModel,
    jobs::JobsModel, profiles::ProfilesModel, servers::ServersModel, templates::TemplatesModel,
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
    /// The main window's layout, for navigation from anywhere.
    pub shell: Option<WeakEntity<Shell>>,
}

impl Global for AppState {}

impl AppState {
    pub fn init(root: PathBuf, settings: AppSettings, services: Services, cx: &mut App) {
        let profiles = cx.new(|_| ProfilesModel::default());
        let templates = cx.new(|_| TemplatesModel::default());
        let accounts = cx.new(|_| AccountsModel::default());
        let jobs = cx.new(|_| JobsModel::default());
        let catalog = cx.new(|_| CatalogModel::default());
        let icon_cache = ferrite_paths::Layout::new(root.clone()).icon_cache_dir();
        let servers = cx.new(|_| ServersModel::new(icon_cache.clone()));
        let client = services.client().clone();
        let icons = cx.new(|cx| IconsModel::new(client, icon_cache, cx));
        let downloads = cx.new(|cx| DownloadsModel::new(&profiles, cx));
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

    pub fn downloads(cx: &App) -> Entity<DownloadsModel> {
        AppState::get(cx).downloads.clone()
    }

    pub fn jobs(cx: &App) -> Entity<JobsModel> {
        AppState::get(cx).jobs.clone()
    }

    /// Reload what other programs (the `ferrite` command) may have
    /// changed: profiles, templates and accounts.
    pub fn reload_from_disk(cx: &mut App) {
        let (profiles, templates, accounts) = {
            let s = AppState::get(cx);
            (s.profiles.clone(), s.templates.clone(), s.accounts.clone())
        };
        profiles.update(cx, |m, cx| m.reload(cx));
        templates.update(cx, |m, cx| m.reload(cx));
        accounts.update(cx, |m, cx| m.reload(cx));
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

    pub fn catalog(cx: &App) -> Entity<CatalogModel> {
        AppState::get(cx).catalog.clone()
    }
}
