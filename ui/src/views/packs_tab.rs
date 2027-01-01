//! The Resource packs and Shaders tabs: packs with on/off and order (or
//! the shader pack in use), adding, updates, removing, and the shader mod
//! that shader packs need.

use std::path::PathBuf;

use ferrite_app::Problem;
use ferrite_app::flows::packs::{self, PackList, PackRow};
use ferrite_launcher::{
    LauncherError, PackKind, PackPlan, PacksError, PageOf, Profile, ShaderModPlan,
};
use ferrite_net::download::Progress;
use gpui::{
    App, Context, Entity, InteractiveElement as _, IntoElement, ParentElement as _,
    PathPromptOptions, Render, SharedString, Styled as _, WeakEntity, Window, div,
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

use super::add_dialog::{self, Adding};
use super::carry::{self, Carried, CopyOf, Picture};
use super::menu;
use super::mods_tab::{plan_panel, start_apply};
use super::problem::problem_panel;
use crate::background;
use crate::icons::IconRequest;
use crate::mod_icons::{Line, ModIcon, ModsOf, lines_panel};
use crate::models::downloads::FilesPlaced;
use crate::models::jobs::{Job, JobKind, JobSpec, JobState, Reporter};
use crate::state::AppState;
use crate::strings as s;
use crate::widgets::{Filter, has_words, help, nothing_matches, project_icon};

/// Download and install `plan` into `profile`, as a job; with `switch_on`
/// the new packs are switched on (the first one on top).
pub fn start_pack_apply(
    profile: &Profile,
    kind: PackKind,
    plan: PackPlan,
    switch_on: bool,
    cx: &mut App,
) -> Entity<Job> {
    let services = AppState::services(cx);
    let profile = profile.clone();
    let spec = JobSpec {
        kind: JobKind::Packs,
        title: s::job_packs(&profile.name),
        profile: Some(profile.id.clone()),
        stop: None,
    };
    AppState::jobs(cx).update(cx, |jobs, cx| {
        jobs.start(
            spec,
            move |r: &Reporter<Progress>| -> Result<usize, LauncherError> {
                let launcher = services.launcher_for(&profile);
                let files = packs::apply(&launcher, &profile, &plan, &r.cancel, &|p| {
                    r.emit(p.clone())
                })?;
                if switch_on {
                    let picked: Vec<String> = match kind {
                        PackKind::ResourcePack => files.clone(),
                        PackKind::Shader => files.iter().take(1).cloned().collect(),
                    };
                    for f in picked.iter().rev() {
                        launcher.enable_pack(&profile, kind, f)?;
                    }
                }
                Ok(files.len())
            },
            |job, p| job.progress.download(s::DOWNLOADING_PACKS, &p),
            |job, result, _| match result {
                Ok(n) => {
                    job.notes.push(s::packs_installed(n));
                    JobState::Succeeded
                }
                Err(LauncherError::Packs(PacksError::Download(
                    ferrite_net::download::DownloadError::Cancelled,
                ))) => JobState::Cancelled,
                Err(e) => JobState::Failed(Problem::from_error(&e)),
            },
            cx,
        )
    })
}

/// The lines of a pack plan.
pub fn pack_plan_panel(plan: &PackPlan, cx: &App) -> impl IntoElement + use<> {
    let mut lines = Vec::new();
    for p in &plan.packs {
        let (title, to) = (&p.project.title, &p.version.version_number);
        let mut text = match &p.replaces {
            Some(old) if old.version_id != p.version.id => {
                s::plan_update(title, &old.version_number, to)
            }
            Some(_) => s::plan_reinstall(title, to),
            None => s::plan_add(title, to),
        };
        if p.version.file.url.is_none() {
            text = format!("{text} ({})", s::MANUAL_DOWNLOAD_ONLY);
        }
        let icon = ModIcon::from_url(title, p.project.icon_url.as_deref());
        lines.push(Line::new(icon, text));
    }
    for p in &plan.unchanged {
        let icon = ModIcon::from_url(&p.title, p.icon_url.as_deref());
        let text = s::already_installed(&p.title, &p.version_number);
        lines.push(Line::new(icon, text));
    }
    lines_panel(lines, cx)
}

pub struct PacksTab {
    id: String,
    kind: PackKind,
    list: Option<PackList>,
    dir: Option<PathBuf>,
    loading: bool,
    problem: Option<Problem>,
    filter: Filter,
    updates: Option<(PackPlan, Vec<String>)>,
    checking_updates: bool,
    shader_plan: Option<ShaderModPlan>,
    planning_shader: bool,
    /// A setting change or removal is being written.
    changing: bool,
    /// A packs or mods job of this profile was running at the last look.
    job_running: bool,
}

impl PacksTab {
    pub fn new(
        profile: &Profile,
        kind: PackKind,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let state = AppState::get(cx);
        let (profiles, jobs) = (state.profiles.clone(), state.jobs.clone());
        let mut version = profile.version.clone();
        cx.observe(&profiles, move |this, _, cx| {
            // Packs are picked for the Minecraft version.
            if let Some(p) = this.profile(cx)
                && p.version != version
            {
                version = p.version.clone();
                this.reload(cx);
            }
            cx.notify();
        })
        .detach();
        cx.observe(&jobs, |this, jobs, cx| {
            let running = jobs.read(cx).running(cx).any(|j| {
                let j = j.read(cx);
                matches!(
                    j.kind,
                    JobKind::Packs | JobKind::Files | JobKind::Mods | JobKind::History
                ) && j.profile.as_deref() == Some(this.id.as_str())
            });
            if this.job_running && !running {
                this.reload(cx);
            }
            this.job_running = running;
            cx.notify();
        })
        .detach();
        // Files of the profile's modpack may arrive at any time.
        cx.subscribe(
            &AppState::downloads(cx),
            |this, _, placed: &FilesPlaced, cx| {
                if placed.profile == this.id {
                    this.reload(cx);
                }
            },
        )
        .detach();
        let mut this = Self {
            id: profile.id.clone(),
            kind,
            list: None,
            dir: None,
            loading: false,
            problem: None,
            filter: Filter::new(
                match kind {
                    PackKind::ResourcePack => s::RESOURCE_PACKS_WORD,
                    PackKind::Shader => s::SHADER_PACKS_WORD,
                },
                window,
                cx,
            ),
            updates: None,
            checking_updates: false,
            shader_plan: None,
            planning_shader: false,
            changing: false,
            job_running: false,
        };
        this.reload(cx);
        this
    }

    fn profile(&self, cx: &App) -> Option<Profile> {
        AppState::get(cx).profiles.read(cx).get(&self.id).cloned()
    }

    fn busy(&self, cx: &App) -> bool {
        self.changing || AppState::get(cx).jobs.read(cx).profile_busy(&self.id, cx)
    }

    pub fn reload(&mut self, cx: &mut Context<Self>) {
        let Some(profile) = self.profile(cx) else {
            return;
        };
        let (services, kind) = (AppState::services(cx), self.kind);
        let work = background::run(move || -> Result<(PackList, PathBuf), LauncherError> {
            let launcher = services.launcher_for(&profile);
            let dir = launcher.packs(&profile)?.dir(kind);
            Ok((packs::list(&launcher, &profile, kind)?, dir))
        });
        self.loading = true;
        cx.notify();
        cx.spawn(async move |this, cx| {
            let result = work.await;
            this.update(cx, |this, cx| {
                this.loading = false;
                match result {
                    Ok(Ok((list, dir))) => {
                        this.list = Some(list);
                        this.dir = Some(dir);
                        this.problem = None;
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

    /// Run a quick change (switch, order, removal) off the UI thread, then
    /// read the list again. `done` says what happened, if anything.
    fn change(
        &mut self,
        work: impl FnOnce(
            &ferrite_launcher::Launcher,
            &Profile,
        ) -> Result<Option<String>, LauncherError>
        + Send
        + 'static,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(profile) = self.profile(cx) else {
            return;
        };
        let services = AppState::services(cx);
        let task = background::run(move || work(&services.launcher_for(&profile), &profile));
        self.changing = true;
        self.problem = None;
        cx.notify();
        cx.spawn_in(window, async move |this, cx| {
            let result = task.await;
            this.update_in(cx, |this, window, cx| {
                this.changing = false;
                match result {
                    Ok(Ok(Some(text))) => window.push_notification(Notification::success(text), cx),
                    Ok(Ok(None)) => {}
                    Ok(Err(e)) => this.problem = Some(Problem::from_error(&e)),
                    Err(e) => this.problem = Some(Problem::new(e)),
                }
                this.reload(cx);
            })
            .ok();
        })
        .detach();
    }

    fn switch(&mut self, name: &str, on: bool, window: &mut Window, cx: &mut Context<Self>) {
        if self.busy(cx) {
            return;
        }
        let (name, kind) = (name.to_owned(), self.kind);
        self.change(
            move |l, p| {
                if on {
                    l.enable_pack(p, kind, &name)?;
                } else {
                    l.disable_pack(p, kind, Some(&name))?;
                }
                Ok(None)
            },
            window,
            cx,
        );
    }

    /// Move an enabled resource pack one place up (`-1`) or down (`1`).
    fn shift(&mut self, name: &str, by: isize, window: &mut Window, cx: &mut Context<Self>) {
        let Some(list) = &self.list else { return };
        let mut order = list.enabled.clone();
        let Some(i) = order.iter().position(|n| n == name) else {
            return;
        };
        let j = i as isize + by;
        if j < 0 || j as usize >= order.len() {
            return;
        }
        order.swap(i, j as usize);
        self.change(
            move |l, p| {
                packs::set_order(l, p, &order)?;
                Ok(None)
            },
            window,
            cx,
        );
    }

    /// The names of the resource packs that are on and there, in their
    /// order.
    fn in_order(&self) -> Vec<String> {
        let Some(list) = &self.list else {
            return Vec::new();
        };
        let there = |n: &&String| list.rows.iter().any(|r| r.name == **n);
        list.enabled.iter().filter(there).cloned().collect()
    }

    /// Put the resource pack `name` at the place `to` of those that are on.
    /// One that is off is switched on there.
    fn put(&mut self, name: &str, to: usize, window: &mut Window, cx: &mut Context<Self>) {
        if self.busy(cx) {
            return;
        }
        let mut order = self.in_order();
        order.retain(|n| n != name);
        order.insert(to.min(order.len()), name.to_owned());
        self.change(
            move |l, p| {
                packs::set_order(l, p, &order)?;
                Ok(None)
            },
            window,
            cx,
        );
    }

    fn check_updates(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(profile) = self.profile(cx) else {
            return;
        };
        let (services, kind) = (AppState::services(cx), self.kind);
        let work = background::run(
            move || -> Result<(Option<PackPlan>, Vec<String>), Problem> {
                let p = services
                    .launcher_for(&profile)
                    .packs(&profile)
                    .map_err(|e| Problem::from_error(&e))?;
                let (check, plan) =
                    packs::updates(&p, kind, &[]).map_err(|e| Problem::from_error(&e))?;
                let notes = check
                    .no_fit
                    .iter()
                    .map(|n| s::no_fit_yet(&n.title, p.game_version()))
                    .collect();
                Ok((plan, notes))
            },
        );
        self.checking_updates = true;
        self.updates = None;
        self.problem = None;
        cx.notify();
        cx.spawn_in(window, async move |this, cx| {
            let result = work.await;
            this.update_in(cx, |this, window, cx| {
                this.checking_updates = false;
                match result {
                    Ok(Ok((Some(plan), notes))) => this.updates = Some((plan, notes)),
                    Ok(Ok((None, notes))) => {
                        window
                            .push_notification(Notification::success(s::ALL_PACKS_UP_TO_DATE), cx);
                        for n in notes {
                            window.push_notification(Notification::info(n), cx);
                        }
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

    fn add_file(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let paths = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: Some(s::ADD_FROM_FILE.into()),
        });
        cx.spawn_in(window, async move |this, cx| {
            let picked = paths.await;
            this.update_in(cx, |this, window, cx| match picked {
                Ok(Ok(Some(paths))) => this.add_paths(paths, window, cx),
                Ok(Ok(None)) => {}
                Ok(Err(e)) => window.push_notification(
                    Notification::error(s::file_picker_failed_drop(&e.to_string())),
                    cx,
                ),
                Err(_) => {}
            })
            .ok();
        })
        .detach();
    }

    /// Copy `.zip` files that were picked into the pack folder and
    /// switch them on.
    fn add_paths(&mut self, paths: Vec<PathBuf>, window: &mut Window, cx: &mut Context<Self>) {
        if paths.is_empty() || self.busy(cx) {
            return;
        }
        let kind = self.kind;
        self.change(
            move |l, p| {
                let packs = l.packs(p)?;
                let mut lines = Vec::new();
                for path in &paths {
                    let added = packs.add_local(kind, path)?;
                    l.enable_pack(p, kind, &added.file_name)?;
                    lines.push(match added.warning {
                        Some(w) => format!("{} {w}", s::pack_copied(&added.file_name)),
                        None => s::pack_copied(&added.file_name),
                    });
                }
                Ok(Some(lines.join("\n")))
            },
            window,
            cx,
        );
    }

    fn plan_shader_mod(&mut self, cx: &mut Context<Self>) {
        let Some(profile) = self.profile(cx) else {
            return;
        };
        let services = AppState::services(cx);
        let work =
            background::run(move || services.launcher_for(&profile).plan_shader_mod(&profile));
        self.planning_shader = true;
        self.problem = None;
        cx.notify();
        cx.spawn(async move |this, cx| {
            let result = work.await;
            this.update(cx, |this, cx| {
                this.planning_shader = false;
                match result {
                    Ok(Ok(plan)) => this.shader_plan = Some(plan),
                    Ok(Err(e)) => this.problem = Some(Problem::from_error(&e)),
                    Err(e) => this.problem = Some(Problem::new(e)),
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    fn render_toolbar(&self, profile: &Profile, cx: &mut Context<Self>) -> impl IntoElement {
        let busy = self.busy(cx);
        let (p, kind) = (profile.clone(), self.kind);
        h_flex()
            .gap_2()
            .flex_wrap()
            .child(
                Button::new("add-packs")
                    .primary()
                    .icon(Icon::new(IconName::Plus))
                    .label(match kind {
                        PackKind::ResourcePack => s::ADD_RESOURCE_PACKS,
                        PackKind::Shader => s::ADD_SHADER_PACKS,
                    })
                    .disabled(busy)
                    .on_click(move |_, window, cx| {
                        add_dialog::open(&p, Adding::Packs(kind), window, cx)
                    }),
            )
            .child(
                Button::new("add-pack-file")
                    .outline()
                    .icon(Icon::new(IconName::FileArchive))
                    .label(s::ADD_FROM_FILE)
                    .disabled(busy)
                    .on_click(cx.listener(|this, _, window, cx| this.add_file(window, cx))),
            )
            .child(
                Button::new("check-pack-updates")
                    .outline()
                    .icon(Icon::new(IconName::RefreshCw))
                    .label(s::CHECK_UPDATES)
                    .loading(self.checking_updates)
                    .disabled(busy || self.checking_updates)
                    .on_click(cx.listener(|this, _, window, cx| this.check_updates(window, cx))),
            )
            .child(div().flex_1())
            .when_some(self.dir.clone(), |d, dir| {
                d.child(
                    Button::new("open-pack-dir")
                        .ghost()
                        .icon(Icon::new(IconName::FolderOpen))
                        .tooltip(s::OPEN_MODS_FOLDER)
                        .on_click(move |_, _, cx| {
                            let _ = std::fs::create_dir_all(&dir);
                            cx.open_with_system(&dir);
                        }),
                )
            })
    }

    fn render_shader_state(
        &self,
        list: &PackList,
        cx: &mut Context<Self>,
    ) -> Option<gpui::AnyElement> {
        let theme = cx.theme().clone();
        let support = list.shader.as_ref()?;
        let busy = self.busy(cx);
        let panel = |color: gpui::Hsla| {
            v_flex()
                .gap_2()
                .p_3()
                .rounded(theme.radius)
                .border_1()
                .border_color(color.opacity(0.5))
                .bg(color.opacity(0.06))
        };
        if support.loader.is_none() {
            return Some(
                panel(theme.warning)
                    .child(div().text_sm().child(s::SHADERS_NEED_LOADER))
                    .into_any_element(),
            );
        }
        if let Some(m) = support.shader_mod {
            let any_on = list.rows.iter().any(|r| r.on);
            return Some(
                h_flex()
                    .gap_3()
                    .text_sm()
                    .text_color(theme.muted_foreground)
                    .child(s::shaders_load_through(m.name()))
                    .when(!any_on, |d| d.child(s::SHADERS_ARE_OFF))
                    .when(any_on, |d| {
                        d.child(
                            Button::new("shaders-off")
                                .small()
                                .ghost()
                                .label(s::SHADERS_OFF)
                                .disabled(busy)
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.change(
                                        |l, p| {
                                            l.disable_pack(p, PackKind::Shader, None)?;
                                            Ok(None)
                                        },
                                        window,
                                        cx,
                                    )
                                })),
                        )
                    })
                    .into_any_element(),
            );
        }
        let mut body = panel(theme.primary).child(div().text_sm().child(s::SHADERS_NEED_MOD));
        match &self.shader_plan {
            None => {
                body = body.child(
                    h_flex().child(
                        Button::new("plan-shader-mod")
                            .small()
                            .primary()
                            .label(s::ADD_SHADER_MOD)
                            .loading(self.planning_shader)
                            .disabled(busy || self.planning_shader)
                            .on_click(cx.listener(|this, _, _, cx| this.plan_shader_mod(cx))),
                    ),
                )
            }
            Some(plan) => {
                let of = ModsOf {
                    profile: self.id.clone(),
                    server: false,
                };
                body = body
                    .child(
                        div()
                            .text_sm()
                            .font_medium()
                            .child(s::shader_mod_plan(plan.shader_mod.name())),
                    )
                    .child(plan_panel(&plan.plan, &of, cx))
                    .child(
                        h_flex()
                            .gap_2()
                            .child(
                                Button::new("install-shader-mod")
                                    .small()
                                    .primary()
                                    .icon(Icon::new(IconName::Download))
                                    .label(s::install_n_mods(plan.plan.mods.len()))
                                    .disabled(busy || plan.plan.is_empty())
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        if let (Some(p), Some(plan)) =
                                            (this.profile(cx), this.shader_plan.take())
                                        {
                                            start_apply(&p, plan.plan, cx);
                                        }
                                        cx.notify();
                                    })),
                            )
                            .child(
                                Button::new("cancel-shader-mod")
                                    .small()
                                    .ghost()
                                    .label(s::CANCEL)
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.shader_plan = None;
                                        cx.notify();
                                    })),
                            ),
                    )
            }
        }
        Some(body.into_any_element())
    }

    fn render_row(
        &self,
        key: &str,
        row: &PackRow,
        position: Option<(usize, usize)>,
        cx: &mut Context<Self>,
    ) -> gpui::AnyElement {
        let file = (!row.file_missing)
            .then(|| self.dir.as_ref().map(|d| d.join(&row.name)))
            .flatten();
        // A folder is no pack that another profile takes.
        let copy = file.clone().filter(|_| !row.is_dir).map(CopyOf::File);
        let url = row.installed.as_ref().and_then(|p| p.icon_url.as_deref());
        let icon = IconRequest::new(url, file);
        let picture = Picture::Icon(icon.clone());
        let icon = project_icon(icon.as_ref(), row.title(), px(32.), cx);
        let theme = cx.theme().clone();
        let busy = self.busy(cx);
        let badge = |text: String, color: gpui::Hsla| {
            div()
                .px_1p5()
                .rounded(px(4.))
                .text_xs()
                .text_color(color)
                .bg(color.opacity(0.12))
                .child(text)
        };
        let mut name = h_flex()
            .gap_1p5()
            .flex_wrap()
            .child(div().text_sm().font_medium().child(row.title().to_owned()));
        if row.installed.is_none() {
            let what = if row.is_dir {
                s::FOLDER
            } else {
                s::ADDED_BY_HAND
            };
            name = name.child(badge(what.into(), theme.muted_foreground));
        }
        if let Some(g) = &row.other_version {
            name = name.child(badge(s::picked_for(g), theme.warning));
        }
        if row.any_version {
            name = name.child(badge(s::ANY_VERSION_BADGE.into(), theme.muted_foreground));
        }
        if row.file_missing {
            name = name.child(badge(s::FILE_MISSING.into(), theme.danger));
        }
        let (version, source) = match &row.installed {
            Some(p) => (p.version_number.clone(), p.source.name().to_owned()),
            None => (String::new(), String::new()),
        };
        let id = |what: &str| SharedString::from(format!("{what}-{key}"));
        let control = match self.kind {
            PackKind::ResourcePack => {
                let r = row.name.clone();
                Switch::new(id("switch"))
                    .small()
                    .checked(row.on)
                    .disabled(busy)
                    .on_click(cx.listener(move |this, on: &bool, window, cx| {
                        this.switch(&r, *on, window, cx)
                    }))
                    .into_any_element()
            }
            PackKind::Shader if row.on => div()
                .w(px(56.))
                .text_xs()
                .text_color(theme.success)
                .child(s::IN_USE_SHADER)
                .into_any_element(),
            PackKind::Shader => {
                let r = row.name.clone();
                Button::new(id("use"))
                    .xsmall()
                    .outline()
                    .w(px(56.))
                    .label(s::USE_SHADER)
                    .disabled(busy)
                    .on_click(
                        cx.listener(move |this, _, window, cx| this.switch(&r, true, window, cx)),
                    )
                    .into_any_element()
            }
        };
        let mut arrows = h_flex().w(px(52.)).gap_0p5();
        if let Some((i, n)) = position {
            let (up, down) = (row.name.clone(), row.name.clone());
            arrows =
                arrows
                    .child(
                        Button::new(id("up"))
                            .xsmall()
                            .ghost()
                            .icon(Icon::new(IconName::ChevronUp))
                            .tooltip(s::MOVE_UP)
                            .disabled(busy || i == 0)
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.shift(&up, -1, window, cx)
                            })),
                    )
                    .child(
                        Button::new(id("down"))
                            .xsmall()
                            .ghost()
                            .icon(Icon::new(IconName::ChevronDown))
                            .tooltip(s::MOVE_DOWN)
                            .disabled(busy || i + 1 == n)
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.shift(&down, 1, window, cx)
                            })),
                    );
        }
        let r = row.clone();
        let tab = cx.entity().downgrade();
        let kind = self.kind;
        let mut carried = Carried::new(row.title().to_owned())
            .picture(picture)
            .copy(&self.id, copy);
        // While only some are shown, a place among them would mean little.
        let ordered = kind == PackKind::ResourcePack && self.filter.words(cx).is_empty();
        if ordered && !busy {
            let place = position.map(|(at, _)| at);
            carried = carried.within(cx.entity_id(), row.name.clone(), place);
        }
        let (for_menu, name_of) = (tab.clone(), row.name.clone());
        let line = h_flex()
            .id(id("row"))
            .debug_selector(|| format!("pack-{}", row.name));
        carry::draggable(line, carried)
            .context_menu(move |menu, window, cx| pack_menu(&for_menu, &name_of, menu, window, cx))
            .gap_3()
            .py_1p5()
            .px_2()
            .border_b_1()
            .border_color(theme.border)
            .child(control)
            .child(icon)
            .child(div().flex_1().min_w_0().child(name))
            .child(
                div()
                    .w(px(150.))
                    .text_sm()
                    .text_color(theme.muted_foreground)
                    .overflow_x_hidden()
                    .child(version),
            )
            .child(
                div()
                    .w(px(90.))
                    .text_sm()
                    .text_color(theme.muted_foreground)
                    .child(source),
            )
            .when(self.kind == PackKind::ResourcePack, |d| d.child(arrows))
            .child(
                Button::new(id("remove"))
                    .xsmall()
                    .ghost()
                    .icon(Icon::new(IconName::Trash))
                    .tooltip(s::REMOVE_PACK)
                    .disabled(busy || row.is_dir)
                    .on_click(move |_, window, cx| {
                        open_remove(kind, r.clone(), tab.clone(), window, cx)
                    }),
            )
            .into_any_element()
    }

    fn render_rows(&self, list: &PackList, cx: &mut Context<Self>) -> gpui::AnyElement {
        let theme = cx.theme().clone();
        if list.rows.is_empty() {
            return v_flex()
                .p_6()
                .items_center()
                .rounded(theme.radius)
                .border_1()
                .border_dashed()
                .border_color(theme.border)
                .text_sm()
                .text_color(theme.muted_foreground)
                .child(Icon::new(IconName::Image).large())
                .child(match self.kind {
                    PackKind::ResourcePack => s::NO_RESOURCE_PACKS,
                    PackKind::Shader => s::NO_SHADER_PACKS,
                })
                .into_any_element();
        }
        let words = self.filter.words(cx);
        let shown = |r: &PackRow| has_words(&words, &[r.title(), &r.name]);
        let found = list.rows.iter().filter(|r| shown(r)).count();
        let (one, many) = match self.kind {
            PackKind::ResourcePack => ("resource pack", s::RESOURCE_PACKS_WORD),
            PackKind::Shader => ("shader pack", s::SHADER_PACKS_WORD),
        };
        let count = s::filtered_count(found, list.rows.len(), one, many);
        let mut body = v_flex().gap_3().child(self.filter.render(count, cx));
        if found == 0 {
            return body.child(nothing_matches(cx)).into_any_element();
        }
        match self.kind {
            PackKind::ResourcePack => {
                // On first, in their order; the rest below.
                let on: Vec<&PackRow> = list
                    .enabled
                    .iter()
                    .filter_map(|n| list.rows.iter().find(|r| &r.name == n))
                    .collect();
                let n = on.len();
                // Moving one past a row that does not show would look like
                // nothing happened.
                let place = |i| words.is_empty().then_some((i, n));
                let on = on.into_iter().enumerate().filter(|(_, r)| shown(r));
                let on: Vec<(usize, &PackRow)> = on.collect();
                let off = list.rows.iter().filter(|r| !r.on && shown(r));
                let off: Vec<&PackRow> = off.collect();
                let (tab, view) = (cx.entity().downgrade(), cx.entity_id());
                if !on.is_empty() {
                    let rows: Vec<_> = on
                        .iter()
                        .map(|(i, r)| {
                            let row = self.render_row(&format!("on{i}"), r, place(*i), cx);
                            let tab = tab.clone();
                            let put = move |name: &SharedString,
                                            to,
                                            window: &mut Window,
                                            cx: &mut App| {
                                tab.update(cx, |t, cx| t.put(name, to, window, cx)).ok();
                            };
                            carry::slot(*i, row, 0., cx.entity_id(), put, cx)
                        })
                        .collect();
                    body = body.child(
                        v_flex()
                            .child(div().text_sm().font_medium().child(s::ON_HIGHEST_FIRST))
                            .children(rows),
                    );
                }
                if !off.is_empty() {
                    let rows: Vec<_> = off
                        .iter()
                        .enumerate()
                        .map(|(i, r)| self.render_row(&format!("off{i}"), r, None, cx))
                        .collect();
                    let (over, tab) = (theme.drop_target, tab.clone());
                    // One that is on is switched off here.
                    let is_on =
                        move |what: &Carried| matches!(what.key_in(view), Some((_, Some(_))));
                    body = body.child(
                        v_flex()
                            .drag_over::<Carried>(move |d, what, _, _| match is_on(what) {
                                true => d.bg(over),
                                false => d,
                            })
                            .on_drop(move |what: &Carried, window, cx| {
                                if let Some((name, Some(_))) = what.key_in(view) {
                                    tab.update(cx, |t, cx| t.switch(name, false, window, cx))
                                        .ok();
                                }
                            })
                            .child(div().text_sm().font_medium().child(s::OFF))
                            .children(rows),
                    );
                }
            }
            PackKind::Shader => {
                let rows: Vec<_> = list
                    .rows
                    .iter()
                    .enumerate()
                    .filter(|(_, r)| shown(r))
                    .map(|(i, r)| self.render_row(&format!("s{i}"), r, None, cx))
                    .collect();
                body = body.children(rows);
            }
        }
        body.into_any_element()
    }
}

impl Render for PacksTab {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme().clone();
        let Some(profile) = self.profile(cx) else {
            return div().into_any_element();
        };
        let mut body = v_flex().gap_4().child(self.render_toolbar(&profile, cx));
        if self.busy(cx) && !self.changing {
            body = body.child(
                h_flex()
                    .gap_2()
                    .p_2()
                    .rounded(theme.radius)
                    .bg(theme.warning.opacity(0.1))
                    .text_xs()
                    .child(Icon::new(IconName::Lock).xsmall().text_color(theme.warning))
                    .child(s::PACKS_LOCKED),
            );
        }
        if let Some(problem) = &self.problem {
            body = body.child(problem_panel("packs", problem, Some(&profile), cx));
        }
        if let Some(list) = self.list.clone()
            && let Some(state) = self.render_shader_state(&list, cx)
        {
            body = body.child(state);
        }
        if let Some((plan, notes)) = &self.updates {
            body = body.child(
                v_flex()
                    .gap_2()
                    .p_3()
                    .rounded(theme.radius)
                    .border_1()
                    .border_color(theme.primary.opacity(0.5))
                    .bg(theme.primary.opacity(0.06))
                    .child(
                        div()
                            .text_sm()
                            .font_medium()
                            .child(s::updates_found(plan.packs.len())),
                    )
                    .child(pack_plan_panel(plan, cx))
                    .children(notes.iter().map(|n| help(n.clone(), cx)))
                    .child(
                        h_flex()
                            .gap_2()
                            .child(
                                Button::new("update-all-packs")
                                    .small()
                                    .primary()
                                    .label(s::UPDATE_ALL)
                                    .disabled(self.busy(cx))
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        if let (Some(p), Some((plan, _))) =
                                            (this.profile(cx), this.updates.take())
                                        {
                                            start_pack_apply(&p, this.kind, plan, false, cx);
                                        }
                                        cx.notify();
                                    })),
                            )
                            .child(
                                Button::new("dismiss-pack-updates")
                                    .small()
                                    .ghost()
                                    .label(s::DISMISS)
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.updates = None;
                                        cx.notify();
                                    })),
                            ),
                    ),
            );
        }
        match self.list.clone() {
            Some(list) => body = body.child(self.render_rows(&list, cx)),
            None if self.loading => {
                body = body.child(
                    div()
                        .text_sm()
                        .text_color(theme.muted_foreground)
                        .child(s::LOADING),
                )
            }
            None => {}
        }
        body.into_any_element()
    }
}

/// Ask before deleting a pack's file.
/// The menu of the pack `name`.
fn pack_menu(
    tab: &WeakEntity<PacksTab>,
    name: &str,
    menu: PopupMenu,
    window: &mut Window,
    cx: &mut Context<PopupMenu>,
) -> PopupMenu {
    let Some(view) = tab.upgrade() else {
        return menu;
    };
    let view = view.read(cx);
    let rows = view.list.iter().flat_map(|l| &l.rows);
    let Some(row) = rows.into_iter().find(|r| r.name == name).cloned() else {
        return menu;
    };
    let (kind, busy, profile) = (view.kind, view.busy(cx), view.id.clone());
    let order = view.in_order();
    let place = order.iter().position(|n| n == name);
    // As the arrows: not while only some of them show.
    let place = place.filter(|_| {
        kind == PackKind::ResourcePack && order.len() > 1 && view.filter.words(cx).is_empty()
    });
    let file = view.dir.as_ref().filter(|_| !row.file_missing);
    let file = file.map(|d| d.join(name));
    let switch = {
        let (tab, name, on) = (tab.clone(), name.to_owned(), !row.on);
        let (icon, label) = match (kind, on) {
            (PackKind::Shader, true) => (IconName::Check, s::USE_SHADER),
            (PackKind::Shader, false) => (IconName::ToggleLeft, s::SHADERS_OFF),
            (PackKind::ResourcePack, _) => menu::switch_look(on),
        };
        menu::entry(icon, label, move |window, cx| {
            tab.update(cx, |t, cx| t.switch(&name, on, window, cx)).ok();
        })
    };
    let mut menu = menu.item(switch.disabled(busy));
    if let Some(at) = place {
        let moves = [
            (IconName::ArrowUpToLine, s::MOVE_TO_TOP, 0, at > 1),
            (IconName::ArrowUp, s::MOVE_UP, at.saturating_sub(1), at > 0),
            (
                IconName::ArrowDown,
                s::MOVE_DOWN,
                at + 1,
                at + 1 < order.len(),
            ),
        ];
        for (icon, label, to, _) in moves.into_iter().filter(|m| m.3) {
            let (tab, name) = (tab.clone(), name.to_owned());
            let put = menu::entry(icon, label, move |window, cx| {
                tab.update(cx, |t, cx| t.put(&name, to, window, cx)).ok();
            });
            menu = menu.item(put.disabled(busy));
        }
    }
    menu = menu.separator();
    if let Some(p) = &row.installed {
        let of = match kind {
            PackKind::ResourcePack => PageOf::ResourcePack,
            PackKind::Shader => PageOf::Shader,
        };
        menu = menu.item(menu::open_page(
            p.source,
            of,
            &p.project_id,
            p.slug.as_deref(),
        ));
    }
    if let Some(file) = &file {
        menu = menu.item(menu::show_file(file.clone()));
    }
    let copy = file.filter(|_| !row.is_dir).map(CopyOf::File);
    menu = carry::copy_to_menu(menu, &profile, copy, window, cx);
    if row.is_dir {
        return menu;
    }
    let tab = tab.clone();
    let remove =
        menu::remove(move |window, cx| open_remove(kind, row.clone(), tab.clone(), window, cx));
    menu.separator().item(remove.disabled(busy))
}

fn open_remove(
    kind: PackKind,
    row: PackRow,
    tab: WeakEntity<PacksTab>,
    window: &mut Window,
    cx: &mut App,
) {
    let question = s::remove_pack_question(row.title());
    window.open_dialog(cx, move |d, _, _| {
        let (row, tab) = (row.clone(), tab.clone());
        d.title(s::REMOVE_PACK)
            .w(px(460.))
            .child(div().text_sm().child(question.clone()))
            .footer(
                h_flex()
                    .gap_2()
                    .justify_end()
                    .child(
                        Button::new("remove-pack-cancel")
                            .ghost()
                            .label(s::CANCEL)
                            .on_click(|_, window, cx| window.close_dialog(cx)),
                    )
                    .child(
                        Button::new("remove-pack")
                            .danger()
                            .label(s::REMOVE)
                            .on_click(move |_, window, cx| {
                                let (row, title) = (row.clone(), row.title().to_owned());
                                let (key, source) = match &row.installed {
                                    Some(p) => (p.project_id.clone(), Some(p.source)),
                                    None => (row.name.clone(), None),
                                };
                                tab.update(cx, |t, cx| {
                                    t.change(
                                        move |l, p| {
                                            packs::remove(l, p, kind, &key, source)?;
                                            Ok(Some(s::pack_removed(&title)))
                                        },
                                        window,
                                        cx,
                                    )
                                })
                                .ok();
                                window.close_dialog(cx);
                            }),
                    ),
            )
    });
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::io::Write as _;

    use ferrite_launcher::ProfileTab;
    use gpui::{TestAppContext, VisualTestContext, point};

    use super::*;
    use crate::state::testing::{
        drag_onto, drag_to, in_menu_of, wait_for, wait_for_order, wait_to_see, window_with,
    };
    use crate::views::shell::{Route, Shell};

    #[gpui::test]
    fn packs_by_mouse(cx: &mut TestAppContext) {
        let (_dir, shell, mut cx) = window_with(&["P", "Q"], cx, |window, cx| {
            let store = AppState::services(cx).profiles();
            let game = store.game_dir_of(&store.get("p").unwrap()).unwrap();
            for name in ["a.zip", "b.zip", "c.zip", "d.zip"] {
                fs::create_dir_all(game.join("resourcepacks")).unwrap();
                let file = fs::File::create(game.join("resourcepacks").join(name)).unwrap();
                let mut zip = zip::ZipWriter::new(file);
                zip.start_file::<_, ()>("pack.mcmeta", Default::default())
                    .unwrap();
                zip.write_all(b"{}").unwrap();
                zip.start_file::<_, ()>("assets/a.txt", Default::default())
                    .unwrap();
                zip.write_all(name.as_bytes()).unwrap();
                zip.finish().unwrap();
            }
            Shell::new(Route::Home, window, cx)
        });
        let cx = &mut cx;
        let services = cx.read(AppState::services);
        let store = services.profiles();
        let p = store.get("p").unwrap();
        let on = || {
            let list = packs::list(&services.launcher(), &p, PackKind::ResourcePack).unwrap();
            let names: Vec<&str> = list.enabled.iter().map(|n| &n[..1]).collect();
            names.concat()
        };
        let order = ["a.zip", "b.zip", "c.zip"].map(str::to_owned);
        packs::set_order(&services.launcher(), &p, &order).unwrap();
        assert_eq!(on(), "abc");
        cx.update(|window, cx| {
            cx.global_mut::<AppState>().shell = Some(shell.downgrade());
            AppState::show_tab("p", ProfileTab::ResourcePacks, window, cx)
        });
        cx.simulate_resize(gpui::size(px(1200.), px(900.)));
        wait_to_see("pack-d.zip", cx);
        // `rows` are all of them, with the ones that are off at the end.
        let settled = |cx: &mut VisualTestContext, order: &str, rows: [&'static str; 4]| {
            wait_for(cx, |_| on() == order);
            wait_for_order(&rows, cx);
        };
        let [a, b, c, d] = ["pack-a.zip", "pack-b.zip", "pack-c.zip", "pack-d.zip"];
        let above = |what: &'static str, cx: &mut VisualTestContext| {
            cx.debug_bounds(what).unwrap().origin + point(px(60.), px(4.))
        };

        // To the front, and one that is off to between two others.
        let to = above("pack-a.zip", cx);
        drag_to("pack-c.zip", to, cx);
        settled(cx, "cab", [c, a, b, d]);
        let to = above("pack-b.zip", cx);
        drag_to("pack-d.zip", to, cx);
        settled(cx, "cadb", [c, a, d, b]);
        // None is off now, so there is nowhere to drop one to switch it off.
        in_menu_of("pack-a.zip", "down enter", cx);
        settled(cx, "cdb", [c, d, b, a]);
        drag_onto("pack-c.zip", "pack-a.zip", cx);
        settled(cx, "db", [d, b, a, c]);
        // The one below, one up.
        in_menu_of("pack-b.zip", "down down enter", cx);
        settled(cx, "bd", [b, d, a, c]);

        // Another profile gets a copy.
        drag_onto("pack-d.zip", "profile-q", cx);
        let game = store.game_dir_of(&store.get("q").unwrap()).unwrap();
        wait_for(cx, |_| game.join("resourcepacks/d.zip").exists());
        assert_eq!(on(), "bd");

        // Removing asks.
        in_menu_of("pack-d.zip", "up enter", cx);
        assert!(cx.update(|window, cx| window.has_active_dialog(cx)));
        let files = p.game_dir_path(store.layout()).join("resourcepacks");
        assert!(files.join("d.zip").exists());
    }
}
