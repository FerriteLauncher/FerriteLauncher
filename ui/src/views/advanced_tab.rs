//! The Advanced tab: the tab the profile opens on, the log on play, sandbox level (with what this computer enforces), the account's token,
//! mods check, game folder, JVM and game arguments, and library changes.

use std::path::PathBuf;

use ferrite_app::Problem;
use ferrite_app::flows::profile;
use ferrite_launcher::{
    GameDir, LauncherError, LibraryKey, LibraryOverride, LibrarySource, ModCheck, Profile,
    ProfileEdit, ProfileLibraries, ProfileTab, SandboxLevel, SandboxSupport, SharedFolder,
    TOKEN_CAN_STAY_HERE, sandbox_support,
};
use gpui::{
    App, AppContext as _, Context, Entity, IntoElement, ParentElement as _, PathPromptOptions,
    Render, SharedString, Styled as _, Window, div, prelude::FluentBuilder as _, px,
};
use gpui_component::button::{Button, ButtonGroup, ButtonVariants as _};
use gpui_component::input::{Input, InputState, Textarea, TextareaState};
use gpui_component::notification::Notification;
use gpui_component::select::{Select, SelectEvent, SelectState};
use gpui_component::switch::Switch;
use gpui_component::{
    ActiveTheme as _, Disableable as _, IndexPath, Selectable as _, Sizable as _, StyledExt as _,
    WindowExt as _, h_flex, v_flex,
};

use super::problem::problem_panel;
use super::profile::tab_label;
use super::version_fields::label_row;
use crate::background;
use crate::state::AppState;
use crate::strings as s;
use crate::widgets::help;

#[derive(Clone, Copy, PartialEq, Eq)]
enum DirChoice {
    Own,
    Shared,
    Folder,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum LibAction {
    UseVersion,
    UseJar,
    LeaveOut,
    Add,
}

pub struct AdvancedTab {
    id: String,
    open_tab: Option<ProfileTab>,
    open_tab_select: Entity<SelectState<Vec<SharedString>>>,
    log_on_play: bool,
    sandbox: SandboxLevel,
    real_token: bool,
    support: SandboxSupport,
    /// The folders of the user's that a sandboxed game may use.
    sandbox_folders: Vec<SharedFolder>,
    folder_error: Option<String>,
    /// Whether the network of the filesystem sandbox is limited to the
    /// servers in `servers`.
    limit_servers: bool,
    servers: Entity<TextareaState>,
    mod_check: ModCheck,
    dir: DirChoice,
    folder: Entity<InputState>,
    jvm_args: Entity<TextareaState>,
    game_args: Entity<TextareaState>,
    saving: bool,
    problem: Option<Problem>,
    libraries: Option<Result<ProfileLibraries, Problem>>,
    loading_libraries: bool,
    lib_action: LibAction,
    lib_key: Entity<InputState>,
    lib_value: Entity<InputState>,
    lib_repo: Entity<InputState>,
    lib_error: Option<String>,
    lib_busy: bool,
}

fn args_text(args: &[String]) -> String {
    args.join("\n")
}

fn args_of(text: &str) -> Vec<String> {
    text.lines()
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .map(str::to_owned)
        .collect()
}

impl AdvancedTab {
    pub fn new(profile: &Profile, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let (dir, folder) = match &profile.game_dir {
            GameDir::Instance => (DirChoice::Own, String::new()),
            GameDir::Shared => (DirChoice::Shared, String::new()),
            GameDir::Custom { path } => {
                let path = profile.folder.moved_to.as_ref().unwrap_or(path);
                (DirChoice::Folder, path.display().to_string())
            }
        };
        let area = |text: String, window: &mut Window, cx: &mut Context<Self>| {
            cx.new(|cx| TextareaState::new(window, cx).rows(3).default_value(text))
        };
        let input = |placeholder: &'static str,
                     value: String,
                     window: &mut Window,
                     cx: &mut Context<Self>| {
            cx.new(|cx| {
                InputState::new(window, cx)
                    .placeholder(placeholder)
                    .default_value(value)
            })
        };
        // First the tab that was left, then the tabs in their order.
        let mut tabs: Vec<SharedString> = vec![s::OPENS_ON_LAST.into()];
        tabs.extend(ProfileTab::ALL.map(|t| SharedString::from(tab_label(t))));
        let chosen = ProfileTab::ALL
            .iter()
            .position(|t| Some(*t) == profile.open_tab)
            .map_or(0, |i| i + 1);
        let open_tab_select =
            cx.new(|cx| SelectState::new(tabs, Some(IndexPath::new(chosen)), window, cx));
        cx.subscribe(
            &open_tab_select,
            |this, state, e: &SelectEvent<Vec<SharedString>>, cx| {
                if let SelectEvent::Confirm(_) = e
                    && let Some(i) = state.read(cx).selected_index(cx)
                {
                    this.open_tab = i.row.checked_sub(1).map(|i| ProfileTab::ALL[i]);
                    cx.notify();
                }
            },
        )
        .detach();
        Self {
            id: profile.id.clone(),
            open_tab: profile.open_tab,
            open_tab_select,
            log_on_play: profile.log_on_play,
            sandbox: profile.sandbox,
            real_token: profile.real_token,
            support: sandbox_support(profile.sandbox),
            sandbox_folders: profile.sandbox_folders.clone(),
            folder_error: None,
            limit_servers: profile.sandbox_servers.is_some(),
            servers: cx.new(|cx| {
                TextareaState::new(window, cx)
                    .rows(3)
                    .placeholder(s::SANDBOX_SERVERS_PLACEHOLDER)
                    .default_value(args_text(
                        profile.sandbox_servers.as_deref().unwrap_or_default(),
                    ))
            }),
            mod_check: profile.mod_check,
            dir,
            folder: input("/path/to/folder", folder, window, cx),
            jvm_args: area(args_text(&profile.jvm_args), window, cx),
            game_args: area(args_text(&profile.game_args), window, cx),
            saving: false,
            problem: None,
            libraries: None,
            loading_libraries: false,
            lib_action: LibAction::UseVersion,
            lib_key: input(s::LIB_KEY_PLACEHOLDER, String::new(), window, cx),
            lib_value: input(s::LIB_VERSION_PLACEHOLDER, String::new(), window, cx),
            lib_repo: input(s::LIB_REPO_PLACEHOLDER, String::new(), window, cx),
            lib_error: None,
            lib_busy: false,
        }
    }

    fn profile(&self, cx: &App) -> Option<Profile> {
        AppState::get(cx).profiles.read(cx).get(&self.id).cloned()
    }

    fn edit(&self, p: &Profile, cx: &App) -> Result<ProfileEdit, String> {
        let mut edit = ProfileEdit::default();
        if self.open_tab != p.open_tab {
            edit.open_tab = Some(self.open_tab);
        }
        if self.log_on_play != p.log_on_play {
            edit.log_on_play = Some(self.log_on_play);
        }
        if self.sandbox != p.sandbox {
            edit.sandbox = Some(self.sandbox);
        }
        if self.sandbox_folders != p.sandbox_folders {
            edit.sandbox_folders = Some(self.sandbox_folders.clone());
        }
        let servers = self
            .limit_servers
            .then(|| args_of(&self.servers.read(cx).value()));
        if servers != p.sandbox_servers {
            edit.sandbox_servers = Some(servers);
        }
        if self.real_token != p.real_token {
            edit.real_token = Some(self.real_token);
        }
        if self.mod_check != p.mod_check {
            edit.mod_check = Some(self.mod_check);
        }
        let dir = match self.dir {
            DirChoice::Own => GameDir::Instance,
            DirChoice::Shared => GameDir::Shared,
            DirChoice::Folder => {
                let path = PathBuf::from(self.folder.read(cx).value().trim());
                if !path.is_absolute() {
                    return Err(s::FOLDER_MUST_BE_ABSOLUTE.to_owned());
                }
                GameDir::Custom { path }
            }
        };
        let renamed = match &dir {
            GameDir::Custom { path } => p.folder.moved_to.as_ref() == Some(path),
            _ => false,
        };
        if dir != p.game_dir && !renamed {
            edit.game_dir = Some(dir);
        }
        let jvm = args_of(&self.jvm_args.read(cx).value());
        if jvm != p.jvm_args {
            edit.jvm_args = Some(jvm);
        }
        let game = args_of(&self.game_args.read(cx).value());
        if game != p.game_args {
            edit.game_args = Some(game);
        }
        Ok(edit)
    }

    fn save(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(p) = self.profile(cx) else { return };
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
        let (services, id) = (AppState::services(cx), self.id.clone());
        let work =
            background::run(move || profile::update(&services.launcher(), &id, &edit, false));
        self.saving = true;
        self.problem = None;
        cx.notify();
        cx.spawn_in(window, async move |this, cx| {
            let result = work.await;
            this.update_in(cx, |this, window, cx| {
                this.saving = false;
                match result {
                    Ok(Ok(saved)) => {
                        let profiles = AppState::get(cx).profiles.clone();
                        profiles.update(cx, |m, cx| m.put(saved.profile, cx));
                        window.push_notification(Notification::success(s::PROFILE_SAVED), cx);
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

    fn load_libraries(&mut self, cx: &mut Context<Self>) {
        let Some(p) = self.profile(cx) else { return };
        let services = AppState::services(cx);
        let work = background::run(move || services.launcher_for(&p).profile_libraries(&p));
        self.loading_libraries = true;
        cx.notify();
        cx.spawn(async move |this, cx| {
            let result = work.await;
            this.update(cx, |this, cx| {
                this.loading_libraries = false;
                this.libraries = Some(match result {
                    Ok(Ok(l)) => Ok(l),
                    Ok(Err(LauncherError::NotInstalled(_))) => {
                        Err(Problem::new(s::LIBRARIES_NOT_INSTALLED))
                    }
                    Ok(Err(e)) => Err(Problem::from_error(&e)),
                    Err(e) => Err(Problem::new(e)),
                });
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// Change the profile's library overrides on a worker thread, save
    /// the profile and read the libraries again.
    fn change_libraries(
        &mut self,
        change: impl FnOnce(&ferrite_launcher::Launcher, &mut Profile) -> Result<(), Problem>
        + Send
        + 'static,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let (services, id) = (AppState::services(cx), self.id.clone());
        let work = background::run(move || -> Result<Profile, Problem> {
            let launcher = services.launcher();
            let store = launcher.profiles();
            let mut p = store.get(&id).map_err(|e| Problem::from_error(&e))?;
            change(&launcher, &mut p)?;
            store.save(&p).map_err(|e| Problem::from_error(&e))?;
            Ok(p)
        });
        self.lib_busy = true;
        self.lib_error = None;
        cx.notify();
        cx.spawn_in(window, async move |this, cx| {
            let result = work.await;
            this.update_in(cx, |this, window, cx| {
                this.lib_busy = false;
                match result {
                    Ok(Ok(p)) => {
                        for i in [&this.lib_key, &this.lib_value] {
                            i.update(cx, |i, cx| i.set_value("", window, cx));
                        }
                        let profiles = AppState::get(cx).profiles.clone();
                        profiles.update(cx, |m, cx| m.put(p, cx));
                        if this.libraries.is_some() {
                            this.load_libraries(cx);
                        }
                    }
                    Ok(Err(p)) => this.lib_error = Some(p.full_text()),
                    Err(e) => this.lib_error = Some(e),
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    fn apply_library(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let key_text = self.lib_key.read(cx).value().trim().to_owned();
        let value = self.lib_value.read(cx).value().trim().to_owned();
        let repo = Some(self.lib_repo.read(cx).value().trim().to_owned()).filter(|r| !r.is_empty());
        let action = self.lib_action;
        self.change_libraries(
            move |launcher, p| {
                let bad = |e: &dyn std::fmt::Display| Problem::new(e.to_string());
                let o = match action {
                    LibAction::UseVersion => {
                        let key: LibraryKey = key_text.parse().map_err(|e| bad(&e))?;
                        LibraryOverride::replace(key, LibrarySource::maven(value, repo))
                    }
                    LibAction::UseJar => {
                        let key: LibraryKey = key_text.parse().map_err(|e| bad(&e))?;
                        let source = launcher
                            .import_library_file(std::path::Path::new(&value))
                            .map_err(|e| Problem::from_error(&e))?;
                        LibraryOverride::replace(key, source)
                    }
                    LibAction::LeaveOut => {
                        let key: LibraryKey = key_text.parse().map_err(|e| bad(&e))?;
                        LibraryOverride::remove(key)
                    }
                    LibAction::Add => {
                        let (key, version) =
                            LibraryKey::parse_with_version(&key_text).map_err(|e| bad(&e))?;
                        LibraryOverride::add(key, LibrarySource::maven(version, repo))
                    }
                };
                p.set_library_override(o)
                    .map_err(|e| Problem::from_error(&e))?;
                Ok(())
            },
            window,
            cx,
        );
    }

    /// Ask for a folder that the sandboxed game may read.
    fn add_folder(&mut self, cx: &mut Context<Self>) {
        let paths = cx.prompt_for_paths(PathPromptOptions {
            files: false,
            directories: true,
            multiple: true,
            prompt: Some(s::SANDBOX_FOLDER_PICK.into()),
        });
        cx.spawn(async move |this, cx| {
            let picked = paths.await;
            this.update(cx, |this, cx| {
                match picked {
                    Ok(Ok(Some(paths))) => {
                        let services = AppState::services(cx);
                        let launcher = services.launcher();
                        for path in paths {
                            if this.sandbox_folders.iter().any(|f| f.path == path) {
                                continue;
                            }
                            match launcher.check_sandbox_folder(&path) {
                                Ok(()) => {
                                    this.folder_error = None;
                                    this.sandbox_folders.push(SharedFolder::read_only(path));
                                }
                                Err(why) => {
                                    this.folder_error =
                                        Some(s::sandbox_folder_refused(&path, &why.to_string()));
                                }
                            }
                        }
                    }
                    Ok(Err(e)) => this.folder_error = Some(s::file_picker_failed(&e.to_string())),
                    _ => {}
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    fn render_folders(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme().clone();
        v_flex()
            .flex_1()
            .min_w_0()
            .gap_1()
            .child(help(s::SANDBOX_FOLDERS_HELP, cx))
            .children(self.sandbox_folders.iter().enumerate().map(|(i, folder)| {
                h_flex()
                    .gap_2()
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .text_sm()
                            .truncate()
                            .child(folder.path.display().to_string()),
                    )
                    .child(
                        Switch::new(SharedString::from(format!("folder-write-{i}")))
                            .small()
                            .checked(folder.write)
                            .label(s::SANDBOX_FOLDER_WRITE)
                            .on_click(cx.listener(move |this, on: &bool, _, cx| {
                                if let Some(f) = this.sandbox_folders.get_mut(i) {
                                    f.write = *on;
                                }
                                cx.notify();
                            })),
                    )
                    .child(
                        Button::new(SharedString::from(format!("folder-remove-{i}")))
                            .small()
                            .ghost()
                            .label(s::REMOVE)
                            .on_click(cx.listener(move |this, _, _, cx| {
                                if i < this.sandbox_folders.len() {
                                    this.sandbox_folders.remove(i);
                                }
                                cx.notify();
                            })),
                    )
            }))
            .child(
                h_flex().child(
                    Button::new("folder-add")
                        .small()
                        .label(s::SANDBOX_FOLDER_ADD)
                        .on_click(cx.listener(|this, _, _, cx| this.add_folder(cx))),
                ),
            )
            .when_some(self.folder_error.clone(), |d, e| {
                d.child(div().text_xs().text_color(theme.danger).child(e))
            })
    }

    fn render_servers(&self, cx: &mut Context<Self>) -> impl IntoElement {
        v_flex()
            .flex_1()
            .min_w_0()
            .gap_1()
            .child(
                Switch::new("limit-servers")
                    .small()
                    .checked(self.limit_servers)
                    .label(s::SANDBOX_SERVERS_LIMIT)
                    .on_click(cx.listener(|this, on: &bool, _, cx| {
                        this.limit_servers = *on;
                        cx.notify();
                    })),
            )
            .when(self.limit_servers, |d| {
                d.child(Textarea::new(&self.servers).small())
                    .child(help(s::SANDBOX_SERVERS_HELP, cx))
            })
    }

    fn set_lib_action(&mut self, action: LibAction, window: &mut Window, cx: &mut Context<Self>) {
        self.lib_action = action;
        let (key, value) = match action {
            LibAction::UseVersion => (s::LIB_KEY_PLACEHOLDER, s::LIB_VERSION_PLACEHOLDER),
            LibAction::UseJar => (s::LIB_KEY_PLACEHOLDER, s::LIB_JAR_PLACEHOLDER),
            LibAction::LeaveOut => (s::LIB_KEY_PLACEHOLDER, ""),
            LibAction::Add => (s::LIB_ADD_PLACEHOLDER, ""),
        };
        self.lib_key
            .update(cx, |i, cx| i.set_placeholder(key, window, cx));
        self.lib_value
            .update(cx, |i, cx| i.set_placeholder(value, window, cx));
        cx.notify();
    }

    fn render_settings(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme().clone();
        let levels = [
            (SandboxLevel::Off, s::SANDBOX_OFF),
            (SandboxLevel::Filesystem, s::SANDBOX_FILES),
            (SandboxLevel::Strict, s::SANDBOX_STRICT),
        ];
        let checks = [
            (ModCheck::Strict, s::MODS_CHECK_STRICT),
            (ModCheck::Warn, s::MODS_CHECK_WARN),
            (ModCheck::Off, s::MODS_CHECK_OFF),
        ];
        let dirs = [
            (DirChoice::Own, s::DIR_OWN),
            (DirChoice::Shared, s::DIR_SHARED),
            (DirChoice::Folder, s::DIR_FOLDER),
        ];
        let support = &self.support;
        v_flex()
            .gap_3()
            .child(label_row(
                s::OPENS_ON,
                div()
                    .w(px(220.))
                    .child(Select::new(&self.open_tab_select).small()),
            ))
            .child(label_row(
                s::ON_PLAY,
                Switch::new("log-on-play")
                    .small()
                    .checked(self.log_on_play)
                    .label(s::LOG_ON_PLAY)
                    .on_click(cx.listener(|this, on: &bool, _, cx| {
                        this.log_on_play = *on;
                        cx.notify();
                    })),
            ))
            .when(!self.log_on_play, |d| {
                d.child(label_row("", help(s::LOG_ON_PLAY_OFF_HELP, cx)))
            })
            .child(label_row(
                s::SANDBOX,
                ButtonGroup::new("sandbox-level")
                    .small()
                    .children(levels.iter().map(|(level, label)| {
                        Button::new(SharedString::from(format!("sandbox-{}", level.key())))
                            .label(*label)
                            .selected(self.sandbox == *level)
                    }))
                    .on_click(cx.listener(move |this, sel: &Vec<usize>, _, cx| {
                        if let Some(i) = sel.first() {
                            this.sandbox = levels[*i].0;
                            this.support = sandbox_support(this.sandbox);
                            cx.notify();
                        }
                    })),
            ))
            .child(label_row(
                "",
                v_flex()
                    .flex_1()
                    .min_w_0()
                    .gap_0p5()
                    .child(help(
                        match self.sandbox {
                            SandboxLevel::Off => s::SANDBOX_OFF_HELP.to_owned(),
                            level => capitalized(level.description()),
                        },
                        cx,
                    ))
                    .when(self.sandbox != SandboxLevel::Off, |d| {
                        d.child(help(support.mechanism.clone(), cx))
                    })
                    .when(!support.available, |d| {
                        d.child(
                            div()
                                .text_xs()
                                .text_color(theme.danger)
                                .child(s::SANDBOX_UNAVAILABLE),
                        )
                    })
                    .when(!support.missing.is_empty(), |d| {
                        d.child(div().text_xs().text_color(theme.warning).child(format!(
                            "{} {}",
                            s::SANDBOX_NOT_PROTECTED,
                            support.missing.join("; ")
                        )))
                    }),
            ))
            .when(self.sandbox != SandboxLevel::Off, |d| {
                d.child(label_row(s::SANDBOX_FOLDERS, self.render_folders(cx)))
            })
            // The other systems cannot limit the network to some servers yet.
            .when(
                cfg!(target_os = "linux") && self.sandbox == SandboxLevel::Filesystem,
                |d| d.child(label_row(s::SANDBOX_SERVERS, self.render_servers(cx))),
            )
            .when(
                self.sandbox == SandboxLevel::Filesystem && TOKEN_CAN_STAY_HERE,
                |d| {
                    d.child(label_row(
                        s::ACCOUNT_TOKEN,
                        Switch::new("keep-token")
                            .small()
                            .checked(!self.real_token)
                            .label(s::KEEP_TOKEN)
                            .on_click(cx.listener(|this, on: &bool, _, cx| {
                                this.real_token = !*on;
                                cx.notify();
                            })),
                    ))
                    .child(label_row(
                        "",
                        help(
                            if self.real_token {
                                s::TOKEN_GIVEN_HELP
                            } else {
                                s::TOKEN_KEPT_HELP
                            },
                            cx,
                        ),
                    ))
                },
            )
            .child(label_row(
                s::MODS_CHECK,
                ButtonGroup::new("mods-check")
                    .small()
                    .children(checks.iter().map(|(c, label)| {
                        Button::new(SharedString::from(format!("check-{}", c.key())))
                            .label(*label)
                            .selected(self.mod_check == *c)
                    }))
                    .on_click(cx.listener(move |this, sel: &Vec<usize>, _, cx| {
                        if let Some(i) = sel.first() {
                            this.mod_check = checks[*i].0;
                            cx.notify();
                        }
                    })),
            ))
            .child(label_row("", help(s::MODS_CHECK_HELP, cx)))
            .child(label_row(
                s::GAME_FOLDER,
                ButtonGroup::new("game-folder")
                    .small()
                    .children(dirs.iter().map(|(d, label)| {
                        Button::new(SharedString::from(format!("dir-{label}")))
                            .label(*label)
                            .selected(self.dir == *d)
                    }))
                    .on_click(cx.listener(move |this, sel: &Vec<usize>, _, cx| {
                        if let Some(i) = sel.first() {
                            this.dir = dirs[*i].0;
                            cx.notify();
                        }
                    })),
            ))
            .when(self.dir == DirChoice::Folder, |d| {
                d.child(label_row(
                    "",
                    div().w(px(360.)).child(Input::new(&self.folder).small()),
                ))
            })
            .child(label_row(
                "",
                help(
                    match self.dir {
                        DirChoice::Own => s::DIR_OWN_HELP,
                        DirChoice::Shared => s::DIR_SHARED_HELP,
                        DirChoice::Folder => s::DIR_FOLDER_HELP,
                    },
                    cx,
                ),
            ))
            .child(label_row(
                s::JVM_ARGS,
                div()
                    .w(px(420.))
                    .child(Textarea::new(&self.jvm_args).small()),
            ))
            .child(label_row(
                s::GAME_ARGS,
                div()
                    .w(px(420.))
                    .child(Textarea::new(&self.game_args).small()),
            ))
            .child(label_row("", help(s::ARGS_HELP, cx)))
            .when_some(self.problem.as_ref(), |d, p| {
                d.child(problem_panel("advanced", p, None, cx))
            })
            .child(label_row(
                "",
                Button::new("save-advanced")
                    .primary()
                    .label(s::SAVE)
                    .loading(self.saving)
                    .disabled(self.saving)
                    .on_click(cx.listener(|this, _, window, cx| this.save(window, cx))),
            ))
    }

    fn render_libraries(&self, profile: &Profile, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme().clone();
        let actions = [
            (LibAction::UseVersion, s::LIB_USE_VERSION),
            (LibAction::UseJar, s::LIB_USE_JAR),
            (LibAction::LeaveOut, s::LIB_LEAVE_OUT),
            (LibAction::Add, s::LIB_ADD),
        ];
        let busy = self.lib_busy;
        let mut overrides = v_flex().gap_1();
        if profile.library_overrides.is_empty() {
            overrides = overrides.child(
                div()
                    .text_sm()
                    .text_color(theme.muted_foreground)
                    .child(s::NO_LIBRARY_OVERRIDES),
            );
        }
        for (i, o) in profile.library_overrides.iter().enumerate() {
            let key = o.library.clone();
            overrides = overrides.child(
                h_flex()
                    .gap_2()
                    .child(div().text_sm().child(o.to_string()))
                    .child(
                        Button::new(SharedString::from(format!("reset-lib-{i}")))
                            .xsmall()
                            .ghost()
                            .label(s::RESET)
                            .disabled(busy)
                            .on_click(cx.listener(move |this, _, window, cx| {
                                let key = key.clone();
                                this.change_libraries(
                                    move |_, p| {
                                        p.remove_library_override(&key);
                                        Ok(())
                                    },
                                    window,
                                    cx,
                                )
                            })),
                    ),
            );
        }
        let has_value = matches!(self.lib_action, LibAction::UseVersion | LibAction::UseJar);
        let repo = matches!(self.lib_action, LibAction::UseVersion | LibAction::Add);
        let listing = match &self.libraries {
            None => div().into_any_element(),
            Some(Err(p)) => help(p.full_text(), cx).into_any_element(),
            Some(Ok(libs)) => v_flex()
                .gap_0p5()
                .child(
                    div()
                        .text_xs()
                        .text_color(theme.muted_foreground)
                        .child(s::libraries_of(&libs.version_id, libs.libraries.len())),
                )
                .children(libs.libraries.iter().map(|l| {
                    h_flex()
                        .gap_2()
                        .text_xs()
                        .child(l.name.clone())
                        .when(l.changed, |d| {
                            d.child(
                                div()
                                    .text_color(theme.primary)
                                    .child(s::CHANGED_BY_OVERRIDE),
                            )
                        })
                }))
                .children(
                    libs.warnings
                        .iter()
                        .map(|w| div().text_xs().text_color(theme.warning).child(w.clone())),
                )
                .into_any_element(),
        };
        let shown = self.libraries.is_some();
        v_flex()
            .gap_2()
            .child(div().text_sm().font_medium().child(s::LIBRARIES))
            .child(help(s::LIBRARIES_HELP, cx))
            .child(div().text_sm().child(s::LIBRARY_OVERRIDES))
            .child(overrides)
            .child(
                h_flex().gap_2().flex_wrap().child(
                    ButtonGroup::new("lib-action")
                        .small()
                        .children(actions.iter().map(|(a, label)| {
                            Button::new(SharedString::from(format!("lib-{label}")))
                                .label(*label)
                                .selected(self.lib_action == *a)
                        }))
                        .on_click(cx.listener(move |this, sel: &Vec<usize>, window, cx| {
                            if let Some(i) = sel.first() {
                                this.set_lib_action(actions[*i].0, window, cx);
                            }
                        })),
                ),
            )
            .child(
                h_flex()
                    .gap_2()
                    .child(div().w(px(260.)).child(Input::new(&self.lib_key).small()))
                    .when(has_value, |d| {
                        d.child(div().w(px(220.)).child(Input::new(&self.lib_value).small()))
                    })
                    .when(repo, |d| {
                        d.child(div().w(px(220.)).child(Input::new(&self.lib_repo).small()))
                    })
                    .child(
                        Button::new("apply-library")
                            .small()
                            .outline()
                            .label(s::APPLY)
                            .loading(busy)
                            .disabled(busy)
                            .on_click(
                                cx.listener(|this, _, window, cx| this.apply_library(window, cx)),
                            ),
                    ),
            )
            .when_some(self.lib_error.clone(), |d, e| {
                d.child(div().text_xs().text_color(theme.danger).child(e))
            })
            .child(
                h_flex().child(
                    Button::new("toggle-libraries")
                        .small()
                        .ghost()
                        .label(if shown {
                            s::HIDE_LIBRARIES
                        } else {
                            s::SHOW_LIBRARIES
                        })
                        .loading(self.loading_libraries)
                        .on_click(cx.listener(move |this, _, _, cx| {
                            if shown {
                                this.libraries = None;
                                cx.notify();
                            } else {
                                this.load_libraries(cx);
                            }
                        })),
                ),
            )
            .child(listing)
    }
}

fn capitalized(text: &str) -> String {
    let mut chars = text.chars();
    match chars.next() {
        Some(first) => first.to_uppercase().chain(chars).collect::<String>() + ".",
        None => String::new(),
    }
}

impl Render for AdvancedTab {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme().clone();
        let Some(profile) = self.profile(cx) else {
            return div().into_any_element();
        };
        v_flex()
            .gap_5()
            .child(self.render_settings(cx))
            .child(div().h(px(1.)).bg(theme.border))
            .child(self.render_libraries(&profile, cx))
            .into_any_element()
    }
}
