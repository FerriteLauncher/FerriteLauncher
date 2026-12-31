//! The helper that a sandboxed game runs under.
//!
//! The launcher starts its own program again with [`ARGUMENT`] and hands it
//! an [`Order`]. That process confines a child, which becomes the game
//! ([`super::inside`]), and then answers the game's `connect` calls
//! ([`super::connect`]) until the game ends. It is not confined itself, and
//! the game cannot reach it.
//!
//! It is a process of its own, and the parent of the game, for these
//! reasons:
//!
//! * the kernel lets a process look into another one only when it is above
//!   it (Yama, `kernel.yama.ptrace_scope` 1, as on Ubuntu). Processes that
//!   the game starts and leaves behind stay below the runner too;
//! * the display server sees the runner as the program behind the window,
//!   because the runner made the connection. "Force quit" then ends the
//!   runner and with it the game, not the launcher;
//! * the game plays on when the launcher is closed.

use std::io::{self, BufRead as _, Write as _};
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd, RawFd};
use std::os::unix::net::UnixStream;
use std::os::unix::process::CommandExt as _;
use std::path::PathBuf;
use std::process::Stdio;
use std::sync::atomic::{AtomicBool, Ordering};

use ferrite_process::{LaunchSpec, Spawned, Spawner};
use ferrite_sandbox::Policy;
use ferrite_sandbox::network::NetworkSettings;
use serde::{Deserialize, Serialize};

use super::bubblewrap::Bubblewrap;
use super::connect::{Allowed, Supervisor, Watcher, copy_fd, open_process};
use super::files::{Files, Rest};
use super::inside::{self, Inside};
use super::network::Network;
use super::report::Reporter;

/// The first argument of a runner.
pub const ARGUMENT: &str = "--ferrite-sandbox-runner";

/// Say where the certificates are that the system trusts. The runner needs
/// them to check servers ([`super::gate`]); the game does not get them.
pub const CERTIFICATES: [&str; 2] = ["SSL_CERT_FILE", "SSL_CERT_DIR"];

/// The program that is running, also after an update replaced its file.
const THIS_PROGRAM: &str = "/proc/self/exe";

/// Whether [`run_if_asked`] was called, so this program can be a runner.
static CAN_RUN: AtomicBool = AtomicBool::new(false);

/// What a runner starts. It arrives over a socket, whose number is the
/// runner's second argument, so that the account token among the arguments
/// is in one command line, not two.
#[derive(Debug, Serialize, Deserialize)]
pub struct Order {
    pub program: PathBuf,
    pub args: Vec<String>,
    pub working_dir: PathBuf,
    pub policy: Policy,
    /// Used once more on top, if the system has it.
    pub bubblewrap: Option<Bubblewrap>,
}

/// What became of an [`Order`].
#[derive(Debug, Serialize, Deserialize)]
enum Answer {
    Started { pid: u32 },
    Failed { code: Option<i32>, text: String },
}

/// Be a runner and never return, if the launcher started this process as
/// one. Otherwise note that this program can be one.
pub fn run_if_asked() {
    match std::env::args_os().nth(1) {
        Some(a) if a == ARGUMENT => run(),
        Some(a) if a == inside::ARGUMENT => inside::run(),
        _ => {}
    }
    CAN_RUN.store(true, Ordering::Relaxed);
}

/// Whether games can be started under a runner here.
pub fn usable() -> bool {
    CAN_RUN.load(Ordering::Relaxed)
        && crate::seccomp::Arch::native().is_some()
        && has_listeners()
        && may_look_into_children()
}

/// Whether the kernel can hold a system call for another process (5.0+).
fn has_listeners() -> bool {
    // SAFETY: an all-zero struct is a valid buffer for the answer.
    unsafe {
        let mut sizes: libc::seccomp_notif_sizes = std::mem::zeroed();
        libc::syscall(
            libc::SYS_seccomp,
            libc::SECCOMP_GET_NOTIF_SIZES,
            0,
            &mut sizes as *mut libc::seccomp_notif_sizes,
        ) == 0
    }
}

/// Whether a process may read the memory of one it started. Hardened systems
/// can forbid it.
fn may_look_into_children() -> bool {
    let starts = |path: &str| {
        std::fs::read_to_string(path)
            .ok()
            .and_then(|s| s.trim_start().chars().next())
    };
    !matches!(
        starts("/proc/sys/kernel/yama/ptrace_scope"),
        Some('2' | '3')
    ) && starts("/sys/fs/selinux/booleans/deny_ptrace") != Some('1')
}

/// Starts games under a runner.
#[derive(Debug)]
pub struct Runner {
    pub policy: Policy,
    pub bubblewrap: Option<Bubblewrap>,
}

impl Spawner for Runner {
    fn spawn(&self, spec: &LaunchSpec, input: bool) -> io::Result<Spawned> {
        let (mut ours, theirs) = UnixStream::pair()?;
        let channel = theirs.as_raw_fd();
        let mut command = ferrite_process::command::command(THIS_PROGRAM);
        command
            .arg0("ferrite-sandbox")
            .arg(ARGUMENT)
            .arg(channel.to_string())
            .current_dir(&spec.working_dir)
            .stdin(if input { Stdio::piped() } else { Stdio::null() })
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        if spec.clear_env {
            command.env_clear();
        }
        command.envs(spec.env.iter().map(|(k, v)| (k, v)));
        command.envs(
            CERTIFICATES
                .iter()
                .filter_map(|k| Some((k, std::env::var_os(k)?))),
        );
        inside::keep_open(&mut command, &[channel]);
        let mut child = command.spawn()?;
        // Reading ends when the runner does.
        drop(theirs);

        // Inside, the id of the game is a small number, the same each time. Its
        // file about a crash gets the one that is reported for it here.
        let mut args = spec.args.clone();
        if self.bubblewrap.is_some() {
            name_crash_file(&mut args, child.id());
        }
        let order = Order {
            program: spec.program.clone(),
            args,
            working_dir: spec.working_dir.clone(),
            policy: self.policy.clone(),
            bubblewrap: self.bubblewrap.clone(),
        };
        // The answer is the first line; what the sandbox refuses the game
        // follows, a line each. In the other direction, the order is the
        // first line, and other settings for the network may follow.
        let mut lines = io::BufReader::new(ours.try_clone()?);
        let answer = serde_json::to_vec(&order)
            .map_err(io::Error::from)
            .and_then(|mut order| {
                order.push(b'\n');
                ours.write_all(&order)
            })
            .and_then(|()| {
                let mut answer = String::new();
                lines.read_line(&mut answer)?;
                Ok(serde_json::from_str(&answer)?)
            });
        let error = match answer {
            Ok(Answer::Started { pid }) => {
                let (stdout, stderr) = (child.stdout.take(), child.stderr.take());
                return Ok(Spawned {
                    stdin: child.stdin.take().map(|s| Box::new(s) as _),
                    process: Box::new(Game {
                        id: match self.bubblewrap {
                            Some(_) => child.id(),
                            None => pid,
                        },
                        runner: child,
                        handle: open_process(pid).ok(),
                    }),
                    stdout: stdout.map_or_else(|| Box::new(io::empty()) as _, |s| Box::new(s) as _),
                    stderr: stderr.map_or_else(|| Box::new(io::empty()) as _, |s| Box::new(s) as _),
                    reports: Some(Box::new(lines)),
                    control: self.policy.watch.is_some().then(|| Box::new(ours) as _),
                });
            }
            Ok(Answer::Failed {
                code: Some(code), ..
            }) => io::Error::from_raw_os_error(code),
            Ok(Answer::Failed { code: None, text }) => io::Error::other(text),
            Err(e) => io::Error::new(e.kind(), format!("the sandbox helper gave no answer: {e}")),
        };
        let _ = child.kill();
        let _ = child.wait();
        Err(error)
    }
}

/// A game under its runner. The runner ends as the game did, and the game
/// ends with it.
struct Game {
    runner: std::process::Child,
    /// The one in the name of the file that Java writes when it crashes.
    id: u32,
    /// Names the process of the game, also when its id is used again.
    handle: Option<OwnedFd>,
}

impl ferrite_process::Process for Game {
    fn id(&self) -> u32 {
        self.id
    }

    fn try_wait(&mut self) -> io::Result<Option<std::process::ExitStatus>> {
        self.runner.try_wait()
    }

    fn wait(&mut self) -> io::Result<std::process::ExitStatus> {
        self.runner.wait()
    }

    fn kill(&mut self) -> io::Result<()> {
        // The game would get this signal when its runner ends, but it can
        // ask the kernel not to.
        if let Some(game) = &self.handle {
            let none = std::ptr::null::<libc::siginfo_t>();
            // SAFETY: a plain system call on a valid file descriptor.
            unsafe {
                libc::syscall(
                    libc::SYS_pidfd_send_signal,
                    game.as_raw_fd(),
                    libc::SIGKILL,
                    none,
                    0,
                )
            };
        }
        self.runner.kill()
    }
}

/// Put `id` in the place of Java's own process id, which it would write for
/// `%p`, in the name of the file about its crash.
fn name_crash_file(args: &mut [String], id: u32) {
    for arg in args {
        if arg.starts_with("-XX:ErrorFile=") {
            if let Some(start) = arg.strip_suffix("hs_err_pid%p.log") {
                *arg = format!("{start}hs_err_pid{id}.log");
            }
        }
    }
}

/// The signals that a runner passes on to the game.
const PASSED_ON: [libc::c_int; 6] = [
    libc::SIGHUP,
    libc::SIGINT,
    libc::SIGQUIT,
    libc::SIGTERM,
    libc::SIGUSR1,
    libc::SIGUSR2,
];

fn run() -> ! {
    let mut launcher = match take_channel() {
        Ok(l) => l,
        Err(e) => {
            eprintln!("the sandbox helper of Ferrite was not started by Ferrite: {e}");
            std::process::exit(1);
        }
    };
    let signals = block_signals();
    let answer = |answer: Answer, launcher: &mut UnixStream| {
        let mut bytes = serde_json::to_vec(&answer).unwrap_or_default();
        bytes.push(b'\n');
        let _ = launcher.write_all(&bytes);
    };
    let reporter = Reporter::new();
    let told = reporter.clone();
    let game = match launcher
        .try_clone()
        .and_then(|channel| start(io::BufReader::new(channel), told))
    {
        Ok(game) => {
            answer(
                Answer::Started {
                    pid: game.pid.unsigned_abs(),
                },
                &mut launcher,
            );
            // From now on what the game is refused goes there.
            reporter.attach(launcher);
            game
        }
        Err(e) => {
            let failed = Answer::Failed {
                code: e.raw_os_error(),
                text: e.to_string(),
            };
            answer(failed, &mut launcher);
            std::process::exit(1);
        }
    };
    let pid = game.pid;
    std::thread::spawn(move || pass_on(&signals, pid));
    let status = match game.inside {
        Some(inside) => inside.wait(),
        None => wait_for(pid),
    };
    if let Some(rest) = game.rest {
        rest.wait();
    }
    reporter.tell_counts();
    end_like(status)
}

/// The connection to the launcher.
fn take_channel() -> io::Result<UnixStream> {
    let fd: RawFd = std::env::args()
        .nth(2)
        .and_then(|a| a.parse().ok())
        .filter(|fd| *fd > 2)
        .ok_or(io::ErrorKind::InvalidInput)?;
    // SAFETY: plain system calls. The launcher left this file descriptor
    // open for this process, and nothing else here knows of it.
    unsafe {
        if libc::fcntl(fd, libc::F_SETFD, libc::FD_CLOEXEC) != 0 {
            return Err(io::Error::last_os_error());
        }
        let stream = UnixStream::from(OwnedFd::from_raw_fd(fd));
        stream.peer_addr()?;
        Ok(stream)
    }
}

/// A game that was started.
struct Running {
    pid: libc::pid_t,
    /// How its end is told, when it is no child of this process.
    inside: Option<Inside>,
    /// What there is still to tell of a watched game when it has ended.
    rest: Option<Rest>,
}

/// Start the game that the launcher orders, and answer its `connect` calls
/// from a thread.
fn start(
    mut launcher: io::BufReader<UnixStream>,
    reporter: std::sync::Arc<Reporter>,
) -> io::Result<Running> {
    let mut order = String::new();
    launcher.read_line(&mut order)?;
    let mut order: Order = serde_json::from_str(&order)?;

    // SAFETY: a plain system call. Processes that the game leaves behind
    // become children of this one.
    unsafe { libc::prctl(libc::PR_SET_CHILD_SUBREAPER, 1, 0, 0, 0) };

    let allowed = Allowed::new(&order.policy);
    let watcher = match &mut order.policy.watch {
        Some(watch) => {
            watch.network.access = order.policy.protects.network;
            let network = Network::start(watch, reporter.clone())?;
            // The game's side has no use for the key.
            watch.authority = None;
            reporter.keep_counting()?;
            let changed = network.clone();
            std::thread::Builder::new().spawn(move || take_settings(launcher, &changed))?;
            Some(Watcher {
                network,
                files: Files::start(&order.policy, reporter.clone())?,
            })
        }
        None => None,
    };
    let bubblewrap = order.bubblewrap.take();
    let inside = bubblewrap.map(|b| Inside::start(&b, &order));
    let (pid, listener, inside) = match inside {
        Some(Ok(it)) => (it.pid?, it.listener, Some(it.inside)),
        other => {
            let (pid, listener) = inside::start(&order)?;
            if let Some(Err(e)) = other {
                eprintln!("The sandbox works without bubblewrap this time: {e}");
            }
            (pid, listener, None)
        }
    };
    inside::let_go_of_stdin()?;
    let watched = match copy_fd(pid, 0).map_err(|e| e.raw_os_error()) {
        // It has ended already, or closed its input.
        Ok(_) | Err(Some(libc::ESRCH | libc::EBADF)) => Ok(()),
        // A process that is ending can no longer be looked into.
        Err(Some(libc::EPERM)) if has_ended(pid) => Ok(()),
        // Without this the game could not even open its window.
        Err(code) => Err(io::Error::from_raw_os_error(code.unwrap_or(libc::EPERM))),
    };
    if let Err(e) = watched {
        // SAFETY: a plain system call on a child that was not waited for.
        unsafe { libc::kill(pid, libc::SIGKILL) };
        return Err(io::Error::other(format!(
            "the connections of the game cannot be watched: {e}"
        )));
    }
    let rest = watcher.as_ref().map(|w| w.files.rest());
    let supervisor = Supervisor::new(listener, allowed, inside.is_some(), reporter, watcher);
    std::thread::Builder::new().spawn(move || supervisor.serve())?;
    Ok(Running { pid, inside, rest })
}

/// Go by the settings that the launcher sends while the game runs.
fn take_settings(launcher: io::BufReader<UnixStream>, network: &Network) {
    for line in launcher.lines() {
        let Ok(line) = line else {
            return;
        };
        if let Ok(settings) = serde_json::from_str::<NetworkSettings>(&line) {
            network.change(settings);
        }
    }
}

/// Whether the process `pid` has ended, without waiting for it and without
/// collecting its status.
fn has_ended(pid: libc::pid_t) -> bool {
    let Ok(process) = open_process(pid.unsigned_abs()) else {
        return true;
    };
    let mut poll = libc::pollfd {
        fd: process.as_raw_fd(),
        events: libc::POLLIN,
        revents: 0,
    };
    // A short wait: it may be on its way out.
    // SAFETY: one valid `pollfd`.
    let n = unsafe { libc::poll(&mut poll, 1, 100) };
    n > 0 && poll.revents & libc::POLLIN != 0
}

/// Keep the signals of [`PASSED_ON`] for [`pass_on`], in every thread that is
/// started from now on.
pub fn block_signals() -> libc::sigset_t {
    // SAFETY: plain calls on a set of signals.
    unsafe {
        let mut set: libc::sigset_t = std::mem::zeroed();
        libc::sigemptyset(&mut set);
        for s in PASSED_ON {
            libc::sigaddset(&mut set, s);
        }
        libc::pthread_sigmask(libc::SIG_BLOCK, &set, std::ptr::null_mut());
        set
    }
}

/// Send the game the signals that another program sends the runner. What the
/// terminal sends (Ctrl+C) reaches the game by itself.
fn pass_on(signals: &libc::sigset_t, game: libc::pid_t) {
    loop {
        // SAFETY: valid pointers; `game` is a child of this process that is
        // not waited for while this thread runs.
        unsafe {
            let mut info: libc::siginfo_t = std::mem::zeroed();
            let signal = libc::sigwaitinfo(signals, &mut info);
            if signal > 0 && info.si_code <= 0 {
                libc::kill(game, signal);
            }
        }
    }
}

/// Wait until `game` has ended, and pick up what else ends until then.
pub fn wait_for(game: libc::pid_t) -> libc::c_int {
    loop {
        let mut status = 0;
        // SAFETY: a valid pointer for the status.
        let pid = unsafe { libc::waitpid(-1, &mut status, 0) };
        if pid == game {
            return status;
        }
        if pid < 0 && io::Error::last_os_error().kind() != io::ErrorKind::Interrupted {
            return 1 << 8;
        }
    }
}

/// End this process the way `status` says the game ended.
fn end_like(status: libc::c_int) -> ! {
    if libc::WIFSIGNALED(status) {
        let signal = libc::WTERMSIG(status);
        // SAFETY: plain system calls. The memory of this process is of no
        // interest to anyone, so it leaves no core file.
        unsafe {
            let none = libc::rlimit {
                rlim_cur: 0,
                rlim_max: 0,
            };
            libc::setrlimit(libc::RLIMIT_CORE, &none);
            libc::signal(signal, libc::SIG_DFL);
            let mut set: libc::sigset_t = std::mem::zeroed();
            libc::sigemptyset(&mut set);
            libc::sigaddset(&mut set, signal);
            libc::pthread_sigmask(libc::SIG_UNBLOCK, &set, std::ptr::null_mut());
            libc::raise(signal);
        }
        std::process::exit(128 + signal);
    }
    std::process::exit(libc::WEXITSTATUS(status))
}

#[cfg(test)]
mod tests {
    #[test]
    fn crash_files_get_the_id_that_is_reported() {
        let mut args = [
            "-XX:ErrorFile=/50%%/hs_err_pid%p.log",
            "-XX:ErrorFile=/mine/%p",
            "hs_err_pid%p.log",
        ]
        .map(str::to_owned);
        super::name_crash_file(&mut args, 12);
        assert_eq!(
            args,
            [
                "-XX:ErrorFile=/50%%/hs_err_pid12.log",
                "-XX:ErrorFile=/mine/%p",
                "hs_err_pid%p.log",
            ]
        );
    }
}
