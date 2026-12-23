//! The Server tab: the profile's dedicated server. Its state (installed,
//! the EULA), start and stop with a console that takes commands, its
//! settings, the profile mods it shares (each can be left out or put on)
//! and the mods it has alone.

use std::sync::Arc;

use ferrite_app::flows::history::HistoryKind;
use ferrite_app::flows::server::{
    self as flow, ServerControl, ServerExit, ServerProperties, ServerRunError, ServerRunEvent,
};
use ferrite_app::progress::{NoteLevel, note};
use ferrite_app::{Hint, LogStream, Problem};
use ferrite_launcher::{
    InstalledMod, LauncherError, ModCheck, ModsError, Profile, ServerEvent, ServerSetting,
    ServerState, ServerStep, Severity,
};
use ferrite_server::mods::{Basis, SharedMod};
use gpui::{
    App, AppContext as _, Context, Entity, InteractiveElement as _, IntoElement,
    ParentElement as _, Render, ScrollStrategy, SharedString, Styled as _, UniformListScrollHandle,
    Window, div, prelude::FluentBuilder as _, px, uniform_list,
};
use gpui_component::button::{Button, ButtonVariants as _};
use gpui_component::input::{Input, InputEvent, InputState};
use gpui_component::notification::Notification;
use gpui_component::progress::Progress;
use gpui_component::switch::Switch;
use gpui_component::{
    ActiveTheme as _, Disableable as _, Icon, Sizable as _, StyledExt as _, WindowExt as _, h_flex,
    v_flex,
};
use gpui_kit_assets::IconName;

use super::add_dialog::{self, Adding};
use super::history_tab::HistoryTab;
use super::play::report_lines;
use super::problem::problem_panel;
use super::version_fields::label_row;
use crate::background;
use crate::icons::IconRequest;
use crate::models::jobs::{Job, JobKind, JobSpec, JobState, JobsModel, Reporter};
use crate::state::AppState;
use crate::strings as s;
use crate::widgets::{help, project_icon};

/// The key server jobs of profile `id` carry, so they do not block
/// changes to the profile's own game folder.
pub fn server_key(id: &str) -> String {
    format!("server:{id}")
}

/// What a server job reports.
pub enum ServerMsg {
    Event(ServerRunEvent),
    Line(LogStream, String),
}

/// Install (if needed) and start the server of `profile`, as a job.
/// `mod_check` replaces the profile's mode for this start.
pub fn start_server(profile: &Profile, mod_check: Option<ModCheck>, cx: &mut App) -> Entity<Job> {
    let services = AppState::services(cx);
    let profile = profile.clone();
    let (control, commands) = ServerControl::new();
    let spec = JobSpec {
        kind: JobKind::Server,
        title: s::job_server(&profile.name),
        profile: Some(server_key(&profile.id)),
        stop: Some(control.stop.clone()),
    };
    let for_job = control.clone();
    let jobs = AppState::jobs(cx);
    let job = jobs.update(cx, |jobs: &mut JobsModel, cx| {
        jobs.start(
            spec,
            move |r: &Reporter<ServerMsg>| -> Result<ServerExit, ServerRunError> {
                let launcher = services.launcher_for(&profile);
                let mut control = control;
                control.cancel = r.cancel.clone();
                let lines = r.clone();
                let on_line = Arc::new(move |stream, line: &str| {
                    lines.emit(ServerMsg::Line(LogStream::from(stream), line.to_owned()))
                });
                flow::run(
                    &launcher,
                    &profile,
                    mod_check.unwrap_or(profile.mod_check),
                    &control,
                    commands,
                    on_line,
                    &|e| r.emit(ServerMsg::Event(e)),
                )
            },
            fold_server,
            |job, result, _| {
                job.game_running = false;
                match result {
                    Ok(exit) if exit.stopped || exit.status.success() => JobState::Succeeded,
                    Ok(exit) => {
                        JobState::Failed(Problem::new(s::server_exited(exit.status.code())))
                    }
                    Err(ServerRunError::EulaNotAccepted) => JobState::Failed(
                        Problem::new(s::SERVER_EULA_NOT_AGREED).with_hint(Hint::AgreeToEula),
                    ),
                    Err(ServerRunError::ModCheckFailed(report)) => {
                        let problem = Problem::new(s::server_mods_check_stopped(&report.summary()))
                            .with_hint(Hint::FixMods);
                        job.mod_check = Some(report);
                        JobState::Failed(problem)
                    }
                    Err(ServerRunError::Launcher(LauncherError::Cancelled)) => JobState::Cancelled,
                    Err(e) => JobState::Failed(Problem::from_error(&e)),
                }
            },
            cx,
        )
    });
    job.update(cx, |j, _| j.server = Some(for_job));
    job
}

fn step_text(step: ServerStep) -> &'static str {
    match step {
        ServerStep::Version => "Reading the version",
        ServerStep::Loader => "Picking the mod loader version",
        ServerStep::Files => "Downloading the server files",
        ServerStep::Installer => "Downloading the NeoForge installer",
        ServerStep::RunInstaller => "Running the NeoForge installer",
    }
}

fn fold_server(job: &mut Job, msg: ServerMsg) {
    match msg {
        ServerMsg::Line(stream, line) => job.log.push(stream, line),
        ServerMsg::Event(e) => match e {
            ServerRunEvent::Install(ServerEvent::Step(step)) => {
                job.progress.stage(step_text(step));
                job.log.push(LogStream::Launcher, step_text(step));
            }
            ServerRunEvent::Install(ServerEvent::Download(p)) => {
                job.progress.download("Downloading the server files", &p)
            }
            ServerRunEvent::Install(ServerEvent::InstallerOutput(line)) => {
                job.log.push(LogStream::Stdout, line)
            }
            ServerRunEvent::Install(ServerEvent::Launch(e)) => {
                job.progress.apply(&e);
                if let Some((level, text)) = note(&e) {
                    job.log.push(LogStream::Launcher, text.clone());
                    if level == NoteLevel::Warning {
                        job.warnings.push(text);
                    }
                }
            }
            ServerRunEvent::Ready(r) => job.progress.stage(s::server_running(&r.label())),
            ServerRunEvent::Synced(r) => {
                if r.changed() {
                    job.log.push(
                        LogStream::Launcher,
                        s::server_mods_synced(r.copied.len(), r.removed.len()),
                    );
                }
                for f in &r.conflicts {
                    job.warnings.push(s::server_sync_conflict(f));
                }
                for f in &r.missing {
                    job.warnings.push(s::server_sync_missing(f));
                }
            }
            ServerRunEvent::LookUpFailed(_) => job.warnings.push(s::LOOK_UP_FAILED.into()),
            ServerRunEvent::ModCheck(report) => {
                job.warnings.push(s::mod_check_warnings(&report.summary()));
                job.mod_check = Some(report);
            }
            ServerRunEvent::Started { pid, label } => {
                job.game_running = true;
                job.progress.stage(s::server_running(&label));
                job.log
                    .push(LogStream::Launcher, s::server_started(&label, pid));
            }
            ServerRunEvent::Command(c) => job.log.push(LogStream::Launcher, format!("> {c}")),
            ServerRunEvent::Stopping => {
                job.progress.stage(s::SERVER_STOPPING);
                job.log.push(LogStream::Launcher, s::SERVER_STOPPING);
            }
            ServerRunEvent::Killed => job.log.push(LogStream::Launcher, s::SERVER_KILLED),
            // The server's own history; the stage keeps saying where the
            // server is.
            ServerRunEvent::History(e) => {
                if let Some((level, text)) = note(&e) {
                    job.log.push(LogStream::Launcher, text.clone());
                    if level == NoteLevel::Warning {
                        job.warnings.push(text);
                    }
                }
            }
            ServerRunEvent::Exited(exit) => {
                job.game_running = false;
                let text = s::server_exited(exit.status.code());
                job.progress.stage(text.clone());
                job.log.push(LogStream::Launcher, text);
            }
        },
    }
}

/// Open the Minecraft EULA dialog; `then` runs after the user agreed and
/// the agreement was recorded.
pub fn open_eula(profile: &Profile, then: Option<ModCheck>, window: &mut Window, cx: &mut App) {
    let view = cx.new(|_| EulaView {
        profile: profile.clone(),
        then,
        busy: false,
        error: None,
    });
    window.open_dialog(cx, move |d, _, _| {
        d.title(s::EULA_TITLE).w(px(480.)).child(view.clone())
    });
}

struct EulaView {
    profile: Profile,
    /// Start the server afterwards, with this mods check.
    then: Option<ModCheck>,
    busy: bool,
    error: Option<String>,
}

impl EulaView {
    fn agree(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let (services, profile) = (AppState::services(cx), self.profile.clone());
        let work =
            background::run(move || flow::accept_eula(&services.launcher_for(&profile), &profile));
        self.busy = true;
        cx.notify();
        cx.spawn_in(window, async move |this, cx| {
            let result = work.await;
            this.update_in(cx, |this, window, cx| {
                this.busy = false;
                match result {
                    Ok(Ok(())) => {
                        window.close_dialog(cx);
                        if let Some(mode) = this.then {
                            start_server(&this.profile, Some(mode), cx);
                        }
                        AppState::get(cx)
                            .profiles
                            .clone()
                            .update(cx, |_, cx| cx.notify());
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

impl Render for EulaView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme().clone();
        v_flex()
            .gap_3()
            .child(div().text_sm().child(s::EULA_TEXT))
            .child(
                div()
                    .text_xs()
                    .text_color(theme.muted_foreground)
                    .child(flow::EULA_URL),
            )
            .when_some(self.error.clone(), |d, e| {
                d.child(div().text_xs().text_color(theme.danger).child(e))
            })
            .child(
                h_flex()
                    .justify_end()
                    .gap_2()
                    .child(
                        Button::new("read-eula")
                            .outline()
                            .icon(Icon::new(IconName::ExternalLink))
                            .label(s::READ_EULA)
                            .on_click(|_, _, cx| cx.open_url(flow::EULA_URL)),
                    )
                    .child(
                        Button::new("agree-eula")
                            .primary()
                            .label(s::AGREE_EULA)
                            .loading(self.busy)
                            .disabled(self.busy)
                            .on_click(cx.listener(|this, _, window, cx| this.agree(window, cx))),
                    ),
            )
    }
}

/// What the tab shows, read off the UI thread.
struct Loaded {
    state: ServerState,
    props: ServerProperties,
    shared: Vec<SharedMod>,
    own: Vec<InstalledMod>,
    look_up_failed: bool,
    dir: std::path::PathBuf,
    client_mods: std::path::PathBuf,
}

pub struct ServerTab {
    id: String,
    loaded: Option<Loaded>,
    loading: bool,
    problem: Option<Problem>,
    /// A setting, mod switch or removal is being written.
    changing: bool,
    memory: Entity<InputState>,
    port: Entity<InputState>,
    motd: Entity<InputState>,
    max_players: Entity<InputState>,
    command: Entity<InputState>,
    console: UniformListScrollHandle,
    console_len: usize,
    /// A server or server-mods job ran at the last look.
    job_running: bool,
    /// A server process ran at the last look.
    server_up: bool,
    /// What is wrong with the settings typed in.
    settings_error: Option<String>,
    /// The inputs were filled from the loaded settings.
    filled: bool,
    /// The server's own git history.
    history: Entity<HistoryTab>,
}

impl ServerTab {
    pub fn new(profile: &Profile, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let state = AppState::get(cx);
        let (profiles, jobs) = (state.profiles.clone(), state.jobs.clone());
        cx.observe(&profiles, |_, _, cx| cx.notify()).detach();
        let key = server_key(&profile.id);
        let id = profile.id.clone();
        cx.observe(&jobs, move |this, jobs, cx| {
            let mut running = false;
            let mut game = false;
            for j in jobs.read(cx).running(cx) {
                let j = j.read(cx);
                let p = j.profile.as_deref();
                if p == Some(key.as_str()) || p == Some(id.as_str()) {
                    running = true;
                    game |= j.game_running;
                }
            }
            // Read again when a job ends, and when a server has started:
            // by then it is installed and the EULA agreed to.
            if (this.job_running && !running) || (game && !this.server_up) {
                this.reload(cx);
            }
            this.job_running = running;
            this.server_up = game;
            cx.notify();
        })
        .detach();
        let input = |placeholder: &'static str, window: &mut Window, cx: &mut Context<Self>| {
            cx.new(|cx| InputState::new(window, cx).placeholder(placeholder))
        };
        let command = input(s::SERVER_COMMAND_PLACEHOLDER, window, cx);
        cx.subscribe_in(&command, window, |this, _, e: &InputEvent, window, cx| {
            if let InputEvent::PressEnter { .. } = e {
                this.send(window, cx);
            }
        })
        .detach();
        let mut this = Self {
            id: profile.id.clone(),
            loaded: None,
            loading: false,
            problem: None,
            changing: false,
            memory: input(s::SERVER_MEMORY_PLACEHOLDER, window, cx),
            port: input("25565", window, cx),
            motd: input("A Minecraft Server", window, cx),
            max_players: input("20", window, cx),
            command,
            console: UniformListScrollHandle::new(),
            console_len: 0,
            job_running: false,
            server_up: false,
            settings_error: None,
            filled: false,
            history: cx.new(|cx| HistoryTab::new(profile, HistoryKind::Server, window, cx)),
        };
        this.reload(cx);
        this
    }

    fn profile(&self, cx: &App) -> Option<Profile> {
        AppState::get(cx).profiles.read(cx).get(&self.id).cloned()
    }

    /// The newest server job of this profile.
    fn job(&self, cx: &App) -> Option<Entity<Job>> {
        let key = server_key(&self.id);
        AppState::get(cx)
            .jobs
            .read(cx)
            .jobs
            .iter()
            .rev()
            .find(|j| {
                let j = j.read(cx);
                j.kind == JobKind::Server && j.profile.as_deref() == Some(key.as_str())
            })
            .cloned()
    }

    fn busy(&self, cx: &App) -> bool {
        self.changing
            || AppState::get(cx)
                .jobs
                .read(cx)
                .profile_busy(&server_key(&self.id), cx)
    }

    pub fn reload(&mut self, cx: &mut Context<Self>) {
        let Some(profile) = self.profile(cx) else {
            return;
        };
        if profile.server.is_none() {
            self.loaded = None;
            cx.notify();
            return;
        }
        let services = AppState::services(cx);
        let work = background::run(move || -> Result<Loaded, LauncherError> {
            let launcher = services.launcher_for(&profile);
            let (shared, failed) = flow::shared_mods(&launcher, &profile)?;
            let own = if profile.loader.is_some() {
                launcher.server_mods(&profile)?.manifest()?.mods
            } else {
                Vec::new()
            };
            Ok(Loaded {
                state: launcher.server_state(&profile)?,
                props: flow::properties(&launcher, &profile)?,
                shared,
                own,
                look_up_failed: failed.is_some(),
                dir: launcher.server_dir(&profile).path().to_owned(),
                client_mods: profile.game_dir_path(launcher.layout()).join("mods"),
            })
        });
        self.loading = true;
        cx.notify();
        cx.spawn(async move |this, cx| {
            let result = work.await;
            this.update(cx, |this, cx| {
                this.loading = false;
                match result {
                    Ok(Ok(l)) => {
                        this.loaded = Some(l);
                        this.problem = None;
                        this.filled = false;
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

    /// Run a quick change off the UI thread, then read everything again.
    fn change(
        &mut self,
        work: impl FnOnce(
            &ferrite_launcher::Launcher,
            &Profile,
        ) -> Result<Option<Profile>, LauncherError>
        + Send
        + 'static,
        done: Option<&'static str>,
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
                    Ok(Ok(saved)) => {
                        if let Some(p) = saved {
                            let profiles = AppState::get(cx).profiles.clone();
                            profiles.update(cx, |m, cx| m.put(p, cx));
                        }
                        if let Some(text) = done {
                            window.push_notification(Notification::success(text), cx);
                        }
                    }
                    Ok(Err(e)) => this.problem = Some(Problem::from_error(&e)),
                    Err(e) => this.problem = Some(Problem::new(e)),
                }
                this.reload(cx);
            })
            .ok();
        })
        .detach();
    }

    fn create(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.change(
            |l, p| {
                let saved = flow::change_setting(l, &p.id, |s| {
                    s.get_or_insert_with(ServerSetting::default);
                })?;
                Ok(Some(saved))
            },
            None,
            window,
            cx,
        );
    }

    fn start(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(profile) = self.profile(cx) else {
            return;
        };
        let agreed = self.loaded.as_ref().is_some_and(|l| l.state.eula);
        self.console_len = 0;
        if agreed {
            start_server(&profile, None, cx);
        } else {
            open_eula(&profile, Some(profile.mod_check), window, cx);
        }
    }

    fn install(&mut self, cx: &mut Context<Self>) {
        let Some(profile) = self.profile(cx) else {
            return;
        };
        let services = AppState::services(cx);
        let spec = JobSpec {
            kind: JobKind::Server,
            title: s::job_server(&profile.name),
            profile: Some(server_key(&profile.id)),
            stop: None,
        };
        AppState::jobs(cx).update(cx, |jobs, cx| {
            jobs.start(
                spec,
                move |r: &Reporter<ServerMsg>| {
                    let launcher = services.launcher_for(&profile);
                    launcher.install_server(&profile, &r.cancel, &|e| {
                        r.emit(ServerMsg::Event(ServerRunEvent::Install(e)))
                    })
                },
                fold_server,
                |job, result, _| match result {
                    Ok(record) => {
                        job.log
                            .push(LogStream::Launcher, s::server_installed(&record.label()));
                        job.notes.push(s::server_installed(&record.label()));
                        JobState::Succeeded
                    }
                    Err(LauncherError::Cancelled) => JobState::Cancelled,
                    Err(e) => JobState::Failed(Problem::from_error(&e)),
                },
                cx,
            )
        });
    }

    fn send(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let line = self.command.read(cx).value().trim().to_owned();
        if line.is_empty() {
            return;
        }
        let Some(job) = self.job(cx) else { return };
        let sent = job
            .read(cx)
            .server
            .as_ref()
            .is_some_and(|c| job.read(cx).game_running && c.send(&line));
        if sent {
            self.command.update(cx, |i, cx| i.set_value("", window, cx));
        }
    }

    fn save_settings(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let read = |i: &Entity<InputState>, cx: &App| i.read(cx).value().trim().to_owned();
        let (memory, port, motd, max) = (
            read(&self.memory, cx),
            read(&self.port, cx),
            read(&self.motd, cx),
            read(&self.max_players, cx),
        );
        let memory = if memory.is_empty() {
            None
        } else {
            match memory.parse::<u32>() {
                Ok(m) => Some(m),
                Err(_) => {
                    self.settings_error = Some(s::bad_server_memory(&memory));
                    cx.notify();
                    return;
                }
            }
        };
        let port = match port.parse::<u16>() {
            Ok(p) if p > 0 => Some(p),
            _ if port.is_empty() => None,
            _ => {
                self.settings_error = Some(s::bad_server_port(&port));
                cx.notify();
                return;
            }
        };
        let max_players = match max.parse::<u32>() {
            Ok(n) => Some(n),
            _ if max.is_empty() => None,
            _ => {
                self.settings_error = Some(s::bad_max_players(&max));
                cx.notify();
                return;
            }
        };
        self.settings_error = None;
        let props = ServerProperties {
            port,
            motd: (!motd.is_empty()).then_some(motd),
            max_players,
            online_mode: None,
        };
        self.change(
            move |l, p| {
                let saved = flow::change_setting(l, &p.id, |s| {
                    if let Some(s) = s {
                        s.max_memory_mb = memory;
                    }
                })?;
                flow::save_properties(l, &saved, &props)?;
                Ok(Some(saved))
            },
            Some(s::SERVER_SAVED),
            window,
            cx,
        );
    }

    fn toggle(&mut self, m: &SharedMod, on: bool, window: &mut Window, cx: &mut Context<Self>) {
        let (key, runs) = (m.key.clone(), m.runs_on_server);
        self.change(
            move |l, p| Ok(Some(flow::set_shared(l, &p.id, &key, runs, on)?)),
            None,
            window,
            cx,
        );
    }

    fn remove_own(&mut self, m: &InstalledMod, window: &mut Window, cx: &mut Context<Self>) {
        let (source, id) = (m.source, m.project_id.clone());
        self.change(
            move |l, p| {
                l.server_mods(p)?.remove(&id, Some(source), false, false)?;
                Ok(None)
            },
            None,
            window,
            cx,
        );
    }

    fn delete(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(profile) = self.profile(cx) else {
            return;
        };
        let path = self
            .loaded
            .as_ref()
            .map(|l| l.dir.display().to_string())
            .unwrap_or_default();
        let this = cx.entity().downgrade();
        window.open_dialog(cx, move |d, _, _| {
            let this = this.clone();
            let profile = profile.clone();
            d.title(s::DELETE_SERVER_TITLE).w(px(460.)).child(
                v_flex()
                    .gap_3()
                    .child(div().text_sm().child(s::delete_server_text(&path)))
                    .child(
                        h_flex().justify_end().child(
                            Button::new("delete-server-confirm")
                                .danger()
                                .label(s::DELETE_SERVER_CONFIRM)
                                .on_click(move |_, window, cx| {
                                    window.close_dialog(cx);
                                    let p = profile.clone();
                                    this.update(cx, |this, cx| {
                                        this.change(
                                            move |l, _| {
                                                l.delete_server(&p)?;
                                                Ok(Some(flow::change_setting(l, &p.id, |s| {
                                                    *s = None
                                                })?))
                                            },
                                            None,
                                            window,
                                            cx,
                                        )
                                    })
                                    .ok();
                                }),
                        ),
                    ),
            )
        });
    }

    fn fill_inputs(&mut self, profile: &Profile, window: &mut Window, cx: &mut Context<Self>) {
        let Some(l) = &self.loaded else { return };
        if self.filled {
            return;
        }
        self.filled = true;
        let memory = profile
            .server
            .as_ref()
            .and_then(|s| s.max_memory_mb)
            .map(|m| m.to_string())
            .unwrap_or_default();
        let port = l.props.port.map(|p| p.to_string()).unwrap_or_default();
        let motd = l.props.motd.clone().unwrap_or_default();
        let max = l
            .props
            .max_players
            .map(|n| n.to_string())
            .unwrap_or_default();
        self.memory
            .update(cx, |i, cx| i.set_value(memory, window, cx));
        self.port.update(cx, |i, cx| i.set_value(port, window, cx));
        self.motd.update(cx, |i, cx| i.set_value(motd, window, cx));
        self.max_players
            .update(cx, |i, cx| i.set_value(max, window, cx));
    }

    fn render_none(&self, cx: &mut Context<Self>) -> gpui::AnyElement {
        let theme = cx.theme().clone();
        v_flex()
            .items_center()
            .justify_center()
            .gap_3()
            .py_10()
            .px_8()
            .rounded(theme.radius)
            .border_1()
            .border_dashed()
            .border_color(theme.border)
            .child(
                Icon::new(IconName::Server)
                    .large()
                    .text_color(theme.muted_foreground),
            )
            .child(div().text_lg().font_semibold().child(s::SERVER_NONE_TITLE))
            .child(
                div()
                    .max_w(px(520.))
                    .text_sm()
                    .text_center()
                    .text_color(theme.muted_foreground)
                    .child(s::SERVER_NONE_TEXT),
            )
            .child(
                Button::new("create-server")
                    .primary()
                    .icon(Icon::new(IconName::Plus))
                    .label(s::CREATE_SERVER)
                    .disabled(self.changing)
                    .on_click(cx.listener(|this, _, window, cx| this.create(window, cx))),
            )
            .into_any_element()
    }

    fn render_status(&self, job: Option<&Entity<Job>>, cx: &mut Context<Self>) -> gpui::AnyElement {
        let theme = cx.theme().clone();
        let running = job.filter(|j| j.read(cx).is_running()).cloned();
        let game = running.as_ref().is_some_and(|j| j.read(cx).game_running);
        let busy = self.busy(cx);
        let mut lines = v_flex().flex_1().min_w_0().gap_1();
        if let Some(l) = &self.loaded {
            let installed = match &l.state.record {
                Some(r) if l.state.fits => s::server_installed(&r.label()),
                Some(r) => s::server_outdated(&r.label()),
                None => s::SERVER_NOT_INSTALLED.to_owned(),
            };
            lines = lines
                .child(div().text_sm().font_medium().child(installed))
                .child(
                    h_flex()
                        .gap_1p5()
                        .text_xs()
                        .text_color(if l.state.eula {
                            theme.success
                        } else {
                            theme.warning
                        })
                        .child(
                            Icon::new(if l.state.eula {
                                IconName::CircleCheck
                            } else {
                                IconName::TriangleAlert
                            })
                            .xsmall(),
                        )
                        .child(if l.state.eula {
                            s::SERVER_EULA_AGREED
                        } else {
                            s::SERVER_EULA_NOT_AGREED
                        }),
                )
                .child(help(s::server_folder(&l.dir.display().to_string()), cx));
        }
        let main = match &running {
            Some(job) => {
                let job = job.clone();
                let stopping = job
                    .read(cx)
                    .server
                    .as_ref()
                    .is_some_and(|c| c.stop.is_cancelled());
                if game && stopping {
                    Button::new("server-main")
                        .danger()
                        .min_w(px(132.))
                        .icon(Icon::new(IconName::Square))
                        .label(s::KILL_SERVER)
                        .on_click(move |_, _, cx| {
                            if let Some(c) = &job.read(cx).server {
                                c.kill.cancel();
                            }
                        })
                } else {
                    Button::new("server-main")
                        .map(|b| if game { b.danger() } else { b.outline() })
                        .min_w(px(132.))
                        .icon(Icon::new(if game { IconName::Square } else { IconName::X }))
                        .label(if game { s::STOP_SERVER } else { s::CANCEL })
                        .on_click(move |_, _, cx| {
                            let j = job.read(cx);
                            match (&j.server, j.game_running) {
                                (Some(c), true) => c.stop.cancel(),
                                _ => j.cancel.cancel(),
                            }
                        })
                }
            }
            None => Button::new("server-main")
                .primary()
                .min_w(px(132.))
                .icon(Icon::new(IconName::Play))
                .label(s::START_SERVER)
                .disabled(busy || self.loaded.is_none())
                .on_click(cx.listener(|this, _, window, cx| this.start(window, cx))),
        };
        let installed = self
            .loaded
            .as_ref()
            .is_some_and(|l| l.state.record.is_some() && l.state.fits);
        let dir = self.loaded.as_ref().map(|l| l.dir.clone());
        h_flex()
            .gap_3()
            .items_start()
            .p_4()
            .rounded(theme.radius)
            .border_1()
            .border_color(theme.border)
            .child(
                Icon::new(IconName::Server)
                    .large()
                    .text_color(theme.muted_foreground),
            )
            .child(lines)
            .child(
                h_flex()
                    .gap_1()
                    .when_some(dir, |d, dir| {
                        d.child(
                            Button::new("server-folder")
                                .ghost()
                                .icon(Icon::new(IconName::FolderOpen))
                                .tooltip(s::OPEN_SERVER_FOLDER)
                                .on_click(move |_, _, cx| cx.open_with_system(&dir)),
                        )
                    })
                    .child(
                        Button::new("server-delete")
                            .ghost()
                            .icon(Icon::new(IconName::Trash))
                            .tooltip(s::DELETE_SERVER)
                            .disabled(running.is_some() || busy)
                            .on_click(cx.listener(|this, _, window, cx| this.delete(window, cx))),
                    )
                    .child(
                        Button::new("server-install")
                            .outline()
                            .icon(Icon::new(IconName::Download))
                            .label(if installed {
                                s::REINSTALL_SERVER
                            } else {
                                s::INSTALL_SERVER
                            })
                            .disabled(running.is_some() || busy)
                            .on_click(cx.listener(|this, _, _, cx| this.install(cx))),
                    )
                    .child(main),
            )
            .into_any_element()
    }

    fn render_job(
        &mut self,
        profile: &Profile,
        job: Option<Entity<Job>>,
        cx: &mut Context<Self>,
    ) -> gpui::AnyElement {
        let theme = cx.theme().clone();
        let mut body = v_flex().gap_3();
        let Some(job) = job else {
            return body
                .child(
                    v_flex()
                        .h(px(120.))
                        .items_center()
                        .justify_center()
                        .gap_2()
                        .rounded(theme.radius)
                        .border_1()
                        .border_dashed()
                        .border_color(theme.border)
                        .text_sm()
                        .text_color(theme.muted_foreground)
                        .child(Icon::new(IconName::Terminal).large())
                        .child(s::SERVER_CONSOLE_EMPTY),
                )
                .into_any_element();
        };
        let j = job.read(cx);
        if j.is_running() && !j.game_running {
            let p = &j.progress;
            let stage = if p.stage.is_empty() {
                s::PREPARING.to_owned()
            } else {
                p.stage.clone()
            };
            body = body.child(
                v_flex()
                    .gap_1p5()
                    .child(div().text_sm().child(stage))
                    .child(
                        Progress::new("server-progress")
                            .value(p.fraction().map_or(0.0, |f| f * 100.0))
                            .loading(p.fraction().is_none()),
                    ),
            );
        }
        if let JobState::Failed(problem) = &j.state {
            if problem.hint == Some(Hint::AgreeToEula) {
                let p = profile.clone();
                body = body.child(
                    h_flex()
                        .gap_2()
                        .p_3()
                        .rounded(theme.radius)
                        .border_1()
                        .border_color(theme.warning)
                        .child(div().flex_1().text_sm().child(problem.title.clone()))
                        .child(
                            Button::new("eula-from-problem")
                                .small()
                                .primary()
                                .label(s::HINT_EULA)
                                .on_click(move |_, window, cx| {
                                    open_eula(&p, Some(p.mod_check), window, cx)
                                }),
                        ),
                );
            } else {
                body = body.child(problem_panel(
                    format!("server-job-{}", j.id),
                    problem,
                    Some(profile),
                    cx,
                ));
            }
            if let Some(report) = &j.mod_check {
                let p = profile.clone();
                body =
                    body.child(
                        v_flex()
                            .gap_1()
                            .p_3()
                            .rounded(theme.radius)
                            .border_1()
                            .border_color(theme.border)
                            .children(report_lines(report).into_iter().take(30).map(
                                |(sev, line)| {
                                    div()
                                        .text_xs()
                                        .text_color(if sev == Severity::Error {
                                            theme.danger
                                        } else {
                                            theme.warning
                                        })
                                        .child(line)
                                },
                            ))
                            .child(
                                h_flex().pt_1().child(
                                    Button::new("server-start-anyway")
                                        .small()
                                        .outline()
                                        .label(s::START_ANYWAY)
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            this.console_len = 0;
                                            start_server(&p, Some(ModCheck::Off), cx);
                                        })),
                                ),
                            ),
                    );
            }
        }
        if !j.warnings.is_empty() {
            body = body.child(
                v_flex()
                    .gap_0p5()
                    .p_2()
                    .rounded(theme.radius)
                    .bg(theme.warning.opacity(0.1))
                    .children(j.warnings.iter().map(|w| {
                        h_flex()
                            .items_start()
                            .gap_2()
                            .text_xs()
                            .child(
                                Icon::new(IconName::TriangleAlert)
                                    .xsmall()
                                    .text_color(theme.warning),
                            )
                            .child(div().flex_1().min_w_0().child(w.clone()))
                    })),
            );
        }
        let len = j.log.len();
        let game = j.game_running;
        if len != self.console_len && len > 0 {
            self.console.scroll_to_item(len - 1, ScrollStrategy::Bottom);
            self.console_len = len;
        }
        let list = uniform_list(
            "server-console",
            len,
            cx.processor(move |this, range: std::ops::Range<usize>, _window, cx| {
                let theme = cx.theme().clone();
                let Some(job) = this.job(cx) else {
                    return Vec::new();
                };
                let job = job.read(cx);
                range
                    .filter_map(|i| job.log.get(i).map(|l| (i, l.clone())))
                    .map(|(i, line)| {
                        let color = match line.stream {
                            LogStream::Stdout => theme.foreground,
                            LogStream::Stderr => theme.warning,
                            LogStream::Launcher => theme.primary,
                        };
                        div()
                            .id(i)
                            .px_3()
                            .h(px(18.))
                            .whitespace_nowrap()
                            .text_color(color)
                            .child(SharedString::from(line.text))
                    })
                    .collect()
            }),
        )
        .track_scroll(&self.console)
        .size_full();
        body.child(
            v_flex()
                .h(px(300.))
                .rounded(theme.radius)
                .border_1()
                .border_color(theme.border)
                .bg(theme.muted.opacity(0.4))
                .child(
                    v_flex()
                        .flex_1()
                        .min_h_0()
                        .py_1()
                        .font_family(theme.mono_font_family.clone())
                        .text_xs()
                        .child(list),
                )
                .child(
                    h_flex()
                        .p_2()
                        .gap_2()
                        .border_t_1()
                        .border_color(theme.border)
                        .child(
                            div()
                                .flex_1()
                                .child(Input::new(&self.command).small().disabled(!game)),
                        )
                        .child(
                            Button::new("server-send")
                                .small()
                                .outline()
                                .icon(Icon::new(IconName::SendHorizontal))
                                .label(s::SEND)
                                .disabled(!game)
                                .on_click(cx.listener(|this, _, window, cx| this.send(window, cx))),
                        ),
                ),
        )
        .into_any_element()
    }

    fn render_settings(&self, cx: &mut Context<Self>) -> gpui::AnyElement {
        let busy = self.busy(cx);
        v_flex()
            .gap_3()
            .child(div().text_base().font_semibold().child(s::SERVER_SETTINGS))
            .child(label_row(
                s::SERVER_MEMORY,
                div().w(px(160.)).child(Input::new(&self.memory).small()),
            ))
            .child(label_row(
                s::SERVER_PORT,
                div().w(px(160.)).child(Input::new(&self.port).small()),
            ))
            .child(label_row(
                s::SERVER_MOTD,
                div().w(px(360.)).child(Input::new(&self.motd).small()),
            ))
            .child(label_row(
                s::SERVER_MAX_PLAYERS,
                div()
                    .w(px(160.))
                    .child(Input::new(&self.max_players).small()),
            ))
            .child(label_row("", help(s::SERVER_SETTINGS_HELP, cx)))
            .when_some(self.settings_error.clone(), |d, e| {
                d.child(label_row(
                    "",
                    div().text_xs().text_color(cx.theme().danger).child(e),
                ))
            })
            .child(label_row(
                "",
                Button::new("save-server-settings")
                    .small()
                    .primary()
                    .label(s::SAVE_SERVER_SETTINGS)
                    .disabled(busy)
                    .on_click(cx.listener(|this, _, window, cx| this.save_settings(window, cx))),
            ))
            .into_any_element()
    }

    fn render_shared(&self, profile: &Profile, cx: &mut Context<Self>) -> gpui::AnyElement {
        let theme = cx.theme().clone();
        let Some(l) = &self.loaded else {
            return div().into_any_element();
        };
        let mut section = v_flex().gap_2();
        let on = l.shared.iter().filter(|m| m.included).count();
        section = section
            .child(
                h_flex()
                    .gap_2()
                    .items_baseline()
                    .child(div().text_base().font_semibold().child(s::SHARED_MODS))
                    .when(profile.loader.is_some(), |d| {
                        d.child(help(s::shared_count(on, l.shared.len()), cx))
                    }),
            )
            .child(help(
                if profile.loader.is_some() {
                    s::SHARED_MODS_HELP
                } else {
                    s::NO_LOADER_SERVER_MODS
                },
                cx,
            ));
        if l.look_up_failed {
            section = section.child(
                div()
                    .text_xs()
                    .text_color(theme.warning)
                    .child(s::LOOK_UP_FAILED),
            );
        }
        let busy = self.busy(cx);
        let mut list = v_flex().gap_1();
        for (i, m) in l.shared.iter().enumerate() {
            let file = Some(l.client_mods.join(&m.file_name));
            let icon = IconRequest::new(m.icon_url.as_deref(), file);
            let icon = project_icon(icon.as_ref(), &m.title, px(32.), cx);
            let reason = match (m.runs_on_server, m.basis) {
                (Some(true), Basis::Source) => s::WORKS_ON_SERVERS_SOURCE,
                (Some(false), Basis::Source) => s::CLIENT_ONLY_SOURCE,
                (Some(true), Basis::Jar) => s::WORKS_ON_SERVERS_JAR,
                (Some(false), Basis::Jar) => s::CLIENT_ONLY_JAR,
                _ => s::SERVER_UNKNOWN,
            };
            let reason_color = theme.muted_foreground;
            let mut name = h_flex()
                .gap_1p5()
                .child(div().text_sm().font_medium().child(m.title.clone()));
            if !m.explicit {
                name = name.child(
                    div()
                        .px_1p5()
                        .rounded(px(4.))
                        .text_xs()
                        .text_color(theme.muted_foreground)
                        .bg(theme.muted_foreground.opacity(0.12))
                        .child(s::DEPENDENCY_BADGE),
                );
            }
            let row = m.clone();
            list = list.child(
                h_flex()
                    .gap_3()
                    .px_3()
                    .py_2()
                    .rounded(theme.radius)
                    .border_1()
                    .border_color(theme.border)
                    .when(!m.included, |d| d.opacity(0.7))
                    .child(icon)
                    .child(
                        v_flex()
                            .flex_1()
                            .min_w_0()
                            .gap_0p5()
                            .child(name)
                            .child(div().text_xs().text_color(reason_color).child(reason))
                            .when(!m.needs_left_out.is_empty(), |d| {
                                d.child(
                                    h_flex()
                                        .gap_1()
                                        .text_xs()
                                        .text_color(theme.warning)
                                        .child(Icon::new(IconName::TriangleAlert).xsmall())
                                        .child(s::needs_left_out(&m.needs_left_out.join(", "))),
                                )
                            }),
                    )
                    .child(
                        Switch::new(SharedString::from(format!("shared-{i}")))
                            .small()
                            .checked(m.included)
                            .disabled(busy)
                            .on_click(cx.listener(move |this, on: &bool, window, cx| {
                                this.toggle(&row, *on, window, cx)
                            })),
                    ),
            );
        }
        section.child(list).into_any_element()
    }

    fn render_own(&self, profile: &Profile, cx: &mut Context<Self>) -> gpui::AnyElement {
        let theme = cx.theme().clone();
        let Some(l) = &self.loaded else {
            return div().into_any_element();
        };
        if profile.loader.is_none() {
            return div().into_any_element();
        }
        let busy = self.busy(cx);
        let p = profile.clone();
        let mut list = v_flex().gap_1();
        if l.own.is_empty() {
            list = list.child(help(s::SERVER_OWN_MODS_EMPTY, cx));
        }
        for (i, m) in l.own.iter().enumerate() {
            let file = Some(l.dir.join("mods").join(&m.file_name));
            let icon = IconRequest::new(m.icon_url.as_deref(), file);
            let icon = project_icon(icon.as_ref(), &m.title, px(32.), cx);
            let row = m.clone();
            list = list.child(
                h_flex()
                    .gap_3()
                    .px_3()
                    .py_2()
                    .rounded(theme.radius)
                    .border_1()
                    .border_color(theme.border)
                    .child(icon)
                    .child(
                        v_flex()
                            .flex_1()
                            .min_w_0()
                            .gap_0p5()
                            .child(div().text_sm().font_medium().child(m.title.clone()))
                            .child(help(
                                format!("{} · {}", m.version_number, m.source.name()),
                                cx,
                            )),
                    )
                    .child(
                        Button::new(SharedString::from(format!("own-remove-{i}")))
                            .xsmall()
                            .ghost()
                            .icon(Icon::new(IconName::Trash))
                            .tooltip(s::REMOVE)
                            .disabled(busy)
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.remove_own(&row, window, cx)
                            })),
                    ),
            );
        }
        v_flex()
            .gap_2()
            .child(
                h_flex()
                    .gap_2()
                    .child(
                        v_flex()
                            .flex_1()
                            .gap_0p5()
                            .child(div().text_base().font_semibold().child(s::SERVER_OWN_MODS))
                            .child(help(s::SERVER_OWN_MODS_HELP, cx)),
                    )
                    .child(
                        Button::new("add-server-mods")
                            .small()
                            .outline()
                            .icon(Icon::new(IconName::Plus))
                            .label(s::ADD_SERVER_MODS)
                            .disabled(busy)
                            .on_click(move |_, window, cx| {
                                add_dialog::open(&p, Adding::ServerMods, window, cx)
                            }),
                    ),
            )
            .child(list)
            .into_any_element()
    }
}

impl Render for ServerTab {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme().clone();
        let Some(profile) = self.profile(cx) else {
            return div().into_any_element();
        };
        if profile.server.is_none() {
            return v_flex()
                .gap_3()
                .child(self.render_none(cx))
                .when_some(self.problem.clone(), |d, p| {
                    d.child(problem_panel("server-problem", &p, Some(&profile), cx))
                })
                .into_any_element();
        }
        if self.loaded.is_none() && !self.loading && self.problem.is_none() {
            self.reload(cx);
        }
        self.fill_inputs(&profile, window, cx);
        let job = self.job(cx);
        let status = self.render_status(job.as_ref(), cx);
        let console = self.render_job(&profile, job, cx);
        v_flex()
            .gap_4()
            .pb_4()
            .child(status)
            .when_some(self.problem.clone(), |d, p| {
                d.child(problem_panel("server-problem", &p, Some(&profile), cx))
            })
            .child(console)
            .child(div().h(px(1.)).bg(theme.border))
            .child(self.render_settings(cx))
            .child(div().h(px(1.)).bg(theme.border))
            .child(self.render_shared(&profile, cx))
            // A server without a loader has no mods of its own.
            .when(profile.loader.is_some(), |d| {
                d.child(div().h(px(1.)).bg(theme.border))
                    .child(self.render_own(&profile, cx))
            })
            .child(div().h(px(1.)).bg(theme.border))
            .child(
                v_flex()
                    .gap_3()
                    .child(div().text_base().font_semibold().child(s::SERVER_HISTORY))
                    .child(self.history.clone()),
            )
            .into_any_element()
    }
}

/// Download and install `plan` into the server of `profile` (mods of the
/// server alone), as a job.
pub fn start_server_apply(
    profile: &Profile,
    plan: ferrite_launcher::InstallPlan,
    cx: &mut App,
) -> Entity<Job> {
    let services = AppState::services(cx);
    let profile = profile.clone();
    let spec = JobSpec {
        kind: JobKind::Mods,
        title: s::job_server(&profile.name),
        profile: Some(server_key(&profile.id)),
        stop: None,
    };
    AppState::jobs(cx).update(cx, |jobs, cx| {
        jobs.start(
            spec,
            move |r: &Reporter<ferrite_net::download::Progress>| -> Result<usize, LauncherError> {
                let launcher = services.launcher_for(&profile);
                let installed = launcher
                    .server_mods(&profile)?
                    .apply(&plan, &r.cancel, &|p| r.emit(p.clone()))?;
                Ok(installed.len())
            },
            |job, p| job.progress.download(s::DOWNLOADING_MODS, &p),
            |job, result, _| match result {
                Ok(n) => {
                    job.notes.push(s::mods_installed(n));
                    JobState::Succeeded
                }
                Err(e) if mods_cancelled(&e) => JobState::Cancelled,
                Err(e) => JobState::Failed(Problem::from_error(&e)),
            },
            cx,
        )
    })
}

/// Whether an error means the server's mods download was cancelled.
pub fn mods_cancelled(e: &LauncherError) -> bool {
    matches!(
        e,
        LauncherError::Mods(ModsError::Download(
            ferrite_net::download::DownloadError::Cancelled
        ))
    )
}
