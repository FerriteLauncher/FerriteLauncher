//! The Mods tab: installed mods, updates, the mods check, removing, and
//! the dependency overrides of a profile.

use std::ops::Range;
use std::path::PathBuf;
use std::rc::Rc;
use std::time::Duration;

use ferrite_app::Problem;
use ferrite_app::flows::mods::{self, InstalledMods, InstalledRow, PlanAction};
use ferrite_launcher::{
    CulpritProblem, DependencyOverride, InstallPlan, LauncherError, ModCheckReport, ModVersion,
    ModsError, PackRuns, PlannedMod, Profile, SwitchedOn, UndoPlan, Update,
};
use ferrite_net::download::Progress;
use gpui::{
    Animation, AnimationExt as _, AnyElement, App, AppContext as _, ClickEvent, Context, Entity,
    InteractiveElement as _, IntoElement, ParentElement as _, Render, SharedString, Styled as _,
    WeakEntity, Window, div, prelude::FluentBuilder as _, px,
};
use gpui_component::button::{Button, ButtonVariants as _, DropdownButton};
use gpui_component::checkbox::Checkbox;
use gpui_component::input::{Input, InputState};
use gpui_component::menu::PopupMenuItem;
use gpui_component::notification::Notification;
use gpui_component::scroll::ScrollableElement as _;
use gpui_component::spinner::Spinner;
use gpui_component::{
    ActiveTheme as _, Disableable as _, Icon, Sizable as _, StyledExt as _, WindowExt as _, h_flex,
    v_flex,
};
use gpui_kit_assets::IconName;

use super::add_files;
use super::culprit::{Begin, CulpritPanel, open_setup};
use super::installed_mods::{ModList, ModListEvent, ProjectAct};
use super::mod_change::{self, Subject, Then, made_for, shown_boxes};
use super::mod_fix::{Place, report_list};
use super::mod_project;
use super::play::report_lines;
use super::problem::problem_panel;
use super::version_cell::slowing;
use crate::background;
use crate::mod_icons::{Line, ModIcon, ModNames, ModsOf, dialog_title, lines_panel};
use crate::models::checks::{Entry as CheckEntry, ModsChanged};
use crate::models::downloads::FilesPlaced;
use crate::models::jobs::{Job, JobKind, JobSpec, JobState, Reporter};
use crate::models::updates::{Entry, Preparing};
use crate::rows::rows;
use crate::state::AppState;
use crate::strings as s;
use crate::widgets::{badge, help};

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
                Ok(installed.len() + plan.jars.len())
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

/// The room between the parts of the tab, and how high the line is that says
/// that all is up to date.
const GAP: f32 = 16.;
const LEAVING: f32 = 50.;
/// How long that line shows, and how fast one comes and goes.
const SEEN: Duration = Duration::from_millis(1500);
const MOVE: Duration = Duration::from_millis(250);

/// The lines of a plan, as the dialog and the updates panel show them. The
/// plan is for the mods `of`.
pub fn plan_lines(plan: &InstallPlan, of: &ModsOf) -> Vec<Line> {
    let mods = plan.mods.iter().map(mod_line);
    let switched = plan.switch_on.iter().map(|m| switch_line(m, of));
    let mut lines: Vec<Line> = mods.chain(switched).collect();
    for m in &plan.unchanged {
        let text = s::already_installed(&m.title, &m.version_number);
        lines.push(Line::new(ModIcon::installed(m), text));
    }
    lines.extend(remark_lines(plan, of));
    lines
}

/// The lines about what a plan does besides what was asked for.
pub fn besides_lines(plan: &InstallPlan, of: &ModsOf) -> Vec<Line> {
    let mods = plan.mods.iter().filter(|m| m.required_by.is_some());
    let switched = plan.switch_on.iter().filter(|m| m.required_by.is_some());
    let mods = mods
        .map(mod_line)
        .chain(switched.map(|m| switch_line(m, of)));
    mods.chain(remark_lines(plan, of)).collect()
}

fn mod_line(m: &PlannedMod) -> Line {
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
    if m.unfit {
        text = format!("{text} ({})", s::made_for(&made_for(&m.version)));
    }
    if m.by_hand_only() {
        text = format!("{text} ({})", s::MANUAL_DOWNLOAD_ONLY);
    }
    let icon = ModIcon::from_url(title, m.project.icon_url.as_deref());
    Line::new(icon, text).warning(m.unfit)
}

fn switch_line(m: &SwitchedOn, of: &ModsOf) -> Line {
    let mut text = s::plan_switch_on(&m.title);
    if let Some(by) = &m.required_by {
        text = format!("{text} ({})", s::required_by(by));
    }
    Line::new(of.icon(&m.file).titled(&m.title), text)
}

fn remark_lines(plan: &InstallPlan, of: &ModsOf) -> Vec<Line> {
    // They can be about one that is not there yet.
    let icon = |title: &String| {
        let planned = plan.mods.iter().find(|m| m.project.title == *title);
        let url = planned.and_then(|m| m.project.icon_url.as_deref());
        ModIcon::from_url(title, url).or_of(of)
    };
    let mut lines: Vec<Line> = plan.notes.iter().map(Line::text).collect();
    for (source, id, by) in &plan.optional {
        let text = s::optional_dependency(by, source.name(), id);
        lines.push(Line::new(icon(by), text));
    }
    for missing in &plan.missing {
        let line = match missing.needed_by.as_slice() {
            [one] => Line::new(icon(one), missing.to_string()),
            _ => Line::text(missing.to_string()),
        };
        lines.push(line.warning(true));
    }
    lines
}

/// Plan lines as a panel.
pub fn plan_panel(plan: &InstallPlan, of: &ModsOf, cx: &App) -> impl IntoElement + use<> {
    lines_panel(plan_lines(plan, of), cx)
}

/// How high the line of an update is, and how many show before they scroll.
/// The half one says that there are more.
const UPDATE_LINE: f32 = 28.;
const UPDATE_LINES: f32 = 8.5;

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
    rows: Entity<ModList>,
    mods_dir: Option<PathBuf>,
    /// Files of modpacks still to be downloaded by hand.
    missing_pack_files: usize,
    loading: bool,
    problem: Option<Problem>,
    /// The last update, which can be undone or was.
    last_update: Option<UndoPlan>,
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
                matches!(j.kind, JobKind::Mods | JobKind::Play | JobKind::History)
                    && j.profile.as_deref() == Some(this.id.as_str())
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
        let checks = AppState::checks(cx);
        cx.observe(&checks, |_, _, cx| cx.notify()).detach();
        cx.subscribe(&checks, |this, _, changed: &ModsChanged, cx| {
            if changed.profile == this.id {
                this.reload(cx);
            }
        })
        .detach();
        let runs = PackRuns::Client;
        let rows = cx.new(|cx| ModList::new(profile.id.clone(), runs, window, cx));
        cx.subscribe_in(&rows, window, |this, _, event, window, cx| match event {
            ModListEvent::Changed => this.reload(cx),
            ModListEvent::Project(act, id) => this.project_act(*act, id, window, cx),
            ModListEvent::Remove(row) => {
                let tab = cx.entity().downgrade();
                if let Some(p) = this.profile(cx) {
                    let row = (**row).clone();
                    // The dialog reads this tab, which it cannot do before
                    // this is over.
                    window.defer(cx, move |window, cx| open_remove(&p, row, tab, window, cx));
                }
            }
        })
        .detach();
        cx.observe_in(
            &AppState::updates(cx),
            window,
            |this, updates, window, cx| {
                let none = updates.update(cx, |m, _| m.take_answer(&this.id, PackRuns::Client));
                if none {
                    window.push_notification(Notification::success(s::ALL_UP_TO_DATE), cx);
                }
                cx.notify();
            },
        )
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
            rows,
            mods_dir: None,
            missing_pack_files: 0,
            loading: false,
            problem: None,
            last_update: None,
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

    #[cfg(test)]
    pub fn is_working(&self, cx: &App) -> bool {
        self.loading || self.busy(cx)
    }

    /// Do `act` with the mod project `id`.
    fn project_act(
        &mut self,
        act: ProjectAct,
        id: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let projects = self.list.iter().flat_map(|l| &l.projects);
        let mut projects = projects.map(|p| &p.project);
        let (Some(profile), Some(project)) = (self.profile(cx), projects.find(|p| p.id == id))
        else {
            return;
        };
        let (project, tab) = (project.clone(), cx.entity().downgrade());
        match act {
            ProjectAct::Build => {
                mod_project::start_build(&profile, &project, cx);
            }
            // The dialogs read this tab, which they cannot before this is over.
            ProjectAct::Edit => window.defer(cx, move |window, cx| {
                mod_project::open_edit(&profile, project, tab, window, cx)
            }),
            ProjectAct::Remove => window.defer(cx, move |window, cx| {
                mod_project::open_remove(&profile, project, tab, window, cx)
            }),
        }
    }

    /// The build of a mod project that runs, or the last one if it failed and
    /// the project was not built since.
    fn render_build(&self, profile: &Profile, cx: &mut Context<Self>) -> Option<AnyElement> {
        let jobs = AppState::get(cx).jobs.read(cx).jobs.iter().rev();
        let mut jobs = jobs.filter(|j| {
            let j = j.read(cx);
            j.kind == JobKind::Mods && j.profile.as_deref() == Some(self.id.as_str())
        });
        let job = jobs.next().filter(|j| j.read(cx).project.is_some())?;
        let job = job.read(cx);
        let built = job.project.as_ref()?;
        let theme = cx.theme().clone();
        if job.is_running() {
            let cancel = job.cancel.clone();
            let last = div()
                .flex_1()
                .min_w_0()
                .truncate()
                .text_xs()
                .font_family(theme.mono_font_family.clone())
                .text_color(theme.muted_foreground)
                .child(built.last_line.clone());
            let line = h_flex()
                .gap_2()
                .p_2()
                .rounded(theme.radius)
                .border_1()
                .border_color(theme.border)
                .child(Spinner::new().small())
                .child(
                    div()
                        .flex_none()
                        .text_sm()
                        .font_medium()
                        .child(job.progress.stage.clone()),
                )
                .child(last)
                .child(
                    Button::new("cancel-build")
                        .small()
                        .ghost()
                        .label(s::CANCEL)
                        .on_click(move |_, _, _| cancel.cancel()),
                );
            return Some(line.into_any_element());
        }
        let JobState::Failed(problem) = &job.state else {
            return None;
        };
        let projects = self.list.iter().flat_map(|l| &l.projects);
        let row = projects
            .filter(|p| p.has_failed())
            .find(|p| p.project.id == built.id)?;
        let busy = self.busy(cx);
        let id = row.project.id.clone();
        let act = |name: &'static str, label: &'static str, act: ProjectAct| {
            let id = id.clone();
            Button::new(name)
                .small()
                .outline()
                .label(label)
                .disabled(busy)
                .on_click(
                    cx.listener(move |this, _, window, cx| this.project_act(act, &id, window, cx)),
                )
        };
        let log = AppState::services(cx)
            .launcher()
            .mod_projects(&self.id)
            .log(&id);
        let panel = v_flex()
            .debug_selector(|| "build-failed".into())
            .gap_2()
            .child(problem_panel("build-failed", problem, Some(profile), cx))
            .child(
                h_flex()
                    .gap_2()
                    .child(act("build-again", s::BUILD_AGAIN, ProjectAct::Build))
                    .child(act("edit-project", s::EDIT_MOD_PROJECT, ProjectAct::Edit))
                    .child(
                        Button::new("show-build-log")
                            .small()
                            .ghost()
                            .label(s::SHOW_BUILD_LOG)
                            .on_click(move |_, _, cx| cx.open_with_system(&log)),
                    ),
            );
        Some(panel.into_any_element())
    }

    /// Read the installed mods again.
    pub fn reload(&mut self, cx: &mut Context<Self>) {
        let Some(profile) = self.profile(cx) else {
            return;
        };
        self.loaded_for = Some(key(&profile));
        self.culprit.update(cx, |c, cx| c.reload(cx));
        if profile.loader.is_none() {
            self.list = None;
            return;
        }
        let services = AppState::services(cx);
        type Loaded = (
            InstalledMods,
            PathBuf,
            usize,
            Option<UndoPlan>,
            Option<Problem>,
        );
        let work = background::run(move || -> Result<Loaded, LauncherError> {
            let launcher = services.launcher_for(&profile);
            let mods = launcher.mods(&profile)?;
            let missing = launcher.blocked_pack_files(&profile).len();
            // The list does not depend on it; the dialog tells its problems.
            let last_update = mods.plan_undo().ok().flatten();
            let mut list = mods::installed(&mods)?;
            // Nor on whether they can be read.
            let projects = list.read_projects(&launcher, &profile);
            let problem = projects.err().map(|e| Problem::from_error(&e));
            Ok((list, mods.mods_dir(), missing, last_update, problem))
        });
        self.loading = true;
        cx.notify();
        cx.spawn(async move |this, cx| {
            let result = work.await;
            this.update(cx, |this, cx| {
                this.loading = false;
                match result {
                    Ok(Ok((list, dir, missing, last_update, problem))) => {
                        this.last_update = last_update;
                        this.rows
                            .update(cx, |r, cx| r.show(list.clone(), dir.clone(), cx));
                        this.list = Some(list);
                        this.mods_dir = Some(dir);
                        this.missing_pack_files = missing;
                        this.problem = problem;
                        AppState::checks(cx).update(cx, |m, cx| m.changed(&this.id, cx));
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
            None if list.untracked.iter().any(|u| u.file == file) => {
                FileState::AddedByHand(dir.clone())
            }
            _ => FileState::Gone,
        })
    }

    fn check_updates(&mut self, cx: &mut Context<Self>) {
        let Some(profile) = self.profile(cx) else {
            return;
        };
        self.problem = None;
        AppState::updates(cx).update(cx, |m, cx| m.check(&profile, PackRuns::Client, cx));
    }

    fn check_mods(&mut self, cx: &mut Context<Self>) {
        self.problem = None;
        AppState::checks(cx).update(cx, |m, cx| m.check(&self.id, PackRuns::Client, cx));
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
        let busy = self.busy(cx);
        let p = profile.clone();
        h_flex()
            .gap_2()
            .flex_wrap()
            .child(
                DropdownButton::new("add-mods-ways")
                    .primary()
                    .button(
                        Button::new("add-mods")
                            .primary()
                            .icon(Icon::new(IconName::Plus))
                            .label(s::ADD_MODS)
                            .on_click(move |_, window, cx| {
                                let what = super::add_dialog::Adding::Mods;
                                super::add_dialog::open(&p, what, window, cx)
                            }),
                    )
                    .disabled(busy)
                    .menu_accessibility_label(s::ADD_FROM_FILE)
                    .dropdown_menu({
                        let p = profile.clone();
                        let tab = cx.entity().downgrade();
                        move |menu, _, _| {
                            let (for_project, tab) = (p.clone(), tab.clone());
                            let p = p.clone();
                            let choose =
                                move |_: &ClickEvent, window: &mut Window, cx: &mut App| {
                                    add_files::choose(&p, PackRuns::Client, false, window, cx)
                                };
                            menu.item(
                                PopupMenuItem::new(s::ADD_FROM_FILE)
                                    .icon(IconName::FileArchive)
                                    .on_click(choose),
                            )
                            .item(
                                PopupMenuItem::new(s::ADD_MOD_PROJECT)
                                    .icon(IconName::Hammer)
                                    .on_click(move |_, window, cx| {
                                        let tab = tab.clone();
                                        mod_project::open_add(&for_project, tab, window, cx)
                                    }),
                            )
                        }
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
            .when_some(self.mods_dir.clone(), |d, dir| {
                d.child(
                    Button::new("open-mods-dir")
                        .outline()
                        .icon(Icon::new(IconName::FolderOpen))
                        .tooltip(s::OPEN_MODS_FOLDER)
                        .on_click(move |_, _, cx| {
                            let _ = std::fs::create_dir_all(&dir);
                            cx.open_with_system(&dir);
                        }),
                )
            })
            .child({
                let updates = AppState::updates(cx);
                let entry = updates.read(cx).get(&self.id, PackRuns::Client);
                let checking = entry.is_some_and(Entry::is_checking);
                Button::new("check-updates")
                    .outline()
                    .icon(Icon::new(IconName::RefreshCw))
                    .label(s::CHECK_UPDATES)
                    .loading(checking)
                    .disabled(busy || checking)
                    .on_click(cx.listener(|this, _, _, cx| this.check_updates(cx)))
            })
            .child({
                let checks = AppState::get(cx).checks.read(cx);
                let entry = checks.get(&self.id, PackRuns::Client);
                // What was found is checked again by itself.
                let checking = entry.is_some_and(|e| e.checking && e.report.is_none());
                Button::new("check-mods")
                    .outline()
                    .icon(Icon::new(IconName::ListChecks))
                    .label(s::CHECK_MODS)
                    .loading(checking)
                    .disabled(checking)
                    .on_click(cx.listener(|this, _, _, cx| this.check_mods(cx)))
            })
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
    }

    /// The line of the update at each place in `range`: which version it
    /// leads to, which can be another than the newest.
    fn update_lines(&self, range: Range<usize>, cx: &mut Context<Self>) -> Vec<gpui::Div> {
        let theme = cx.theme().clone();
        let updates = AppState::updates(cx);
        let Some(entry) = updates.read(cx).get(&self.id, PackRuns::Client) else {
            return Vec::new();
        };
        let preparing = entry.preparing.clone();
        let shown = entry.found.mods.iter().enumerate();
        let shown = shown.skip(range.start).take(range.len());
        let shown: Vec<(usize, Update)> = shown.map(|(i, u)| (i, u.clone())).collect();
        let wait = self.busy(cx) || preparing.is_some();
        let target = self.list.as_ref().map(|l| l.target.clone());
        let line = |(i, u): (usize, Update)| {
            let (old, new) = (&u.installed, &u.latest);
            let fits = target.as_ref().is_none_or(|t| new.supports(t));
            let subject = Subject {
                chosen: Some(new.id.clone()),
                ..Subject::installed(old)
            };
            let version = Button::new(("update-to", i))
                .xsmall()
                .ghost()
                .label(new.version_number.clone())
                .dropdown_caret(true)
                .tooltip(s::CHOOSE_VERSION)
                .disabled(wait)
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.choose_version(subject.clone(), window, cx)
                }));
            let made_for = (!fits).then(|| s::made_for(&made_for(new)));
            h_flex()
                .h(px(UPDATE_LINE))
                .w_full()
                .gap_2()
                // Room for the scrollbar, which lies on top.
                .pr_3()
                .text_sm()
                .child(ModIcon::installed(old))
                .child(div().min_w_0().truncate().child(old.title.clone()))
                .child(
                    div()
                        .min_w_0()
                        .truncate()
                        .text_color(theme.muted_foreground)
                        .child(format!("{} →", old.version_number)),
                )
                .child(div().min_w(px(60.)).child(version))
                .children(made_for.map(|t| badge(t, theme.warning)))
                .when(!mods::is_downloadable(&u), |d| {
                    d.child(badge(s::MANUAL_DOWNLOAD_ONLY, theme.muted_foreground))
                })
        };
        shown.into_iter().map(line).collect()
    }

    fn update_all(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(p) = self.profile(cx) {
            self.problem = None;
            mod_change::update_all(&p, PackRuns::Client, window, cx);
        }
    }

    /// Choose what the update of `subject` leads to.
    fn choose_version(&mut self, subject: Subject, window: &mut Window, cx: &mut Context<Self>) {
        let (Some(p), Some(m)) = (self.profile(cx), subject.installed.clone()) else {
            return;
        };
        let id = p.id.clone();
        let tell = move |version: ModVersion, _: &mut Window, cx: &mut App| {
            AppState::updates(cx).update(cx, |u, cx| {
                u.choose(&id, PackRuns::Client, &m, version, cx);
            });
        };
        let then = Then::Tell(Rc::new(tell));
        mod_change::open_versions(&p, PackRuns::Client, subject, then, window, cx);
    }

    fn render_updates(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let theme = cx.theme().clone();
        let updates = AppState::updates(cx);
        let entry = updates.read(cx).get(&self.id, PackRuns::Client)?;
        let found = &entry.found;
        let failed = entry.open && !found.failed.is_empty();
        let nothing = found.is_empty() && !failed;
        if nothing && !entry.dismissed && entry.has_just_changed() {
            return Some(leaving(cx));
        }
        if entry.dismissed || nothing {
            return None;
        }
        let (open, preparing) = (entry.open, entry.preparing.clone());
        let failed: Vec<Problem> = found.failed.iter().filter(|_| failed).cloned().collect();
        let n = found.mods.len();
        let of = ModsOf {
            profile: self.id.clone(),
            server: false,
        };
        let packs: Vec<(ModIcon, String)> = found
            .packs
            .iter()
            .map(|p| {
                let from = p.from.clone().unwrap_or_default();
                let text = s::from_to(&p.name, &from, &p.latest.version_number);
                (of.icon(&p.name), text)
            })
            .collect();
        let mods = found.mods.iter().map(|u| ModIcon::installed(&u.installed));
        let all: Vec<ModIcon> = packs.iter().map(|(i, _)| i.clone()).chain(mods).collect();
        let some = found.mods.iter().any(mods::is_downloadable);
        let wait = self.busy(cx) || preparing.is_some();
        let build = cx.processor(|this, range: Range<usize>, _, cx| this.update_lines(range, cx));
        let list = v_flex()
            .h(px(UPDATE_LINE * UPDATE_LINES.min(n as f32)))
            .overflow_y_scrollbar()
            .id("updates")
            .child(rows(n, px(UPDATE_LINE), build));
        let pack_lines = packs.into_iter().map(|(icon, text)| {
            h_flex()
                .h(px(UPDATE_LINE))
                .gap_2()
                .pr_3()
                .text_sm()
                .child(icon)
                .child(div().flex_1().min_w_0().truncate().child(text))
        });
        let heading = match all.len() {
            0 => s::ALL_UP_TO_DATE.to_owned(),
            n => s::updates_found(n),
        };
        // The list says which ones while it is open.
        let found_any = !all.is_empty();
        let which = (!open && found_any).then(|| ModNames::new(all).in_one_line());
        let toggle = Button::new("toggle-updates")
            .small()
            .ghost()
            .label(if open {
                s::HIDE_UPDATES
            } else {
                s::SHOW_UPDATES
            })
            .on_click(cx.listener(|this, _, _, cx| {
                this.with_updates(|e| e.open = !e.open, cx);
            }));
        let dismiss = Button::new("dismiss-updates")
            .small()
            .ghost()
            .icon(Icon::new(IconName::X))
            .tooltip(s::DISMISS)
            .on_click(cx.listener(|this, _, _, cx| {
                this.with_updates(|e| (e.dismissed, e.open) = (true, false), cx);
            }));
        let all = Button::new("update-all")
            .small()
            .primary()
            .label(s::UPDATE_ALL)
            .loading(preparing == Some(Preparing::AllMods))
            .disabled(wait)
            .on_click(cx.listener(|this, _, window, cx| this.update_all(window, cx)));
        let heading = h_flex()
            .gap_2()
            .child(
                Icon::new(IconName::ArrowUp)
                    .small()
                    .flex_none()
                    .text_color(theme.success),
            )
            .child(div().flex_none().text_sm().font_medium().child(heading))
            .child(div().flex_1().min_w_0().overflow_hidden().children(which))
            .when(found_any, |d| d.child(toggle))
            .when(some && (n > 1 || !open), |d| d.child(all))
            .child(dismiss);
        let panel = v_flex()
            .gap_2()
            .p_3()
            .rounded(theme.radius)
            .border_1()
            .border_color(theme.primary.opacity(0.5))
            .bg(theme.primary.opacity(0.06))
            .child(heading)
            .when(open, |d| {
                d.child(shown_boxes(cx))
                    .children(pack_lines)
                    .when(n > 0, |d| d.child(list))
            })
            .when(!failed.is_empty(), |d| {
                d.child(div().text_sm().child(s::NOT_ASKED))
                    .children(failed.iter().map(|p| problem_panel("updates", p, None, cx)))
            });
        Some(panel.into_any_element())
    }

    fn with_updates(&self, change: impl FnOnce(&mut Entry), cx: &mut Context<Self>) {
        let id = self.id.clone();
        AppState::updates(cx).update(cx, |m, cx| m.with(&id, PackRuns::Client, change, cx));
    }

    fn render_report(
        &self,
        profile: &Profile,
        report: &ModCheckReport,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let place = Place::new(profile, PackRuns::Client, None);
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
                                let id = this.id.clone();
                                AppState::checks(cx).update(cx, |m, cx| {
                                    let dismiss = |e: &mut CheckEntry| e.dismissed = true;
                                    m.with(&id, PackRuns::Client, dismiss, cx)
                                });
                            })),
                    ),
            )
            .child(report_list("mods-report", report, &place, cx))
    }

    fn render_list(&self, cx: &mut Context<Self>) -> gpui::AnyElement {
        if !self.rows.read(cx).is_empty() {
            return self.rows.clone().into_any_element();
        }
        let theme = cx.theme().clone();
        v_flex()
            .p_6()
            .items_center()
            .rounded(theme.radius)
            .border_1()
            .border_dashed()
            .border_color(theme.border)
            .text_sm()
            .text_color(theme.muted_foreground)
            .child(Icon::new(IconName::Package).large())
            .child(s::NO_MODS)
            .into_any_element()
    }

    fn render_overrides(&self, profile: &Profile, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme().clone();
        let busy = self.busy(cx) || self.saving_overrides;
        let mut list = v_flex().gap_1();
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
            .when(profile.loader.is_none(), |d| {
                d.child(help(s::OVERRIDES_UNUSED, cx))
            })
    }
}

fn key(p: &Profile) -> (String, Option<ferrite_launcher::ModLoader>) {
    (p.version.clone(), p.loader.as_ref().map(|l| l.kind))
}

/// In place of what was found when the last of it was put in place: says so,
/// and goes once the user has seen that.
fn leaving(cx: &App) -> AnyElement {
    let theme = cx.theme();
    let line = h_flex()
        .gap_2()
        .h(px(LEAVING))
        .px_3()
        .rounded(theme.radius)
        .border_1()
        .border_color(theme.success.opacity(0.5))
        .bg(theme.success.opacity(0.08))
        .text_sm()
        .font_medium()
        .child(Icon::new(IconName::Check).small().text_color(theme.success))
        .child(s::ALL_UP_TO_DATE);
    let line = std::cell::Cell::new(Some(line));
    let steps = vec![Animation::new(SEEN), Animation::new(MOVE)];
    div()
        .overflow_hidden()
        .with_animations("updates-go", steps, move |d, step, t| {
            // The list below moves up along with it.
            let left = if step == 0 { 1. } else { 1. - slowing(t) };
            d.h(px(LEAVING * left))
                .mt(px(-GAP * (1. - left)))
                .opacity(left)
                .children(line.take())
        })
        .into_any_element()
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
        let mut body = v_flex()
            .gap(px(GAP))
            .child(self.render_toolbar(&profile, cx));
        if self.culprit.read(cx).shows() {
            body = body.child(self.culprit.clone());
        }
        let shows = AppState::updates(cx).read(cx);
        let shows = shows.get(&self.id, PackRuns::Client);
        let shows = shows.is_some_and(Entry::is_working);
        let build = self.render_build(&profile, cx);
        if self.busy(cx) && !shows && build.is_none() {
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
        body = body.children(build);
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
                            .on_click(move |_, window, cx| {
                                super::import_modpack::open_missing(&p, window, cx);
                            }),
                    ),
            );
        }
        if let Some(problem) = &self.problem {
            body = body.child(problem_panel("mods", problem, Some(&profile), cx));
        }
        let updates = AppState::updates(cx);
        let entry = updates.read(cx).get(&self.id, PackRuns::Client);
        if let Some(problem) = entry.and_then(|e| e.problem.clone()) {
            body = body.child(problem_panel("updates", &problem, Some(&profile), cx));
        }
        body = body.children(self.render_updates(cx));
        let last = self.last_update.as_ref();
        if let Some(plan) = last.filter(|p| super::mod_undo::has_failed(p)) {
            let busy = self.busy(cx);
            body = body.child(super::mod_undo::last_update(plan, &profile, busy, cx));
        }
        let checks = AppState::checks(cx);
        let entry = checks.read(cx).get(&self.id, PackRuns::Client);
        let (report, problem) = match entry {
            Some(e) => (e.report.clone().filter(|_| !e.dismissed), e.problem.clone()),
            None => (None, None),
        };
        if let Some(problem) = problem {
            body = body.child(problem_panel("mods-check", &problem, Some(&profile), cx));
        }
        if let Some(report) = report {
            body = body.child(self.render_report(&profile, &report, cx));
        }
        match &self.list {
            Some(_) => {
                let busy = self.busy(cx);
                let undo = self.last_update.clone();
                self.rows.update(cx, |r, cx| {
                    r.set_locked(busy, cx);
                    r.set_undo(undo, cx);
                });
                body = body.child(self.render_list(cx));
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
    let m = view.read(cx).row.installed.clone();
    let icon = ModIcon::installed(&m).or_of(&ModsOf::new(profile, PackRuns::Client));
    let title = s::remove_mod_question(&m.title);
    window.open_dialog(cx, move |d, _, _| {
        d.title(dialog_title(icon.clone(), title.clone()))
            .w(px(460.))
            .child(view.clone())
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
        let of = ModsOf::new(&self.profile, PackRuns::Client);
        let n = self.row.required_by.len();
        v_flex()
            .gap_3()
            .when(n > 0, |d| {
                let warning = Line::text(s::remove_mod_required(n)).warning(true);
                d.child(
                    v_flex()
                        .gap_1p5()
                        .child(lines_panel([warning], cx))
                        .child(of.names(&self.row.required_by).pl(px(26.))),
                )
            })
            .when(!self.left_unused.is_empty(), |d| {
                d.child(
                    v_flex()
                        .gap_1p5()
                        .child(
                            Checkbox::new("remove-unused")
                                .label(s::remove_left_unused(self.left_unused.len()))
                                .checked(self.unused)
                                .on_click(cx.listener(|this, checked: &bool, _, cx| {
                                    this.unused = *checked;
                                    cx.notify();
                                })),
                        )
                        .child(of.names(&self.left_unused).pl(px(26.))),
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

#[cfg(test)]
mod tests {
    use gpui::TestAppContext;

    use super::*;
    use crate::state::testing::window_with;

    #[gpui::test]
    fn the_bin_of_a_mod_asks_first(cx: &mut TestAppContext) {
        let (_dir, tab, mut cx) = window_with(&["P"], cx, |window, cx| {
            let p = AppState::services(cx).profiles().get("p").unwrap();
            ModsTab::new(&p, window, cx)
        });
        let cx = &mut cx;
        let row = InstalledRow {
            installed: serde_json::from_value(serde_json::json!({
                "source": "modrinth", "project_id": "lib", "slug": "lib", "title": "Lib",
                "version_id": "v", "version_number": "1", "channel": "release",
                "file_name": "lib-1.jar", "explicit": true,
                "target": {"game_version": "1.21.1", "loader": "fabric"},
            }))
            .unwrap(),
            required_by: vec!["App".into()],
            other_target: false,
            file_missing: false,
        };
        let rows = cx.read(|cx| tab.read(cx).rows.clone());
        rows.update(cx, |_, cx| cx.emit(ModListEvent::Remove(Box::new(row))));
        cx.run_until_parked();
        assert!(cx.update(gpui_component::WindowExt::has_active_dialog));
    }
}
