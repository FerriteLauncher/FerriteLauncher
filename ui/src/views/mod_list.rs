//! The Export mod list and Import mod list dialogs of the Mods tab.
//!
//! A mod list is a Modrinth `.mrpack` or a CurseForge modpack zip that
//! names where each mod comes from and holds no mod files. Exporting shows
//! which mods the list names and which it leaves out before anything is
//! written; importing shows what the list adds to the profile (with
//! dependencies and the versions picked for it) before anything is
//! downloaded, then installs it as a job.

use std::path::PathBuf;

use ferrite_app::Problem;
use ferrite_app::flows::modpack::default_downloads;
use ferrite_app::jobs::CancelToken;
use ferrite_launcher::{
    LauncherError, ModListApplied, ModListError, ModListExport, ModListFormat, ModListImport,
    ModsError, Profile,
};
use ferrite_net::download::Progress;
use gpui::{
    App, AppContext as _, Context, Entity, InteractiveElement as _, IntoElement,
    ParentElement as _, PathPromptOptions, Render, StatefulInteractiveElement as _, Styled as _,
    Window, div, prelude::FluentBuilder as _, px,
};
use gpui_component::button::{Button, ButtonGroup, ButtonVariants as _};
use gpui_component::input::{Input, InputEvent, InputState};
use gpui_component::notification::Notification;
use gpui_component::{
    ActiveTheme as _, Disableable as _, Icon, Selectable as _, Sizable as _, StyledExt as _,
    WindowExt as _, h_flex, v_flex,
};
use gpui_kit_assets::IconName;

use super::mods_tab::plan_lines;
use super::problem::problem_panel;
use crate::background;
use crate::models::jobs::{JobKind, JobSpec, JobState, Reporter};
use crate::state::AppState;
use crate::strings as s;
use crate::widgets::help;

pub fn open_export(profile: &Profile, window: &mut Window, cx: &mut App) {
    let view = cx.new(|cx| ExportView::new(profile.clone(), window, cx));
    window.open_dialog(cx, move |d, _, _| {
        crate::widgets::enter_for_focused(d)
            .title(s::EXPORT_MOD_LIST)
            .w(px(560.))
            .child(view.clone())
    });
}

pub fn open_import(profile: &Profile, window: &mut Window, cx: &mut App) {
    let view = cx.new(|cx| ImportView::new(profile.clone(), window, cx));
    window.open_dialog(cx, move |d, _, _| {
        crate::widgets::enter_for_focused(d)
            .title(s::IMPORT_MOD_LIST)
            .w(px(560.))
            .child(view.clone())
    });
}

/// A line with a dot, or a warning sign and the warning colour.
fn line(warning: bool, text: String, cx: &App) -> impl IntoElement {
    let theme = cx.theme();
    h_flex()
        .gap_2()
        .items_start()
        .text_sm()
        .when(warning, |d| d.text_color(theme.warning))
        .child(
            Icon::new(if warning {
                IconName::TriangleAlert
            } else {
                IconName::Dot
            })
            .small()
            .mt_0p5(),
        )
        .child(div().flex_1().min_w_0().child(text))
}

/// A note of the core as a sentence: capital first letter, full stop.
fn sentence(note: &str) -> String {
    let mut chars = note.trim().chars();
    let mut out: String = chars
        .next()
        .map(|c| c.to_uppercase().chain(chars).collect())
        .unwrap_or_default();
    if !out.ends_with(['.', '!', '?']) {
        out.push('.');
    }
    out
}

/// The folder a list is saved to by default.
fn default_dir() -> PathBuf {
    default_downloads()
        .into_iter()
        .next()
        .or_else(|| {
            std::env::var_os(if cfg!(windows) { "USERPROFILE" } else { "HOME" }).map(PathBuf::from)
        })
        .unwrap_or_else(|| PathBuf::from("."))
}

pub struct ExportView {
    profile: Profile,
    format: ModListFormat,
    plan: Option<ModListExport>,
    planning: bool,
    /// Counts plans, so a slow one for the other format is dropped.
    generation: u64,
    problem: Option<Problem>,
    path: Entity<InputState>,
    /// The path last filled in for the format; a path the user typed or
    /// chose instead is kept when the format changes.
    filled_path: String,
    saving: bool,
}

impl ExportView {
    fn new(profile: Profile, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let path = cx.new(|cx| InputState::new(window, cx));
        cx.subscribe_in(&path, window, |_, _, _: &InputEvent, _, cx| cx.notify())
            .detach();
        crate::widgets::on_enter(&path, window, cx, |this, window, cx| {
            if this.can_save(cx) {
                this.save(window, cx)
            }
        });
        let mut this = Self {
            profile,
            format: ModListFormat::Modrinth,
            plan: None,
            planning: false,
            generation: 0,
            problem: None,
            path,
            filled_path: String::new(),
            saving: false,
        };
        this.set_format(ModListFormat::Modrinth, window, cx);
        this
    }

    fn default_path(&self) -> PathBuf {
        default_dir().join(self.format.file_name(&self.profile.name))
    }

    fn set_format(&mut self, format: ModListFormat, window: &mut Window, cx: &mut Context<Self>) {
        self.format = format;
        if self.path.read(cx).value().trim() == self.filled_path.trim() {
            let path = self.default_path().display().to_string();
            self.filled_path = path.clone();
            self.path.update(cx, |p, cx| p.set_value(path, window, cx));
        }
        self.plan = None;
        self.problem = None;
        self.planning = true;
        self.generation += 1;
        let generation = self.generation;
        let (services, profile) = (AppState::services(cx), self.profile.clone());
        let work = background::run(move || {
            services
                .launcher_for(&profile)
                .plan_mod_list_export(&profile, format)
        });
        cx.notify();
        cx.spawn(async move |this, cx| {
            let result = work.await;
            this.update(cx, |this, cx| {
                if this.generation != generation {
                    return;
                }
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

    fn choose_path(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let dir = default_dir();
        let name = self.format.file_name(&self.profile.name);
        let picked = cx.prompt_for_new_path(&dir, Some(&name));
        cx.spawn_in(window, async move |this, cx| {
            let picked = picked.await;
            this.update_in(cx, |this, window, cx| match picked {
                Ok(Ok(Some(path))) => {
                    this.path.update(cx, |p, cx| {
                        p.set_value(path.display().to_string(), window, cx)
                    });
                }
                Ok(Err(e)) => window.push_notification(
                    Notification::error(format!(
                        "{} {}",
                        s::file_picker_failed(&e.to_string()),
                        s::LIST_PATH_HELP
                    )),
                    cx,
                ),
                _ => {}
            })
            .ok();
        })
        .detach();
    }

    fn can_save(&self, cx: &App) -> bool {
        !self.planning
            && !self.saving
            && self.plan.as_ref().is_some_and(|p| !p.listed.is_empty())
            && !self.path.read(cx).value().trim().is_empty()
    }

    fn save(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(plan) = self.plan.clone() else {
            return;
        };
        let typed = self.path.read(cx).value().trim().to_owned();
        if typed.is_empty() {
            return;
        }
        let dest = PathBuf::from(typed);
        let (services, profile) = (AppState::services(cx), self.profile.clone());
        let to = dest.clone();
        let work = background::run(move || {
            services
                .launcher_for(&profile)
                .write_mod_list(&plan, &to)
                .map(|()| plan.listed.len())
        });
        self.saving = true;
        self.problem = None;
        cx.notify();
        cx.spawn_in(window, async move |this, cx| {
            let result = work.await;
            this.update_in(cx, |this, window, cx| {
                this.saving = false;
                match result {
                    Ok(Ok(n)) => {
                        window.push_notification(
                            Notification::success(s::list_saved(n, &dest.display().to_string())),
                            cx,
                        );
                        window.close_dialog(cx);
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

    fn render_plan(&self, plan: &ModListExport, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme().clone();
        let format = self.format;
        let mut rows = v_flex().gap_1();
        for l in &plan.listed {
            rows = rows.child(
                h_flex()
                    .gap_2()
                    .text_sm()
                    .child(Icon::new(IconName::Check).small())
                    .child(div().flex_1().min_w_0().child(l.title.clone()))
                    .child(
                        div()
                            .text_xs()
                            .text_color(theme.muted_foreground)
                            .child(l.file_name.clone()),
                    ),
            );
        }
        for l in &plan.left_out {
            rows = rows.child(line(
                true,
                s::list_left_out(&l.title, &l.reason.describe(format)),
                cx,
            ));
        }
        for n in &plan.notes {
            rows = rows.child(line(false, sentence(n), cx));
        }
        v_flex()
            .gap_2()
            .child(
                div()
                    .text_sm()
                    .font_medium()
                    .child(s::list_counts(plan.listed.len(), plan.left_out.len())),
            )
            .child(
                div()
                    .id("export-rows")
                    .max_h(px(280.))
                    .overflow_y_scroll()
                    .child(rows),
            )
    }
}

impl Render for ExportView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let format = self.format;
        let can_save = self.can_save(cx);
        v_flex()
            .gap_3()
            .child(help(s::EXPORT_LIST_HELP, cx))
            .child(
                ButtonGroup::new("list-format")
                    .small()
                    .child(
                        Button::new("format-modrinth")
                            .label(s::LIST_FORMAT_MODRINTH)
                            .selected(format == ModListFormat::Modrinth),
                    )
                    .child(
                        Button::new("format-curseforge")
                            .label(s::LIST_FORMAT_CURSEFORGE)
                            .selected(format == ModListFormat::CurseForge),
                    )
                    .on_click(cx.listener(|this, sel: &Vec<usize>, window, cx| {
                        if let Some(&i) = sel.first() {
                            let f = ModListFormat::ALL[i];
                            if f != this.format {
                                this.set_format(f, window, cx);
                            }
                        }
                    })),
            )
            .child(help(
                match format {
                    ModListFormat::Modrinth => s::LIST_FORMAT_MODRINTH_HELP,
                    ModListFormat::CurseForge => s::LIST_FORMAT_CURSEFORGE_HELP,
                },
                cx,
            ))
            .when(self.planning, |d| {
                d.child(help(s::looking_up_mods(format.name()), cx))
            })
            .when_some(self.plan.clone(), |d, plan| {
                d.child(self.render_plan(&plan, cx))
            })
            .when_some(self.problem.clone(), |d, p| {
                d.child(problem_panel(
                    "mod-list-export",
                    &p,
                    Some(&self.profile),
                    cx,
                ))
            })
            .child(
                v_flex()
                    .gap_1()
                    .child(div().text_sm().font_medium().child(s::SAVE_TO))
                    .child(
                        h_flex()
                            .gap_2()
                            .child(div().flex_1().child(Input::new(&self.path)))
                            .child(
                                Button::new("choose-list-path")
                                    .outline()
                                    .label(s::CHOOSE_FILE)
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.choose_path(window, cx)
                                    })),
                            ),
                    ),
            )
            .child(
                h_flex()
                    .justify_end()
                    .gap_2()
                    .child(
                        Button::new("export-cancel")
                            .ghost()
                            .label(s::CANCEL)
                            .on_click(|_, window, cx| window.close_dialog(cx)),
                    )
                    .child(
                        Button::new("export-save")
                            .primary()
                            .icon(Icon::new(IconName::Upload))
                            .label(s::SAVE_LIST)
                            .loading(self.saving)
                            .disabled(!can_save)
                            .on_click(cx.listener(|this, _, window, cx| this.save(window, cx))),
                    ),
            )
    }
}

pub struct ImportView {
    profile: Profile,
    path: Entity<InputState>,
    reading: bool,
    plan: Option<ModListImport>,
    problem: Option<Problem>,
}

impl ImportView {
    fn new(profile: Profile, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let path = cx.new(|cx| InputState::new(window, cx).placeholder(s::LIST_FILE_PLACEHOLDER));
        path.update(cx, |p, cx| p.focus(window, cx));
        cx.subscribe_in(
            &path,
            window,
            |this, _, e: &InputEvent, window, cx| match e {
                InputEvent::PressEnter { .. } => this.read(window, cx),
                _ => cx.notify(),
            },
        )
        .detach();
        Self {
            profile,
            path,
            reading: false,
            plan: None,
            problem: None,
        }
    }

    fn pick_file(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let paths = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: Some(s::IMPORT_MOD_LIST.into()),
        });
        cx.spawn_in(window, async move |this, cx| {
            let picked = paths.await;
            this.update_in(cx, |this, window, cx| match picked {
                Ok(Ok(Some(paths))) => {
                    if let Some(p) = paths.into_iter().next() {
                        this.path
                            .update(cx, |i, cx| i.set_value(p.display().to_string(), window, cx));
                        this.read(window, cx);
                    }
                }
                Ok(Err(e)) => window.push_notification(
                    Notification::error(format!(
                        "{} {}",
                        s::file_picker_failed(&e.to_string()),
                        s::LIST_FILE_HELP
                    )),
                    cx,
                ),
                _ => {}
            })
            .ok();
        })
        .detach();
    }

    fn read(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let typed = self.path.read(cx).value().trim().to_owned();
        if typed.is_empty() || self.reading {
            return;
        }
        let (services, profile) = (AppState::services(cx), self.profile.clone());
        let work = background::run(move || {
            services.launcher_for(&profile).plan_mod_list_import(
                &profile,
                &PathBuf::from(typed),
                false,
                &CancelToken::new(),
            )
        });
        self.reading = true;
        self.plan = None;
        self.problem = None;
        cx.notify();
        cx.spawn_in(window, async move |this, cx| {
            let result = work.await;
            this.update_in(cx, |this, _, cx| {
                this.reading = false;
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

    fn add(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(plan) = self.plan.take() else {
            return;
        };
        let services = AppState::services(cx);
        let profile = self.profile.clone();
        let spec = JobSpec {
            kind: JobKind::Mods,
            title: s::job_mod_list(&profile.name),
            profile: Some(profile.id.clone()),
            stop: None,
        };
        AppState::jobs(cx).update(cx, |jobs, cx| {
            jobs.start(
                spec,
                move |r: &Reporter<Progress>| -> Result<ModListApplied, LauncherError> {
                    services.launcher_for(&profile).import_mod_list(
                        &profile,
                        &plan,
                        &r.cancel,
                        &|p| r.emit(p.clone()),
                    )
                },
                |job, p| job.progress.download(s::DOWNLOADING_MODS, &p),
                |job, result, _| match result {
                    Ok(applied) => {
                        job.notes.push(s::mods_installed(
                            applied.installed.len() + applied.copied.len(),
                        ));
                        JobState::Succeeded
                    }
                    Err(LauncherError::ModList(ModListError::Mods(ModsError::Download(
                        ferrite_net::download::DownloadError::Cancelled,
                    )))) => JobState::Cancelled,
                    Err(e) => JobState::Failed(Problem::from_error(&e)),
                },
                cx,
            )
        });
        window.close_dialog(cx);
    }

    fn render_plan(&self, plan: &ModListImport, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme().clone();
        let info = &plan.info;
        let loader = info
            .loader
            .as_ref()
            .map_or(s::VANILLA.to_owned(), |l| l.to_string());
        let mut lines: Vec<(bool, String)> = Vec::new();
        for d in &plan.direct {
            lines.push((false, s::list_direct(&d.file_name)));
        }
        lines.extend(plan_lines(&plan.install));
        for k in &plan.kept {
            lines.push((
                false,
                if k.version.is_empty() {
                    s::list_file_present(&k.title)
                } else {
                    s::already_installed(&k.title, &k.version)
                },
            ));
        }
        for v in &plan.other_versions {
            lines.push((false, s::list_other_version(&v.title, &v.listed, &v.chosen)));
        }
        for t in &plan.unavailable {
            lines.push((true, s::list_unavailable(t)));
        }
        for m in &plan.manual {
            lines.push((true, s::list_manual(&m.title, &m.file_name)));
        }
        for u in &plan.unknown {
            lines.push((true, s::list_unknown(u)));
        }
        for l in &plan.left_out {
            lines.push((false, s::list_left_out_of_import(l)));
        }
        if plan.not_mods > 0 {
            lines.push((false, s::list_not_mods(plan.not_mods)));
        }
        if plan.override_files > 0 {
            lines.push((false, s::list_overrides(plan.override_files)));
        }
        for n in &plan.notes {
            lines.push((false, sentence(n)));
        }
        v_flex()
            .gap_2()
            .child(
                v_flex()
                    .child(div().text_base().font_semibold().child(info.title()))
                    .child(
                        div()
                            .text_sm()
                            .text_color(theme.muted_foreground)
                            .child(s::list_for(info.format.name(), &info.minecraft, &loader)),
                    ),
            )
            .child(
                div()
                    .text_sm()
                    .font_medium()
                    .child(s::list_adds(plan.install.mods.len() + plan.direct.len())),
            )
            .child(
                div()
                    .id("import-rows")
                    .max_h(px(300.))
                    .overflow_y_scroll()
                    .child(
                        v_flex()
                            .gap_1()
                            .children(lines.into_iter().map(|(w, t)| line(w, t, cx))),
                    ),
            )
    }
}

impl Render for ImportView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let has_path = !self.path.read(cx).value().trim().is_empty();
        let can_add = !self.reading && self.plan.as_ref().is_some_and(|p| !p.is_empty());
        v_flex()
            .gap_3()
            .child(help(s::IMPORT_LIST_HELP, cx))
            .child(
                h_flex()
                    .gap_2()
                    .child(div().flex_1().child(Input::new(&self.path)))
                    .child(
                        Button::new("pick-list")
                            .outline()
                            .label(s::CHOOSE_FILE)
                            .on_click(
                                cx.listener(|this, _, window, cx| this.pick_file(window, cx)),
                            ),
                    )
                    .child(
                        Button::new("read-list")
                            .outline()
                            .label(s::READ_LIST)
                            .loading(self.reading)
                            .disabled(self.reading || !has_path)
                            .on_click(cx.listener(|this, _, window, cx| this.read(window, cx))),
                    ),
            )
            .when(self.reading, |d| d.child(help(s::READING_LIST, cx)))
            .when_some(self.plan.clone(), |d, plan| {
                d.child(self.render_plan(&plan, cx))
            })
            .when_some(self.problem.clone(), |d, p| {
                d.child(problem_panel(
                    "mod-list-import",
                    &p,
                    Some(&self.profile),
                    cx,
                ))
            })
            .child(
                h_flex()
                    .justify_end()
                    .gap_2()
                    .child(
                        Button::new("import-list-cancel")
                            .ghost()
                            .label(s::CANCEL)
                            .on_click(|_, window, cx| window.close_dialog(cx)),
                    )
                    .child(
                        Button::new("import-list-add")
                            .primary()
                            .icon(Icon::new(IconName::Download))
                            .label(s::ADD_LISTED_MODS)
                            .disabled(!can_add)
                            .on_click(cx.listener(|this, _, window, cx| this.add(window, cx))),
                    ),
            )
    }
}
