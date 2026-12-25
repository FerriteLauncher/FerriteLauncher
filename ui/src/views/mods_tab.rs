//! The Mods tab: installed mods, updates, the mods check, removing, and
//! the dependency overrides of a profile.

use std::collections::HashMap;
use std::ops::Range;
use std::path::PathBuf;

use ferrite_app::Problem;
use ferrite_app::flows::mods::{self, FoundUpdates, InstalledMods, InstalledRow, PlanAction};
use ferrite_launcher::{
    CulpritProblem, DependencyOverride, InstallPlan, LauncherError, ModCheckReport, ModUpdate,
    ModsError, PackRuns, Profile, UndoPlan, Update, overrides_file_for,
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
use gpui_component::scroll::ScrollableElement as _;
use gpui_component::{
    ActiveTheme as _, Disableable as _, Icon, Sizable as _, StyledExt as _, WindowExt as _, h_flex,
    v_flex,
};
use gpui_kit_assets::IconName;

use super::culprit::{Begin, CulpritPanel, open_setup};
use super::installed_mods::{ModList, ModListEvent};
use super::play::{report_lines, report_list};
use super::problem::problem_panel;
use crate::background;
use crate::models::downloads::FilesPlaced;
use crate::models::jobs::{Job, JobKind, JobSpec, JobState, Reporter};
use crate::rows::rows;
use crate::state::AppState;
use crate::strings as s;
use crate::widgets::help;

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
    for m in &plan.switch_on {
        let mut text = s::plan_switch_on(&m.title);
        if let Some(by) = &m.required_by {
            text = format!("{text} ({})", s::required_by(by));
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

/// How high the line of an update is, and how many show before they scroll.
/// The half one says that there are more.
const UPDATE_LINE: f32 = 28.;
const UPDATE_LINES: f32 = 8.5;

/// The line of an update in the panel.
fn update_line(u: &Update) -> String {
    let (old, new) = (&u.installed, &u.latest);
    let text = match old.version_id == new.id {
        // Picked for another Minecraft version, and it fits this one too.
        true => s::plan_reinstall(&old.title, &new.version_number),
        false => s::from_to(&old.title, &old.version_number, &new.version_number),
    };
    match mods::is_downloadable(u) {
        true => text,
        false => format!("{text} ({})", s::MANUAL_DOWNLOAD_ONLY),
    }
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
    rows: Entity<ModList>,
    mods_dir: Option<PathBuf>,
    /// Files of modpacks still to be downloaded by hand.
    missing_pack_files: usize,
    loading: bool,
    problem: Option<Problem>,
    updates: Option<FoundUpdates>,
    /// Goes up when `updates` are looked at again after the mods changed.
    /// What an earlier look found is out of date.
    updates_look: usize,
    /// They are being looked at again.
    updates_wait: bool,
    /// The jar whose update is being planned.
    updating: Option<String>,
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
        let runs = PackRuns::Client;
        let rows = cx.new(|cx| ModList::new(profile.id.clone(), runs, window, cx));
        cx.subscribe_in(&rows, window, |this, _, event, window, cx| match event {
            ModListEvent::Changed => this.reload(cx),
            ModListEvent::Remove(row) => {
                let tab = cx.entity().downgrade();
                if let Some(p) = this.profile(cx) {
                    open_remove(&p, (**row).clone(), tab, window, cx);
                }
            }
            ModListEvent::Update(file) => this.update_one(file.clone(), window, cx),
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
            rows,
            mods_dir: None,
            missing_pack_files: 0,
            loading: false,
            problem: None,
            updates: None,
            updates_look: 0,
            updates_wait: false,
            updating: None,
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
        let made_for = self.loaded_for.replace(key(&profile));
        if made_for != self.loaded_for {
            // Other versions fit now.
            self.updates = None;
        }
        // Until they are looked at again below.
        self.updates_look += 1;
        self.updates_wait = true;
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
            let missing = launcher.blocked_pack_files(&profile).len();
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
                        this.rows
                            .update(cx, |r, cx| r.show(list.clone(), dir.clone(), cx));
                        this.list = Some(list);
                        this.mods_dir = Some(dir);
                        this.missing_pack_files = missing;
                        this.problem = None;
                        this.look_at_updates(cx);
                    }
                    Ok(Err(e)) => this.cannot_read(Problem::from_error(&e)),
                    Err(e) => this.cannot_read(Problem::new(e)),
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    fn cannot_read(&mut self, problem: Problem) {
        self.problem = Some(problem);
        self.updates = None;
        self.updates_wait = false;
    }

    /// Leave out of the found updates what the mods folder, which may have
    /// changed, has no more use for. The others stay on offer.
    fn look_at_updates(&mut self, cx: &mut Context<Self>) {
        let (Some(profile), Some(found)) = (self.profile(cx), self.updates.clone()) else {
            self.updates_wait = false;
            return;
        };
        let services = AppState::services(cx);
        let work = background::run(move || -> Result<Option<FoundUpdates>, LauncherError> {
            let mods = services.launcher_for(&profile).mods(&profile)?;
            Ok(found.left(&mods)?)
        });
        self.updates_look += 1;
        self.updates_wait = true;
        let look = self.updates_look;
        cx.spawn(async move |this, cx| {
            let result = work.await;
            this.update(cx, |this, cx| {
                if this.updates_look != look {
                    return;
                }
                this.updates_wait = false;
                this.updates = match result {
                    Ok(Ok(left)) => left,
                    Ok(Err(e)) => {
                        this.problem = Some(Problem::from_error(&e));
                        None
                    }
                    Err(e) => {
                        this.problem = Some(Problem::new(e));
                        None
                    }
                };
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

    fn check_updates(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(profile) = self.profile(cx) else {
            return;
        };
        let services = AppState::services(cx);
        let work = background::run(move || -> Result<Option<FoundUpdates>, LauncherError> {
            let mods = services.launcher_for(&profile).mods(&profile)?;
            Ok(FoundUpdates::find(&mods)?)
        });
        let look = self.updates_look;
        self.checking_updates = true;
        self.updates = None;
        self.problem = None;
        cx.notify();
        cx.spawn_in(window, async move |this, cx| {
            let result = work.await;
            this.update_in(cx, |this, window, cx| {
                this.checking_updates = false;
                match result {
                    Ok(Ok(Some(found))) => {
                        this.updates = Some(found);
                        // The mods changed meanwhile.
                        if this.updates_look != look {
                            this.look_at_updates(cx);
                        }
                    }
                    Ok(Ok(None)) => {
                        window.push_notification(Notification::success(s::ALL_UP_TO_DATE), cx)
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
        let Some(profile) = self.profile(cx) else {
            return;
        };
        if let Some(Ok(plan)) = self.updates.as_ref().map(|f| &f.all) {
            start_apply(&profile, plan.clone(), cx);
            cx.notify();
        }
    }

    /// Update only the mod in the jar `file`. When that changes more than
    /// this mod, or something would not fit any more, a dialog says so first.
    fn update_one(&mut self, file: String, window: &mut Window, cx: &mut Context<Self>) {
        let (Some(profile), Some(found)) = (self.profile(cx), self.updates.clone()) else {
            return;
        };
        if self.updating.is_some() || self.busy(cx) {
            return;
        }
        let Some(update) = found.of_file(&file).cloned() else {
            return;
        };
        let title = update.installed.title.clone();
        let (services, p) = (AppState::services(cx), profile.clone());
        let others = found.updates;
        let work = background::run(move || {
            let launcher = services.launcher_for(&p);
            launcher.plan_mod_update(&p, &[update], &others)
        });
        // The panel tells these already.
        let told = found.all.map(|plan| plan.notes).unwrap_or_default();
        self.updating = Some(file);
        self.problem = None;
        cx.notify();
        cx.spawn_in(window, async move |this, cx| {
            let result = work.await;
            this.update_in(cx, |this, window, cx| {
                this.updating = None;
                cx.notify();
                match result {
                    // Other work began meanwhile.
                    Ok(Ok(_)) if this.busy(cx) => {}
                    Ok(Ok(update)) => {
                        let new_note = |n| !told.contains(n);
                        if update.is_plain() && !update.plan.notes.iter().any(new_note) {
                            start_apply(&profile, update.plan, cx);
                        } else {
                            open_update(&profile, title, update, window, cx);
                        }
                    }
                    Ok(Err(e)) => this.problem = Some(Problem::from_error(&e)),
                    Err(e) => this.problem = Some(Problem::new(e)),
                }
            })
            .ok();
        })
        .detach();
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

    /// The line of the update at each place in `range`, with its button.
    fn update_lines(&self, range: Range<usize>, cx: &mut Context<Self>) -> Vec<gpui::Div> {
        let wait = self.busy(cx) || self.updates_wait || self.updating.is_some();
        let found = self.updates.iter().flat_map(|f| &f.updates);
        let found = found.enumerate().skip(range.start).take(range.len());
        let line = |(i, u): (usize, &Update)| {
            let file = u.installed.file_name.clone();
            let button = mods::is_downloadable(u).then(|| {
                Button::new(("update-one", i))
                    .xsmall()
                    .outline()
                    .label(s::UPDATE)
                    .loading(self.updating.as_ref() == Some(&file))
                    .disabled(wait)
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.update_one(file.clone(), window, cx)
                    }))
            });
            h_flex()
                .h(px(UPDATE_LINE))
                .w_full()
                .gap_2()
                // Room for the scrollbar, which lies on top.
                .pr_3()
                .text_sm()
                .child(Icon::new(IconName::Dot).small().flex_none())
                .child(div().flex_1().min_w_0().truncate().child(update_line(u)))
                .children(button)
        };
        found.map(line).collect()
    }

    fn render_updates(&self, found: &FoundUpdates, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme().clone();
        let wait = self.busy(cx) || self.updates_wait || self.updating.is_some();
        let n = found.updates.len();
        let build = cx.processor(|this, range: Range<usize>, _, cx| this.update_lines(range, cx));
        let list = v_flex()
            .h(px(UPDATE_LINE * UPDATE_LINES.min(n as f32)))
            .overflow_y_scrollbar()
            .id("updates")
            .child(rows(n, px(UPDATE_LINE), build));
        // What making all of them does besides.
        let besides = found.all.as_ref().ok().map(|plan| {
            let mut plan = plan.clone();
            plan.mods.retain(|m| m.replaces.is_none());
            plan
        });
        let besides = besides.filter(|plan| !plan_lines(plan).is_empty());
        let problem = found.all.as_ref().err().filter(|_| n > 1);
        v_flex()
            .gap_2()
            .p_3()
            .rounded(theme.radius)
            .border_1()
            .border_color(theme.primary.opacity(0.5))
            .bg(theme.primary.opacity(0.06))
            .child(div().text_sm().font_medium().child(s::updates_found(n)))
            .child(list)
            .when_some(besides, |d, plan| d.child(plan_panel(&plan, cx)))
            .when_some(problem, |d, p| {
                d.child(div().text_sm().child(s::NOT_ALL_AT_ONCE))
                    .child(problem_panel("updates", p, None, cx))
            })
            .child(
                h_flex()
                    .gap_2()
                    .when(n > 1, |d| {
                        d.child(
                            Button::new("update-all")
                                .small()
                                .primary()
                                .label(s::UPDATE_ALL)
                                .disabled(wait || found.all.is_err())
                                .on_click(cx.listener(|this, _, _, cx| this.update_all(cx))),
                        )
                    })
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

    /// Have the rows of the list offer the updates too.
    fn offer_updates(&self, cx: &mut Context<Self>) {
        let found = self.updates.iter().flat_map(|f| &f.updates);
        let offers: HashMap<String, String> = found
            .filter(|u| mods::is_downloadable(u))
            .map(|u| {
                let to = u.latest.version_number.clone();
                (u.installed.file_name.clone(), to)
            })
            .collect();
        let (wait, updating) = (self.updates_wait, self.updating.clone());
        self.rows
            .update(cx, |r, cx| r.offer_updates(offers, wait, updating, cx));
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
            .child(report_list("mods-report", report, cx))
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
                            .on_click(move |_, window, cx| {
                                super::import_modpack::open_missing(&p, window, cx);
                            }),
                    ),
            );
        }
        if let Some(problem) = &self.problem {
            body = body.child(problem_panel("mods", problem, Some(&profile), cx));
        }
        if let Some(found) = &self.updates {
            body = body.child(self.render_updates(found, cx));
        }
        // Below the updates, whose buttons then stay in place when one of
        // them was made.
        if let Some(plan) = &self.last_update {
            let busy = self.busy(cx);
            body = body.child(super::mod_undo::last_update(plan, &profile, busy, cx));
        }
        if let Some(report) = &self.report {
            body = body.child(self.render_report(report, cx));
        }
        match &self.list {
            Some(_) => {
                let busy = self.busy(cx);
                self.rows.update(cx, |r, cx| r.set_locked(busy, cx));
                self.offer_updates(cx);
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

/// Ask before `title` is updated, with what else that does.
fn open_update(
    profile: &Profile,
    title: String,
    update: ModUpdate,
    window: &mut Window,
    cx: &mut App,
) {
    let name = s::update_mod(&title);
    let view = cx.new(|_| UpdateView {
        profile: profile.clone(),
        title,
        update,
    });
    window.open_dialog(cx, move |d, _, _| {
        crate::widgets::enter_for_focused(d)
            .title(name.clone())
            .w(px(520.))
            .child(view.clone())
    });
}

struct UpdateView {
    profile: Profile,
    title: String,
    update: ModUpdate,
}

impl Render for UpdateView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme().clone();
        let update = &self.update;
        let fits = update.problems.is_empty() && update.plan.missing.is_empty();
        let problems = update.problems.iter().map(|p| {
            let who = p.mod_id.as_deref().unwrap_or(&p.file);
            div().child(format!("{who}: {}", p.message()))
        });
        v_flex()
            .gap_3()
            .when(!update.along.is_empty(), |d| {
                let text = s::updated_along(&self.title, &update.along);
                d.child(div().text_sm().child(text))
            })
            .child(plan_panel(&update.plan, cx))
            .when(!update.problems.is_empty(), |d| {
                d.child(
                    v_flex()
                        .gap_1()
                        .text_sm()
                        .child(
                            h_flex()
                                .gap_2()
                                .font_medium()
                                .child(
                                    Icon::new(IconName::TriangleAlert)
                                        .small()
                                        .text_color(theme.warning),
                                )
                                .child(s::MAY_NOT_START),
                        )
                        .children(problems),
                )
            })
            .child(
                h_flex()
                    .justify_end()
                    .gap_2()
                    .child(
                        Button::new("update-cancel")
                            .ghost()
                            .label(s::CANCEL)
                            .on_click(|_, window, cx| window.close_dialog(cx)),
                    )
                    .child(
                        Button::new("update-mod")
                            .label(if fits { s::UPDATE } else { s::UPDATE_ANYWAY })
                            .map(|b| if fits { b.primary() } else { b.outline() })
                            .on_click(cx.listener(|this, _, window, cx| {
                                window.close_dialog(cx);
                                start_apply(&this.profile, this.update.plan.clone(), cx);
                            })),
                    ),
            )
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

#[cfg(test)]
mod tests {
    use std::fs;
    use std::path::Path;
    use std::sync::Arc;

    use ferrite_launcher::{LoaderSetting, ModLoader};
    use ferrite_net::Client;
    use ferrite_net::memory::MemoryTransport;
    use gpui::TestAppContext;
    use serde_json::{Value, json};

    use super::*;
    use crate::state::testing::{wait_for, window_with_net};

    const MODRINTH: &str = "http://127.0.0.1:9/modrinth";

    /// Version `n` of the mod `id`, which requires the mods `needs`.
    fn version(id: &str, n: usize, needs: &[&str]) -> Value {
        let need = |p: &&str| json!({"project_id": p, "dependency_type": "required"});
        json!({
            "id": format!("{id}{n}"), "project_id": id, "name": id, "version_number": n.to_string(),
            "version_type": "release", "game_versions": ["1.21.1"], "loaders": ["fabric"],
            "date_published": format!("2024-01-0{n}T00:00:00Z"),
            "files": [{"url": format!("{MODRINTH}/{id}-{n}.jar"), "filename": format!("{id}-{n}.jar"),
                "primary": true, "size": 3, "hashes": {}}],
            "dependencies": needs.iter().map(need).collect::<Vec<_>>(),
        })
    }

    fn serve(net: &MemoryTransport, id: &str, versions: &[Value]) {
        let project = json!({"id": id, "slug": id, "title": id, "description": "",
            "downloads": 1, "project_type": "mod"});
        let project = project.to_string();
        net.route(&format!("{MODRINTH}/project/{id}"), 200, project);
        let query = "loaders=%5B%22fabric%22%5D&game_versions=%5B%221.21.1%22%5D";
        let url = format!("{MODRINTH}/project/{id}/version?{query}");
        net.route(&url, 200, json!(versions).to_string());
        for n in 1..=versions.len() {
            net.route(&format!("{MODRINTH}/{id}-{n}.jar"), 200, "jar");
        }
    }

    fn jars(game: &Path) -> Vec<String> {
        let names = fs::read_dir(game.join("mods")).unwrap();
        let mut names: Vec<String> = names
            .map(|e| e.unwrap().file_name().into_string().unwrap())
            .collect();
        names.sort();
        names
    }

    #[gpui::test]
    fn one_mod_is_updated_and_the_others_stay_on_offer(cx: &mut TestAppContext) {
        let net = Arc::new(MemoryTransport::new());
        for id in ["a", "b"] {
            serve(&net, id, &[version(id, 1, &[]), version(id, 2, &[])]);
        }
        serve(&net, "c", &[version("c", 1, &[]), version("c", 2, &["d"])]);
        serve(&net, "d", &[version("d", 1, &[])]);
        let client = Client::new(net);
        let (_dir, tab, mut cx) = window_with_net(&["P"], client, cx, |window, cx| {
            let services = AppState::services(cx);
            let mut p = services.profiles().get("p").unwrap();
            p.loader = Some(LoaderSetting {
                kind: ModLoader::Fabric,
                version: None,
            });
            services.profiles().save(&p).unwrap();
            let mods = services.launcher_for(&p).mods(&p).unwrap();
            let entry = |id: &str| {
                json!({"source": "modrinth", "project_id": id, "title": id,
                    "version_id": format!("{id}1"), "version_number": "1", "channel": "release",
                    "file_name": format!("{id}-1.jar"), "explicit": true,
                    "target": {"game_version": "1.21.1", "loader": "fabric"}})
            };
            let manifest = json!({"schema": 1, "mods": (["a", "b", "c"].map(entry))});
            mods.save_manifest(&serde_json::from_value(manifest).unwrap())
                .unwrap();
            fs::create_dir_all(mods.mods_dir()).unwrap();
            for id in ["a", "b", "c"] {
                fs::write(mods.mods_dir().join(format!("{id}-1.jar")), "old").unwrap();
            }
            let profiles = AppState::get(cx).profiles.clone();
            profiles.update(cx, |m, cx| m.put(p.clone(), cx));
            ModsTab::new(&p, window, cx)
        });
        let cx = &mut cx;
        let game = cx.update(|_, cx| {
            let services = AppState::services(cx);
            services.launcher().layout().instance_dir("p")
        });
        let offered = |t: &ModsTab| -> Vec<String> {
            let updates = t.updates.iter().flat_map(|f| &f.updates);
            updates.map(|u| u.installed.title.clone()).collect()
        };
        wait_for(cx, |cx| !tab.read(cx).loading);
        cx.update(|window, cx| tab.update(cx, |t, cx| t.check_updates(window, cx)));
        wait_for(cx, |cx| !tab.read(cx).checking_updates);
        tab.read_with(cx, |t, _| {
            assert!(t.problem.is_none(), "{:?}", t.problem);
            assert_eq!(offered(t), ["a", "b", "c"]);
        });

        // One click is enough for a mod that changes nothing else.
        cx.update(|window, cx| tab.update(cx, |t, cx| t.update_one("a-1.jar".into(), window, cx)));
        let done = |cx: &App| {
            let t = tab.read(cx);
            t.updating.is_none() && !t.busy(cx) && !t.loading && !t.updates_wait
        };
        wait_for(cx, |cx| done(cx) && offered(tab.read(cx)).len() == 2);
        assert_eq!(jars(&game), ["a-2.jar", "b-1.jar", "c-1.jar"]);
        tab.read_with(cx, |t, _| {
            assert!(t.problem.is_none(), "{:?}", t.problem);
            assert_eq!(offered(t), ["b", "c"]);
            assert_eq!(
                t.updates.as_ref().unwrap().all.as_ref().unwrap().mods.len(),
                3
            );
        });
        assert!(!cx.update(gpui_component::WindowExt::has_active_dialog));

        // This one brings another mod, so it asks first.
        cx.update(|window, cx| tab.update(cx, |t, cx| t.update_one("c-1.jar".into(), window, cx)));
        wait_for(cx, done);
        assert!(cx.update(gpui_component::WindowExt::has_active_dialog));
        assert_eq!(jars(&game), ["a-2.jar", "b-1.jar", "c-1.jar"]);

        // A mod that is gone is no more on offer.
        cx.update(|_, cx| {
            let services = AppState::services(cx);
            let p = services.profiles().get("p").unwrap();
            let mods = services.launcher_for(&p).mods(&p).unwrap();
            mods.remove("b", None, false, false).unwrap();
            tab.update(cx, |t, cx| t.reload(cx));
        });
        wait_for(cx, |cx| done(cx) && offered(tab.read(cx)).len() == 1);
        tab.read_with(cx, |t, _| assert_eq!(offered(t), ["c"]));
    }
}
