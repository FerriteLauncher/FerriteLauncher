//! A profile's dedicated server: install what it needs, build the mods that
//! come from projects of the user's and changed, share the profile's mods with it, check its mods, start it, pass console commands
//! to it and stop it, in the one order that works. The server only starts
//! once the user agreed to the Minecraft EULA; Ferrite never agrees for
//! them ([`accept_eula`] is for the front end to call when they did).

use std::process::ExitStatus;
use std::sync::Arc;
use std::sync::mpsc::{Receiver, Sender, channel};
use std::time::{Duration, Instant};

use ferrite_launcher::{
    LaunchEvent, Launcher, LauncherError, ModCheck, ModCheckReport, Profile, ServerEvent,
    ServerSetting, ServerState, Severity,
};
use ferrite_net::download::CancelToken;
use ferrite_process::{GameProcess, LineHandler};
pub use ferrite_server::eula::EULA_URL;
use ferrite_server::mods::{SharedMod, SyncReport};
use ferrite_server::properties::Properties;
pub use ferrite_server::properties::{DEFAULT_PORT, MAX_PLAYERS, MOTD, ONLINE_MODE, PORT};
use ferrite_server::{ServerRecord, eula};

use crate::flows::mod_projects::{self, BeforeStartError, BuildEvent, BuildFailed, Builds};

/// How often a running server is polled for its exit, commands and a stop.
const POLL: Duration = Duration::from_millis(100);
/// How long a server may take to stop after the `stop` command before it
/// is killed.
pub const STOP_GRACE: Duration = Duration::from_secs(60);
/// The console command that saves the world and stops the server.
pub const STOP_COMMAND: &str = "stop";

/// What happens while a server is started and runs, in order.
#[derive(Debug)]
pub enum ServerRunEvent {
    /// Install steps, downloads, Java choice and warnings.
    Install(ServerEvent),
    /// A mod of the profile is built from its project.
    Build(BuildEvent),
    /// The install is done (or was in place and fits).
    Ready(Box<ServerRecord>),
    /// The shared mods were copied in or taken out.
    Synced(SyncReport),
    /// Modrinth could not be asked which mods run on a server; the
    /// records are used as they are.
    LookUpFailed(String),
    /// The mods check found warnings (or errors in `warn` mode); the
    /// server starts anyway.
    ModCheck(Box<ModCheckReport>),
    /// The server process exists.
    Started { pid: u32, label: String },
    /// A console command was sent.
    Command(String),
    /// The stop command was sent; the server is saving and stopping.
    Stopping,
    /// The server did not stop in time and was killed.
    Killed,
    /// The server exited.
    Exited(ServerExit),
    /// The server's own git history: a commit before the start, a commit
    /// and a push after the exit, or a warning when one failed (a
    /// [`LaunchEvent::History`] or [`LaunchEvent::Warning`]).
    History(LaunchEvent),
}

/// How the server ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ServerExit {
    pub status: ExitStatus,
    /// The launcher asked it to stop.
    pub stopped: bool,
    /// It did not stop in time and was killed.
    pub killed: bool,
}

#[derive(Debug, thiserror::Error)]
pub enum ServerRunError {
    /// The user has not agreed to the Minecraft EULA for this server. The
    /// front end shows the EULA, and starts again after the user agreed
    /// and [`accept_eula`] recorded it.
    #[error("the server only starts once you agree to the Minecraft EULA ({EULA_URL})")]
    EulaNotAccepted,
    /// The mods check found errors in `strict` mode; nothing was started.
    #[error("the mods check found {} on the server; it was not started", .0.summary())]
    ModCheckFailed(Box<ModCheckReport>),
    /// A mod could not be built from its project; nothing was started.
    #[error(transparent)]
    Build(Box<BuildFailed>),
    #[error(transparent)]
    Launcher(#[from] LauncherError),
}

impl From<BeforeStartError> for ServerRunError {
    fn from(e: BeforeStartError) -> Self {
        match e {
            BeforeStartError::Build(failed) => ServerRunError::Build(failed),
            BeforeStartError::Launcher(e) => ServerRunError::Launcher(e),
        }
    }
}

/// Cancelling the preparation; commands for the running server and its
/// stop.
#[derive(Debug, Clone)]
pub struct ServerControl {
    pub cancel: CancelToken,
    /// Send the stop command, and kill the server if it does not stop in
    /// [`STOP_GRACE`].
    pub stop: CancelToken,
    /// Kill the server at once.
    pub kill: CancelToken,
    commands: Sender<String>,
}

impl ServerControl {
    /// A control and the receiving end of its commands, which [`run`]
    /// takes.
    pub fn new() -> (Self, Receiver<String>) {
        let (commands, rx) = channel();
        (
            Self {
                cancel: CancelToken::new(),
                stop: CancelToken::new(),
                kill: CancelToken::new(),
                commands,
            },
            rx,
        )
    }

    /// Type a line into the server's console. Returns `false` when the
    /// server is no longer running.
    pub fn send(&self, line: &str) -> bool {
        self.commands.send(line.to_owned()).is_ok()
    }
}

/// Record that the user agreed to the Minecraft EULA for the server of
/// `profile`. Only call this when the user agreed, in their own action.
pub fn accept_eula(launcher: &Launcher, profile: &Profile) -> Result<(), LauncherError> {
    Ok(eula::accept(&launcher.server_dir(profile))?)
}

/// Change the server setting of the stored profile `id` (`None` removes
/// the server from the profile, not its directory) and save it. Works on
/// the stored profile, so changes made elsewhere meanwhile are kept.
pub fn change_setting(
    launcher: &Launcher,
    id: &str,
    change: impl FnOnce(&mut Option<ServerSetting>),
) -> Result<Profile, LauncherError> {
    let store = launcher.profiles();
    let mut profile = store.get(id)?;
    change(&mut profile.server);
    store.save(&profile)?;
    Ok(profile)
}

/// Put the profile mod `key` on the server (`on`) or leave it off,
/// then copy the server's mods again when it is installed. Returns the
/// saved profile.
pub fn set_shared(
    launcher: &Launcher,
    id: &str,
    key: &str,
    runs_on_server: Option<bool>,
    on: bool,
) -> Result<Profile, LauncherError> {
    let profile = change_setting(launcher, id, |s| {
        if let Some(s) = s {
            s.set_included(key, runs_on_server, on);
        }
    })?;
    if profile.server.is_some() && launcher.server_dir(&profile).record()?.is_some() {
        launcher.sync_server_mods(&profile)?;
    }
    Ok(profile)
}

/// The settings `server.properties` holds that front ends show.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ServerProperties {
    pub port: Option<u16>,
    pub motd: Option<String>,
    pub max_players: Option<u32>,
    pub online_mode: Option<bool>,
}

/// The settings in the server's `server.properties` (unset until the
/// server or the user wrote them).
pub fn properties(
    launcher: &Launcher,
    profile: &Profile,
) -> Result<ServerProperties, LauncherError> {
    let p = Properties::load(&launcher.server_dir(profile))?;
    Ok(ServerProperties {
        port: p.get(PORT).and_then(|v| v.trim().parse().ok()),
        motd: p.get(MOTD),
        max_players: p.get(MAX_PLAYERS).and_then(|v| v.trim().parse().ok()),
        online_mode: p.get(ONLINE_MODE).map(|v| v.trim() == "true"),
    })
}

/// Write the given settings into `server.properties`, keeping every other
/// line. Unset fields are left as they are.
pub fn save_properties(
    launcher: &Launcher,
    profile: &Profile,
    props: &ServerProperties,
) -> Result<(), LauncherError> {
    let dir = launcher.server_dir(profile);
    let mut p = Properties::load(&dir)?;
    if let Some(port) = props.port {
        p.set(PORT, &port.to_string());
    }
    if let Some(motd) = &props.motd {
        p.set(MOTD, motd);
    }
    if let Some(n) = props.max_players {
        p.set(MAX_PLAYERS, &n.to_string());
    }
    if let Some(on) = props.online_mode {
        p.set(ONLINE_MODE, if on { "true" } else { "false" });
    }
    Ok(p.save(&dir)?)
}

/// The profile's mods and whether the server gets each, after asking
/// Modrinth about the ones whose record does not say (failures of that
/// are returned beside the list; the list is still right for the rest).
pub fn shared_mods(
    launcher: &Launcher,
    profile: &Profile,
) -> Result<(Vec<SharedMod>, Option<String>), LauncherError> {
    let failed = if profile.loader.is_some() {
        launcher
            .look_up_server_support(profile)
            .err()
            .map(|e| crate::Problem::from_error(&e).full_text())
    } else {
        None
    };
    Ok((launcher.server_shared_mods(profile)?, failed))
}

/// Install the server when nothing is installed or the install no longer
/// fits the profile.
pub fn ensure_installed(
    launcher: &Launcher,
    profile: &Profile,
    cancel: &CancelToken,
    on_event: &(dyn Fn(ServerRunEvent) + Sync),
) -> Result<ServerRecord, LauncherError> {
    let state: ServerState = launcher.server_state(profile)?;
    let record = match state.record {
        Some(r) if state.fits => r,
        _ => launcher.install_server(profile, cancel, &|e| on_event(ServerRunEvent::Install(e)))?,
    };
    on_event(ServerRunEvent::Ready(Box::new(record.clone())));
    Ok(record)
}

/// The whole start: the EULA, the builds of mods that changed (unless
/// `builds` says not to), the install, the shared mods, the mods check, a commit of the server's history (when it is on), the start,
/// then the console until the server exits, and a commit and push of the
/// history after it.
/// `mod_check` replaces the profile's mode for this start (`Off` to start
/// anyway).
#[allow(clippy::too_many_arguments)]
pub fn run(
    launcher: &Launcher,
    profile: &Profile,
    mod_check: ModCheck,
    builds: Builds,
    control: &ServerControl,
    commands: Receiver<String>,
    on_line: Arc<LineHandler>,
    on_event: &(dyn Fn(ServerRunEvent) + Sync),
) -> Result<ServerExit, ServerRunError> {
    if profile.server.is_none() {
        return Err(LauncherError::NoServer(profile.name.clone()).into());
    }
    if !eula::accepted(&launcher.server_dir(profile)).map_err(LauncherError::from)? {
        return Err(ServerRunError::EulaNotAccepted);
    }
    let build = |e| on_event(ServerRunEvent::Build(e));
    mod_projects::before_start(launcher, profile, builds, Some(&control.cancel), &build)?;
    let record = ensure_installed(launcher, profile, &control.cancel, on_event)?;
    if control.cancel.is_cancelled() {
        return Err(LauncherError::Cancelled.into());
    }
    if profile.loader.is_some() {
        if let Err(e) = launcher.look_up_server_support(profile) {
            on_event(ServerRunEvent::LookUpFailed(
                crate::Problem::from_error(&e).full_text(),
            ));
        }
        let report = launcher.sync_server_mods(profile)?;
        on_event(ServerRunEvent::Synced(report));
    }
    let java = launcher.server_java(profile, &record, &control.cancel, &|e| {
        on_event(ServerRunEvent::Install(ServerEvent::Launch(e)))
    })?;
    if mod_check != ModCheck::Off {
        if let Some(report) = launcher.check_server_mods(profile, &record, Some(java.major))? {
            if mod_check == ModCheck::Strict && report.has_errors() {
                return Err(ServerRunError::ModCheckFailed(Box::new(report)));
            }
            if report.at_least(Severity::Warning).next().is_some() {
                on_event(ServerRunEvent::ModCheck(Box::new(report)));
            }
        }
    }
    if control.cancel.is_cancelled() {
        return Err(LauncherError::Cancelled.into());
    }
    let command = launcher.server_command(profile, &record, &java)?;
    let launch = |e| on_event(ServerRunEvent::Install(ServerEvent::Launch(e)));
    let isolation = command.isolation(&launch);
    if let Some(note) = launcher.server_sandbox_note(profile) {
        launch(LaunchEvent::Warning(format!("sandbox: {note}")));
    }
    let spec = command.spec;
    on_event(ServerRunEvent::Install(ServerEvent::Launch(
        LaunchEvent::Launching(
            std::iter::once(spec.program.display().to_string())
                .chain(spec.args.iter().cloned())
                .collect(),
        ),
    )));
    let history = |e| on_event(ServerRunEvent::History(e));
    let pending = launcher.server_history_before_start(profile, &history);
    let process = ferrite_process::spawn_isolated_with_input(&spec, on_line, isolation)
        .map_err(LauncherError::from)?;
    on_event(ServerRunEvent::Started {
        pid: process.id(),
        label: record.label(),
    });
    let exit = wait(process, control, commands, on_event)?;
    launcher.server_history_after_exit(profile, exit.status.code(), pending, &history);
    Ok(exit)
}

/// Pass commands to the server until it exits; on a stop, send the stop
/// command and kill the server if it has not exited after
/// [`STOP_GRACE`].
pub fn wait(
    mut process: GameProcess,
    control: &ServerControl,
    commands: Receiver<String>,
    on_event: &(dyn Fn(ServerRunEvent) + Sync),
) -> Result<ServerExit, LauncherError> {
    let mut stopping: Option<Instant> = None;
    let mut killed = false;
    loop {
        if process.try_wait()?.is_some() {
            break;
        }
        while let Ok(line) = commands.try_recv() {
            let line = line.trim().to_owned();
            if line.is_empty() {
                continue;
            }
            if process.send_line(&line).is_ok() {
                on_event(ServerRunEvent::Command(line.clone()));
                if line == STOP_COMMAND && stopping.is_none() {
                    stopping = Some(Instant::now());
                    on_event(ServerRunEvent::Stopping);
                }
            }
        }
        if control.stop.is_cancelled() && stopping.is_none() {
            stopping = Some(Instant::now());
            on_event(ServerRunEvent::Stopping);
            if process.send_line(STOP_COMMAND).is_err() {
                // No console to talk to: nothing to wait for.
                stopping = Some(Instant::now() - STOP_GRACE);
            }
        }
        let overdue = stopping.is_some_and(|t| t.elapsed() >= STOP_GRACE);
        if !killed && (control.kill.is_cancelled() || overdue) {
            killed = true;
            process.kill()?;
            on_event(ServerRunEvent::Killed);
        }
        std::thread::sleep(POLL);
    }
    let status = process.wait()?;
    let exit = ServerExit {
        status,
        stopped: stopping.is_some(),
        killed,
    };
    on_event(ServerRunEvent::Exited(exit));
    Ok(exit)
}

#[cfg(all(test, unix))]
mod tests {
    use std::sync::Mutex;

    use ferrite_process::LaunchSpec;

    use super::*;

    fn console() -> LaunchSpec {
        LaunchSpec {
            program: "/bin/sh".into(),
            args: vec![
                "-c".into(),
                "echo Done; while read l; do echo \"> $l\"; [ \"$l\" = stop ] && exit 0; done"
                    .into(),
            ],
            working_dir: std::env::temp_dir(),
            env: vec![],
            clear_env: false,
        }
    }

    #[test]
    fn commands_reach_the_server_and_stop_ends_it() {
        let lines = Arc::new(Mutex::new(Vec::new()));
        let sink = lines.clone();
        let events = Mutex::new(Vec::new());
        let process = ferrite_process::spawn_with_input(
            &console(),
            Arc::new(move |_, l| sink.lock().unwrap().push(l.to_owned())),
        )
        .unwrap();
        let (control, rx) = ServerControl::new();
        assert!(control.send("list"));
        let c = control.clone();
        std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(300));
            c.stop.cancel();
        });
        let exit = wait(process, &control, rx, &|e| {
            events.lock().unwrap().push(format!("{e:?}"))
        })
        .unwrap();
        assert!(exit.stopped && !exit.killed && exit.status.success());
        assert_eq!(*lines.lock().unwrap(), ["Done", "> list", "> stop"]);
        let events = events.into_inner().unwrap();
        assert!(events[0].starts_with("Command(\"list\")"), "{events:?}");
        assert!(events.iter().any(|e| e == "Stopping"));
    }

    #[test]
    fn a_server_that_ignores_stop_is_killed_when_asked() {
        let spec = LaunchSpec {
            args: vec!["-c".into(), "while read l; do :; done; sleep 30".into()],
            ..console()
        };
        let process = ferrite_process::spawn_with_input(&spec, Arc::new(|_, _| {})).unwrap();
        let (control, rx) = ServerControl::new();
        control.stop.cancel();
        let c = control.clone();
        std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(300));
            c.kill.cancel();
        });
        let exit = wait(process, &control, rx, &|_| {}).unwrap();
        assert!(exit.stopped && exit.killed);
    }
}
