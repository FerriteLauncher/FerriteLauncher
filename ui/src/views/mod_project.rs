//! Mods that are built from a project of the user's: the dialog that says how
//! one is built, building it as a job, and what is told of a build that failed.

use std::path::{Path, PathBuf};

use ferrite_app::Problem;
use ferrite_app::flows::mod_projects::{self as flow, BuildEvent};
use ferrite_launcher::{
    LauncherError, ModProject, ModProjectError, Profile, ProjectSettings, suggest_mod_project,
};
use gpui::{
    App, AppContext as _, Context, Entity, InteractiveElement as _, IntoElement,
    ParentElement as _, PathPromptOptions, Render, Styled as _, WeakEntity, Window, div,
    prelude::FluentBuilder as _, px,
};
use gpui_component::button::{Button, ButtonVariants as _};
use gpui_component::checkbox::Checkbox;
use gpui_component::input::{Input, InputEvent, InputState};
use gpui_component::notification::Notification;
use gpui_component::{
    ActiveTheme as _, Disableable as _, Icon, StyledExt as _, WindowExt as _, h_flex, v_flex,
};
use gpui_kit_assets::IconName;

use super::installed_mods::{About, Look, Say, ask};
use super::mods_tab::ModsTab;
use crate::background;
use crate::models::jobs::{Job, JobKind, JobSpec, JobState, ProjectJob, Reporter};
use crate::state::AppState;
use crate::strings as s;
use crate::widgets::{enter_for_focused, help, on_enter};

/// Build the project `id` of `profile`, as a job.
pub fn start_build(profile: &Profile, project: &ModProject, cx: &mut App) -> Entity<Job> {
    let services = AppState::services(cx);
    let profile = profile.clone();
    let id = project.id.clone();
    let spec = JobSpec {
        kind: JobKind::Mods,
        title: s::building(&project.title()),
        profile: Some(profile.id.clone()),
        stop: None,
    };
    AppState::jobs(cx).update(cx, |jobs, cx| {
        jobs.start(
            spec,
            move |r: &Reporter<BuildEvent>| {
                let launcher = services.launcher_for(&profile);
                flow::build(&launcher, &profile, &id, Some(&r.cancel), &|e| r.emit(e)).map(|_| ())
            },
            fold_build,
            |job, result, _| match result {
                Ok(()) => JobState::Succeeded,
                Err(e) if flow::is_cancelled(&e) => JobState::Cancelled,
                Err(e) => {
                    if let Some(project) = &mut job.project {
                        project.failed = true;
                    }
                    JobState::Failed(build_problem(&e))
                }
            },
            cx,
        )
    })
}

/// Fold what happens during a build into the job that it is part of.
pub(super) fn fold_build(job: &mut Job, event: BuildEvent) {
    use ferrite_app::LogStream::{Launcher, Stdout};
    match event {
        BuildEvent::CannotTell { title, why } => {
            let text = s::cannot_tell_changes(&title, &why);
            job.log.push(Launcher, &text);
            job.warnings.push(text);
        }
        BuildEvent::Started(project) => {
            let title = project.title();
            let text = s::building(&title);
            job.progress.stage(text.clone());
            let command = &project.settings.command;
            job.log.push(Launcher, format!("{text} ({command})"));
            job.project = Some(ProjectJob {
                id: project.id,
                last_line: String::new(),
                failed: false,
            });
        }
        BuildEvent::Line(line) => {
            job.log.push(Stdout, &line);
            if let Some(project) = job.project.as_mut().filter(|_| !line.trim().is_empty()) {
                project.last_line = line;
            }
        }
        BuildEvent::Done(done) => {
            let project = &done.project;
            let version = project.version().unwrap_or_default();
            let text = s::built(&project.title(), version, done.unchanged);
            job.log.push(Launcher, &text);
            job.notes.push(text);
            let Some(update) = &done.update else { return };
            for l in &update.plan.leaving {
                let version = l.version.as_deref().unwrap_or(&l.file);
                job.notes.push(s::made_way(&l.title, version));
            }
            for m in &update.plan.mods {
                let text = s::plan_add(&m.project.title, &m.version.version_number);
                job.notes.push(text);
            }
            for missing in &update.plan.missing {
                job.warnings.push(missing.to_string());
            }
            for problem in &update.problems {
                job.warnings.push(super::play::problem_line(problem));
            }
        }
    }
}

/// `error` of a build, with the lines of the output that say why.
pub(super) fn build_problem(error: &LauncherError) -> Problem {
    let mut problem = Problem::from_error(error);
    let why = flow::why(error);
    if !why.is_empty() {
        problem.causes.push(why.join("\n"));
    }
    problem
}

/// Add a project to `profile`, whose mods are in `tab`.
pub fn open_add(profile: &Profile, tab: WeakEntity<ModsTab>, window: &mut Window, cx: &mut App) {
    open(profile, None, tab, window, cx);
}

/// Change how `project` is built.
pub fn open_edit(
    profile: &Profile,
    project: ModProject,
    tab: WeakEntity<ModsTab>,
    window: &mut Window,
    cx: &mut App,
) {
    open(profile, Some(project), tab, window, cx);
}

fn open(
    profile: &Profile,
    project: Option<ModProject>,
    tab: WeakEntity<ModsTab>,
    window: &mut Window,
    cx: &mut App,
) {
    let title = match project {
        None => s::ADD_MOD_PROJECT,
        Some(_) => s::EDIT_MOD_PROJECT,
    };
    let view = cx.new(|cx| ProjectView::new(profile, project, tab, window, cx));
    window.open_dialog(cx, move |d, _, _| {
        enter_for_focused(d)
            .title(title)
            .w(px(560.))
            .child(view.clone())
    });
}

/// Ask before `project` is taken out of `profile`.
pub fn open_remove(
    profile: &Profile,
    project: ModProject,
    tab: WeakEntity<ModsTab>,
    window: &mut Window,
    cx: &mut App,
) {
    let (profile, title) = (profile.clone(), project.title());
    let folder = project.settings.folder.display().to_string();
    let text = vec![
        Say::Text(s::remove_mod_project_question(&title)),
        Say::Text(s::mod_project_stays(&folder)),
    ];
    let act = move |window: &mut Window, cx: &mut App| {
        let services = AppState::services(cx);
        let work = background::run(move || {
            let launcher = services.launcher_for(&profile);
            launcher.remove_mod_project(&profile, &project.id, true)
        });
        window
            .spawn(cx, async move |cx| {
                let result = work.await;
                cx.update(|window, cx| {
                    let note = match result {
                        Ok(Ok(_)) => Notification::success(s::mods_removed(&[title])),
                        Ok(Err(e)) => Notification::error(Problem::from_error(&e).full_text()),
                        Err(e) => Notification::error(e),
                    };
                    window.push_notification(note, cx);
                    tab.update(cx, |t, cx| t.reload(cx)).ok();
                })
                .ok();
            })
            .detach();
    };
    let choices = vec![(s::REMOVE.into(), Look::Danger, Box::new(act) as _)];
    ask(
        About::text(s::REMOVE_MOD_PROJECT),
        text,
        choices,
        window,
        cx,
    );
}

/// What Ferrite finds out about a folder that was given.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
struct Found {
    /// The command and where the jar is, if the usual way is known.
    usual: Option<(String, String)>,
    /// Whether git can say that something changed. `None` when it does not
    /// work.
    managed: Option<bool>,
}

struct ProjectView {
    profile: Profile,
    /// The project that is changed, unless it is a new one.
    project: Option<ModProject>,
    tab: WeakEntity<ModsTab>,
    folder: Entity<InputState>,
    command: Entity<InputState>,
    jar: Entity<InputState>,
    auto_build: bool,
    /// The folder that was looked at, and what was found.
    looked_at: PathBuf,
    found: Option<Found>,
    busy: bool,
    error: Option<String>,
}

impl ProjectView {
    fn new(
        profile: &Profile,
        project: Option<ModProject>,
        tab: WeakEntity<ModsTab>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let settings = project.as_ref().map(|p| &p.settings);
        let text = |of: fn(&ProjectSettings) -> String| settings.map(of).unwrap_or_default();
        let mut field = |value: String, example: &'static str| {
            cx.new(|cx| {
                let state = InputState::new(window, cx);
                state.default_value(value).placeholder(example)
            })
        };
        let folder = field(
            text(|p| p.folder.display().to_string()),
            s::PROJECT_FOLDER_EXAMPLE,
        );
        let command = field(text(|p| p.command.clone()), s::BUILD_COMMAND_EXAMPLE);
        let jar = field(text(|p| p.jar.clone()), s::BUILT_JAR_EXAMPLE);
        folder.update(cx, |f, cx| f.focus(window, cx));
        for field in [&folder, &command, &jar] {
            on_enter(field, window, cx, Self::save);
        }
        cx.subscribe_in(&folder, window, |this, _, e: &InputEvent, window, cx| {
            if matches!(e, InputEvent::Change) {
                this.look(window, cx);
            }
        })
        .detach();
        let mut this = Self {
            profile: profile.clone(),
            auto_build: settings.is_none_or(|p| p.auto_build),
            project,
            tab,
            folder,
            command,
            jar,
            looked_at: PathBuf::new(),
            found: None,
            busy: false,
            error: None,
        };
        this.look(window, cx);
        this
    }

    /// Ask for the folder of the project.
    fn pick(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let paths = cx.prompt_for_paths(PathPromptOptions {
            files: false,
            directories: true,
            multiple: false,
            prompt: Some(s::PROJECT_FOLDER_PICK.into()),
        });
        cx.spawn_in(window, async move |this, cx| {
            let picked = paths.await;
            this.update_in(cx, |this, window, cx| match picked {
                Ok(Ok(Some(paths))) => {
                    if let Some(path) = paths.first() {
                        this.take_folder(path, window, cx);
                    }
                }
                Ok(Err(e)) => {
                    this.error = Some(s::file_picker_failed(&e.to_string()));
                    cx.notify();
                }
                _ => {}
            })
            .ok();
        })
        .detach();
    }

    fn take_folder(&mut self, path: &Path, window: &mut Window, cx: &mut Context<Self>) {
        let text = path.display().to_string();
        self.folder
            .update(cx, |f, cx| f.set_value(text, window, cx));
        self.look(window, cx);
    }

    /// Find out how the project in the folder is usually built, and fill in
    /// what the user did not.
    fn look(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let folder = PathBuf::from(self.folder.read(cx).value().trim());
        if folder == self.looked_at {
            return;
        }
        self.looked_at = folder.clone();
        self.error = None;
        let before = self.found.take().and_then(|f| f.usual);
        let services = AppState::services(cx);
        let loader = self.profile.loader.as_ref().map(|l| l.kind);
        let for_folder = folder.clone();
        let work = background::run(move || {
            if !folder.is_absolute() || !folder.is_dir() {
                return None;
            }
            let usual = loader.and_then(|l| suggest_mod_project(&folder, l));
            let launcher = services.launcher();
            let git = &launcher.config().git;
            Some(Found {
                usual: usual.map(|u| (u.command, u.jar)),
                managed: ferrite_launcher::is_under_git(git, &folder).ok(),
            })
        });
        cx.notify();
        cx.spawn_in(window, async move |this, cx| {
            let found = work.await.ok().flatten();
            this.update_in(cx, |this, window, cx| {
                if this.looked_at != for_folder {
                    return;
                }
                let of = |usual: &Option<(String, String)>| match usual {
                    Some((command, jar)) => [command.clone(), jar.clone()],
                    None => Default::default(),
                };
                let usual = found.as_ref().and_then(|f| f.usual.clone());
                if usual.is_some() {
                    let fields = [this.command.clone(), this.jar.clone()];
                    let values = of(&before).into_iter().zip(of(&usual));
                    for (field, (old, new)) in fields.iter().zip(values) {
                        let now = field.read(cx).value().trim().to_owned();
                        if now.is_empty() || now == old {
                            field.update(cx, |f, cx| f.set_value(new, window, cx));
                        }
                    }
                }
                this.found = found;
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    fn save(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        let value = |field: &Entity<InputState>| field.read(cx).value().trim().to_owned();
        let settings = ProjectSettings {
            folder: value(&self.folder).into(),
            command: value(&self.command),
            jar: value(&self.jar),
            auto_build: self.auto_build,
        };
        let (services, profile) = (AppState::services(cx), self.profile.clone());
        let id = self.project.as_ref().map(|p| p.id.clone());
        let work = background::run(move || -> Result<ModProject, LauncherError> {
            let launcher = services.launcher_for(&profile);
            launcher.check_mod_project_folder(&settings.folder)?;
            let store = launcher.mod_projects(&profile.id);
            Ok(match id {
                Some(id) => store.set(&id, settings)?,
                None => store.add(settings)?,
            })
        });
        self.busy = true;
        self.error = None;
        cx.notify();
        cx.spawn_in(window, async move |this, cx| {
            let result = work.await;
            this.update_in(cx, |this, window, cx| {
                this.busy = false;
                match result {
                    Ok(Ok(project)) => {
                        // What is only built by itself or not is no other mod.
                        let old = this.project.as_ref().map(|p| ProjectSettings {
                            auto_build: project.settings.auto_build,
                            ..p.settings.clone()
                        });
                        if old.as_ref() != Some(&project.settings) {
                            start_build(&this.profile, &project, cx);
                        }
                        this.tab.update(cx, |t, cx| t.reload(cx)).ok();
                        window.close_dialog(cx);
                    }
                    Ok(Err(LauncherError::ModProject(ModProjectError::Pattern(e)))) => {
                        this.error = Some(e.to_string())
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

impl Render for ProjectView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme().clone();
        let field = |label: &'static str, input: gpui::AnyElement, about: &'static str| {
            v_flex()
                .gap_1()
                .child(div().text_sm().font_medium().child(label))
                .child(input)
                .child(help(about, cx))
        };
        let pick = Button::new("pick-project-folder")
            .outline()
            .icon(Icon::new(IconName::FolderOpen))
            .tooltip(s::PROJECT_FOLDER_PICK)
            .on_click(cx.listener(|this, _, window, cx| this.pick(window, cx)));
        let folder = h_flex()
            .gap_2()
            .child(div().flex_1().child(Input::new(&self.folder)))
            .child(pick);
        let managed = self.found.as_ref().and_then(|f| f.managed);
        let about_auto = match managed {
            Some(false) => s::AUTO_BUILD_NEEDS_GIT,
            _ => s::AUTO_BUILD_HELP,
        };
        let auto = v_flex()
            .gap_1()
            .child(
                Checkbox::new("auto-build")
                    .label(s::AUTO_BUILD)
                    .checked(self.auto_build && managed != Some(false))
                    .disabled(managed == Some(false))
                    .on_click(cx.listener(|this, on: &bool, _, cx| {
                        this.auto_build = *on;
                        cx.notify();
                    })),
            )
            .child(help(about_auto, cx));
        let safety = h_flex()
            .items_start()
            .gap_2()
            .text_xs()
            .child(
                Icon::new(IconName::TriangleAlert)
                    .size(px(14.))
                    .text_color(theme.warning),
            )
            .child(div().flex_1().min_w_0().child(s::BUILD_COMMAND_RUNS_AS_YOU));
        let label = match self.project {
            None => s::ADD_AND_BUILD,
            Some(_) => s::SAVE,
        };
        v_flex()
            .gap_3()
            .child(field(
                s::PROJECT_FOLDER,
                folder.into_any_element(),
                s::PROJECT_FOLDER_HELP,
            ))
            .child(field(
                s::BUILD_COMMAND,
                Input::new(&self.command).into_any_element(),
                s::BUILD_COMMAND_HELP,
            ))
            .child(field(
                s::BUILT_JAR,
                Input::new(&self.jar).into_any_element(),
                s::BUILT_JAR_HELP,
            ))
            .child(auto)
            .child(safety)
            .when_some(self.error.clone(), |d, e| {
                d.child(div().text_xs().text_color(theme.danger).child(e))
            })
            .child(
                h_flex()
                    .justify_end()
                    .gap_2()
                    .child(
                        Button::new("project-cancel")
                            .ghost()
                            .label(s::CANCEL)
                            .on_click(|_, window, cx| window.close_dialog(cx)),
                    )
                    .child(
                        div().debug_selector(|| "save-project".into()).child(
                            Button::new("save-project")
                                .primary()
                                .label(label)
                                .loading(self.busy)
                                .disabled(self.busy)
                                .on_click(cx.listener(|this, _, window, cx| this.save(window, cx))),
                        ),
                    ),
            )
    }
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::io::Write as _;
    use std::sync::Arc;

    use ferrite_launcher::{LoaderSetting, ModLoader, ProfileTab};
    use ferrite_net::Client;
    use ferrite_net::memory::MemoryTransport;
    use gpui::{TestAppContext, VisualTestContext};

    use super::*;
    use crate::state::testing::{MODRINTH, wait_for, wait_to_see, window_with_net};
    use crate::views::shell::{Route, Shell};

    fn jar(path: &Path, version: &str) {
        let mut zip = zip::ZipWriter::new(fs::File::create(path).unwrap());
        zip.start_file::<_, ()>("fabric.mod.json", Default::default())
            .unwrap();
        let about = format!(
            r#"{{"schemaVersion": 1, "id": "own", "name": "Own", "version": "{version}"}}"#
        );
        zip.write_all(about.as_bytes()).unwrap();
        zip.finish().unwrap();
    }

    fn click(what: &'static str, cx: &mut VisualTestContext) {
        wait_to_see(what, cx);
        let at = cx.debug_bounds(what).unwrap().center();
        cx.simulate_click(at, Default::default());
        cx.run_until_parked();
    }

    /// What is typed in the dialog is built, and the list builds it again. A
    /// build that fails keeps the jar and says why.
    #[gpui::test]
    fn a_project_is_added_and_built(cx: &mut TestAppContext) {
        let net = MemoryTransport::new();
        net.route(&format!("{MODRINTH}/version_files"), 200, "{}");
        let client = Client::new(Arc::new(net));
        let (_dir, shell, mut cx) = window_with_net(&["P"], client, cx, |window, cx| {
            let store = AppState::services(cx).profiles();
            let mut p = store.get("p").unwrap();
            p.loader = Some(LoaderSetting {
                kind: ModLoader::Fabric,
                version: None,
            });
            store.save(&p).unwrap();
            let profiles = AppState::get(cx).profiles.clone();
            profiles.update(cx, |m, cx| m.put(p, cx));
            Shell::new(Route::Home, window, cx)
        });
        let cx = &mut cx;
        cx.update(|window, cx| {
            cx.global_mut::<AppState>().shell = Some(shell.downgrade());
            AppState::show_tab("p", ProfileTab::Mods, window, cx)
        });
        cx.simulate_resize(gpui::size(px(1200.), px(900.)));

        let dir = tempfile::tempdir().unwrap();
        let project = dir.path().join("own");
        fs::create_dir_all(project.join("libs")).unwrap();
        let source = project.join("source.jar");
        jar(&source, "1");
        let command = match cfg!(windows) {
            true => "copy /y source.jar libs\\own.jar",
            false => "cp source.jar libs/own.jar",
        };
        cx.update(|window, cx| {
            let p = AppState::get(cx).profiles.read(cx).get("p").cloned();
            open_add(&p.unwrap(), WeakEntity::new_invalid(), window, cx);
        });
        cx.run_until_parked();
        cx.simulate_input(&project.display().to_string());
        // Past the button that picks the folder.
        cx.simulate_keystrokes("tab tab");
        cx.simulate_input(command);
        cx.simulate_keystrokes("tab");
        cx.simulate_input("libs");
        cx.simulate_keystrokes("enter");

        let store = cx.read(AppState::services).profiles();
        let mods = store.game_dir_of(&store.get("p").unwrap()).unwrap();
        let built = mods.join("mods/own.jar");
        let jobs_done = |n: usize| {
            move |cx: &App| {
                let jobs = AppState::get(cx).jobs.read(cx);
                jobs.jobs.len() == n && jobs.running(cx).next().is_none()
            }
        };
        wait_for(cx, jobs_done(1));
        assert_eq!(fs::read(&built).unwrap(), fs::read(&source).unwrap());
        assert!(!cx.update(|window, cx| window.has_active_dialog(cx)));

        jar(&source, "2");
        click("build-own", cx);
        wait_for(cx, jobs_done(2));
        let second = fs::read(&source).unwrap();
        assert_eq!(fs::read(&built).unwrap(), second);

        fs::remove_file(&source).unwrap();
        click("build-own", cx);
        wait_for(cx, jobs_done(3));
        assert_eq!(fs::read(&built).unwrap(), second);
        wait_to_see("build-failed", cx);
        cx.read(|cx| {
            let job = AppState::get(cx).jobs.read(cx).jobs.last().unwrap();
            let JobState::Failed(problem) = &job.read(cx).state else {
                panic!("{:?}", job.read(cx).state);
            };
            assert!(
                problem.full_text().contains("source.jar") || cfg!(windows),
                "{problem:?}"
            );
        });
    }
}
