//! The Versions & Java tab: name, Minecraft and loader versions, Java,
//! memory, window size and account of a profile.

use std::path::PathBuf;

use ferrite_app::Problem;
use ferrite_app::flows::profile::{self, Note, SaveError};
use ferrite_launcher::{HeapSource, JavaSetting, Profile, ProfileEdit, Resolution, VersionCheck};
use gpui::{
    App, AppContext as _, Context, Entity, IntoElement, ParentElement as _, PathPromptOptions,
    Render, SharedString, Styled as _, Window, div, prelude::FluentBuilder as _, px,
};
use gpui_component::button::{Button, ButtonGroup, ButtonVariants as _};
use gpui_component::input::{Input, InputState};
use gpui_component::notification::Notification;
use gpui_component::select::{Select, SelectEvent, SelectState};
use gpui_component::switch::Switch;
use gpui_component::{
    ActiveTheme as _, Disableable as _, IndexPath, Selectable as _, Sizable as _, WindowExt as _,
    h_flex, v_flex,
};

use super::memory_field::{MemoryField, MemoryOf};
use super::new_profile::check_panel;
use super::problem::problem_panel;
use super::version_fields::{VersionFields, label_row, tall_label_row};
use crate::background;
use crate::state::AppState;
use crate::strings as s;
use crate::widgets::help;

#[derive(Clone, Copy, PartialEq, Eq)]
enum JavaMode {
    Auto,
    Version,
    Path,
}

pub struct VersionsTab {
    id: String,
    name: Entity<InputState>,
    /// The profile's name when `name` was last filled in from it.
    saved_name: String,
    fields: Entity<VersionFields>,
    java_mode: JavaMode,
    java_version: Entity<InputState>,
    java_path: Entity<InputState>,
    download_java: bool,
    memory: Entity<MemoryField>,
    /// The first heap size. Hardly anybody needs it, so it only shows when
    /// it is set or asked for.
    min_memory: Entity<InputState>,
    min_open: bool,
    width: Entity<InputState>,
    height: Entity<InputState>,
    account: Entity<SelectState<Vec<SharedString>>>,
    /// Account ids in the order of the account picker; `None` first.
    account_ids: Vec<Option<String>>,
    chosen_account: Option<String>,
    failed_check: Option<VersionCheck>,
    problem: Option<Problem>,
    notes: Vec<Note>,
    saving: bool,
}

fn input(
    value: impl Into<SharedString>,
    placeholder: &str,
    window: &mut Window,
    cx: &mut App,
) -> Entity<InputState> {
    let (value, placeholder) = (value.into(), placeholder.to_owned());
    cx.new(|cx| {
        InputState::new(window, cx)
            .placeholder(placeholder)
            .default_value(value)
    })
}

fn opt(v: Option<u32>) -> String {
    v.map(|v| v.to_string()).unwrap_or_default()
}

impl VersionsTab {
    pub fn new(profile: &Profile, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let loader = profile.loader.as_ref().map(|l| l.kind);
        let loader_version = profile.loader.as_ref().and_then(|l| l.version.clone());
        let version = profile.version.clone();
        let fields = cx.new(|cx| VersionFields::new(version, loader, loader_version, window, cx));
        let mut last = fields.read(cx).values();
        cx.observe(&fields, move |this, fields, cx| {
            // A changed version makes an earlier check outdated.
            let now = fields.read(cx).values();
            if now != last {
                last = now;
                this.failed_check = None;
                cx.notify();
            }
        })
        .detach();
        let (java_mode, java_version, java_path) = match &profile.java {
            JavaSetting::Auto => (JavaMode::Auto, String::new(), String::new()),
            JavaSetting::Version { major } => (JavaMode::Version, major.to_string(), String::new()),
            JavaSetting::Path { path } => {
                (JavaMode::Path, String::new(), path.display().to_string())
            }
        };
        let account = cx.new(|cx| SelectState::new(Vec::<SharedString>::new(), None, window, cx));
        cx.subscribe_in(
            &account,
            window,
            |this, state, e: &SelectEvent<Vec<SharedString>>, _, cx| {
                if let SelectEvent::Confirm(_) = e
                    && let Some(i) = state.read(cx).selected_index(cx)
                {
                    this.chosen_account = this.account_ids.get(i.row).cloned().flatten();
                }
            },
        )
        .detach();
        let accounts = AppState::get(cx).accounts.clone();
        cx.observe_in(&accounts, window, |this, _, window, cx| {
            this.sync_accounts(window, cx)
        })
        .detach();
        let profiles = AppState::get(cx).profiles.clone();
        cx.observe_in(&profiles, window, |this, _, window, cx| {
            this.follow_name(window, cx)
        })
        .detach();
        let (of, mb) = (MemoryOf::Profile, profile.max_memory_mb);
        let memory = cx.new(|cx| MemoryField::new(of, mb, window, cx));
        // It tells whether the amount counts.
        cx.observe(&memory, |_, _, cx| cx.notify()).detach();
        let mut this = Self {
            id: profile.id.clone(),
            name: input(profile.name.clone(), "", window, cx),
            saved_name: profile.name.clone(),
            fields,
            java_mode,
            java_version: input(java_version, "21", window, cx),
            java_path: input(java_path, "/usr/lib/jvm/java-21/bin/java", window, cx),
            download_java: profile.download_java,
            memory,
            min_memory: input(opt(profile.min_memory_mb), s::DEFAULT, window, cx),
            min_open: profile.min_memory_mb.is_some(),
            width: input(opt(profile.resolution.map(|r| r.width)), "854", window, cx),
            height: input(opt(profile.resolution.map(|r| r.height)), "480", window, cx),
            account,
            account_ids: Vec::new(),
            chosen_account: profile.account.clone(),
            failed_check: None,
            problem: None,
            notes: Vec::new(),
            saving: false,
        };
        this.sync_accounts(window, cx);
        this
    }

    /// Show the new name of a profile that was renamed elsewhere, so that
    /// Save does not bring the old one back. A name typed here stays.
    fn follow_name(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let profiles = AppState::get(cx).profiles.read(cx);
        let Some(now) = profiles.get(&self.id).map(|p| p.name.clone()) else {
            return;
        };
        if now == self.saved_name {
            return;
        }
        if self.name.read(cx).value().trim() == self.saved_name {
            self.name
                .update(cx, |i, cx| i.set_value(now.clone(), window, cx));
        }
        self.saved_name = now;
    }

    fn sync_accounts(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let model = AppState::get(cx).accounts.read(cx);
        let mut names: Vec<SharedString> = vec![s::DEFAULT_ACCOUNT.into()];
        let mut ids = vec![None];
        for a in &model.accounts.accounts {
            names.push(a.name().to_owned().into());
            ids.push(Some(a.id()));
        }
        // An account the profile names that is not stored (any more).
        if let Some(chosen) = &self.chosen_account
            && model.accounts.find(Some(chosen)).is_none()
        {
            names.push(chosen.clone().into());
            ids.push(Some(chosen.clone()));
        }
        let selected = match &self.chosen_account {
            None => 0,
            Some(c) => {
                let found = model.accounts.find(Some(c)).map(|a| a.id());
                ids.iter()
                    .position(|i| i.as_deref() == Some(found.as_deref().unwrap_or(c)))
                    .unwrap_or(0)
            }
        };
        self.account_ids = ids;
        self.account.update(cx, |s, cx| {
            s.set_items(names, window, cx);
            s.set_selected_index(Some(IndexPath::new(selected)), window, cx);
        });
    }

    /// The edit from the form, compared with `p`; `Err` names what is
    /// invalid.
    fn edit(&self, p: &Profile, cx: &App) -> Result<ProfileEdit, String> {
        let text = |i: &Entity<InputState>| i.read(cx).value().trim().to_owned();
        let number = |i: &Entity<InputState>| -> Result<Option<u32>, String> {
            let t = text(i);
            if t.is_empty() {
                return Ok(None);
            }
            t.parse()
                .map(Some)
                .map_err(|_| s::INVALID_NUMBER.to_owned())
        };
        let mut e = ProfileEdit::default();
        let name = text(&self.name);
        if name != p.name {
            e.name = Some(name);
        }
        let f = self.fields.read(cx);
        if f.version != p.version {
            e.version = Some(f.version.clone());
        }
        let loader = p.loader.as_ref().map(|l| l.kind);
        if f.loader != loader {
            e.loader = Some(f.loader);
        }
        let pinned = p.loader.as_ref().and_then(|l| l.version.clone());
        if f.loader_version != pinned {
            e.loader_version = Some(f.loader_version.clone());
        }
        let java = match self.java_mode {
            JavaMode::Auto => JavaSetting::Auto,
            JavaMode::Version => {
                let major = text(&self.java_version)
                    .parse()
                    .ok()
                    .filter(|m| (5..=99).contains(m))
                    .ok_or_else(|| s::INVALID_JAVA_VERSION.to_owned())?;
                JavaSetting::Version { major }
            }
            JavaMode::Path => JavaSetting::Path {
                path: PathBuf::from(text(&self.java_path)),
            },
        };
        if java != p.java {
            e.java = Some(java);
        }
        if self.download_java != p.download_java {
            e.download_java = Some(self.download_java);
        }
        let max = self.memory.read(cx).value()?;
        if max != p.max_memory_mb {
            e.max_memory_mb = Some(max);
        }
        let min = number(&self.min_memory)?;
        if min != p.min_memory_mb {
            e.min_memory_mb = Some(min);
        }
        let resolution = match (number(&self.width)?, number(&self.height)?) {
            (Some(width), Some(height)) => Some(Resolution { width, height }),
            (None, None) => None,
            _ => return Err(s::INVALID_RESOLUTION.to_owned()),
        };
        if resolution != p.resolution {
            e.resolution = Some(resolution);
        }
        if self.chosen_account != p.account {
            e.account = Some(self.chosen_account.clone());
        }
        Ok(e)
    }

    fn save(&mut self, force: bool, window: &mut Window, cx: &mut Context<Self>) {
        let Some(p) = AppState::get(cx).profiles.read(cx).get(&self.id).cloned() else {
            return;
        };
        let edit = match self.edit(&p, cx) {
            Ok(e) => e,
            Err(why) => {
                self.problem = Some(Problem::new(why));
                cx.notify();
                return;
            }
        };
        if edit.is_empty() {
            window.push_notification(Notification::info(s::NOTHING_CHANGED), cx);
            return;
        }
        let services = AppState::services(cx);
        let id = self.id.clone();
        let work =
            background::run(move || profile::update(&services.launcher(), &id, &edit, force));
        self.saving = true;
        self.problem = None;
        self.notes.clear();
        cx.notify();
        cx.spawn_in(window, async move |this, cx| {
            let result = work.await;
            this.update_in(cx, |this, window, cx| {
                this.saving = false;
                match result {
                    Ok(Ok(saved)) => {
                        this.failed_check = None;
                        this.notes = saved.notes.clone();
                        for w in saved.check.iter().flat_map(|c| &c.warnings) {
                            window.push_notification(Notification::warning(w.clone()), cx);
                        }
                        let profiles = AppState::get(cx).profiles.clone();
                        profiles.update(cx, |m, cx| m.put(saved.profile, cx));
                        window.push_notification(Notification::success(s::PROFILE_SAVED), cx);
                    }
                    Ok(Err(SaveError::VersionCheckFailed(check))) => {
                        this.failed_check = Some(check)
                    }
                    Ok(Err(e)) => this.problem = Some(Problem::from_error(&e)),
                    Err(e) => this.problem = Some(Problem::new(e)),
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    fn browse_java(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let paths = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: Some(s::JAVA.into()),
        });
        cx.spawn_in(window, async move |this, cx| match paths.await {
            Ok(Ok(Some(paths))) => {
                if let Some(path) = paths.into_iter().next() {
                    this.update_in(cx, |this, window, cx| {
                        this.java_path.update(cx, |i, cx| {
                            i.set_value(path.display().to_string(), window, cx)
                        });
                    })
                    .ok();
                }
            }
            Ok(Err(e)) => {
                this.update_in(cx, |_, window, cx| {
                    window.push_notification(
                        Notification::error(s::file_picker_failed(&e.to_string())),
                        cx,
                    )
                })
                .ok();
            }
            _ => {}
        })
        .detach();
    }

    fn render_memory(&self, profile: Option<&Profile>, cx: &mut Context<Self>) -> impl IntoElement {
        // The amount that is chosen here may not be saved yet.
        let by_arguments = profile.is_some_and(|p| {
            let mut p = p.clone();
            p.max_memory_mb = self.memory.read(cx).value().ok().flatten();
            let default = AppState::get(cx).services.base_config().default_memory_mb;
            p.heap(default).source == HeapSource::Arguments
        });
        let first = if self.min_open {
            let field = Input::new(&self.min_memory).small();
            let row = h_flex()
                .gap_1p5()
                .text_sm()
                .child(s::FIRST_HEAP)
                .child(div().flex_none().w(px(76.)).child(field))
                .child("MB");
            v_flex()
                .gap_1()
                .child(row)
                .child(help(s::FIRST_HEAP_HELP, cx))
        } else {
            v_flex().items_start().child(
                Button::new("first-heap")
                    .link()
                    .xsmall()
                    .text_color(cx.theme().muted_foreground)
                    .label(s::SET_FIRST_HEAP)
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.min_open = true;
                        cx.notify();
                    })),
            )
        };
        let warning = cx.theme().warning;
        tall_label_row(
            s::MEMORY,
            v_flex()
                .gap_2()
                .child(self.memory.clone())
                .when(by_arguments, |d| {
                    d.child(
                        div()
                            .text_xs()
                            .text_color(warning)
                            .child(s::MEMORY_BY_ARGUMENTS),
                    )
                })
                .child(first),
        )
    }

    fn note_text(note: &Note) -> String {
        match note {
            Note::NeoForgeUnpinned {
                old_version,
                old_minecraft,
                new_minecraft,
                newest,
            } => s::note_neoforge_unpinned(
                old_version,
                old_minecraft,
                new_minecraft,
                newest.as_deref(),
            ),
            Note::ModsForOtherVersions { count } => s::note_mods_other_versions(*count),
            Note::LibraryOverrides { count } => s::note_library_overrides(*count),
            Note::InstallAtNextLaunch => s::NOTE_INSTALL_LATER.to_owned(),
        }
    }
}

impl Render for VersionsTab {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme().clone();
        let java_modes = [
            (JavaMode::Auto, s::JAVA_AUTO),
            (JavaMode::Version, s::JAVA_VERSION),
            (JavaMode::Path, s::JAVA_PATH),
        ];
        let profile = AppState::get(cx).profiles.read(cx).get(&self.id).cloned();
        let java_control = match self.java_mode {
            JavaMode::Auto => div()
                .text_xs()
                .text_color(theme.muted_foreground)
                .child(s::JAVA_AUTO_HELP)
                .into_any_element(),
            JavaMode::Version => div()
                .w(px(80.))
                .child(Input::new(&self.java_version).small())
                .into_any_element(),
            JavaMode::Path => h_flex()
                .gap_2()
                .child(div().w(px(320.)).child(Input::new(&self.java_path).small()))
                .child(
                    Button::new("browse-java")
                        .small()
                        .outline()
                        .label(s::BROWSE)
                        .on_click(cx.listener(|this, _, window, cx| this.browse_java(window, cx))),
                )
                .into_any_element(),
        };
        v_flex()
            .gap_3()
            .max_w(px(720.))
            .child(label_row(
                s::PROFILE_NAME,
                div().w(px(320.)).child(Input::new(&self.name).small()),
            ))
            .child(self.fields.clone())
            .child(label_row(
                s::JAVA,
                ButtonGroup::new("java-mode")
                    .outline()
                    .small()
                    .children(java_modes.iter().enumerate().map(|(i, (m, label))| {
                        Button::new(("java", i))
                            .label(*label)
                            .selected(*m == self.java_mode)
                    }))
                    .on_click(cx.listener(move |this, sel: &Vec<usize>, _, cx| {
                        if let Some(i) = sel.first() {
                            this.java_mode =
                                [JavaMode::Auto, JavaMode::Version, JavaMode::Path][*i];
                            cx.notify();
                        }
                    })),
            ))
            .child(label_row("", java_control))
            .child(label_row(
                "",
                Switch::new("java-downloads")
                    .small()
                    .checked(self.download_java)
                    .label(s::JAVA_DOWNLOADS)
                    .on_click(cx.listener(|this, checked: &bool, _, cx| {
                        this.download_java = *checked;
                        cx.notify();
                    })),
            ))
            .child(self.render_memory(profile.as_ref(), cx))
            .child(label_row(
                s::WINDOW_SIZE,
                h_flex()
                    .gap_2()
                    .text_sm()
                    .child(div().w(px(80.)).child(Input::new(&self.width).small()))
                    .child("×")
                    .child(div().w(px(80.)).child(Input::new(&self.height).small())),
            ))
            .child(label_row(
                s::ACCOUNT,
                div().w(px(220.)).child(Select::new(&self.account).small()),
            ))
            .when_some(self.failed_check.clone(), |d, check| {
                d.child(check_panel(&check, cx))
            })
            .when_some(self.problem.clone(), |d, p| {
                d.child(problem_panel("versions", &p, profile.as_ref(), cx))
            })
            .when(!self.notes.is_empty(), |d| {
                d.child(
                    v_flex()
                        .gap_1()
                        .p_3()
                        .rounded(theme.radius)
                        .bg(theme.muted)
                        .children(
                            self.notes
                                .iter()
                                .map(|n| div().text_xs().child(Self::note_text(n))),
                        )
                        .when_some(
                            profile
                                .clone()
                                .filter(|_| self.notes.contains(&Note::InstallAtNextLaunch)),
                            |d, p| {
                                d.child(
                                    h_flex().pt_1().child(
                                        Button::new("install-now")
                                            .small()
                                            .outline()
                                            .label(s::INSTALL_NOW)
                                            .on_click(move |_, _, cx| {
                                                super::play::start_install(&p, cx);
                                            }),
                                    ),
                                )
                            },
                        ),
                )
            })
            .child(
                h_flex()
                    .gap_2()
                    .pt_2()
                    .child(
                        Button::new("save-profile")
                            .primary()
                            .label(s::SAVE)
                            .loading(self.saving)
                            .disabled(self.saving || self.failed_check.is_some())
                            .on_click(
                                cx.listener(|this, _, window, cx| this.save(false, window, cx)),
                            ),
                    )
                    .when(self.failed_check.is_some(), |d| {
                        d.child(
                            Button::new("save-anyway")
                                .outline()
                                .label(s::SAVE_ANYWAY)
                                .disabled(self.saving)
                                .on_click(
                                    cx.listener(|this, _, window, cx| this.save(true, window, cx)),
                                ),
                        )
                    }),
            )
    }
}

#[cfg(test)]
mod tests {
    use gpui::{TestAppContext, VisualTestContext};

    use super::*;
    use crate::state::testing::window_with;

    /// Rename the profile `id` somewhere else than on the tab.
    fn rename(id: &str, name: &str, cx: &mut VisualTestContext) {
        cx.update(|_, cx| {
            let mut p = Profile::new(id, name, "1.21.1");
            p.max_memory_mb = Some(2048);
            let profiles = AppState::get(cx).profiles.clone();
            profiles.update(cx, |m, cx| m.put(p, cx));
        });
        cx.run_until_parked();
    }

    #[gpui::test]
    fn the_memory_is_saved_when_it_is_changed(cx: &mut TestAppContext) {
        let (_dir, tab, mut cx) = window_with(&["Old"], cx, |window, cx| {
            let p = AppState::get(cx).profiles.read(cx).get("old").cloned();
            VersionsTab::new(&p.unwrap(), window, cx)
        });
        let cx = &mut cx;
        let edit = |cx: &mut VisualTestContext| {
            cx.update(|_, cx| {
                let p = AppState::get(cx).profiles.read(cx).get("old").cloned();
                tab.read(cx).edit(&p.unwrap(), cx).unwrap()
            })
        };
        // Following the default is no change of the profile.
        cx.update(|_, cx| AppState::set_default_memory(Some(6144), cx));
        cx.run_until_parked();
        assert!(edit(cx).is_empty());
        cx.update(|window, cx| {
            let memory = tab.read(cx).memory.clone();
            memory.update(cx, |m, cx| m.set_value(Some(6144), window, cx));
        });
        assert_eq!(edit(cx).max_memory_mb, Some(Some(6144)));
    }

    #[gpui::test]
    fn a_name_given_elsewhere_is_not_taken_back(cx: &mut TestAppContext) {
        let (_dir, tab, mut cx) = window_with(&["Old"], cx, |window, cx| {
            let p = AppState::get(cx).profiles.read(cx).get("old").cloned();
            VersionsTab::new(&p.unwrap(), window, cx)
        });
        let cx = &mut cx;
        // What Save would change: the name in the field, and the edit.
        let form = |cx: &mut VisualTestContext| {
            cx.update(|_, cx| {
                let p = AppState::get(cx).profiles.read(cx).get("old").cloned();
                let tab = tab.read(cx);
                let edit = tab.edit(&p.unwrap(), cx).unwrap();
                (tab.name.read(cx).value().to_string(), edit.name)
            })
        };
        rename("old", "New", cx);
        assert_eq!(form(cx), ("New".into(), None));
        rename("old", "Newer", cx);
        assert_eq!(form(cx), ("Newer".into(), None));

        // A name that was typed but not saved stays in the field.
        cx.update(|window, cx| {
            let name = tab.read(cx).name.clone();
            name.update(cx, |i, cx| i.set_value("Typed", window, cx));
        });
        rename("old", "Newest", cx);
        assert_eq!(form(cx), ("Typed".into(), Some("Typed".into())));
    }
}
