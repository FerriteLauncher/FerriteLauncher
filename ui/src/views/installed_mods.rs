//! The mods in a mods folder as a list, for the Mods tab and for the mods
//! of a server: each modpack as one row that opens to show its mods, a
//! switch for every mod and for a modpack as a whole, and a field to filter
//! the list.

use std::collections::{HashMap, HashSet};
use std::ops::Range;
use std::path::PathBuf;

use ferrite_app::Problem;
use ferrite_app::flows::modpack::mods_of;
use ferrite_app::flows::mods::{InstalledMods, InstalledRow, is_downloadable};
use ferrite_launcher::modpacks::{
    self, LastUpdate, Member, Modpack, Outside, PackState, PackSwitch, RemovePlan,
};
use ferrite_launcher::{LauncherError, PackFormat, PackRuns, Profile};
use gpui::{
    AnyElement, App, AppContext as _, Context, EventEmitter, Hsla, InteractiveElement as _,
    IntoElement, ParentElement as _, Render, SharedString, StatefulInteractiveElement as _,
    Styled as _, Window, div, prelude::FluentBuilder as _, px,
};
use gpui_component::button::{Button, ButtonVariants as _};
use gpui_component::notification::Notification;
use gpui_component::switch::Switch;
use gpui_component::{
    ActiveTheme as _, Disableable as _, Icon, Sizable as _, StyledExt as _, WindowExt as _, h_flex,
    v_flex,
};
use gpui_kit_assets::IconName;

use super::mod_change::{self, Subject, Then};
use super::problem::problem_panel;
use crate::background;
use crate::icons::IconRequest;
use crate::models::updates::Preparing;
use crate::rows::rows;
use crate::state::AppState;
use crate::strings as s;
use crate::widgets::{Filter, badge, has_words, help, nothing_matches, project_icon};

const ROW_HEIGHT: f32 = 46.;
/// In windows narrower than these the list leaves out what requires a mod,
/// and then the source too, for the names to have room.
const WIDE: f32 = 1100.;
const MIDDLE: f32 = 950.;
/// How wide the column for updates is.
const UPDATE: f32 = 78.;

pub enum ModListEvent {
    /// Something changed in the folder: it has to be read again.
    Changed,
    /// The user wants to remove this mod.
    Remove(Box<InstalledRow>),
}

/// A row of the list.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Line {
    /// The modpack at this place.
    Pack(usize),
    /// The installed mod at this place.
    Mod { at: usize, inside: bool },
    /// The jar at this place among those the launcher did not install.
    Jar { at: usize, inside: bool },
}

/// The rows to show: modpacks first, then the mods that are in none. The
/// mods of a modpack show under it when it is in `open`. With `words`, only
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
    out.extend(outside);
    out
}

pub struct ModList {
    profile: String,
    runs: PackRuns,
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
        }
    }

    /// Show `list`, the mods in `dir`.
    pub fn show(&mut self, list: InstalledMods, dir: PathBuf, cx: &mut Context<Self>) {
        if let Some(profile) = self.profile(cx) {
            let runs = self.runs;
            AppState::updates(cx).update(cx, |m, cx| m.read(&profile, runs, &list, cx));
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

    pub fn set_locked(&mut self, locked: bool, cx: &mut Context<Self>) {
        if self.locked != locked {
            self.locked = locked;
            cx.notify();
        }
    }

    /// Whether there is anything to list.
    pub fn is_empty(&self) -> bool {
        let empty =
            |l: &InstalledMods| l.rows.is_empty() && l.untracked.is_empty() && l.packs.is_empty();
        self.list.as_ref().is_none_or(empty)
    }

    /// What is being prepared for this folder.
    fn preparing(&self, cx: &App) -> Option<Preparing> {
        let updates = AppState::updates(cx);
        let entry = updates.read(cx).get(&self.profile, self.runs);
        entry.and_then(|e| e.preparing.clone())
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
                let others: Vec<String> = plan.also.iter().map(|a| a.title.clone()).collect();
                let question = match on {
                    true => s::mod_needs_off(&title, &others),
                    false => s::mod_needed_by(&title, &others),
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
                    switch_title(&title, on),
                    vec![question],
                    vec![
                        (s::ONLY_THIS_ONE.into(), Look::Plain, choice(only)),
                        (these(others.len(), on), Look::Main, choice(all)),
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
                let titles = |list: &[ferrite_launcher::switch::Affected]| -> Vec<String> {
                    list.iter().map(|a| a.title.clone()).collect()
                };
                let outside = titles(&plan.outside);
                let question = match on {
                    true => s::mod_needs_off(&name, &outside),
                    false => s::pack_needed_outside(&name, &titles(&plan.needed), &outside),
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
                let both = (these(outside.len(), on), both, choice(Outside::Switch));
                let choices = if on {
                    vec![leave, both]
                } else {
                    vec![both, leave]
                };
                ask(switch_title(&name, on), vec![question], choices, window, cx);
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
            move |_, plan, window, cx| {
                let others = plan.packs.len() + plan.files.len();
                let mut text = vec![s::remove_modpack_question(&name, plan.mods.len(), others)];
                let needed: Vec<String> = plan.needed.iter().map(|a| a.title.clone()).collect();
                let shared = plan.other_packs.iter().map(|m| m.title.clone());
                let shared: Vec<String> = shared.collect();
                let changed: Vec<String> = plan.changed.iter().map(|p| p.to_string()).collect();
                type Say = fn(&[String]) -> String;
                let stays: [(&[String], Say); 3] = [
                    (&needed, s::stays_needed),
                    (&shared, s::stays_other_pack),
                    (&changed, s::stays_changed),
                ];
                text.extend(
                    stays
                        .iter()
                        .filter(|(list, _)| !list.is_empty())
                        .map(|(list, say)| say(list)),
                );
                if plan.settings_stay {
                    text.push(s::PACK_SETTINGS_STAY.into());
                }
                let me = cx.entity().downgrade();
                let act: Act = Box::new(move |window, cx| {
                    me.update(cx, |this, cx| this.do_remove(plan, name, window, cx))
                        .ok();
                });
                let choices = vec![(s::REMOVE.into(), Look::Danger, act)];
                ask(s::REMOVE_MODPACK.into(), text, choices, window, cx);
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
        rows.find(|m| m.file_name == file)
            .map_or_else(|| file.to_owned(), |m| m.title.clone())
    }

    fn render_line(&self, line: Line, columns: &Columns, cx: &mut Context<Self>) -> AnyElement {
        let Some(list) = &self.list else {
            return div().into_any_element();
        };
        match line {
            Line::Pack(i) => self.render_pack(&list.packs[i], columns, cx),
            Line::Mod { at, inside } => self.render_mod(&list.rows[at], inside, columns, cx),
            Line::Jar { at, inside } => {
                let jar = &list.untracked[at];
                let file = self.dir.as_ref().map(|d| d.join(jar.disk_name()));
                let icon = IconRequest::new(None, file);
                let icon = project_icon(icon.as_ref(), &jar.file, columns.icon(inside), cx);
                let about = About {
                    file: &jar.file,
                    title: &jar.file,
                    off: jar.off,
                    badges: Vec::new(),
                    version: String::new(),
                    newer: None,
                    source: s::HAND_ADDED_SOURCE,
                    required_by: String::new(),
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
        let about = About {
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
            required_by: row.required_by.join(", "),
        };
        self.row(about, icon, inside, Some(row), columns, cx)
    }

    /// The row of a mod. One without `installed` cannot be removed.
    fn row(
        &self,
        about: About<'_>,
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
        let missing = installed.is_some_and(|r| r.file_missing);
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
        let newer = about.newer.as_ref();
        let update = newer.filter(|n| n.downloadable).map(|newer| {
            let file = about.file.to_owned();
            let preparing = self.preparing(cx);
            Button::new(id("update-mod"))
                .xsmall()
                .map(|b| if newer.fits { b.primary() } else { b.outline() })
                .label(s::UPDATE)
                .tooltip(s::update_mod_to(&newer.version))
                .loading(preparing == Some(Preparing::Mod(file.clone())))
                .disabled(busy || preparing.is_some())
                .on_click(cx.listener(move |this, _, window, cx| {
                    if let Some(p) = this.profile(cx) {
                        mod_change::update(&p, this.runs, Some(file.clone()), window, cx);
                    }
                }))
        });
        // A click on the version leads to the others.
        let version = installed.map(|row| {
            let subject = Subject::installed(&row.installed);
            let tip = match &about.newer {
                Some(newer) => s::newer_is_out(&newer.version),
                None => s::CHANGE_VERSION.to_owned(),
            };
            div()
                .id(id("change-version"))
                .cursor_pointer()
                .rounded(px(4.))
                .px_1()
                .hover(|d| d.bg(theme.secondary))
                .tooltip(move |window, cx| {
                    gpui_component::tooltip::Tooltip::new(tip.clone()).build(window, cx)
                })
                .on_click(cx.listener(move |this, _, window, cx| {
                    if let Some(p) = this.profile(cx) {
                        let subject = subject.clone();
                        mod_change::open_versions(&p, this.runs, subject, Then::Change, window, cx);
                    }
                }))
                .child(version_text(
                    &about.version,
                    about.newer.as_ref(),
                    true,
                    &theme,
                ))
        });
        let version = match version {
            Some(version) => version.into_any_element(),
            None => div().into_any_element(),
        };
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
        line_frame(&theme)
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
                    .children(columns.cells(
                        version,
                        [about.source.to_owned(), about.required_by],
                        &theme,
                    )),
            )
            .children(columns.update(update))
            .child(div().w(px(22.)).children(remove))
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
        let update = newer.is_some().then(|| {
            let preparing = self.preparing(cx);
            let to_update = key.clone();
            Button::new(id("update-pack"))
                .xsmall()
                .map(|b| match &newer {
                    Some(n) if n.fits => b.primary(),
                    _ => b.outline(),
                })
                .label(s::UPDATE)
                .loading(preparing == Some(Preparing::Pack(key.clone())))
                .disabled(busy || preparing.is_some())
                .on_click(cx.listener(move |this, _, window, cx| {
                    if let Some(p) = this.profile(cx) {
                        super::pack_update::open(&p, this.runs, &to_update, window, cx);
                    }
                }))
        });
        let tip = if is_open {
            s::HIDE_PACK_MODS
        } else {
            s::SHOW_PACK_MODS
        };
        let version = record.version.clone().unwrap_or_default();
        let version = version_text(&version, newer.as_ref(), false, &theme);
        line_frame(&theme)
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
                        if !this.open.remove(&to_open) {
                            this.open.insert(to_open.clone());
                        }
                        cx.notify();
                    }))
                    .when(!on, |d| d.opacity(0.55))
                    .child(icon)
                    .child(div().flex_1().min_w_0().child(name))
                    .children(columns.cells(
                        version.px_1().into_any_element(),
                        [source.to_owned(), String::new()],
                        &theme,
                    )),
            )
            .children(columns.update(update))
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
            .into_any_element()
    }
}

/// What the row of a mod says.
struct About<'a> {
    file: &'a str,
    title: &'a str,
    off: bool,
    badges: Vec<(String, Hsla)>,
    version: String,
    newer: Option<Newer>,
    source: &'static str,
    required_by: String,
}

/// The newer version of a mod or modpack.
struct Newer {
    version: String,
    /// It is for the Minecraft version and loader that are there.
    fits: bool,
    downloadable: bool,
}

/// The version that is installed, and under it the newer one. `opens` says
/// that a click on it leads to a choice.
fn version_text(
    installed: &str,
    newer: Option<&Newer>,
    opens: bool,
    theme: &gpui_component::Theme,
) -> gpui::Div {
    let color = |n: &Newer| if n.fits { theme.success } else { theme.warning };
    let newer = newer.map(|n| {
        h_flex()
            .gap_0p5()
            .font_medium()
            .text_color(color(n))
            .child(Icon::new(IconName::ArrowUp).xsmall().flex_none())
            .child(div().min_w_0().truncate().child(n.version.clone()))
    });
    let chevron = Icon::new(IconName::ChevronDown).xsmall().flex_none();
    v_flex()
        .w_full()
        .min_w_0()
        .child(
            h_flex()
                .gap_0p5()
                .child(div().min_w_0().truncate().child(installed.to_owned()))
                .when(opens, |d| d.child(chevron)),
        )
        .children(newer)
}

/// The columns after the name, by the width of the window.
struct Columns {
    window: gpui::Pixels,
    /// There is one for updates.
    updates: bool,
}

impl Columns {
    fn icon(&self, inside: bool) -> gpui::Pixels {
        if inside { px(26.) } else { px(32.) }
    }

    /// The cell for the button to update a mod, or for how many there are to
    /// update in a modpack.
    fn update(&self, content: Option<impl IntoElement>) -> Option<gpui::Div> {
        let cell = || h_flex().w(px(UPDATE)).flex_none().justify_end();
        self.updates.then(|| cell().children(content))
    }

    /// The cells for the version, the source and what requires the mod.
    fn cells(
        &self,
        version: AnyElement,
        texts: [String; 2],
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
        let texts = texts.into_iter().zip(widths);
        let texts = texts.filter_map(|(text, width)| Some(cell(width?).child(text)));
        let version = cell(first).child(version);
        [version].into_iter().chain(texts).collect()
    }

    /// Of the version, and of the source and what requires the mod.
    fn widths(&self) -> (f32, [Option<f32>; 2]) {
        match self.window {
            w if w >= px(WIDE) => (170., [Some(80.), Some(140.)]),
            w if w >= px(MIDDLE) => (140., [Some(80.), None]),
            _ => (120., [None, None]),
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
        let all = list.rows.len() + list.untracked.len();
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
            updates: {
                let updates = AppState::updates(cx);
                let entry = updates.read(cx).get(&self.profile, self.runs);
                entry.is_some_and(|e| !e.found.is_empty())
            },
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
                        [s::COL_SOURCE, s::COL_REQUIRED_BY].map(str::to_owned),
                        &theme,
                    )),
            )
            .children(columns.update(None::<Button>))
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
        let last_update = self.last_update.as_ref();
        let last_update = last_update.zip(self.profile(cx)).map(|(last, profile)| {
            super::pack_update::last_update(last, &profile, self.runs, self.locked, cx)
                .into_any_element()
        });
        v_flex()
            .gap_2()
            .when_some(self.problem.clone(), |d, p| {
                d.child(problem_panel("mods-switch", &p, None, cx))
            })
            .children(last_update)
            .child(self.filter.render(count, cx))
            .child(v_flex().child(header).map(|d| match n {
                0 => d.child(nothing_matches(cx)),
                _ => d.child(rows(n, px(ROW_HEIGHT), build)),
            }))
            .when(by_hand, |d| d.child(help(s::UNTRACKED_HELP, cx)))
            .into_any_element()
    }
}

type Act = Box<dyn FnOnce(&mut Window, &mut App)>;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Look {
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

fn switch_title(name: &str, on: bool) -> String {
    match on {
        true => format!("{} {name}", s::SWITCH_MOD_ON),
        false => format!("{} {name}", s::SWITCH_MOD_OFF),
    }
}

fn these(n: usize, on: bool) -> SharedString {
    match on {
        true => s::switch_these_on(n).into(),
        false => s::switch_these_off(n).into(),
    }
}

/// A dialog that says `text` and has a button for each of `choices`, besides
/// the one to leave everything as it is.
fn ask(
    title: String,
    text: Vec<String>,
    choices: Vec<(SharedString, Look, Act)>,
    window: &mut Window,
    cx: &mut App,
) {
    let view = cx.new(|_| Question {
        text,
        choices: choices.into_iter().map(Some).collect(),
    });
    window.open_dialog(cx, move |d, _, _| {
        crate::widgets::enter_for_focused(d)
            .title(title.clone())
            .w(px(520.))
            .child(view.clone())
    });
}

struct Question {
    text: Vec<String>,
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
            .children(self.text.iter().enumerate().map(|(i, line)| {
                div()
                    .text_sm()
                    .when(i > 0, |d| d.text_color(muted))
                    .child(line.clone())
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
    use ferrite_app::flows::mods::UntrackedJar;
    use ferrite_launcher::{ModLoader, PackRecord, Target};

    use super::*;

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
}
