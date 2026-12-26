//! A profile from a modpack, a way of the New profile dialog: get a pack
//! (file, Modrinth or CurseForge), show what it installs and the profile it
//! becomes, import it as a job, and finish with the files that have to be
//! downloaded by hand.

use std::path::PathBuf;
use std::sync::PoisonError;

use ferrite_app::Problem;
use ferrite_app::flows::modpack::{self, Imported, Prepared};
use ferrite_app::jobs::CancelToken;
use ferrite_launcher::{
    ImportEvent, LauncherError, LeftOutReason, PackSide, PackSource, Profile, Project,
};
use gpui::{
    App, AppContext as _, ClipboardItem, Context, Entity, InteractiveElement as _, IntoElement,
    ParentElement as _, PathPromptOptions, Render, StatefulInteractiveElement as _, Styled as _,
    Window, div, prelude::FluentBuilder as _, px,
};
use gpui_component::button::{Button, ButtonVariants as _};
use gpui_component::input::{Input, InputState};
use gpui_component::notification::Notification;
use gpui_component::progress::Progress;
use gpui_component::switch::Switch;
use gpui_component::{
    ActiveTheme as _, Disableable as _, Icon, Sizable as _, StyledExt as _, Theme, WindowExt as _,
    h_flex, v_flex,
};
use gpui_kit_assets::IconName;

use super::new_profile::check_panel;
use super::pack_picker::{PackPicker, PackVersions, Picked, VersionPicked, pack_facts, pack_head};
use super::problem::problem_panel;
use super::project_details::{DetailsPanel, beside};
use super::shell::Route;
use crate::background;
use crate::models::downloads::{DownloadsModel, HandFile};
use crate::models::jobs::{Job, JobKind, JobSpec, JobState, Reporter};
use crate::state::AppState;
use crate::strings as s;
use crate::widgets::help;

enum Done {
    Imported {
        profile: Box<Profile>,
        missing: usize,
    },
    Failed(Problem),
}

pub struct ImportView {
    picker: Entity<PackPicker>,
    /// The chosen pack, and which reading of it is the newest.
    source: Option<PackSource>,
    readings: usize,
    reading: bool,
    prepared: Option<Prepared>,
    versions: Option<Entity<PackVersions>>,
    optional: bool,
    replanning: bool,
    name: Entity<InputState>,
    problem: Option<Problem>,
    job: Option<Entity<Job>>,
    done: Option<Done>,
    missing: Option<Entity<MissingFilesView>>,
}

impl ImportView {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let picker = cx.new(|cx| PackPicker::new(None, None, true, Vec::new(), window, cx));
        cx.subscribe_in(&picker, window, |this, _, picked: &Picked, window, cx| {
            this.versions = None;
            this.read(picked.source.clone(), picked.project.clone(), window, cx)
        })
        .detach();
        let name = cx.new(|cx| InputState::new(window, cx).placeholder(s::IMPORT_PROFILE_NAME));
        crate::widgets::on_enter(&name, window, cx, |this, _, cx| {
            // "Import anyway" takes a click.
            let fits = this.prepared.as_ref().is_some_and(|p| p.check.is_ok());
            if fits && !this.replanning && !this.reading {
                this.import(cx)
            }
        });
        Self {
            picker,
            source: None,
            readings: 0,
            reading: false,
            prepared: None,
            versions: None,
            optional: true,
            replanning: false,
            name,
            problem: None,
            job: None,
            done: None,
            missing: None,
        }
    }

    /// Whether the pack is being imported, or is there.
    pub fn is_started(&self) -> bool {
        self.job.is_some()
    }

    pub fn focus(&self, window: &mut Window, cx: &mut Context<Self>) {
        match &self.prepared {
            Some(_) => self.name.update(cx, |f, cx| f.focus(window, cx)),
            None => self.picker.update(cx, |p, cx| p.focus(window, cx)),
        }
    }

    /// Read the pack in a file that was dropped on the dialog.
    pub fn take_file(&mut self, path: PathBuf, window: &mut Window, cx: &mut Context<Self>) {
        if self.job.is_none() {
            self.prepared = None;
            self.picker
                .update(cx, |p, cx| p.take_file(path, window, cx));
        }
    }

    /// Whether what the packs are about shows beside them.
    pub fn has_details(&self, cx: &App) -> bool {
        self.job.is_none() && self.details(cx).is_some()
    }

    /// Those of a pack from a file are not known, and what was looked at in the
    /// results is another one.
    fn details(&self, cx: &App) -> Option<Entity<DetailsPanel>> {
        let is_file = matches!(self.source, Some(PackSource::File(_)));
        let shown = self.prepared.is_none() || !is_file;
        self.picker.read(cx).details().filter(|_| shown).cloned()
    }

    #[cfg(test)]
    pub fn typed(&self, cx: &App) -> String {
        self.picker.read(cx).typed(cx)
    }

    /// Get the pack and plan the import. One that was searched for comes
    /// with its `project`.
    pub fn read(
        &mut self,
        source: PackSource,
        project: Option<Project>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.source = Some(source.clone());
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
        self.readings += 1;
        let number = self.readings;
        self.reading = true;
        self.problem = None;
        self.picker.update(cx, |p, cx| p.set_reading(true, cx));
        cx.notify();
        cx.spawn_in(window, async move |this, cx| {
            let result = work.await;
            this.update_in(cx, |this, window, cx| {
                if this.readings != number {
                    return;
                }
                this.reading = false;
                this.picker.update(cx, |p, cx| p.set_reading(false, cx));
                match result {
                    Ok(Ok(prepared)) => {
                        // A name that was typed stays with another version.
                        let typed = this.name.read(cx).value().to_string();
                        let before = this.prepared.as_ref().map(|p| &p.profile.name);
                        if typed.is_empty() || before == Some(&typed) || before.is_none() {
                            let name = prepared.profile.name.clone();
                            this.name.update(cx, |n, cx| n.set_value(name, window, cx));
                        }
                        if let Some(project) = project {
                            this.offer_versions(&project, &prepared, window, cx);
                        }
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

    fn offer_versions(
        &mut self,
        project: &Project,
        prepared: &Prepared,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let current = prepared.plan.version_id.clone();
        let (source, id) = (project.source, project.id.clone());
        let versions = cx.new(|cx| PackVersions::new(source, id, None, current, window, cx));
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
        let downloads = AppState::downloads(cx).read(cx).lock();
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
                    let launcher = services.launcher();
                    let mut imported = modpack::import(
                        &launcher,
                        &mut prepared.pack,
                        &prepared.plan,
                        name.as_deref(),
                        &[],
                        &r.cancel,
                        &|e| r.emit(e),
                    )?;
                    // Not while the watch does the same. What cannot be
                    // looked for stays missing, and the watch tells why.
                    let _one = downloads.lock().unwrap_or_else(PoisonError::into_inner);
                    imported.fill(&launcher, &modpack::default_downloads());
                    Ok(imported)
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

    fn render_preview(&self, prepared: &Prepared, cx: &mut Context<Self>) -> impl IntoElement {
        let plan = &prepared.plan;
        let info = &plan.info;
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
        let check_ok = prepared.check.is_ok();
        v_flex()
            .gap_3()
            .child(pack_head(info, cx))
            .child(pack_facts(plan, None, cx))
            .children(self.versions.clone())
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
                                this.picker.update(cx, |p, cx| p.came_back(cx));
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
                            .loading(self.reading)
                            .disabled(self.replanning || self.reading)
                            .on_click(cx.listener(|this, _, _, cx| this.import(cx))),
                    ),
            )
    }

    fn render_job(&mut self, job: &Entity<Job>, cx: &mut Context<Self>) -> gpui::AnyElement {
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
                    let view = cx.new(|cx| MissingFilesView::new(&p, cx));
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
        let mut body = v_flex().gap_3();
        let details = self.details(cx);
        // Above everything: the results and the details fill the window.
        if let Some(problem) = &self.problem {
            body = body.child(problem_panel("import-problem", problem, None, cx));
        }
        if let Some(job) = self.job.clone() {
            body = body.child(self.render_job(&job, cx));
        } else if let Some(prepared) = self.prepared.take() {
            let preview = self.render_preview(&prepared, cx).into_any_element();
            body = body.child(beside(preview, details.as_ref(), window, cx));
            self.prepared = Some(prepared);
        } else {
            body = body.child(self.picker.clone());
        }
        body
    }
}

/// Open the files of `profile`'s modpack that still have to be
/// downloaded by hand.
pub fn open_missing(profile: &Profile, window: &mut Window, cx: &mut App) {
    let view = cx.new(|cx| MissingFilesView::new(profile, cx));
    window.open_dialog(cx, move |d, _, _| {
        d.title(s::MISSING_FILES_TITLE)
            .w(px(620.))
            .child(view.clone())
    });
}

/// The files of a modpack its authors keep on CurseForge, with their
/// pages, and which of them have arrived. The folders are watched by the
/// [`DownloadsModel`], also when this does not show.
pub struct MissingFilesView {
    profile: Profile,
    downloads: Entity<DownloadsModel>,
}

impl MissingFilesView {
    fn new(profile: &Profile, cx: &mut Context<Self>) -> Self {
        let downloads = AppState::downloads(cx);
        downloads.update(cx, |d, cx| {
            d.set_shown(&profile.id, true);
            d.watch(cx);
        });
        cx.observe(&downloads, |_, _, cx| cx.notify()).detach();
        cx.on_release(|this, cx| {
            let id = this.profile.id.clone();
            this.downloads.update(cx, |d, _| d.set_shown(&id, false));
        })
        .detach();
        Self {
            profile: profile.clone(),
            downloads,
        }
    }

    fn ask(&mut self, folder: Option<PathBuf>, cx: &mut Context<Self>) {
        let profile = self.profile.clone();
        self.downloads
            .update(cx, |d, cx| d.ask(&profile, folder, cx));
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
                Ok(Ok(Some(paths))) => this.ask(paths.into_iter().next(), cx),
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

fn file_row(i: usize, file: &HandFile, theme: &Theme) -> gpui::Div {
    let row = h_flex()
        .gap_3()
        .py_1p5()
        // As high with buttons as without.
        .min_h(px(54.))
        .border_b_1()
        .border_color(theme.border)
        .child(
            v_flex()
                .flex_1()
                .min_w_0()
                .child(div().text_sm().font_medium().child(file.title.clone()))
                .child(
                    div()
                        .text_xs()
                        .text_color(theme.muted_foreground)
                        .child(file.file_name.clone()),
                ),
        );
    if file.in_place {
        return row.child(
            h_flex()
                .gap_1p5()
                .text_sm()
                .text_color(theme.success)
                .child(Icon::new(IconName::CircleCheck).small())
                .child(s::FILE_IN_PLACE),
        );
    }
    let name = file.file_name.clone();
    row.child(
        Button::new(("copy-name", i))
            .xsmall()
            .ghost()
            .icon(Icon::new(IconName::Copy))
            .tooltip(s::COPY)
            .on_click(move |_, _, cx| {
                cx.write_to_clipboard(ClipboardItem::new_string(name.clone()))
            }),
    )
    .when_some(file.page.clone(), |d, url| {
        d.child(
            Button::new(("open-page", i))
                .small()
                .outline()
                .icon(Icon::new(IconName::ExternalLink))
                .label(s::HINT_OPEN_PAGE)
                .on_click(move |_, _, cx| cx.open_url(&url)),
        )
    })
}

impl Render for MissingFilesView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme().clone();
        let model = self.downloads.read(cx);
        let Some(files) = model.files(&self.profile.id).cloned() else {
            return help(s::LOADING, cx).into_any_element();
        };
        let asking = model.asking.is_some();
        let watched = model
            .watched
            .iter()
            .map(|d| d.display().to_string())
            .collect::<Vec<_>>()
            .join(", ");
        let mut warnings: Vec<String> = model
            .unreadable
            .iter()
            .map(|(dir, why)| s::unreadable_folder(&dir.display().to_string(), why))
            .collect();
        if watched.is_empty() {
            warnings.push(s::NO_DOWNLOADS_FOLDER.to_owned());
        }
        if files.held {
            warnings.push(s::FILES_HELD.to_owned());
        }
        warnings.extend(files.problems.iter().cloned());

        let rows = v_flex()
            .id("hand-downloads")
            .max_h(px(320.))
            .overflow_y_scroll()
            .children(
                files
                    .files
                    .iter()
                    .enumerate()
                    .map(|(i, f)| file_row(i, f, &theme)),
            );
        let missing = files.missing();
        if missing == 0 {
            return v_flex()
                .gap_3()
                .child(
                    h_flex()
                        .gap_2()
                        .text_sm()
                        .child(Icon::new(IconName::CircleCheck).text_color(theme.success))
                        .child(s::ALL_FILES_IN_PLACE),
                )
                .child(rows)
                .into_any_element();
        }
        v_flex()
            .gap_3()
            .child(
                div()
                    .text_sm()
                    .font_medium()
                    .text_color(theme.warning)
                    .child(s::missing_files(missing)),
            )
            .child(help(s::MISSING_FILES_HELP, cx))
            .child(rows)
            .children(warnings.into_iter().map(|w| {
                h_flex()
                    .gap_2()
                    .items_start()
                    .text_xs()
                    .child(
                        Icon::new(IconName::TriangleAlert)
                            .xsmall()
                            .text_color(theme.warning),
                    )
                    .child(div().flex_1().min_w_0().child(w))
            }))
            .when_some(files.note, |d, note| d.child(help(note, cx)))
            .when(!watched.is_empty(), |d| {
                d.child(help(s::watching(&watched), cx))
            })
            .child(
                h_flex()
                    .gap_2()
                    .child(
                        Button::new("look-again")
                            .small()
                            .outline()
                            .icon(Icon::new(IconName::RefreshCw))
                            .label(s::LOOK_AGAIN)
                            .loading(asking)
                            .disabled(asking || files.held)
                            .on_click(cx.listener(|this, _, _, cx| this.ask(None, cx))),
                    )
                    .child(
                        Button::new("look-folder")
                            .small()
                            .outline()
                            .icon(Icon::new(IconName::FolderOpen))
                            .label(s::LOOK_IN_FOLDER)
                            .disabled(asking || files.held)
                            .on_click(
                                cx.listener(|this, _, window, cx| this.pick_folder(window, cx)),
                            ),
                    ),
            )
            .into_any_element()
    }
}
