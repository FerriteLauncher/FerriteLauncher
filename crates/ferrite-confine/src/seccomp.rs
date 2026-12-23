//! A seccomp filter that takes IP networking away from a process.
//!
//! The filter lets a process create only `AF_UNIX` sockets (the display
//! server, the sound server) and `AF_NETLINK` sockets (reading interface
//! information). Every other address family fails with `EAFNOSUPPORT`,
//! so the process cannot open TCP or UDP connections, raw sockets or any
//! other kind of network socket. It also closes the ways around that
//! check:
//!
//! * `io_uring_setup` fails with `ENOSYS`, because io_uring can create
//!   sockets without the `socket` system call;
//! * `pidfd_getfd` fails with `EPERM`, so sockets cannot be copied out of
//!   other processes;
//! * system calls made through another ABI (32-bit x86, x32) fail with
//!   `EPERM`, because their numbers would bypass the checks.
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

    pub fn sys_io_uring_setup(self) -> u32 {
        425
    }

    pub fn sys_pidfd_getfd(self) -> u32 {
        438
    }
}

// Classic BPF opcodes.
const LD_W_ABS: u16 = 0x20;
const JEQ_K: u16 = 0x15;
const JGE_K: u16 = 0x35;
const RET_K: u16 = 0x06;

// Offsets in `struct seccomp_data` (little-endian, low half of args[0]).
pub const DATA_NR: u32 = 0;
pub const DATA_ARCH: u32 = 4;
pub const DATA_ARG0: u32 = 16;

pub const RET_ALLOW: u32 = 0x7fff_0000;
const RET_ERRNO: u32 = 0x0005_0000;

pub const EPERM: u32 = 1;
pub const ENOSYS: u32 = 38;
pub const EAFNOSUPPORT: u32 = 97;
pub const AF_UNIX: u32 = 1;
pub const AF_NETLINK: u32 = 16;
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
    JumpIfEqual(u32, Target, Target),
    JumpIfAtLeast(u32, Target, Target),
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

/// The filter described at the top of this module, for `arch`.
pub fn network_filter(arch: Arch) -> Program {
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
    steps.extend([
        JumpIfEqual(arch.sys_socket(), Label("socket"), Next),
        JumpIfEqual(arch.sys_io_uring_setup(), Label("nosys"), Next),
        JumpIfEqual(arch.sys_pidfd_getfd(), Label("deny"), Next),
        Return(RET_ALLOW),
        Mark("socket"),
        Load(DATA_ARG0),
        JumpIfEqual(AF_UNIX, Label("allow"), Next),
        JumpIfEqual(AF_NETLINK, Label("allow"), Next),
        Return(ret_errno(EAFNOSUPPORT)),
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
    let len = u16::try_from(program.0.len())
        .map_err(|_| std::io::Error::from_raw_os_error(libc::EINVAL))?;
    let fprog = libc::sock_fprog {
        len,
        filter: program.0.as_ptr() as *mut libc::sock_filter,
    };
    // SAFETY: plain prctl calls; `fprog` points to a valid program that
    // outlives the calls, and `Instruction` has the layout of
    // `struct sock_filter`.
    unsafe {
        if libc::prctl(libc::PR_SET_NO_NEW_PRIVS, 1, 0, 0, 0) != 0 {
            return Err(std::io::Error::last_os_error());
        }
        if libc::prctl(
            libc::PR_SET_SECCOMP,
            libc::SECCOMP_MODE_FILTER,
            &fprog as *const libc::sock_fprog,
        ) != 0
        {
            return Err(std::io::Error::last_os_error());
        }
    }
    Ok(())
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
    fn run(program: &Program, arch: u32, nr: u32, arg0: u32) -> u32 {
        let load = |offset: u32| match offset {
            DATA_NR => nr,
            DATA_ARCH => arch,
            DATA_ARG0 => arg0,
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
                JEQ_K => pc += usize::from(if acc == i.k { i.jt } else { i.jf }),
                JGE_K => pc += usize::from(if acc >= i.k { i.jt } else { i.jf }),
                RET_K => return i.k,
                other => panic!("unexpected opcode {other:#x}"),
            }
        }
    }

    #[test]
    fn decisions() {
        for arch in [Arch::X86_64, Arch::Aarch64, Arch::Riscv64] {
            let p = network_filter(arch);
            let a = arch.audit_arch();
            let socket = arch.sys_socket();
            assert_eq!(run(&p, a, socket, AF_UNIX), RET_ALLOW);
            assert_eq!(run(&p, a, socket, AF_NETLINK), RET_ALLOW);
            for family in [2, 10, 17, 40, 44] {
                assert_eq!(run(&p, a, socket, family), ret_errno(EAFNOSUPPORT));
            }
            assert_eq!(run(&p, a, 0, 2), RET_ALLOW);
            assert_eq!(run(&p, a, 63, 2), RET_ALLOW);
            assert_eq!(run(&p, a, 425, 0), ret_errno(ENOSYS));
            assert_eq!(run(&p, a, 438, 0), ret_errno(EPERM));
            assert_eq!(run(&p, 0x4000_0003, 102, 2), ret_errno(EPERM));
        }
        let p = network_filter(Arch::X86_64);
        assert_eq!(
            run(&p, Arch::X86_64.audit_arch(), X32_SYSCALL_BIT | 41, 2),
            ret_errno(EPERM)
        );
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn numbers_match_libc() {
        let arch = Arch::native().unwrap();
        assert_eq!(arch.sys_socket() as libc::c_long, libc::SYS_socket);
        assert_eq!(
            arch.sys_io_uring_setup() as libc::c_long,
            libc::SYS_io_uring_setup
        );
        assert_eq!(
            arch.sys_pidfd_getfd() as libc::c_long,
            libc::SYS_pidfd_getfd
        );
        assert_eq!(EAFNOSUPPORT as i32, libc::EAFNOSUPPORT);
        assert_eq!(ENOSYS as i32, libc::ENOSYS);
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
        let program = network_filter(Arch::native().unwrap());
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
}
