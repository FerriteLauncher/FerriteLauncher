//! The settings page: a sign-in client id of one's own, CurseForge key
//! (kept in the keychain), downloads, appearance and mirrors.

use ferrite_app::secrets::CURSEFORGE_API_KEY;
use ferrite_app::{AppSettings, MemorySecrets, SecretStore as _, Services, ThemeSetting};
use gpui::{
    App, AppContext as _, Context, Entity, InteractiveElement as _, IntoElement,
    ParentElement as _, Render, SharedString, StatefulInteractiveElement as _, Styled as _, Window,
    div, prelude::FluentBuilder as _, px,
};
use gpui_component::button::{Button, ButtonGroup, ButtonVariants as _};
use gpui_component::input::{Input, InputState};
use gpui_component::notification::Notification;
use gpui_component::{
    ActiveTheme as _, Disableable as _, Icon, Selectable as _, Sizable as _, StyledExt as _,
    WindowExt as _, h_flex, v_flex,
};
use gpui_kit_assets::IconName;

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
    client_id: Entity<InputState>,
    curseforge_key: Entity<InputState>,
    /// The key as stored, to know whether it changed.
    stored_key: Option<String>,
    concurrency: Entity<InputState>,
    theme: ThemeSetting,
    mirrors: Vec<(&'static str, Entity<InputState>)>,
    mirrors_open: bool,
    error: Option<SharedString>,
    saving: bool,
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

        Self {
            client_id,
            curseforge_key,
            stored_key: None,
            concurrency,
            theme: settings.theme,
            mirrors,
            mirrors_open: settings.mirrors != Default::default(),
            error: None,
            saving: false,
        }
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
        self.error = None;
        let mut settings = AppState::get(cx).settings.clone();
        settings.microsoft_client_id = value(&self.client_id, cx);
        settings.concurrency = concurrency;
        settings.theme = self.theme;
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

/// Make `settings` current: services rebuilt from them, theme applied.
fn apply_settings(
    settings: AppSettings,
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
    let config = Services::config_from_settings(&state.root, &settings, env, &secrets);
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

impl Render for SettingsView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme().clone();
        let root = AppState::get(cx).root.clone();
        let env_key = key_from_env();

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

        div()
            .id("settings-scroll")
            .size_full()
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
                    )
                    .when_some(self.error.clone(), |d, e| {
                        d.child(div().text_sm().text_color(theme.danger).child(e))
                    })
                    .child(
                        h_flex().child(
                            Button::new("save-settings")
                                .primary()
                                .label(s::SAVE)
                                .loading(self.saving)
                                .disabled(self.saving)
                                .on_click(cx.listener(|this, _, window, cx| this.save(window, cx))),
                        ),
                    ),
            )
    }
}
