//! App-wide state: the services every flow uses, the settings, and the
//! model entities views observe.

use std::path::PathBuf;

use ferrite_app::{AppSettings, Mirrors, Services};
use gpui::{App, AppContext as _, Entity, Global};

use crate::models::{accounts::AccountsModel, jobs::JobsModel, profiles::ProfilesModel};

pub struct AppState {
    pub root: PathBuf,
    pub services: Services,
    pub settings: AppSettings,
    /// Mirrors from `FERRITE_*` variables; they win over the settings.
    pub env_mirrors: Mirrors,
    pub profiles: Entity<ProfilesModel>,
    pub accounts: Entity<AccountsModel>,
    pub jobs: Entity<JobsModel>,
}

impl Global for AppState {}

impl AppState {
    pub fn init(root: PathBuf, settings: AppSettings, services: Services, cx: &mut App) {
        let profiles = cx.new(|_| ProfilesModel::default());
        let accounts = cx.new(|_| AccountsModel::default());
        let jobs = cx.new(|_| JobsModel::default());
        cx.set_global(AppState {
            root,
            services,
            settings,
            env_mirrors: Mirrors::from_env(),
            profiles: profiles.clone(),
            accounts: accounts.clone(),
            jobs,
        });
        profiles.update(cx, |m, cx| m.reload(cx));
        accounts.update(cx, |m, cx| m.reload(cx));
    }

    pub fn get(cx: &App) -> &AppState {
        cx.global::<AppState>()
    }

    pub fn services(cx: &App) -> Services {
        cx.global::<AppState>().services.clone()
    }

    /// Reload what other programs (the `ferrite` command) may have
    /// changed: profiles and accounts.
    pub fn reload_from_disk(cx: &mut App) {
        let (profiles, accounts) = {
            let s = AppState::get(cx);
            (s.profiles.clone(), s.accounts.clone())
        };
        profiles.update(cx, |m, cx| m.reload(cx));
        accounts.update(cx, |m, cx| m.reload(cx));
    }

    /// Take new settings and the services built from them.
    pub fn set_settings(settings: AppSettings, services: Services, cx: &mut App) {
        let state = cx.global_mut::<AppState>();
        state.settings = settings;
        state.services = services;
        cx.refresh_windows();
    }
}
