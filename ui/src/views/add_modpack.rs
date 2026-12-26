//! Adding a modpack to a profile or to its server, besides the mods that
//! are there: the Modpacks tab of the Add mods dialog. The pack is chosen,
//! what it brings is shown, and it is installed as a job.

use std::path::PathBuf;
use std::sync::PoisonError;

use ferrite_app::Problem;
use ferrite_app::flows::modpack::{self, PreparedAdd};
use ferrite_app::jobs::CancelToken;
use ferrite_launcher::modpacks::{Added, AlreadyThere};
use ferrite_launcher::{
    ImportEvent, LauncherError, ModSource, ModpackError, PackFormat, PackRuns, PackSide,
    PackSource, Profile, Project, Target,
};
use gpui::{
    App, AppContext as _, Context, Entity, InteractiveElement as _, IntoElement,
    ParentElement as _, Render, StatefulInteractiveElement as _, Styled as _, Window, div,
    prelude::FluentBuilder as _, px,
};
use gpui_component::button::{Button, ButtonVariants as _};
use gpui_component::switch::Switch;
use gpui_component::{
    ActiveTheme as _, Disableable as _, Icon, Sizable as _, WindowExt as _, h_flex, v_flex,
};
use gpui_kit_assets::IconName;

use super::add_dialog::Collect;
use super::pack_picker::{PackPicker, PackVersions, Picked, VersionPicked, pack_facts, pack_head};
use super::problem::problem_panel;
use super::project_details::beside;
use super::server_tab::server_key;
use crate::background;
use crate::models::jobs::{JobKind, JobSpec, JobState, Reporter};
use crate::state::AppState;
use crate::strings as s;
use crate::widgets::help;

pub struct AddPackView {
    profile: Profile,
    runs: PackRuns,
    picker: Entity<PackPicker>,
    /// The chosen pack, and which reading of it is the newest.
    source: Option<PackSource>,
    reading: usize,
    is_reading: bool,
    prepared: Option<PreparedAdd>,
    versions: Option<Entity<PackVersions>>,
    optional: bool,
    problem: Option<Problem>,
    /// The pack is for something else than the profile.
    unfit: bool,
}

impl AddPackView {
    /// `collect` gets the chosen pack for a template instead of it being
    /// installed; `present` are the packs that the template has.
    pub fn new(
        profile: &Profile,
        runs: PackRuns,
        collect: Option<Collect>,
        present: Vec<(ModSource, String)>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let loader = profile.loader.as_ref().map(|l| l.kind);
        let files = collect.is_none();
        // A template is for profiles of any Minecraft version.
        let launcher = AppState::services(cx).launcher();
        let minecraft = files.then(|| launcher.minecraft_version(profile).ok());
        let minecraft = minecraft.flatten();
        let picker = cx.new(|cx| PackPicker::new(loader, minecraft, files, present, window, cx));
        if collect.is_none() {
            let (services, of) = (AppState::services(cx), profile.clone());
            let work = background::run(move || {
                modpack::projects_there(&services.launcher_for(&of), &of, runs)
            });
            let picker = picker.clone();
            cx.spawn(async move |_, cx| {
                // Without them a pack that is there is refused later.
                if let Ok(Ok(present)) = work.await {
                    picker.update(cx, |p, cx| p.set_present(present, cx));
                }
            })
            .detach();
        }
        cx.subscribe_in(
            &picker,
            window,
            move |this, _, picked: &Picked, window, cx| {
                if let (Some(collect), Some(project)) = (&collect, &picked.project) {
                    collect(vec![project.clone()], false, window, cx);
                    window.close_dialog(cx);
                    return;
                }
                this.versions = None;
                this.read(picked.source.clone(), picked.project.clone(), window, cx)
            },
        )
        .detach();
        Self {
            profile: profile.clone(),
            runs,
            picker,
            source: None,
            reading: 0,
            is_reading: false,
            prepared: None,
            versions: None,
            optional: true,
            problem: None,
            unfit: false,
        }
    }

    pub fn focus(&self, window: &mut Window, cx: &mut Context<Self>) {
        self.picker.update(cx, |p, cx| p.focus(window, cx));
    }

    /// Read the pack in a file that was dropped.
    pub fn take_file(&mut self, path: PathBuf, window: &mut Window, cx: &mut Context<Self>) {
        self.picker
            .update(cx, |p, cx| p.take_file(path, window, cx));
    }

    /// Get the pack and plan adding it.
    fn read(
        &mut self,
        source: PackSource,
        project: Option<Project>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let (services, profile, runs) = (AppState::services(cx), self.profile.clone(), self.runs);
        self.source = Some(source.clone());
        let skip_optional = !self.optional;
        let work = background::run(move || {
            modpack::prepare_add(
                &services.launcher_for(&profile),
                &source,
                &profile,
                runs,
                skip_optional,
                &CancelToken::new(),
                &|_| {},
            )
        });
        self.reading += 1;
        let number = self.reading;
        self.is_reading = true;
        self.problem = None;
        self.unfit = false;
        self.picker.update(cx, |p, cx| p.set_reading(true, cx));
        cx.notify();
        cx.spawn_in(window, async move |this, cx| {
            let result = work.await;
            this.update_in(cx, |this, window, cx| {
                if this.reading != number {
                    return;
                }
                this.is_reading = false;
                this.picker.update(cx, |p, cx| p.set_reading(false, cx));
                match result {
                    Ok(Ok(prepared)) => {
                        if let Some(project) = project {
                            this.offer_versions(&project, &prepared, window, cx);
                        }
                        this.prepared = Some(prepared);
                    }
                    Ok(Err(e)) => {
                        this.unfit = matches!(
                            &e,
                            LauncherError::Modpack(
                                ModpackError::OtherTarget { .. } | ModpackError::NoVersion { .. }
                            )
                        );
                        this.problem = Some(Problem::from_error(&e));
                    }
                    Err(e) => this.problem = Some(Problem::new(e)),
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    fn offer_versions(
        &mut self,
        project: &Project,
        prepared: &PreparedAdd,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let info = &prepared.plan.import.info;
        let target = self.profile.loader.as_ref();
        let target = target.map(|l| Target::new(info.minecraft.clone(), l.kind));
        let current = prepared.plan.import.version_id.clone();
        let (source, id) = (project.source, project.id.clone());
        let versions = cx.new(|cx| PackVersions::new(source, id, target, current, window, cx));
        cx.subscribe_in(
            &versions,
            window,
            |this, _, picked: &VersionPicked, window, cx| {
                this.read(picked.0.clone(), None, window, cx)
            },
        )
        .detach();
        self.versions = Some(versions);
    }

    fn set_optional(&mut self, on: bool, window: &mut Window, cx: &mut Context<Self>) {
        self.optional = on;
        if let Some(source) = self.source.clone() {
            self.read(source, None, window, cx);
        }
    }

    fn add(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(prepared) = self.prepared.take() else {
            return;
        };
        start_add(&self.profile, prepared, cx);
        window.close_dialog(cx);
    }

    fn render_preview(&self, prepared: &PreparedAdd, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme().clone();
        let plan = &prepared.plan;
        let import = &plan.import;
        let key = match self.runs {
            PackRuns::Client => self.profile.id.clone(),
            PackRuns::Server => server_key(&self.profile.id),
        };
        let busy = AppState::get(cx).jobs.read(cx).profile_busy(&key, cx);
        let optional = import.files.iter().any(|f| f.side == PackSide::Optional);
        let has_optional = self.runs == PackRuns::Client && (optional || !self.optional);
        let mut notes: Vec<String> = Vec::new();
        if !plan.already.is_empty() {
            notes.push(s::already_there(&titles(&plan.already)));
        }
        // The one it was made with may not be the one it is started with.
        let own = self.profile.loader.as_ref();
        if let (Some(pack), Some(own)) = (&import.loader, own)
            && let (Some(theirs), Some(ours)) = (&pack.version, &own.version)
            && theirs != ours
        {
            let name = own.kind.name();
            let (theirs, ours) = (format!("{name} {theirs}"), format!("{name} {ours}"));
            notes.push(s::other_loader_version(&theirs, &ours));
        }
        if self.runs == PackRuns::Server && import.info.format == PackFormat::CurseForge {
            notes.push(s::SERVER_PACK_SIDES.to_owned());
        }
        v_flex()
            .gap_3()
            .child(
                div()
                    .id("pack-preview")
                    .max_h(px(320.))
                    .overflow_y_scroll()
                    .child(
                        v_flex()
                            .gap_3()
                            .child(pack_head(&import.info, cx))
                            .child(pack_facts(import, Some((&self.profile, self.runs)), cx))
                            .children(notes.into_iter().map(|n| div().text_sm().child(n)))
                            .child(help(s::NOTHING_REPLACED, cx)),
                    ),
            )
            .children(self.versions.clone())
            .when(has_optional, |d| {
                d.child(
                    Switch::new("add-optional-files")
                        .small()
                        .checked(self.optional)
                        .label(s::INSTALL_OPTIONAL)
                        .disabled(self.is_reading)
                        .on_click(cx.listener(|this, on: &bool, window, cx| {
                            this.set_optional(*on, window, cx)
                        })),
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
                        Button::new("add-pack-back")
                            .ghost()
                            .icon(Icon::new(IconName::ChevronLeft))
                            .label(s::BACK)
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.picker.update(cx, |p, cx| p.came_back(cx));
                                this.prepared = None;
                                this.problem = None;
                                cx.notify();
                            })),
                    )
                    .child(
                        Button::new("add-pack")
                            .primary()
                            .icon(Icon::new(IconName::Plus))
                            .label(s::ADD_MODPACK)
                            .loading(self.is_reading)
                            .disabled(self.is_reading || busy)
                            .on_click(cx.listener(|this, _, window, cx| this.add(window, cx))),
                    ),
            )
    }
}

fn titles(already: &[AlreadyThere]) -> Vec<String> {
    let title = |a: &AlreadyThere| match a.off {
        true => s::title_off(&a.title),
        false => a.title.clone(),
    };
    already.iter().map(title).collect()
}

impl Render for AddPackView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let mut body = v_flex().gap_3();
        // Above everything: the results and the details fill the window.
        if let Some(problem) = &self.problem {
            body = body.child(problem_panel("add-pack", problem, Some(&self.profile), cx));
        }
        if let Some(source) = self.source.clone().filter(|_| self.unfit) {
            body = body.child(
                h_flex().justify_end().child(
                    Button::new("profile-from-pack")
                        .outline()
                        .label(s::PROFILE_FROM_PACK)
                        .on_click(move |_, window, cx| {
                            window.close_dialog(cx);
                            super::add_profile::open_with_pack(source.clone(), window, cx);
                        }),
                ),
            );
        }
        match &self.prepared {
            Some(prepared) => {
                let preview = self.render_preview(prepared, cx).into_any_element();
                // Those in the results are not of a pack from a file.
                let is_file = matches!(self.source, Some(PackSource::File(_)));
                let details = self.picker.read(cx).details().filter(|_| !is_file).cloned();
                body.child(beside(preview, details.as_ref(), window, cx))
            }
            None => body.child(self.picker.clone()),
        }
    }
}

/// Add the pack to the profile or its server, as a job.
fn start_add(profile: &Profile, mut prepared: PreparedAdd, cx: &mut App) {
    let services = AppState::services(cx);
    let downloads = AppState::downloads(cx).read(cx).lock();
    let runs = prepared.runs;
    let pack = prepared.plan.import.info.title();
    let place = match runs {
        PackRuns::Client => profile.name.clone(),
        PackRuns::Server => s::server_of(&profile.name),
    };
    let spec = JobSpec {
        kind: JobKind::Mods,
        title: s::job_add_pack(&pack, &place),
        profile: Some(match runs {
            PackRuns::Client => profile.id.clone(),
            PackRuns::Server => server_key(&profile.id),
        }),
        stop: None,
    };
    let known = prepared.plan.already.len();
    let profile = profile.clone();
    AppState::jobs(cx).update(cx, |jobs, cx| {
        jobs.start(
            spec,
            move |r: &Reporter<ImportEvent>| -> Result<(Added, usize), LauncherError> {
                let launcher = services.launcher_for(&profile);
                let on_event = |e| r.emit(e);
                let (added, _) = modpack::add(
                    &launcher,
                    &mut prepared,
                    &profile,
                    &[],
                    &r.cancel,
                    &on_event,
                )?;
                let mut missing = added.record.blocked.len();
                if missing > 0 {
                    // Not while the watch does the same. What cannot be
                    // looked for stays missing, and the watch tells why.
                    let _one = downloads.lock().unwrap_or_else(PoisonError::into_inner);
                    let folders = modpack::default_downloads();
                    if let Ok(filled) = launcher.fill_modpack(&profile, &folders) {
                        missing = filled.missing.len();
                    }
                }
                Ok((added, missing))
            },
            |job, e| match e {
                ImportEvent::Download(p) => job.progress.download(s::DOWNLOADING_PACK_FILES, &p),
                ImportEvent::Overrides { done, total } => {
                    job.progress.stage(s::COPYING_PACK_FILES);
                    job.progress.done = done as u64;
                    job.progress.total = total as u64;
                }
            },
            move |job, result, cx| match result {
                Ok((added, missing)) => {
                    let mods = added.record.files.iter().filter(|p| p.is_in("mods"));
                    job.notes.push(s::pack_added(&pack, mods.count()));
                    if added.already.len() > known {
                        let more = titles(&added.already[known..]);
                        job.notes.push(s::already_there(&more));
                    }
                    if !added.kept.is_empty() {
                        let kept: Vec<String> = added.kept.iter().map(|p| p.to_string()).collect();
                        job.notes.push(s::own_files_kept(&kept));
                    }
                    if !added.client_only.is_empty() {
                        job.notes.push(s::client_only_left_out(&added.client_only));
                    }
                    if missing > 0 {
                        job.warnings.push(s::missing_files(missing));
                        AppState::downloads(cx).update(cx, |d, cx| d.watch(cx));
                    }
                    JobState::Succeeded
                }
                Err(LauncherError::Modpack(ModpackError::Cancelled))
                | Err(LauncherError::Cancelled) => JobState::Cancelled,
                Err(e) => JobState::Failed(Problem::from_error(&e)),
            },
            cx,
        )
    });
}
