//! Choosing a modpack: search Modrinth or CurseForge for one, or take a
//! file. For a new profile, for a profile that gets the pack besides its
//! mods, and for a template.

use std::path::PathBuf;

use ferrite_app::Problem;
use ferrite_launcher::{
    ImportPlan, LauncherError, LeftOutReason, ModLoader, ModSource, ModVersion, ModpackQuery,
    PackInfo, PackRuns, PackSource, PageOf, Profile, Project, SearchPage, Target,
};
use gpui::{
    AnyElement, App, AppContext as _, Context, Entity, EventEmitter, InteractiveElement as _,
    IntoElement, ParentElement as _, PathPromptOptions, Pixels, Render, SharedString,
    StatefulInteractiveElement as _, Styled as _, Window, div, prelude::FluentBuilder as _, px,
};
use gpui_component::button::{Button, ButtonGroup, ButtonVariants as _};
use gpui_component::input::{Input, InputEvent, InputState};
use gpui_component::notification::Notification;
use gpui_component::select::{Select, SelectEvent, SelectState};
use gpui_component::{
    ActiveTheme as _, Disableable as _, Icon, IndexPath, Selectable as _, Sizable as _,
    StyledExt as _, WindowExt as _, h_flex, v_flex,
};

use gpui_kit_assets::IconName;

use super::add_dialog::project_row;
use super::problem::problem_panel;
use super::project_details::{DetailsPanel, list_height, with_details};
use crate::background;
use crate::state::AppState;
use crate::strings as s;
use crate::widgets::help;

const PAGE: u32 = 20;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum From {
    Site(ModSource),
    File,
}

/// The user chose a pack. A project comes with it when it was searched for.
pub struct Picked {
    pub source: PackSource,
    pub project: Option<Project>,
}

pub struct PackPicker {
    from: From,
    /// Only packs with a version for these.
    loader: Option<ModLoader>,
    minecraft: Option<String>,
    /// A template cannot hold a file.
    files: bool,
    /// Packs that are there already.
    present: Vec<(ModSource, String)>,
    present_label: &'static str,
    query: Entity<InputState>,
    path: Entity<InputState>,
    results: Vec<Project>,
    total: Option<u64>,
    searching: bool,
    /// Which search is the newest: the answers of others come too late.
    search_number: usize,
    problem: Option<Problem>,
    /// The chosen pack is being read.
    reading: bool,
    details: Entity<DetailsPanel>,
}

impl EventEmitter<Picked> for PackPicker {}

impl PackPicker {
    pub fn new(
        loader: Option<ModLoader>,
        minecraft: Option<String>,
        files: bool,
        present: Vec<(ModSource, String)>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let query =
            cx.new(|cx| InputState::new(window, cx).placeholder(s::SEARCH_MODPACKS_PLACEHOLDER));
        crate::widgets::on_enter(&query, window, cx, |this, _, cx| this.search(false, cx));
        let path = cx.new(|cx| InputState::new(window, cx).placeholder(s::PACK_FILE_PLACEHOLDER));
        // Read pack is enabled once something is typed; Enter reads.
        cx.subscribe(&path, |this, _, e: &InputEvent, cx| match e {
            InputEvent::PressEnter { .. } => this.read_file(cx),
            _ => cx.notify(),
        })
        .detach();
        let present_label = if files { s::INSTALLED } else { s::IN_TEMPLATE };
        let mut this = Self {
            from: From::Site(ModSource::Modrinth),
            loader,
            minecraft,
            files,
            present,
            present_label,
            query,
            path,
            results: Vec::new(),
            total: None,
            searching: false,
            search_number: 0,
            problem: None,
            reading: false,
            details: cx.new(DetailsPanel::new),
        };
        cx.observe(&this.details, |_, _, cx| cx.notify()).detach();
        // An empty search lists the most popular ones.
        this.search(false, cx);
        this
    }

    pub fn focus(&self, window: &mut Window, cx: &mut Context<Self>) {
        let field = match self.from {
            From::Site(_) => &self.query,
            From::File => &self.path,
        };
        field.update(cx, |f, cx| f.focus(window, cx));
    }

    /// The packs to mark as there already.
    pub fn set_present(&mut self, present: Vec<(ModSource, String)>, cx: &mut Context<Self>) {
        self.present = present;
        cx.notify();
    }

    pub fn set_reading(&mut self, reading: bool, cx: &mut Context<Self>) {
        self.reading = reading;
        cx.notify();
    }

    /// The results show again after a look at a pack.
    pub fn came_back(&self, cx: &mut Context<Self>) {
        self.details.update(cx, |d, cx| d.scroll_to_top(cx));
    }

    /// Take the pack in the file at `path`.
    pub fn take_file(&mut self, path: PathBuf, window: &mut Window, cx: &mut Context<Self>) {
        self.from = From::File;
        self.path.update(cx, |p, cx| {
            p.set_value(path.display().to_string(), window, cx)
        });
        self.read_file(cx);
    }

    #[cfg(test)]
    pub fn has_results(&self) -> bool {
        !self.results.is_empty()
    }

    #[cfg(test)]
    pub fn typed(&self, cx: &App) -> String {
        let field = match self.from {
            From::Site(_) => &self.query,
            From::File => &self.path,
        };
        field.read(cx).value().to_string()
    }

    /// What the found packs are about; `None` while a file is chosen.
    pub fn details(&self) -> Option<&Entity<DetailsPanel>> {
        matches!(self.from, From::Site(_)).then_some(&self.details)
    }

    fn typed_path(&self, cx: &App) -> Option<PathBuf> {
        let path = self.path.read(cx).value().trim().to_owned();
        (!path.is_empty()).then(|| PathBuf::from(path))
    }

    fn read_file(&mut self, cx: &mut Context<Self>) {
        if let Some(path) = self.typed_path(cx).filter(|_| !self.reading) {
            cx.emit(Picked {
                source: PackSource::File(path),
                project: None,
            });
        }
    }

    fn search(&mut self, more: bool, cx: &mut Context<Self>) {
        let From::Site(source) = self.from else {
            return;
        };
        let mut query = ModpackQuery::new(self.query.read(cx).value().trim());
        query.game_version = self.minecraft.clone();
        query.loader = self.loader;
        query.limit = PAGE;
        query.offset = if more { self.results.len() as u32 } else { 0 };
        let services = AppState::services(cx);
        let work = background::run(move || -> Result<SearchPage, LauncherError> {
            services.launcher().search_modpacks(source, &query)
        });
        self.searching = true;
        self.search_number += 1;
        let number = self.search_number;
        self.problem = None;
        cx.notify();
        cx.spawn(async move |this, cx| {
            let result = work.await;
            this.update(cx, |this, cx| {
                if this.search_number != number {
                    return;
                }
                this.searching = false;
                if !more {
                    this.results.clear();
                    this.total = None;
                }
                match result {
                    Ok(Ok(page)) => {
                        this.results.extend(page.hits);
                        this.total = page.total;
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

    fn go(&mut self, from: From, window: &mut Window, cx: &mut Context<Self>) {
        if self.from != from {
            self.from = from;
            self.results.clear();
            self.total = None;
            self.problem = None;
            self.search(false, cx);
            self.focus(window, cx);
            cx.notify();
        }
    }

    fn pick_file(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let paths = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: Some(s::WAY_MODPACK.into()),
        });
        cx.spawn_in(window, async move |this, cx| {
            let picked = paths.await;
            this.update_in(cx, |this, window, cx| match picked {
                Ok(Ok(Some(paths))) => {
                    if let Some(p) = paths.into_iter().next() {
                        this.take_file(p, window, cx);
                    }
                }
                Ok(Err(e)) => window.push_notification(
                    Notification::error(format!(
                        "{} {}",
                        s::file_picker_failed(&e.to_string()),
                        s::PACK_FILE_HELP
                    )),
                    cx,
                ),
                _ => {}
            })
            .ok();
        })
        .detach();
    }

    /// The button that chooses `p`, or that it is there already. `i` tells
    /// the buttons apart.
    fn render_action(&self, i: usize, p: &Project, cx: &mut Context<Self>) -> AnyElement {
        let is_there = |(src, id): &(ModSource, String)| *src == p.source && *id == p.id;
        if self.present.iter().any(is_there) {
            return div()
                .text_xs()
                .text_color(cx.theme().success)
                .child(self.present_label)
                .into_any_element();
        }
        let project = p.clone();
        Button::new(("choose-pack", i))
            .small()
            .outline()
            .label(s::CHOOSE_PACK)
            .disabled(self.reading)
            .on_click(cx.listener(move |this, _, _, cx| {
                // Not a click on the row around it.
                cx.stop_propagation();
                this.details.update(cx, |d, cx| {
                    d.show(&project, cx);
                    d.scroll_to_top(cx);
                });
                cx.emit(Picked {
                    source: PackSource::newest(project.source, &project.id),
                    project: Some(project.clone()),
                })
            }))
            .into_any_element()
    }

    fn render_results(
        &self,
        source: ModSource,
        height: Pixels,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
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
            let action = self.render_action(i, p, cx);
            list = list.child(project_row(
                p,
                PageOf::Modpack,
                false,
                &self.details,
                action,
                cx,
            ));
        }
        let shown = self.results.len() as u64;
        if self.total.is_some_and(|t| shown < t) {
            list = list.child(
                h_flex().justify_center().pt_1().child(
                    Button::new("more-packs")
                        .small()
                        .ghost()
                        .label(s::MORE_RESULTS)
                        .loading(self.searching)
                        .disabled(self.searching)
                        .on_click(cx.listener(|this, _, _, cx| this.search(true, cx))),
                ),
            );
        }
        let count = match self.searching && self.results.is_empty() {
            true => s::LOADING.to_owned(),
            false => s::results_count(self.total, source.name()),
        };
        v_flex().gap_1().child(help(count, cx)).child(
            div()
                .id("pack-results")
                .h(height)
                .overflow_y_scroll()
                .child(list),
        )
    }

    fn render_file(&self, cx: &mut Context<Self>) -> impl IntoElement {
        v_flex()
            .gap_3()
            .child(
                h_flex()
                    .gap_2()
                    .child(div().flex_1().child(Input::new(&self.path)))
                    .child(
                        Button::new("pick-pack")
                            .outline()
                            .label(s::CHOOSE_FILE)
                            .on_click(
                                cx.listener(|this, _, window, cx| this.pick_file(window, cx)),
                            ),
                    ),
            )
            .child(help(s::PACK_FILE_HELP, cx))
            .child(
                h_flex().justify_end().child(
                    Button::new("read-pack")
                        .primary()
                        .label(s::READ_PACK)
                        .loading(self.reading)
                        .disabled(self.reading || self.typed_path(cx).is_none())
                        .on_click(cx.listener(|this, _, _, cx| this.read_file(cx))),
                ),
            )
    }
}

impl Render for PackPicker {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let mut ways = vec![
            From::Site(ModSource::Modrinth),
            From::Site(ModSource::CurseForge),
        ];
        if self.files {
            ways.push(From::File);
        }
        let buttons = ways.iter().enumerate().map(|(i, way)| {
            let label = match way {
                From::Site(source) => source.name(),
                From::File => s::PACK_FILE,
            };
            Button::new(("pack-from", i))
                .label(label)
                .selected(*way == self.from)
        });
        let ways_shown = ButtonGroup::new("pack-from")
            .small()
            .children(buttons)
            .on_click(cx.listener(move |this, sel: &Vec<usize>, window, cx| {
                if let Some(i) = sel.first() {
                    this.go(ways[*i], window, cx);
                }
            }));
        let body = v_flex().gap_3();
        let body = match self.from {
            From::Site(source) => body
                .child(
                    h_flex()
                        .gap_2()
                        .child(ways_shown)
                        .child(div().flex_1().child(Input::new(&self.query).small()))
                        .child(
                            Button::new("search-packs")
                                .small()
                                .primary()
                                .icon(Icon::new(IconName::Search))
                                .label(s::SEARCH)
                                .loading(self.searching)
                                .disabled(self.searching)
                                .on_click(cx.listener(|this, _, _, cx| this.search(false, cx))),
                        ),
                )
                .when_some(self.problem.clone(), |d, p| {
                    d.child(problem_panel("pack-search", &p, None, cx))
                })
                .child(self.render_results(source, list_height(window), cx)),
            From::File => body
                .child(h_flex().child(ways_shown))
                .child(self.render_file(cx)),
        };
        let mut body = body.into_any_element();
        if self.details().is_some() {
            if !self.searching {
                self.details
                    .update(cx, |d, cx| d.follow(&self.results, window, cx));
            }
            let shown = self.details.read(cx).shown().cloned();
            let action = shown.map(|p| self.render_action(usize::MAX, &p, cx));
            body = with_details(body, &self.details, action, None, window, cx);
        }
        v_flex()
            .gap_3()
            .child(body)
            .when(self.reading, |d| d.child(help(s::READING_PACK, cx)))
    }
}

/// The versions of a chosen pack, to take another than the newest.
pub struct PackVersions {
    source: ModSource,
    project: String,
    versions: Vec<ModVersion>,
    select: Entity<SelectState<Vec<SharedString>>>,
}

/// Another version of the pack was chosen.
pub struct VersionPicked(pub PackSource);

impl EventEmitter<VersionPicked> for PackVersions {}

impl PackVersions {
    /// `current` is the id of the version that is shown now.
    pub fn new(
        source: ModSource,
        project: String,
        target: Option<Target>,
        current: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let select = cx.new(|cx| SelectState::new(Vec::<SharedString>::new(), None, window, cx));
        cx.subscribe(
            &select,
            |this, select, e: &SelectEvent<Vec<SharedString>>, cx| {
                let SelectEvent::Confirm(Some(_)) = e else {
                    return;
                };
                let picked = select.read(cx).selected_index(cx).map(|i| i.row);
                if let Some(v) = picked.and_then(|i| this.versions.get(i)) {
                    let source = PackSource::version(this.source, &this.project, v.id.clone());
                    cx.emit(VersionPicked(source));
                }
            },
        )
        .detach();
        let (services, id) = (AppState::services(cx), project.clone());
        let work = background::run(move || {
            services
                .launcher()
                .modpack_versions_for(source, &id, target.as_ref())
        });
        cx.spawn_in(window, async move |this, cx| {
            // Without them the newest is still there to be taken.
            let Ok(Ok(versions)) = work.await else {
                return;
            };
            this.update_in(cx, |this, window, cx| {
                let names = versions.iter().map(|v| {
                    let date = v.published.get(..10).unwrap_or(&v.published);
                    SharedString::from(format!("{} ({}, {date})", v.version_number, v.channel))
                });
                let names: Vec<SharedString> = names.collect();
                let at = versions
                    .iter()
                    .position(|v| Some(&v.id) == current.as_ref());
                this.select.update(cx, |select, cx| {
                    select.set_items(names, window, cx);
                    select.set_selected_index(at.map(IndexPath::new), window, cx);
                });
                this.versions = versions;
                cx.notify();
            })
            .ok();
        })
        .detach();
        Self {
            source,
            project,
            versions: Vec::new(),
            select,
        }
    }
}

impl Render for PackVersions {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        h_flex()
            .gap_3()
            .child(div().w(px(110.)).text_sm().child(s::PACK_VERSION))
            .child(
                div().flex_1().child(
                    Select::new(&self.select)
                        .small()
                        .disabled(self.versions.is_empty()),
                ),
            )
    }
}

/// What a pack is: its name, what it is for, and its summary.
pub fn pack_head(info: &PackInfo, cx: &App) -> impl IntoElement {
    let loader = info
        .loader
        .as_ref()
        .map_or(s::VANILLA.to_owned(), |l| l.to_string());
    v_flex()
        .child(div().text_base().font_semibold().child(info.title()))
        .child(
            h_flex()
                .gap_2()
                .text_sm()
                .text_color(cx.theme().muted_foreground)
                .child(s::pack_for(&info.minecraft, &loader))
                .when_some(info.author.clone(), |d, a| d.child(s::pack_by(&a))),
        )
        .when_some(info.summary.clone(), |d, summary| {
            d.child(div().text_sm().child(summary))
        })
}

/// What installing a pack does, a line for each thing. `place` is what it
/// is added to; without one it becomes a profile.
pub fn pack_facts(plan: &ImportPlan, place: Option<(&Profile, PackRuns)>, cx: &App) -> AnyElement {
    let new = place.is_none();
    let theme = cx.theme();
    let muted = |text: String| div().text_color(theme.muted_foreground).child(text);
    let mut facts = v_flex()
        .gap_1()
        .text_sm()
        .child(s::pack_downloads(plan.files.len(), plan.download_bytes()))
        .child(s::pack_overrides(plan.override_files));
    for (reason, why) in [
        (LeftOutReason::ServerOnly, s::LEFT_OUT_SERVER),
        (LeftOutReason::ClientOnly, s::LEFT_OUT_CLIENT),
        (LeftOutReason::Optional, s::LEFT_OUT_OPTIONAL),
        (LeftOutReason::Disabled, s::LEFT_OUT_DISABLED),
    ] {
        let of = plan.left_out.iter().filter(|l| l.reason == reason);
        let of: Vec<_> = of.collect();
        if of.len() > 4 {
            facts = facts.child(muted(s::left_out_many(of.len(), why)));
        } else {
            facts = facts.children(of.iter().map(|l| muted(s::left_out(&l.what, why))));
        }
    }
    if let Some(mb) = plan.recommended_ram_mb {
        let launcher = AppState::services(cx).launcher();
        facts = facts.child(match place {
            None => s::recommended_memory(mb, launcher.memory_for_pack(mb)),
            Some((profile, runs)) => {
                let now = launcher.memory_now(profile, runs);
                s::recommended_memory_add(mb, now, runs == PackRuns::Server)
            }
        });
    }
    if !plan.blocked.is_empty() {
        let text = match new {
            true => s::blocked_files(plan.blocked.len()),
            false => s::blocked_files_add(plan.blocked.len()),
        };
        facts = facts.child(div().text_color(theme.warning).child(text));
    }
    for n in &plan.notes {
        facts = facts.child(div().text_color(theme.warning).child(n.clone()));
    }
    facts.into_any_element()
}
