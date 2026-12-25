//! The Add mods / resource packs / shader packs dialog: search a source
//! (or both, one after the other) and select projects, pick a version
//! for each, review the one plan for all of them (with the dependencies
//! of the mods), then install it as a job.

use std::rc::Rc;

use ferrite_app::Problem;
use ferrite_launcher::{
    Channel, InstallPlan, InstallRequest, LauncherError, ModSource, ModVersion, PackAddRequest,
    PackKind, PackPlan, PackRuns, Profile, Project, SearchPage,
};
use gpui::{
    AnyElement, App, AppContext as _, Context, Entity, InteractiveElement as _, IntoElement,
    ParentElement as _, Render, SharedString, StatefulInteractiveElement as _, Styled as _, Window,
    div, prelude::FluentBuilder as _, px,
};
use gpui_component::button::{Button, ButtonGroup, ButtonVariants as _};
use gpui_component::checkbox::Checkbox;
use gpui_component::input::{Input, InputEvent, InputState};
use gpui_component::select::{Select, SelectState};
use gpui_component::tab::{self, TabBar};
use gpui_component::{
    ActiveTheme as _, Disableable as _, Icon, IndexPath, Selectable as _, Sizable as _,
    StyledExt as _, WindowExt as _, h_flex, v_flex,
};
use gpui_kit_assets::IconName;

use super::add_modpack::AddPackView;
use super::mods_tab::{plan_panel, start_apply};
use super::packs_tab::{pack_plan_panel, start_pack_apply};
use super::problem::problem_panel;
use super::project_details::{self, DetailsPanel, with_details};
use crate::background;
use crate::icons::IconRequest;
use crate::state::AppState;
use crate::strings as s;
use crate::widgets::project_icon;

const PAGE: u32 = 20;

/// What the dialog adds.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Adding {
    Mods,
    Packs(PackKind),
    /// Mods for the profile's server alone.
    ServerMods,
}

impl Adding {
    fn title(self) -> &'static str {
        match self {
            Adding::Mods => s::ADD_MODS,
            Adding::ServerMods => s::ADD_SERVER_MODS_TITLE,
            Adding::Packs(PackKind::ResourcePack) => s::ADD_RESOURCE_PACKS,
            Adding::Packs(PackKind::Shader) => s::ADD_SHADER_PACKS,
        }
    }

    fn placeholder(self) -> &'static str {
        match self {
            Adding::Mods | Adding::ServerMods => s::SEARCH_MODS_PLACEHOLDER,
            Adding::Packs(PackKind::ResourcePack) => s::SEARCH_RESOURCE_PACKS_PLACEHOLDER,
            Adding::Packs(PackKind::Shader) => s::SEARCH_SHADERS_PLACEHOLDER,
        }
    }
}

enum Plan {
    Mods(InstallPlan),
    Packs(PackPlan),
}

impl Plan {
    fn len(&self) -> usize {
        match self {
            Plan::Mods(p) => p.mods.len(),
            Plan::Packs(p) => p.packs.len(),
        }
    }
}

pub fn open(profile: &Profile, what: Adding, window: &mut Window, cx: &mut App) {
    let runs = match what {
        Adding::Mods => PackRuns::Client,
        Adding::ServerMods => PackRuns::Server,
        Adding::Packs(_) => {
            let view = cx.new(|cx| AddView::new(profile, what, None, Vec::new(), window, cx));
            return show(what.title(), view, window, cx);
        }
    };
    let profile = profile.clone();
    let view = cx.new(|cx| {
        let mods = cx.new(|cx| AddView::new(&profile, what, None, Vec::new(), window, cx));
        let packs: MakePacks = Box::new(move |window, cx| {
            cx.new(|cx| AddPackView::new(&profile, runs, None, Vec::new(), window, cx))
        });
        AddModsView::new(mods, packs, Tab::Mods, window, cx)
    });
    show(what.title(), view, window, cx);
}

fn show<V: Render>(title: &'static str, view: Entity<V>, window: &mut Window, cx: &mut App) {
    window.open_dialog(cx, move |d, window, _| {
        crate::widgets::enter_for_focused(d)
            .title(title)
            .w(project_details::dialog_width(window))
            .child(view.clone())
    });
}

/// What the dialog does with the selection instead of installing it: the
/// projects picked and, for packs, whether any Minecraft version was
/// allowed.
pub type Collect = Rc<dyn Fn(Vec<Project>, bool, &mut Window, &mut App)>;

/// A list of a template that gets what is picked.
pub struct Collecting {
    /// The projects the template already has.
    pub present: Vec<(ModSource, String)>,
    pub collect: Collect,
}

/// The dialog for picking resource packs or shaders to put into a template.
/// It searches for `sample`'s Minecraft version and loader.
pub fn open_collect(
    sample: &Profile,
    what: Adding,
    into: Collecting,
    window: &mut Window,
    cx: &mut App,
) {
    let Collecting { present, collect } = into;
    let view = cx.new(|cx| AddView::new(sample, what, Some(collect), present, window, cx));
    show(what.title(), view, window, cx);
}

/// The same for mods and modpacks. `tab` is what shows first.
pub fn open_collect_mods(
    sample: &Profile,
    mods: Collecting,
    packs: Collecting,
    tab: Tab,
    window: &mut Window,
    cx: &mut App,
) {
    let sample = sample.clone();
    let view = cx.new(|cx| {
        let Collecting { present, collect } = mods;
        let what = Adding::Mods;
        let mods = cx.new(|cx| AddView::new(&sample, what, Some(collect), present, window, cx));
        let packs: MakePacks = Box::new(move |window, cx| {
            let Collecting { present, collect } = packs;
            let runs = PackRuns::Client;
            cx.new(|cx| AddPackView::new(&sample, runs, Some(collect), present, window, cx))
        });
        AddModsView::new(mods, packs, tab, window, cx)
    });
    show(Adding::Mods.title(), view, window, cx);
}

/// The tabs of the Add mods dialog.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Tab {
    Mods,
    Modpacks,
}

type MakePacks = Box<dyn FnOnce(&mut Window, &mut App) -> Entity<AddPackView>>;

/// The Add mods dialog: single mods, or a modpack.
struct AddModsView {
    tab: Tab,
    mods: Entity<AddView>,
    packs: Option<Entity<AddPackView>>,
    /// Makes `packs` when it shows for the first time.
    make_packs: Option<MakePacks>,
}

impl AddModsView {
    fn new(
        mods: Entity<AddView>,
        packs: MakePacks,
        tab: Tab,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let mut this = Self {
            tab: Tab::Mods,
            mods,
            packs: None,
            make_packs: Some(packs),
        };
        this.go(tab, window, cx);
        this
    }

    fn go(&mut self, tab: Tab, window: &mut Window, cx: &mut Context<Self>) {
        self.tab = tab;
        if tab == Tab::Modpacks
            && let Some(make) = self.make_packs.take()
        {
            self.packs = Some(make(window, cx));
        }
        match (&self.packs, tab) {
            (Some(packs), Tab::Modpacks) => packs.update(cx, |p, cx| p.focus(window, cx)),
            _ => self.mods.update(cx, |m, cx| {
                m.query.update(cx, |q, cx| q.focus(window, cx));
            }),
        }
        cx.notify();
    }
}

impl Render for AddModsView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let tabs = TabBar::new("add-mods-tabs")
            .underline()
            .selected_index(self.tab as usize)
            .child(tab::Tab::new().label(s::TAB_MODS))
            .child(tab::Tab::new().label(s::MODPACKS))
            .on_click(cx.listener(|this, index: &usize, window, cx| {
                this.go([Tab::Mods, Tab::Modpacks][*index], window, cx)
            }));
        let shown = match (self.tab, &self.packs) {
            (Tab::Modpacks, Some(packs)) => packs.clone().into_any_element(),
            _ => self.mods.clone().into_any_element(),
        };
        v_flex().gap_4().child(tabs).child(shown)
    }
}

/// A project in the selection.
struct Selected {
    project: Project,
    /// Compatible versions, newest first; `None` while loading, `Err`
    /// when they could not be loaded.
    versions: Option<Result<Vec<ModVersion>, ()>>,
    /// "Newest that fits" first, then `versions`.
    version: Entity<SelectState<Vec<SharedString>>>,
}

impl Selected {
    fn is(&self, source: ModSource, id: &str) -> bool {
        self.project.source == source && self.project.id == id
    }

    /// The version picked in the list; `None` for the newest that fits.
    fn picked(&self, cx: &App) -> Option<String> {
        let row = self.version.read(cx).selected_index(cx)?.row;
        let versions = self.versions.as_ref()?.as_ref().ok()?;
        row.checked_sub(1)
            .and_then(|i| versions.get(i))
            .map(|v| v.id.clone())
    }

    /// It cannot be planned: no version fits, or none could be loaded.
    fn blocked(&self) -> bool {
        match &self.versions {
            Some(Ok(v)) => v.is_empty(),
            Some(Err(())) => true,
            None => false,
        }
    }
}

/// A project that a search found, with `action` at its end. A click elsewhere
/// on it shows its `details`.
pub fn project_row(
    p: &Project,
    selected: bool,
    details: &Entity<DetailsPanel>,
    action: AnyElement,
    cx: &mut App,
) -> AnyElement {
    let is_shown = details.read(cx).is_shown(p);
    let icon = IconRequest::from_url(p.icon_url.as_deref());
    let icon = project_icon(icon.as_ref(), &p.title, px(40.), cx);
    let theme = cx.theme();
    let mut meta = vec![s::downloads(p.downloads)];
    if let Some(a) = &p.author {
        meta.insert(0, s::by_author(a));
    }
    let (details, project) = (details.clone(), p.clone());
    h_flex()
        .id(SharedString::from(format!("{}-{}", p.source.key(), p.id)))
        .debug_selector(|| format!("result-{}", p.id))
        .cursor_pointer()
        .on_click(move |_, _, cx| details.update(cx, |d, cx| d.open(&project, cx)))
        .gap_3()
        .px_2()
        .py_1p5()
        .rounded(theme.radius)
        .border_1()
        .border_color(match is_shown {
            true => theme.primary,
            false => gpui::transparent_black(),
        })
        .hover(|d| d.bg(theme.secondary))
        .when(selected, |d| d.bg(theme.accent))
        .child(icon)
        .child(
            v_flex()
                .flex_1()
                .min_w_0()
                .child(
                    h_flex()
                        .gap_2()
                        .child(
                            div()
                                .max_w_full()
                                .flex_none()
                                .truncate()
                                .text_sm()
                                .font_medium()
                                .child(p.title.clone()),
                        )
                        .child(
                            div()
                                .min_w_0()
                                .truncate()
                                .text_xs()
                                .text_color(theme.muted_foreground)
                                .child(meta.join(" · ")),
                        ),
                )
                .child(
                    div()
                        .text_xs()
                        .text_color(theme.muted_foreground)
                        .truncate()
                        .child(p.summary.replace(['\n', '\r'], " ")),
                ),
        )
        .child(action)
        .into_any_element()
}

pub struct AddView {
    profile: Profile,
    what: Adding,
    source: ModSource,
    query: Entity<InputState>,
    results: Vec<Project>,
    total: Option<u64>,
    /// Projects already installed: (source, project id).
    installed: Vec<(ModSource, String)>,
    searching: bool,
    /// Projects picked from the results, in the order they were picked.
    /// The selection stays while the search text or the source changes.
    selected: Vec<Selected>,
    /// Showing the selection (versions and options) instead of the
    /// search.
    reviewing: bool,
    allow_beta: bool,
    /// Mods: also install required dependencies.
    dependencies: bool,
    /// Packs: take versions made for any Minecraft version.
    any_version: bool,
    /// Packs: switch the pack on once it is added.
    switch_on: bool,
    plan: Option<Plan>,
    planning: bool,
    problem: Option<Problem>,
    /// Set when the selection goes into a template instead.
    collect: Option<Collect>,
    details: Entity<DetailsPanel>,
}

impl AddView {
    fn new(
        profile: &Profile,
        what: Adding,
        collect: Option<Collect>,
        present: Vec<(ModSource, String)>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let query = cx.new(|cx| InputState::new(window, cx).placeholder(what.placeholder()));
        query.update(cx, |q, cx| q.focus(window, cx));
        cx.subscribe_in(&query, window, |this, _, e: &InputEvent, _, cx| {
            if let InputEvent::PressEnter { .. } = e {
                this.search(false, cx);
            }
        })
        .detach();
        let mut this = Self {
            profile: profile.clone(),
            what,
            source: ModSource::Modrinth,
            query,
            results: Vec::new(),
            total: None,
            installed: present,
            searching: false,
            selected: Vec::new(),
            reviewing: false,
            allow_beta: false,
            dependencies: true,
            any_version: false,
            switch_on: true,
            plan: None,
            planning: false,
            problem: None,
            collect,
            details: cx.new(DetailsPanel::new),
        };
        cx.observe(&this.details, |_, _, cx| cx.notify()).detach();
        // An empty search lists the most popular ones that fit.
        this.search(false, cx);
        this
    }

    fn search(&mut self, more: bool, cx: &mut Context<Self>) {
        let text = self.query.read(cx).value().trim().to_owned();
        let offset = if more { self.results.len() as u32 } else { 0 };
        let (services, profile, source, what, any) = (
            AppState::services(cx),
            self.profile.clone(),
            self.source,
            self.what,
            self.any_version,
        );
        type Found = (SearchPage, Vec<(ModSource, String)>);
        let work = background::run(move || -> Result<Found, LauncherError> {
            let launcher = services.launcher_for(&profile);
            match what {
                Adding::Mods | Adding::ServerMods => {
                    let mods = if what == Adding::ServerMods {
                        launcher.server_mods(&profile)?
                    } else {
                        launcher.mods(&profile)?
                    };
                    let page = mods.search(source, &text, PAGE, offset)?;
                    let installed = mods
                        .manifest()?
                        .mods
                        .into_iter()
                        .map(|m| (m.source, m.project_id))
                        .collect();
                    Ok((page, installed))
                }
                Adding::Packs(kind) => {
                    let packs = launcher.packs(&profile)?;
                    let page = packs.search(kind, source, &text, PAGE, offset, any)?;
                    let installed = packs
                        .manifest()?
                        .of_kind(kind)
                        .map(|p| (p.source, p.project_id.clone()))
                        .collect();
                    Ok((page, installed))
                }
            }
        });
        self.searching = true;
        self.problem = None;
        cx.notify();
        cx.spawn(async move |this, cx| {
            let result = work.await;
            this.update(cx, |this, cx| {
                this.searching = false;
                match result {
                    Ok(Ok((page, installed))) => {
                        if !more {
                            this.results.clear();
                        }
                        this.results.extend(page.hits);
                        this.total = page.total;
                        // A template's own list stays what is marked.
                        if this.collect.is_none() {
                            this.installed = installed;
                        }
                    }
                    Ok(Err(e)) => this.problem = Some(Problem::from_error(&e)),
                    Err(e) => this.problem = Some(Problem::new(e)),
                }
                if this.problem.is_some() && !more {
                    this.results.clear();
                    this.total = None;
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    fn set_source(&mut self, source: ModSource, cx: &mut Context<Self>) {
        if self.source != source {
            self.source = source;
            self.results.clear();
            self.total = None;
            self.search(false, cx);
        }
    }

    fn is_selected(&self, source: ModSource, id: &str) -> bool {
        self.selected.iter().any(|s| s.is(source, id))
    }

    /// Put `project` into the selection, or take it out.
    fn toggle(&mut self, project: Project, window: &mut Window, cx: &mut Context<Self>) {
        let (source, id) = (project.source, project.id.clone());
        if self.is_selected(source, &id) {
            self.unselect(source, &id, cx);
            return;
        }
        let version = cx.new(|cx| SelectState::new(Vec::<SharedString>::new(), None, window, cx));
        self.selected.push(Selected {
            project,
            versions: None,
            version,
        });
        // A template keeps projects, not versions.
        if self.collect.is_none() {
            self.load_versions(source, id, window, cx);
        }
        cx.notify();
    }

    fn unselect(&mut self, source: ModSource, id: &str, cx: &mut Context<Self>) {
        self.selected.retain(|s| !s.is(source, id));
        if self.selected.is_empty() {
            self.reviewing = false;
        }
        self.problem = None;
        cx.notify();
    }

    /// Load the versions of a selected project in the background; they
    /// are usually there before the selection step is opened.
    fn load_versions(
        &mut self,
        source: ModSource,
        id: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let (services, profile, what, any) = (
            AppState::services(cx),
            self.profile.clone(),
            self.what,
            self.any_version,
        );
        let key = id.clone();
        let work = background::run(move || -> Result<Vec<ModVersion>, LauncherError> {
            let launcher = services.launcher_for(&profile);
            match what {
                Adding::Mods => Ok(launcher.mods(&profile)?.versions(source, &id)?.1),
                Adding::ServerMods => Ok(launcher.server_mods(&profile)?.versions(source, &id)?.1),
                Adding::Packs(kind) => Ok(launcher
                    .packs(&profile)?
                    .versions(kind, source, &id, any)?
                    .1),
            }
        });
        cx.spawn_in(window, async move |this, cx| {
            let result = work.await;
            this.update_in(cx, |this, window, cx| {
                // It may have been taken out meanwhile.
                let Some(i) = this.selected.iter().position(|s| s.is(source, &key)) else {
                    return;
                };
                let versions = match result {
                    Ok(Ok(versions)) => versions,
                    Ok(Err(e)) => {
                        this.problem = Some(Problem::from_error(&e));
                        this.selected[i].versions = Some(Err(()));
                        cx.notify();
                        return;
                    }
                    Err(e) => {
                        this.problem = Some(Problem::new(e));
                        this.selected[i].versions = Some(Err(()));
                        cx.notify();
                        return;
                    }
                };
                let mut items = vec![SharedString::from(s::NEWEST_FITTING)];
                items.extend(versions.iter().map(|v| {
                    let date = v.published.get(..10).unwrap_or(&v.published);
                    SharedString::from(format!("{} ({}, {date})", v.version_number, v.channel))
                }));
                this.selected[i].version.update(cx, |state, cx| {
                    state.set_items(items, window, cx);
                    state.set_selected_index(Some(IndexPath::new(0)), window, cx);
                });
                this.selected[i].versions = Some(Ok(versions));
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// Load every selected project's versions again (for packs, after
    /// "Any Minecraft version" changed which versions fit).
    fn reload_versions(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let keys: Vec<(ModSource, String)> = self
            .selected
            .iter()
            .map(|s| (s.project.source, s.project.id.clone()))
            .collect();
        for s in &mut self.selected {
            s.versions = None;
            s.version
                .update(cx, |v, cx| v.set_items(Vec::new(), window, cx));
        }
        for (source, id) in keys {
            self.load_versions(source, id, window, cx);
        }
    }

    fn review(&mut self, cx: &mut Context<Self>) {
        if self.selected.is_empty() || self.selected.iter().any(Selected::blocked) {
            return;
        }
        let channel = if self.allow_beta {
            Channel::Alpha
        } else {
            Channel::Release
        };
        let picked: Vec<(ModSource, String, Option<String>)> = self
            .selected
            .iter()
            .map(|s| (s.project.source, s.project.id.clone(), s.picked(cx)))
            .collect();
        let (what, dependencies, any_version) = (self.what, self.dependencies, self.any_version);
        let (services, profile) = (AppState::services(cx), self.profile.clone());
        let work = background::run(move || -> Result<Plan, LauncherError> {
            let launcher = services.launcher_for(&profile);
            match what {
                Adding::Mods | Adding::ServerMods => {
                    let requests: Vec<InstallRequest> = picked
                        .into_iter()
                        .map(|(source, project, version)| InstallRequest {
                            source,
                            project,
                            version,
                            unfit: false,
                            channel,
                            dependencies,
                        })
                        .collect();
                    let mods = if what == Adding::ServerMods {
                        launcher.server_mods(&profile)?
                    } else {
                        launcher.mods(&profile)?
                    };
                    Ok(Plan::Mods(mods.plan_install_many(&requests)?))
                }
                Adding::Packs(kind) => {
                    let requests: Vec<PackAddRequest> = picked
                        .into_iter()
                        .map(|(source, project, version)| PackAddRequest {
                            kind,
                            source,
                            project,
                            version,
                            channel,
                            any_version,
                        })
                        .collect();
                    Ok(Plan::Packs(
                        launcher.packs(&profile)?.plan_add_many(&requests)?,
                    ))
                }
            }
        });
        self.planning = true;
        self.problem = None;
        cx.notify();
        cx.spawn(async move |this, cx| {
            let result = work.await;
            this.update(cx, |this, cx| {
                this.planning = false;
                match result {
                    Ok(Ok(plan)) => this.plan = Some(plan),
                    Ok(Err(e)) => this.problem = Some(Problem::from_error(&e)),
                    Err(e) => this.problem = Some(Problem::new(e)),
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    fn install(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(plan) = self.plan.take() else {
            return;
        };
        match (plan, self.what) {
            (Plan::Mods(plan), Adding::ServerMods) => {
                super::server_tab::start_server_apply(&self.profile, plan, cx);
            }
            (Plan::Mods(plan), _) => {
                start_apply(&self.profile, plan, cx);
            }
            (Plan::Packs(plan), Adding::Packs(kind)) => {
                start_pack_apply(&self.profile, kind, plan, self.switch_on, cx);
            }
            (Plan::Packs(_), Adding::Mods | Adding::ServerMods) => {}
        }
        window.close_dialog(cx);
    }

    /// The button that puts `p` into the selection, or that it is there
    /// already. `i` tells the buttons apart.
    fn render_action(&self, i: usize, p: &Project, cx: &mut Context<Self>) -> AnyElement {
        let is_there = |(src, id): &(ModSource, String)| *src == p.source && *id == p.id;
        if self.installed.iter().any(is_there) {
            return div()
                .text_xs()
                .text_color(cx.theme().success)
                .child(match self.collect {
                    Some(_) => s::IN_TEMPLATE,
                    None => s::INSTALLED,
                })
                .into_any_element();
        }
        let button = Button::new(("select", i)).small();
        let button = if self.is_selected(p.source, &p.id) {
            button
                .primary()
                .icon(Icon::new(IconName::Check))
                .label(s::SELECTED)
        } else {
            button
                .outline()
                .icon(Icon::new(IconName::Plus))
                .label(s::SELECT)
        };
        let project = p.clone();
        button
            .on_click(cx.listener(move |this, _, window, cx| {
                // Not a click on the row around it.
                cx.stop_propagation();
                this.toggle(project.clone(), window, cx)
            }))
            .into_any_element()
    }

    fn render_results(&self, height: gpui::Pixels, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme().clone();
        let mut list = v_flex().gap_0p5();
        if self.results.is_empty() && !self.searching && self.problem.is_none() {
            list = list.child(
                div()
                    .p_4()
                    .text_sm()
                    .text_color(theme.muted_foreground)
                    .child(s::NOTHING_FOUND),
            );
        }
        for (i, p) in self.results.iter().enumerate() {
            let selected = self.is_selected(p.source, &p.id);
            let action = self.render_action(i, p, cx);
            list = list.child(project_row(p, selected, &self.details, action, cx));
        }
        let more = self.total.is_some_and(|t| (self.results.len() as u64) < t)
            || (self.total.is_none()
                && (self.results.len() as u32).is_multiple_of(PAGE)
                && !self.results.is_empty());
        if more {
            list = list.child(
                h_flex().justify_center().pt_1().child(
                    Button::new("more-results")
                        .small()
                        .ghost()
                        .label(s::MORE_RESULTS)
                        .loading(self.searching)
                        .disabled(self.searching)
                        .on_click(cx.listener(|this, _, _, cx| this.search(true, cx))),
                ),
            );
        }
        v_flex()
            .gap_1()
            .child(div().text_xs().text_color(theme.muted_foreground).child(
                if self.searching && self.results.is_empty() {
                    s::LOADING.to_owned()
                } else {
                    s::results_count(self.total, self.source.name())
                },
            ))
            .child(
                div()
                    .id("mod-results")
                    .h(height)
                    .overflow_y_scroll()
                    .child(list),
            )
            .child(self.render_selection_bar(cx))
    }

    /// Under the results: what is selected so far, and the way on.
    fn render_selection_bar(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme().clone();
        let titles: Vec<&str> = self
            .selected
            .iter()
            .map(|s| s.project.title.as_str())
            .collect();
        let any = !titles.is_empty();
        h_flex()
            .gap_2()
            .pt_2()
            .border_t_1()
            .border_color(theme.border)
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .text_sm()
                    .truncate()
                    .when(!any, |d| d.text_color(theme.muted_foreground))
                    .child(s::n_selected(&titles)),
            )
            .when(any, |d| {
                d.child(
                    Button::new("clear-selection")
                        .small()
                        .ghost()
                        .label(s::CLEAR_SELECTION)
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.selected.clear();
                            this.problem = None;
                            cx.notify();
                        })),
                )
            })
            .map(|d| match &self.collect {
                Some(collect) => {
                    let collect = collect.clone();
                    d.child(
                        Button::new("add-to-template")
                            .small()
                            .primary()
                            .icon(Icon::new(IconName::Plus))
                            .label(s::add_n_to_template(titles.len()))
                            .disabled(!any)
                            .on_click(cx.listener(move |this, _, window, cx| {
                                let projects: Vec<Project> =
                                    this.selected.iter().map(|s| s.project.clone()).collect();
                                collect(projects, this.any_version, window, cx);
                                window.close_dialog(cx);
                            })),
                    )
                }
                None => d.child(
                    Button::new("to-selection")
                        .small()
                        .primary()
                        .icon(Icon::new(IconName::ChevronRight))
                        .label(s::NEXT)
                        .disabled(!any)
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.reviewing = true;
                            this.problem = None;
                            cx.notify();
                        })),
                ),
            })
    }

    fn render_selection(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme().clone();
        let loading = self.selected.iter().any(|s| s.versions.is_none());
        let blocked = self.selected.iter().any(Selected::blocked);
        let several = self.selected.len() > 1;
        let mut rows = v_flex().gap_1();
        for (i, sel) in self.selected.iter().enumerate() {
            let project = &sel.project;
            let icon = IconRequest::from_url(project.icon_url.as_deref());
            let icon = project_icon(icon.as_ref(), &project.title, px(36.), cx);
            let status = match &sel.versions {
                None => div()
                    .w(px(260.))
                    .child(Select::new(&sel.version).small().disabled(true)),
                Some(Ok(v)) if v.is_empty() => div()
                    .w(px(260.))
                    .text_xs()
                    .text_color(theme.warning)
                    .child(s::no_fitting_version(&project.title)),
                Some(Ok(_)) => div().w(px(260.)).child(Select::new(&sel.version).small()),
                Some(Err(())) => div()
                    .w(px(260.))
                    .text_xs()
                    .text_color(theme.danger)
                    .child(s::VERSIONS_NOT_LOADED),
            };
            let (source, id) = (project.source, project.id.clone());
            let read = project.clone();
            rows = rows.child(
                h_flex()
                    .gap_3()
                    .px_2()
                    .py_1()
                    .rounded(theme.radius)
                    .when(sel.blocked(), |d| d.bg(theme.warning.opacity(0.08)))
                    .child(icon)
                    .child(
                        v_flex()
                            .id(("selected", i))
                            .cursor_pointer()
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.details.update(cx, |d, cx| d.open(&read, cx))
                            }))
                            .flex_1()
                            .min_w_0()
                            .child(
                                div()
                                    .text_sm()
                                    .font_medium()
                                    .truncate()
                                    .child(project.title.clone()),
                            )
                            .child(
                                div()
                                    .text_xs()
                                    .text_color(theme.muted_foreground)
                                    .truncate()
                                    .child(format!(
                                        "{} · {}",
                                        project.source.name(),
                                        project.summary.replace(['\n', '\r'], " ")
                                    )),
                            ),
                    )
                    .child(status)
                    .child(
                        Button::new(SharedString::from(format!("unselect-{i}")))
                            .small()
                            .ghost()
                            .icon(Icon::new(IconName::X))
                            .tooltip(s::UNSELECT)
                            .on_click(
                                cx.listener(move |this, _, _, cx| this.unselect(source, &id, cx)),
                            ),
                    ),
            );
        }
        v_flex()
            .gap_3()
            .child(div().text_sm().font_medium().child(s::selection_heading(
                self.selected.len(),
                matches!(self.what, Adding::Mods | Adding::ServerMods),
            )))
            .child(
                div()
                    .id("selection")
                    .max_h(px(300.))
                    .overflow_y_scroll()
                    .child(rows),
            )
            .when(blocked, |d| {
                d.child(
                    div()
                        .text_sm()
                        .text_color(theme.warning)
                        .child(s::SELECTION_BLOCKED),
                )
            })
            .child(
                Checkbox::new("allow-beta")
                    .label(s::ALLOW_BETA)
                    .checked(self.allow_beta)
                    .on_click(cx.listener(|this, checked: &bool, _, cx| {
                        this.allow_beta = *checked;
                        cx.notify();
                    })),
            )
            .map(|d| match self.what {
                Adding::Mods | Adding::ServerMods => d.child(
                    Checkbox::new("with-deps")
                        .label(s::WITH_DEPENDENCIES)
                        .checked(self.dependencies)
                        .on_click(cx.listener(|this, checked: &bool, _, cx| {
                            this.dependencies = *checked;
                            cx.notify();
                        })),
                ),
                Adding::Packs(kind) => d.child(
                    Checkbox::new("switch-on")
                        .label(match (kind, several) {
                            (PackKind::ResourcePack, false) => s::SWITCH_ON_AFTER,
                            (PackKind::ResourcePack, true) => s::SWITCH_ON_ALL_AFTER,
                            (PackKind::Shader, false) => s::USE_AFTER,
                            (PackKind::Shader, true) => s::USE_FIRST_AFTER,
                        })
                        .checked(self.switch_on)
                        .on_click(cx.listener(|this, checked: &bool, _, cx| {
                            this.switch_on = *checked;
                            cx.notify();
                        })),
                ),
            })
            .child(
                h_flex()
                    .gap_2()
                    .justify_end()
                    .child(
                        Button::new("back-to-results")
                            .ghost()
                            .icon(Icon::new(IconName::ChevronLeft))
                            .label(s::BACK)
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.reviewing = false;
                                this.problem = None;
                                cx.notify();
                            })),
                    )
                    .child(
                        Button::new("review-plan")
                            .primary()
                            .label(s::REVIEW)
                            .loading(self.planning)
                            .disabled(loading || blocked || self.planning)
                            .on_click(cx.listener(|this, _, _, cx| this.review(cx))),
                    ),
            )
    }

    fn render_plan(&self, plan: &Plan, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme().clone();
        let key = match self.what {
            Adding::ServerMods => super::server_tab::server_key(&self.profile.id),
            _ => self.profile.id.clone(),
        };
        let busy = AppState::get(cx).jobs.read(cx).profile_busy(&key, cx);
        v_flex()
            .gap_3()
            .child(div().text_sm().font_medium().child(match self.what {
                Adding::Mods | Adding::ServerMods => s::PLAN_INTRO,
                Adding::Packs(_) => s::PACK_PLAN_INTRO,
            }))
            .child(
                div()
                    .id("add-plan")
                    .max_h(px(360.))
                    .overflow_y_scroll()
                    .map(|d| match plan {
                        Plan::Mods(p) => d.child(plan_panel(p, cx)),
                        Plan::Packs(p) => d.child(pack_plan_panel(p, cx)),
                    }),
            )
            .when(plan.len() == 0, |d| {
                d.child(
                    div()
                        .text_sm()
                        .text_color(theme.muted_foreground)
                        .child(s::NOTHING_TO_INSTALL),
                )
            })
            .when(busy, |d| {
                d.child(
                    div()
                        .text_xs()
                        .text_color(theme.warning)
                        .child(s::MODS_LOCKED),
                )
            })
            .child(
                h_flex()
                    .gap_2()
                    .justify_end()
                    .child(
                        Button::new("back-to-version")
                            .ghost()
                            .icon(Icon::new(IconName::ChevronLeft))
                            .label(s::BACK)
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.plan = None;
                                cx.notify();
                            })),
                    )
                    .child(
                        Button::new("install-plan")
                            .primary()
                            .icon(Icon::new(IconName::Download))
                            .label(match plan {
                                Plan::Mods(p) => s::install_n_mods(p.mods.len()),
                                Plan::Packs(p) => s::install_n_packs(p.packs.len()),
                            })
                            .disabled(plan.len() == 0 || busy)
                            .on_click(cx.listener(|this, _, window, cx| this.install(window, cx))),
                    ),
            )
    }
}

impl Render for AddView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let results = project_details::list_height(window);
        let is_searching = !self.reviewing && self.plan.is_none();
        if is_searching && !self.searching {
            self.details
                .update(cx, |d, cx| d.follow(&self.results, window, cx));
        }
        let mut body = v_flex().gap_3();
        if let Some(plan) = &self.plan {
            body = body.child(self.render_plan(plan, cx));
        } else if self.reviewing {
            body = body.child(self.render_selection(cx));
        } else {
            let source = self.source;
            body = body
                .child(
                    h_flex()
                        .gap_2()
                        .child(
                            ButtonGroup::new("mod-source")
                                .small()
                                .child(
                                    Button::new("src-modrinth")
                                        .label(ModSource::Modrinth.name())
                                        .selected(source == ModSource::Modrinth),
                                )
                                .child(
                                    Button::new("src-curseforge")
                                        .label(ModSource::CurseForge.name())
                                        .selected(source == ModSource::CurseForge),
                                )
                                .on_click(cx.listener(|this, sel: &Vec<usize>, _, cx| {
                                    if let Some(i) = sel.first() {
                                        this.set_source(ModSource::ALL[*i], cx);
                                    }
                                })),
                        )
                        .child(div().flex_1().child(Input::new(&self.query).small()))
                        .child(
                            Button::new("search-mods")
                                .small()
                                .primary()
                                .icon(Icon::new(IconName::Search))
                                .label(s::SEARCH)
                                .loading(self.searching)
                                .disabled(self.searching)
                                .on_click(cx.listener(|this, _, _, cx| this.search(false, cx))),
                        ),
                )
                .when(matches!(self.what, Adding::Packs(_)), |d| {
                    d.child(
                        Checkbox::new("any-version")
                            .label(s::ANY_MINECRAFT_VERSION)
                            .checked(self.any_version)
                            .on_click(cx.listener(|this, checked: &bool, window, cx| {
                                this.any_version = *checked;
                                this.search(false, cx);
                                if this.collect.is_none() {
                                    this.reload_versions(window, cx);
                                }
                            })),
                    )
                })
                .child(self.render_results(results, cx));
        }
        if let Some(problem) = &self.problem {
            body = body.child(problem_panel("add-mods", problem, Some(&self.profile), cx));
        }
        let shown = self.details.read(cx).shown().cloned();
        let action = shown.map(|p| self.render_action(usize::MAX, &p, cx));
        with_details(body.into_any_element(), &self.details, action, window, cx)
    }
}
