//! The settings page: the memory of all profiles, a sign-in client id of
//! one's own, CurseForge key (kept in the keychain), downloads, appearance,
//! what Discord shows, and mirrors.

use ferrite_app::secrets::CURSEFORGE_API_KEY;
use ferrite_app::{
    AppSettings, DiscordPresence, MemorySecrets, OnClose, SecretStore as _, Services, ThemeSetting,
};
use gpui::{
    App, AppContext as _, Context, Entity, InteractiveElement as _, IntoElement,
    ParentElement as _, Render, SharedString, StatefulInteractiveElement as _, Styled as _, Window,
    div, prelude::FluentBuilder as _, px,
};
use gpui_component::button::{Button, ButtonGroup, ButtonVariants as _};
use gpui_component::input::{Input, InputState};
use gpui_component::notification::Notification;
use gpui_component::switch::Switch;
use gpui_component::{
    ActiveTheme as _, Disableable as _, Icon, Selectable as _, Sizable as _, StyledExt as _,
    WindowExt as _, h_flex, v_flex,
};
use gpui_kit_assets::IconName;

use super::memory_field::{MemoryField, MemoryOf};
use crate::background;
use crate::state::AppState;
use crate::strings as s;
use crate::widgets::{help, nav_item};

const KEY_VARIABLE: &str = "FERRITE_CURSEFORGE_API_KEY";

fn key_from_env() -> bool {
    std::env::var(KEY_VARIABLE).is_ok_and(|k| !k.trim().is_empty())
}

/// Read the CurseForge key from the keychain after start-up and put it
/// into the services. A keychain that cannot be read leaves it unset.
pub fn load_curseforge_key(cx: &mut App) {
    if key_from_env() {
        return;
    }
    let services = AppState::services(cx);
    let read = background::run(move || services.secrets().get(CURSEFORGE_API_KEY));
    cx.spawn(async move |cx| {
        if let Ok(Ok(Some(key))) = read.await {
            cx.update(|cx| {
                let state = AppState::get(cx);
                let mut config = state.services.base_config().clone();
                config.mod_endpoints.curseforge_api_key = Some(key);
                let services = state.services.reconfigured(config);
                let settings = state.settings.clone();
                AppState::set_settings(settings, services, cx);
            });
        }
    })
    .detach();
}

pub struct SettingsView {
    memory: Entity<MemoryField>,
    /// The default memory when `memory` was last filled in from it.
    saved_memory: Option<u32>,
    client_id: Entity<InputState>,
    curseforge_key: Entity<InputState>,
    /// The key as stored, to know whether it changed.
    stored_key: Option<String>,
    concurrency: Entity<InputState>,
    theme: ThemeSetting,
    on_close: OnClose,
    discord_presence: DiscordPresence,
    discord_while_open: bool,
    /// The desktop shows no tray icons.
    no_tray: bool,
    mirrors: Vec<(&'static str, Entity<InputState>)>,
    mirrors_open: bool,
    error: Option<SharedString>,
    saving: bool,
    /// The network helper of the Windows sandbox answers.
    helper_running: bool,
    /// It is being installed or removed.
    helper_busy: bool,
}

impl SettingsView {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let settings = AppState::get(cx).settings.clone();
        let text = |value: Option<&str>,
                    placeholder: &str,
                    window: &mut Window,
                    cx: &mut Context<Self>| {
            let value = value.unwrap_or_default().to_owned();
            let placeholder = placeholder.to_owned();
            cx.new(|cx| {
                InputState::new(window, cx)
                    .placeholder(placeholder)
                    .default_value(value)
            })
        };
        let client_id = text(
            settings.microsoft_client_id.as_deref(),
            s::CLIENT_ID_PLACEHOLDER,
            window,
            cx,
        );
        let curseforge_key = cx.new(|cx| InputState::new(window, cx).masked(true));
        let concurrency = text(
            settings.concurrency.map(|c| c.to_string()).as_deref(),
            "16",
            window,
            cx,
        );
        let mut m = settings.mirrors.clone();
        let mirrors = m
            .fields_mut()
            .into_iter()
            .map(|(label, value)| {
                let value = value.clone();
                (label, text(value.as_deref(), "default", window, cx))
            })
            .collect();

        // The key is read from the keychain on a worker thread.
        if !key_from_env() {
            let services = AppState::services(cx);
            let read = background::run(move || services.secrets().get(CURSEFORGE_API_KEY));
            cx.spawn_in(window, async move |this, cx| {
                if let Ok(Ok(Some(key))) = read.await {
                    this.update_in(cx, |this, window, cx| {
                        this.curseforge_key
                            .update(cx, |input, cx| input.set_value(key.clone(), window, cx));
                        this.stored_key = Some(key);
                    })
                    .ok();
                }
            })
            .detach();
        }

        cx.spawn(async move |this, cx| {
            let no_tray = !crate::tray::available().await;
            this.update(cx, |this, cx| {
                this.no_tray = no_tray;
                cx.notify();
            })
            .ok();
        })
        .detach();

        let saved_memory = default_memory(cx);
        let of = MemoryOf::AllProfiles;
        let memory = cx.new(|cx| MemoryField::new(of, saved_memory, window, cx));
        cx.observe_global_in::<AppState>(window, |this, window, cx| this.follow_memory(window, cx))
            .detach();

        Self {
            memory,
            saved_memory,
            client_id,
            curseforge_key,
            stored_key: None,
            concurrency,
            theme: settings.theme,
            on_close: settings.on_close,
            discord_presence: settings.discord_presence,
            discord_while_open: settings.discord_while_open,
            no_tray: false,
            mirrors,
            mirrors_open: settings.mirrors != Default::default(),
            error: None,
            saving: false,
            helper_running: ferrite_launcher::network_helper::is_running(),
            helper_busy: false,
        }
    }

    /// Install or remove the network helper of the Windows sandbox, which
    /// Windows asks an administrator for, and keep the choice.
    fn turn_network_rules(&mut self, on: bool, window: &mut Window, cx: &mut Context<Self>) {
        use ferrite_launcher::network_helper;
        self.helper_busy = true;
        cx.notify();
        let state = AppState::get(cx);
        let root = state.root.clone();
        let mut settings = state.settings.clone();
        let work = background::run(move || -> Result<AppSettings, String> {
            let done = match on {
                true => network_helper::install(),
                false => network_helper::uninstall(),
            };
            done.map_err(|e| e.to_string())?;
            settings.windows_network_rules = on;
            (settings.save(&root)).map_err(|e| ferrite_app::Problem::from_error(&e).full_text())?;
            Ok(settings)
        });
        cx.spawn_in(window, async move |this, cx| {
            let result = work.await.and_then(|r| r);
            this.update_in(cx, |this, window, cx| {
                this.helper_busy = false;
                this.helper_running = network_helper::is_running();
                match result {
                    Ok(saved) => {
                        let services = AppState::services(cx);
                        AppState::set_settings(saved, services, cx);
                        let done = match on {
                            true => s::WINDOWS_NETWORK_RULES_DONE,
                            false => s::WINDOWS_NETWORK_RULES_REMOVED,
                        };
                        window.push_notification(Notification::success(done), cx);
                    }
                    Err(e) => window.push_notification(Notification::error(e), cx),
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// Show a default memory that was set with the `ferrite` command. An
    /// amount that was chosen here and is not saved yet stays.
    fn follow_memory(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let now = default_memory(cx);
        if now == self.saved_memory {
            return;
        }
        if self.memory.read(cx).value() == Ok(self.saved_memory) {
            self.memory.update(cx, |m, cx| m.set_value(now, window, cx));
        }
        self.saved_memory = now;
    }

    fn save(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let value = |input: &Entity<InputState>, cx: &App| {
            let v = input.read(cx).value().trim().to_owned();
            (!v.is_empty()).then_some(v)
        };
        let concurrency = match value(&self.concurrency, cx) {
            None => None,
            Some(v) => match v.parse::<usize>() {
                Ok(n) if (1..=64).contains(&n) => Some(n),
                _ => {
                    self.error = Some(s::INVALID_CONCURRENCY.into());
                    cx.notify();
                    return;
                }
            },
        };
        let memory = match self.memory.read(cx).value() {
            Ok(memory) => memory,
            Err(why) => {
                self.error = Some(why.into());
                cx.notify();
                return;
            }
        };
        let memory_changed = memory != self.saved_memory;
        self.error = None;
        let mut settings = AppState::get(cx).settings.clone();
        settings.microsoft_client_id = value(&self.client_id, cx);
        settings.concurrency = concurrency;
        settings.theme = self.theme;
        settings.on_close = self.on_close;
        settings.discord_presence = self.discord_presence;
        settings.discord_while_open = self.discord_while_open;
        let mirror_values: Vec<Option<String>> = self
            .mirrors
            .iter()
            .map(|(_, input)| value(input, cx))
            .collect();
        for ((_, field), v) in settings.mirrors.fields_mut().into_iter().zip(mirror_values) {
            *field = v;
        }
        let key = value(&self.curseforge_key, cx);
        let key_changed = !key_from_env() && key != self.stored_key;

        let state = AppState::get(cx);
        let root = state.root.clone();
        let services = state.services.clone();
        let env = state.env_mirrors.clone();
        let to_save = settings.clone();
        let key_to_store = key.clone();
        let work = background::run(move || -> Result<(), String> {
            to_save
                .save(&root)
                .map_err(|e| ferrite_app::Problem::from_error(&e).full_text())?;
            if memory_changed {
                let set = services.profiles().set_default_memory(memory);
                set.map_err(|e| ferrite_app::Problem::from_error(&e).full_text())?;
            }
            if key_changed {
                let stored = match &key_to_store {
                    Some(k) => services.secrets().set(CURSEFORGE_API_KEY, k),
                    None => services.secrets().delete(CURSEFORGE_API_KEY),
                };
                stored.map_err(|e| format!("{}: {e}", s::KEYCHAIN_FAILED))?;
            }
            Ok(())
        });
        self.saving = true;
        cx.notify();
        cx.spawn_in(window, async move |this, cx| {
            let result = work.await.and_then(|r| r);
            this.update_in(cx, |this, window, cx| {
                this.saving = false;
                match result {
                    Ok(()) => {
                        if key_changed {
                            this.stored_key = key.clone();
                        }
                        apply_settings(
                            settings,
                            memory,
                            key.or_else(|| this.stored_key.clone()),
                            &env,
                            window,
                            cx,
                        );
                        window.push_notification(Notification::success(s::SAVED), cx);
                    }
                    Err(e) => window.push_notification(Notification::error(e), cx),
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }
}

fn default_memory(cx: &App) -> Option<u32> {
    AppState::get(cx).services.base_config().default_memory_mb
}

/// Make `settings` current: services rebuilt from them, theme applied.
fn apply_settings(
    settings: AppSettings,
    memory: Option<u32>,
    key: Option<String>,
    env: &ferrite_app::Mirrors,
    window: &mut Window,
    cx: &mut App,
) {
    let state = AppState::get(cx);
    let secrets = MemorySecrets::new();
    if let Some(k) = &key {
        let _ = secrets.set(CURSEFORGE_API_KEY, k);
    }
    let mut config = Services::config_from_settings(&state.root, &settings, env, &secrets);
    config.default_memory_mb = memory;
    let services = state.services.reconfigured(config);
    let theme = settings.theme;
    AppState::set_settings(settings, services, cx);
    crate::theme::apply(theme, Some(window), cx);
}

fn field(
    label: &'static str,
    help: Option<&'static str>,
    control: impl IntoElement,
    cx: &App,
) -> impl IntoElement {
    let theme = cx.theme();
    v_flex()
        .gap_1p5()
        .child(div().text_sm().font_medium().child(label))
        .child(control)
        .when_some(help, |d, help| {
            d.child(
                div()
                    .text_xs()
                    .text_color(theme.muted_foreground)
                    .child(help),
            )
        })
}

impl SettingsView {
    fn render_network_rules(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let on = AppState::get(cx).settings.windows_network_rules;
        let is_stopped = on && !self.helper_running && !self.helper_busy;
        field(
            s::WINDOWS_NETWORK_RULES,
            Some(s::WINDOWS_NETWORK_RULES_HELP),
            v_flex()
                .gap_1p5()
                .child(
                    Switch::new("windows-network-rules")
                        .small()
                        .checked(on)
                        .disabled(self.helper_busy)
                        .label(s::WINDOWS_NETWORK_RULES_SWITCH)
                        .on_click(cx.listener(|this, on: &bool, window, cx| {
                            this.turn_network_rules(*on, window, cx);
                        })),
                )
                .when(is_stopped, |d| {
                    d.child(
                        div()
                            .text_xs()
                            .text_color(cx.theme().warning)
                            .child(s::WINDOWS_NETWORK_RULES_STOPPED),
                    )
                }),
            cx,
        )
    }
}

impl Render for SettingsView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme().clone();
        let root = AppState::get(cx).root.clone();
        let env_key = key_from_env();
        let profiles = AppState::get(cx).profiles.read(cx).profiles.iter();
        let own_memory: Vec<String> = profiles
            .filter_map(|p| Some((&p.name, p.max_memory_mb?)))
            .map(|(name, mb)| s::with_size(name, mb))
            .collect();

        let theme_buttons = ButtonGroup::new("theme")
            .outline()
            .small()
            .children(ThemeSetting::ALL.into_iter().map(|t| {
                let label = match t {
                    ThemeSetting::System => s::THEME_SYSTEM,
                    ThemeSetting::Light => s::THEME_LIGHT,
                    ThemeSetting::Dark => s::THEME_DARK,
                    ThemeSetting::Black => s::THEME_BLACK,
                };
                Button::new(t.key()).label(label).selected(self.theme == t)
            }))
            .on_click(cx.listener(|this, selected: &Vec<usize>, _, cx| {
                if let Some(i) = selected.first() {
                    this.theme = ThemeSetting::ALL[*i];
                    cx.notify();
                }
            }));

        let on_close_buttons = ButtonGroup::new("on-close")
            .outline()
            .small()
            .children(OnClose::ALL.into_iter().enumerate().map(|(ix, c)| {
                let label = match c {
                    OnClose::Quit => s::ON_CLOSE_QUIT,
                    OnClose::StayWhileRunning => s::ON_CLOSE_STAY_WHILE_RUNNING,
                    OnClose::Stay => s::ON_CLOSE_STAY,
                };
                Button::new(("on-close", ix))
                    .label(label)
                    .selected(self.on_close == c)
            }))
            .on_click(cx.listener(|this, selected: &Vec<usize>, _, cx| {
                if let Some(i) = selected.first() {
                    this.on_close = OnClose::ALL[*i];
                    cx.notify();
                }
            }));

        let discord_buttons = ButtonGroup::new("discord-presence")
            .outline()
            .small()
            .children(DiscordPresence::ALL.into_iter().enumerate().map(|(ix, d)| {
                let label = match d {
                    DiscordPresence::Off => s::DISCORD_PRESENCE_OFF,
                    DiscordPresence::Game => s::DISCORD_PRESENCE_GAME,
                    DiscordPresence::GameAndProfile => s::DISCORD_PRESENCE_GAME_AND_PROFILE,
                };
                Button::new(("discord-presence", ix))
                    .label(label)
                    .selected(self.discord_presence == d)
            }))
            .on_click(cx.listener(|this, selected: &Vec<usize>, _, cx| {
                if let Some(i) = selected.first() {
                    this.discord_presence = DiscordPresence::ALL[*i];
                    cx.notify();
                }
            }));
        let discord_off = self.discord_presence == DiscordPresence::Off;
        let discord_while_open = Switch::new("discord-while-open")
            .small()
            .checked(self.discord_while_open && !discord_off)
            .disabled(discord_off)
            .label(s::DISCORD_WHILE_OPEN)
            .on_click(cx.listener(|this, on: &bool, _, cx| {
                this.discord_while_open = *on;
                cx.notify();
            }));

        let mut mirrors = v_flex().gap_3();
        if self.mirrors_open {
            mirrors = mirrors.child(help(s::MIRRORS_HELP, cx));
            for (label, input) in &self.mirrors {
                mirrors = mirrors.child(
                    h_flex()
                        .gap_3()
                        .child(div().w(px(160.)).flex_shrink_0().text_sm().child(*label))
                        .child(div().flex_1().child(Input::new(input).small())),
                );
            }
        }

        let page = div()
            .id("settings-scroll")
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .child(
                v_flex()
                    .max_w(px(640.))
                    .px_6()
                    .py_5()
                    .gap_5()
                    .child(div().text_2xl().font_semibold().child(s::SETTINGS_TITLE))
                    .child(field(
                        s::DATA_FOLDER,
                        None,
                        h_flex()
                            .gap_2()
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .truncate()
                                    .text_sm()
                                    .text_color(theme.muted_foreground)
                                    .child(root.display().to_string()),
                            )
                            .child(
                                Button::new("open-root")
                                    .outline()
                                    .small()
                                    .icon(Icon::new(IconName::FolderOpen))
                                    .label(s::OPEN)
                                    .on_click(move |_, _, cx| cx.open_with_system(&root)),
                            ),
                        cx,
                    ))
                    .child(field(
                        s::MEMORY_FOR_ALL,
                        Some(s::MEMORY_FOR_ALL_HELP),
                        v_flex()
                            .gap_1p5()
                            .child(self.memory.clone())
                            .when(!own_memory.is_empty(), |d| {
                                d.child(help(s::own_memory(&own_memory), cx))
                            }),
                        cx,
                    ))
                    .child(field(
                        s::ON_CLOSE,
                        None,
                        v_flex()
                            .gap_1p5()
                            .child(on_close_buttons)
                            .child(help(s::ON_CLOSE_HELP, cx))
                            .when(self.no_tray, |d| {
                                d.child(div().text_xs().text_color(theme.warning).child(s::NO_TRAY))
                            }),
                        cx,
                    ))
                    .when(ferrite_launcher::network_helper::EXISTS, |d| {
                        d.child(self.render_network_rules(cx))
                    })
                    .child(field(
                        s::CLIENT_ID,
                        Some(s::CLIENT_ID_HELP),
                        Input::new(&self.client_id),
                        cx,
                    ))
                    .child(field(
                        s::CURSEFORGE_KEY,
                        Some(if env_key {
                            s::CURSEFORGE_KEY_FROM_ENV
                        } else {
                            s::CURSEFORGE_KEY_HELP
                        }),
                        Input::new(&self.curseforge_key)
                            .mask_toggle()
                            .disabled(env_key),
                        cx,
                    ))
                    .child(field(
                        s::CONCURRENCY,
                        None,
                        div().w(px(120.)).child(Input::new(&self.concurrency)),
                        cx,
                    ))
                    .child(field(s::THEME, None, theme_buttons, cx))
                    .child(field(
                        s::DISCORD_PRESENCE,
                        Some(s::DISCORD_PRESENCE_HELP),
                        v_flex()
                            .gap_1p5()
                            .child(discord_buttons)
                            .child(discord_while_open),
                        cx,
                    ))
                    .child(
                        v_flex()
                            .gap_3()
                            .child(
                                nav_item(
                                    "mirrors-toggle",
                                    if self.mirrors_open {
                                        IconName::ChevronDown
                                    } else {
                                        IconName::ChevronRight
                                    },
                                    s::MIRRORS,
                                    false,
                                    false,
                                    cx,
                                )
                                .px_0()
                                .on_click(cx.listener(
                                    |this, _, _, cx| {
                                        this.mirrors_open = !this.mirrors_open;
                                        cx.notify();
                                    },
                                )),
                            )
                            .child(mirrors),
                    ),
            );
        // Always in view, whatever was changed above.
        let save = h_flex()
            .flex_none()
            .gap_4()
            .px_6()
            .py_3()
            .border_t_1()
            .border_color(theme.border)
            .child(
                Button::new("save-settings")
                    .primary()
                    .label(s::SAVE)
                    .loading(self.saving)
                    .disabled(self.saving)
                    .on_click(cx.listener(|this, _, window, cx| this.save(window, cx))),
            )
            .when_some(self.error.clone(), |d, e| {
                d.child(div().text_sm().text_color(theme.danger).child(e))
            });
        v_flex().size_full().child(page).child(save)
    }
}

#[cfg(test)]
mod tests {
    use gpui::TestAppContext;

    use super::*;
    use crate::state::testing::{wait_for, window_with};

    #[gpui::test]
    fn the_default_memory_is_saved_and_followed(cx: &mut TestAppContext) {
        let (dir, view, mut cx) = window_with(&["A"], cx, SettingsView::new);
        let layout = ferrite_paths::Layout::new(dir.path());
        let set = |mb: Option<u32>, cx: &mut gpui::VisualTestContext| {
            cx.update(|window, cx| {
                let memory = view.read(cx).memory.clone();
                memory.update(cx, |m, cx| m.set_value(mb, window, cx));
                view.update(cx, |v, cx| v.save(window, cx));
            });
            wait_for(cx, |cx| !view.read(cx).saving);
        };
        let shown =
            |cx: &gpui::VisualTestContext| cx.read(|cx| view.read(cx).memory.read(cx).value());

        // Saving without an amount writes none.
        set(None, &mut cx);
        assert!(!layout.profile_defaults_file().exists());
        set(Some(6144), &mut cx);
        let store = ferrite_launcher::ProfileStore::new(layout);
        assert_eq!(store.defaults().unwrap().max_memory_mb, Some(6144));
        assert_eq!(cx.read(default_memory), Some(6144));

        // Set with the command meanwhile.
        cx.update(|_, cx| AppState::set_default_memory(Some(2048), cx));
        cx.run_until_parked();
        assert_eq!(shown(&cx), Ok(Some(2048)));
        // What is chosen here and not saved stays.
        cx.update(|window, cx| {
            let memory = view.read(cx).memory.clone();
            memory.update(cx, |m, cx| m.set_value(Some(5120), window, cx));
        });
        cx.update(|_, cx| AppState::set_default_memory(Some(3072), cx));
        cx.run_until_parked();
        assert_eq!(shown(&cx), Ok(Some(5120)));
    }

    #[gpui::test]
    fn what_discord_shows_is_saved(cx: &mut TestAppContext) {
        let (dir, view, mut cx) = window_with(&[], cx, SettingsView::new);
        assert!(!view.read_with(&cx, |v, _| v.discord_while_open));
        cx.update(|window, cx| {
            view.update(cx, |v, cx| {
                v.discord_presence = DiscordPresence::Game;
                v.discord_while_open = true;
                v.save(window, cx);
            });
        });
        wait_for(&mut cx, |cx| !view.read(cx).saving);
        let saved = AppSettings::load(dir.path()).unwrap();
        assert_eq!(saved.discord_presence, DiscordPresence::Game);
        assert!(saved.discord_while_open);
    }
}
