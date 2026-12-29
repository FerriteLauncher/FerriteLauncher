//! Confines a child and makes it the game.
//!
//! The runner does this itself, or, with bubblewrap, has it done inside by
//! this program, started once more ([`Inside`]). That process is the first
//! one of the game's process id namespace: it cannot be hurt from inside, the
//! processes that the game leaves behind become its children, and all of them
//! end with it. It hands the runner what is needed to answer the game's
//! connections, and tells it how the game ended.

use std::fs::File;
use std::io::{self, Read as _, Write as _};
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd, RawFd};
use std::os::unix::net::UnixStream;
use std::os::unix::process::CommandExt as _;
use std::process::{Child, Command};

use super::bubblewrap::Bubblewrap;
use super::connect::open_process;
use super::fds;
use super::runner::{Order, block_signals, wait_for};
use super::{Confinement, Connections};

/// The first argument of this program when it is started inside.
pub const ARGUMENT: &str = "--ferrite-sandbox-inside";

/// In place of the channel: end at once.
pub const NOTHING: RawFd = -1;

/// This program, also after an update has replaced its file.
pub fn this_program() -> io::Result<File> {
    File::open("/proc/self/exe")
}

/// The program and the arguments that start this one inside, from its open
/// file `program`. It talks to the runner over `channel`.
pub fn arguments(program: RawFd, channel: RawFd) -> [String; 4] {
    [
        format!("/proc/self/fd/{program}"),
        ARGUMENT.to_owned(),
        channel.to_string(),
        program.to_string(),
    ]
}

/// Have `command` hand on the file descriptors `keep`, which must be open
/// until it has started.
pub fn keep_open(command: &mut Command, keep: &[RawFd]) {
    let keep = keep.to_owned();
    // SAFETY: only plain system calls in the child.
    unsafe {
        command.pre_exec(move || {
            for fd in &keep {
                if libc::fcntl(*fd, libc::F_SETFD, 0) != 0 {
                    return Err(io::Error::last_os_error());
                }
            }
            Ok(())
        });
    }
}

/// Start the game of `order` as a child of this process, confined. Returns
/// its id and the listener on which its `connect` calls arrive.
pub fn start(order: &Order) -> io::Result<(libc::pid_t, OwnedFd)> {
    let confinement = super::prepare(&order.policy, Connections::Runner)
        .map_err(io::Error::other)?
        .confinement;
    let (ours, theirs) = fds::socket_pair()?;
    let mut command = ferrite_process::command::command(&order.program);
    command.args(&order.args).current_dir(&order.working_dir);
    for variable in super::runner::CERTIFICATES {
        command.env_remove(variable);
    }
    if order.policy.watch.is_some() {
        // Over UDP, questions about names could not be led to the runner
        // where the game gets no UDP.
        command.env("RES_OPTIONS", "use-vc");
    }
    // SAFETY: `enter` only makes system calls.
    unsafe {
        command.pre_exec(move || enter(&confinement, &theirs));
    }
    let child = command.spawn()?;
    // Closes this process's copy of `theirs`.
    drop(command);
    let pid = child.id() as libc::pid_t;
    match fds::receive(&ours) {
        Ok(Some([listener])) => Ok((pid, listener)),
        other => {
            // SAFETY: a plain system call on a child that was not waited for.
            unsafe { libc::kill(pid, libc::SIGKILL) };
            Err(other
                .err()
                .unwrap_or_else(|| io::ErrorKind::InvalidData.into()))
        }
    }
}

/// Leave the input of this process to the game.
pub fn let_go_of_stdin() -> io::Result<()> {
    let null = File::open("/dev/null")?;
    // SAFETY: a plain system call on valid file descriptors.
    if unsafe { libc::dup2(null.as_raw_fd(), 0) } < 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

/// What the child does right before it becomes the game.
fn enter(confinement: &Confinement, channel: &OwnedFd) -> io::Result<()> {
    // SAFETY: plain system calls with valid pointers.
    unsafe {
        let mut none: libc::sigset_t = std::mem::zeroed();
        libc::sigemptyset(&mut none);
        libc::sigprocmask(libc::SIG_SETMASK, &none, std::ptr::null_mut());
        // The game ends with its helper, which would leave its connections
        // without an answer.
        if libc::prctl(libc::PR_SET_PDEATHSIG, libc::SIGKILL, 0, 0, 0) != 0 {
            return Err(io::Error::last_os_error());
        }
    }
    let listener = confinement.enter_supervised()?;
    fds::send(channel, [listener.as_raw_fd()])
}

/// The first process inside, seen from the runner.
pub struct Inside {
    bubblewrap: Child,
    channel: UnixStream,
}

/// A game that was started inside.
pub struct Started {
    /// Its id outside.
    pub pid: io::Result<libc::pid_t>,
    pub listener: OwnedFd,
    pub inside: Inside,
}

impl Inside {
    /// Start the game of `order` with `bubblewrap`. After an error nothing
    /// of it runs, and the game has not begun.
    pub fn start(bubblewrap: &Bubblewrap, order: &Order) -> io::Result<Started> {
        let (ours, theirs) = UnixStream::pair()?;
        let program = this_program()?;
        let (program_fd, channel) = (program.as_raw_fd(), theirs.as_raw_fd());
        let mut command = bubblewrap.command(&[program_fd, channel]);
        command.args(arguments(program_fd, channel));
        // Ctrl+C in a terminal reaches bubblewrap too, and it must not end
        // before the game has.
        // SAFETY: only system calls in the child.
        unsafe {
            command.pre_exec(|| {
                block_signals();
                Ok(())
            });
        }
        let mut inside = Inside {
            bubblewrap: command.spawn()?,
            channel: ours,
        };
        drop((theirs, command));
        let started = inside.hand_over(order);
        if started.is_err() {
            let _ = inside.bubblewrap.kill();
            let _ = inside.bubblewrap.wait();
        }
        let (listener, process) = started?;
        let pid = id_of(&process);
        // The process inside waits for this before it lets go of a game that
        // has ended, and with it of the id.
        let _ = inside.channel.shutdown(std::net::Shutdown::Write);
        Ok(Started {
            pid,
            listener,
            inside,
        })
    }

    /// Returns the listener of the game and a pidfd of its process.
    fn hand_over(&mut self, order: &Order) -> io::Result<(OwnedFd, OwnedFd)> {
        let order = serde_json::to_vec(order)?;
        self.channel.write_all(&order.len().to_ne_bytes())?;
        self.channel.write_all(&order)?;
        match fds::receive(&self.channel)? {
            Some([listener, process]) => Ok((listener, process)),
            None => {
                let mut why = String::new();
                self.channel.read_to_string(&mut why)?;
                Err(io::Error::other(why))
            }
        }
    }

    /// Wait until the game has ended. Returns its status.
    pub fn wait(mut self) -> libc::c_int {
        let mut status = [0; size_of::<libc::c_int>()];
        let status = match self.channel.read_exact(&mut status) {
            Ok(()) => libc::c_int::from_ne_bytes(status),
            // Someone ended bubblewrap, and the game with it.
            Err(_) => libc::SIGKILL,
        };
        let _ = self.bubblewrap.wait();
        status
    }
}

/// The id that the process behind a pidfd has in this process's namespace.
fn id_of(process: &OwnedFd) -> io::Result<libc::pid_t> {
    let info = std::fs::read_to_string(format!("/proc/self/fdinfo/{}", process.as_raw_fd()))?;
    info.lines()
        .find_map(|l| l.strip_prefix("Pid:")?.trim().parse().ok())
        .filter(|id| *id > 0)
        .ok_or_else(|| io::ErrorKind::NotFound.into())
}

/// Be the first process inside.
pub fn run() -> ! {
    let mut fds = std::env::args()
        .skip(2)
        .map_while(|a| a.parse::<RawFd>().ok());
    let (Some(channel), Some(program)) = (fds.next(), fds.next()) else {
        std::process::exit(1);
    };
    if channel == NOTHING {
        std::process::exit(0);
    }
    // SAFETY: the runner left these two open for this process, and nothing
    // else here knows of them.
    let mut channel = unsafe {
        drop(OwnedFd::from_raw_fd(program));
        libc::fcntl(channel, libc::F_SETFD, libc::FD_CLOEXEC);
        UnixStream::from(OwnedFd::from_raw_fd(channel))
    };
    let game = match start_for(&mut channel) {
        Ok(pid) => pid,
        Err(e) => {
            let _ = write!(channel, "-{e}");
            std::process::exit(1);
        }
    };
    // Nothing more comes; this ends when the runner has the id of the game.
    let _ = channel.read(&mut [0]);
    let status = wait_for(game);
    let _ = channel.write_all(&status.to_ne_bytes());
    std::process::exit(0);
}

/// Start the game that the runner orders and hand the runner what it needs.
fn start_for(runner: &mut UnixStream) -> io::Result<libc::pid_t> {
    let mut length = [0; size_of::<usize>()];
    runner.read_exact(&mut length)?;
    let mut order = vec![0; usize::from_ne_bytes(length)];
    runner.read_exact(&mut order)?;
    let order: Order = serde_json::from_slice(&order)?;
    let (pid, listener) = start(&order)?;
    let_go_of_stdin()?;
    let process = open_process(pid.unsigned_abs())?;
    fds::send(runner, [listener.as_raw_fd(), process.as_raw_fd()])?;
    Ok(pid)
}
