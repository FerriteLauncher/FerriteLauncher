//! The Sandbox tab: what the game may reach. Its level, the folders and the
//! addresses of the network it may use, each with a list of what it tried,
//! from which that is allowed or blocked, and the account's token.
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
    NetworkRules, Profile, ProfileEdit, SandboxLevel, SandboxSupport, SharedFolder, Site,
    TOKEN_CAN_STAY_HERE, can_watch_games, sandbox_support,
};
use gpui::{
    AnyElement, App, AppContext as _, ClickEvent, Context, Entity, InteractiveElement as _,
    IntoElement, ParentElement as _, PathPromptOptions, Render, SharedString, Styled as _,
    WeakEntity, Window, div, prelude::FluentBuilder as _, px,
};
use gpui_component::button::{Button, ButtonGroup, ButtonVariants as _};
use gpui_component::input::{Input, InputState};
use gpui_component::menu::{DropdownMenu as _, PopupMenuItem};
use gpui_component::switch::Switch;
use gpui_component::{
    ActiveTheme as _, Icon, IconName, Selectable as _, Sizable as _, StyledExt as _, h_flex, v_flex,
};

use super::problem::problem_panel;
use super::version_fields::label_row;
use crate::background;
use crate::state::AppState;
use crate::strings as s;
use crate::widgets::{badge, help, on_enter};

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
}

pub struct SandboxTab {
    id: String,
    support: SandboxSupport,
    /// Whether there can be rules for single addresses here.
    can_watch: bool,
    tried: Tried,
    /// When the log that `tried` is from was written.
    written: Option<SystemTime>,
    rule: Entity<InputState>,
    rule_error: Option<String>,
    folder_error: Option<String>,
    problem: Option<Problem>,
}

/// One edit at a time, each based on what the one before has made.
static EDITING: Mutex<()> = Mutex::new(());

impl SandboxTab {
    pub fn new(profile: &Profile, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let rule =
            cx.new(|cx| InputState::new(window, cx).placeholder(s::SANDBOX_RULE_PLACEHOLDER));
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
        Self {
            id: profile.id.clone(),
            support: sandbox_support(profile.sandbox),
            can_watch: cfg!(test) || can_watch_games(),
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
        self.profile(cx).map(|p| p.sandbox_network)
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
                (now, tried(access::log(&launcher, &id), &may_give))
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
                        this.support = sandbox_support(saved.profile.sandbox);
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
                let mut rules = p.sandbox_network.clone();
                change(&mut rules);
                ProfileEdit {
                    sandbox_network: Some(rules),
                    ..Default::default()
                }
            },
            cx,
        );
    }

    fn change_folders(
        &mut self,
        change: impl FnOnce(&mut Vec<SharedFolder>) + Send + 'static,
        cx: &mut Context<Self>,
    ) {
        self.change(
            |p| {
                let mut folders = p.sandbox_folders.clone();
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

    fn render_level(&self, chosen: SandboxLevel, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme().clone();
        let levels = [
            (SandboxLevel::Off, s::SANDBOX_OFF),
            (SandboxLevel::Filesystem, s::SANDBOX_FILES),
            (SandboxLevel::Strict, s::SANDBOX_STRICT),
        ];
        let support = &self.support;
        let warning = |text: String, color| div().text_xs().text_color(color).child(text);
        let about = v_flex()
            .flex_1()
            .min_w_0()
            .gap_0p5()
            .child(help(
                match chosen {
                    SandboxLevel::Off => s::SANDBOX_OFF_HELP.to_owned(),
                    SandboxLevel::Filesystem if self.can_watch => s::SANDBOX_FILES_HELP.to_owned(),
                    level => capitalized(level.description()),
                },
                cx,
            ))
            .when(chosen.is_enabled(), |d| {
                d.child(help(support.mechanism.clone(), cx))
            })
            .when(!support.available, |d| {
                d.child(warning(s::SANDBOX_UNAVAILABLE.to_owned(), theme.danger))
            })
            .when(!support.missing.is_empty(), |d| {
                let missing = support.missing.join("; ");
                let text = format!("{} {missing}", s::SANDBOX_NOT_PROTECTED);
                d.child(warning(text, theme.warning))
            });
        v_flex()
            .gap_2()
            .child(label_row(
                s::SANDBOX_LEVEL,
                ButtonGroup::new("sandbox-level")
                    .small()
                    .children(levels.iter().map(|(level, label)| {
                        Button::new(SharedString::from(format!("sandbox-{}", level.key())))
                            .label(*label)
                            .selected(chosen == *level)
                    }))
                    .on_click(cx.listener(move |this, sel: &Vec<usize>, _, cx| {
                        if let Some(i) = sel.first() {
                            let edit = ProfileEdit {
                                sandbox: Some(levels[*i].0),
                                ..Default::default()
                            };
                            this.change(move |_| edit, cx);
                        }
                    })),
            ))
            .child(label_row("", about))
    }

    fn render_folders(&self, profile: &Profile, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme().clone();
        let folders = profile.sandbox_folders.iter().enumerate();
        let rows: Vec<_> = folders
            .map(|(i, folder)| {
                let (path, to_remove) = (folder.path.clone(), folder.path.clone());
                row()
                    .child(Icon::new(IconName::FolderOpen).small())
                    .child(name(folder.path.display().to_string()))
                    .child(
                        Switch::new(SharedString::from(format!("folder-write-{i}")))
                            .small()
                            .checked(folder.write)
                            .label(s::SANDBOX_FOLDER_WRITE)
                            .on_click(cx.listener(move |this, on: &bool, _, cx| {
                                let (path, on) = (path.clone(), *on);
                                let set = move |folders: &mut Vec<SharedFolder>| {
                                    for f in folders.iter_mut().filter(|f| f.path == path) {
                                        f.write = on;
                                    }
                                };
                                this.change_folders(set, cx);
                            })),
                    )
                    .child(
                        Button::new(SharedString::from(format!("folder-remove-{i}")))
                            .xsmall()
                            .ghost()
                            .label(s::REMOVE)
                            .on_click(cx.listener(move |this, _, _, cx| {
                                let path = to_remove.clone();
                                this.change_folders(move |f| f.retain(|f| f.path != path), cx);
                            })),
                    )
            })
            .collect();
        section(s::SANDBOX_FOLDERS, s::SANDBOX_FOLDERS_HELP, cx)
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
            .child(self.render_tried(
                true,
                s::SANDBOX_TRIED_FILES,
                self.tried.files.len(),
                |this, i, cx| this.render_file(i, profile, cx),
                cx,
            ))
    }

    /// The list of what the game tried of one kind, of which `line` makes
    /// a line.
    fn render_tried(
        &self,
        files: bool,
        title: &'static str,
        count: usize,
        line: impl Fn(&Self, usize, &mut Context<Self>) -> AnyElement,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let lines: Vec<_> = (0..count.min(SHOWN)).map(|i| line(self, i, cx)).collect();
        v_flex()
            .gap_1()
            .pt_2()
            .child(
                h_flex()
                    .gap_2()
                    .child(div().text_sm().child(title))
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
            .children(lines)
            .when(count == 0, |d| d.child(help(s::SANDBOX_TRIED_NOTHING, cx)))
            .when(count > SHOWN, |d| {
                d.child(help(s::sandbox_older(count - SHOWN), cx))
            })
    }

    fn render_file(&self, i: usize, profile: &Profile, cx: &mut Context<Self>) -> AnyElement {
        let file = &self.tried.files[i];
        let wanted = match file.write {
            true => FolderAccess::Change,
            false => FolderAccess::Read,
        };
        let given = folder_access(profile, &file.path);
        let is_enough = given >= Some(wanted);
        let news = match (file.entry.allowed, is_enough) {
            (false, true) => Some(s::SANDBOX_ALLOWED_NEXT),
            (true, false) => Some(s::SANDBOX_BLOCKED_NEXT),
            _ => None,
        };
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
        let button = Button::new(SharedString::from(format!("tried-file-{i}")))
            .xsmall()
            .outline();
        let button = match (is_enough, file.folders.first()) {
            (true, _) => {
                let mut chosen = profile.sandbox_folders.iter();
                let folder = chosen.find(|f| file.path.starts_with(&f.path));
                Some(
                    button
                        .label(s::SANDBOX_BLOCK)
                        .when_some(folder, |b, f| b.tooltip(s::sandbox_no_longer(&f.path)))
                        .on_click(set(None, None)),
                )
            }
            // Nothing that may be given to a game, such as the home folder.
            (false, None) => None,
            (false, Some(folder)) => {
                let (label, tip) = match file.write {
                    true => (s::SANDBOX_ALLOW_CHANGING, s::sandbox_let_change(folder)),
                    false => (s::SANDBOX_ALLOW_READING, s::sandbox_let_read(folder)),
                };
                let act = set(Some(folder.clone()), Some(wanted));
                Some(button.label(label).tooltip(tip).on_click(act))
            }
        };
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
                        let change = set(Some(folder.clone()), Some(FolderAccess::Change));
                        menu.item(PopupMenuItem::new(s::sandbox_let_read(folder)).on_click(read))
                            .item(
                                PopupMenuItem::new(s::sandbox_let_change(folder)).on_click(change),
                            )
                    })
                })
        });
        let kind = match file.write {
            true => s::SANDBOX_CHANGE,
            false => s::SANDBOX_READ,
        };
        let text = file.path.display().to_string();
        let decide = format!("decide-{text}");
        tried_row(&file.entry, Some(kind), text, news, cx)
            .children(button.map(|b| div().debug_selector(move || decide).child(b)))
            .children(menu)
            .into_any_element()
    }

    fn render_network(&self, profile: &Profile, cx: &mut Context<Self>) -> impl IntoElement {
        let rules = &profile.sandbox_network;
        let is_whole = profile.sandbox.blocks_network();
        let body = if is_whole {
            div().child(help(s::SANDBOX_NETWORK_BLOCKED, cx))
        } else if self.can_watch {
            div().child(self.render_rules(rules, cx))
        } else {
            div().child(help(s::SANDBOX_NETWORK_ONLY_LINUX, cx)).when(
                *rules != NetworkRules::default(),
                |d| {
                    d.child(help(s::SANDBOX_RULES_NOT_HERE, cx)).child(
                        h_flex().pt_1().child(
                            Button::new("remove-rules")
                                .small()
                                .outline()
                                .label(s::SANDBOX_REMOVE_RULES)
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.change_rules(|r| *r = NetworkRules::default(), cx)
                                })),
                        ),
                    )
                },
            )
        };
        section(s::SANDBOX_NETWORK, "", cx)
            .child(body)
            .when(self.can_watch, |d| {
                d.child(self.render_tried(
                    false,
                    s::SANDBOX_TRIED_NETWORK,
                    self.tried.network.len(),
                    |this, i, cx| this.render_connection(i, rules, is_whole, cx),
                    cx,
                ))
            })
    }

    fn render_rules(&self, rules: &NetworkRules, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme().clone();
        let others = [
            (false, s::SANDBOX_OTHERS_ALLOW),
            (true, s::SANDBOX_OTHERS_BLOCK),
        ];
        let list: Vec<_> = (rules.rules.iter().enumerate())
            .map(|(i, rule)| {
                let (allow, site) = (rule.allow, rule.site.clone());
                let to_remove = site.clone();
                row()
                    .child(state_badge(allow, cx))
                    .child(name(site.to_string()))
                    .child(
                        Button::new(SharedString::from(format!("rule-turn-{i}")))
                            .xsmall()
                            .outline()
                            .label(verb(!allow))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                let site = site.clone();
                                this.change(
                                    move |p| access::decide_site(p, site, !allow, None),
                                    cx,
                                );
                            })),
                    )
                    .child(
                        Button::new(SharedString::from(format!("rule-remove-{i}")))
                            .xsmall()
                            .ghost()
                            .label(s::REMOVE)
                            .on_click(cx.listener(move |this, _, _, cx| {
                                let site = to_remove.clone();
                                this.change_rules(move |r| r.rules.retain(|r| r.site != site), cx);
                            })),
                    )
            })
            .collect();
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
            .child(
                h_flex()
                    .gap_3()
                    .py_1()
                    .child(div().text_sm().child(s::SANDBOX_OTHERS))
                    .child(
                        ButtonGroup::new("sandbox-others")
                            .small()
                            .children(others.iter().map(|(block, label)| {
                                Button::new(SharedString::from(format!("others-{block}")))
                                    .label(*label)
                                    .selected(rules.block_others == *block)
                            }))
                            .on_click(cx.listener(move |this, sel: &Vec<usize>, _, cx| {
                                if let Some(i) = sel.first() {
                                    let block = others[*i].0;
                                    this.change_rules(move |r| r.block_others = block, cx);
                                }
                            })),
                    ),
            )
            .children(list)
            .child(
                h_flex()
                    .gap_2()
                    .child(
                        div()
                            .flex_1()
                            .max_w(px(420.))
                            .child(Input::new(&self.rule).small()),
                    )
                    .child(add(true, "rule-allow", cx))
                    .child(add(false, "rule-block", cx)),
            )
            .when_some(self.rule_error.clone(), |d, e| {
                d.child(div().text_xs().text_color(theme.danger).child(e))
            })
    }

    fn render_connection(
        &self,
        i: usize,
        rules: &NetworkRules,
        is_whole: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let entry = &self.tried.network[i];
        let connection = entry.target.connection();
        let may = !is_whole && connection.is_some_and(|c| rules.may_allow(&c));
        let news = match (entry.allowed, may) {
            (false, true) => Some(s::SANDBOX_ALLOWED_NOW),
            (true, false) => Some(s::SANDBOX_BLOCKED_NOW),
            _ => None,
        };
        let sites = entry.target.sites();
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
        let text = entry.target.to_string();
        let decide = format!("decide-{text}");
        tried_row(entry, None, text, news.filter(|_| !is_whole), cx)
            // Of the rules that could be made the widest: the whole host.
            .when_some(sites.last().filter(|_| !is_whole).cloned(), |d, host| {
                let button = Button::new(SharedString::from(format!("tried-site-{i}")))
                    .xsmall()
                    .outline()
                    .label(verb(!may))
                    .tooltip(sentence(&host, !may))
                    .on_click(set(&host, !may));
                let menu = Button::new(SharedString::from(format!("tried-site-more-{i}")))
                    .xsmall()
                    .ghost()
                    .icon(IconName::Ellipsis)
                    .tooltip(s::SANDBOX_OTHER_RULES)
                    .dropdown_menu(move |menu, _, _| {
                        let of = |allow: bool| sites.iter().map(move |site| (site, allow));
                        of(!may).chain(of(may)).fold(menu, |menu, (site, allow)| {
                            let item = PopupMenuItem::new(sentence(site, allow));
                            menu.item(item.on_click(set(site, allow)))
                        })
                    });
                d.child(div().debug_selector(move || decide).child(button))
                    .child(menu)
            })
            .into_any_element()
    }

    fn render_account(&self, profile: &Profile, cx: &mut Context<Self>) -> impl IntoElement {
        let about = match profile.real_token {
            true => s::TOKEN_GIVEN_HELP,
            false => s::TOKEN_KEPT_HELP,
        };
        section(s::ACCOUNT_TOKEN, about, cx).child(
            Switch::new("keep-token")
                .small()
                .checked(!profile.real_token)
                .label(s::KEEP_TOKEN)
                .on_click(cx.listener(|this, on: &bool, _, cx| {
                    let edit = ProfileEdit {
                        real_token: Some(!*on),
                        ..Default::default()
                    };
                    this.change(move |_| edit, cx);
                })),
        )
    }
}

/// What to show of `log`; `may_give` tells whether a folder may be given to a
/// game.
fn tried(log: Log, may_give: &dyn Fn(&Path) -> bool) -> Tried {
    let mut tried = Tried::default();
    for entry in log.entries {
        let Target::File { path, write } = &entry.target else {
            tried.network.push(entry);
            continue;
        };
        let (path, write) = (path.clone(), *write);
        let folders = ferrite_launcher::access::folder_of(&path)
            .ancestors()
            .take_while(|folder| may_give(folder))
            .take(3)
            .map(Path::to_owned)
            .collect();
        tried.files.push(TriedFile {
            entry,
            path,
            write,
            folders,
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

fn state_badge(allowed: bool, cx: &App) -> impl IntoElement {
    let theme = cx.theme();
    div().w(px(64.)).flex_none().child(match allowed {
        true => badge(s::SANDBOX_ALLOWED, theme.success),
        false => badge(s::SANDBOX_BLOCKED, theme.danger),
    })
}

/// A line about `entry`, without its buttons.
fn tried_row(
    entry: &Entry,
    kind: Option<&'static str>,
    text: String,
    news: Option<&'static str>,
    cx: &App,
) -> gpui::Div {
    let muted = cx.theme().muted_foreground;
    let small = |text: String| div().flex_none().text_xs().text_color(muted).child(text);
    row()
        .child(state_badge(entry.allowed, cx))
        .when_some(kind, |d, kind| d.child(small(kind.to_owned()).w(px(48.))))
        .child(name(text))
        .when_some(news, |d, news| d.child(small(news.to_owned())))
        .child(small(s::sandbox_times(entry.times)))
}

fn capitalized(text: &str) -> String {
    let mut chars = text.chars();
    match chars.next() {
        Some(first) => first.to_uppercase().chain(chars).collect::<String>() + ".",
        None => String::new(),
    }
}

impl Render for SandboxTab {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let Some(profile) = self.profile(cx) else {
            return div().into_any_element();
        };
        let level = profile.sandbox;
        v_flex()
            .gap_4()
            .child(self.render_level(level, cx))
            .when_some(self.problem.as_ref(), |d, p| {
                d.child(problem_panel("sandbox", p, None, cx))
            })
            .when(level.is_enabled(), |d| {
                d.child(self.render_folders(&profile, cx))
                    .child(self.render_network(&profile, cx))
            })
            .when(
                level == SandboxLevel::Filesystem && TOKEN_CAN_STAY_HERE,
                |d| d.child(self.render_account(&profile, cx)),
            )
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use ferrite_launcher::access::Attempt;
    use ferrite_launcher::{ProfileTab, Protocol};
    use gpui::{Modifiers, TestAppContext, VisualTestContext};

    use super::*;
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

    fn click(what: &'static str, cx: &mut VisualTestContext) {
        wait_to_see(what, cx);
        let at = cx.debug_bounds(what).unwrap().center();
        cx.simulate_click(at, Modifiers::none());
        cx.run_until_parked();
    }

    #[gpui::test]
    fn what_was_tried_is_allowed_and_blocked(cx: &mut TestAppContext) {
        let (dir, shell, mut cx) = window_with(&["P"], cx, |window, cx| {
            let edit = ProfileEdit {
                sandbox: Some(SandboxLevel::Filesystem),
                sandbox_network: Some(NetworkRules {
                    block_others: true,
                    rules: Vec::new(),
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
        let profile = || services.profiles().get("p").unwrap();

        // It is not there, so what would be given is the folder it is in.
        click(decide_wanted, cx);
        let given = [SharedFolder::read_only(folder)];
        wait_for(cx, |_| profile().sandbox_folders == given);
        wait_to_see(folder_row, cx);
        click(decide_wanted, cx);
        wait_for(cx, |_| profile().sandbox_folders.is_empty());

        click("decide-https://example.com", cx);
        let rules = || -> Vec<(bool, String)> {
            let rules = profile().sandbox_network.rules;
            rules
                .iter()
                .map(|r| (r.allow, r.site.to_string()))
                .collect()
        };
        wait_for(cx, |_| rules() == [(true, "example.com".to_owned())]);
        wait_to_see("sandbox-example.com", cx);
        click("decide-https://example.com", cx);
        wait_for(cx, |_| rules() == [(false, "example.com".to_owned())]);
        drop(dir);
    }
}
