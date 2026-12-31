//! Applies a sandbox [`Policy`] to the game process with the backend of
//! the running OS.
//!
//! | OS      | Files                          | Network                 |
//! |---------|--------------------------------|-------------------------|
//! | Linux   | Landlock (`linux`), a helper that answers the game's connections (`linux::runner`), and `bwrap` where it works (`linux::bubblewrap`) | seccomp + Landlock TCP |
//! | macOS   | Seatbelt via `sandbox-exec` (`macos`) | Seatbelt |
//! | Windows | AppContainer (`windows`) | AppContainer capabilities |
//!
//! [`prepare`] never falls back to an unsandboxed launch: when the OS
//! cannot enforce a policy at all it returns an error, and the caller
//! decides whether to launch without a sandbox. Protections that only
//! newer kernels provide are reported in [`Sandbox::warnings`].

// What a backend would do is plain data, so it is tested on every OS; only
// the backend of the running OS is in the program.
#[cfg(any(target_os = "linux", windows))]
mod gate;
#[cfg(target_os = "linux")]
mod linux;
#[cfg(any(target_os = "macos", test))]
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
mod macos;
#[cfg(any(target_os = "linux", test))]
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
mod seccomp;
#[cfg(any(windows, test))]
#[cfg_attr(not(windows), allow(dead_code))]
mod windows;

/// How a sandboxed game on Windows reaches the launcher.
#[cfg(windows)]
pub use windows::{doorway, helper, wfp};

use std::io;
use std::path::{Path, PathBuf};
#[cfg(any(target_os = "linux", windows))]
use std::sync::Arc;

use ferrite_process::{Isolation, LaunchSpec};
use ferrite_sandbox::network::{NetworkAccess, NetworkSettings};
use ferrite_sandbox::{Authority, Policy, Protection};

#[derive(Debug, thiserror::Error)]
pub enum SandboxError {
    #[error(
        "the game sandbox is not available on {0} yet; open the files and the network to the game in the profile's sandbox settings to play"
    )]
    UnsupportedOs(&'static str),
    #[cfg(target_os = "linux")]
    #[error(transparent)]
    Linux(#[from] crate::linux::LinuxSandboxError),
    #[cfg(windows)]
    #[error(transparent)]
    Windows(#[from] crate::windows::WindowsSandboxError),
    #[error("{0} is missing, so the game cannot be sandboxed")]
    MissingTool(PathBuf),
    #[error("Ferrite runs in a sandbox itself, where macOS allows no other")]
    Nested,
    #[error(
        "the sandbox on {0} cannot allow or block single addresses yet; allow or block all of the network in the profile's sandbox settings"
    )]
    NetworkRules(&'static str),
    #[cfg(windows)]
    #[error(
        "the sandbox on Windows follows rules for single addresses, and limits the network of a game whose files are open, only with its network helper; turn on \"Network rules on Windows\" in Ferrite's settings, or allow all of the network in the profile's sandbox settings"
    )]
    NoNetworkHelper,
    #[cfg(windows)]
    #[error(transparent)]
    NetworkRuleNotHere(#[from] crate::windows::network::NotHere),
    #[cfg(windows)]
    #[error("the file that lets Java use its files in the sandbox could not be written")]
    Agent(#[source] io::Error),
    #[error("sandbox directory {path} could not be created")]
    PrivateDir {
        path: PathBuf,
        #[source]
        source: io::Error,
    },
}

/// What the running OS can enforce, for status pages and `ferrite
/// sandbox check`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Support {
    /// Whether [`prepare`] can succeed for this.
    pub available: bool,
    /// The mechanism that would be used, or why there is none.
    pub mechanism: String,
    /// Protections the OS cannot provide.
    pub missing: Vec<String>,
}

/// Report what enforces `protects` on this machine.
pub fn support(protects: Protection) -> Support {
    if !protects.is_any() {
        return Support {
            available: true,
            mechanism: "none needed".to_owned(),
            missing: Vec::new(),
        };
    }
    imp::support(protects)
}

enum Kind {
    #[cfg(target_os = "linux")]
    Linux(Arc<LinuxConfine>),
    #[cfg(target_os = "linux")]
    Runner(Arc<crate::linux::runner::Runner>),
    #[cfg(target_os = "macos")]
    Seatbelt(String),
    #[cfg(windows)]
    Windows(Arc<WindowsGame>),
    /// No backend on this OS; never constructed.
    #[cfg(not(any(target_os = "linux", target_os = "macos", windows)))]
    #[allow(dead_code)]
    Never(std::convert::Infallible),
}

/// A prepared sandbox for one launch.
pub struct Sandbox {
    protects: Protection,
    mechanism: String,
    warnings: Vec<String>,
    env: Vec<(String, String)>,
    jvm_args: Vec<String>,
    kind: Kind,
}

impl std::fmt::Debug for Sandbox {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Sandbox")
            .field("protects", &self.protects)
            .field("mechanism", &self.mechanism)
            .field("warnings", &self.warnings)
            .finish_non_exhaustive()
    }
}

impl Sandbox {
    pub fn protects(&self) -> Protection {
        self.protects
    }

    /// The kernel or OS feature doing the work, e.g. `Landlock ABI 7`.
    pub fn mechanism(&self) -> &str {
        &self.mechanism
    }

    /// One line for the launch log.
    pub fn summary(&self) -> String {
        format!("{} ({})", self.protects.description(), self.mechanism)
    }

    /// Protections this OS does not provide for this launch.
    pub fn warnings(&self) -> &[String] {
        &self.warnings
    }

    /// Add a warning of the launcher's about this launch.
    pub fn warn(&mut self, warning: String) {
        self.warnings.push(warning);
    }

    /// JVM arguments to add after the version's own JVM arguments.
    pub fn jvm_args(&self) -> &[String] {
        &self.jvm_args
    }

    /// Give `spec` the sandbox's environment, and on macOS run it through
    /// `sandbox-exec`.
    pub fn apply(&self, spec: &mut LaunchSpec) {
        let mut env = self.env.clone();
        env.append(&mut spec.env);
        spec.env = env;
        spec.clear_env = true;
        match &self.kind {
            #[cfg(target_os = "linux")]
            Kind::Linux(_) | Kind::Runner(_) => {}
            #[cfg(target_os = "macos")]
            Kind::Seatbelt(profile) => {
                let (program, args) = crate::macos::wrap(profile, &spec.program, &spec.args);
                spec.program = program;
                spec.args = args;
            }
            #[cfg(windows)]
            Kind::Windows(_) => {}
            #[cfg(not(any(target_os = "linux", target_os = "macos", windows)))]
            Kind::Never(never) => match *never {},
        }
    }

    /// How `ferrite-process` must start the game for this sandbox.
    pub fn isolation(&self) -> Isolation {
        match &self.kind {
            #[cfg(target_os = "linux")]
            Kind::Linux(c) => Isolation::Confine(c.clone()),
            #[cfg(target_os = "linux")]
            Kind::Runner(r) => Isolation::Spawner(r.clone()),
            #[cfg(target_os = "macos")]
            Kind::Seatbelt(_) => Isolation::None,
            #[cfg(windows)]
            Kind::Windows(c) => Isolation::Spawner(c.clone()),
            #[cfg(not(any(target_os = "linux", target_os = "macos", windows)))]
            Kind::Never(never) => match *never {},
        }
    }
}

/// Every program that starts sandboxed games calls this first in `main`.
///
/// On Linux a sandboxed game runs under a helper, which is the launcher's own
/// program started again with a special argument. In such a process this
/// function does the helper's work and never returns. Without the call, games
/// are started without the helper, and the sandbox is weaker
/// ([`Sandbox::warnings`]).
pub fn run_if_asked() {
    #[cfg(target_os = "linux")]
    crate::linux::runner::run_if_asked();
    #[cfg(windows)]
    {
        crate::windows::doorway::run_if_asked();
        crate::windows::helper::run_if_asked();
    }
}

/// What a watched game gets to trust when a rule is about the path of an
/// encrypted connection. `None` where games cannot be watched.
pub fn new_authority() -> io::Result<Option<Authority>> {
    #[cfg(any(target_os = "linux", windows))]
    return crate::gate::authority().map(Some);
    #[cfg(not(any(target_os = "linux", windows)))]
    Ok(None)
}

/// Whether the sandbox can open a game's encrypted connections to see their
/// path, for a rule about one: where games are watched, and on Windows
/// where the network helper sends them to the gate.
pub fn can_look_inside() -> bool {
    #[cfg(windows)]
    return crate::windows::helper::can_gate();
    #[cfg(not(windows))]
    can_watch()
}

/// Whether rules about single addresses can be enforced here, and what the
/// game tries to reach can be told.
pub fn can_watch() -> bool {
    #[cfg(target_os = "linux")]
    return crate::linux::runner::usable();
    #[cfg(not(target_os = "linux"))]
    false
}

/// Whether the sandbox of the game directory `game_dir` leaves `path` open to
/// the game as it does the folder that `path` is in, which the game may use.
/// On Windows that is written on each file, and not on all: a file that came
/// while the game ran may lack it until the next start, and one that is also
/// a file elsewhere (a hard link) does not get it.
pub fn is_open_to_game(game_dir: &Path, path: &Path, write: bool) -> bool {
    #[cfg(windows)]
    return crate::windows::is_open(game_dir, path, write).unwrap_or(true);
    #[cfg(not(windows))]
    {
        let _ = (game_dir, path, write);
        true
    }
}

/// The network helper of the Windows sandbox, which an administrator
/// installs once so that games can be given rules for single addresses.
/// Elsewhere there is none to install.
pub mod network_helper {
    use std::io;

    /// Whether this system can have the helper at all.
    pub const EXISTS: bool = cfg!(windows);

    /// Whether the helper is installed and answers.
    pub fn is_running() -> bool {
        #[cfg(windows)]
        return crate::windows::helper::is_running();
        #[cfg(not(windows))]
        false
    }

    /// Install it; Windows asks for an administrator's permission.
    pub fn install() -> io::Result<()> {
        #[cfg(windows)]
        return crate::windows::helper::install();
        #[cfg(not(windows))]
        Err(io::Error::new(
            io::ErrorKind::Unsupported,
            "only Windows has a network helper",
        ))
    }

    /// Remove it; Windows asks for an administrator's permission.
    pub fn uninstall() -> io::Result<()> {
        #[cfg(windows)]
        return crate::windows::helper::uninstall();
        #[cfg(not(windows))]
        Ok(())
    }
}

/// Whether rules for the network (other than all or nothing) can be
/// followed here, and what they block can be told: where games can be
/// watched, and on Windows while the sandbox's network helper runs.
pub fn can_follow_network_rules() -> bool {
    #[cfg(windows)]
    return crate::windows::helper::is_running();
    #[cfg(not(windows))]
    can_watch()
}

/// What becomes of a game that runs when the network of its profile is set to
/// something else.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NetworkChange {
    /// It goes by the new setting.
    Now,
    /// New connections go by the new setting. Those that are open stay, and
    /// so do ways out that nothing watches in a game that started without
    /// rules (UDP).
    NewConnections,
    /// Its network is allowed, but each connection still goes through what
    /// looked at it, which takes time.
    StillWatched,
    /// It stays as it is until it is started again.
    NextStart,
}

/// What a game that was started with `from` makes of `to`
/// ([`change_network`]).
pub fn network_change(from: Protection, to: NetworkAccess) -> NetworkChange {
    use NetworkAccess::{Allowed, Blocked, Rules};

    if from.network == to {
        return NetworkChange::Now;
    }
    if cfg!(target_os = "linux") && can_watch() {
        return match (from.network, to) {
            // Without the files there is nothing around a game with an allowed
            // network, and a blocked one has no sockets.
            (Allowed, _) if from.files => NetworkChange::NewConnections,
            (Allowed | Blocked, _) => NetworkChange::NextStart,
            (Rules, Blocked) => NetworkChange::NewConnections,
            (Rules, _) => NetworkChange::Now,
        };
    }
    match (from.network, to) {
        (Rules, Blocked) if cfg!(windows) => NetworkChange::Now,
        (Rules, Allowed) if cfg!(windows) => NetworkChange::StillWatched,
        _ => NetworkChange::NextStart,
    }
}

/// Whether the connections of a game that is kept in like this can be told.
/// Nothing that could see them is in between where the network is allowed, but
/// for the one that answers the `connect` calls of a Linux game whose files
/// are kept from it; and with a blocked network there are none.
pub fn tells_connections(protects: Protection) -> bool {
    match protects.network {
        NetworkAccess::Allowed => protects.files && can_watch(),
        NetworkAccess::Rules => can_follow_network_rules(),
        NetworkAccess::Blocked => false,
    }
}

/// Have a running game go by other settings for the network, as far as
/// [`network_change`] says. `control` is what
/// [`ferrite_process::GameProcess::take_control`] gave.
pub fn change_network(control: &mut dyn io::Write, to: &NetworkSettings) -> io::Result<()> {
    let mut line = serde_json::to_vec(to)?;
    line.push(b'\n');
    control.write_all(&line)
}

/// Create the sandbox's private directories and prepare the backend.
pub fn prepare(policy: &Policy) -> Result<Sandbox, SandboxError> {
    for dir in &policy.private_dirs {
        create_private_dir(&policy.game_dir, dir).map_err(|source| SandboxError::PrivateDir {
            path: dir.clone(),
            source,
        })?;
    }
    let mut sandbox = imp::prepare(policy)?;
    sandbox.warnings.extend(policy.notes.iter().cloned());
    Ok(sandbox)
}

/// Create `dir`, which is inside the game directory `game`, such that no
/// directory between them is a symlink. The game can write to its game
/// directory, so it could have replaced them with links to elsewhere; the
/// launcher, which is not sandboxed, must not create or use directories
/// through such links.
fn create_private_dir(game: &Path, dir: &Path) -> io::Result<()> {
    let inside = dir
        .strip_prefix(game)
        .map_err(|_| io::ErrorKind::InvalidInput)?;
    std::fs::create_dir_all(game)?;
    let mut path = game.to_owned();
    for name in inside {
        path.push(name);
        real_dir(&path)?;
    }
    Ok(())
}

fn real_dir(path: &Path) -> io::Result<()> {
    match path.symlink_metadata() {
        Ok(m) if m.is_dir() => Ok(()),
        Ok(_) => {
            std::fs::remove_file(path)?;
            std::fs::create_dir(path)
        }
        Err(e) if e.kind() == io::ErrorKind::NotFound => std::fs::create_dir(path),
        Err(e) => Err(e),
    }
}

#[cfg(target_os = "linux")]
struct LinuxConfine(crate::linux::Confinement);

#[cfg(target_os = "linux")]
impl ferrite_process::Confine for LinuxConfine {
    fn enter(&self) -> io::Result<()> {
        self.0.enter()
    }
}

#[cfg(target_os = "linux")]
mod imp {
    use super::*;
    use crate::linux::bubblewrap::Bubblewrap;
    use crate::linux::{self, Connections, runner};

    const WITH_BUBBLEWRAP: &str = " + bubblewrap";

    pub fn support(protects: Protection) -> Support {
        let s = linux::support();
        match s.landlock_abi {
            None => Support {
                available: false,
                mechanism:
                    "none: this kernel has no Landlock (needs Linux 5.13+ with Landlock enabled)"
                        .to_owned(),
                missing: Vec::new(),
            },
            Some(_) if protects.blocks_network() && !s.seccomp => Support {
                available: false,
                mechanism: "none: this kernel has no seccomp filters".to_owned(),
                missing: Vec::new(),
            },
            Some(_)
                if protects.network == NetworkAccess::Rules
                    && connections() == Connections::Kernel =>
            {
                Support {
                    available: false,
                    mechanism: format!("none: {}", linux::LinuxSandboxError::NoNetworkRules),
                    missing: Vec::new(),
                }
            }
            Some(abi) => {
                let supervised = connections() == Connections::Runner;
                let mut support = Support {
                    available: true,
                    mechanism: linux::mechanism(
                        abi,
                        crate::seccomp::Arch::native().is_some(),
                        supervised,
                    ),
                    missing: linux::missing_features(
                        abi,
                        protects,
                        std::env::var_os("DISPLAY").is_some_and(|d| !d.is_empty()),
                        supervised,
                    ),
                };
                match (supervised && protects.files).then(Bubblewrap::support) {
                    Some(Ok(())) => support.mechanism.push_str(WITH_BUBBLEWRAP),
                    Some(Err(why)) => support.missing.push(linux::visible(&why)),
                    None => {}
                }
                support
            }
        }
    }

    fn connections() -> Connections {
        if runner::usable() {
            Connections::Runner
        } else {
            Connections::Kernel
        }
    }

    pub fn prepare(policy: &Policy) -> Result<Sandbox, SandboxError> {
        let connections = connections();
        let mut policy = policy.clone();
        if policy.watch.is_some() {
            match connections {
                Connections::Runner => policy.look_up_names_in_sight(),
                Connections::Kernel if policy.has_network_rules() => {
                    return Err(linux::LinuxSandboxError::NoNetworkRules.into());
                }
                Connections::Kernel => policy.watch = None,
            }
        }
        let policy = &policy;
        // A runner does this again for itself. Here it finds what is wrong
        // before anything is started.
        let prepared = linux::prepare(policy, connections)?;
        let mut mechanism = prepared.mechanism;
        // Many systems have none, or forbid what it needs. That is no reason
        // to say so at every launch.
        let bubblewrap = match connections {
            Connections::Runner if policy.protects.files => Bubblewrap::new(policy).ok(),
            Connections::Runner | Connections::Kernel => None,
        };
        if bubblewrap.is_some() {
            mechanism.push_str(WITH_BUBBLEWRAP);
        }
        Ok(Sandbox {
            protects: policy.protects,
            mechanism,
            warnings: prepared.missing,
            env: policy.env.clone(),
            jvm_args: policy.jvm_args.clone(),
            kind: match connections {
                Connections::Runner => Kind::Runner(Arc::new(runner::Runner {
                    policy: policy.clone(),
                    bubblewrap,
                })),
                Connections::Kernel => Kind::Linux(Arc::new(LinuxConfine(prepared.confinement))),
            },
        })
    }
}

#[cfg(target_os = "macos")]
mod imp {
    use super::*;
    use crate::macos;

    fn missing(protects: Protection) -> Vec<String> {
        if !protects.files {
            return Vec::new();
        }
        let mut out = vec![
            "macOS has no complete sandbox for games: your files are out of reach, but system services stay reachable"
                .to_owned(),
        ];
        for extra in &macos::extras().1 {
            let without = format!("{} (this macOS does not take the rule)", extra.without);
            if !out.contains(&without) {
                out.push(without);
            }
        }
        out
    }

    fn check() -> Result<(), SandboxError> {
        if !macos::available() {
            return Err(SandboxError::MissingTool(macos::SANDBOX_EXEC.into()));
        }
        if !macos::allowed() {
            return Err(SandboxError::Nested);
        }
        Ok(())
    }

    pub fn support(protects: Protection) -> Support {
        let usable = match protects.network {
            NetworkAccess::Rules => Err(SandboxError::NetworkRules("macOS")),
            NetworkAccess::Allowed | NetworkAccess::Blocked => check(),
        };
        match usable {
            Ok(()) => Support {
                available: true,
                mechanism: MECHANISM.to_owned(),
                missing: missing(protects),
            },
            Err(why) => Support {
                available: false,
                mechanism: format!("none: {why}"),
                missing: Vec::new(),
            },
        }
    }

    pub fn prepare(policy: &Policy) -> Result<Sandbox, SandboxError> {
        check()?;
        if policy.has_network_rules() {
            return Err(SandboxError::NetworkRules("macOS"));
        }
        let profile = macos::profile(&macos::resolve(policy), &macos::extras().0);
        Ok(Sandbox {
            protects: policy.protects,
            mechanism: MECHANISM.to_owned(),
            warnings: missing(policy.protects),
            env: policy.env.clone(),
            jvm_args: policy.jvm_args.clone(),
            kind: Kind::Seatbelt(profile),
        })
    }

    const MECHANISM: &str = "Seatbelt (sandbox-exec)";
}

/// Starts the game inside its AppContainer or with its mark, with the filters
/// of its rules for the network if it has any.
#[cfg(windows)]
struct WindowsGame(
    crate::windows::Prepared,
    Option<crate::windows::rules::Setup>,
);

#[cfg(windows)]
impl ferrite_process::Spawner for WindowsGame {
    fn spawn(&self, spec: &LaunchSpec, input: bool) -> io::Result<ferrite_process::Spawned> {
        if !spec.clear_env {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "a sandboxed launch must not inherit the launcher's environment",
            ));
        }
        use crate::windows::rules;
        // The filters are in place before the game can connect anywhere.
        let started = match &self.1 {
            Some(setup) => Some(rules::start(&self.0.name, setup)?),
            None => None,
        };
        let child = crate::windows::spawn(
            &self.0,
            &spec.program,
            &spec.args,
            &spec.working_dir,
            &spec.env,
            input,
        )?;
        let (live, reports, control) = match started {
            Some(s) => {
                rules::Live::watch(&s.live, child.process.id())?;
                (
                    Some(s.live),
                    Some(Box::new(s.reports) as _),
                    Some(Box::new(s.control) as _),
                )
            }
            None => (None, None, None),
        };
        Ok(ferrite_process::Spawned {
            stdin: child.stdin.map(|s| Box::new(s) as _),
            process: Box::new(WindowsProcess(child.process, live)),
            stdout: Box::new(child.stdout),
            stderr: Box::new(child.stderr),
            reports,
            control,
        })
    }
}

#[cfg(windows)]
struct WindowsProcess(
    crate::windows::Process,
    Option<Arc<std::sync::Mutex<crate::windows::rules::Live>>>,
);

#[cfg(windows)]
impl WindowsProcess {
    /// The game has ended: the reports of its rules end too.
    fn ended(&mut self) {
        if let Some(live) = self.1.take() {
            live.lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .end();
        }
    }
}

#[cfg(windows)]
impl ferrite_process::Process for WindowsProcess {
    fn id(&self) -> u32 {
        self.0.id()
    }

    fn try_wait(&mut self) -> io::Result<Option<std::process::ExitStatus>> {
        let status = self.0.try_wait()?;
        if status.is_some() {
            self.ended();
        }
        Ok(status)
    }

    fn wait(&mut self) -> io::Result<std::process::ExitStatus> {
        let status = self.0.wait()?;
        self.ended();
        Ok(status)
    }

    fn kill(&mut self) -> io::Result<()> {
        self.0.kill()
    }
}

#[cfg(windows)]
mod imp {
    use ferrite_sandbox::Watch;

    use super::*;
    use crate::windows;

    const NO_AGENTS: &str = "this Java lacks the module java.instrument, without which it cannot use all of its files in the sandbox; most games will not start with it";

    fn missing(protects: Protection) -> Vec<String> {
        if !protects.files {
            return match protects.blocks_network() {
                true => vec!["connections within this computer stay open".to_owned()],
                false => Vec::new(),
            };
        }
        let mut m = vec![
            "3D graphics and sound in the Windows sandbox have not been tested with a real graphics card yet"
                .to_owned(),
            "folders Windows lets every app read (the Windows folder, Program Files) stay readable"
                .to_owned(),
        ];
        if !protects.blocks_network() {
            m.push("the game cannot connect to servers on this computer (localhost)".to_owned());
        }
        m
    }

    fn mechanism(protects: Protection) -> String {
        if !protects.files {
            "marked token + Windows Filtering Platform".to_owned()
        } else if protects.blocks_network() {
            "AppContainer without network capabilities + job object".to_owned()
        } else {
            "AppContainer + job object".to_owned()
        }
    }

    pub fn support(protects: Protection) -> Support {
        // Without the network, a container needs no filters.
        let needs_helper = match protects.network {
            NetworkAccess::Allowed => false,
            NetworkAccess::Rules => true,
            NetworkAccess::Blocked => !protects.files,
        };
        let is_there = !needs_helper || windows::helper::is_running();
        Support {
            available: is_there,
            mechanism: match is_there {
                true => mechanism(protects),
                false => format!("none: {}", SandboxError::NoNetworkHelper),
            },
            missing: missing(protects),
        }
    }

    pub fn prepare(policy: &Policy) -> Result<Sandbox, SandboxError> {
        let mut jvm_args = policy.jvm_args.clone();
        let mut warnings = missing(policy.protects);
        // Outside of a container, nothing else blocks the network.
        let needs_filters = policy.has_network_rules()
            || (!policy.protects.files && policy.protects.blocks_network());
        let rules = match policy
            .watch
            .clone()
            .or_else(|| needs_filters.then(Watch::default))
        {
            Some(mut watch) if needs_filters => {
                watch.network.access = policy.protects.network;
                if !windows::helper::is_running() {
                    return Err(SandboxError::NoNetworkHelper);
                }
                let root = ferrite_sandbox::PrivateDirs::new(&policy.game_dir).root;
                let gated = windows::helper::can_gate();
                let authority = watch.authority.take();
                let (setup, args) = windows::rules::setup(&watch.network, root, gated, authority)?;
                jvm_args.extend(args);
                if !gated && policy.has_network_rules() {
                    warnings.push(
                        "without WinDivert, rules on Windows are only about addresses, and the game's connections are not told"
                            .to_owned(),
                    );
                }
                Some(setup)
            }
            _ => None,
        };
        let prepared = windows::prepare(policy)?;
        if !policy.protects.files {
            return Ok(Sandbox {
                protects: policy.protects,
                mechanism: mechanism(policy.protects),
                warnings,
                env: policy.env.clone(),
                jvm_args,
                kind: Kind::Windows(Arc::new(WindowsGame(prepared, rules))),
            });
        }
        let private = ferrite_sandbox::PrivateDirs::new(&policy.game_dir);
        let temp = windows::temporary_folder(&private.local_appdata, &prepared.name);
        create_private_dir(&policy.game_dir, &temp)
            .map_err(|source| SandboxError::PrivateDir { path: temp, source })?;
        match windows::java::prepare(policy).map_err(SandboxError::Agent)? {
            Some(argument) => jvm_args.push(argument),
            None => warnings.push(NO_AGENTS.to_owned()),
        }
        // The game starts without it, and can be played in part.
        if let Err(e) = windows::allow_the_cursor(&prepared.name) {
            warnings.push(format!(
                "the game cannot move the mouse cursor, such as to the middle of its window: {e}"
            ));
        }
        Ok(Sandbox {
            protects: policy.protects,
            mechanism: mechanism(policy.protects),
            warnings,
            env: policy.env.clone(),
            jvm_args,
            kind: Kind::Windows(Arc::new(WindowsGame(prepared, rules))),
        })
    }
}

#[cfg(not(any(target_os = "linux", target_os = "macos", windows)))]
mod imp {
    use super::*;

    pub fn support(_protects: Protection) -> Support {
        Support {
            available: false,
            mechanism: "none: not implemented on this OS".to_owned(),
            missing: Vec::new(),
        }
    }

    pub fn prepare(_policy: &Policy) -> Result<Sandbox, SandboxError> {
        Err(SandboxError::UnsupportedOs("this OS"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(unix)]
    #[test]
    fn private_dirs_replace_symlinks() {
        let dir = tempfile::tempdir().unwrap();
        let game = dir.path().join("game");
        let outside = dir.path().join("outside");
        std::fs::create_dir_all(&outside).unwrap();
        create_private_dir(&game, &game.join(".ferrite/sandbox/tmp")).unwrap();
        std::fs::write(game.join(".ferrite/mods.json"), "{}").unwrap();
        for link in [".ferrite/sandbox/tmp", ".ferrite/sandbox", ".ferrite"] {
            let link = game.join(link);
            let records = game.join(".ferrite/mods.json").exists();
            std::fs::remove_dir_all(&link).unwrap();
            std::os::unix::fs::symlink(&outside, &link).unwrap();
            create_private_dir(&game, &game.join(".ferrite/sandbox/tmp")).unwrap();
            let m = link.symlink_metadata().unwrap();
            assert!(m.is_dir() && !m.file_type().is_symlink());
            assert!(game.join(".ferrite/sandbox/tmp").is_dir());
            assert_eq!(std::fs::read_dir(&outside).unwrap().count(), 0);
            assert!(records, "what is beside the sandbox stays");
        }
        assert!(create_private_dir(&game, &outside.join("x")).is_err());
    }

    #[test]
    fn nothing_is_always_available() {
        let nothing = Protection {
            files: false,
            network: NetworkAccess::Allowed,
        };
        assert!(support(nothing).available);
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn linux_support_matches_the_kernel() {
        let s = support(Protection::FILES);
        assert_eq!(s.available, crate::linux::landlock_abi().is_some());
    }
}
