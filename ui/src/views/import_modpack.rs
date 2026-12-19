//! The Import modpack dialog: get a pack (file, Modrinth or CurseForge),
//! show what it installs and the profile it becomes, import it as a job,
//! and finish with the files that have to be downloaded by hand.

use std::path::PathBuf;

use ferrite_app::Problem;
use ferrite_app::flows::modpack::{self, Imported, Prepared};
use ferrite_app::jobs::CancelToken;
use ferrite_launcher::{
    BlockedFile, ImportEvent, LauncherError, LeftOutReason, PackSide, PackSource, Profile,
};
use gpui::{
    App, AppContext as _, ClipboardItem, Context, Entity, ExternalPaths, InteractiveElement as _,
    IntoElement, ParentElement as _, PathPromptOptions, Render, SharedString, Styled as _, Window,
    div, prelude::FluentBuilder as _, px,
};
use gpui_component::button::{Button, ButtonGroup, ButtonVariants as _};
use gpui_component::input::{Input, InputEvent, InputState};
use gpui_component::notification::Notification;
use gpui_component::progress::Progress;
use gpui_component::switch::Switch;
use gpui_component::{
    ActiveTheme as _, Disableable as _, Icon, Selectable as _, Sizable as _, StyledExt as _,
    WindowExt as _, h_flex, v_flex,
};
use gpui_kit_assets::IconName;

use super::new_profile::check_panel;
use super::problem::problem_panel;
use super::shell::Route;
use crate::background;
use crate::models::jobs::{Job, JobKind, JobSpec, JobState, Reporter};
use crate::state::AppState;
use crate::strings as s;
use crate::widgets::help;

pub fn open(window: &mut Window, cx: &mut App) {
    let view = cx.new(|cx| ImportView::new(window, cx));
    window.open_dialog(cx, move |d, _, _| {
        d.title(s::IMPORT_MODPACK).w(px(620.)).child(view.clone())
    });
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum From {
    File,
    Modrinth,
    CurseForge,
}

enum Done {
    Imported {
        profile: Box<Profile>,
        missing: usize,
    },
    Failed(Problem),
}

pub struct ImportView {
    from: From,
    path: Entity<InputState>,
    project: Entity<InputState>,
    version: Entity<InputState>,
    reading: bool,
    prepared: Option<Prepared>,
    optional: bool,
    replanning: bool,
    name: Entity<InputState>,
    problem: Option<Problem>,
    job: Option<Entity<Job>>,
    done: Option<Done>,
    missing: Option<Entity<MissingFilesView>>,
}

impl ImportView {
    fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let input = |placeholder: &'static str, window: &mut Window, cx: &mut Context<Self>| {
            cx.new(|cx| InputState::new(window, cx).placeholder(placeholder))
        };
        let path = input(s::PACK_FILE_PLACEHOLDER, window, cx);
        path.update(cx, |p, cx| p.focus(window, cx));
        let project = input(s::PACK_PROJECT_PLACEHOLDER, window, cx);
        for i in [&path, &project] {
            // Read pack is enabled once something is typed; Enter reads.
            cx.subscribe_in(i, window, |this, _, e: &InputEvent, window, cx| match e {
                InputEvent::PressEnter { .. } => this.read(window, cx),
                _ => cx.notify(),
            })
            .detach();
        }
        Self {
            from: From::File,
            path,
            project,
            version: input(s::PACK_VERSION_PLACEHOLDER, window, cx),
            reading: false,
            prepared: None,
            optional: true,
            replanning: false,
            name: input(s::IMPORT_PROFILE_NAME, window, cx),
            problem: None,
            job: None,
            done: None,
            missing: None,
        }
    }

    fn source(&self, cx: &App) -> Option<PackSource> {
        let text = |i: &Entity<InputState>| i.read(cx).value().trim().to_owned();
        let version = Some(text(&self.version)).filter(|v| !v.is_empty());
        match self.from {
            From::File => {
                let path = text(&self.path);
                (!path.is_empty()).then(|| PackSource::File(PathBuf::from(path)))
            }
            From::Modrinth => Some(text(&self.project))
                .filter(|p| !p.is_empty())
                .map(|project| PackSource::Modrinth { project, version }),
            From::CurseForge => {
                Some(text(&self.project))
                    .filter(|p| !p.is_empty())
                    .map(|project| PackSource::CurseForge {
                        project,
                        file: version,
                    })
            }
        }
    }

    fn read(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(source) = self.source(cx).filter(|_| !self.reading) else {
            return;
        };
        let (services, skip_optional) = (AppState::services(cx), !self.optional);
        let work = background::run(move || {
            modpack::prepare(
                &services.launcher(),
                &source,
                skip_optional,
                None,
                &CancelToken::new(),
                &|_| {},
            )
        });
        self.reading = true;
        self.problem = None;
        cx.notify();
        cx.spawn_in(window, async move |this, cx| {
            let result = work.await;
            this.update_in(cx, |this, window, cx| {
                this.reading = false;
                match result {
                    Ok(Ok(prepared)) => {
                        let name = prepared.profile.name.clone();
                        this.name.update(cx, |n, cx| n.set_value(name, window, cx));
                        this.prepared = Some(prepared);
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

    fn set_optional(&mut self, on: bool, cx: &mut Context<Self>) {
        let Some(mut prepared) = self.prepared.take() else {
            return;
        };
        self.optional = on;
        let services = AppState::services(cx);
        let work = background::run(move || {
            let result = modpack::replan(&services.launcher(), &mut prepared, !on);
            (prepared, result)
        });
        self.replanning = true;
        cx.notify();
        cx.spawn(async move |this, cx| {
            let result = work.await;
            this.update(cx, |this, cx| {
                this.replanning = false;
                match result {
                    Ok((prepared, outcome)) => {
                        this.prepared = Some(prepared);
                        if let Err(e) = outcome {
                            this.problem = Some(Problem::from_error(&e));
                        }
                    }
                    Err(e) => this.problem = Some(Problem::new(e)),
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    fn import(&mut self, cx: &mut Context<Self>) {
        let Some(mut prepared) = self.prepared.take() else {
            return;
        };
        let typed = self.name.read(cx).value().trim().to_owned();
        let name = (!typed.is_empty() && typed != prepared.profile.name).then_some(typed);
        let services = AppState::services(cx);
        let view = cx.entity().downgrade();
        let spec = JobSpec {
            kind: JobKind::Import,
            title: s::job_import(&prepared.plan.info.title()),
            profile: None,
            stop: None,
        };
        let job = AppState::jobs(cx).update(cx, |jobs, cx| {
            jobs.start(
                spec,
                move |r: &Reporter<ImportEvent>| -> Result<Imported, LauncherError> {
                    modpack::import(
                        &services.launcher(),
                        &mut prepared.pack,
                        &prepared.plan,
                        name.as_deref(),
                        &modpack::default_downloads(),
                        &r.cancel,
                        &|e| r.emit(e),
                    )
                },
                |job, e| match e {
                    ImportEvent::Download(p) => {
                        job.progress.download(s::DOWNLOADING_PACK_FILES, &p)
                    }
                    ImportEvent::Overrides { done, total } => {
                        job.progress.stage(s::COPYING_PACK_FILES);
                        job.progress.done = done as u64;
                        job.progress.total = total as u64;
                    }
                },
                move |job, result, cx| {
                    let profiles = AppState::get(cx).profiles.clone();
                    profiles.update(cx, |m, cx| m.reload(cx));
                    let (state, done) = match result {
                        Ok(imported) => {
                            job.notes.push(s::imported_as(&imported.profile.name));
                            let missing = imported.missing().len();
                            if missing > 0 {
                                job.warnings.push(s::missing_files(missing));
                            }
                            (
                                JobState::Succeeded,
                                Done::Imported {
                                    profile: Box::new(imported.profile),
                                    missing,
                                },
                            )
                        }
                        Err(LauncherError::Cancelled) => (
                            JobState::Cancelled,
                            Done::Failed(Problem::new(s::IMPORT_FAILED)),
                        ),
                        Err(e) => {
                            let problem = Problem::from_error(&e);
                            (JobState::Failed(problem.clone()), Done::Failed(problem))
                        }
                    };
                    view.update(cx, |v, cx| {
                        v.done = Some(done);
                        cx.notify();
                    })
                    .ok();
                    state
                },
                cx,
            )
        });
        cx.observe(&job, |_, _, cx| cx.notify()).detach();
        self.job = Some(job);
        cx.notify();
    }

    fn pick_file(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let paths = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: Some(s::IMPORT_MODPACK.into()),
        });
        cx.spawn_in(window, async move |this, cx| {
            let picked = paths.await;
            this.update_in(cx, |this, window, cx| match picked {
                Ok(Ok(Some(paths))) => {
                    if let Some(p) = paths.into_iter().next() {
                        this.set_path(p, window, cx);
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

    fn set_path(&mut self, path: PathBuf, window: &mut Window, cx: &mut Context<Self>) {
        self.from = From::File;
        self.path.update(cx, |p, cx| {
            p.set_value(path.display().to_string(), window, cx)
        });
        self.read(window, cx);
    }

    fn render_source(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let from = self.from;
        let mut body = v_flex().gap_3().child(
            ButtonGroup::new("pack-from")
                .small()
                .child(
                    Button::new("from-file")
                        .label(s::PACK_FILE)
                        .selected(from == From::File),
                )
                .child(
                    Button::new("from-modrinth")
                        .label("Modrinth")
                        .selected(from == From::Modrinth),
                )
                .child(
                    Button::new("from-curseforge")
                        .label("CurseForge")
                        .selected(from == From::CurseForge),
                )
                .on_click(cx.listener(|this, sel: &Vec<usize>, _, cx| {
                    if let Some(i) = sel.first() {
                        this.from = [From::File, From::Modrinth, From::CurseForge][*i];
                        cx.notify();
                    }
                })),
        );
        body = match from {
            From::File => body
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
                .child(help(s::PACK_FILE_HELP, cx)),
            From::Modrinth | From::CurseForge => body
                .child(Input::new(&self.project))
                .child(Input::new(&self.version)),
        };
        body.child(
            h_flex().justify_end().child(
                Button::new("read-pack")
                    .primary()
                    .label(s::READ_PACK)
                    .loading(self.reading)
                    .disabled(self.reading || self.source(cx).is_none())
                    .on_click(cx.listener(|this, _, window, cx| this.read(window, cx))),
            ),
        )
        .when(self.reading, |d| d.child(help(s::READING_PACK, cx)))
    }

    fn render_preview(&self, prepared: &Prepared, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme().clone();
        let plan = &prepared.plan;
        let info = &plan.info;
        let loader = info
            .loader
            .as_ref()
            .map_or(s::VANILLA.to_owned(), |l| l.to_string());
        let optional: Vec<String> = plan
            .files
            .iter()
            .filter(|f| f.side == PackSide::Optional)
            .map(|f| f.path.file_name().to_owned())
            .collect();
        let optional_left: Vec<String> = plan
            .left_out
            .iter()
            .filter(|l| l.reason == LeftOutReason::Optional)
            .map(|l| l.what.clone())
            .collect();
        let has_optional = !optional.is_empty() || !optional_left.is_empty();
        let mut facts = v_flex()
            .gap_1()
            .text_sm()
            .child(s::pack_downloads(plan.files.len(), plan.download_bytes()))
            .child(s::pack_overrides(plan.override_files));
        for l in &plan.left_out {
            let why = match l.reason {
                LeftOutReason::ServerOnly => s::LEFT_OUT_SERVER,
                LeftOutReason::Optional => s::LEFT_OUT_OPTIONAL,
                LeftOutReason::Disabled => s::LEFT_OUT_DISABLED,
            };
            facts = facts.child(
                div()
                    .text_color(theme.muted_foreground)
                    .child(s::left_out(&l.what, why)),
            );
        }
        if let Some(mb) = plan.recommended_ram_mb {
            facts = facts.child(s::recommended_memory(mb));
        }
        if !plan.blocked.is_empty() {
            facts = facts.child(
                div()
                    .text_color(theme.warning)
                    .child(s::blocked_files(plan.blocked.len())),
            );
        }
        for n in &plan.notes {
            facts = facts.child(div().text_color(theme.warning).child(n.clone()));
        }
        let check_ok = prepared.check.is_ok();
        v_flex()
            .gap_3()
            .child(
                v_flex()
                    .child(div().text_base().font_semibold().child(info.title()))
                    .child(
                        div()
                            .text_sm()
                            .text_color(theme.muted_foreground)
                            .child(s::pack_for(&info.minecraft, &loader))
                            .when_some(info.author.clone(), |d, a| d.child(s::pack_by(&a))),
                    )
                    .when_some(info.summary.clone(), |d, summary| {
                        d.child(div().text_sm().child(summary))
                    }),
            )
            .child(facts)
            .when(has_optional, |d| {
                d.child(
                    v_flex()
                        .gap_1()
                        .child(
                            Switch::new("optional-files")
                                .small()
                                .checked(self.optional)
                                .label(s::INSTALL_OPTIONAL)
                                .disabled(self.replanning)
                                .on_click(
                                    cx.listener(|this, on: &bool, _, cx| {
                                        this.set_optional(*on, cx)
                                    }),
                                ),
                        )
                        .when(!optional.is_empty(), |d| {
                            d.child(help(
                                s::optional_files(optional.len(), &optional.join(", ")),
                                cx,
                            ))
                        }),
                )
            })
            .child(
                h_flex()
                    .gap_3()
                    .child(div().w(px(110.)).text_sm().child(s::IMPORT_PROFILE_NAME))
                    .child(div().flex_1().child(Input::new(&self.name))),
            )
            .when(!check_ok, |d| d.child(check_panel(&prepared.check, cx)))
            .child(
                h_flex()
                    .gap_2()
                    .justify_end()
                    .child(
                        Button::new("pack-back")
                            .ghost()
                            .icon(Icon::new(IconName::ChevronLeft))
                            .label(s::BACK)
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.prepared = None;
                                cx.notify();
                            })),
                    )
                    .child(
                        Button::new("import-pack")
                            .map(|b| if check_ok { b.primary() } else { b.outline() })
                            .icon(Icon::new(IconName::Download))
                            .label(if check_ok {
                                s::IMPORT
                            } else {
                                s::IMPORT_ANYWAY
                            })
                            .disabled(self.replanning)
                            .on_click(cx.listener(|this, _, _, cx| this.import(cx))),
                    ),
            )
    }

    fn render_job(
        &mut self,
        job: &Entity<Job>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> gpui::AnyElement {
        let theme = cx.theme().clone();
        match &self.done {
            None => {
                let j = job.read(cx);
                let p = j.progress.clone();
                let job = job.clone();
                v_flex()
                    .gap_2()
                    .child(div().text_sm().font_medium().child(j.title.clone()))
                    .child(
                        h_flex()
                            .justify_between()
                            .text_sm()
                            .child(if p.stage.is_empty() {
                                s::IMPORTING.to_owned()
                            } else {
                                p.stage.clone()
                            })
                            .when_some(p.fraction(), |d, f| {
                                d.child(
                                    div()
                                        .text_color(theme.muted_foreground)
                                        .child(format!("{:.0}%", f * 100.0)),
                                )
                            }),
                    )
                    .child(
                        Progress::new("import-progress")
                            .value(p.fraction().map_or(0.0, |f| f * 100.0))
                            .loading(p.fraction().is_none()),
                    )
                    .child(
                        h_flex().justify_end().child(
                            Button::new("cancel-import")
                                .ghost()
                                .label(s::CANCEL)
                                .on_click(move |_, _, cx| job.read(cx).cancel.cancel()),
                        ),
                    )
                    .into_any_element()
            }
            Some(Done::Failed(problem)) => {
                problem_panel("import", problem, None, cx).into_any_element()
            }
            Some(Done::Imported { profile, missing }) => {
                let p = (**profile).clone();
                if *missing > 0 && self.missing.is_none() {
                    let view = cx.new(|cx| MissingFilesView::new(&p, window, cx));
                    self.missing = Some(view);
                }
                let id = p.id.clone();
                v_flex()
                    .gap_3()
                    .child(
                        h_flex()
                            .gap_2()
                            .text_sm()
                            .child(Icon::new(IconName::CircleCheck).text_color(theme.success))
                            .child(s::imported_as(&p.name)),
                    )
                    .when_some(self.missing.clone(), |d, m| d.child(m))
                    .when(*missing == 0, |d| d.child(help(s::IMPORTED_ALL, cx)))
                    .child(
                        h_flex().justify_end().child(
                            Button::new("open-imported")
                                .primary()
                                .label(s::OPEN_PROFILE)
                                .on_click(move |_, window, cx| {
                                    AppState::navigate(Route::Profile(id.clone()), cx);
                                    window.close_dialog(cx);
                                }),
                        ),
                    )
                    .into_any_element()
            }
        }
    }
}

impl Render for ImportView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let mut body = v_flex().id("import-drop").gap_3().on_drop(cx.listener(
            |this, paths: &ExternalPaths, window, cx| {
                if this.job.is_none()
                    && let Some(p) = paths.paths().first()
                {
                    this.set_path(p.clone(), window, cx);
                }
            },
        ));
        if let Some(job) = self.job.clone() {
            body = body.child(self.render_job(&job, window, cx));
        } else if let Some(prepared) = self.prepared.take() {
            body = body.child(self.render_preview(&prepared, cx));
            self.prepared = Some(prepared);
        } else {
            body = body.child(self.render_source(cx));
        }
        if let Some(problem) = &self.problem {
            body = body.child(problem_panel("import-problem", problem, None, cx));
        }
        body
    }
}

/// Open the files of `profile`'s modpack that still have to be
/// downloaded by hand.
pub fn open_missing(
    profile: &Profile,
    on_change: impl Fn(&mut App) + 'static,
    window: &mut Window,
    cx: &mut App,
) {
    let view = cx.new(|cx| {
        let mut v = MissingFilesView::new(profile, window, cx);
        v.on_change = Some(Box::new(on_change));
        v
    });
    window.open_dialog(cx, move |d, _, _| {
        d.title(s::MISSING_FILES_TITLE)
            .w(px(620.))
            .child(view.clone())
    });
}

type OnChange = Box<dyn Fn(&mut App)>;

/// The files of a modpack its authors keep on CurseForge, with their
/// pages, and the look in the Downloads folder (or another) for them.
pub struct MissingFilesView {
    profile: Profile,
    missing: Vec<BlockedFile>,
    searched: Vec<PathBuf>,
    messages: Vec<String>,
    busy: bool,
    /// Called after files were put in place.
    on_change: Option<OnChange>,
}

impl MissingFilesView {
    fn new(profile: &Profile, _window: &mut Window, cx: &mut Context<Self>) -> Self {
        let mut this = Self {
            profile: profile.clone(),
            missing: Vec::new(),
            searched: Vec::new(),
            messages: Vec::new(),
            busy: false,
            on_change: None,
        };
        this.load(cx);
        this
    }

    fn load(&mut self, cx: &mut Context<Self>) {
        let (services, profile) = (AppState::services(cx), self.profile.clone());
        let work =
            background::run(move || services.launcher_for(&profile).modpack_record(&profile));
        cx.spawn(async move |this, cx| {
            let result = work.await;
            this.update(cx, |this, cx| {
                match result {
                    Ok(Ok(Some(record))) => this.missing = record.blocked,
                    Ok(Ok(None)) => this.missing.clear(),
                    Ok(Err(e)) => this.messages = vec![Problem::from_error(&e).full_text()],
                    Err(e) => this.messages = vec![e],
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    fn fill(&mut self, dirs: Vec<PathBuf>, cx: &mut Context<Self>) {
        if dirs.is_empty() {
            self.messages = vec![s::NO_DOWNLOADS_FOLDER.to_owned()];
            cx.notify();
            return;
        }
        let (services, profile) = (AppState::services(cx), self.profile.clone());
        let searched = dirs.clone();
        let work = background::run(move || {
            services
                .launcher_for(&profile)
                .fill_modpack(&profile, &dirs)
        });
        self.busy = true;
        cx.notify();
        cx.spawn(async move |this, cx| {
            let result = work.await;
            this.update(cx, |this, cx| {
                this.busy = false;
                this.searched = searched;
                match result {
                    Ok(Ok(report)) => {
                        let mut messages = vec![s::placed_files(report.placed.len())];
                        messages.extend(report.mismatched.iter().map(|(path, found)| {
                            s::mismatched_file(path.as_str(), &found.display().to_string())
                        }));
                        this.messages = messages;
                        this.missing = report.missing;
                        if let Some(f) = &this.on_change {
                            f(cx);
                        }
                    }
                    Ok(Err(e)) => this.messages = vec![Problem::from_error(&e).full_text()],
                    Err(e) => this.messages = vec![e],
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    fn pick_folder(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let paths = cx.prompt_for_paths(PathPromptOptions {
            files: false,
            directories: true,
            multiple: false,
            prompt: Some(s::LOOK_IN_FOLDER.into()),
        });
        cx.spawn_in(window, async move |this, cx| {
            let picked = paths.await;
            this.update_in(cx, |this, window, cx| match picked {
                Ok(Ok(Some(paths))) => this.fill(paths, cx),
                Ok(Err(e)) => window.push_notification(
                    Notification::error(s::file_picker_failed(&e.to_string())),
                    cx,
                ),
                _ => {}
            })
            .ok();
        })
        .detach();
    }
}

impl Render for MissingFilesView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme().clone();
        if self.missing.is_empty() {
            return v_flex()
                .gap_2()
                .text_sm()
                .children(self.messages.iter().map(|m| help(m.clone(), cx)))
                .child(
                    h_flex()
                        .gap_2()
                        .child(Icon::new(IconName::CircleCheck).text_color(theme.success))
                        .child(s::ALL_FILES_IN_PLACE),
                )
                .into_any_element();
        }
        let rows: Vec<_> = self
            .missing
            .iter()
            .enumerate()
            .map(|(i, b)| {
                let title = b.title.clone().unwrap_or_else(|| b.file_name().to_owned());
                let (page, name) = (b.page_url.clone(), b.file_name().to_owned());
                h_flex()
                    .gap_3()
                    .py_1p5()
                    .border_b_1()
                    .border_color(theme.border)
                    .child(
                        v_flex()
                            .flex_1()
                            .min_w_0()
                            .child(div().text_sm().font_medium().child(title))
                            .child(
                                div()
                                    .text_xs()
                                    .text_color(theme.muted_foreground)
                                    .child(name.clone()),
                            ),
                    )
                    .child(
                        Button::new(SharedString::from(format!("copy-name-{i}")))
                            .xsmall()
                            .ghost()
                            .icon(Icon::new(IconName::Copy))
                            .tooltip(s::COPY)
                            .on_click(move |_, _, cx| {
                                cx.write_to_clipboard(ClipboardItem::new_string(name.clone()))
                            }),
                    )
                    .when_some(page, |d, url| {
                        d.child(
                            Button::new(SharedString::from(format!("open-page-{i}")))
                                .small()
                                .outline()
                                .icon(Icon::new(IconName::ExternalLink))
                                .label(s::HINT_OPEN_PAGE)
                                .on_click(move |_, _, cx| cx.open_url(&url)),
                        )
                    })
            })
            .collect();
        let searched = self
            .searched
            .iter()
            .map(|d| d.display().to_string())
            .collect::<Vec<_>>()
            .join(", ");
        v_flex()
            .gap_3()
            .child(
                div()
                    .text_sm()
                    .font_medium()
                    .text_color(theme.warning)
                    .child(s::missing_files(self.missing.len())),
            )
            .child(help(s::MISSING_FILES_HELP, cx))
            .child(v_flex().children(rows))
            .children(self.messages.iter().map(|m| help(m.clone(), cx)))
            .when(!searched.is_empty(), |d| {
                d.child(help(s::searched_in(&searched), cx))
            })
            .child(
                h_flex()
                    .gap_2()
                    .child(
                        Button::new("look-again")
                            .primary()
                            .small()
                            .icon(Icon::new(IconName::RefreshCw))
                            .label(s::LOOK_AGAIN)
                            .loading(self.busy)
                            .disabled(self.busy)
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.fill(modpack::default_downloads(), cx)
                            })),
                    )
                    .child(
                        Button::new("look-folder")
                            .small()
                            .outline()
                            .icon(Icon::new(IconName::FolderOpen))
                            .label(s::LOOK_IN_FOLDER)
                            .disabled(self.busy)
                            .on_click(
                                cx.listener(|this, _, window, cx| this.pick_folder(window, cx)),
                            ),
                    ),
            )
            .into_any_element()
    }
}
