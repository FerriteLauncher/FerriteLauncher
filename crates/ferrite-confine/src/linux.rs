//! Linux backend of the game sandbox.
//!
//! * **Files:** a Landlock ruleset built from the policy's path rules.
//!   Landlock is an unprivileged kernel feature (Linux 5.13+), so nothing
//!   has to be installed and no root rights are needed.
//! * **Connections to local services:** the game runs under a small helper
//!   ([`runner`]) that answers every `connect` of the game ([`connect`]) and
//!   refuses UNIX sockets outside the policy, such as the D-Bus session bus.
//!   Landlock can do that by itself only since Linux 7.1.
//! * **Signals:** a Landlock scope (Linux 6.12+) stops the game from
//!   signalling processes outside the sandbox. Another one keeps it from
//!   their abstract UNIX sockets where the helper cannot be used.
//! * **Network:** the [`crate::seccomp`] filter leaves only IP sockets, or
//!   none when the policy forbids networking; then Landlock's TCP rules
//!   (Linux 6.7+) are a second layer.
//! * **Sight:** where [`bubblewrap`] is installed and works, the game runs in
//!   a file system that has only what the policy names, and among its own
//!   processes only. All of the above holds in there too.
//!
//! [`prepare`] does all the work that may fail or allocate (opening the
//! paths, building the ruleset and the filter). [`Confinement::enter`] then
//! only makes system calls, so it can run in the forked child right before
//! `exec`, and the launcher itself is never restricted.

pub mod bubblewrap;
mod connect;
mod fds;
mod files;
mod inside;
mod names;
pub(crate) mod network;
pub(crate) mod report;
pub mod runner;

use std::io;
use std::os::fd::{AsRawFd, OwnedFd};
use std::path::{Path, PathBuf};

use ferrite_sandbox::{Access, Policy, Protection};
use landlock::{
    ABI, Access as _, AccessFs, AccessNet, BitFlags, CompatLevel, Compatible, PathBeneath, PathFd,
    Ruleset, RulesetAttr, RulesetCreatedAttr, Scope,
};

/// Newest Landlock ABI whose rights Ferrite requests. Rights from
/// newer ABIs are left alone until they have been reviewed.
const ABI_TARGET: ABI = ABI::V9;

#[derive(Debug, thiserror::Error)]
pub enum LinuxSandboxError {
    #[error(
        "this kernel does not support Landlock (needs Linux 5.13 or newer with Landlock enabled at boot)"
    )]
    LandlockUnavailable,
    #[error("this kernel does not support seccomp filters, which limiting the network needs")]
    SeccompUnavailable,
    #[error("this CPU architecture is not supported by the network filter")]
    UnsupportedArch,
    #[error(
        "single addresses cannot be allowed or blocked here, because the sandbox's helper cannot be used (see `ferrite sandbox`); let the network be free in the profile's sandbox settings, or block all of it"
    )]
    NoNetworkRules,
    #[error("{path} cannot be opened for the sandbox")]
    Path {
        path: PathBuf,
        #[source]
        source: landlock::PathFdError,
    },
    #[error("Landlock rejected the sandbox rules")]
    Landlock(#[from] landlock::RulesetError),
}

/// What the running kernel offers.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Support {
    /// Landlock ABI version, `None` when Landlock is missing or disabled.
    pub landlock_abi: Option<u32>,
    pub seccomp: bool,
}

/// Ask the kernel for its Landlock ABI version.
pub fn landlock_abi() -> Option<u32> {
    const LANDLOCK_CREATE_RULESET_VERSION: u32 = 1;
    // SAFETY: with a null attribute and the VERSION flag the call only
    // returns a number.
    let v = unsafe {
        libc::syscall(
            libc::SYS_landlock_create_ruleset,
            std::ptr::null::<u8>(),
            0usize,
            LANDLOCK_CREATE_RULESET_VERSION,
        )
    };
    u32::try_from(v).ok().filter(|&v| v > 0)
}

pub fn support() -> Support {
    Support {
        landlock_abi: landlock_abi(),
        seccomp: crate::seccomp::supported(),
    }
}

/// Protections that the running kernel cannot provide, for a kernel with
/// Landlock ABI `abi`. `x11` tells whether the game needs the abstract
/// socket of an X11 display, `supervised` whether the runner answers its
/// connections.
pub fn missing_features(
    abi: u32,
    protects: Protection,
    x11: bool,
    supervised: bool,
) -> Vec<String> {
    let mut notes = Vec::new();
    if !protects.files {
        if !supervised && protects.blocks_network() {
            notes.push("name lookups through services of this system still work".to_owned());
        }
        return notes;
    }
    if abi < 2 {
        notes.push(
            "renaming or linking files across directories is always refused (needs Landlock ABI 2, Linux 5.19)"
                .to_owned(),
        );
    }
    if abi < 3 {
        notes.push(
            "the game can truncate files it may only read (needs Landlock ABI 3, Linux 6.2)"
                .to_owned(),
        );
    }
    if abi < 5 {
        notes.push(
            "ioctl on device files is not restricted (needs Landlock ABI 5, Linux 6.10)".to_owned(),
        );
    }
    if abi < 6 {
        notes.push(
            "the game can send signals to your other programs (needs Landlock ABI 6, Linux 6.12)"
                .to_owned(),
        );
    }
    if supervised {
        return notes;
    }
    if abi < 6 {
        notes.push(
            "the game can connect to abstract UNIX sockets (needs Landlock ABI 6, Linux 6.12)"
                .to_owned(),
        );
    } else if x11 {
        notes.push(
            "the game can connect to abstract UNIX sockets, because the X11 display is reached through one (Wayland sessions without DISPLAY are not affected)"
                .to_owned(),
        );
    }
    if abi < 9 {
        let tail = if !protects.blocks_network() {
            ""
        } else {
            "; name lookups through such services still work offline"
        };
        notes.push(format!(
            "the game can connect to UNIX sockets by path, such as the D-Bus session bus (and through it the keychain with your account tokens) or an SSH agent: this system does not let Ferrite watch the connections of the game (it needs seccomp, and kernel.yama.ptrace_scope below 2){tail}"
        ));
    }
    notes
}

/// Restrictions ready to be entered by the game process.
#[derive(Debug)]
pub struct Confinement {
    ruleset: OwnedFd,
    seccomp: Option<crate::seccomp::Program>,
}

/// Who answers the `connect` calls of the game.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Connections {
    /// The kernel, with what its version of Landlock can refuse.
    Kernel,
    /// The [`runner`], for every address the policy does not name.
    Runner,
}

impl Confinement {
    /// Restrict the calling process, for [`Connections::Kernel`]. Only makes
    /// system calls and does not allocate, so it may run between `fork` and
    /// `exec`.
    pub fn enter(&self) -> io::Result<()> {
        self.enter_landlock()?;
        if let Some(program) = &self.seccomp {
            crate::seccomp::install(program)?;
        }
        Ok(())
    }

    /// Like [`enter`](Self::enter), for [`Connections::Runner`]. Returns the
    /// listener on which the `connect` calls arrive.
    fn enter_supervised(&self) -> io::Result<OwnedFd> {
        self.enter_landlock()?;
        match &self.seccomp {
            Some(program) => crate::seccomp::install_with_listener(program),
            None => Err(io::ErrorKind::Unsupported.into()),
        }
    }

    fn enter_landlock(&self) -> io::Result<()> {
        // SAFETY: plain system calls; the ruleset fd is valid for the
        // lifetime of `self`.
        unsafe {
            if libc::prctl(libc::PR_SET_NO_NEW_PRIVS, 1, 0, 0, 0) != 0 {
                return Err(io::Error::last_os_error());
            }
            if libc::syscall(
                libc::SYS_landlock_restrict_self,
                self.ruleset.as_raw_fd(),
                0u32,
            ) != 0
            {
                return Err(io::Error::last_os_error());
            }
        }
        Ok(())
    }
}

/// A confinement together with a description of what it enforces.
#[derive(Debug)]
pub struct Prepared {
    pub confinement: Confinement,
    /// Kernel features in use, e.g. `Landlock ABI 7 + seccomp`.
    pub mechanism: String,
    /// Protections the kernel cannot provide.
    pub missing: Vec<String>,
    /// Optional paths that were skipped because they do not exist. Only the
    /// tests read them.
    #[cfg_attr(not(test), allow(dead_code))]
    pub skipped: Vec<PathBuf>,
}

fn rights(access: Access, abi: ABI) -> BitFlags<AccessFs> {
    let read = AccessFs::ReadFile | AccessFs::ReadDir;
    match access {
        Access::Read => read,
        Access::List => AccessFs::ReadDir.into(),
        Access::ReadExec => read | AccessFs::Execute,
        // No new symbolic links: the launcher is not sandboxed, and one that
        // copies, updates or deletes what is in the game directory would
        // follow a planted link to other files of the user. Links that the
        // user has put there work.
        Access::ReadWrite => {
            AccessFs::from_all(abi) & !(AccessFs::Execute | AccessFs::IoctlDev | AccessFs::MakeSym)
        }
        Access::Device => read | AccessFs::WriteFile | AccessFs::IoctlDev,
        Access::UnixSocket => AccessFs::ResolveUnix.into(),
        Access::Everything => AccessFs::from_all(abi),
    }
}

/// Build the confinement for `policy`. Fails when the kernel cannot
/// enforce the policy at all; protections that only newer kernels offer
/// are listed in [`Prepared::missing`] instead.
pub fn prepare(policy: &Policy, connections: Connections) -> Result<Prepared, LinuxSandboxError> {
    let abi = landlock_abi().ok_or(LinuxSandboxError::LandlockUnavailable)?;
    let supervised = connections == Connections::Runner;
    // Only the helper sees where the game connects to.
    if policy.has_network_rules() && !supervised {
        return Err(LinuxSandboxError::NoNetworkRules);
    }
    let arch = crate::seccomp::Arch::native();
    let needed = !policy.has_network() || supervised;
    let seccomp = match arch {
        _ if !crate::seccomp::supported() => {
            if needed {
                return Err(LinuxSandboxError::SeccompUnavailable);
            }
            None
        }
        None if needed => return Err(LinuxSandboxError::UnsupportedArch),
        None => None,
        Some(arch) => Some(crate::seccomp::program(
            arch,
            crate::seccomp::Filter {
                network: policy.has_network(),
                supervise: supervised,
                unix_streams_only: supervised && policy.protects.files,
                connect_only: policy.is_limited(),
                watch_files: supervised && policy.protects.files && policy.watch.is_some(),
            },
        )),
    };

    let x11 = !policy.abstract_sockets.is_empty();
    // A game whose files are open gets a domain too, with everything in it:
    // from inside one, it cannot look into the runner and change it.
    let mut ruleset = Ruleset::default()
        .set_compatibility(CompatLevel::BestEffort)
        .handle_access(AccessFs::from_all(ABI_TARGET))?;
    if policy.protects.files {
        ruleset = ruleset.scope(if x11 && !supervised {
            BitFlags::from(Scope::Signal)
        } else {
            Scope::from_all(ABI_TARGET)
        })?;
    }
    if !policy.has_network() {
        // No rules: no TCP bind or connect at all.
        ruleset = ruleset.handle_access(AccessNet::from_all(ABI_TARGET))?;
    }
    let mut created = ruleset.create()?;

    let mut skipped = Vec::new();
    for rule in &policy.rules {
        if rule.access == Access::UnixSocket && abi < 9 {
            // Older kernels cannot restrict socket paths; the rule would
            // have no effect.
            continue;
        }
        let fd = match PathFd::new(&rule.path) {
            Ok(fd) => fd,
            Err(_) if !rule.required && !exists(&rule.path) => {
                skipped.push(rule.path.clone());
                continue;
            }
            Err(source) => {
                return Err(LinuxSandboxError::Path {
                    path: rule.path.clone(),
                    source,
                });
            }
        };
        let mut access = rights(rule.access, ABI_TARGET);
        if !rule.path.is_dir() {
            access &= AccessFs::from_file(ABI_TARGET);
        }
        if access.is_empty() {
            continue;
        }
        created = created.add_rule(PathBeneath::new(fd, access))?;
    }

    let ruleset: Option<OwnedFd> = created.into();
    let ruleset = ruleset.ok_or(LinuxSandboxError::LandlockUnavailable)?;
    Ok(Prepared {
        confinement: Confinement { ruleset, seccomp },
        mechanism: mechanism(abi, arch.is_some(), supervised),
        missing: missing_features(abi, policy.protects, x11, supervised),
        skipped,
    })
}

/// What the game can see although it cannot open it, for want of bubblewrap.
pub fn visible(why: &str) -> String {
    format!(
        "the game can see which other programs run, with their arguments, and whether a file exists, because bubblewrap (bwrap) is not used: {why}"
    )
}

/// The kernel features in use, e.g. `Landlock ABI 7 + seccomp`.
pub fn mechanism(abi: u32, filter: bool, supervised: bool) -> String {
    let mut s = format!("Landlock ABI {abi}");
    if filter && crate::seccomp::supported() {
        s.push_str(" + seccomp");
    }
    if supervised {
        s.push_str(" + watched connections");
    }
    s
}

fn exists(path: &Path) -> bool {
    path.symlink_metadata().is_ok()
}

#[cfg(test)]
mod tests {
    use std::ffi::CString;

    use ferrite_sandbox::PathRule;
    use ferrite_sandbox::network::NetworkAccess;

    use super::*;

    fn rule(path: &Path, access: Access) -> PathRule {
        PathRule {
            path: path.to_owned(),
            access,
            required: true,
        }
    }

    fn protection(network: bool) -> Protection {
        Protection {
            files: true,
            network: match network {
                true => NetworkAccess::Free,
                false => NetworkAccess::Blocked,
            },
        }
    }

    fn policy(rules: Vec<PathRule>, network: bool) -> Policy {
        Policy {
            protects: protection(network),
            game_dir: PathBuf::new(),
            rules,
            env: vec![],
            jvm_args: vec![],
            private_dirs: vec![],
            home: None,
            abstract_sockets: vec![],
            notes: vec![],
            watch: None,
        }
    }

    fn cstr(p: &Path) -> CString {
        CString::new(p.as_os_str().as_encoded_bytes()).unwrap()
    }

    /// Runs `check` in a forked child after entering `confinement`;
    /// `check` returns a bit mask of failed expectations.
    fn in_child(confinement: &Confinement, check: impl Fn() -> i32) -> i32 {
        // SAFETY: the child only makes system calls on data prepared
        // before the fork and leaves with _exit.
        unsafe {
            let pid = libc::fork();
            assert!(pid >= 0);
            if pid == 0 {
                if confinement.enter().is_err() {
                    libc::_exit(100);
                }
                libc::_exit(check());
            }
            let mut status = 0;
            assert_eq!(libc::waitpid(pid, &mut status, 0), pid);
            assert!(libc::WIFEXITED(status));
            libc::WEXITSTATUS(status)
        }
    }

    #[test]
    fn missing_features_by_abi() {
        let kernel = |abi, network, x11| missing_features(abi, protection(network), x11, false);
        assert_eq!(kernel(9, true, false), Vec::<String>::new());
        assert_eq!(kernel(7, true, false).len(), 1);
        assert!(kernel(7, false, false)[0].contains("name lookups"));
        assert_eq!(kernel(1, true, false).len(), 6);
        assert!(kernel(9, true, true)[0].contains("abstract"));
        // Older kernels list abstract sockets once, either way.
        assert_eq!(kernel(5, true, true).len(), 3);
        // Watched connections need no newer kernel.
        assert_eq!(
            missing_features(6, protection(false), true, true),
            Vec::<String>::new()
        );
        assert_eq!(missing_features(5, protection(true), true, true).len(), 1);
    }

    #[test]
    fn missing_required_path_is_an_error() {
        if landlock_abi().is_none() {
            return;
        }
        let p = policy(
            vec![rule(Path::new("/nonexistent/ferrite"), Access::Read)],
            true,
        );
        assert!(matches!(
            prepare(&p, Connections::Kernel),
            Err(LinuxSandboxError::Path { .. })
        ));
        let mut optional = rule(Path::new("/nonexistent/ferrite"), Access::Read);
        optional.required = false;
        let prepared = prepare(&policy(vec![optional], true), Connections::Kernel).unwrap();
        assert_eq!(
            prepared.skipped,
            vec![PathBuf::from("/nonexistent/ferrite")]
        );
    }

    #[test]
    fn files_outside_the_policy_are_refused() {
        if landlock_abi().is_none() {
            eprintln!("Landlock not available, skipping");
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        let game = dir.path().join("game");
        let shared = dir.path().join("shared");
        let secret = dir.path().join("secret.txt");
        std::fs::create_dir_all(&game).unwrap();
        std::fs::create_dir_all(&shared).unwrap();
        std::fs::write(shared.join("lib.jar"), "jar").unwrap();
        std::fs::write(&secret, "token").unwrap();
        let listed = dir.path().join("listed");
        std::fs::create_dir_all(&listed).unwrap();
        std::fs::write(listed.join("keyboard"), "keys").unwrap();
        let p = policy(
            vec![
                rule(&game, Access::ReadWrite),
                rule(&shared, Access::Read),
                rule(&listed, Access::List),
            ],
            true,
        );
        let prepared = prepare(&p, Connections::Kernel).unwrap();

        let new_file = cstr(&game.join("options.txt"));
        let lib = cstr(&shared.join("lib.jar"));
        let planted = cstr(&shared.join("planted.jar"));
        let secret = cstr(&secret);
        let symlink = cstr(&game.join("symlink"));
        let hard_link = cstr(&game.join("hard-link"));
        let in_listed = cstr(&listed.join("keyboard"));
        let listed = cstr(&listed);
        let failed = in_child(&prepared.confinement, || unsafe {
            let mut failed = 0;
            let open = |p: &CString, flags| libc::open(p.as_ptr(), flags, 0o644);
            let errno = || *libc::__errno_location();
            if open(&new_file, libc::O_WRONLY | libc::O_CREAT) < 0 {
                failed |= 1;
            }
            if open(&lib, libc::O_RDONLY) < 0 {
                failed |= 2;
            }
            if open(&lib, libc::O_WRONLY) >= 0 || errno() != libc::EACCES {
                failed |= 4;
            }
            if open(&planted, libc::O_WRONLY | libc::O_CREAT) >= 0 {
                failed |= 8;
            }
            if open(&secret, libc::O_RDONLY) >= 0 || errno() != libc::EACCES {
                failed |= 16;
            }
            for (link, make) in [
                (&symlink, libc::symlink as unsafe extern "C" fn(_, _) -> _),
                (&hard_link, libc::link),
            ] {
                if make(secret.as_ptr(), link.as_ptr()) == 0 {
                    failed |= 128;
                }
            }
            if open(&listed, libc::O_RDONLY | libc::O_DIRECTORY) < 0 {
                failed |= 32;
            }
            if open(&in_listed, libc::O_RDONLY) >= 0 || errno() != libc::EACCES {
                failed |= 64;
            }
            failed
        });
        assert_eq!(failed, 0, "failed checks (bit mask)");
        assert!(game.join("options.txt").exists());
        assert!(!shared.join("planted.jar").exists());
    }

    #[test]
    fn a_blocked_network_has_no_ip_sockets() {
        if landlock_abi().is_none() || !crate::seccomp::supported() {
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        let prepared = prepare(
            &policy(vec![rule(dir.path(), Access::ReadWrite)], false),
            Connections::Kernel,
        )
        .unwrap();
        assert!(prepared.mechanism.contains("seccomp"));
        let failed = in_child(&prepared.confinement, || unsafe {
            let mut failed = 0;
            if libc::socket(libc::AF_INET, libc::SOCK_STREAM, 0) >= 0 {
                failed |= 1;
            }
            if libc::socket(libc::AF_UNIX, libc::SOCK_STREAM, 0) < 0 {
                failed |= 2;
            }
            failed
        });
        assert_eq!(failed, 0, "failed checks (bit mask)");
    }
}
