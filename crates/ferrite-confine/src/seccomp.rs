//! The seccomp filter of a sandboxed game: what Landlock does not cover.
//!
//! Every filter
//!
//! * lets the game create only `AF_UNIX` sockets (the display server, the
//!   sound server), `AF_NETLINK` sockets (reading interface information) and,
//!   when the policy allows the network, IP sockets. Any other address family
//!   fails with `EAFNOSUPPORT`; without the network, so do TCP and UDP;
//! * makes `io_uring_setup` fail with `ENOSYS`, because io_uring can create
//!   and connect sockets without the system calls the filter looks at;
//! * makes `pidfd_getfd` fail with `EPERM`, so sockets cannot be copied out
//!   of other processes;
//! * makes the kernel's key store (`keyctl` and the like), `bpf` and
//!   `perf_event_open` fail with `EPERM`: the first can hold secrets of the
//!   user's session, and no game needs any of them;
//! * refuses new user namespaces, in which the game would have rights that
//!   open much more of the kernel to attacks. `clone3`, whose flags are out
//!   of the filter's sight, fails with `ENOSYS`, and C libraries use `clone`;
//! * refuses system calls made through another ABI (32-bit x86, x32) with
//!   `EPERM`, because their numbers would bypass the checks.
//!
//! With [`Filter::supervise`], every `connect` is held until the sandbox
//! runner has answered it ([`crate::linux`]). With
//! [`Filter::unix_streams_only`], UNIX datagram sockets fail with `EACCES`:
//! they name their target in each message, which the runner does not see. With [`Filter::watch_files`], the calls that open, look for
//! or create a file are held as well ([`FileCall`]).
//!
//! The filter is built as plain data on any OS, so it can be inspected
//! and tested anywhere; only [`install`] needs Linux. The filter is
//! inherited by every child process and can never be removed.

/// One classic BPF instruction (`struct sock_filter`).
#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Instruction {
    pub code: u16,
    pub jt: u8,
    pub jf: u8,
    pub k: u32,
}

/// A complete seccomp filter program.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Program(Vec<Instruction>);

impl Program {
    #[cfg(test)]
    fn instructions(&self) -> &[Instruction] {
        &self.0
    }
}

/// CPU architectures the filter knows the system call numbers of.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Arch {
    X86_64,
    Aarch64,
    Riscv64,
}

impl Arch {
    /// The architecture of this build, if supported.
    pub fn native() -> Option<Arch> {
        if cfg!(target_arch = "x86_64") {
            Some(Arch::X86_64)
        } else if cfg!(target_arch = "aarch64") {
            Some(Arch::Aarch64)
        } else if cfg!(target_arch = "riscv64") {
            Some(Arch::Riscv64)
        } else {
            None
        }
    }

    /// `AUDIT_ARCH_*` value the kernel reports for native system calls.
    pub fn audit_arch(self) -> u32 {
        match self {
            Arch::X86_64 => 0xC000_003E,
            Arch::Aarch64 => 0xC000_00B7,
            Arch::Riscv64 => 0xC000_00F3,
        }
    }

    pub fn sys_socket(self) -> u32 {
        match self {
            Arch::X86_64 => 41,
            Arch::Aarch64 | Arch::Riscv64 => 198,
        }
    }

    pub fn sys_socketpair(self) -> u32 {
        match self {
            Arch::X86_64 => 53,
            Arch::Aarch64 | Arch::Riscv64 => 199,
        }
    }

    pub fn sys_connect(self) -> u32 {
        match self {
            Arch::X86_64 => 42,
            Arch::Aarch64 | Arch::Riscv64 => 203,
        }
    }

    pub fn sys_clone(self) -> u32 {
        match self {
            Arch::X86_64 => 56,
            Arch::Aarch64 | Arch::Riscv64 => 220,
        }
    }

    pub fn sys_unshare(self) -> u32 {
        match self {
            Arch::X86_64 => 272,
            Arch::Aarch64 | Arch::Riscv64 => 97,
        }
    }

    pub fn sys_clone3(self) -> u32 {
        435
    }

    /// `add_key`, `request_key`, `keyctl`, `perf_event_open` and `bpf`.
    pub fn sys_never_needed(self) -> [u32; 5] {
        match self {
            Arch::X86_64 => [248, 249, 250, 298, 321],
            Arch::Aarch64 | Arch::Riscv64 => [217, 218, 219, 241, 280],
        }
    }

    pub fn sys_io_uring_setup(self) -> u32 {
        425
    }

    pub fn sys_pidfd_getfd(self) -> u32 {
        438
    }

    /// `sendto` and `sendmmsg`, whose flags are the fourth argument.
    pub fn sys_send_flags_fourth(self) -> [u32; 2] {
        match self {
            Arch::X86_64 => [44, 307],
            Arch::Aarch64 | Arch::Riscv64 => [206, 269],
        }
    }

    /// `sendmsg`, whose flags are the third argument.
    pub fn sys_sendmsg(self) -> u32 {
        match self {
            Arch::X86_64 => 46,
            Arch::Aarch64 | Arch::Riscv64 => 211,
        }
    }
}

/// `O_WRONLY`, `O_RDWR`, `O_CREAT`, `O_TRUNC` and `O_APPEND`.
const O_WRITES: u64 = 0o1 | 0o2 | 0o100 | 0o1000 | 0o2000;

/// Whether the flags of an `open` are for changing the file.
pub fn opens_to_write(flags: u64) -> bool {
    flags & O_WRITES != 0
}

/// A system call that uses a file by its path.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FileCall {
    /// The folder that a relative path starts at, or `AT_FDCWD`; `None` for
    /// a call that always starts at the current one.
    pub dir: Option<i32>,
    /// Where the path is in the game's memory.
    pub path: u64,
    pub write: bool,
    /// Where the flags are in the game's memory, which say whether the game
    /// writes, if they are no argument.
    pub flags_at: Option<u64>,
}

/// How the arguments of a call are to be read.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Shape {
    /// `(path, …)`, which reads or writes.
    Path { write: bool },
    /// `(path, flags, …)`
    Open,
    /// `(folder, path, …)`
    At { write: bool },
    /// `(folder, path, flags, …)`
    OpenAt,
    /// `(folder, path, pointer to flags, …)`
    OpenAt2,
}

impl FileCall {
    /// The calls that use a file by its path, by their numbers. Those that
    /// change one that is there (`rename`, `unlink`) come after one of these
    /// in nearly every program.
    fn all(arch: Arch) -> Vec<(u32, Shape)> {
        const READ: Shape = Shape::At { write: false };
        const WRITE: Shape = Shape::At { write: true };
        let mut all = match arch {
            Arch::X86_64 => vec![
                (2, Shape::Open),
                // `stat`, `lstat`, `access`
                (4, Shape::Path { write: false }),
                (6, Shape::Path { write: false }),
                (21, Shape::Path { write: false }),
                // `mkdir`, `creat`
                (83, Shape::Path { write: true }),
                (85, Shape::Path { write: true }),
                (257, Shape::OpenAt),
                // `mkdirat`, `newfstatat`, `faccessat`, `statx`
                (258, WRITE),
                (262, READ),
                (269, READ),
                (332, READ),
            ],
            Arch::Aarch64 | Arch::Riscv64 => vec![
                (56, Shape::OpenAt),
                (34, WRITE),
                (79, READ),
                (48, READ),
                (291, READ),
            ],
        };
        // `openat2`, `faccessat2`
        all.extend([(437, Shape::OpenAt2), (439, READ)]);
        all
    }

    /// The call with the number `nr` and these arguments, if it is one.
    pub fn of(arch: Arch, nr: u32, args: &[u64; 6]) -> Option<Self> {
        let (_, shape) = Self::all(arch).into_iter().find(|(n, _)| *n == nr)?;
        // The kernel looks at the low half of it as well.
        let dir = Some(args[0] as i32);
        let call = |dir, path, write| FileCall {
            dir,
            path,
            write,
            flags_at: None,
        };
        Some(match shape {
            Shape::Path { write } => call(None, args[0], write),
            Shape::Open => call(None, args[0], opens_to_write(args[1])),
            Shape::At { write } => call(dir, args[1], write),
            Shape::OpenAt => call(dir, args[1], opens_to_write(args[2])),
            Shape::OpenAt2 => FileCall {
                flags_at: Some(args[2]),
                ..call(dir, args[1], false)
            },
        })
    }
}

// Classic BPF opcodes.
const LD_W_ABS: u16 = 0x20;
const JEQ_K: u16 = 0x15;
const JGE_K: u16 = 0x35;
const JSET_K: u16 = 0x45;
const AND_K: u16 = 0x54;
const RET_K: u16 = 0x06;

// Offsets in `struct seccomp_data` (little-endian, low half of the arguments).
pub const DATA_NR: u32 = 0;
pub const DATA_ARCH: u32 = 4;
pub const DATA_ARG0: u32 = 16;
pub const DATA_ARG1: u32 = 24;
pub const DATA_ARG2: u32 = 32;
pub const DATA_ARG3: u32 = 40;

pub const RET_ALLOW: u32 = 0x7fff_0000;
/// Hold the system call until the listener has answered it.
pub const RET_USER_NOTIF: u32 = 0x7fc0_0000;
const RET_ERRNO: u32 = 0x0005_0000;

pub const EPERM: u32 = 1;
pub const EACCES: u32 = 13;
pub const ENOSYS: u32 = 38;
pub const EAFNOSUPPORT: u32 = 97;
pub const AF_UNIX: u32 = 1;
pub const AF_INET: u32 = 2;
pub const AF_INET6: u32 = 10;
pub const AF_NETLINK: u32 = 16;
/// The bits of a socket's type that are not flags.
const SOCK_TYPE_MASK: u32 = 0xf;
const SOCK_STREAM: u32 = 1;
const SOCK_SEQPACKET: u32 = 5;
const CLONE_NEWUSER: u32 = 0x1000_0000;
/// Sends data and connects at once (TCP Fast Open), past `connect`.
const MSG_FASTOPEN: u32 = 0x2000_0000;
const IPPROTO_TCP: u32 = 6;
/// Set in the system call number of x32 system calls on x86-64.
pub const X32_SYSCALL_BIT: u32 = 0x4000_0000;

pub fn ret_errno(errno: u32) -> u32 {
    RET_ERRNO | (errno & 0xffff)
}

/// A jump target in [`assemble`]: a label or the next instruction.
#[derive(Clone, Copy)]
enum Target {
    Next,
    Label(&'static str),
}

enum Step {
    Load(u32),
    And(u32),
    JumpIfEqual(u32, Target, Target),
    JumpIfAtLeast(u32, Target, Target),
    JumpIfAnyBit(u32, Target, Target),
    Return(u32),
    Mark(&'static str),
}

fn assemble(steps: &[Step]) -> Program {
    let mut labels = Vec::new();
    let mut index = 0usize;
    for s in steps {
        match s {
            Step::Mark(name) => labels.push((*name, index)),
            _ => index += 1,
        }
    }
    let resolve = |from: usize, t: Target| -> u8 {
        let to = match t {
            Target::Next => from + 1,
            Target::Label(name) => {
                labels
                    .iter()
                    .find(|(n, _)| *n == name)
                    .unwrap_or_else(|| panic!("unknown label {name}"))
                    .1
            }
        };
        u8::try_from(to - from - 1).expect("jump too far")
    };
    let mut out = Vec::new();
    for s in steps {
        let i = out.len();
        let ins = match *s {
            Step::Mark(_) => continue,
            Step::Load(offset) => Instruction {
                code: LD_W_ABS,
                jt: 0,
                jf: 0,
                k: offset,
            },
            Step::And(k) => Instruction {
                code: AND_K,
                jt: 0,
                jf: 0,
                k,
            },
            Step::JumpIfEqual(k, t, f) => Instruction {
                code: JEQ_K,
                jt: resolve(i, t),
                jf: resolve(i, f),
                k,
            },
            Step::JumpIfAtLeast(k, t, f) => Instruction {
                code: JGE_K,
                jt: resolve(i, t),
                jf: resolve(i, f),
                k,
            },
            Step::JumpIfAnyBit(k, t, f) => Instruction {
                code: JSET_K,
                jt: resolve(i, t),
                jf: resolve(i, f),
                k,
            },
            Step::Return(k) => Instruction {
                code: RET_K,
                jt: 0,
                jf: 0,
                k,
            },
        };
        out.push(ins);
    }
    Program(out)
}

/// What a filter allows.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Filter {
    /// Whether the game may create IP sockets.
    pub network: bool,
    /// Whether the sandbox runner answers every `connect`.
    pub supervise: bool,
    /// Whether UNIX sockets must be of a kind whose target the runner sees.
    /// Only together with `supervise`.
    pub unix_streams_only: bool,
    /// Whether IP sockets must be TCP that connects with `connect` only, so
    /// that the runner sees every address: no UDP, no other protocol, and
    /// no sending with `MSG_FASTOPEN`, which connects by itself. For a
    /// network that is limited to some addresses.
    pub connect_only: bool,
    /// Whether the sandbox runner sees every path that the game uses.
    pub watch_files: bool,
}

/// The filter described at the top of this module, for `arch`.
pub fn program(arch: Arch, filter: Filter) -> Program {
    use Step::*;
    use Target::{Label, Next};
    let mut steps = vec![
        Load(DATA_ARCH),
        JumpIfEqual(arch.audit_arch(), Next, Label("deny")),
        Load(DATA_NR),
    ];
    if arch == Arch::X86_64 {
        steps.push(JumpIfAtLeast(X32_SYSCALL_BIT, Label("deny"), Next));
    }
    steps.push(JumpIfEqual(arch.sys_socket(), Label("socket"), Next));
    if filter.supervise {
        steps.push(JumpIfEqual(arch.sys_connect(), Label("ask"), Next));
    }
    if filter.unix_streams_only {
        steps.push(JumpIfEqual(arch.sys_socketpair(), Label("unix"), Next));
    }
    if filter.watch_files {
        for (call, _) in FileCall::all(arch) {
            steps.push(JumpIfEqual(call, Label("ask"), Next));
        }
    }
    if filter.connect_only {
        for call in arch.sys_send_flags_fourth() {
            steps.push(JumpIfEqual(call, Label("flags4"), Next));
        }
        steps.push(JumpIfEqual(arch.sys_sendmsg(), Label("flags3"), Next));
    }
    steps.extend([
        JumpIfEqual(arch.sys_clone(), Label("namespace"), Next),
        JumpIfEqual(arch.sys_unshare(), Label("namespace"), Next),
        JumpIfEqual(arch.sys_clone3(), Label("nosys"), Next),
        JumpIfEqual(arch.sys_io_uring_setup(), Label("nosys"), Next),
        JumpIfEqual(arch.sys_pidfd_getfd(), Label("deny"), Next),
    ]);
    for call in arch.sys_never_needed() {
        steps.push(JumpIfEqual(call, Label("deny"), Next));
    }
    steps.extend([
        Return(RET_ALLOW),
        // The flags are the first argument of both calls.
        Mark("namespace"),
        Load(DATA_ARG0),
        JumpIfAnyBit(CLONE_NEWUSER, Label("deny"), Label("allow")),
        Mark("socket"),
        Load(DATA_ARG0),
        JumpIfEqual(
            AF_UNIX,
            Label(if filter.unix_streams_only {
                "unix"
            } else {
                "allow"
            }),
            Next,
        ),
        JumpIfEqual(AF_NETLINK, Label("allow"), Next),
    ]);
    if filter.network {
        let ip = Label(if filter.connect_only { "ip" } else { "allow" });
        steps.extend([
            JumpIfEqual(AF_INET, ip, Next),
            JumpIfEqual(AF_INET6, ip, Next),
        ]);
    }
    steps.push(Return(ret_errno(EAFNOSUPPORT)));
    if filter.connect_only {
        steps.extend([
            Mark("ip"),
            Load(DATA_ARG1),
            And(SOCK_TYPE_MASK),
            JumpIfEqual(SOCK_STREAM, Next, Label("refuse")),
            Load(DATA_ARG2),
            JumpIfEqual(0, Label("allow"), Next),
            JumpIfEqual(IPPROTO_TCP, Label("allow"), Label("refuse")),
            Mark("flags4"),
            Load(DATA_ARG3),
            JumpIfAnyBit(MSG_FASTOPEN, Label("refuse"), Label("allow")),
            Mark("flags3"),
            Load(DATA_ARG2),
            JumpIfAnyBit(MSG_FASTOPEN, Label("refuse"), Label("allow")),
            Mark("refuse"),
            Return(ret_errno(EACCES)),
        ]);
    }
    if filter.unix_streams_only {
        steps.extend([
            // Not datagrams. `SOCK_RAW` is another name for them here.
            Mark("unix"),
            Load(DATA_ARG1),
            And(SOCK_TYPE_MASK),
            JumpIfEqual(SOCK_STREAM, Label("allow"), Next),
            JumpIfEqual(SOCK_SEQPACKET, Label("allow"), Next),
            Return(ret_errno(EACCES)),
        ]);
    }
    if filter.supervise {
        steps.extend([Mark("ask"), Return(RET_USER_NOTIF)]);
    }
    steps.extend([
        Mark("allow"),
        Return(RET_ALLOW),
        Mark("deny"),
        Return(ret_errno(EPERM)),
        Mark("nosys"),
        Return(ret_errno(ENOSYS)),
    ]);
    assemble(&steps)
}

/// Install `program` on the calling thread (and so on everything it
/// executes or starts later). Sets `no_new_privs` first, which
/// unprivileged processes need for seccomp.
///
/// This only makes system calls and does not allocate, so it may be
/// called between `fork` and `exec`.
#[cfg(target_os = "linux")]
pub fn install(program: &Program) -> std::io::Result<()> {
    set_filter(program, 0).map(drop)
}

/// Like [`install`], for a program with [`Filter::supervise`]. Returns the
/// listener that the held system calls are read from.
#[cfg(target_os = "linux")]
pub fn install_with_listener(program: &Program) -> std::io::Result<std::os::fd::OwnedFd> {
    use std::os::fd::FromRawFd as _;

    let listener = libc::SECCOMP_FILTER_FLAG_NEW_LISTENER;
    // Once the runner has read a call, only a signal that ends the game
    // interrupts it. Otherwise the JVM's own signals would make the kernel
    // start a `connect` over that the runner has already done. Linux 5.19+.
    let fd = match set_filter(
        program,
        listener | libc::SECCOMP_FILTER_FLAG_WAIT_KILLABLE_RECV,
    ) {
        Err(e) if e.raw_os_error() == Some(libc::EINVAL) => set_filter(program, listener)?,
        fd => fd?,
    };
    let fd = std::os::fd::RawFd::try_from(fd)
        .map_err(|_| std::io::Error::from_raw_os_error(libc::EBADF))?;
    // SAFETY: a new file descriptor that nobody else has.
    Ok(unsafe { std::os::fd::OwnedFd::from_raw_fd(fd) })
}

#[cfg(target_os = "linux")]
fn set_filter(program: &Program, flags: libc::c_ulong) -> std::io::Result<libc::c_long> {
    let len = u16::try_from(program.0.len())
        .map_err(|_| std::io::Error::from_raw_os_error(libc::EINVAL))?;
    let fprog = libc::sock_fprog {
        len,
        filter: program.0.as_ptr() as *mut libc::sock_filter,
    };
    // Before Linux 5.16 a filter also turned on slow workarounds for
    // speculative execution, which the kernel has since left to programs
    // that ask for them.
    let flags = flags | libc::SECCOMP_FILTER_FLAG_SPEC_ALLOW;
    // SAFETY: plain system calls; `fprog` points to a valid program that
    // outlives them, and `Instruction` has the layout of
    // `struct sock_filter`.
    unsafe {
        if libc::prctl(libc::PR_SET_NO_NEW_PRIVS, 1, 0, 0, 0) != 0 {
            return Err(std::io::Error::last_os_error());
        }
        let r = libc::syscall(
            libc::SYS_seccomp,
            libc::SECCOMP_SET_MODE_FILTER,
            flags,
            &fprog as *const libc::sock_fprog,
        );
        if r < 0 {
            return Err(std::io::Error::last_os_error());
        }
        Ok(r)
    }
}

/// Whether the running kernel accepts seccomp filters.
#[cfg(target_os = "linux")]
pub fn supported() -> bool {
    // PR_GET_SECCOMP fails with EINVAL when seccomp is not built in.
    // SAFETY: plain prctl call without pointers.
    unsafe { libc::prctl(libc::PR_GET_SECCOMP, 0, 0, 0, 0) >= 0 }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Runs `program` on one system call, like the kernel would.
    fn run(program: &Program, arch: u32, nr: u32, args: [u32; 2]) -> u32 {
        run4(program, arch, nr, [args[0], args[1], 0, 0])
    }

    fn run4(program: &Program, arch: u32, nr: u32, args: [u32; 4]) -> u32 {
        let load = |offset: u32| match offset {
            DATA_NR => nr,
            DATA_ARCH => arch,
            DATA_ARG0 => args[0],
            DATA_ARG1 => args[1],
            DATA_ARG2 => args[2],
            DATA_ARG3 => args[3],
            other => panic!("unexpected load at {other}"),
        };
        let ins = program.instructions();
        let mut pc = 0usize;
        let mut acc = 0u32;
        loop {
            let i = ins[pc];
            pc += 1;
            match i.code {
                LD_W_ABS => acc = load(i.k),
                AND_K => acc &= i.k,
                JEQ_K => pc += usize::from(if acc == i.k { i.jt } else { i.jf }),
                JSET_K => pc += usize::from(if acc & i.k != 0 { i.jt } else { i.jf }),
                JGE_K => pc += usize::from(if acc >= i.k { i.jt } else { i.jf }),
                RET_K => return i.k,
                other => panic!("unexpected opcode {other:#x}"),
            }
        }
    }

    const STRICT: Filter = Filter {
        network: false,
        supervise: false,
        unix_streams_only: false,
        connect_only: false,
        watch_files: false,
    };
    const ARCHES: [Arch; 3] = [Arch::X86_64, Arch::Aarch64, Arch::Riscv64];

    #[test]
    fn decisions() {
        for arch in ARCHES {
            let p = program(arch, STRICT);
            let a = arch.audit_arch();
            let socket = arch.sys_socket();
            assert_eq!(run(&p, a, socket, [AF_UNIX, 2]), RET_ALLOW);
            assert_eq!(run(&p, a, socket, [AF_NETLINK, 3]), RET_ALLOW);
            for family in [AF_INET, AF_INET6, 17, 40, 44] {
                assert_eq!(run(&p, a, socket, [family, 1]), ret_errno(EAFNOSUPPORT));
            }
            assert_eq!(run(&p, a, 0, [2, 0]), RET_ALLOW);
            assert_eq!(run(&p, a, 63, [2, 0]), RET_ALLOW);
            assert_eq!(run(&p, a, arch.sys_connect(), [2, 0]), RET_ALLOW);
            assert_eq!(run(&p, a, 425, [0, 0]), ret_errno(ENOSYS));
            assert_eq!(run(&p, a, 438, [0, 0]), ret_errno(EPERM));
            assert_eq!(run(&p, 0x4000_0003, 102, [2, 0]), ret_errno(EPERM));
            assert_eq!(run(&p, a, arch.sys_clone3(), [0, 0]), ret_errno(ENOSYS));
            for call in arch.sys_never_needed() {
                assert_eq!(run(&p, a, call, [0, 0]), ret_errno(EPERM));
            }
            for call in [arch.sys_clone(), arch.sys_unshare()] {
                // The flags of a new thread, and of a new process.
                assert_eq!(run(&p, a, call, [0x003d_0f00, 0]), RET_ALLOW);
                assert_eq!(run(&p, a, call, [17, 0]), RET_ALLOW);
                for flags in [CLONE_NEWUSER, CLONE_NEWUSER | 0x0002_0000] {
                    assert_eq!(run(&p, a, call, [flags, 0]), ret_errno(EPERM));
                }
            }
        }
        let p = program(Arch::X86_64, STRICT);
        assert_eq!(
            run(&p, Arch::X86_64.audit_arch(), X32_SYSCALL_BIT | 41, [2, 1]),
            ret_errno(EPERM)
        );
    }

    #[test]
    fn the_network_is_ip_and_nothing_else() {
        for arch in ARCHES {
            for supervise in [false, true] {
                let network = true;
                let connect_only = false;
                let p = program(
                    arch,
                    Filter {
                        network,
                        supervise,
                        unix_streams_only: false,
                        connect_only,
                        watch_files: false,
                    },
                );
                let a = arch.audit_arch();
                for family in [AF_INET, AF_INET6] {
                    for kind in [1, 2] {
                        assert_eq!(run(&p, a, arch.sys_socket(), [family, kind]), RET_ALLOW);
                    }
                }
                // Raw packets, the crypto interface, virtual machines.
                for family in [17, 38, 40] {
                    let answer = run(&p, a, arch.sys_socket(), [family, 1]);
                    assert_eq!(answer, ret_errno(EAFNOSUPPORT));
                }
                assert_eq!(run(&p, a, 425, [0, 0]), ret_errno(ENOSYS));
            }
        }
    }

    #[test]
    fn a_supervised_game_asks_before_it_connects() {
        const FLAGS: u32 = 0o2_004_000;
        for arch in ARCHES {
            for network in [false, true] {
                let p = program(
                    arch,
                    Filter {
                        network,
                        supervise: true,
                        unix_streams_only: true,
                        connect_only: false,
                        watch_files: false,
                    },
                );
                let a = arch.audit_arch();
                assert_eq!(run(&p, a, arch.sys_connect(), [5, 0]), RET_USER_NOTIF);
                for call in [arch.sys_socket(), arch.sys_socketpair()] {
                    for (kind, answer) in [
                        (1, RET_ALLOW),
                        (5, RET_ALLOW),
                        (2, ret_errno(EACCES)),
                        (3, ret_errno(EACCES)),
                    ] {
                        assert_eq!(run(&p, a, call, [AF_UNIX, kind]), answer);
                        assert_eq!(run(&p, a, call, [AF_UNIX, kind | FLAGS]), answer);
                    }
                }
                let udp = run(&p, a, arch.sys_socket(), [AF_INET, 2]);
                assert_eq!(udp == RET_ALLOW, network);
                // With the other programs open, only where it connects counts.
                let p = program(
                    arch,
                    Filter {
                        network,
                        supervise: true,
                        unix_streams_only: false,
                        connect_only: false,
                        watch_files: false,
                    },
                );
                assert_eq!(run(&p, a, arch.sys_connect(), [5, 0]), RET_USER_NOTIF);
                for call in [arch.sys_socket(), arch.sys_socketpair()] {
                    assert_eq!(run(&p, a, call, [AF_UNIX, 2]), RET_ALLOW);
                }
            }
        }
    }

    #[test]
    fn a_limited_network_connects_only_through_connect() {
        let filter = Filter {
            network: true,
            supervise: true,
            unix_streams_only: true,
            connect_only: true,
            watch_files: false,
        };
        for arch in ARCHES {
            let p = program(arch, filter);
            let a = arch.audit_arch();
            let socket = |args| run4(&p, a, arch.sys_socket(), args);
            for family in [AF_INET, AF_INET6] {
                for protocol in [0, IPPROTO_TCP] {
                    assert_eq!(socket([family, 1, protocol, 0]), RET_ALLOW);
                    assert_eq!(socket([family, 1 | 0o2_004_000, protocol, 0]), RET_ALLOW);
                }
                // UDP, raw, SCTP, MPTCP.
                for (kind, protocol) in [(2, 0), (2, 17), (3, 1), (5, 132), (1, 132), (1, 262)] {
                    assert_eq!(socket([family, kind, protocol, 0]), ret_errno(EACCES));
                }
            }
            assert_eq!(socket([AF_UNIX, 1, 0, 0]), RET_ALLOW);
            assert_eq!(socket([AF_NETLINK, 3, 0, 0]), RET_ALLOW);
            assert_eq!(run(&p, a, arch.sys_connect(), [5, 0]), RET_USER_NOTIF);
            let [sendto, sendmmsg] = arch.sys_send_flags_fourth();
            for call in [sendto, sendmmsg] {
                assert_eq!(run4(&p, a, call, [5, 0, 9, 0x4000]), RET_ALLOW);
                let fast = run4(&p, a, call, [5, 0, 9, MSG_FASTOPEN | 0x4000]);
                assert_eq!(fast, ret_errno(EACCES));
            }
            let sendmsg = arch.sys_sendmsg();
            assert_eq!(run4(&p, a, sendmsg, [5, 0, 0x4000, 0]), RET_ALLOW);
            assert_eq!(
                run4(&p, a, sendmsg, [5, 0, MSG_FASTOPEN, 0]),
                ret_errno(EACCES)
            );
        }
        // Without the limit, sending is not looked at.
        let p = program(
            Arch::X86_64,
            Filter {
                connect_only: false,
                watch_files: false,
                ..filter
            },
        );
        let a = Arch::X86_64.audit_arch();
        assert_eq!(run4(&p, a, 44, [5, 0, 9, MSG_FASTOPEN]), RET_ALLOW);
        assert_eq!(run4(&p, a, 41, [AF_INET, 2, 0, 0]), RET_ALLOW);
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn numbers_match_libc() {
        let arch = Arch::native().unwrap();
        assert_eq!(arch.sys_socket() as libc::c_long, libc::SYS_socket);
        assert_eq!(arch.sys_socketpair() as libc::c_long, libc::SYS_socketpair);
        assert_eq!(arch.sys_connect() as libc::c_long, libc::SYS_connect);
        assert_eq!(
            arch.sys_io_uring_setup() as libc::c_long,
            libc::SYS_io_uring_setup
        );
        assert_eq!(
            arch.sys_pidfd_getfd() as libc::c_long,
            libc::SYS_pidfd_getfd
        );
        assert_eq!(arch.sys_clone() as libc::c_long, libc::SYS_clone);
        assert_eq!(arch.sys_clone3() as libc::c_long, libc::SYS_clone3);
        assert_eq!(arch.sys_unshare() as libc::c_long, libc::SYS_unshare);
        assert_eq!(
            arch.sys_send_flags_fourth().map(libc::c_long::from),
            [libc::SYS_sendto, libc::SYS_sendmmsg]
        );
        assert_eq!(arch.sys_sendmsg() as libc::c_long, libc::SYS_sendmsg);
        assert_eq!(MSG_FASTOPEN as i32, libc::MSG_FASTOPEN);
        assert_eq!(IPPROTO_TCP as i32, libc::IPPROTO_TCP);
        assert_eq!(
            arch.sys_never_needed().map(libc::c_long::from),
            [
                libc::SYS_add_key,
                libc::SYS_request_key,
                libc::SYS_keyctl,
                libc::SYS_perf_event_open,
                libc::SYS_bpf,
            ]
        );
        assert_eq!(CLONE_NEWUSER as i32, libc::CLONE_NEWUSER);
        assert_eq!(EAFNOSUPPORT as i32, libc::EAFNOSUPPORT);
        assert_eq!(ENOSYS as i32, libc::ENOSYS);
        assert_eq!(EACCES as i32, libc::EACCES);
        assert_eq!(AF_INET6 as i32, libc::AF_INET6);
        assert_eq!(SOCK_SEQPACKET as i32, libc::SOCK_SEQPACKET);
        assert_eq!(RET_USER_NOTIF, libc::SECCOMP_RET_USER_NOTIF);
        assert_eq!(AF_NETLINK as i32, libc::AF_NETLINK);
    }

    /// Installs the filter in a forked child and reports what its system
    /// calls returned through the exit code.
    #[cfg(target_os = "linux")]
    #[test]
    fn enforced_by_the_kernel() {
        if !supported() {
            eprintln!("seccomp not available, skipping");
            return;
        }
        let program = program(Arch::native().unwrap(), STRICT);
        // SAFETY: the child only makes system calls (no allocation, no
        // locks) and leaves with _exit.
        unsafe {
            let pid = libc::fork();
            assert!(pid >= 0);
            if pid == 0 {
                let errno = || *libc::__errno_location();
                let mut code = 0;
                if install(&program).is_err() {
                    libc::_exit(100);
                }
                let fd = libc::socket(libc::AF_UNIX, libc::SOCK_STREAM, 0);
                if fd < 0 {
                    code |= 1;
                }
                if libc::socket(libc::AF_INET, libc::SOCK_STREAM, 0) >= 0
                    || errno() != libc::EAFNOSUPPORT
                {
                    code |= 2;
                }
                if libc::socket(libc::AF_INET6, libc::SOCK_DGRAM, 0) >= 0 {
                    code |= 4;
                }
                if libc::syscall(libc::SYS_io_uring_setup, 1, 0usize) >= 0
                    || errno() != libc::ENOSYS
                {
                    code |= 8;
                }
                libc::_exit(code);
            }
            let mut status = 0;
            assert_eq!(libc::waitpid(pid, &mut status, 0), pid);
            assert!(libc::WIFEXITED(status));
            assert_eq!(libc::WEXITSTATUS(status), 0, "failed checks (bit mask)");
        }
    }

    #[test]
    fn a_watched_game_waits_for_calls_that_use_files() {
        for arch in ARCHES {
            let filter = |watch_files| Filter {
                network: true,
                supervise: true,
                unix_streams_only: true,
                connect_only: false,
                watch_files,
            };
            let a = arch.audit_arch();
            for (call, _) in FileCall::all(arch) {
                let run = |watch| run(&program(arch, filter(watch)), a, call, [0, 0]);
                assert_eq!(run(true), RET_USER_NOTIF, "{arch:?} {call}");
                assert_eq!(run(false), RET_ALLOW, "{arch:?} {call}");
            }
        }
    }

    #[test]
    fn file_calls_are_read() {
        let of = |nr, args| FileCall::of(Arch::X86_64, nr, &args);
        let openat = of(257, [0xffff_ff9c, 7, 0o1101, 0, 0, 0]).unwrap();
        assert_eq!(
            (openat.dir, openat.path, openat.write),
            (Some(-100), 7, true)
        );
        let stat = of(4, [7, 1, 0, 0, 0, 0]).unwrap();
        assert_eq!((stat.dir, stat.path, stat.write), (None, 7, false));
        let openat2 = of(437, [5, 7, 9, 0, 0, 0]).unwrap();
        assert_eq!((openat2.dir, openat2.flags_at), (Some(5), Some(9)));
        assert_eq!(of(42, [0; 6]), None);
        assert!(!opens_to_write(0o2000000));
    }
}
