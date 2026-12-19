//! The Add mods dialog: search a source, choose a mod and its version,
//! review the plan with its dependencies, then install it as a job.

use ferrite_app::Problem;
use ferrite_launcher::{
    Channel, InstallPlan, InstallRequest, LauncherError, ModSource, ModVersion, Profile, Project,
    SearchPage,
};
use gpui::{
    App, AppContext as _, Context, Entity, InteractiveElement as _, IntoElement,
    ParentElement as _, Render, SharedString, StatefulInteractiveElement as _, Styled as _,
    WeakEntity, Window, div, prelude::FluentBuilder as _, px,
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

use super::mods_tab::{ModsTab, plan_panel, start_apply};
use super::problem::problem_panel;
use crate::background;
use crate::state::AppState;
use crate::strings as s;

const PAGE: u32 = 20;

pub fn open(profile: &Profile, tab: WeakEntity<ModsTab>, window: &mut Window, cx: &mut App) {
    let view = cx.new(|cx| AddModsView::new(profile, tab, window, cx));
    window.open_dialog(cx, move |d, _, _| {
        d.title(s::ADD_MODS).w(px(680.)).child(view.clone())
    });
}

struct Chosen {
    project: Project,
    /// Compatible versions, newest first; `None` while loading.
    versions: Option<Vec<ModVersion>>,
}

pub struct AddModsView {
    profile: Profile,
    tab: WeakEntity<ModsTab>,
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
    dependencies: bool,
    plan: Option<InstallPlan>,
    planning: bool,
    problem: Option<Problem>,
}

impl AddModsView {
    fn new(
        profile: &Profile,
        tab: WeakEntity<ModsTab>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let query =
            cx.new(|cx| InputState::new(window, cx).placeholder(s::SEARCH_MODS_PLACEHOLDER));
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
            tab,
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
            plan: None,
            planning: false,
            problem: None,
        };
        // An empty search lists the most popular mods that fit.
        this.search(false, cx);
        this
    }

    fn search(&mut self, more: bool, cx: &mut Context<Self>) {
        let text = self.query.read(cx).value().trim().to_owned();
        let offset = if more { self.results.len() as u32 } else { 0 };
        let (services, profile, source) =
            (AppState::services(cx), self.profile.clone(), self.source);
        type Found = (SearchPage, Vec<(ModSource, String)>);
        let work = background::run(move || -> Result<Found, LauncherError> {
            let mods = services.launcher_for(&profile).mods(&profile)?;
            let page = mods.search(source, &text, PAGE, offset)?;
            let installed = mods
                .manifest()?
                .mods
                .into_iter()
                .map(|m| (m.source, m.project_id))
                .collect();
            Ok((page, installed))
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
        let (source, id) = (project.source, project.id.clone());
        let work = background::run(move || -> Result<Vec<ModVersion>, LauncherError> {
            let mods = services.launcher_for(&profile).mods(&profile)?;
            Ok(mods.versions(source, &id)?.1)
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
        let request = InstallRequest {
            source: chosen.project.source,
            project: chosen.project.id.clone(),
            version: picked,
            channel: if self.allow_beta {
                Channel::Alpha
            } else {
                Channel::Release
            },
            dependencies: self.dependencies,
        };
        let (services, profile) = (AppState::services(cx), self.profile.clone());
        let work = background::run(move || -> Result<InstallPlan, LauncherError> {
            let mods = services.launcher_for(&profile).mods(&profile)?;
            Ok(mods.plan_install(&request)?)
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
        start_apply(&self.profile, plan, cx);
        self.tab.update(cx, |_, cx| cx.notify()).ok();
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
        v_flex()
            .gap_3()
            .child(
                v_flex()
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
            .child(
                Checkbox::new("with-deps")
                    .label(s::WITH_DEPENDENCIES)
                    .checked(self.dependencies)
                    .on_click(cx.listener(|this, checked: &bool, _, cx| {
                        this.dependencies = *checked;
                        cx.notify();
                    })),
            )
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

    fn render_plan(&self, plan: &InstallPlan, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme().clone();
        let busy = AppState::get(cx)
            .jobs
            .read(cx)
            .profile_busy(&self.profile.id, cx);
        v_flex()
            .gap_3()
            .child(div().text_sm().font_medium().child(s::PLAN_INTRO))
            .child(
                div()
                    .id("mod-plan")
                    .max_h(px(360.))
                    .overflow_y_scroll()
                    .child(plan_panel(plan, cx)),
            )
            .when(plan.is_empty(), |d| {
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
                        Button::new("install-mods")
                            .primary()
                            .icon(Icon::new(IconName::Download))
                            .label(s::install_n_mods(plan.mods.len()))
                            .disabled(plan.is_empty() || busy)
                            .on_click(cx.listener(|this, _, window, cx| this.install(window, cx))),
                    ),
            )
    }
}

impl Render for AddModsView {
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
                .child(self.render_results(cx));
        }
        if let Some(problem) = &self.problem {
            body = body.child(problem_panel("add-mods", problem, Some(&self.profile), cx));
        }
        body
    }
}
