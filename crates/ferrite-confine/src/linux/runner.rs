//! The helper that a sandboxed game runs under.
//!
//! The launcher starts its own program again with [`ARGUMENT`] and hands it
//! an [`Order`]. That process confines a child, which becomes the game, and
//! then answers the game's `connect` calls ([`super::connect`]) until the
//! game ends. It is not confined itself, and the game cannot reach it.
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

use std::io::{self, Read as _, Write as _};
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd, RawFd};
use std::os::unix::net::UnixStream;
use std::os::unix::process::CommandExt as _;
use std::path::PathBuf;
use std::process::Stdio;
use std::sync::atomic::{AtomicBool, Ordering};

use ferrite_process::{LaunchSpec, Spawned, Spawner};
use ferrite_sandbox::Policy;
use serde::{Deserialize, Serialize};

use super::connect::{Allowed, Supervisor, copy_fd, open_process};
use super::{Confinement, Connections};

/// The first argument of a runner.
pub const ARGUMENT: &str = "--ferrite-sandbox-runner";

/// The program that is running, also after an update replaced its file.
const THIS_PROGRAM: &str = "/proc/self/exe";

/// Whether [`run_if_asked`] was called, so this program can be a runner.
static CAN_RUN: AtomicBool = AtomicBool::new(false);

/// What a runner starts. It arrives over a socket, whose number is the
/// runner's second argument, so that the account token among the arguments
/// is in one command line, not two.
#[derive(Debug, Serialize, Deserialize)]
struct Order {
    program: PathBuf,
    args: Vec<String>,
    policy: Policy,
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
    if std::env::args_os().nth(1).is_some_and(|a| a == ARGUMENT) {
        run();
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
        // SAFETY: a plain system call in the child, on a file descriptor that
        // is open until the child has started.
        unsafe {
            command.pre_exec(move || match libc::fcntl(channel, libc::F_SETFD, 0) {
                -1 => Err(io::Error::last_os_error()),
                _ => Ok(()),
            });
        }
        let mut child = command.spawn()?;
        // Reading ends when the runner does.
        drop(theirs);

        let order = Order {
            program: spec.program.clone(),
            args: spec.args.clone(),
            policy: self.policy.clone(),
        };
        let answer = serde_json::to_vec(&order)
            .map_err(io::Error::from)
            .and_then(|order| ours.write_all(&order))
            .and_then(|()| ours.shutdown(std::net::Shutdown::Write))
            .and_then(|()| {
                let mut answer = Vec::new();
                ours.read_to_end(&mut answer)?;
                Ok(serde_json::from_slice(&answer)?)
            });
        let error = match answer {
            Ok(Answer::Started { pid }) => {
                let (stdout, stderr) = (child.stdout.take(), child.stderr.take());
                return Ok(Spawned {
                    stdin: child.stdin.take().map(|s| Box::new(s) as _),
                    process: Box::new(Game {
                        runner: child,
                        pid,
                        handle: open_process(pid).ok(),
                    }),
                    stdout: stdout.map_or_else(|| Box::new(io::empty()) as _, |s| Box::new(s) as _),
                    stderr: stderr.map_or_else(|| Box::new(io::empty()) as _, |s| Box::new(s) as _),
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
    pid: u32,
    /// Names the process of the game, also when its id is used again.
    handle: Option<OwnedFd>,
}

impl ferrite_process::Process for Game {
    /// The id of the game itself, which is in the name of the file that Java
    /// writes when it crashes.
    fn id(&self) -> u32 {
        self.pid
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
        let bytes = serde_json::to_vec(&answer).unwrap_or_default();
        let _ = launcher.write_all(&bytes);
    };
    let game = match start(&mut launcher) {
        Ok(pid) => {
            answer(
                Answer::Started {
                    pid: pid.unsigned_abs(),
                },
                &mut launcher,
            );
            drop(launcher);
            pid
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
    std::thread::spawn(move || pass_on(&signals, game));
    end_like(wait_for(game))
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

/// Leave the input of this process to the game.
fn let_go_of_stdin() -> io::Result<()> {
    let null = std::fs::File::open("/dev/null")?;
    // SAFETY: a plain system call on valid file descriptors.
    if unsafe { libc::dup2(null.as_raw_fd(), 0) } < 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

/// Start the game that the launcher orders, and answer its `connect` calls
/// from a thread. Returns the id of the game's process.
fn start(launcher: &mut UnixStream) -> io::Result<libc::pid_t> {
    let mut order = Vec::new();
    launcher.read_to_end(&mut order)?;
    let order: Order = serde_json::from_slice(&order)?;

    // SAFETY: a plain system call. Processes that the game leaves behind
    // become children of this one.
    unsafe { libc::prctl(libc::PR_SET_CHILD_SUBREAPER, 1, 0, 0, 0) };

    let confinement = super::prepare(&order.policy, Connections::Runner)
        .map_err(io::Error::other)?
        .confinement;
    let allowed = Allowed::new(&order.policy);
    let (ours, theirs) = socket_pair()?;
    let channel = theirs.as_raw_fd();
    let mut command = ferrite_process::command::command(&order.program);
    command.args(&order.args);
    // SAFETY: `enter` only makes system calls. `theirs` is open until the
    // child has started.
    unsafe {
        command.pre_exec(move || enter(&confinement, channel));
    }
    let child = command.spawn()?;
    drop(theirs);
    let_go_of_stdin()?;
    let pid = child.id() as libc::pid_t;
    let listener = receive_fd(&ours).and_then(|listener| {
        match copy_fd(pid, 0).map_err(|e| e.raw_os_error()) {
            // It has ended already, or closed its input.
            Ok(_) | Err(Some(libc::ESRCH | libc::EBADF)) => Ok(listener),
            // Without this the game could not even open its window.
            Err(code) => Err(io::Error::from_raw_os_error(code.unwrap_or(libc::EPERM))),
        }
    });
    let supervisor = match listener {
        Ok(listener) => Supervisor::new(listener, allowed),
        Err(e) => {
            // SAFETY: a plain system call on a child that was not waited for.
            unsafe { libc::kill(pid, libc::SIGKILL) };
            return Err(io::Error::other(format!(
                "the connections of the game cannot be watched: {e}"
            )));
        }
    };
    std::thread::Builder::new().spawn(move || supervisor.serve())?;
    Ok(pid)
}

/// What the child does right before it becomes the game.
fn enter(confinement: &Confinement, channel: RawFd) -> io::Result<()> {
    // SAFETY: plain system calls with valid pointers.
    unsafe {
        let mut none: libc::sigset_t = std::mem::zeroed();
        libc::sigemptyset(&mut none);
        libc::sigprocmask(libc::SIG_SETMASK, &none, std::ptr::null_mut());
        // The game ends with its runner, which would leave its connections
        // without an answer.
        if libc::prctl(libc::PR_SET_PDEATHSIG, libc::SIGKILL, 0, 0, 0) != 0 {
            return Err(io::Error::last_os_error());
        }
    }
    let listener = confinement.enter_supervised()?;
    send_fd(channel, listener.as_raw_fd())
}

fn socket_pair() -> io::Result<(OwnedFd, OwnedFd)> {
    let mut fds = [0; 2];
    // SAFETY: room for two file descriptors, which are then ours.
    unsafe {
        let kind = libc::SOCK_SEQPACKET | libc::SOCK_CLOEXEC;
        if libc::socketpair(libc::AF_UNIX, kind, 0, fds.as_mut_ptr()) != 0 {
            return Err(io::Error::last_os_error());
        }
        Ok((OwnedFd::from_raw_fd(fds[0]), OwnedFd::from_raw_fd(fds[1])))
    }
}

/// Room for a control message with one file descriptor, aligned.
type Control = [u64; 4];

/// A message of one byte that carries a file descriptor in `control`.
fn message(iov: &mut libc::iovec, control: &mut Control) -> libc::msghdr {
    // SAFETY: `CMSG_SPACE` only counts; an all-zero header is a valid start.
    unsafe {
        let space = libc::CMSG_SPACE(size_of::<RawFd>() as u32) as usize;
        debug_assert!(space <= size_of::<Control>());
        let mut m: libc::msghdr = std::mem::zeroed();
        m.msg_iov = iov;
        m.msg_iovlen = 1;
        m.msg_control = control.as_mut_ptr().cast();
        m.msg_controllen = space as _;
        m
    }
}

/// Send `fd` over `channel`. Only makes system calls.
fn send_fd(channel: RawFd, fd: RawFd) -> io::Result<()> {
    let mut byte = [0u8; 1];
    let mut iov = libc::iovec {
        iov_base: byte.as_mut_ptr().cast(),
        iov_len: 1,
    };
    let mut control: Control = [0; 4];
    let m = message(&mut iov, &mut control);
    // SAFETY: `m` points to live buffers with room for one descriptor.
    unsafe {
        let c = libc::CMSG_FIRSTHDR(&m);
        (*c).cmsg_level = libc::SOL_SOCKET;
        (*c).cmsg_type = libc::SCM_RIGHTS;
        (*c).cmsg_len = libc::CMSG_LEN(size_of::<RawFd>() as u32) as _;
        libc::CMSG_DATA(c).cast::<RawFd>().write_unaligned(fd);
        if libc::sendmsg(channel, &m, libc::MSG_NOSIGNAL) < 0 {
            return Err(io::Error::last_os_error());
        }
    }
    Ok(())
}

fn receive_fd(channel: &OwnedFd) -> io::Result<OwnedFd> {
    let mut byte = [0u8; 1];
    let mut iov = libc::iovec {
        iov_base: byte.as_mut_ptr().cast(),
        iov_len: 1,
    };
    let mut control: Control = [0; 4];
    let mut m = message(&mut iov, &mut control);
    // SAFETY: `m` points to live buffers; a descriptor that arrives is ours.
    unsafe {
        if libc::recvmsg(channel.as_raw_fd(), &mut m, libc::MSG_CMSG_CLOEXEC) < 0 {
            return Err(io::Error::last_os_error());
        }
        let c = libc::CMSG_FIRSTHDR(&m);
        if c.is_null() || (*c).cmsg_level != libc::SOL_SOCKET || (*c).cmsg_type != libc::SCM_RIGHTS
        {
            return Err(io::ErrorKind::UnexpectedEof.into());
        }
        Ok(OwnedFd::from_raw_fd(
            libc::CMSG_DATA(c).cast::<RawFd>().read_unaligned(),
        ))
    }
}

/// Keep the signals of [`PASSED_ON`] for [`pass_on`], in every thread that is
/// started from now on.
fn block_signals() -> libc::sigset_t {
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
fn wait_for(game: libc::pid_t) -> libc::c_int {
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
