//! The Sandbox tab: what the game may reach. One part has the settings, each
//! on its own: the files and other programs, the network, and the account's
//! token. The other is the log of what it tried, whose last column
//! has the setting for each thing.
//!
//! What is chosen here is saved right away.

use std::path::{Path, PathBuf};
use std::sync::{Mutex, PoisonError};
use std::time::{Duration, SystemTime};

use ferrite_app::Problem;
use ferrite_app::flows::access::{self, FolderAccess, folder_access};
use ferrite_app::flows::profile;
use ferrite_launcher::access::{Entry, Log, Target};
use ferrite_launcher::{
    Counts, NetworkAccess, NetworkChange, NetworkRule, NetworkRules, Profile, ProfileEdit,
    Protection, Protocol, SandboxChoice, SandboxSettings, SandboxSupport, SharedFolder, Site,
    can_watch_games, network_change, sandbox_support, tells_connections,
};
use gpui::{
    AnyElement, App, AppContext as _, ClickEvent, Context, Entity, InteractiveElement as _,
    IntoElement, ParentElement as _, PathPromptOptions, Render, SharedString,
    StatefulInteractiveElement as _, Styled as _, WeakEntity, Window, div,
    prelude::FluentBuilder as _, px,
};
use gpui_component::button::{Button, ButtonVariants as _};
use gpui_component::input::{Input, InputState};
use gpui_component::menu::{DropdownMenu as _, PopupMenuItem};
use gpui_component::switch::Switch;
use gpui_component::tooltip::Tooltip;
use gpui_component::{
    ActiveTheme as _, Disableable as _, Icon, IconName, Selectable as _, Sizable as _,
    StyledExt as _, h_flex, v_flex,
};

use super::problem::problem_panel;
use crate::background;
use crate::state::AppState;
use crate::strings as s;
use crate::theme;
use crate::widgets::{help, on_enter};

/// How often it is looked whether the game tried something else.
const LOOK: Duration = Duration::from_secs(1);
/// How many things of a kind are shown.
const SHOWN: usize = 100;

/// What the page shows of the log, made where files may be read.
#[derive(Default)]
struct Tried {
    files: Vec<TriedFile>,
    network: Vec<Entry>,
}

struct TriedFile {
    entry: Entry,
    path: PathBuf,
    write: bool,
    /// The folders that could be given to the game for it, from the one it
    /// is in upwards.
    folders: Vec<PathBuf>,
    /// Whether it is in the game's own folder, which the game may use.
    is_own: bool,
}

pub struct SandboxTab {
    id: String,
    /// Whether the log shows, and not the settings.
    shows_log: bool,
    here: Here,
    tried: Tried,
    /// When the log that `tried` is from was written.
    written: Option<SystemTime>,
    rule: Entity<InputState>,
    rule_error: Option<String>,
    folder_error: Option<String>,
    problem: Option<Problem>,
}

/// What this computer can do with the settings of the profile.
struct Here {
    /// How the game is kept in, and what is missing.
    support: SandboxSupport,
    /// Whether its files can be kept from it.
    keeps_files: bool,
    /// Why its network cannot follow rules or be blocked.
    no_rules: Option<&'static str>,
    no_block: Option<&'static str>,
    /// Whether the connections of a game that starts now are told.
    tells_connections: bool,
}

impl Here {
    fn new(sandbox: &SandboxSettings) -> Here {
        let with = |network| {
            // The page is tested alike everywhere.
            cfg!(test)
                || sandbox_support(Protection {
                    files: sandbox.files,
                    network,
                })
                .available
        };
        let no_rules = match std::env::consts::OS {
            "windows" => s::NETWORK_RULES_NEED_SETTING,
            "macos" => s::NETWORK_RULES_NOT_MACOS,
            _ => s::NETWORK_RULES_NOT_THIS_LINUX,
        };
        let no_block = match cfg!(windows) && !sandbox.files {
            true => s::NETWORK_BLOCKED_NEEDS_SETTING,
            false => s::NETWORK_BLOCKED_NOT_HERE,
        };
        Here {
            support: sandbox_support(sandbox.protection()),
            keeps_files: sandbox_support(Protection::FILES).available,
            no_rules: (!with(NetworkAccess::Rules)).then_some(no_rules),
            no_block: (!with(NetworkAccess::Blocked)).then_some(no_block),
            tells_connections: match cfg!(test) {
                true => sandbox.network.access == NetworkAccess::Rules,
                false => tells_connections(sandbox.protection()),
            },
        }
    }

    /// Why the network cannot be like `access`.
    fn why_not(&self, access: NetworkAccess) -> Option<&'static str> {
        match access {
            NetworkAccess::Allowed => None,
            NetworkAccess::Rules => self.no_rules,
            NetworkAccess::Blocked => self.no_block,
        }
    }
}

/// One edit at a time, each based on what the one before has made.
static EDITING: Mutex<()> = Mutex::new(());

impl SandboxTab {
    pub fn new(profile: &Profile, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let example = example(profile.sandbox.network.rules.keep_https_closed);
        let rule = cx.new(|cx| InputState::new(window, cx).placeholder(example));
        on_enter(&rule, window, cx, |this, window, cx| {
            let block_others = this.rules(cx).is_some_and(|r| r.block_others);
            this.add_rule(block_others, window, cx);
        });
        cx.spawn(async move |this, cx| {
            while Self::look(&this, cx).await {
                cx.background_executor().timer(LOOK).await;
            }
        })
        .detach();
        // What a running game makes of a change is said here.
        let jobs = AppState::get(cx).jobs.clone();
        cx.observe(&jobs, |_, _, cx| cx.notify()).detach();
        Self {
            id: profile.id.clone(),
            shows_log: false,
            here: Here::new(&profile.sandbox),
            tried: Tried::default(),
            written: None,
            rule,
            rule_error: None,
            folder_error: None,
            problem: None,
        }
    }

    fn profile(&self, cx: &App) -> Option<Profile> {
        AppState::get(cx).profiles.read(cx).get(&self.id).cloned()
    }

    fn rules(&self, cx: &App) -> Option<NetworkRules> {
        self.profile(cx).map(|p| p.sandbox.network.rules)
    }

    /// Read the log if it has changed. `false` once the page is gone.
    async fn look(this: &WeakEntity<Self>, cx: &mut gpui::AsyncApp) -> bool {
        let Ok((id, written, services)) = this.read_with(cx, |this, cx| {
            (this.id.clone(), this.written, AppState::services(cx))
        }) else {
            return false;
        };
        let read = background::run(move || {
            let launcher = services.launcher();
            let file = std::fs::metadata(launcher.layout().sandbox_log(&id));
            let now = file.and_then(|f| f.modified()).ok();
            (now != written).then(|| {
                let may_give = |folder: &Path| launcher.check_sandbox_folder(folder).is_ok();
                let profile = launcher.profiles().get(&id).ok();
                let own = profile.map(|p| p.game_dir_path(launcher.layout()));
                let log = access::log(&launcher, &id);
                (now, tried(log, own.as_deref(), &may_give))
            })
        })
        .await;
        let Ok(Some((written, tried))) = read else {
            return true;
        };
        this.update(cx, |this, cx| {
            this.written = written;
            this.tried = tried;
            cx.notify();
        })
        .is_ok()
    }

    /// Save the edit that `make` makes for the profile.
    fn change(
        &mut self,
        make: impl FnOnce(&Profile) -> ProfileEdit + Send + 'static,
        cx: &mut Context<Self>,
    ) {
        let (services, id) = (AppState::services(cx), self.id.clone());
        let work = background::run(move || {
            let _one = EDITING.lock().unwrap_or_else(PoisonError::into_inner);
            let launcher = services.launcher();
            let failed = |e: &dyn std::error::Error| Problem::new(e.to_string());
            let before = launcher.profiles().get(&id).map_err(|e| failed(&e))?;
            let edit = make(&before);
            profile::update(&launcher, &id, &edit, false).map_err(|e| Problem::from_error(&e))
        });
        self.problem = None;
        self.folder_error = None;
        cx.notify();
        cx.spawn(async move |this, cx| {
            let result = work.await;
            this.update(cx, |this, cx| {
                match result {
                    Ok(Ok(saved)) => {
                        this.here = Here::new(&saved.profile.sandbox);
                        let profiles = AppState::get(cx).profiles.clone();
                        profiles.update(cx, |m, cx| m.put(saved.profile, cx));
                    }
                    Ok(Err(p)) => this.problem = Some(p),
                    Err(e) => this.problem = Some(Problem::new(e)),
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    fn change_rules(
        &mut self,
        change: impl FnOnce(&mut NetworkRules) + Send + 'static,
        cx: &mut Context<Self>,
    ) {
        self.change(
            |p| {
                let mut rules = p.sandbox.network.rules.clone();
                change(&mut rules);
                ProfileEdit {
                    sandbox_rules: Some(rules),
                    ..Default::default()
                }
            },
            cx,
        );
    }

    fn choose(&mut self, sandbox: SandboxChoice, cx: &mut Context<Self>) {
        let edit = ProfileEdit {
            sandbox,
            ..Default::default()
        };
        self.change(move |_| edit, cx);
    }

    fn change_folders(
        &mut self,
        change: impl FnOnce(&mut Vec<SharedFolder>) + Send + 'static,
        cx: &mut Context<Self>,
    ) {
        self.change(
            |p| {
                let mut folders = p.sandbox.folders.clone();
                change(&mut folders);
                ProfileEdit {
                    sandbox_folders: Some(folders),
                    ..Default::default()
                }
            },
            cx,
        );
    }

    /// Make the rule in the field.
    fn add_rule(&mut self, allow: bool, window: &mut Window, cx: &mut Context<Self>) {
        let text = self.rule.read(cx).value().trim().to_owned();
        if text.is_empty() {
            return;
        }
        match text.parse::<Site>() {
            Ok(site) if (self.rules(cx)).is_some_and(|r| r.counts(&site) != Counts::Fully) => {
                self.rule_error = Some(s::SANDBOX_RULE_NOT_SEEN.to_owned());
                cx.notify();
            }
            Ok(site) => {
                self.rule_error = None;
                self.rule.update(cx, |i, cx| i.set_value("", window, cx));
                self.change(move |p| access::decide_site(p, site, allow, None), cx);
            }
            Err(why) => {
                self.rule_error = Some(why.to_string());
                cx.notify();
            }
        }
    }

    /// Open encrypted connections for rules about a path, or never.
    fn keep_https_closed(&mut self, closed: bool, window: &mut Window, cx: &mut Context<Self>) {
        self.rule_error = None;
        self.rule.update(cx, |i, cx| {
            i.set_placeholder(example(closed), window, cx);
        });
        self.change_rules(move |r| r.keep_https_closed = closed, cx);
    }

    /// Ask for folders that the game may read.
    fn add_folder(&mut self, cx: &mut Context<Self>) {
        let paths = cx.prompt_for_paths(PathPromptOptions {
            files: false,
            directories: true,
            multiple: true,
            prompt: Some(s::SANDBOX_FOLDER_PICK.into()),
        });
        cx.spawn(async move |this, cx| {
            let picked = paths.await;
            this.update(cx, |this, cx| match picked {
                Ok(Ok(Some(paths))) => this.give(paths, cx),
                Ok(Err(e)) => {
                    this.folder_error = Some(s::file_picker_failed(&e.to_string()));
                    cx.notify();
                }
                _ => {}
            })
            .ok();
        })
        .detach();
    }

    fn give(&mut self, paths: Vec<PathBuf>, cx: &mut Context<Self>) {
        let launcher = AppState::services(cx).launcher();
        let (mut allowed, mut refused) = (Vec::new(), None);
        for path in paths {
            match launcher.check_sandbox_folder(&path) {
                Ok(()) => allowed.push(path),
                Err(why) => refused = Some(s::sandbox_folder_refused(&path, &why.to_string())),
            }
        }
        if !allowed.is_empty() {
            let add = |folders: &mut Vec<SharedFolder>| {
                for path in allowed {
                    if !folders.iter().any(|f| f.path == path) {
                        folders.push(SharedFolder::read_only(path));
                    }
                }
            };
            self.change_folders(add, cx);
        }
        self.folder_error = refused;
        cx.notify();
    }

    /// Forget what the game tried to open, or else what it tried to connect to.
    fn clear_log(&mut self, files: bool, cx: &mut Context<Self>) {
        let (services, id) = (AppState::services(cx), self.id.clone());
        let which = move |target: &Target| matches!(target, Target::File { .. }) == files;
        let work = background::run(move || access::clear(&services.launcher(), &id, which));
        cx.spawn(async move |this, cx| {
            let result = work.await;
            this.update(cx, |this, cx| {
                match result {
                    // What is left shows when the log is looked at again.
                    Ok(Ok(())) => this.written = None,
                    Ok(Err(e)) => this.problem = Some(Problem::new(e.to_string())),
                    Err(e) => this.problem = Some(Problem::new(e)),
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    // ---- what is shown ----------------------------------------------------

    /// What the game is kept from here only in part, or not at all.
    fn render_support(&self, is_there: bool, cx: &App) -> impl IntoElement {
        let theme = cx.theme();
        let missing = &self.here.support.missing;
        v_flex()
            .gap_0p5()
            .when(!is_there, |d| {
                d.child(remark(s::SANDBOX_UNAVAILABLE, theme.danger))
            })
            .when(is_there && !missing.is_empty(), |d| {
                let text = format!("{} {}", s::SANDBOX_NOT_PROTECTED, missing.join("; "));
                d.child(remark(text, theme.warning))
            })
    }

    fn render_files(
        &self,
        profile: &Profile,
        running: Option<Protection>,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let is_kept = profile.sandbox.files;
        let about = match is_kept {
            true => s::FILES_KEPT_HELP,
            false => s::FILES_OPEN_HELP,
        };
        let has_changed = running.is_some_and(|r| r.files != is_kept);
        section(s::SANDBOX_FILES, about, cx)
            .child(
                div().debug_selector(|| "keep-files".to_owned()).child(
                    Switch::new("keep-files")
                        .small()
                        .checked(is_kept)
                        .label(s::KEEP_FILES)
                        .on_click(cx.listener(|this, on: &bool, _, cx| {
                            let files = SandboxChoice {
                                files: Some(*on),
                                ..Default::default()
                            };
                            this.choose(files, cx);
                        })),
                ),
            )
            .when(is_kept, |d| {
                d.child(help(self.here.support.mechanism.clone(), cx))
                    .child(self.render_support(self.here.keeps_files, cx))
            })
            .when(has_changed, |d| {
                d.child(remark(s::SANDBOX_RUNNING_FILES, cx.theme().warning))
            })
            .when(is_kept, |d| d.child(self.render_folders(profile, cx)))
    }

    fn render_folders(&self, profile: &Profile, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme().clone();
        let folders = profile.sandbox.folders.iter().enumerate();
        let rows: Vec<_> = folders
            .map(|(i, folder)| {
                let path = folder.path.clone();
                let ways = [
                    (false, s::SANDBOX_READ, s::sandbox_let_read(&path)),
                    (true, s::SANDBOX_WRITE, s::sandbox_let_write(&path)),
                ];
                let buttons = ways.map(|(write, label, tip)| {
                    let path = path.clone();
                    let choose = act(&cx.weak_entity(), move |this, cx| {
                        let path = path.clone();
                        let set = move |folders: &mut Vec<SharedFolder>| {
                            for f in folders.iter_mut().filter(|f| f.path == path) {
                                f.write = write;
                            }
                        };
                        this.change_folders(set, cx);
                    });
                    Way {
                        label,
                        tip,
                        allows: true,
                        chosen: folder.write == write,
                        choose,
                    }
                });
                row()
                    .child(setting(&format!("folder-{i}"), buttons, cx))
                    .child(name(folder.path.display().to_string()))
                    .child(
                        Button::new(SharedString::from(format!("folder-remove-{i}")))
                            .xsmall()
                            .ghost()
                            .label(s::REMOVE)
                            .on_click(cx.listener(move |this, _, _, cx| {
                                let path = path.clone();
                                this.change_folders(move |f| f.retain(|f| f.path != path), cx);
                            })),
                    )
            })
            .collect();
        v_flex()
            .gap_1()
            .pt_2()
            .child(div().text_sm().font_medium().child(s::SANDBOX_FOLDERS))
            .child(help(s::SANDBOX_FOLDERS_HELP, cx))
            .children(rows)
            .child(
                h_flex().child(
                    Button::new("folder-add")
                        .small()
                        .outline()
                        .icon(IconName::Plus)
                        .label(s::SANDBOX_FOLDER_ADD)
                        .on_click(cx.listener(|this, _, _, cx| this.add_folder(cx))),
                ),
            )
            .when_some(self.folder_error.clone(), |d, e| {
                d.child(div().text_xs().text_color(theme.danger).child(e))
            })
    }

    /// What the game tried to reach, with the setting for each thing in the
    /// last column.
    fn render_log(&self, profile: &Profile, cx: &mut Context<Self>) -> impl IntoElement {
        let help_text = match cfg!(test) || can_watch_games() {
            true => s::SANDBOX_LOG_HELP,
            false => s::SANDBOX_LOG_HELP_FILES,
        };
        let access = profile.sandbox.network.access;
        let files = Table {
            files: true,
            title: s::SANDBOX_FOLDERS,
            what: s::SANDBOX_COLUMN_FILE,
            count: self.tried.files.len(),
            has_settings: profile.sandbox.files,
            about: (!profile.sandbox.files).then_some(s::LOG_FILES_OPEN),
        };
        let network = Table {
            files: false,
            title: s::SANDBOX_NETWORK,
            what: s::SANDBOX_COLUMN_ADDRESS,
            count: self.tried.network.len(),
            // Rules are the only setting for a single address.
            has_settings: access == NetworkAccess::Rules,
            about: match access {
                NetworkAccess::Allowed if self.here.tells_connections => {
                    Some(s::LOG_NETWORK_ALLOWED_TOLD)
                }
                NetworkAccess::Allowed => Some(s::LOG_NETWORK_ALLOWED),
                NetworkAccess::Rules => self.here.no_rules,
                NetworkAccess::Blocked => Some(s::LOG_NETWORK_BLOCKED),
            },
        };
        v_flex()
            .gap_4()
            .child(help(help_text, cx))
            .child(self.render_tried(files, |this, i, cx| this.render_file(i, profile, cx), cx))
            .child(self.render_tried(
                network,
                |this, i, cx| this.render_connection(i, profile, cx),
                cx,
            ))
    }

    /// The table of what the game tried of one kind, of which `line` makes
    /// a line.
    fn render_tried(
        &self,
        table: Table,
        line: impl Fn(&Self, usize, &mut Context<Self>) -> AnyElement,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let Table { files, count, .. } = table;
        let theme = cx.theme().clone();
        let lines: Vec<_> = (0..count.min(SHOWN)).map(|i| line(self, i, cx)).collect();
        let column = |text: &'static str| {
            let text = div()
                .text_xs()
                .text_color(theme.muted_foreground)
                .child(text);
            text.truncate()
        };
        v_flex()
            .child(
                h_flex()
                    .gap_2()
                    .pb_1()
                    .child(div().text_sm().font_medium().child(table.title))
                    .when(count > 0, |d| {
                        d.child(
                            Button::new(SharedString::from(format!("clear-files-{files}")))
                                .xsmall()
                                .ghost()
                                .label(s::SANDBOX_CLEAR_LOG)
                                .on_click(
                                    cx.listener(move |this, _, _, cx| this.clear_log(files, cx)),
                                ),
                        )
                    }),
            )
            .when_some(table.about, |d, about| d.child(help(about, cx)))
            .when(count == 0 && table.about.is_none(), |d| {
                d.child(help(s::SANDBOX_TRIED_NOTHING, cx))
            })
            .when(count > 0, |d| {
                d.child(
                    row()
                        .child(column(s::SANDBOX_COLUMN_RESULT).w(RESULT_WIDTH))
                        .child(column(table.what).flex_1().min_w_0())
                        .child(column(s::SANDBOX_COLUMN_TIMES).w(TIMES_WIDTH))
                        .when(table.has_settings, |d| {
                            d.child(column(s::SANDBOX_COLUMN_SETTING).w(SETTING_WIDTH))
                        }),
                )
            })
            .children(lines)
            .when(count > SHOWN, |d| {
                d.child(help(s::sandbox_older(count - SHOWN), cx))
            })
    }

    fn render_file(&self, i: usize, profile: &Profile, cx: &mut Context<Self>) -> AnyElement {
        let file = &self.tried.files[i];
        let given = folder_access(profile, &file.path);
        let this = cx.weak_entity();
        let set = {
            let path = file.path.clone();
            move |folder: Option<PathBuf>, access: Option<FolderAccess>| {
                let path = folder.unwrap_or_else(|| path.clone());
                act(&this, move |this, cx| {
                    let (path, access) = (path.clone(), access);
                    this.change(move |p| access::decide_folder(p, &path, access), cx);
                })
            }
        };
        // The folder that the setting is about: the one it was given with, or
        // the one that would be given.
        let chosen = (profile.sandbox.folders.iter())
            .filter(|f| file.path.starts_with(&f.path))
            .max_by_key(|f| f.path.as_os_str().len())
            .map(|f| f.path.clone());
        let folder = chosen.or_else(|| file.folders.first().cloned());
        let folder = folder.filter(|_| !file.is_own);
        let counts = profile.sandbox.files;
        let choice = folder.map(|folder| {
            let ways = [
                (None, s::SANDBOX_BLOCK, s::sandbox_no_longer(&folder)),
                (
                    Some(FolderAccess::Read),
                    s::SANDBOX_READ,
                    s::sandbox_let_read(&folder),
                ),
                (
                    Some(FolderAccess::Write),
                    s::SANDBOX_WRITE,
                    s::sandbox_let_write(&folder),
                ),
            ];
            let buttons = ways.map(|(access, label, tip)| {
                let at = access.map(|_| folder.clone());
                Way {
                    label,
                    tip,
                    allows: access.is_some(),
                    chosen: given == access,
                    choose: set(at, access),
                }
            });
            setting(&format!("tried-file-{i}"), buttons, cx)
        });
        let folders = file.folders.clone();
        let menu = (!folders.is_empty()).then(|| {
            Button::new(SharedString::from(format!("tried-file-more-{i}")))
                .xsmall()
                .ghost()
                .icon(IconName::Ellipsis)
                .tooltip(s::SANDBOX_OTHER_FOLDERS)
                .dropdown_menu(move |menu, _, _| {
                    folders.iter().fold(menu, |menu, folder| {
                        let read = set(Some(folder.clone()), Some(FolderAccess::Read));
                        let write = set(Some(folder.clone()), Some(FolderAccess::Write));
                        menu.item(PopupMenuItem::new(s::sandbox_let_read(folder)).on_click(read))
                            .item(PopupMenuItem::new(s::sandbox_let_write(folder)).on_click(write))
                    })
                })
        });
        let result = match (file.entry.allowed, file.write) {
            (true, false) => s::SANDBOX_WAS_READ,
            (true, true) => s::SANDBOX_WAS_WRITTEN,
            (false, false) => s::SANDBOX_WAS_NOT_READ,
            (false, true) => s::SANDBOX_WAS_NOT_WRITTEN,
        };
        let text = file.path.display().to_string();
        let setting = counts.then_some((choice, menu));
        let row = tried_row(&file.entry, result, text, setting, file.is_own, cx);
        row.into_any_element()
    }

    fn render_network(
        &self,
        profile: &Profile,
        running: Option<Protection>,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let theme = cx.theme().clone();
        let sandbox = &profile.sandbox;
        let access = sandbox.network.access;
        let ways = [
            (NetworkAccess::Allowed, s::NETWORK_ALLOWED),
            (NetworkAccess::Rules, s::NETWORK_RULES),
            (NetworkAccess::Blocked, s::NETWORK_BLOCKED),
        ];
        let about = match access {
            NetworkAccess::Allowed => s::NETWORK_ALLOWED_HELP,
            NetworkAccess::Rules => s::NETWORK_RULES_HELP,
            NetworkAccess::Blocked => s::NETWORK_BLOCKED_HELP,
        };
        let buttons = ways.map(|(way, label)| {
            let is_chosen = way == access;
            let button = Button::new(label)
                .small()
                .outline()
                .label(label)
                .selected(is_chosen)
                .disabled(!is_chosen && self.here.why_not(way).is_some())
                .on_click(cx.listener(move |this, _, _, cx| {
                    let network = SandboxChoice {
                        network: Some(way),
                        ..Default::default()
                    };
                    this.choose(network, cx);
                }));
            div()
                .debug_selector(move || format!("network-{way}"))
                .child(button)
        });
        // What cannot be chosen says why, and what is chosen all the same
        // that the game does not start.
        let reasons = ways.iter().filter_map(|(way, _)| {
            let color = match *way == access {
                true => theme.danger,
                false => theme.muted_foreground,
            };
            Some(remark(self.here.why_not(*way)?, color))
        });
        let is_there = self.here.why_not(access).is_none();
        let rules = &sandbox.network.rules;
        let has_rules = rules.block_others || !rules.rules.is_empty();
        section(s::SANDBOX_NETWORK, "", cx)
            .child(h_flex().gap_2().children(buttons))
            .child(help(about, cx))
            .children(reasons)
            .when(!is_there, |d| {
                d.child(remark(s::SANDBOX_UNAVAILABLE, theme.danger))
            })
            .when(!sandbox.files && access != NetworkAccess::Allowed, |d| {
                d.child(remark(s::NETWORK_WEAK, theme.warning))
                    .when(is_there, |d| d.child(self.render_support(true, cx)))
            })
            .when_some(
                running.and_then(|r| in_the_running_game(r, access)),
                |d, t| {
                    let note = div().debug_selector(|| "network-running".to_owned());
                    d.child(note.child(remark(t, theme.warning)))
                },
            )
            .when(access == NetworkAccess::Rules, |d| {
                d.child(self.render_rules(rules, cx))
            })
            .when(access != NetworkAccess::Rules && has_rules, |d| {
                d.child(help(s::sandbox_rules_kept(rules.rules.len()), cx))
            })
    }

    fn render_rules(&self, rules: &NetworkRules, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme().clone();
        let list: Vec<_> = (rules.rules.iter().enumerate())
            .map(|(i, rule)| {
                let site = rule.site.clone();
                let buttons = [true, false].map(|allow| {
                    let site = site.clone();
                    let choose = act(&cx.weak_entity(), move |this, cx| {
                        let site = site.clone();
                        this.change(move |p| access::decide_site(p, site, allow, None), cx);
                    });
                    let tip = sentence(&rule.site, allow);
                    Way {
                        label: verb(allow),
                        tip,
                        allows: allow,
                        chosen: rule.allow == allow,
                        choose,
                    }
                });
                let counts = rules.counts(&site);
                // What the rule leaves open is said where it does not count.
                let off = (counts != Counts::Fully).then(|| {
                    let whole = Site {
                        protocol: Some(Protocol::Https),
                        path: None,
                        ..site.clone()
                    };
                    let only_for_http = counts == Counts::OnlyForHttp;
                    let allowed = rules.allow_closed_https(&site);
                    s::sandbox_rule_off(&whole.to_string(), only_for_http, allowed)
                });
                let id = format!("rule-{i}");
                let choice = match counts {
                    Counts::Not => setting_off(&id, buttons, cx),
                    Counts::Fully | Counts::OnlyForHttp => setting(&id, buttons, cx),
                };
                let text = name(site.to_string());
                let muted = theme.muted_foreground;
                row()
                    .child(choice)
                    .child(
                        v_flex()
                            .flex_1()
                            .min_w_0()
                            .child(h_flex().child(text))
                            .when(counts == Counts::Not, |d| d.text_color(muted))
                            .when_some(off, |d, off| d.child(help(off, cx))),
                    )
                    .child(
                        Button::new(SharedString::from(format!("rule-remove-{i}")))
                            .xsmall()
                            .ghost()
                            .label(s::REMOVE)
                            .on_click(cx.listener(move |this, _, _, cx| {
                                let site = site.clone();
                                this.change_rules(move |r| r.rules.retain(|r| r.site != site), cx);
                            })),
                    )
            })
            .collect();
        let others = [true, false].map(|allow| {
            let choose = act(&cx.weak_entity(), move |this, cx| {
                this.change_rules(move |r| r.block_others = !allow, cx);
            });
            let tip = match allow {
                true => s::SANDBOX_OTHERS_ALLOW_TIP,
                false => s::SANDBOX_OTHERS_BLOCK_TIP,
            };
            Way {
                label: verb(allow),
                tip: tip.to_owned(),
                allows: allow,
                chosen: rules.block_others != allow,
                choose,
            }
        });
        let others_name = match rules.rules.is_empty() {
            true => s::SANDBOX_EVERYTHING,
            false => s::SANDBOX_OTHERS,
        };
        let add = |allow: bool, id: &'static str, cx: &mut Context<Self>| {
            Button::new(id)
                .small()
                .outline()
                .label(verb(allow))
                .on_click(cx.listener(move |this, _, window, cx| this.add_rule(allow, window, cx)))
        };
        v_flex()
            .gap_1()
            .child(help(s::SANDBOX_NETWORK_HELP, cx))
            .children(list)
            .child(
                row()
                    .child(setting("others", others, cx))
                    .child(name(others_name.to_owned())),
            )
            .child(
                h_flex()
                    .gap_2()
                    .child(
                        div()
                            .flex_1()
                            .max_w(px(420.))
                            .debug_selector(|| "rule-field".to_owned())
                            .child(Input::new(&self.rule).small()),
                    )
                    .child(add(true, "rule-allow", cx))
                    .child(add(false, "rule-block", cx)),
            )
            .when_some(self.rule_error.clone(), |d, e| {
                let error = div().debug_selector(|| "rule-error".to_owned());
                d.child(error.text_xs().text_color(theme.danger).child(e))
            })
            .child(
                v_flex()
                    .gap_1()
                    .pt_2()
                    .child(
                        div()
                            .debug_selector(|| "keep-https-closed".to_owned())
                            .child(
                                Switch::new("keep-https-closed")
                                    .small()
                                    .checked(rules.keep_https_closed)
                                    .label(s::SANDBOX_KEEP_HTTPS_CLOSED)
                                    .on_click(cx.listener(|this, on: &bool, window, cx| {
                                        this.keep_https_closed(*on, window, cx)
                                    })),
                            ),
                    )
                    .child(help(
                        match rules.keep_https_closed {
                            true => s::SANDBOX_HTTPS_CLOSED_HELP,
                            false => s::SANDBOX_HTTPS_OPENED_HELP,
                        },
                        cx,
                    )),
            )
    }

    fn render_connection(&self, i: usize, profile: &Profile, cx: &mut Context<Self>) -> AnyElement {
        let entry = &self.tried.network[i];
        let counts = profile.sandbox.network.access == NetworkAccess::Rules;
        let rules = &profile.sandbox.network.rules;
        let connection = entry.target.connection();
        let may = connection.is_some_and(|c| rules.may_allow(&c));
        // None can be made about a path that is not seen.
        let sites: Vec<_> = (entry.target.sites().into_iter())
            .map(|site| (rules.counts(&site), site))
            .collect();
        // Allowing the site also takes away what blocks a path of it.
        let removes = connection.zip(sites.last()).is_some_and(|(c, (_, host))| {
            let without_effect = |rules: &NetworkRules| {
                let rules_of = rules.rules.iter();
                rules_of
                    .filter(|r| rules.counts(&r.site) != Counts::Fully)
                    .count()
            };
            let mut after = rules.clone();
            let site = host.clone();
            after.settle(&c, NetworkRule { allow: true, site });
            without_effect(&after) < without_effect(rules)
        });
        let sentence = move |site: &Site, allow: bool| match allow && removes {
            true if site.path.is_none() => s::sandbox_allow_with_paths(&site.to_string()),
            _ => sentence(site, allow),
        };
        let this = cx.weak_entity();
        let target = entry.target.clone();
        let set = move |site: &Site, allow: bool| {
            let (site, target) = (site.clone(), target.clone());
            act(&this, move |this, cx| {
                let (site, target) = (site.clone(), target.clone());
                let edit = move |p: &Profile| access::decide_site(p, site, allow, Some(&target));
                this.change(edit, cx);
            })
        };
        // Of the rules that could be made the widest: the whole host.
        let host = sites.last().map(|(_, site)| site);
        let choice = host.map(|host| {
            let buttons = [true, false].map(|allow| {
                let tip = sentence(host, allow);
                Way {
                    label: verb(allow),
                    tip,
                    allows: allow,
                    chosen: may == allow,
                    choose: set(host, allow),
                }
            });
            setting(&format!("tried-site-{i}"), buttons, cx)
        });
        let menu = counts.then(|| {
            Button::new(SharedString::from(format!("tried-site-more-{i}")))
                .xsmall()
                .ghost()
                .icon(IconName::Ellipsis)
                .tooltip(s::SANDBOX_OTHER_RULES)
                .dropdown_menu(move |menu, _, _| {
                    let of = |allow: bool| sites.iter().map(move |(c, site)| (c, site, allow));
                    let all = of(!may).chain(of(may));
                    all.fold(menu, |menu, (counts, site, allow)| {
                        let item = PopupMenuItem::new(sentence(site, allow))
                            .disabled(*counts != Counts::Fully);
                        menu.item(item.on_click(set(site, allow)))
                    })
                })
        });
        let result = match entry.allowed {
            true => s::SANDBOX_WAS_CONNECTED,
            false => s::SANDBOX_WAS_NOT_CONNECTED,
        };
        let text = entry.target.to_string();
        let setting = counts.then_some((choice, menu));
        tried_row(entry, result, text, setting, false, cx).into_any_element()
    }

    fn render_account(&self, profile: &Profile, cx: &mut Context<Self>) -> impl IntoElement {
        let sandbox = &profile.sandbox;
        let about = match sandbox.real_token {
            true => s::TOKEN_GIVEN_HELP,
            false if !sandbox.files => s::TOKEN_NOT_GIVEN_HELP,
            false => s::TOKEN_KEPT_HELP,
        };
        let is_weak = !sandbox.real_token && !sandbox.files;
        section(s::ACCOUNT_TOKEN, about, cx)
            .child(
                div().debug_selector(|| "keep-token".to_owned()).child(
                    Switch::new("keep-token")
                        .small()
                        .checked(!sandbox.real_token)
                        .label(s::KEEP_TOKEN)
                        .on_click(cx.listener(|this, on: &bool, _, cx| {
                            let token = SandboxChoice {
                                real_token: Some(!*on),
                                ..Default::default()
                            };
                            this.choose(token, cx);
                        })),
                ),
            )
            .when(is_weak, |d| {
                d.child(remark(s::TOKEN_WEAK, cx.theme().warning))
            })
    }
}

/// A table of the log.
struct Table {
    /// Whether it is about files, and not the network.
    files: bool,
    title: &'static str,
    what: &'static str,
    count: usize,
    /// Whether each line has a setting that counts now.
    has_settings: bool,
    /// What there is to say about it as a whole.
    about: Option<&'static str>,
}

/// What a game that was started with `from` makes of a network that is now
/// set to `to`, where it is not simply so.
fn in_the_running_game(from: Protection, to: NetworkAccess) -> Option<&'static str> {
    if from.network == to {
        return None;
    }
    Some(match network_change(from, to) {
        NetworkChange::Now => s::NETWORK_NOW,
        NetworkChange::NewConnections => s::NETWORK_NEW_CONNECTIONS,
        NetworkChange::StillWatched => s::NETWORK_STILL_WATCHED,
        NetworkChange::NextStart if from.network == NetworkAccess::Allowed => {
            s::NETWORK_NEXT_START_ALLOWED
        }
        NetworkChange::NextStart => s::NETWORK_NEXT_START_LIMITED,
    })
}

/// A line that says something about the setting above it.
fn remark(text: impl Into<SharedString>, color: gpui::Hsla) -> gpui::Div {
    div().text_xs().text_color(color).child(text.into())
}

/// What to show of `log` for a game in the folder `own`; `may_give` tells
/// whether a folder may be given to a game.
fn tried(log: Log, own: Option<&Path>, may_give: &dyn Fn(&Path) -> bool) -> Tried {
    let mut tried = Tried::default();
    for entry in log.entries {
        let Target::File { path, write } = &entry.target else {
            tried.network.push(entry);
            continue;
        };
        let (path, write) = (path.clone(), *write);
        let is_own = own.is_some_and(|own| path.starts_with(own));
        let folders = ferrite_launcher::access::folder_of(&path)
            .ancestors()
            .take_while(|folder| !is_own && may_give(folder))
            .take(3)
            .map(Path::to_owned)
            .collect();
        tried.files.push(TriedFile {
            entry,
            path,
            write,
            folders,
            is_own,
        });
    }
    tried
}

/// Something to do on a click, also from a menu.
fn act<F: Fn(&mut SandboxTab, &mut Context<SandboxTab>) + 'static>(
    tab: &WeakEntity<SandboxTab>,
    act: F,
) -> impl Fn(&ClickEvent, &mut Window, &mut App) + use<F> {
    let tab = tab.clone();
    move |_, _, cx| {
        // Gone with the page.
        let _ = tab.update(cx, |this, cx| act(this, cx));
    }
}

/// What the field for a rule shows while it is empty.
fn example(https_stays_closed: bool) -> &'static str {
    match https_stays_closed {
        true => s::SANDBOX_RULE_PLACEHOLDER_CLOSED,
        false => s::SANDBOX_RULE_PLACEHOLDER,
    }
}

fn verb(allow: bool) -> &'static str {
    match allow {
        true => s::SANDBOX_ALLOW,
        false => s::SANDBOX_BLOCK,
    }
}

fn sentence(site: &Site, allow: bool) -> String {
    match allow {
        true => s::sandbox_allow_site(&site.to_string()),
        false => s::sandbox_block_site(&site.to_string()),
    }
}

fn section(title: &'static str, about: &'static str, cx: &App) -> gpui::Div {
    v_flex()
        .gap_1()
        .pt_3()
        .border_t_1()
        .border_color(cx.theme().border)
        .child(div().font_medium().child(title))
        .when(!about.is_empty(), |d| d.child(help(about, cx)))
}

fn row() -> gpui::Div {
    h_flex().gap_2().min_h(px(26.))
}

/// The text of a row, which gives way to what is beside it.
fn name(text: String) -> impl IntoElement {
    div()
        .debug_selector({
            let text = text.clone();
            move || format!("sandbox-{text}")
        })
        .flex_1()
        .min_w_0()
        .text_sm()
        .truncate()
        .child(text)
}

/// One of the ways to choose from in a [`setting`].
struct Way<F> {
    label: &'static str,
    /// What it does, in full.
    tip: String,
    allows: bool,
    /// Whether it is the one that counts.
    chosen: bool,
    choose: F,
}

/// A choice between a few ways. All settings of the page about one folder or
/// address look like this, and nothing else has its colors: the way that counts
/// is a green tag when it allows and a red one when it blocks. The others have
/// no color.
fn setting<const N: usize, F>(id: &str, ways: [Way<F>; N], cx: &App) -> gpui::Div
where
    F: Fn(&ClickEvent, &mut Window, &mut App) + 'static,
{
    let buttons = ways.into_iter().enumerate().map(|(i, way)| {
        let button = Button::new(SharedString::from(format!("{id}-{i}")))
            .xsmall()
            .label(way.label)
            .tooltip(way.tip)
            .toggled(way.chosen);
        if !way.chosen {
            let muted = cx.theme().muted_foreground;
            return button.ghost().text_color(muted).on_click(way.choose);
        }
        // Selected, it looks the same under the mouse: a click changes nothing.
        let (ground, text) = theme::decided(way.allows, cx.theme());
        (button.selected(true).bg(ground).text_color(text)).border_color(gpui::transparent_black())
    });
    h_flex().flex_none().gap_0p5().children(buttons)
}

/// A [`setting`] that does not count now: what is chosen is a gray tag, and
/// cannot be changed.
fn setting_off<const N: usize, F>(id: &str, ways: [Way<F>; N], cx: &App) -> gpui::Div {
    let buttons = ways.into_iter().enumerate().map(|(i, way)| {
        let button = Button::new(SharedString::from(format!("{id}-{i}")))
            .xsmall()
            .label(way.label)
            .toggled(way.chosen)
            .disabled(true);
        if !way.chosen {
            return button.ghost();
        }
        let theme = cx.theme();
        let tag = button.bg(theme.muted).text_color(theme.muted_foreground);
        tag.border_color(gpui::transparent_black())
    });
    h_flex().flex_none().gap_0p5().children(buttons)
}

const RESULT_WIDTH: gpui::Pixels = px(120.);
const TIMES_WIDTH: gpui::Pixels = px(48.);
const SETTING_WIDTH: gpui::Pixels = px(196.);

/// A line of the log: how the last try ended, what it was about, how often,
/// and the setting for the next if one counts, with a menu of others.
fn tried_row(
    entry: &Entry,
    result: &'static str,
    text: String,
    setting: Option<(Option<gpui::Div>, Option<impl IntoElement>)>,
    is_own: bool,
    cx: &App,
) -> gpui::Div {
    let theme = cx.theme();
    // Without a color, which would look like a setting.
    let (icon, color) = match entry.allowed {
        true => (IconName::Check, theme.muted_foreground),
        false => (IconName::Close, theme.foreground),
    };
    let small = |text: String| {
        let small = div().flex_none().text_xs();
        small.text_color(theme.muted_foreground).child(text)
    };
    let decide = format!("decide-{text}");
    row()
        .border_t_1()
        .border_color(theme.border)
        .child(
            h_flex()
                .w(RESULT_WIDTH)
                .flex_none()
                .gap_1()
                .text_xs()
                .text_color(color)
                .child(Icon::new(icon).xsmall())
                .child(result),
        )
        .child(name(text))
        .child(small(entry.times.to_string()).w(TIMES_WIDTH))
        .when_some(setting, |d, (choice, menu)| {
            d.child(
                h_flex()
                    .w(SETTING_WIDTH)
                    .flex_none()
                    .gap_1()
                    .when(choice.is_none() && !is_own, |d| {
                        d.child(small(s::SANDBOX_CANNOT_ALLOW.to_owned()))
                    })
                    .when(is_own, |d| {
                        let why = small(s::SANDBOX_OWN_FILE.to_owned());
                        let why = why.id(SharedString::from(decide.clone()));
                        d.child(why.tooltip(|window, cx| {
                            Tooltip::new(s::SANDBOX_OWN_FILE_TIP).build(window, cx)
                        }))
                    })
                    .children(choice.map(|c| div().debug_selector(move || decide).child(c)))
                    .children(menu),
            )
        })
}

impl Render for SandboxTab {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let Some(profile) = self.profile(cx) else {
            return div().into_any_element();
        };
        let is_any = profile.sandbox.protection().is_any();
        let jobs = AppState::get(cx).jobs.read(cx);
        let running = jobs.protection_of(&self.id, cx);
        // The settings and the log are never seen together: they are about the
        // same folders and addresses. Nor does the log move under the mouse
        // when something chosen in it makes the settings longer.
        let shows_log = self.shows_log && is_any;
        let parts = [(false, s::SANDBOX_SETTINGS), (true, s::SANDBOX_LOG)];
        v_flex()
            .gap_4()
            .when(is_any, |d| {
                let parts = parts.map(|(log, label)| {
                    let chosen = shows_log == log;
                    let button = Button::new(label).label(label).selected(chosen);
                    div()
                        .debug_selector(move || format!("sandbox-part-{log}"))
                        .child(button.small().outline().on_click(cx.listener(
                            move |this, _, _, cx| {
                                this.shows_log = log;
                                cx.notify();
                            },
                        )))
                });
                d.child(h_flex().gap_2().children(parts))
            })
            .when_some(self.problem.as_ref(), |d, p| {
                d.child(problem_panel("sandbox", p, None, cx))
            })
            .when(shows_log, |d| d.child(self.render_log(&profile, cx)))
            .when(!shows_log, |d| {
                d.child(self.render_files(&profile, running, cx))
                    .child(self.render_network(&profile, running, cx))
                    .child(self.render_account(&profile, cx))
            })
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use std::slice::from_ref;

    use ferrite_launcher::ProfileTab;
    use ferrite_launcher::access::Attempt;
    use gpui::{Modifiers, TestAppContext, VisualTestContext};

    use super::*;
    use crate::models::jobs::{JobKind, JobSpec, JobState, Reporter};
    use crate::state::testing::{wait_for, wait_to_see, window_with};
    use crate::views::shell::{Route, Shell};

    /// A folder that is not there, and what a game wants in it.
    #[cfg(not(windows))]
    const GIVEN: [&str; 4] = [
        "/ferrite-test",
        "sandbox-/ferrite-test",
        "/ferrite-test/schematics",
        "decide-/ferrite-test/schematics",
    ];
    #[cfg(windows)]
    const GIVEN: [&str; 4] = [
        "C:/ferrite-test",
        "sandbox-C:/ferrite-test",
        "C:/ferrite-test/schematics",
        "decide-C:/ferrite-test/schematics",
    ];

    const FILES_AND_RULES: SandboxChoice = SandboxChoice {
        files: Some(true),
        network: Some(NetworkAccess::Rules),
        real_token: None,
    };

    /// Click on `what`, `part` of the way from its left end to its right one.
    fn click(what: &'static str, part: f32, cx: &mut VisualTestContext) {
        wait_to_see(what, cx);
        let bounds = cx.debug_bounds(what).unwrap();
        let at = gpui::point(bounds.left() + bounds.size.width * part, bounds.center().y);
        cx.simulate_click(at, Modifiers::none());
        cx.run_until_parked();
    }

    #[test]
    fn a_folder_of_the_games_own_is_not_given_to_it() {
        let [own, _, wanted, _] = GIVEN;
        let mut log = Log::default();
        let target = Target::File {
            path: wanted.into(),
            write: false,
        };
        let attempt = Attempt {
            target,
            allowed: false,
            times: 1,
        };
        log.add(attempt, 0, 0);
        for (own, is_own) in [(Some(Path::new(own)), true), (None, false)] {
            let file = &tried(log.clone(), own, &|_| true).files[0];
            assert_eq!((file.is_own, file.folders.is_empty()), (is_own, is_own));
        }
    }

    #[gpui::test]
    fn what_was_tried_is_allowed_and_blocked(cx: &mut TestAppContext) {
        let (dir, shell, mut cx) = window_with(&["P"], cx, |window, cx| {
            let edit = ProfileEdit {
                sandbox: FILES_AND_RULES,
                sandbox_rules: Some(NetworkRules {
                    block_others: true,
                    ..Default::default()
                }),
                ..Default::default()
            };
            let services = AppState::services(cx);
            services.profiles().update("p", &edit).unwrap();
            Shell::new(Route::Home, window, cx)
        });
        let cx = &mut cx;
        let services = cx.read(AppState::services);
        let [folder, folder_row, wanted, decide_wanted] = GIVEN;
        let mut log = Log::default();
        let mut tried = |target| {
            let attempt = Attempt {
                target,
                allowed: false,
                times: 1,
            };
            log.add(attempt, 0, 0);
        };
        tried(Target::Network {
            protocol: Protocol::Https,
            host: "example.com".into(),
            port: 443,
            path: None,
        });
        tried(Target::File {
            path: wanted.into(),
            write: false,
        });
        let file = services.launcher().layout().sandbox_log("p");
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        std::fs::write(file, serde_json::to_vec(&log).unwrap()).unwrap();

        cx.update(|window, cx| {
            cx.global_mut::<AppState>().shell = Some(shell.downgrade());
            AppState::reload_from_disk(cx);
            AppState::show_tab("p", ProfileTab::Sandbox, window, cx)
        });
        cx.simulate_resize(gpui::size(px(1200.), px(1400.)));
        // What the page shows, which is what was saved.
        let profile = |cx: &App| {
            let profiles = AppState::get(cx).profiles.read(cx);
            profiles.get("p").cloned().unwrap()
        };

        // It is not there, so what would be given is the folder it is in.
        click("sandbox-part-true", 0.5, cx);
        click(decide_wanted, 0.5, cx);
        let given = [SharedFolder::read_only(folder)];
        wait_for(cx, |cx| profile(cx).sandbox.folders == given);
        click("sandbox-part-false", 0.5, cx);
        wait_to_see(folder_row, cx);
        click("sandbox-part-true", 0.5, cx);
        click(decide_wanted, 0.1, cx);
        wait_for(cx, |cx| profile(cx).sandbox.folders.is_empty());

        click("decide-https://example.com", 0.2, cx);
        let rules = |cx: &App| -> Vec<(bool, String)> {
            let rules = profile(cx).sandbox.network.rules.rules;
            rules
                .iter()
                .map(|r| (r.allow, r.site.to_string()))
                .collect()
        };
        wait_for(cx, |cx| rules(cx) == [(true, "example.com".to_owned())]);
        click("decide-https://example.com", 0.8, cx);
        wait_for(cx, |cx| rules(cx) == [(false, "example.com".to_owned())]);
        drop(dir);
    }

    #[gpui::test]
    fn rules_about_paths_are_off_while_https_stays_closed(cx: &mut TestAppContext) {
        let (dir, shell, mut cx) = window_with(&["P"], cx, |window, cx| {
            let edit = ProfileEdit {
                sandbox: FILES_AND_RULES,
                sandbox_rules: Some(NetworkRules {
                    rules: vec![NetworkRule {
                        allow: false,
                        site: "https://example.com/private".parse().unwrap(),
                    }],
                    ..Default::default()
                }),
                ..Default::default()
            };
            let services = AppState::services(cx);
            services.profiles().update("p", &edit).unwrap();
            let mut log = Log::default();
            let attempt = Attempt {
                target: Target::Network {
                    protocol: Protocol::Https,
                    host: "example.com".into(),
                    port: 443,
                    path: None,
                },
                allowed: false,
                times: 1,
            };
            log.add(attempt, 0, 0);
            let file = services.launcher().layout().sandbox_log("p");
            std::fs::create_dir_all(file.parent().unwrap()).unwrap();
            std::fs::write(file, serde_json::to_vec(&log).unwrap()).unwrap();
            Shell::new(Route::Home, window, cx)
        });
        let cx = &mut cx;
        cx.update(|window, cx| {
            cx.global_mut::<AppState>().shell = Some(shell.downgrade());
            AppState::reload_from_disk(cx);
            AppState::show_tab("p", ProfileTab::Sandbox, window, cx)
        });
        cx.simulate_resize(gpui::size(px(1200.), px(1400.)));
        let rules = |cx: &App| {
            let profiles = AppState::get(cx).profiles.read(cx);
            profiles.get("p").unwrap().sandbox.network.rules.clone()
        };
        let sites = |cx: &App| -> Vec<(bool, String)> {
            let rules = rules(cx).rules;
            (rules.iter().map(|r| (r.allow, r.site.to_string()))).collect()
        };
        let private = (false, "https://example.com/private".to_owned());

        click("keep-https-closed", 0.05, cx);
        wait_for(cx, |cx| rules(cx).keep_https_closed);
        assert_eq!(cx.read(sites), from_ref(&private), "the rule is kept");

        // None is added, and a rule about a whole site is.
        click("rule-field", 0.5, cx);
        cx.simulate_input("https://example.com/other");
        cx.simulate_keystrokes("enter");
        wait_to_see("rule-error", cx);
        assert_eq!(cx.read(sites), from_ref(&private));
        cx.simulate_keystrokes("secondary-a");
        cx.simulate_input("a.example.com");
        cx.simulate_keystrokes("enter");
        let other = (false, "a.example.com".to_owned());
        wait_for(cx, |cx| sites(cx) == [private.clone(), other.clone()]);

        // The rule that is off blocks the site, until the site is allowed.
        click("sandbox-part-true", 0.5, cx);
        click("decide-https://example.com", 0.2, cx);
        let whole = (true, "example.com".to_owned());
        wait_for(cx, |cx| sites(cx) == [other.clone(), whole.clone()]);

        click("sandbox-part-false", 0.5, cx);
        click("keep-https-closed", 0.05, cx);
        wait_for(cx, |cx| !rules(cx).keep_https_closed);
        drop(dir);
    }

    #[gpui::test]
    fn each_part_is_chosen_on_its_own(cx: &mut TestAppContext) {
        let (dir, shell, mut cx) = window_with(&["P"], cx, |window, cx| {
            let edit = ProfileEdit {
                sandbox: FILES_AND_RULES,
                sandbox_rules: Some(NetworkRules {
                    block_others: true,
                    ..Default::default()
                }),
                ..Default::default()
            };
            let services = AppState::services(cx);
            services.profiles().update("p", &edit).unwrap();
            Shell::new(Route::Home, window, cx)
        });
        let cx = &mut cx;
        cx.update(|window, cx| {
            cx.global_mut::<AppState>().shell = Some(shell.downgrade());
            AppState::reload_from_disk(cx);
            AppState::show_tab("p", ProfileTab::Sandbox, window, cx)
        });
        cx.simulate_resize(gpui::size(px(1200.), px(1400.)));
        let sandbox = |cx: &App| {
            let profiles = AppState::get(cx).profiles.read(cx);
            profiles.get("p").unwrap().sandbox.clone()
        };
        wait_to_see("rule-field", cx);
        let before = cx.read(sandbox);

        // The rules are there again when they are chosen again.
        click("network-allowed", 0.5, cx);
        wait_for(cx, |cx| {
            sandbox(cx).network.access == NetworkAccess::Allowed
        });
        cx.run_until_parked();
        assert!(cx.debug_bounds("rule-field").is_none());
        click("network-blocked", 0.5, cx);
        wait_for(cx, |cx| sandbox(cx).blocks_network());
        click("keep-files", 0.05, cx);
        wait_for(cx, |cx| !sandbox(cx).files);
        click("keep-token", 0.05, cx);
        wait_for(cx, |cx| sandbox(cx).real_token != before.real_token);
        assert!(cx.read(sandbox).blocks_network());
        click("network-rules", 0.5, cx);
        wait_for(cx, |cx| sandbox(cx).network == before.network);
        wait_to_see("rule-field", cx);
        drop(dir);
    }

    #[gpui::test]
    fn a_running_game_is_not_said_to_have_changed(cx: &mut TestAppContext) {
        let (end, ended) = std::sync::mpsc::channel::<()>();
        let (dir, shell, mut cx) =
            window_with(&["P"], cx, |window, cx| Shell::new(Route::Home, window, cx));
        let cx = &mut cx;
        cx.update(|window, cx| {
            cx.global_mut::<AppState>().shell = Some(shell.downgrade());
            AppState::reload_from_disk(cx);
            AppState::show_tab("p", ProfileTab::Sandbox, window, cx);
            let jobs = AppState::get(cx).jobs.clone();
            let spec = JobSpec {
                kind: JobKind::Play,
                title: "P".into(),
                profile: Some("p".into()),
                stop: None,
            };
            let work = move |_: &Reporter<()>| ended.recv().ok();
            let job = jobs.update(cx, |jobs, cx| {
                jobs.start(spec, work, |_, ()| {}, |_, _, _| JobState::Succeeded, cx)
            });
            job.update(cx, |job, cx| {
                job.game_running = true;
                job.protection = Some(Protection {
                    files: false,
                    network: NetworkAccess::Allowed,
                });
                cx.notify();
            });
        });
        cx.simulate_resize(gpui::size(px(1200.), px(1400.)));
        wait_to_see("network-allowed", cx);
        assert!(cx.debug_bounds("network-running").is_none());
        click("network-blocked", 0.5, cx);
        wait_to_see("network-running", cx);
        click("network-allowed", 0.5, cx);
        let is_allowed = |cx: &App| {
            let profiles = AppState::get(cx).profiles.read(cx);
            !profiles.get("p").unwrap().sandbox.blocks_network()
        };
        wait_for(cx, is_allowed);
        cx.run_until_parked();
        assert!(cx.debug_bounds("network-running").is_none());
        // Nothing that is not so is said of any change.
        let all = [
            NetworkAccess::Allowed,
            NetworkAccess::Rules,
            NetworkAccess::Blocked,
        ];
        for (from, to) in all.iter().flat_map(|from| all.map(|to| (*from, to))) {
            for files in [true, false] {
                let started = Protection {
                    files,
                    network: from,
                };
                assert_eq!(in_the_running_game(started, to).is_none(), from == to);
            }
        }
        drop(end);
        drop(dir);
    }
}
