//! The mods in a mods folder as a list, for the Mods tab and for the mods
//! of a server: each modpack as one row that opens to show its mods, a
//! switch for every mod and for a modpack as a whole, and a field to filter
//! the list.

use std::collections::{HashMap, HashSet};
use std::ops::Range;
use std::path::PathBuf;
use std::rc::Rc;

use ferrite_app::Problem;
use ferrite_app::flows::modpack::mods_of;
use ferrite_app::flows::mods::{
    InstalledMods, InstalledRow, ProjectChange, ProjectRow, is_downloadable,
};
use ferrite_launcher::modpacks::{
    self, LastUpdate, Member, Modpack, Outside, PackState, PackSwitch, RemovePlan,
};
use ferrite_launcher::{
    LauncherError, ModSource, PackFormat, PackRuns, PageOf, Profile, UndoPlan, switch,
};
use gpui::{
    AnyElement, AnyWindowHandle, App, AppContext as _, ClickEvent, Context, EventEmitter, Hsla,
    InteractiveElement as _, IntoElement, ParentElement as _, Render, SharedString,
    StatefulInteractiveElement as _, Styled as _, WeakEntity, Window, div,
    prelude::FluentBuilder as _, px,
};
use gpui_component::button::{Button, ButtonVariants as _};
use gpui_component::menu::{ContextMenuExt as _, PopupMenu};
use gpui_component::notification::Notification;
use gpui_component::switch::Switch;
use gpui_component::{
    ActiveTheme as _, Disableable as _, Icon, Sizable as _, StyledExt as _, WindowExt as _, h_flex,
    v_flex,
};
use gpui_kit_assets::IconName;

use super::carry::{self, Carried, CopyOf, Picture};
use super::menu;
use super::mod_change::{self, Subject, Then};
use super::mod_undo;
use super::pack_update;
use super::problem::problem_panel;
use super::version_cell::{Newer, VersionCell};
use crate::background;
use crate::icons::IconRequest;
use crate::mod_icons::{ModIcon, ModNames, ModsOf, dialog_title};
use crate::models::updates::{Entry, Item};
use crate::rows::rows;
use crate::state::AppState;
use crate::strings as s;
use crate::widgets::{Filter, badge, has_words, help, nothing_matches, project_icon};

const ROW_HEIGHT: f32 = 46.;
/// In windows narrower than these the list leaves out what requires a mod,
/// and then the source too, for the names to have room.
const WIDE: f32 = 1100.;
const MIDDLE: f32 = 950.;

pub enum ModListEvent {
    /// Something changed in the folder: it has to be read again.
    Changed,
    /// The user wants to remove this mod.
    Remove(Box<InstalledRow>),
    /// The user wants something with the mod project that has this id.
    Project(ProjectAct, String),
}

/// What can be done with a mod project.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProjectAct {
    Build,
    Edit,
    Remove,
}

/// A row of the list.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Line {
    /// The modpack at this place.
    Pack(usize),
    /// The installed mod at this place.
    Mod { at: usize, inside: bool },
    /// The mod project at this place.
    Project(usize),
    /// The jar at this place among those the launcher did not install.
    Jar { at: usize, inside: bool },
}

/// The rows to show: modpacks first, then the mods that the user develops, then
/// those that are in no modpack. The mods of a modpack show under it when it is in `open`. With `words`, only
/// what has them shows, and mods of modpacks that are closed too.
fn lines(list: &InstalledMods, open: &HashSet<String>, words: &[String]) -> Vec<Line> {
    let mut of_pack: HashMap<&str, usize> = HashMap::new();
    for (i, pack) in list.packs.iter().enumerate() {
        for m in &pack.members {
            of_pack.insert(m.file.as_str(), i);
        }
    }
    let mut inside: Vec<Vec<(Line, bool)>> = vec![Vec::new(); list.packs.len()];
    let mut outside = Vec::new();
    let mods = list.rows.iter().enumerate().map(|(at, r)| {
        let m = &r.installed;
        let slug = m.slug.as_deref().unwrap_or_default();
        let shown = has_words(words, &[&m.title, &m.file_name, slug]);
        (at, m.file_name.as_str(), shown, true)
    });
    let jars = list.untracked.iter().enumerate();
    let jars = jars.map(|(at, u)| (at, u.file.as_str(), has_words(words, &[&u.file]), false));
    for (at, file, shown, installed) in mods.chain(jars) {
        let pack = of_pack.get(file);
        let inside_one = pack.is_some();
        let line = match installed {
            true => Line::Mod {
                at,
                inside: inside_one,
            },
            false => Line::Jar {
                at,
                inside: inside_one,
            },
        };
        match pack {
            Some(&i) => inside[i].push((line, shown)),
            // It has a row as a project.
            None if !installed && list.project_of(file).is_some() => {}
            None if shown => outside.push(line),
            None => {}
        }
    }
    let mut out = Vec::new();
    for (i, pack) in list.packs.iter().enumerate() {
        let record = &pack.record;
        let named = has_words(words, &[&record.title()]);
        let found = inside[i].iter().any(|(_, shown)| *shown);
        if !named && !found {
            continue;
        }
        out.push(Line::Pack(i));
        let is_open = open.contains(&pack.key);
        let filtered = !words.is_empty() && !named;
        let mods = inside[i].iter();
        let mods = mods.filter(|(_, shown)| if filtered { *shown } else { is_open });
        out.extend(mods.map(|(line, _)| *line));
    }
    let projects = list.projects.iter().enumerate();
    out.extend(projects.filter_map(|(at, row)| {
        let p = &row.project;
        let folder = p.settings.folder.to_string_lossy();
        let file = p.file.as_deref().unwrap_or_default();
        let inside_one = row.file().is_some_and(|f| of_pack.contains_key(f));
        let shown = has_words(words, &[&p.title(), file, &folder]);
        (shown && !inside_one).then_some(Line::Project(at))
    }));
    out.extend(outside);
    out
}

pub struct ModList {
    window: AnyWindowHandle,
    profile: String,
    runs: PackRuns,
    of: ModsOf,
    list: Option<InstalledMods>,
    dir: Option<PathBuf>,
    /// The keys of the modpacks that show their mods.
    open: HashSet<String>,
    filter: Filter,
    /// Other work keeps the mods from being changed.
    locked: bool,
    /// Jars and modpacks that are being switched, with what they become.
    switching: HashMap<String, bool>,
    problem: Option<Problem>,
    /// The last update of a modpack, which can be undone or was.
    last_update: Option<LastUpdate>,
    /// The same of the mods, unless it is told above the list.
    undo: Option<UndoPlan>,
}

impl EventEmitter<ModListEvent> for ModList {}

impl ModList {
    pub fn new(
        profile: String,
        runs: PackRuns,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        cx.observe(&AppState::updates(cx), |_, _, cx| cx.notify())
            .detach();
        // Other versions count as newer once a box for them is ticked.
        let mut shown = AppState::shown_versions(cx);
        cx.observe_global::<AppState>(move |this, cx| {
            let before = std::mem::replace(&mut shown, AppState::shown_versions(cx));
            if let Some(profile) = this.profile(cx).filter(|_| before != shown) {
                let runs = this.runs;
                AppState::updates(cx).update(cx, |m, cx| m.ask_if_old(&profile, runs, cx));
            }
        })
        .detach();
        Self {
            window: window.window_handle(),
            of: ModsOf {
                profile: profile.clone(),
                server: runs == PackRuns::Server,
            },
            profile,
            runs,
            list: None,
            dir: None,
            open: HashSet::new(),
            filter: Filter::new(s::MODS_WORD, window, cx),
            locked: false,
            switching: HashMap::new(),
            problem: None,
            last_update: None,
            undo: None,
        }
    }

    /// Show `list`, the mods in `dir`.
    pub fn show(&mut self, list: InstalledMods, dir: PathBuf, cx: &mut Context<Self>) {
        if let Some(profile) = self.profile(cx) {
            let runs = self.runs;
            let icons = AppState::get(cx).icons.clone();
            let of = self.of.clone();
            icons.update(cx, |m, cx| m.know_mods(of, &list, &dir, cx));
            AppState::updates(cx).update(cx, |m, cx| m.read(&profile, runs, &list, cx));
            mod_change::go_on(&profile, runs, self.window, cx);
            let services = AppState::services(cx);
            let work = background::run(move || {
                let launcher = services.launcher_for(&profile);
                // The list does not depend on it.
                launcher.last_modpack_update(runs, &profile).ok().flatten()
            });
            cx.spawn(async move |this, cx| {
                let last = work.await.ok().flatten();
                this.update(cx, |this, cx| {
                    this.last_update = last;
                    cx.notify();
                })
                .ok();
            })
            .detach();
        }
        self.list = Some(list);
        self.dir = Some(dir);
        self.switching.clear();
        cx.notify();
    }

    /// The last update of the mods here can be undone, or was.
    pub fn set_undo(&mut self, undo: Option<UndoPlan>, cx: &mut Context<Self>) {
        let undo = undo.filter(|p| !mod_undo::has_failed(p));
        if self.undo != undo {
            self.undo = undo;
            cx.notify();
        }
    }

    pub fn set_locked(&mut self, locked: bool, cx: &mut Context<Self>) {
        if self.locked != locked {
            self.locked = locked;
            cx.notify();
        }
    }

    /// Whether there is anything to list.
    pub fn is_empty(&self) -> bool {
        let empty = |l: &InstalledMods| {
            let jars = l.rows.is_empty() && l.untracked.is_empty();
            jars && l.packs.is_empty() && l.projects.is_empty()
        };
        self.list.as_ref().is_none_or(empty)
    }

    fn busy(&self) -> bool {
        self.locked || !self.switching.is_empty()
    }

    fn profile(&self, cx: &App) -> Option<Profile> {
        AppState::get(cx)
            .profiles
            .read(cx)
            .get(&self.profile)
            .cloned()
    }

    /// Do `work` with the mods off the UI thread. `then` gets what it found.
    fn with_mods<R: Send + 'static>(
        &mut self,
        work: impl FnOnce(
            &ferrite_launcher::Launcher,
            &Profile,
            &ferrite_launcher::ModManager,
        ) -> Result<R, LauncherError>
        + Send
        + 'static,
        then: impl FnOnce(&mut Self, R, &mut Window, &mut Context<Self>) + 'static,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(profile) = self.profile(cx) else {
            return;
        };
        let (services, runs) = (AppState::services(cx), self.runs);
        let task = background::run(move || {
            let launcher = services.launcher_for(&profile);
            let mods = mods_of(&launcher, &profile, runs)?;
            work(&launcher, &profile, &mods)
        });
        self.problem = None;
        cx.notify();
        cx.spawn_in(window, async move |this, cx| {
            let result = task.await;
            this.update_in(cx, |this, window, cx| {
                let problem = match result {
                    Ok(Ok(found)) => return then(this, found, window, cx),
                    Ok(Err(e)) => Problem::from_error(&e),
                    Err(e) => Problem::new(e),
                };
                this.problem = Some(problem);
                this.switching.clear();
                // Some of it may have been done.
                cx.emit(ModListEvent::Changed);
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// Switch the mod in the jar `file`, after asking when it matters to
    /// others.
    fn switch_mod(&mut self, file: String, on: bool, window: &mut Window, cx: &mut Context<Self>) {
        self.switching.insert(file.clone(), on);
        let title = self.title_of(&file);
        let files = vec![file];
        self.with_mods(
            move |_, _, mods| {
                let plan = mods.plan_switch(&files, on)?;
                if plan.is_plain() {
                    modpacks::switch_mods(mods, &plan.files, on)?;
                }
                Ok(plan)
            },
            move |this, plan, window, cx| {
                for (id, title) in plan.missing.iter().take(3) {
                    let text = s::mod_missing_for(title, id);
                    window.push_notification(Notification::warning(text), cx);
                }
                if plan.is_plain() {
                    cx.emit(ModListEvent::Changed);
                    return;
                }
                this.switching.clear();
                cx.notify();
                let others = affected(&this.of, &plan.also);
                let n = plan.also.len();
                let question = match on {
                    true => s::NEEDS_OFF,
                    false => s::NEEDED_BY,
                };
                let (only, all) = (plan.files.clone(), plan.all_files());
                let me = cx.entity().downgrade();
                let choice = |files: Vec<String>| -> Act {
                    let me = me.clone();
                    Box::new(move |window, cx| {
                        me.update(cx, |this, cx| this.switch_files(files, on, window, cx))
                            .ok();
                    })
                };
                ask(
                    About::new(this.of.icon(&title), switch_title(&title, on)),
                    vec![Say::Mods(question, others)],
                    vec![
                        (s::ONLY_THIS_ONE.into(), Look::Plain, choice(only)),
                        (these(n, on), Look::Main, choice(all)),
                    ],
                    window,
                    cx,
                );
            },
            window,
            cx,
        );
    }

    /// Switch the jars `files`, whatever that means for others.
    fn switch_files(
        &mut self,
        files: Vec<String>,
        on: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.switching.extend(files.iter().map(|f| (f.clone(), on)));
        self.with_mods(
            move |_, _, mods| Ok(modpacks::switch_mods(mods, &files, on)?),
            |_, _, _, cx| cx.emit(ModListEvent::Changed),
            window,
            cx,
        );
    }

    /// Switch the modpack `key`, after asking when it matters to mods
    /// outside of it.
    fn switch_pack(&mut self, key: String, on: bool, window: &mut Window, cx: &mut Context<Self>) {
        self.switching.insert(key.clone(), on);
        let list = self.list.as_ref();
        let pack = list.and_then(|l| l.packs.iter().find(|p| p.key == key));
        let name = pack.map_or_else(|| key.clone(), |p| p.record.name.clone());
        self.with_mods(
            move |_, _, mods| {
                let plan = modpacks::plan_switch(mods, &key, on)?;
                let plain = plan.outside.is_empty();
                if plain {
                    modpacks::switch(mods, &plan, Outside::Leave)?;
                }
                Ok((plan, plain))
            },
            move |this, (plan, plain), window, cx| {
                if plain {
                    cx.emit(ModListEvent::Changed);
                    return;
                }
                this.switching.clear();
                cx.notify();
                let n = plan.outside.len();
                let outside = affected(&this.of, &plan.outside);
                let question = match on {
                    true => vec![Say::Mods(s::NEEDS_OFF, outside)],
                    false => vec![
                        Say::Mods(s::NEEDED_OUTSIDE, affected(&this.of, &plan.needed)),
                        Say::Mods(s::NEEDED_BY, outside),
                    ],
                };
                let (leave, both) = match on {
                    true => (s::ONLY_THE_PACK, Look::Main),
                    // What works without another thing to think about.
                    false => (s::KEEP_THOSE_ON, Look::Plain),
                };
                let me = cx.entity().downgrade();
                let choice = |outside: Outside| -> Act {
                    let (me, plan) = (me.clone(), plan.clone());
                    Box::new(move |window, cx| {
                        me.update(cx, |this, cx| this.do_switch(plan, outside, window, cx))
                            .ok();
                    })
                };
                let leave = (leave.into(), both.other(), choice(Outside::Leave));
                let both = (these(n, on), both, choice(Outside::Switch));
                let choices = if on {
                    vec![leave, both]
                } else {
                    vec![both, leave]
                };
                let title = About::new(this.of.icon(&name), switch_title(&name, on));
                ask(title, question, choices, window, cx);
            },
            window,
            cx,
        );
    }

    fn do_switch(
        &mut self,
        plan: PackSwitch,
        outside: Outside,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.switching.insert(plan.key.clone(), plan.on);
        self.with_mods(
            move |_, _, mods| Ok(modpacks::switch(mods, &plan, outside)?),
            |_, _, _, cx| cx.emit(ModListEvent::Changed),
            window,
            cx,
        );
    }

    /// Ask before the modpack `key` is removed, with what stays of it.
    fn remove_pack(&mut self, key: String, window: &mut Window, cx: &mut Context<Self>) {
        let list = self.list.as_ref();
        let Some(pack) = list.and_then(|l| l.packs.iter().find(|p| p.key == key)) else {
            return;
        };
        let name = pack.record.name.clone();
        self.with_mods(
            move |_, _, mods| Ok(modpacks::plan_remove(mods, &key)?),
            move |this, plan, window, cx| {
                let others = plan.packs.len() + plan.files.len();
                let question = s::remove_modpack_question(&name, plan.mods.len(), others);
                let mut text = vec![Say::Text(question)];
                if !plan.needed.is_empty() {
                    let needed = affected(&this.of, &plan.needed);
                    text.push(Say::Mods(s::STAYS_NEEDED, needed));
                }
                if !plan.other_packs.is_empty() {
                    let shared = plan.other_packs.iter();
                    let shared = shared.map(|m| this.of.icon(m.file.clone()).titled(&m.title));
                    text.push(Say::Mods(s::STAYS_OTHER_PACK, shared.collect()));
                }
                if !plan.changed.is_empty() {
                    let changed: Vec<String> = plan.changed.iter().map(|p| p.to_string()).collect();
                    text.push(Say::Text(s::stays_changed(&changed)));
                }
                if plan.settings_stay {
                    text.push(Say::Text(s::PACK_SETTINGS_STAY.into()));
                }
                let title = About::new(this.of.icon(&name), s::REMOVE_MODPACK);
                let me = cx.entity().downgrade();
                let act: Act = Box::new(move |window, cx| {
                    me.update(cx, |this, cx| this.do_remove(plan, name, window, cx))
                        .ok();
                });
                let choices = vec![(s::REMOVE.into(), Look::Danger, act)];
                ask(title, text, choices, window, cx);
            },
            window,
            cx,
        );
    }

    fn do_remove(
        &mut self,
        plan: RemovePlan,
        name: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let runs = self.runs;
        self.switching.insert(plan.key.clone(), false);
        self.with_mods(
            move |launcher, profile, mods| match runs {
                PackRuns::Client => launcher.remove_modpack(profile, mods, &plan),
                // The settings of the game are not the server's.
                PackRuns::Server => Ok(modpacks::remove(mods, &plan)?),
            },
            move |_, (), window, cx| {
                let text = s::modpack_removed(&name);
                window.push_notification(Notification::success(text), cx);
                cx.emit(ModListEvent::Changed);
            },
            window,
            cx,
        );
    }

    fn title_of(&self, file: &str) -> String {
        let rows = self.list.iter().flat_map(|l| &l.rows);
        let mut rows = rows.map(|r| &r.installed);
        let project = self.list.as_ref().and_then(|l| l.project_of(file));
        rows.find(|m| m.file_name == file)
            .map(|m| m.title.clone())
            .or_else(|| project.map(|p| p.project.title()))
            .unwrap_or_else(|| file.to_owned())
    }

    fn render_line(&self, line: Line, columns: &Columns, cx: &mut Context<Self>) -> AnyElement {
        let Some(list) = &self.list else {
            return div().into_any_element();
        };
        match line {
            Line::Pack(i) => self.render_pack(&list.packs[i], columns, cx),
            Line::Mod { at, inside } => self.render_mod(&list.rows[at], inside, columns, cx),
            Line::Project(at) => self.render_project(&list.projects[at], columns, cx),
            Line::Jar { at, inside } => {
                let jar = &list.untracked[at];
                let file = self.dir.as_ref().map(|d| d.join(jar.disk_name()));
                let icon = IconRequest::new(None, file);
                let icon = project_icon(icon.as_ref(), &jar.file, columns.icon(inside), cx);
                let about = RowText {
                    file: &jar.file,
                    title: &jar.file,
                    off: jar.off,
                    badges: Vec::new(),
                    version: String::new(),
                    newer: None,
                    source: s::HAND_ADDED_SOURCE,
                    required_by: &[],
                    project: None,
                };
                self.row(about, icon, inside, None, columns, cx)
            }
        }
    }

    fn render_mod(
        &self,
        row: &InstalledRow,
        inside: bool,
        columns: &Columns,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let m = &row.installed;
        let file = (!row.file_missing)
            .then(|| self.dir.as_ref().map(|d| d.join(m.disk_name())))
            .flatten();
        let icon = IconRequest::new(m.icon_url.as_deref(), file);
        let icon = project_icon(icon.as_ref(), &m.title, columns.icon(inside), cx);
        let theme = cx.theme();
        let mut badges = Vec::new();
        if m.unfit {
            badges.push((s::UNFIT.to_owned(), theme.warning));
        }
        if row.other_target {
            badges.push((s::picked_for(&m.target.to_string()), theme.warning));
        }
        if row.file_missing {
            badges.push((s::FILE_MISSING.to_owned(), theme.danger));
        }
        let updates = AppState::updates(cx);
        let entry = updates.read(cx).get(&self.profile, self.runs);
        let update = entry.and_then(|e| e.found.of_file(&m.file_name));
        let target = self.list.as_ref().map(|l| &l.target);
        let about = RowText {
            file: &m.file_name,
            title: &m.title,
            off: m.off,
            badges,
            version: m.version_number.clone(),
            newer: update.map(|u| Newer {
                version: u.latest.version_number.clone(),
                fits: target.is_none_or(|t| u.latest.supports(t)),
                downloadable: is_downloadable(u),
            }),
            source: m.source.name(),
            required_by: &row.required_by,
            project: None,
        };
        self.row(about, icon, inside, Some(row), columns, cx)
    }

    fn render_project(
        &self,
        row: &ProjectRow,
        columns: &Columns,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let p = &row.project;
        let title = p.title();
        let file = row.file().map(|f| switch::disk_name(f, row.is_off()));
        let file = self.dir.as_ref().zip(file).map(|(d, f)| d.join(f));
        let icon = IconRequest::new(None, file);
        let icon = project_icon(icon.as_ref(), &title, columns.icon(false), cx);
        let theme = cx.theme();
        let mut badges = Vec::new();
        match (&p.built, row.has_failed(), &row.change) {
            (_, true, _) => badges.push((s::BUILD_FAILED.to_owned(), theme.danger)),
            (None, ..) => badges.push((s::NOT_BUILT.to_owned(), theme.warning)),
            (_, _, ProjectChange::Changed) => {
                badges.push((s::PROJECT_CHANGED.to_owned(), theme.link))
            }
            (_, _, ProjectChange::Unknown(_)) => {
                badges.push((s::CHANGES_UNKNOWN.to_owned(), theme.warning))
            }
            _ => {}
        }
        if p.built.is_some() && row.file().is_none() {
            badges.push((s::FILE_MISSING.to_owned(), theme.danger));
        }
        let about = RowText {
            file: row.file().unwrap_or(&p.id),
            title: &title,
            off: row.is_off(),
            badges,
            version: p.version().unwrap_or_default().to_owned(),
            newer: None,
            source: s::PROJECT_SOURCE,
            required_by: &[],
            project: Some(row),
        };
        self.row(about, icon, false, None, columns, cx)
    }

    /// The row of a mod. One without `installed` or a project cannot be
    /// removed.
    fn row(
        &self,
        about: RowText<'_>,
        icon: AnyElement,
        inside: bool,
        installed: Option<&InstalledRow>,
        columns: &Columns,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let theme = cx.theme().clone();
        let busy = self.busy();
        let id = |what: &str| SharedString::from(format!("{what}-{}", about.file));
        let on = self
            .switching
            .get(about.file)
            .copied()
            .unwrap_or(!about.off);
        let project = about.project;
        let missing = installed.is_some_and(|r| r.file_missing)
            || project.is_some_and(|p| p.file().is_none());
        let file = about.file.to_owned();
        let tip = if on {
            s::SWITCH_MOD_OFF
        } else {
            s::SWITCH_MOD_ON
        };
        let switch = Switch::new(id("switch-mod"))
            .small()
            .checked(on && !missing)
            .tooltip(tip)
            .disabled(busy || missing)
            .on_click(cx.listener(move |this, on: &bool, window, cx| {
                this.switch_mod(file.clone(), *on, window, cx)
            }));
        let remove = installed.map(|row| {
            let row = row.clone();
            Button::new(id("remove-mod"))
                .xsmall()
                .ghost()
                .icon(Icon::new(IconName::Trash))
                .tooltip(s::REMOVE_MOD)
                .disabled(busy)
                .on_click(cx.listener(move |_, _, _, cx| {
                    cx.emit(ModListEvent::Remove(Box::new(row.clone())))
                }))
        });
        let act_on = |act: ProjectAct, id: &str| {
            let id = id.to_owned();
            cx.listener(move |_, _: &ClickEvent, _, cx| {
                cx.emit(ModListEvent::Project(act, id.clone()))
            })
        };
        let remove = remove.or_else(|| {
            let of = &project?.project;
            let button = Button::new(id("remove-project"))
                .xsmall()
                .ghost()
                .icon(Icon::new(IconName::Trash))
                .tooltip(s::REMOVE_MOD_PROJECT)
                .disabled(busy)
                .on_click(act_on(ProjectAct::Remove, &of.id));
            Some(button)
        });
        let build = project.map(|p| {
            let key = p.project.id.clone();
            let button = Button::new(id("build-project"))
                .xsmall()
                .ghost()
                .icon(Icon::new(IconName::Hammer))
                .tooltip(s::BUILD_NOW)
                .disabled(busy)
                .on_click(act_on(ProjectAct::Build, &key));
            h_flex()
                .gap_1()
                .px_1()
                .child(div().min_w_0().truncate().child(about.version.clone()))
                .child(
                    div()
                        .debug_selector(move || format!("build-{key}"))
                        .child(button),
                )
                .into_any_element()
        });
        // Mods that the launcher did not install have no version.
        let version = installed.map(|row| {
            let updates = AppState::updates(cx);
            let entry = updates.read(cx).get(&self.profile, self.runs);
            // It waits for others that are being made.
            let ready = !busy || entry.is_some_and(Entry::has_to_wait);
            let item = Item::of(&row.installed);
            let subject = Subject::installed(&row.installed);
            let choose = cx.listener(move |this, _: &ClickEvent, window, cx| {
                if let Some(p) = this.profile(cx) {
                    let subject = subject.clone();
                    mod_change::open_versions(&p, this.runs, subject, Then::Change, window, cx);
                }
            });
            let to_update = item.clone();
            let update = cx.listener(move |this, _: &ClickEvent, window, cx| {
                if let Some(p) = this.profile(cx) {
                    mod_change::update(&p, this.runs, to_update.clone(), window, cx);
                }
            });
            VersionCell::new(about.file, about.version, about.newer)
                .choose(Rc::new(choose))
                .update(ready.then(|| Rc::new(update) as _))
                .follow(&item, entry, cx)
                .render(cx)
        });
        let version = version.or(build);
        let version = version.unwrap_or_else(|| div().into_any_element());
        let required_by = needed_by(about.required_by, &self.of, about.file);
        // What a server has of its own is not for the game of another
        // profile.
        let path = self
            .dir
            .as_ref()
            .filter(|_| !missing)
            .map(|dir| dir.join(switch::disk_name(about.file, about.off)));
        let url = installed.and_then(|r| r.installed.icon_url.as_deref());
        let picture = IconRequest::new(url, path.clone());
        let copy = path.clone().filter(|_| self.runs == PackRuns::Client);
        let copy = copy.map(CopyOf::File);
        let entries = RowEntries {
            file: about.file.to_owned(),
            on,
            installed: installed.map(|r| Box::new(r.clone())),
            project: project.map(|p| Box::new(p.clone())),
            path,
            copy: copy.clone(),
        };
        let list = cx.entity().downgrade();
        let carried = Carried::new(about.title.to_owned())
            .picture(Picture::Icon(picture))
            .copy(&self.profile, copy);
        let name = h_flex()
            .gap_1p5()
            .child(
                div()
                    .min_w_0()
                    .truncate()
                    .text_sm()
                    .font_medium()
                    .child(about.title.to_owned()),
            )
            .children(
                about
                    .badges
                    .into_iter()
                    .map(|(text, color)| badge(text, color)),
            );
        let row = line_frame(&theme)
            .id(id("mod"))
            .debug_selector(|| format!("mod-{}", about.file))
            .when(inside, |d| d.pl(px(36.)))
            .child(switch)
            .child(
                h_flex()
                    .flex_1()
                    .min_w_0()
                    .gap_3()
                    .when(!on, |d| d.opacity(0.55))
                    .child(icon)
                    .child(div().flex_1().min_w_0().child(name))
                    .children(columns.cells(version, about.source, required_by, &theme)),
            )
            .child(div().w(px(22.)).children(remove));
        carry::draggable(row, carried)
            .context_menu(move |menu, window, cx| entries.menu(&list, menu, window, cx))
            .into_any_element()
    }

    fn render_pack(&self, pack: &Modpack, columns: &Columns, cx: &mut Context<Self>) -> AnyElement {
        let record = &pack.record;
        let icon = IconRequest::from_url(record.icon_url.as_deref());
        let icon = project_icon(icon.as_ref(), &record.name, columns.icon(false), cx);
        let theme = cx.theme().clone();
        let busy = self.busy();
        let key = &pack.key;
        let id = |what: &str| SharedString::from(format!("{what}-{key}"));
        let state = pack.state();
        let switching = self.switching.get(key).copied();
        let on = switching.unwrap_or(state != PackState::Off);
        let off = pack.members.iter().filter(|m: &&Member| m.off).count();
        let is_open = self.open.contains(key);
        let updates = AppState::updates(cx);
        let entry = updates.read(cx).get(&self.profile, self.runs);
        let newer = entry.and_then(|e| e.found.of_pack(key)).map(|u| Newer {
            version: u.latest.version_number.clone(),
            fits: u.fits,
            downloadable: u.latest.file.url.is_some(),
        });
        let count = s::filtered_count(pack.members.len(), pack.members.len(), "mod", "mods");
        // Switched off, all are.
        let off = if state == PackState::Partly { off } else { 0 };
        let count = s::mods_and_off(count, off);
        let source = match (record.format, &record.project_id) {
            (_, None) => s::PACK_FROM_FILE,
            (PackFormat::Modrinth, _) => PackFormat::Modrinth.name(),
            (PackFormat::CurseForge, _) => PackFormat::CurseForge.name(),
        };
        let (to_switch, to_open, to_remove) = (key.clone(), key.clone(), key.clone());
        let chevron = match is_open {
            true => IconName::ChevronDown,
            false => IconName::ChevronRight,
        };
        let title = div()
            .min_w_0()
            .truncate()
            .text_sm()
            .font_semibold()
            .child(record.name.clone());
        let small = div().text_xs().text_color(theme.muted_foreground);
        let name = h_flex()
            .gap_1p5()
            .child(Icon::new(chevron).small().flex_none())
            .child(v_flex().min_w_0().child(title).child(small.child(count)))
            .when(!on, |d| d.child(badge(s::MOD_OFF, theme.muted_foreground)));
        let ready = !busy && entry.is_none_or(|e| e.preparing.is_none());
        let to_update = key.clone();
        let update = cx.listener(move |this, _: &ClickEvent, window, cx| {
            if let Some(p) = this.profile(cx) {
                pack_update::open(&p, this.runs, &to_update, window, cx);
            }
        });
        let version = VersionCell::new(key, record.version.clone().unwrap_or_default(), newer)
            .update(ready.then(|| Rc::new(update) as _))
            .follow(&Item::Pack(key.clone()), entry, cx)
            .render(cx);
        let tip = if is_open {
            s::HIDE_PACK_MODS
        } else {
            s::SHOW_PACK_MODS
        };
        let (for_menu, list) = (key.clone(), cx.entity().downgrade());
        line_frame(&theme)
            .id(id("pack"))
            .debug_selector(|| format!("pack-{key}"))
            .bg(theme.secondary.opacity(0.5))
            .child(
                Switch::new(id("switch-pack"))
                    .small()
                    .checked(on)
                    .tooltip(if on {
                        s::SWITCH_MOD_OFF
                    } else {
                        s::SWITCH_MOD_ON
                    })
                    .disabled(busy || pack.members.is_empty())
                    .on_click(cx.listener(move |this, on: &bool, window, cx| {
                        this.switch_pack(to_switch.clone(), *on, window, cx)
                    })),
            )
            .child(
                h_flex()
                    .id(id("open-pack"))
                    .flex_1()
                    .min_w_0()
                    .h_full()
                    .gap_3()
                    .cursor_pointer()
                    .tooltip(move |window, cx| {
                        gpui_component::tooltip::Tooltip::new(tip).build(window, cx)
                    })
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.toggle_pack(&to_open, cx);
                    }))
                    .when(!on, |d| d.opacity(0.55))
                    .child(icon)
                    .child(div().flex_1().min_w_0().child(name))
                    .children(columns.cells(version, source, None, &theme)),
            )
            .child(
                div().w(px(22.)).child(
                    Button::new(id("remove-pack"))
                        .xsmall()
                        .ghost()
                        .icon(Icon::new(IconName::Trash))
                        .tooltip(s::REMOVE_MODPACK)
                        .disabled(busy)
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.remove_pack(to_remove.clone(), window, cx)
                        })),
                ),
            )
            .context_menu(move |menu, _, cx| pack_menu(&for_menu, &list, menu, cx))
            .into_any_element()
    }

    fn toggle_pack(&mut self, key: &str, cx: &mut Context<Self>) {
        if !self.open.remove(key) {
            self.open.insert(key.to_owned());
        }
        cx.notify();
    }
}

/// What the menu of a mod is about.
struct RowEntries {
    file: String,
    on: bool,
    /// Its record, unless it was added by hand.
    installed: Option<Box<InstalledRow>>,
    /// The project that it is built from.
    project: Option<Box<ProjectRow>>,
    /// Its jar, if it is there.
    path: Option<PathBuf>,
    copy: Option<CopyOf>,
}

impl RowEntries {
    fn menu(
        &self,
        list: &WeakEntity<ModList>,
        menu: PopupMenu,
        window: &mut Window,
        cx: &mut Context<PopupMenu>,
    ) -> PopupMenu {
        let Some(view) = list.upgrade() else {
            return menu;
        };
        let (busy, runs, id) = {
            let view = view.read(cx);
            (view.busy(), view.runs, view.profile.clone())
        };
        // Does `act` with the list, unless it is gone.
        let entry = |icon, label: SharedString, act: RowAct| {
            let list = list.clone();
            menu::entry(icon, label, move |window, cx| {
                list.update(cx, |this, cx| act(this, window, cx)).ok();
            })
        };
        let (file, on) = (self.file.clone(), !self.on);
        let (icon, label) = menu::switch_look(on);
        let switch: RowAct =
            Box::new(move |this, window, cx| this.switch_mod(file.clone(), on, window, cx));
        let mut menu =
            menu.item(entry(icon, label.into(), switch).disabled(busy || self.path.is_none()));
        if let Some(row) = &self.installed {
            let m = &row.installed;
            let updates = AppState::updates(cx).read(cx).get(&id, runs);
            let ready = !busy || updates.is_some_and(Entry::has_to_wait);
            let newer = updates.and_then(|e| e.found.of_file(&m.file_name));
            if let Some(newer) = newer.filter(|u| is_downloadable(u)) {
                let (item, label) = (Item::of(m), s::update_to(&newer.latest.version_number));
                let update: RowAct = Box::new(move |this, window, cx| {
                    if let Some(p) = this.profile(cx) {
                        mod_change::update(&p, this.runs, item.clone(), window, cx);
                    }
                });
                let update = entry(IconName::ArrowUp, label.into(), update);
                menu = menu.item(update.disabled(!ready));
            }
            let subject = Subject::installed(m);
            let choose: RowAct = Box::new(move |this, window, cx| {
                if let Some(p) = this.profile(cx) {
                    let subject = subject.clone();
                    mod_change::open_versions(&p, this.runs, subject, Then::Change, window, cx);
                }
            });
            menu = menu
                .item(entry(IconName::Tags, s::CHANGE_VERSION_MENU.into(), choose))
                .separator()
                .item(menu::open_page(
                    m.source,
                    PageOf::Mod,
                    &m.project_id,
                    m.slug.as_deref(),
                ));
        }
        let act_on = |act: ProjectAct, id: &str| {
            let (list, id) = (list.clone(), id.to_owned());
            move |_: &mut Window, cx: &mut App| {
                let event = ModListEvent::Project(act, id.clone());
                list.update(cx, |_, cx| cx.emit(event)).ok();
            }
        };
        if let Some(row) = &self.project {
            let p = &row.project;
            let build = act_on(ProjectAct::Build, &p.id);
            let edit = act_on(ProjectAct::Edit, &p.id);
            let folder = p.settings.folder.clone();
            let log = AppState::services(cx)
                .launcher()
                .mod_projects(&id)
                .log(&p.id);
            let has_log = log.is_file();
            let show_log = menu::entry(IconName::ScrollText, s::SHOW_BUILD_LOG, move |_, cx| {
                cx.open_with_system(&log)
            });
            menu = menu
                .item(menu::entry(IconName::Hammer, s::BUILD_NOW, build).disabled(busy))
                .item(menu::entry(IconName::Pencil, s::EDIT_MENU, edit).disabled(busy))
                .separator()
                .item(menu::entry(
                    IconName::FolderCode,
                    s::OPEN_PROJECT_FOLDER,
                    move |_, cx| cx.open_with_system(&folder),
                ))
                .item(show_log.disabled(!has_log));
        }
        if let Some(path) = &self.path {
            menu = menu.item(menu::show_file(path.clone()));
        }
        menu = carry::copy_to_menu(menu, &id, self.copy.clone(), window, cx);
        if let Some(row) = &self.project {
            let remove = menu::remove(act_on(ProjectAct::Remove, &row.project.id));
            return menu.separator().item(remove.disabled(busy));
        }
        let Some(row) = self.installed.clone() else {
            return menu;
        };
        let list = list.clone();
        let remove = menu::remove(move |_, cx| {
            let event = ModListEvent::Remove(row.clone());
            list.update(cx, |_, cx| cx.emit(event)).ok();
        });
        menu.separator().item(remove.disabled(busy))
    }
}

type RowAct = Box<dyn Fn(&mut ModList, &mut Window, &mut Context<ModList>)>;

/// The menu of the modpack `key`.
fn pack_menu(key: &str, list: &WeakEntity<ModList>, menu: PopupMenu, cx: &App) -> PopupMenu {
    let Some(view) = list.upgrade() else {
        return menu;
    };
    let view = view.read(cx);
    let packs = view.list.iter().flat_map(|l| &l.packs);
    let Some(pack) = packs.into_iter().find(|p| p.key == key) else {
        return menu;
    };
    let (busy, record) = (view.busy(), &pack.record);
    let entry = |icon,
                 label: SharedString,
                 act: fn(&mut ModList, &str, &mut Window, &mut Context<ModList>)| {
        let (list, key) = (list.clone(), key.to_owned());
        menu::entry(icon, label, move |window, cx| {
            list.update(cx, |this, cx| act(this, &key, window, cx)).ok();
        })
    };
    let (icon, label) = match view.open.contains(key) {
        true => (IconName::ChevronDown, s::HIDE_PACK_MODS),
        false => (IconName::ChevronRight, s::SHOW_PACK_MODS),
    };
    let on = pack.state() == PackState::Off;
    let (switch_icon, switch_label) = menu::switch_look(on);
    let switch = entry(
        switch_icon,
        switch_label.into(),
        match on {
            true => |this, key, window, cx| this.switch_pack(key.to_owned(), true, window, cx),
            false => |this, key, window, cx| this.switch_pack(key.to_owned(), false, window, cx),
        },
    );
    let mut menu = menu
        .item(entry(icon, label.into(), |this, key, _, cx| {
            this.toggle_pack(key, cx)
        }))
        .item(switch.disabled(busy || pack.members.is_empty()));
    let updates = AppState::updates(cx).read(cx).get(&view.profile, view.runs);
    let newer = updates.and_then(|e| e.found.of_pack(key));
    if let Some(newer) = newer.filter(|u| u.latest.file.url.is_some()) {
        let ready = !busy && updates.is_none_or(|e| e.preparing.is_none());
        let label = s::update_to(&newer.latest.version_number);
        let update = entry(IconName::ArrowUp, label.into(), |this, key, window, cx| {
            if let Some(p) = this.profile(cx) {
                pack_update::open(&p, this.runs, key, window, cx);
            }
        });
        menu = menu.item(update.disabled(!ready));
    }
    if let Some(id) = &record.project_id {
        let source = match record.format {
            PackFormat::Modrinth => ModSource::Modrinth,
            PackFormat::CurseForge => ModSource::CurseForge,
        };
        menu = menu
            .separator()
            .item(menu::open_page(source, PageOf::Modpack, id, None));
    }
    let remove = entry(
        IconName::Trash,
        s::REMOVE_MENU.into(),
        |this, key, window, cx| this.remove_pack(key.to_owned(), window, cx),
    );
    menu.separator().item(remove.danger().disabled(busy))
}

/// The mods called `titles`, which need the one in the row of `file`: the
/// name of the only one, or the pictures of several.
fn needed_by(titles: &[String], of: &ModsOf, file: &str) -> Option<AnyElement> {
    const MOST: usize = 5;
    let small = px(16.);
    let icon = |title: &String| of.icon(title).size(small);
    if let [one] = titles {
        return Some(icon(one).with_title().into_any_element());
    }
    let more = titles.len().saturating_sub(MOST);
    let all = SharedString::from(titles.join(", "));
    let icons = h_flex()
        .id(SharedString::from(format!("needed-by-{file}")))
        .gap_1()
        .children(titles.iter().take(MOST).map(icon))
        .when(more > 0, |d| d.child(format!("+{more}")))
        .tooltip(move |window, cx| {
            gpui_component::tooltip::Tooltip::new(all.clone()).build(window, cx)
        });
    (!titles.is_empty()).then(|| icons.into_any_element())
}

/// What the row of a mod says.
struct RowText<'a> {
    file: &'a str,
    title: &'a str,
    off: bool,
    badges: Vec<(String, Hsla)>,
    version: String,
    newer: Option<Newer>,
    source: &'static str,
    required_by: &'a [String],
    /// The project that it is built from.
    project: Option<&'a ProjectRow>,
}

/// The columns after the name, by the width of the window.
struct Columns {
    window: gpui::Pixels,
}

impl Columns {
    fn icon(&self, inside: bool) -> gpui::Pixels {
        if inside { px(26.) } else { px(32.) }
    }

    /// The cells for the version, the source and what requires the mod.
    fn cells(
        &self,
        version: AnyElement,
        source: &'static str,
        required_by: Option<AnyElement>,
        theme: &gpui_component::Theme,
    ) -> Vec<gpui::Div> {
        let cell = |width: f32| {
            div()
                .w(px(width))
                .flex_none()
                .truncate()
                .text_xs()
                .text_color(theme.muted_foreground)
        };
        let (first, widths) = self.widths();
        let version = cell(first).child(version);
        let source = widths[0].map(|w| cell(w).child(source));
        let required_by = widths[1].map(|w| cell(w).children(required_by));
        let others = source.into_iter().chain(required_by);
        [version].into_iter().chain(others).collect()
    }

    /// Of the version, and of the source and what requires the mod.
    fn widths(&self) -> (f32, [Option<f32>; 2]) {
        match self.window {
            w if w >= px(WIDE) => (190., [Some(80.), Some(140.)]),
            w if w >= px(MIDDLE) => (170., [Some(80.), None]),
            _ => (160., [None, None]),
        }
    }
}

fn line_frame(theme: &gpui_component::Theme) -> gpui::Div {
    h_flex()
        .w_full()
        .h(px(ROW_HEIGHT))
        .gap_3()
        .px_2()
        .border_b_1()
        .border_color(theme.border)
}

impl Render for ModList {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme().clone();
        let Some(list) = &self.list else {
            return div().into_any_element();
        };
        let words = self.filter.words(cx);
        let shown = lines(list, &self.open, &words);
        let not_there = list.projects.iter().filter(|p| p.file().is_none());
        let all = list.rows.len() + list.untracked.len() + not_there.count();
        let off = list.rows.iter().filter(|r| r.installed.off).count()
            + list.untracked.iter().filter(|u| u.off).count();
        let found = match words.is_empty() {
            true => all,
            false => shown.iter().filter(|l| !matches!(l, Line::Pack(_))).count(),
        };
        let count = s::filtered_count(found, all, "mod", "mods");
        let count = match words.is_empty() {
            true => s::mods_and_off(count, off),
            false => count,
        };
        let columns = Columns {
            window: window.viewport_size().width,
        };
        let header = h_flex()
            .gap_3()
            .px_2()
            .pb_1()
            .text_xs()
            .text_color(theme.muted_foreground)
            .border_b_1()
            .border_color(theme.border)
            .child(div().w(px(28.)).child(s::COL_ON))
            .child(
                h_flex()
                    .flex_1()
                    .min_w_0()
                    .gap_3()
                    .child(div().w(px(32.)))
                    .child(div().flex_1().child(s::COL_NAME))
                    .children(columns.cells(
                        div().px_1().child(s::COL_VERSION).into_any_element(),
                        s::COL_SOURCE,
                        Some(s::COL_REQUIRED_BY.into_any_element()),
                        &theme,
                    )),
            )
            .child(div().w(px(22.)));
        let by_hand = shown
            .iter()
            .any(|l| matches!(l, Line::Jar { inside: false, .. }));
        let n = shown.len();
        let build = cx.processor(move |this, range: Range<usize>, _, cx| {
            let lines = shown[range].iter();
            lines
                .map(|l| this.render_line(*l, &columns, cx))
                .collect::<Vec<_>>()
        });
        // The Mods tab shows it above what was found.
        let entry = AppState::updates(cx).read(cx);
        let entry = entry.get(&self.profile, self.runs);
        let failed = entry.and_then(|e| e.problem.clone());
        let failed = failed.filter(|_| self.runs == PackRuns::Server);
        let failed =
            failed.map(|p| problem_panel("updates-server", &p, None, cx).into_any_element());
        let (last, busy) = (self.last_update.as_ref(), self.locked);
        let mut last_update = None;
        let mut undo = Vec::new();
        if let Some(profile) = self.profile(cx) {
            let plan = self.undo.as_ref();
            undo.extend(plan.map(|p| mod_undo::undo_button(p, &profile, busy)));
            match last {
                Some(last) if pack_update::has_failed(last) => {
                    let line = pack_update::last_update(last, &profile, self.runs, busy, cx);
                    last_update = Some(line.into_any_element());
                }
                Some(last) => undo.push(pack_update::undo_beside(last, &profile, self.runs, busy)),
                None => {}
            }
        }
        v_flex()
            .gap_2()
            .when_some(self.problem.clone(), |d, p| {
                d.child(problem_panel("mods-switch", &p, None, cx))
            })
            .children(failed)
            .children(last_update)
            .child(
                h_flex()
                    .gap_1()
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .child(self.filter.render(count, cx)),
                    )
                    .children(undo),
            )
            .child(v_flex().child(header).map(|d| match n {
                0 => d.child(nothing_matches(cx)),
                _ => d.child(rows(n, px(ROW_HEIGHT), build)),
            }))
            .when(by_hand, |d| d.child(help(s::UNTRACKED_HELP, cx)))
            .into_any_element()
    }
}

pub(super) type Act = Box<dyn FnOnce(&mut Window, &mut App)>;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Look {
    Plain,
    Main,
    Danger,
}

impl Look {
    fn other(self) -> Self {
        match self {
            Look::Main => Look::Plain,
            _ => Look::Main,
        }
    }
}

pub(super) fn switch_title(name: &str, on: bool) -> String {
    match on {
        true => format!("{} {name}", s::SWITCH_MOD_ON),
        false => format!("{} {name}", s::SWITCH_MOD_OFF),
    }
}

pub(super) fn these(n: usize, on: bool) -> SharedString {
    match on {
        true => s::switch_these_on(n).into(),
        false => s::switch_these_off(n).into(),
    }
}

/// The mods that a switch matters to, for a dialog.
pub(super) fn affected(of: &ModsOf, mods: &[switch::Affected]) -> Vec<ModIcon> {
    let icon = |a: &switch::Affected| of.icon(a.file.clone()).titled(a.title.clone());
    mods.iter().map(icon).collect()
}

/// The title of a dialog, and the picture of the mod it is about.
pub(super) struct About {
    icon: Option<ModIcon>,
    title: SharedString,
}

impl About {
    pub fn new(icon: ModIcon, title: impl Into<SharedString>) -> Self {
        let title = title.into();
        let icon = Some(icon);
        Self { icon, title }
    }

    pub fn text(title: impl Into<SharedString>) -> Self {
        let title = title.into();
        Self { icon: None, title }
    }
}

/// What a dialog says.
pub(super) enum Say {
    Text(String),
    /// These mods, after a few words.
    Mods(&'static str, Vec<ModIcon>),
}

/// A dialog that says `text` and has a button for each of `choices`, besides
/// the one to leave everything as it is.
pub(super) fn ask(
    about: About,
    text: Vec<Say>,
    choices: Vec<(SharedString, Look, Act)>,
    window: &mut Window,
    cx: &mut App,
) {
    let view = cx.new(|_| Question {
        text,
        choices: choices.into_iter().map(Some).collect(),
    });
    window.open_dialog(cx, move |d, _, _| {
        let d = crate::widgets::enter_for_focused(d);
        let title = about.title.clone();
        match about.icon.clone() {
            Some(icon) => d.title(dialog_title(icon, title)),
            None => d.title(title),
        }
        .w(px(520.))
        .child(view.clone())
    });
}

struct Question {
    text: Vec<Say>,
    choices: Vec<Option<(SharedString, Look, Act)>>,
}

impl Render for Question {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let buttons: Vec<_> = self
            .choices
            .iter()
            .enumerate()
            .filter_map(|(i, choice)| {
                let (label, look, _) = choice.as_ref()?;
                let button = Button::new(("choice", i)).label(label.clone());
                let button = match look {
                    Look::Plain => button.outline(),
                    Look::Main => button.primary(),
                    Look::Danger => button.danger(),
                };
                Some(button.on_click(cx.listener(move |this, _, window, cx| {
                    window.close_dialog(cx);
                    if let Some((_, _, act)) = this.choices[i].take() {
                        act(window, cx);
                    }
                })))
            })
            .collect();
        let muted = cx.theme().muted_foreground;
        v_flex()
            .gap_3()
            .children(self.text.iter().enumerate().map(|(i, say)| {
                let d = v_flex().gap_1p5().text_sm();
                match say {
                    Say::Text(line) => d.when(i > 0, |d| d.text_color(muted)).child(line.clone()),
                    Say::Mods(words, mods) => d
                        .child(div().text_color(muted).child(*words))
                        .child(ModNames::new(mods.clone())),
                }
            }))
            .child(
                h_flex()
                    .justify_end()
                    .flex_wrap()
                    .gap_2()
                    .child(
                        Button::new("choice-cancel")
                            .ghost()
                            .label(s::CANCEL)
                            .on_click(|_, window, cx| window.close_dialog(cx)),
                    )
                    .children(buttons),
            )
    }
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::io::Write as _;
    use std::sync::Arc;

    use ferrite_app::flows::mods::UntrackedJar;
    use ferrite_launcher::{LoaderSetting, ModLoader, PackRecord, ProfileTab, Target};
    use ferrite_net::Client;
    use ferrite_net::memory::MemoryTransport;
    use gpui::TestAppContext;

    use super::*;
    use crate::state::testing::{
        MODRINTH, drag_onto, in_menu_of, wait_for, wait_to_see, window_with_net,
    };
    use crate::views::shell::{Route, Shell};

    fn row(file: &str) -> InstalledRow {
        let installed = serde_json::from_value(serde_json::json!({
            "source": "modrinth", "project_id": file, "title": format!("{file} mod"),
            "version_id": "v", "version_number": "1", "channel": "release",
            "file_name": format!("{file}.jar"), "explicit": true,
            "target": {"game_version": "1.21.1", "loader": "fabric"},
        }));
        InstalledRow {
            installed: installed.unwrap(),
            required_by: Vec::new(),
            other_target: false,
            file_missing: false,
        }
    }

    fn pack(name: &str, files: &[&str]) -> Modpack {
        let record: PackRecord = serde_json::from_value(serde_json::json!({
            "format": "modrinth", "name": name, "minecraft": "1.21.1"}))
        .unwrap();
        let member = |f: &&str| Member {
            file: format!("{f}.jar"),
            key: format!("file:{f}.jar"),
            title: (*f).to_owned(),
            off: false,
            missing: false,
        };
        Modpack {
            key: record.key(),
            origin: false,
            members: files.iter().map(member).collect(),
            record,
        }
    }

    #[test]
    fn a_modpack_is_one_row_until_it_is_opened() {
        let list = InstalledMods {
            target: Target::new("1.21.1", ModLoader::Fabric),
            rows: ["apple", "pear", "sodium"].map(row).into(),
            untracked: ["own.jar", "plum.jar"]
                .map(|f| UntrackedJar {
                    file: f.to_owned(),
                    off: false,
                })
                .into(),
            packs: vec![pack("Fruit", &["apple", "pear", "plum"])],
            projects: Vec::new(),
        };
        let shown = |open: &[&str], words: &[&str]| {
            let open = open.iter().map(|o| (*o).to_owned()).collect();
            let words: Vec<String> = words.iter().map(|w| (*w).to_owned()).collect();
            lines(&list, &open, &words)
        };
        let (pack, sodium) = (
            Line::Pack(0),
            Line::Mod {
                at: 2,
                inside: false,
            },
        );
        let own = Line::Jar {
            at: 0,
            inside: false,
        };
        let apple = Line::Mod {
            at: 0,
            inside: true,
        };
        let pear = Line::Mod {
            at: 1,
            inside: true,
        };
        let plum = Line::Jar {
            at: 1,
            inside: true,
        };
        assert_eq!(shown(&[], &[]), [pack, sodium, own]);
        let open = ["file:fruit"];
        assert_eq!(shown(&open, &[]), [pack, apple, pear, plum, sodium, own]);

        // A mod is found in a pack that is closed, and only that one shows.
        assert_eq!(shown(&[], &["pear"]), [pack, pear]);
        assert_eq!(shown(&open, &["pear"]), [pack, pear]);
        assert_eq!(shown(&[], &["plum"]), [pack, plum]);
        assert_eq!(shown(&[], &["sodium"]), [sodium]);
        assert_eq!(shown(&[], &["fruit"]), [pack]);
        assert_eq!(shown(&open, &["fruit"]).len(), 4);
        assert!(shown(&open, &["nothing"]).is_empty());
    }

    /// Two profiles with Fabric, and the Mods tab of P, which has a jar.
    #[gpui::test]
    fn a_mod_by_mouse(cx: &mut TestAppContext) {
        let net = MemoryTransport::new();
        net.route(&format!("{MODRINTH}/version_files"), 200, "{}");
        let client = Client::new(Arc::new(net));
        let (_dir, shell, mut cx) = window_with_net(&["P", "Q"], client, cx, |window, cx| {
            let store = AppState::services(cx).profiles();
            for id in ["p", "q"] {
                let mut p = store.get(id).unwrap();
                p.loader = Some(LoaderSetting {
                    kind: ModLoader::Fabric,
                    version: None,
                });
                store.save(&p).unwrap();
                let mods = store.game_dir_of(&p).unwrap().join("mods");
                fs::create_dir_all(mods).unwrap();
                let profiles = AppState::get(cx).profiles.clone();
                profiles.update(cx, |m, cx| m.put(p, cx));
            }
            let p = store.get("p").unwrap();
            let jar = store.game_dir_of(&p).unwrap().join("mods/own.jar");
            let mut zip = zip::ZipWriter::new(fs::File::create(jar).unwrap());
            zip.start_file::<_, ()>("fabric.mod.json", Default::default())
                .unwrap();
            zip.write_all(br#"{"schemaVersion": 1, "id": "own", "version": "1"}"#)
                .unwrap();
            zip.finish().unwrap();
            Shell::new(Route::Home, window, cx)
        });
        let cx = &mut cx;
        cx.update(|window, cx| {
            cx.global_mut::<AppState>().shell = Some(shell.downgrade());
            AppState::show_tab("p", ProfileTab::Mods, window, cx)
        });
        cx.simulate_resize(gpui::size(px(1200.), px(900.)));
        let store = cx.read(AppState::services).profiles();
        let has = |id: &str, file: &str| {
            let dir = store.game_dir_of(&store.get(id).unwrap()).unwrap();
            dir.join("mods").join(file).exists()
        };
        let quiet = |cx: &App| AppState::get(cx).jobs.read(cx).running(cx).next().is_none();
        wait_to_see("mod-own.jar", cx);

        // Onto the profile that it is in: nothing.
        drag_onto("mod-own.jar", "profile-p", cx);
        assert!(!cx.update(|window, cx| window.has_active_dialog(cx)));
        drag_onto("mod-own.jar", "profile-q", cx);
        wait_for(cx, |_| has("q", "own.jar"));
        assert!(has("p", "own.jar"));
        wait_for(cx, quiet);

        // The first entry switches it off, the last one asks.
        in_menu_of("mod-own.jar", "down enter", cx);
        wait_for(cx, |_| has("p", "own.jar.disabled"));
    }
}
