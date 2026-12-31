//! Windows backend of the game sandbox.
//!
//! The game runs inside an AppContainer: a Windows security boundary
//! that starts with access to almost nothing of the user's. Files and
//! folders are reachable only when their access list names the
//! container (or "all application packages", which Windows grants on
//! its own system folders). The network is reachable only through the
//! capabilities the process is given.
//!
//! For each launch this module:
//!
//! 1. derives one container per game directory, so two profiles cannot
//!    reach each other's files ([`container_name`]);
//! 2. adds an allow entry for that container to the access list of every
//!    path of the [`Policy`] that the container cannot use yet, walking
//!    existing folders itself so that links planted in a folder are never
//!    followed ([`Prepared::grants`]);
//! 3. puts a small Java agent into the game directory, without which Java
//!    cannot use some of the files that it may open ([`java`]);
//! 4. starts the game with `CreateProcessW`, the container's security
//!    capabilities (none for a blocked network, the three network
//!    capabilities otherwise), only its own stdio handles inherited, and a job object
//!    that keeps it away from other processes' windows and from logging
//!    the user off. Before that, the container gets the right to move the
//!    cursor (`allow_the_cursor`).
//!
//! The access list entries stay on the files after the game exits; they
//! name only this container, so other programs gain nothing from them.
//!
//! A game whose files are open and whose network is not runs outside of any
//! container, as the user, with a token that carries a mark of Ferrite's
//! ([`mark`]). Whatever it starts has the mark too, and the network helper
//! ([`helper`]) finds the game's connections by it.
//!
//! Building the plan ([`prepare`]) does no I/O and is tested on every OS.
//! Applying it lives in the Windows-only `sys` module.

use std::path::{Component, Path, PathBuf, Prefix};

use ferrite_sandbox::{Access, Policy};

#[cfg(windows)]
mod divert;
#[cfg(windows)]
pub mod doorway;
#[cfg(windows)]
pub mod helper;
pub mod java;
pub mod network;
#[cfg(windows)]
mod owners;
#[cfg(windows)]
pub mod rules;
#[cfg(windows)]
pub(crate) mod stack;
#[cfg(windows)]
mod sys;
#[cfg(windows)]
pub mod wfp;

#[cfg(windows)]
pub use sys::{Process, allow_the_cursor, is_open, spawn};

/// SID of the `internetClient` capability: outgoing connections to the
/// internet.
pub const CAPABILITY_INTERNET_CLIENT: &str = "S-1-15-3-1";
/// SID of the `internetClientServer` capability: also accept incoming
/// connections (open a world to LAN).
pub const CAPABILITY_INTERNET_CLIENT_SERVER: &str = "S-1-15-3-2";
/// SID of the `privateNetworkClientServer` capability: connections inside
/// the home or work network (LAN servers).
pub const CAPABILITY_PRIVATE_NETWORK: &str = "S-1-15-3-3";
/// SID of "ALL APPLICATION PACKAGES". Windows grants it read access to
/// its own folders and `Program Files`.
pub const ALL_APPLICATION_PACKAGES: &str = "S-1-15-2-1";

// File access rights (winnt.h), repeated here so the plan can be built
// and tested without the Windows API crate.
const FILE_GENERIC_READ: u32 = 0x0012_0089;
const FILE_GENERIC_WRITE: u32 = 0x0012_0116;
const FILE_GENERIC_EXECUTE: u32 = 0x0012_00A0;
const DELETE: u32 = 0x0001_0000;
const FILE_DELETE_CHILD: u32 = 0x0000_0040;

/// Rights to read files and folders and to load the DLLs in them
/// (Windows needs execute rights to map a DLL, so reading and executing
/// cannot be separated as on Linux).
pub const READ_RIGHTS: u32 = FILE_GENERIC_READ | FILE_GENERIC_EXECUTE;
/// Rights to read, write, create and delete. Not the right to change
/// access lists or owners.
pub const WRITE_RIGHTS: u32 = READ_RIGHTS | FILE_GENERIC_WRITE | DELETE | FILE_DELETE_CHILD;

#[derive(Debug, thiserror::Error)]
pub enum WindowsSandboxError {
    #[error(
        "the sandbox will not grant access to {0}: it is a drive root, your user folder or a folder above it"
    )]
    TooBroad(PathBuf),
    #[error("{0} is not an absolute path")]
    NotAbsolute(PathBuf),
}

/// The container capabilities for a launch: none when the network is
/// blocked.
pub fn capabilities(network: bool) -> &'static [&'static str] {
    if network {
        &[
            CAPABILITY_INTERNET_CLIENT,
            CAPABILITY_INTERNET_CLIENT_SERVER,
            CAPABILITY_PRIVATE_NETWORK,
        ]
    } else {
        &[]
    }
}

/// The rights a policy entry needs, or `None` for entries that mean
/// nothing on Windows (Linux only).
pub fn access_rights(access: Access) -> Option<u32> {
    match access {
        Access::Read | Access::ReadExec => Some(READ_RIGHTS),
        Access::ReadWrite => Some(WRITE_RIGHTS),
        Access::List | Access::Device | Access::UnixSocket | Access::Everything => None,
    }
}

/// The AppContainer name of a game directory: `Ferrite.Sandbox.` and a
/// hash of the directory, ignoring case (Windows paths are not case
/// sensitive). At most 64 characters, as Windows requires.
pub fn container_name(game_dir: &Path) -> String {
    format!("{CONTAINER}{:016x}", hash_of(game_dir))
}

/// What the names of Ferrite's containers begin with, and what the names of
/// games do that run outside of one.
const CONTAINER: &str = "Ferrite.Sandbox.";
const OPEN: &str = "Ferrite.Open.";

/// The name, for the network helper, of a game in `game_dir` whose files are
/// open.
pub fn open_name(game_dir: &Path) -> String {
    format!("{OPEN}{:016x}", hash_of(game_dir))
}

/// What the marks of all such games begin with: a domain that no computer
/// has, as they are random and this one is spelled out ("Ferr").
pub const MARKS: &str = "S-1-5-21-1181053554-";

/// The mark of the game named `name` ([`open_name`]): the SID of a user that
/// does not exist, among those that its token is restricted to.
pub fn mark(name: &str) -> Option<String> {
    let hash = name.strip_prefix(OPEN).filter(|h| h.len() == 16)?;
    let hash = u64::from_str_radix(hash, 16).ok()?;
    let (high, low) = (hash >> 32, hash & 0xffff_ffff);
    Some(format!("{MARKS}{high}-{low}-1000"))
}

fn hash_of(game_dir: &Path) -> u64 {
    let key = components(game_dir).join("\\");
    // FNV-1a, 64 bits: stable across Rust versions, unlike `DefaultHasher`.
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for b in key.bytes() {
        hash ^= u64::from(b);
        hash = hash.wrapping_mul(0x0100_0000_01b3);
    }
    hash
}

/// Where Windows puts `TEMP` and `TMP` of a program in the container `name`,
/// whatever they are set to: into the folders of the container, which it
/// looks for below `LOCALAPPDATA`. That one is private to the game, so the
/// folder is not there unless the launcher makes it.
pub fn temporary_folder(local_appdata: &Path, name: &str) -> PathBuf {
    local_appdata
        .join("Packages")
        .join(name.to_lowercase())
        .join("AC")
        .join("Temp")
}

/// One path to make usable for the container.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Grant {
    pub path: PathBuf,
    pub rights: u32,
    /// Fail the launch when the path is missing or cannot be granted.
    pub required: bool,
}

/// Everything needed to start one sandboxed game.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Prepared {
    /// The name of its AppContainer ([`container_name`]), or [`open_name`].
    pub name: String,
    /// Whether it runs in an AppContainer.
    pub contained: bool,
    /// Whether the network capabilities are given.
    pub network: bool,
    /// Paths the container needs, merged so each path appears once with
    /// the strongest rights asked for.
    pub grants: Vec<Grant>,
    /// The user's folder, which is never granted.
    pub home: Option<PathBuf>,
}

/// Turn `policy` into a launch plan. Refuses to grant a drive root, the
/// user's folder or a folder above it: an entry on such a folder would
/// be inherited by everything the user owns.
pub fn prepare(policy: &Policy) -> Result<Prepared, WindowsSandboxError> {
    let mut grants: Vec<Grant> = Vec::new();
    for rule in &policy.rules {
        let Some(rights) = access_rights(rule.access) else {
            continue;
        };
        check_grant(&rule.path, policy.home.as_deref())?;
        match grants.iter_mut().find(|g| same_path(&g.path, &rule.path)) {
            Some(g) => {
                g.rights |= rights;
                g.required |= rule.required;
            }
            None => grants.push(Grant {
                path: rule.path.clone(),
                rights,
                required: rule.required,
            }),
        }
    }
    Ok(Prepared {
        name: match policy.protects.files {
            true => container_name(&policy.game_dir),
            false => open_name(&policy.game_dir),
        },
        contained: policy.protects.files,
        network: policy.has_network(),
        grants,
        home: policy.home.clone(),
    })
}

/// Whether the container may be given access to `path`.
pub fn check_grant(path: &Path, home: Option<&Path>) -> Result<(), WindowsSandboxError> {
    if !path.is_absolute() {
        return Err(WindowsSandboxError::NotAbsolute(path.to_path_buf()));
    }
    let p = components(path);
    // A root has no normal component (`C:\`, `/`).
    let normal = path
        .components()
        .filter(|c| matches!(c, Component::Normal(_)))
        .count();
    if normal == 0 {
        return Err(WindowsSandboxError::TooBroad(path.to_path_buf()));
    }
    if let Some(home) = home {
        let h = components(home);
        if h.len() >= p.len() && h[..p.len()] == p[..] {
            return Err(WindowsSandboxError::TooBroad(path.to_path_buf()));
        }
    }
    Ok(())
}

/// Lower-cased components with `\\?\C:` and `C:` written the same way.
fn components(path: &Path) -> Vec<String> {
    path.components()
        .filter_map(|c| match c {
            Component::Prefix(p) => Some(match p.kind() {
                Prefix::Disk(d) | Prefix::VerbatimDisk(d) => {
                    format!("{}:", char::from(d.to_ascii_lowercase()))
                }
                _ => p.as_os_str().to_string_lossy().to_lowercase(),
            }),
            Component::RootDir => Some("\\".to_owned()),
            Component::Normal(n) => Some(n.to_string_lossy().to_lowercase()),
            Component::CurDir => None,
            Component::ParentDir => Some("..".to_owned()),
        })
        .collect()
}

fn same_path(a: &Path, b: &Path) -> bool {
    components(a) == components(b)
}

/// Quote `program` and `args` into a command line that the Microsoft C
/// runtime (and so `java.exe`) splits back into the same arguments.
pub fn command_line(program: &str, args: &[String]) -> String {
    // The program name is split differently: no escapes, only quotes.
    let mut line = format!("\"{program}\"");
    for arg in args {
        line.push(' ');
        push_arg(&mut line, arg);
    }
    line
}

fn push_arg(line: &mut String, arg: &str) {
    if !arg.is_empty() && !arg.contains([' ', '\t', '\n', '\u{b}', '"']) {
        line.push_str(arg);
        return;
    }
    line.push('"');
    let mut backslashes = 0usize;
    for c in arg.chars() {
        match c {
            '\\' => backslashes += 1,
            '"' => {
                // Escape the backslashes before a quote, then the quote.
                line.extend(std::iter::repeat_n('\\', backslashes * 2 + 1));
                line.push('"');
                backslashes = 0;
            }
            _ => {
                line.extend(std::iter::repeat_n('\\', backslashes));
                line.push(c);
                backslashes = 0;
            }
        }
    }
    // Backslashes before the closing quote must be doubled.
    line.extend(std::iter::repeat_n('\\', backslashes * 2));
    line.push('"');
}

/// A Unicode environment block for `CreateProcessW`: `NAME=value` entries
/// sorted by name ignoring case, later duplicates (ignoring case)
/// winning, ending with an empty entry. Entries with an empty name, a
/// `=` in the name or a NUL anywhere are dropped.
pub fn environment_block(env: &[(String, String)]) -> Vec<u16> {
    let mut entries: Vec<(String, &str, &str)> = Vec::new();
    for (k, v) in env {
        if k.is_empty() || k.contains(['=', '\0']) || v.contains('\0') {
            continue;
        }
        let upper = k.to_uppercase();
        entries.retain(|(u, _, _)| *u != upper);
        entries.push((upper, k, v));
    }
    entries.sort_by(|a, b| a.0.cmp(&b.0));
    let mut block = Vec::new();
    for (_, k, v) in entries {
        block.extend(k.encode_utf16());
        block.push(u16::from(b'='));
        block.extend(v.encode_utf16());
        block.push(0);
    }
    if block.is_empty() {
        block.push(0);
    }
    block.push(0);
    block
}

#[cfg(test)]
mod tests {
    use ferrite_sandbox::{GameFiles, Host, HostOs, Protection};

    use super::*;

    const BLOCKED: Protection = Protection {
        files: true,
        network: ferrite_sandbox::network::NetworkAccess::Blocked,
    };

    /// A path that is absolute on the system the test runs on.
    fn abs(path: &str) -> PathBuf {
        PathBuf::from(if cfg!(windows) {
            format!("C:{path}")
        } else {
            path.to_owned()
        })
    }

    fn policy(protects: Protection) -> Policy {
        let files = GameFiles {
            java_executable: abs("/data/runtimes/java-21/bin/java"),
            game_dir: abs("/data/instances/p"),
            read_only: vec![abs("/data/versions"), abs("/data/libraries")],
            writable: vec![abs("/data/assets/skins")],
            chosen: Vec::new(),
        };
        let host = Host {
            os: HostOs::Windows,
            home: Some(abs("/users/u")),
            env: vec![],
            dev_entries: vec![],
            controllers: None,
            headless: false,
            xauthority: None,
        };
        ferrite_sandbox::policy(protects, &files, &host).unwrap()
    }

    #[test]
    fn plan_for_a_profile() {
        let p = prepare(&policy(Protection::FILES)).unwrap();
        assert!(p.network);
        assert_eq!(p.name, container_name(&abs("/data/instances/p")));
        let rights = |path: &str| {
            p.grants
                .iter()
                .find(|g| g.path == abs(path))
                .map(|g| g.rights)
        };
        assert_eq!(rights("/data/instances/p"), Some(WRITE_RIGHTS));
        assert_eq!(rights("/data/assets/skins"), Some(WRITE_RIGHTS));
        assert_eq!(rights("/data/libraries"), Some(READ_RIGHTS));
        assert_eq!(rights("/data/runtimes/java-21"), Some(READ_RIGHTS));
        assert!(p.grants.iter().all(|g| g.required));
        assert!(!prepare(&policy(BLOCKED)).unwrap().network);
        assert!(capabilities(false).is_empty());
        assert_eq!(capabilities(true).len(), 3);
    }

    #[test]
    fn refuses_broad_grants() {
        let mut p = policy(Protection::FILES);
        p.game_dir = abs("/users/u");
        p.rules[0].path = abs("/users/u");
        assert!(matches!(prepare(&p), Err(WindowsSandboxError::TooBroad(_))));
        let home = abs("/Users/U");
        let home = Some(home.as_path());
        assert!(check_grant(&abs("/users"), home).is_err());
        assert!(check_grant(&abs("/"), home).is_err());
        assert!(check_grant(&abs("/USERS/u"), home).is_err());
        assert!(check_grant(&abs("/users/u/AppData/ferrite"), home).is_ok());
        assert!(check_grant(&abs("/users/other"), home).is_ok());
        assert!(check_grant(Path::new("relative"), home).is_err());
    }

    #[test]
    fn container_names() {
        let a = container_name(Path::new("/data/instances/p"));
        assert_eq!(a, container_name(Path::new("/DATA/Instances/P")));
        assert_ne!(a, container_name(Path::new("/data/instances/q")));
        assert!(a.starts_with("Ferrite.Sandbox.") && a.len() <= 64);
    }

    #[test]
    fn quoting_round_trips_the_c_runtime_rules() {
        let args: Vec<String> = [
            "plain",
            "",
            "two words",
            "say \"hi\"",
            "C:\\path with space\\",
            "a\\\\b",
            "trail\\",
            "-Dx=C:\\a b\\\"c",
        ]
        .iter()
        .map(|s| (*s).to_owned())
        .collect();
        let line = command_line("C:\\Program Files\\Java\\bin\\java.exe", &args);
        assert!(line.starts_with("\"C:\\Program Files\\Java\\bin\\java.exe\" plain \"\" "));
        assert_eq!(split(&line)[1..], args[..]);
    }

    /// The Microsoft C runtime's argument splitting (after the program
    /// name), for the round-trip test.
    fn split(line: &str) -> Vec<String> {
        let mut out = Vec::new();
        let rest = line.strip_prefix('"').unwrap();
        let end = rest.find('"').unwrap();
        out.push(rest[..end].to_owned());
        let chars: Vec<char> = rest[end + 1..].chars().collect();
        let mut i = 0;
        loop {
            while i < chars.len() && (chars[i] == ' ' || chars[i] == '\t') {
                i += 1;
            }
            if i >= chars.len() {
                break;
            }
            let mut arg = String::new();
            let mut quoted = false;
            while i < chars.len() {
                let c = chars[i];
                if c == '\\' {
                    let start = i;
                    while i < chars.len() && chars[i] == '\\' {
                        i += 1;
                    }
                    let n = i - start;
                    if i < chars.len() && chars[i] == '"' {
                        arg.extend(std::iter::repeat_n('\\', n / 2));
                        if n % 2 == 1 {
                            arg.push('"');
                            i += 1;
                        }
                    } else {
                        arg.extend(std::iter::repeat_n('\\', n));
                    }
                    continue;
                }
                if c == '"' {
                    quoted = !quoted;
                    i += 1;
                    continue;
                }
                if !quoted && (c == ' ' || c == '\t') {
                    break;
                }
                arg.push(c);
                i += 1;
            }
            out.push(arg);
        }
        out
    }

    #[test]
    fn environment_blocks() {
        let env = vec![
            ("Path".to_owned(), "C:\\Windows".to_owned()),
            ("TEMP".to_owned(), "a".to_owned()),
            ("temp".to_owned(), "b".to_owned()),
            ("=C:".to_owned(), "x".to_owned()),
            ("BAD".to_owned(), "nul\0".to_owned()),
            ("ALSOFT_X".to_owned(), "1".to_owned()),
        ];
        let block = String::from_utf16(&environment_block(&env)).unwrap();
        assert_eq!(block, "ALSOFT_X=1\0Path=C:\\Windows\0temp=b\0\0");
        assert_eq!(environment_block(&[]), vec![0, 0]);
    }
}
