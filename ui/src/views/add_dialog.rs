//! The Add mods / resource packs / shader packs dialog: search a source,
//! choose a project and its version, review the plan (with dependencies
//! for mods), then install it as a job.

use ferrite_app::Problem;
use ferrite_launcher::{
    Channel, InstallPlan, InstallRequest, LauncherError, ModSource, ModVersion, PackAddRequest,
    PackKind, PackPlan, Profile, Project, SearchPage,
};
use gpui::{
    App, AppContext as _, Context, Entity, InteractiveElement as _, IntoElement,
    ParentElement as _, Render, SharedString, StatefulInteractiveElement as _, Styled as _, Window,
    div, prelude::FluentBuilder as _, px,
};
use gpui_component::button::{Button, ButtonGroup, ButtonVariants as _};
use gpui_component::checkbox::Checkbox;
use gpui_component::input::{Input, InputEvent, InputState};
use gpui_component::select::{Select, SelectState};
use gpui_component::{
    ActiveTheme as _, Disableable as _, Icon, IndexPath, Selectable as _, Sizable as _,
    StyledExt as _, WindowExt as _, h_flex, v_flex,
};
use gpui_kit_assets::IconName;

use super::mods_tab::{plan_panel, start_apply};
use super::packs_tab::{pack_plan_panel, start_pack_apply};
use super::problem::problem_panel;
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
}

impl Adding {
    fn title(self) -> &'static str {
        match self {
            Adding::Mods => s::ADD_MODS,
            Adding::Packs(PackKind::ResourcePack) => s::ADD_RESOURCE_PACKS,
            Adding::Packs(PackKind::Shader) => s::ADD_SHADER_PACKS,
        }
    }

    fn placeholder(self) -> &'static str {
        match self {
            Adding::Mods => s::SEARCH_MODS_PLACEHOLDER,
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
    let view = cx.new(|cx| AddView::new(profile, what, window, cx));
    window.open_dialog(cx, move |d, _, _| {
        d.title(what.title()).w(px(680.)).child(view.clone())
    });
}

struct Chosen {
    project: Project,
    /// Compatible versions, newest first; `None` while loading.
    versions: Option<Vec<ModVersion>>,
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
    chosen: Option<Chosen>,
    version: Entity<SelectState<Vec<SharedString>>>,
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
}

impl AddView {
    fn new(profile: &Profile, what: Adding, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let query = cx.new(|cx| InputState::new(window, cx).placeholder(what.placeholder()));
        query.update(cx, |q, cx| q.focus(window, cx));
        cx.subscribe_in(&query, window, |this, _, e: &InputEvent, _, cx| {
            if let InputEvent::PressEnter { .. } = e {
                this.search(false, cx);
            }
        })
        .detach();
        let version = cx.new(|cx| SelectState::new(Vec::<SharedString>::new(), None, window, cx));
        let mut this = Self {
            profile: profile.clone(),
            what,
            source: ModSource::Modrinth,
            query,
            results: Vec::new(),
            total: None,
            installed: Vec::new(),
            searching: false,
            chosen: None,
            version,
            allow_beta: false,
            dependencies: true,
            any_version: false,
            switch_on: true,
            plan: None,
            planning: false,
            problem: None,
        };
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
                Adding::Mods => {
                    let mods = launcher.mods(&profile)?;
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
        if !more {
            self.chosen = None;
            self.plan = None;
        }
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
                        this.installed = installed;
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

    fn choose(&mut self, project: Project, window: &mut Window, cx: &mut Context<Self>) {
        let (services, profile) = (AppState::services(cx), self.profile.clone());
        let (source, id, what, any) = (
            project.source,
            project.id.clone(),
            self.what,
            self.any_version,
        );
        let work = background::run(move || -> Result<Vec<ModVersion>, LauncherError> {
            let launcher = services.launcher_for(&profile);
            match what {
                Adding::Mods => Ok(launcher.mods(&profile)?.versions(source, &id)?.1),
                Adding::Packs(kind) => Ok(launcher
                    .packs(&profile)?
                    .versions(kind, source, &id, any)?
                    .1),
            }
        });
        self.chosen = Some(Chosen {
            project,
            versions: None,
        });
        self.plan = None;
        self.problem = None;
        self.version
            .update(cx, |v, cx| v.set_items(Vec::new(), window, cx));
        cx.notify();
        cx.spawn_in(window, async move |this, cx| {
            let result = work.await;
            this.update_in(cx, |this, window, cx| {
                match result {
                    Ok(Ok(versions)) => {
                        let mut items = vec![SharedString::from(s::NEWEST_FITTING)];
                        items.extend(versions.iter().map(|v| {
                            let date = v.published.get(..10).unwrap_or(&v.published);
                            SharedString::from(format!(
                                "{} ({}, {date})",
                                v.version_number, v.channel
                            ))
                        }));
                        this.version.update(cx, |state, cx| {
                            state.set_items(items, window, cx);
                            state.set_selected_index(Some(IndexPath::new(0)), window, cx);
                        });
                        if let Some(c) = &mut this.chosen {
                            c.versions = Some(versions);
                        }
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

    fn review(&mut self, cx: &mut Context<Self>) {
        let Some(chosen) = &self.chosen else {
            return;
        };
        let picked = self
            .version
            .read(cx)
            .selected_index(cx)
            .map(|i| i.row)
            .filter(|row| *row > 0)
            .and_then(|row| chosen.versions.as_ref()?.get(row - 1))
            .map(|v| v.id.clone());
        let channel = if self.allow_beta {
            Channel::Alpha
        } else {
            Channel::Release
        };
        let (source, project) = (chosen.project.source, chosen.project.id.clone());
        let (what, dependencies, any_version) = (self.what, self.dependencies, self.any_version);
        let (services, profile) = (AppState::services(cx), self.profile.clone());
        let work = background::run(move || -> Result<Plan, LauncherError> {
            let launcher = services.launcher_for(&profile);
            match what {
                Adding::Mods => {
                    let request = InstallRequest {
                        source,
                        project,
                        version: picked,
                        channel,
                        dependencies,
                    };
                    Ok(Plan::Mods(launcher.mods(&profile)?.plan_install(&request)?))
                }
                Adding::Packs(kind) => {
                    let request = PackAddRequest {
                        kind,
                        source,
                        project,
                        version: picked,
                        channel,
                        any_version,
                    };
                    Ok(Plan::Packs(launcher.packs(&profile)?.plan_add(&request)?))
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
            (Plan::Mods(plan), _) => {
                start_apply(&self.profile, plan, cx);
            }
            (Plan::Packs(plan), Adding::Packs(kind)) => {
                start_pack_apply(&self.profile, kind, plan, self.switch_on, cx);
            }
            (Plan::Packs(_), Adding::Mods) => {}
        }
        window.close_dialog(cx);
    }

    fn render_results(&self, cx: &mut Context<Self>) -> impl IntoElement {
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
            let installed = self
                .installed
                .iter()
                .any(|(src, id)| *src == p.source && *id == p.id);
            let mut meta = vec![s::downloads(p.downloads)];
            if let Some(a) = &p.author {
                meta.insert(0, s::by_author(a));
            }
            let project = p.clone();
            let icon = IconRequest::from_url(p.icon_url.as_deref());
            let icon = project_icon(icon.as_ref(), &p.title, px(40.), cx);
            let action = if installed {
                div()
                    .text_xs()
                    .text_color(theme.success)
                    .child(s::INSTALLED)
                    .into_any_element()
            } else {
                Button::new(SharedString::from(format!("choose-{i}")))
                    .small()
                    .outline()
                    .label(s::CHOOSE)
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.choose(project.clone(), window, cx)
                    }))
                    .into_any_element()
            };
            list = list.child(
                h_flex()
                    .gap_3()
                    .px_2()
                    .py_1p5()
                    .rounded(theme.radius)
                    .hover(|d| d.bg(theme.secondary))
                    .child(icon)
                    .child(
                        v_flex()
                            .flex_1()
                            .min_w_0()
                            .child(
                                h_flex()
                                    .gap_2()
                                    .child(div().text_sm().font_medium().child(p.title.clone()))
                                    .child(
                                        div()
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
                    .child(action),
            );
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
                    .h(px(340.))
                    .overflow_y_scroll()
                    .child(list),
            )
    }

    fn render_chosen(&self, chosen: &Chosen, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme().clone();
        let loading = chosen.versions.is_none();
        let none_fit = chosen.versions.as_ref().is_some_and(|v| v.is_empty());
        let icon = IconRequest::from_url(chosen.project.icon_url.as_deref());
        let icon = project_icon(icon.as_ref(), &chosen.project.title, px(48.), cx);
        v_flex()
            .gap_3()
            .child(
                h_flex().gap_3().items_start().child(icon).child(
                    v_flex()
                        .flex_1()
                        .min_w_0()
                        .child(
                            div()
                                .text_base()
                                .font_semibold()
                                .child(chosen.project.title.clone()),
                        )
                        .child(
                            div()
                                .text_sm()
                                .text_color(theme.muted_foreground)
                                .child(chosen.project.summary.clone()),
                        ),
                ),
            )
            .child(
                h_flex()
                    .gap_3()
                    .child(div().w(px(80.)).text_sm().child(s::COL_VERSION))
                    .child(
                        div()
                            .w(px(320.))
                            .child(Select::new(&self.version).disabled(loading)),
                    )
                    .when(loading, |d| {
                        d.child(
                            div()
                                .text_xs()
                                .text_color(theme.muted_foreground)
                                .child(s::LOADING),
                        )
                    }),
            )
            .when(none_fit, |d| {
                d.child(
                    div()
                        .text_sm()
                        .text_color(theme.warning)
                        .child(s::no_fitting_version(&chosen.project.title)),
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
                Adding::Mods => d.child(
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
                        .label(match kind {
                            PackKind::ResourcePack => s::SWITCH_ON_AFTER,
                            PackKind::Shader => s::USE_AFTER,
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
                                this.chosen = None;
                                this.problem = None;
                                cx.notify();
                            })),
                    )
                    .child(
                        Button::new("review-plan")
                            .primary()
                            .label(s::REVIEW)
                            .loading(self.planning)
                            .disabled(loading || self.planning)
                            .on_click(cx.listener(|this, _, _, cx| this.review(cx))),
                    ),
            )
    }

    fn render_plan(&self, plan: &Plan, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme().clone();
        let busy = AppState::get(cx)
            .jobs
            .read(cx)
            .profile_busy(&self.profile.id, cx);
        v_flex()
            .gap_3()
            .child(div().text_sm().font_medium().child(match self.what {
                Adding::Mods => s::PLAN_INTRO,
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
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let mut body = v_flex().gap_3();
        if let Some(plan) = &self.plan {
            body = body.child(self.render_plan(plan, cx));
        } else if let Some(chosen) = &self.chosen {
            body = body.child(self.render_chosen(chosen, cx));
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
                            .on_click(cx.listener(|this, checked: &bool, _, cx| {
                                this.any_version = *checked;
                                this.search(false, cx);
                            })),
                    )
                })
                .child(self.render_results(cx));
        }
        if let Some(problem) = &self.problem {
            body = body.child(problem_panel("add-mods", problem, Some(&self.profile), cx));
        }
        body
    }
}
