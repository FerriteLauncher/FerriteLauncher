//! Installing and starting the game, waiting for it, and what happens
//! after it exits, in the one order that works: the account is resolved
//! before any download (a bad account fails fast), mods from projects of the
//! user's are built when their source changed, the mods are checked
//! before the game starts, a kept skin and cape are put back just before
//! it, the launch is recorded once the process exists and the play time
//! while it runs,
//! a crash is explained, a way back is offered when mods were updated
//! since the game last ran well, the mods of a sandboxed game are compared
//! with what they were before it, and the git history is committed after it
//! exits, also after a stop.

use std::process::ExitStatus;
use std::sync::Arc;
use std::time::{Duration, Instant};

use ferrite_accounts::auth::Session;
use ferrite_launcher::modpacks::LastUpdate;
use ferrite_launcher::{
    CrashExplanation, GameClock, LaunchEvent, Launcher, LauncherError, LoaderKind, ModChanges,
    ModCheck, ModCheckReport, Prepared, Protection, Severity, UndoPlan, UpdateRun,
};
use ferrite_net::download::CancelToken;
use ferrite_process::{GameProcess, LineHandler};

use crate::flows::access;
use crate::flows::crash::CrashWatch;
use crate::flows::kept_look::{self, PutBack};
use crate::flows::mod_projects::{self, BeforeStartError, BuildEvent, BuildFailed, Builds};
use crate::flows::refusals;
use crate::flows::undo;

/// How often a running game is polled for its exit and for a stop.
const POLL: Duration = Duration::from_millis(200);

/// What happens during a play, in order.
#[derive(Debug)]
pub enum PlayEvent {
    /// Install, Java, sandbox, history and warning events of the launcher.
    Launch(LaunchEvent),
    /// A mod is built from its project. Sent before everything else.
    Build(BuildEvent),
    /// The version is installed and Java chosen.
    Prepared(Box<Prepared>),
    /// The mods check found warnings (or errors in `warn` mode); the game
    /// starts anyway.
    ModCheck(Box<ModCheckReport>),
    /// The game process exists.
    Started {
        pid: u32,
        version: String,
        player: String,
        /// What keeps the game in. Its network can change while it runs
        /// ([`ferrite_launcher::network_change`]).
        protection: Protection,
    },
    /// The account's kept skin or cape was put back before the start
    /// (see [`crate::flows::kept_look`]). Not sent when both were in place.
    LookPutBack(PutBack),
    /// The kept skin and cape could not be put back; the game starts
    /// anyway.
    LookNotPutBack(String),
    /// The launch could not be recorded on the profile (not fatal).
    RecordFailed(String),
    /// The play time of the game could not be recorded on the profile, or
    /// not all of it (not fatal). Sent before [`PlayEvent::Exited`].
    TimeNotRecorded(String),
    /// The game exited. Sent before the history is committed.
    Exited(Exit),
    /// It had crashed, and what is known about why. Sent after
    /// [`PlayEvent::Exited`].
    Crashed(Box<CrashExplanation>),
    /// The game crashed, or the mods check stopped it, and mods were
    /// updated since it last ran well: what going back would change. Sent
    /// after [`PlayEvent::Crashed`], or before the error of the check.
    FailedAfterUpdate(Box<UndoPlan>),
    /// The same after a modpack was updated.
    FailedAfterPackUpdate(Box<LastUpdate>),
    /// The files in `mods` changed while the sandboxed game ran;
    /// [`Launcher::put_mods_back`] restores them. Sent after
    /// [`PlayEvent::Exited`].
    ModsChanged(Box<ModChanges>),
    /// What was in `mods` could not be noted before the sandboxed game
    /// started, so changes to it will not be found (not fatal).
    ModsNotNoted(String),
}

/// A game that was started with [`start`].
pub struct Running {
    game: GameProcess,
    watch: CrashWatch,
    profile_id: Option<String>,
    /// Measures how long the profile is played.
    clock: Option<GameClock>,
    /// What the sandboxed game tried to reach.
    tried: Option<access::Tried>,
    /// What its network goes by, which can change while it runs.
    network: Option<access::NetworkInUse>,
}

/// How the game ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Exit {
    pub status: ExitStatus,
    /// The game was stopped from the launcher.
    pub stopped: bool,
}

impl Exit {
    pub fn code(&self) -> Option<i32> {
        self.status.code()
    }

    pub fn success(&self) -> bool {
        self.status.success()
    }
}

#[derive(Debug, thiserror::Error)]
pub enum PlayError {
    /// The mods check found errors in `strict` mode; nothing was started.
    /// The front end shows the report and may start again with
    /// [`ModCheck::Off`].
    #[error("the mods check found {}; the game was not started", .0.summary())]
    ModCheckFailed(Box<ModCheckReport>),
    /// A mod could not be built from its project; nothing was started. The
    /// front end may start again with [`Builds::None`].
    #[error(transparent)]
    Build(Box<BuildFailed>),
    #[error(transparent)]
    Launcher(#[from] LauncherError),
}

impl From<BeforeStartError> for PlayError {
    fn from(e: BeforeStartError) -> Self {
        match e {
            BeforeStartError::Build(failed) => PlayError::Build(failed),
            BeforeStartError::Launcher(e) => PlayError::Launcher(e),
        }
    }
}

/// What to play.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PlayTarget {
    /// Minecraft version (or `latest-release` / `latest-snapshot`).
    pub version: String,
    pub loader: Option<(LoaderKind, Option<String>)>,
    /// The profile to record the launch and the play time on.
    pub profile_id: Option<String>,
}

impl PlayTarget {
    pub fn profile(profile: &ferrite_launcher::Profile) -> Self {
        Self {
            version: profile.version.clone(),
            loader: ferrite_launcher::profile_loader(profile),
            profile_id: Some(profile.id.clone()),
        }
    }
}

/// Cancelling the preparation, and stopping the game once it runs.
#[derive(Debug, Clone, Default)]
pub struct PlayControl {
    pub cancel: CancelToken,
    pub stop: CancelToken,
}

/// Build the mods of the profile `id` that come from projects of the user's
/// and changed since their last build.
pub fn build_changed(
    launcher: &Launcher,
    id: &str,
    builds: Builds,
    cancel: Option<&CancelToken>,
    on_event: &(dyn Fn(PlayEvent) + Sync),
) -> Result<(), PlayError> {
    let profile = launcher.profiles().get(id).map_err(LauncherError::from)?;
    let on_event = |e| on_event(PlayEvent::Build(e));
    mod_projects::before_start(launcher, &profile, builds, cancel, &on_event)?;
    Ok(())
}

/// Install what `target` needs and choose Java. Fails first when it is not
/// known which folder the profile's game directory is.
pub fn prepare(
    launcher: &Launcher,
    target: &PlayTarget,
    cancel: &CancelToken,
    on_event: &(dyn Fn(PlayEvent) + Sync),
) -> Result<Prepared, LauncherError> {
    if let Some(id) = &target.profile_id {
        launcher.check_folder(id)?;
    }
    let prepared =
        launcher.prepare_with_loader(&target.version, target.loader.clone(), cancel, &|e| {
            on_event(PlayEvent::Launch(e))
        })?;
    on_event(PlayEvent::Prepared(Box::new(prepared.clone())));
    Ok(prepared)
}

/// The mods check before a launch. A report with warnings is sent as
/// [`PlayEvent::ModCheck`]; errors in `strict` mode stop the launch.
pub fn check(
    launcher: &Launcher,
    prepared: &Prepared,
    mode: ModCheck,
    on_event: &(dyn Fn(PlayEvent) + Sync),
) -> Result<(), PlayError> {
    match launcher.check_before_launch(prepared, mode) {
        Ok(Some(report)) => {
            if report.at_least(Severity::Warning).next().is_some() {
                on_event(PlayEvent::ModCheck(Box::new(report)));
            }
            Ok(())
        }
        Ok(None) => Ok(()),
        Err(LauncherError::ModCheckFailed(report)) => Err(PlayError::ModCheckFailed(report)),
        Err(e) => Err(e.into()),
    }
}

/// The game failed with the mods of the profile `id`: offer the way back
/// to those from before an update.
pub fn failed(launcher: &Launcher, id: Option<&str>, on_event: &(dyn Fn(PlayEvent) + Sync)) {
    let Some(profile) = undo::remember(launcher, id, UpdateRun::Failed) else {
        return;
    };
    if let Some(plan) = undo::offer(launcher, &profile) {
        on_event(PlayEvent::FailedAfterUpdate(Box::new(plan)));
    } else if let Some(plan) = undo::offer_pack(launcher, &profile) {
        on_event(PlayEvent::FailedAfterPackUpdate(Box::new(plan)));
    }
}

/// Put back the account's kept skin and cape, start the game and record
/// the launch on the profile.
pub fn start(
    launcher: &Launcher,
    prepared: &Prepared,
    session: &Session,
    profile_id: Option<&str>,
    on_line: Arc<LineHandler>,
    on_event: &(dyn Fn(PlayEvent) + Sync),
) -> Result<Running, LauncherError> {
    // The folder may have been renamed during the downloads. The game
    // would make an empty one in its place.
    if let Some(id) = profile_id {
        launcher.check_folder(id)?;
    }
    // Before the game starts, so it reads the kept look from the start.
    match kept_look::put_back(launcher, session) {
        Ok(Some(done)) if done.any() => on_event(PlayEvent::LookPutBack(done)),
        Ok(_) => {}
        Err(e) => on_event(PlayEvent::LookNotPutBack(
            crate::Problem::from_error(&e).full_text(),
        )),
    }
    // What the game is not to change: it may write to its game directory.
    if let Some(id) = profile_id.filter(|_| launcher.config().sandbox.protection().is_any()) {
        if let Err(e) = launcher.note_mods_before_game(id) {
            on_event(PlayEvent::ModsNotNoted(
                crate::Problem::from_error(&e).full_text(),
            ));
        }
    }
    let watch = CrashWatch::new(&launcher.game_dir());
    let (on_line, tried) = match launcher.config().sandbox.protection().is_any() {
        true => {
            let log = profile_id.map(|id| launcher.layout().sandbox_log(id));
            let own = launcher.own_files(prepared);
            let refused = (launcher.config().sandbox.protection().files)
                .then_some(move |path: &std::path::Path| own.refused(path));
            let (on_line, tried) = access::watching(on_line, log, refused);
            (refusals::watching(on_line), Some(tried))
        }
        false => (on_line, None),
    };
    let mut game = launcher.launch(
        prepared,
        session,
        &|e| on_event(PlayEvent::Launch(e)),
        watch.following(on_line),
    )?;
    let network = (profile_id.zip(game.take_control()))
        .map(|(id, control)| access::NetworkInUse::new(launcher, id, control));
    let clock = profile_id.map(|id| GameClock::start(launcher.layout(), id, Instant::now()));
    on_event(PlayEvent::Started {
        pid: game.id(),
        version: prepared.installed.version.id.clone(),
        player: session.name.clone(),
        protection: launcher.config().sandbox.protection(),
    });
    if let Some(id) = profile_id {
        if let Err(e) = launcher.record_played(id) {
            on_event(PlayEvent::RecordFailed(
                crate::Problem::from_error(&e).full_text(),
            ));
        }
    }
    Ok(Running {
        game,
        watch,
        profile_id: profile_id.map(str::to_owned),
        clock,
        tried,
        network,
    })
}

/// Wait for the game to exit, killing it when `stop` is set, record how
/// long it was played, explain its crash if it had one, then commit the history
/// ([`Launcher::after_exit`]).
pub fn wait(
    launcher: &Launcher,
    prepared: &Prepared,
    running: Running,
    stop: &CancelToken,
    on_event: &(dyn Fn(PlayEvent) + Sync),
) -> Result<Exit, LauncherError> {
    let Running {
        mut game,
        watch,
        profile_id,
        mut clock,
        tried,
        mut network,
    } = running;
    let profile_id = profile_id.as_deref();
    let pid = game.id();
    let mut stopped = false;
    // Whether a game that is stopped had got to its title screen.
    let mut settled = false;
    loop {
        if game.try_wait()?.is_some() {
            break;
        }
        if stop.is_cancelled() && !stopped {
            stopped = true;
            settled = watch.log().settled(Instant::now());
            game.kill()?;
        }
        if let Some(tried) = &tried {
            tried.save_when_due();
        }
        if let Some(network) = &mut network {
            network.follow(launcher);
        }
        if let Some(clock) = &mut clock {
            // One that fails is made up for by the next, or by the end.
            let _ = clock.tick(Instant::now());
        }
        std::thread::sleep(POLL);
    }
    if let Some(Err(e)) = clock.map(|c| c.finish(Instant::now())) {
        on_event(PlayEvent::TimeNotRecorded(
            crate::Problem::from_error(&e).full_text(),
        ));
    }
    // Collects the status again and drains the output readers.
    let status = game.wait()?;
    drop(tried);
    let exit = Exit { status, stopped };
    on_event(PlayEvent::Exited(exit));
    let crash = (!stopped).then(|| watch.explain(launcher, prepared, pid, status));
    match crash {
        Some(Some(crash)) => {
            on_event(PlayEvent::Crashed(Box::new(crash)));
            failed(launcher, profile_id, on_event);
        }
        Some(None) => {
            undo::remember(launcher, profile_id, UpdateRun::Worked);
        }
        None if settled => {
            undo::remember(launcher, profile_id, UpdateRun::Worked);
        }
        None => {}
    }
    if let Some(id) = profile_id.filter(|_| launcher.config().sandbox.protection().is_any()) {
        match launcher.mods_changed_by_game(id) {
            Ok(Some(changes)) if !changes.is_empty() => {
                on_event(PlayEvent::ModsChanged(Box::new(changes)))
            }
            Ok(_) => {}
            Err(e) => on_event(PlayEvent::ModsNotNoted(
                crate::Problem::from_error(&e).full_text(),
            )),
        }
    }
    launcher.after_exit(status.code(), &|e| on_event(PlayEvent::Launch(e)));
    Ok(exit)
}

/// The whole play: build, prepare, check, start and wait. `mod_check`
/// replaces the configured mode for this launch (`Off` to start anyway).
#[allow(clippy::too_many_arguments)]
pub fn run(
    launcher: &Launcher,
    target: &PlayTarget,
    session: &Session,
    mod_check: ModCheck,
    builds: Builds,
    control: &PlayControl,
    on_line: Arc<LineHandler>,
    on_event: &(dyn Fn(PlayEvent) + Sync),
) -> Result<Exit, PlayError> {
    if let Some(id) = &target.profile_id {
        build_changed(launcher, id, builds, Some(&control.cancel), on_event)?;
    }
    let prepared = prepare(launcher, target, &control.cancel, on_event)?;
    if control.cancel.is_cancelled() {
        return Err(LauncherError::Cancelled.into());
    }
    check(launcher, &prepared, mod_check, on_event).inspect_err(|e| {
        if matches!(e, PlayError::ModCheckFailed(_)) {
            failed(launcher, target.profile_id.as_deref(), on_event);
        }
    })?;
    let game = start(
        launcher,
        &prepared,
        session,
        target.profile_id.as_deref(),
        on_line,
        on_event,
    )?;
    Ok(wait(launcher, &prepared, game, &control.stop, on_event)?)
}
