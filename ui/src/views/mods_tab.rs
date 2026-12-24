//! The Mods tab: installed mods, updates, the mods check, removing, and
//! the dependency overrides of a profile.

use std::path::PathBuf;

use ferrite_app::Problem;
use ferrite_app::flows::mods::{self, InstalledMods, InstalledRow, PlanAction};
use ferrite_launcher::{
    CulpritProblem, DependencyOverride, InstallPlan, LauncherError, ModCheckReport, ModsError,
    Profile, Severity, UndoPlan, overrides_file_for,
};
use ferrite_net::download::Progress;
use gpui::{
    App, AppContext as _, Context, Entity, IntoElement, ParentElement as _, Render, SharedString,
    Styled as _, WeakEntity, Window, div, prelude::FluentBuilder as _, px,
};
use gpui_component::button::{Button, ButtonVariants as _};
use gpui_component::checkbox::Checkbox;
use gpui_component::input::{Input, InputState};
use gpui_component::notification::Notification;
use gpui_component::{
    ActiveTheme as _, Disableable as _, Icon, Sizable as _, StyledExt as _, WindowExt as _, h_flex,
    v_flex,
};
use gpui_kit_assets::IconName;

use super::culprit::{Begin, CulpritPanel, open_setup};
use super::play::report_lines;
use super::problem::problem_panel;
use crate::background;
use crate::icons::IconRequest;
use crate::models::jobs::{Job, JobKind, JobSpec, JobState, Reporter};
use crate::state::AppState;
use crate::strings as s;
use crate::widgets::{help, project_icon};

/// Download and install `plan` into `profile`, as a job.
pub fn start_apply(profile: &Profile, plan: InstallPlan, cx: &mut App) -> Entity<Job> {
    let services = AppState::services(cx);
    let profile = profile.clone();
    let spec = JobSpec {
        kind: JobKind::Mods,
        title: s::job_mods(&profile.name),
        profile: Some(profile.id.clone()),
        stop: None,
    };
    AppState::jobs(cx).update(cx, |jobs, cx| {
        jobs.start(
            spec,
            move |r: &Reporter<Progress>| -> Result<usize, LauncherError> {
                let launcher = services.launcher_for(&profile);
                let installed = launcher
                    .mods(&profile)?
                    .apply(&plan, &r.cancel, &|p| r.emit(p.clone()))?;
                Ok(installed.len())
            },
            |job, p| job.progress.download(s::DOWNLOADING_MODS, &p),
            |job, result, _| match result {
                Ok(n) => {
                    job.notes.push(s::mods_installed(n));
                    JobState::Succeeded
                }
                Err(LauncherError::Mods(ModsError::Download(
                    ferrite_net::download::DownloadError::Cancelled,
                ))) => JobState::Cancelled,
                Err(e) => JobState::Failed(Problem::from_error(&e)),
            },
            cx,
        )
    })
}

/// The lines of a plan, as the dialog and the updates panel show them.
pub fn plan_lines(plan: &InstallPlan) -> Vec<(bool, String)> {
    let mut lines = Vec::new();
    for m in &plan.mods {
        let title = &m.project.title;
        let to = &m.version.version_number;
        let mut text = match mods::action(m) {
            PlanAction::Add => s::plan_add(title, to),
            PlanAction::Update { from } => s::plan_update(title, &from, to),
            PlanAction::Reinstall => s::plan_reinstall(title, to),
        };
        if let Some(by) = &m.required_by {
            text = format!("{text} ({})", s::required_by(by));
        }
        if m.version.file.url.is_none() {
            text = format!("{text} ({})", s::MANUAL_DOWNLOAD_ONLY);
        }
        lines.push((false, text));
    }
    for m in &plan.unchanged {
        lines.push((false, s::already_installed(&m.title, &m.version_number)));
    }
    for note in &plan.notes {
        lines.push((false, note.clone()));
    }
    for (source, id, by) in &plan.optional {
        lines.push((false, s::optional_dependency(by, source.name(), id)));
    }
    for missing in &plan.missing {
        lines.push((true, missing.to_string()));
    }
    lines
}

/// Plan lines as a panel; warnings in the warning colour.
pub fn plan_panel(plan: &InstallPlan, cx: &App) -> impl IntoElement {
    let theme = cx.theme();
    v_flex()
        .gap_1()
        .children(plan_lines(plan).into_iter().map(|(warning, line)| {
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
                .child(div().flex_1().min_w_0().child(line))
        }))
}

/// What became of a jar that a search began with.
pub enum FileState {
    Installed(Box<InstalledRow>),
    /// In the mods folder, which this holds, but not from the launcher.
    AddedByHand(PathBuf),
    Gone,
}

pub struct ModsTab {
    id: String,
    /// Minecraft version and loader the list was read for.
    loaded_for: Option<(String, Option<ferrite_launcher::ModLoader>)>,
    list: Option<InstalledMods>,
    mods_dir: Option<PathBuf>,
    /// Files of an imported modpack still to be downloaded by hand.
    missing_pack_files: usize,
    loading: bool,
    problem: Option<Problem>,
    updates: Option<InstallPlan>,
    /// The last update, which can be undone or was.
    last_update: Option<UndoPlan>,
    checking_updates: bool,
    report: Option<ModCheckReport>,
    checking_mods: bool,
    override_input: Entity<InputState>,
    override_error: Option<String>,
    saving_overrides: bool,
    /// A mods job or the game of this profile was running at the last look.
    job_running: bool,
    culprit: Entity<CulpritPanel>,
}

impl ModsTab {
    pub fn new(profile: &Profile, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let state = AppState::get(cx);
        let (profiles, jobs) = (state.profiles.clone(), state.jobs.clone());
        cx.observe(&profiles, |this, _, cx| {
            // Another version or loader means another set of fitting mods.
            if this.profile(cx).map(|p| key(&p)) != this.loaded_for {
                this.reload(cx);
            }
            cx.notify();
        })
        .detach();
        cx.observe(&jobs, |this, jobs, cx| {
            let running = jobs.read(cx).running(cx).any(|j| {
                let j = j.read(cx);
                // A game that ran says how the last update went.
                matches!(j.kind, JobKind::Mods | JobKind::Play)
                    && j.profile.as_deref() == Some(this.id.as_str())
            });
            if this.job_running && !running {
                this.reload(cx);
            }
            this.job_running = running;
            cx.notify();
        })
        .detach();
        let override_input =
            cx.new(|cx| InputState::new(window, cx).placeholder(s::OVERRIDE_PLACEHOLDER));
        let tab = cx.entity().downgrade();
        let culprit = cx.new(|cx| CulpritPanel::new(profile.id.clone(), tab, cx));
        cx.observe(&culprit, |_, _, cx| cx.notify()).detach();
        let mut this = Self {
            id: profile.id.clone(),
            loaded_for: None,
            list: None,
            mods_dir: None,
            missing_pack_files: 0,
            loading: false,
            problem: None,
            updates: None,
            last_update: None,
            checking_updates: false,
            report: None,
            checking_mods: false,
            override_input,
            override_error: None,
            saving_overrides: false,
            job_running: false,
            culprit,
        };
        this.reload(cx);
        this
    }

    fn profile(&self, cx: &App) -> Option<Profile> {
        AppState::get(cx).profiles.read(cx).get(&self.id).cloned()
    }

    fn busy(&self, cx: &App) -> bool {
        AppState::get(cx).jobs.read(cx).profile_busy(&self.id, cx)
    }

    /// Read the installed mods again.
    pub fn reload(&mut self, cx: &mut Context<Self>) {
        let Some(profile) = self.profile(cx) else {
            return;
        };
        self.loaded_for = Some(key(&profile));
        self.updates = None;
        self.culprit.update(cx, |c, cx| c.reload(cx));
        if profile.loader.is_none() {
            self.list = None;
            return;
        }
        let services = AppState::services(cx);
        type Loaded = (InstalledMods, PathBuf, usize, Option<UndoPlan>);
        let work = background::run(move || -> Result<Loaded, LauncherError> {
            let launcher = services.launcher_for(&profile);
            let mods = launcher.mods(&profile)?;
            let missing = launcher
                .modpack_record(&profile)?
                .map_or(0, |r| r.blocked.len());
            // The list does not depend on it; the dialog tells its problems.
            let last_update = mods.plan_undo().ok().flatten();
            Ok((
                mods::installed(&mods)?,
                mods.mods_dir(),
                missing,
                last_update,
            ))
        });
        self.loading = true;
        cx.notify();
        cx.spawn(async move |this, cx| {
            let result = work.await;
            this.update(cx, |this, cx| {
                this.loading = false;
                match result {
                    Ok(Ok((list, dir, missing, last_update))) => {
                        this.last_update = last_update;
                        this.list = Some(list);
                        this.mods_dir = Some(dir);
                        this.missing_pack_files = missing;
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

    /// The jar `file` in the mods folder. `None` until the list is read.
    pub fn find_file(&self, file: &str) -> Option<FileState> {
        let (list, dir) = (self.list.as_ref()?, self.mods_dir.as_ref()?);
        let row = list.rows.iter().find(|r| r.installed.file_name == file);
        Some(match row {
            Some(row) if !row.file_missing => FileState::Installed(Box::new(row.clone())),
            None if list.untracked.iter().any(|f| f == file) => FileState::AddedByHand(dir.clone()),
            _ => FileState::Gone,
        })
    }

    fn check_updates(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(profile) = self.profile(cx) else {
            return;
        };
        let services = AppState::services(cx);
        let work = background::run(move || -> Result<Option<InstallPlan>, Problem> {
            let mods = services
                .launcher_for(&profile)
                .mods(&profile)
                .map_err(|e| Problem::from_error(&e))?;
            match mods::updates(&mods, &[]) {
                Ok(found) => Ok(found.map(|(_, plan)| plan)),
                Err(e) => Err(Problem::from_error(&e)),
            }
        });
        self.checking_updates = true;
        self.updates = None;
        self.problem = None;
        cx.notify();
        cx.spawn_in(window, async move |this, cx| {
            let result = work.await;
            this.update_in(cx, |this, window, cx| {
                this.checking_updates = false;
                match result {
                    Ok(Ok(Some(plan))) => this.updates = Some(plan),
                    Ok(Ok(None)) => {
                        window.push_notification(Notification::success(s::ALL_UP_TO_DATE), cx)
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

    fn check_mods(&mut self, cx: &mut Context<Self>) {
        let Some(profile) = self.profile(cx) else {
            return;
        };
        let services = AppState::services(cx);
        let work = background::run(move || services.launcher_for(&profile).check_mods(&profile));
        self.checking_mods = true;
        self.report = None;
        self.problem = None;
        cx.notify();
        cx.spawn(async move |this, cx| {
            let result = work.await;
            this.update(cx, |this, cx| {
                this.checking_mods = false;
                match result {
                    Ok(Ok(report)) => this.report = Some(report),
                    Ok(Err(e)) => this.problem = Some(Problem::from_error(&e)),
                    Err(e) => this.problem = Some(Problem::new(e)),
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    fn update_all(&mut self, cx: &mut Context<Self>) {
        let (Some(profile), Some(plan)) = (self.profile(cx), self.updates.take()) else {
            return;
        };
        start_apply(&profile, plan, cx);
        cx.notify();
    }

    fn change_overrides(
        &mut self,
        change: impl FnOnce(&mut Profile) -> Result<(), Problem> + Send + 'static,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let (services, id) = (AppState::services(cx), self.id.clone());
        let work = background::run(move || -> Result<Profile, Problem> {
            let store = services.profiles();
            let mut p = store.get(&id).map_err(|e| Problem::from_error(&e))?;
            change(&mut p)?;
            store.save(&p).map_err(|e| Problem::from_error(&e))?;
            Ok(p)
        });
        self.saving_overrides = true;
        self.override_error = None;
        cx.notify();
        cx.spawn_in(window, async move |this, cx| {
            let result = work.await;
            this.update_in(cx, |this, window, cx| {
                this.saving_overrides = false;
                match result {
                    Ok(Ok(p)) => {
                        this.override_input
                            .update(cx, |i, cx| i.set_value("", window, cx));
                        let profiles = AppState::get(cx).profiles.clone();
                        profiles.update(cx, |m, cx| m.put(p, cx));
                    }
                    Ok(Err(p)) => this.override_error = Some(p.full_text()),
                    Err(e) => this.override_error = Some(e),
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    fn add_override(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let spec = self.override_input.read(cx).value().trim().to_owned();
        if spec.is_empty() {
            return;
        }
        let o = match DependencyOverride::parse(&spec) {
            Ok(o) => o,
            Err(e) => {
                self.override_error = Some(e.to_string());
                cx.notify();
                return;
            }
        };
        self.change_overrides(
            move |p| {
                p.add_override(o)
                    .map(|_| ())
                    .map_err(|e| Problem::from_error(&e))
            },
            window,
            cx,
        );
    }

    fn render_toolbar(&self, profile: &Profile, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        let busy = self.busy(cx);
        let target = self
            .list
            .as_ref()
            .map(|l| s::mods_target(&l.target.to_string()))
            .unwrap_or_default();
        let p = profile.clone();
        h_flex()
            .gap_2()
            .flex_wrap()
            .child(
                Button::new("add-mods")
                    .primary()
                    .icon(Icon::new(IconName::Plus))
                    .label(s::ADD_MODS)
                    .disabled(busy)
                    .on_click(move |_, window, cx| {
                        super::add_dialog::open(&p, super::add_dialog::Adding::Mods, window, cx)
                    }),
            )
            .child({
                let p = profile.clone();
                Button::new("import-list")
                    .outline()
                    .icon(Icon::new(IconName::Download))
                    .label(s::IMPORT_LIST)
                    .disabled(busy)
                    .on_click(move |_, window, cx| super::mod_list::open_import(&p, window, cx))
            })
            .child({
                let p = profile.clone();
                Button::new("export-list")
                    .outline()
                    .icon(Icon::new(IconName::Upload))
                    .label(s::EXPORT_LIST)
                    .on_click(move |_, window, cx| super::mod_list::open_export(&p, window, cx))
            })
            .child(
                Button::new("check-updates")
                    .outline()
                    .icon(Icon::new(IconName::RefreshCw))
                    .label(s::CHECK_UPDATES)
                    .loading(self.checking_updates)
                    .disabled(busy || self.checking_updates)
                    .on_click(cx.listener(|this, _, window, cx| this.check_updates(window, cx))),
            )
            .child(
                Button::new("check-mods")
                    .outline()
                    .icon(Icon::new(IconName::ListChecks))
                    .label(s::CHECK_MODS)
                    .loading(self.checking_mods)
                    .disabled(self.checking_mods)
                    .on_click(cx.listener(|this, _, _, cx| this.check_mods(cx))),
            )
            .child({
                let id = self.id.clone();
                Button::new("find-culprit")
                    .outline()
                    .icon(Icon::new(IconName::Search))
                    .label(s::FIND_CULPRIT)
                    .disabled(busy || self.culprit.read(cx).unfinished())
                    .on_click(move |_, window, cx| {
                        open_setup(&id, Begin::New(CulpritProblem::StartCrash), window, cx)
                    })
            })
            .child(div().flex_1())
            .child(
                div()
                    .text_sm()
                    .text_color(theme.muted_foreground)
                    .child(target),
            )
            .when_some(self.mods_dir.clone(), |d, dir| {
                d.child(
                    Button::new("open-mods-dir")
                        .ghost()
                        .icon(Icon::new(IconName::FolderOpen))
                        .label(s::OPEN_MODS_FOLDER)
                        .on_click(move |_, _, cx| {
                            let _ = std::fs::create_dir_all(&dir);
                            cx.open_with_system(&dir);
                        }),
                )
            })
    }

    fn render_updates(&self, plan: &InstallPlan, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        let busy = self.busy(cx);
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
                    .child(s::updates_found(plan.mods.len())),
            )
            .child(plan_panel(plan, cx))
            .child(
                h_flex()
                    .gap_2()
                    .child(
                        Button::new("update-all")
                            .small()
                            .primary()
                            .label(s::UPDATE_ALL)
                            .disabled(busy || plan.is_empty())
                            .on_click(cx.listener(|this, _, _, cx| this.update_all(cx))),
                    )
                    .child(
                        Button::new("dismiss-updates")
                            .small()
                            .ghost()
                            .label(s::DISMISS)
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.updates = None;
                                cx.notify();
                            })),
                    ),
            )
    }

    fn render_report(&self, report: &ModCheckReport, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        let lines = report_lines(report);
        let color = if report.has_errors() {
            theme.danger
        } else if lines.is_empty() {
            theme.success
        } else {
            theme.warning
        };
        let title = if lines.is_empty() {
            s::MODS_CHECK_CLEAN.to_owned()
        } else {
            s::mods_report(&report.summary())
        };
        v_flex()
            .gap_1()
            .p_3()
            .rounded(theme.radius)
            .border_1()
            .border_color(color.opacity(0.5))
            .child(
                h_flex()
                    .gap_2()
                    .child(
                        div()
                            .flex_1()
                            .text_sm()
                            .font_medium()
                            .text_color(color)
                            .child(title),
                    )
                    .child(
                        Button::new("dismiss-report")
                            .xsmall()
                            .ghost()
                            .icon(Icon::new(IconName::X))
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.report = None;
                                cx.notify();
                            })),
                    ),
            )
            .children(lines.into_iter().take(50).map(|(sev, line)| {
                div()
                    .text_xs()
                    .text_color(if sev == Severity::Error {
                        theme.danger
                    } else {
                        theme.warning
                    })
                    .child(line)
            }))
    }

    fn render_row(
        &self,
        i: usize,
        row: &InstalledRow,
        busy: bool,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let m = &row.installed;
        let file = (!row.file_missing)
            .then(|| self.mods_dir.as_ref().map(|d| d.join(&m.file_name)))
            .flatten();
        let icon = IconRequest::new(m.icon_url.as_deref(), file);
        let icon = project_icon(icon.as_ref(), &m.title, px(32.), cx);
        let theme = cx.theme();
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
            .child(div().text_sm().font_medium().child(m.title.clone()));
        if row.other_target {
            name = name.child(badge(s::picked_for(&m.target.to_string()), theme.warning));
        }
        if row.file_missing {
            name = name.child(badge(s::FILE_MISSING.into(), theme.danger));
        }
        let row_data = row.clone();
        let tab = cx.entity().downgrade();
        let p = self.profile(cx);
        h_flex()
            .gap_3()
            .py_1p5()
            .px_2()
            .border_b_1()
            .border_color(theme.border)
            .child(icon)
            .child(div().flex_1().min_w_0().child(name))
            .child(
                div()
                    .w(px(150.))
                    .text_sm()
                    .text_color(theme.muted_foreground)
                    .overflow_x_hidden()
                    .child(m.version_number.clone()),
            )
            .child(
                div()
                    .w(px(90.))
                    .text_sm()
                    .text_color(theme.muted_foreground)
                    .child(m.source.name()),
            )
            .child(
                div()
                    .w(px(150.))
                    .text_xs()
                    .text_color(theme.muted_foreground)
                    .child(row.required_by.join(", ")),
            )
            .child(
                Button::new(SharedString::from(format!("remove-mod-{i}")))
                    .xsmall()
                    .ghost()
                    .icon(Icon::new(IconName::Trash))
                    .tooltip(s::REMOVE_MOD)
                    .disabled(busy)
                    .on_click(move |_, window, cx| {
                        if let Some(p) = &p {
                            open_remove(p, row_data.clone(), tab.clone(), window, cx);
                        }
                    }),
            )
    }

    fn render_list(&self, list: &InstalledMods, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme().clone();
        let busy = self.busy(cx);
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
                .child(Icon::new(IconName::Package).large())
                .child(s::NO_MODS);
        }
        let header = h_flex()
            .gap_3()
            .px_2()
            .pb_1()
            .text_xs()
            .text_color(theme.muted_foreground)
            .border_b_1()
            .border_color(theme.border)
            // The name column starts after the icon.
            .child(div().w(px(32.)))
            .child(div().flex_1().child(s::COL_NAME))
            .child(div().w(px(150.)).child(s::COL_VERSION))
            .child(div().w(px(90.)).child(s::COL_SOURCE))
            .child(div().w(px(150.)).child(s::COL_REQUIRED_BY))
            .child(div().w(px(22.)));
        let rows: Vec<_> = list
            .rows
            .iter()
            .enumerate()
            .map(|(i, r)| self.render_row(i, r, busy, cx).into_any_element())
            .collect();
        v_flex().child(header).children(rows)
    }

    fn render_untracked(&self, list: &InstalledMods, cx: &mut Context<Self>) -> impl IntoElement {
        let files: Vec<_> = list
            .untracked
            .iter()
            .map(|name| {
                let file = self.mods_dir.as_ref().map(|d| d.join(name));
                let icon = IconRequest::new(None, file);
                h_flex()
                    .gap_1p5()
                    .text_sm()
                    .child(project_icon(icon.as_ref(), name, px(20.), cx))
                    .child(name.clone())
            })
            .collect();
        v_flex()
            .gap_1()
            .child(div().text_sm().font_medium().child(s::UNTRACKED_TITLE))
            .child(help(s::UNTRACKED_HELP, cx))
            .child(h_flex().flex_wrap().gap_x_4().gap_y_1().children(files))
    }

    fn render_overrides(&self, profile: &Profile, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme().clone();
        let busy = self.busy(cx) || self.saving_overrides;
        let written = match &profile.loader {
            Some(l) => s::override_written_to(overrides_file_for(l.kind)),
            None => s::OVERRIDES_UNUSED.to_owned(),
        };
        let mut list = v_flex().gap_1();
        if profile.dependency_overrides.is_empty() {
            list = list.child(
                div()
                    .text_sm()
                    .text_color(theme.muted_foreground)
                    .child(s::NO_OVERRIDES),
            );
        }
        for (i, o) in profile.dependency_overrides.iter().enumerate() {
            let o2 = o.clone();
            list = list.child(
                h_flex()
                    .gap_2()
                    .child(
                        div()
                            .text_sm()
                            .font_family("monospace")
                            .child(o.to_string()),
                    )
                    .child(
                        Button::new(SharedString::from(format!("remove-override-{i}")))
                            .xsmall()
                            .ghost()
                            .icon(Icon::new(IconName::X))
                            .tooltip(s::REMOVE)
                            .disabled(busy)
                            .on_click(cx.listener(move |this, _, window, cx| {
                                let o = o2.clone();
                                this.change_overrides(
                                    move |p| {
                                        p.remove_override(&o);
                                        Ok(())
                                    },
                                    window,
                                    cx,
                                );
                            })),
                    ),
            );
        }
        v_flex()
            .gap_2()
            .child(div().text_sm().font_medium().child(s::OVERRIDES_TITLE))
            .child(help(s::OVERRIDES_HELP, cx))
            .child(list)
            .child(
                h_flex()
                    .gap_2()
                    .child(
                        div()
                            .w(px(320.))
                            .child(Input::new(&self.override_input).small()),
                    )
                    .child(
                        Button::new("add-override")
                            .small()
                            .outline()
                            .label(s::ADD)
                            .loading(self.saving_overrides)
                            .disabled(busy)
                            .on_click(
                                cx.listener(|this, _, window, cx| this.add_override(window, cx)),
                            ),
                    ),
            )
            .when_some(self.override_error.clone(), |d, e| {
                d.child(div().text_xs().text_color(theme.danger).child(e))
            })
            .child(help(written, cx))
    }
}

fn key(p: &Profile) -> (String, Option<ferrite_launcher::ModLoader>) {
    (p.version.clone(), p.loader.as_ref().map(|l| l.kind))
}

impl Render for ModsTab {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme().clone();
        let Some(profile) = self.profile(cx) else {
            return div().into_any_element();
        };
        if profile.loader.is_none() {
            return v_flex()
                .gap_3()
                .child(div().text_sm().child(s::NO_LOADER_FOR_MODS))
                .child(div().child(self.render_overrides(&profile, cx)))
                .into_any_element();
        }
        let mut body = v_flex().gap_4().child(self.render_toolbar(&profile, cx));
        if self.culprit.read(cx).shows() {
            body = body.child(self.culprit.clone());
        }
        if self.busy(cx) {
            body = body.child(
                h_flex()
                    .gap_2()
                    .p_2()
                    .rounded(theme.radius)
                    .bg(theme.warning.opacity(0.1))
                    .text_xs()
                    .child(Icon::new(IconName::Lock).xsmall().text_color(theme.warning))
                    .child(s::MODS_LOCKED),
            );
        }
        if self.missing_pack_files > 0 {
            let p = profile.clone();
            body = body.child(
                h_flex()
                    .gap_2()
                    .p_2()
                    .rounded(theme.radius)
                    .bg(theme.warning.opacity(0.1))
                    .text_sm()
                    .child(
                        Icon::new(IconName::TriangleAlert)
                            .small()
                            .text_color(theme.warning),
                    )
                    .child(
                        div()
                            .flex_1()
                            .child(s::missing_files(self.missing_pack_files)),
                    )
                    .child(
                        Button::new("show-missing")
                            .small()
                            .outline()
                            .label(s::SHOW)
                            .on_click(cx.listener(move |_, _, window, cx| {
                                // The dialog may put files in place.
                                let tab = cx.entity().downgrade();
                                super::import_modpack::open_missing(
                                    &p,
                                    move |cx| {
                                        tab.update(cx, |t, cx| t.reload(cx)).ok();
                                    },
                                    window,
                                    cx,
                                );
                            })),
                    ),
            );
        }
        if let Some(plan) = &self.last_update {
            let busy = self.busy(cx);
            body = body.child(super::mod_undo::last_update(plan, &profile, busy, cx));
        }
        if let Some(problem) = &self.problem {
            body = body.child(problem_panel("mods", problem, Some(&profile), cx));
        }
        if let Some(plan) = &self.updates {
            body = body.child(self.render_updates(plan, cx));
        }
        if let Some(report) = &self.report {
            body = body.child(self.render_report(report, cx));
        }
        match &self.list {
            Some(list) => {
                body = body.child(self.render_list(list, cx));
                if !list.untracked.is_empty() {
                    body = body.child(self.render_untracked(list, cx));
                }
            }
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
        body.child(div().h(px(1.)).bg(theme.border))
            .child(self.render_overrides(&profile, cx))
            .into_any_element()
    }
}

/// Ask before removing `row`, naming the mods that need it.
pub fn open_remove(
    profile: &Profile,
    row: InstalledRow,
    tab: WeakEntity<ModsTab>,
    window: &mut Window,
    cx: &mut App,
) {
    // What only this mod still needed; it stays unless they tick it.
    let left_unused = tab
        .upgrade()
        .and_then(|t| t.read(cx).list.as_ref().map(|l| mods::left_unused(l, &row)))
        .unwrap_or_default();
    let view = cx.new(|_| RemoveView {
        profile: profile.clone(),
        row,
        left_unused,
        unused: false,
        busy: false,
        error: None,
        tab,
    });
    window.open_dialog(cx, move |d, _, _| {
        d.title(s::REMOVE_MOD).w(px(460.)).child(view.clone())
    });
}

struct RemoveView {
    profile: Profile,
    row: InstalledRow,
    left_unused: Vec<String>,
    unused: bool,
    busy: bool,
    error: Option<String>,
    tab: WeakEntity<ModsTab>,
}

impl RemoveView {
    fn remove(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let services = AppState::services(cx);
        let profile = self.profile.clone();
        let m = self.row.installed.clone();
        // The confirmation named the mods that need it.
        let force = !self.row.required_by.is_empty();
        let unused = self.unused && !self.left_unused.is_empty();
        let work = background::run(move || -> Result<Vec<String>, LauncherError> {
            let removed = services.launcher_for(&profile).mods(&profile)?.remove(
                &m.project_id,
                Some(m.source),
                force,
                unused,
            )?;
            Ok(removed.mods.into_iter().map(|m| m.title).collect())
        });
        self.busy = true;
        cx.notify();
        cx.spawn_in(window, async move |this, cx| {
            let result = work.await;
            this.update_in(cx, |this, window, cx| {
                this.busy = false;
                match result {
                    Ok(Ok(titles)) => {
                        window
                            .push_notification(Notification::success(s::mods_removed(&titles)), cx);
                        this.tab.update(cx, |t, cx| t.reload(cx)).ok();
                        window.close_dialog(cx);
                    }
                    Ok(Err(e)) => this.error = Some(Problem::from_error(&e).full_text()),
                    Err(e) => this.error = Some(e),
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }
}

impl Render for RemoveView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme().clone();
        let title = &self.row.installed.title;
        v_flex()
            .gap_3()
            .child(div().text_sm().child(s::remove_mod_question(title)))
            .when(!self.row.required_by.is_empty(), |d| {
                d.child(
                    div()
                        .text_sm()
                        .text_color(theme.warning)
                        .child(s::remove_mod_required(title, &self.row.required_by)),
                )
            })
            .when(!self.left_unused.is_empty(), |d| {
                d.child(
                    Checkbox::new("remove-unused")
                        .label(s::remove_left_unused(title, &self.left_unused))
                        .checked(self.unused)
                        .on_click(cx.listener(|this, checked: &bool, _, cx| {
                            this.unused = *checked;
                            cx.notify();
                        })),
                )
            })
            .when_some(self.error.clone(), |d, e| {
                d.child(div().text_xs().text_color(theme.danger).child(e))
            })
            .child(
                h_flex()
                    .justify_end()
                    .gap_2()
                    .child(
                        Button::new("remove-cancel")
                            .ghost()
                            .label(s::CANCEL)
                            .on_click(|_, window, cx| window.close_dialog(cx)),
                    )
                    .child(
                        Button::new("remove-mod")
                            .danger()
                            .label(s::REMOVE)
                            .loading(self.busy)
                            .disabled(self.busy)
                            .on_click(cx.listener(|this, _, window, cx| this.remove(window, cx))),
                    ),
            )
    }
}
