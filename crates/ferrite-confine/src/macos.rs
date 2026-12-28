//! macOS backend of the game sandbox.
//!
//! macOS has no public API for an unprivileged program to sandbox a
//! child process, so the game is started through `/usr/bin/sandbox-exec`
//! (part of every macOS install) with a Seatbelt profile generated from
//! the policy.
//!
//! The profile starts from "everything allowed" and takes away:
//!
//! * writing anywhere except the game directory, the writable caches,
//!   `/dev` and the per-user temporary folders under `/private/var/folders`;
//! * reading file contents or listing directories inside the home
//!   directory, except the paths of the policy;
//! * sending Apple Events, so the game cannot script other applications;
//! * with networking forbidden, every network operation except UNIX
//!   sockets.
//!
//! A profile that denies everything by default would be stricter, but
//! an OpenGL game needs a long, undocumented list of system services to
//! start, so this backend aims at keeping user files private rather than
//! at a complete boundary. The generated profile is plain text and does
//! no I/O, so it is tested on every OS; running it needs macOS.

use std::path::{Path, PathBuf};

use ferrite_sandbox::{Access, Policy};

/// The program that applies a Seatbelt profile and runs a command.
pub const SANDBOX_EXEC: &str = "/usr/bin/sandbox-exec";

/// Quote `s` as a Seatbelt string literal.
fn quote(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 2);
    out.push('"');
    for c in s.chars() {
        if c == '"' || c == '\\' {
            out.push('\\');
        }
        out.push(c);
    }
    out.push('"');
    out
}

fn subpath(p: &Path) -> String {
    format!("(subpath {})", quote(&p.to_string_lossy()))
}

fn filter_list(paths: &[PathBuf]) -> String {
    paths
        .iter()
        .map(|p| format!("\n    {}", subpath(p)))
        .collect()
}

/// The Seatbelt profile for `policy`. Paths are used as they are; see
/// [`resolve`] for turning them into the real paths Seatbelt compares
/// against.
pub fn profile(policy: &Policy) -> String {
    let collect = |access: &[Access]| -> Vec<PathBuf> {
        policy
            .rules
            .iter()
            .filter(|r| access.contains(&r.access))
            .map(|r| r.path.clone())
            .collect()
    };
    let writable = collect(&[Access::ReadWrite, Access::Device]);
    let readable = collect(&[
        Access::Read,
        Access::ReadExec,
        Access::ReadWrite,
        Access::Device,
    ]);

    let mut out = String::from("(version 1)\n(allow default)\n");
    out.push_str("\n; Writes only to the game's own files.\n(deny file-write*)\n");
    out.push_str(&format!(
        "(allow file-write*{}\n    (subpath \"/dev\")\n    (subpath \"/private/var/folders\"))\n",
        filter_list(&writable)
    ));
    if let Some(home) = &policy.home {
        out.push_str("\n; The home directory is private, except the game's files.\n");
        out.push_str(&format!("(deny file-read-data {})\n", subpath(home)));
        if !readable.is_empty() {
            out.push_str(&format!(
                "(allow file-read-data{})\n",
                filter_list(&readable)
            ));
        }
    }
    out.push_str("\n; No scripting of other applications.\n(deny appleevent-send)\n");
    if !policy.network {
        out.push_str(
            "\n; No network, except local UNIX sockets.\n(deny network*)\n(allow network* (local unix-socket) (remote unix-socket))\n",
        );
    }
    out
}

/// Replace every path of `policy` that exists by its real path (Seatbelt
/// matches `/private/var/...`, never `/var/...`).
pub fn resolve(policy: &Policy) -> Policy {
    let mut p = policy.clone();
    for r in &mut p.rules {
        if let Ok(real) = std::fs::canonicalize(&r.path) {
            r.path = real;
        }
    }
    if let Some(home) = &mut p.home {
        if let Ok(real) = std::fs::canonicalize(&*home) {
            *home = real;
        }
    }
    p
}

/// The command that runs `program args...` under `profile`.
pub fn wrap(profile: &str, program: &Path, args: &[String]) -> (PathBuf, Vec<String>) {
    let mut wrapped = vec![
        "-p".to_owned(),
        profile.to_owned(),
        program.to_string_lossy().into_owned(),
    ];
    wrapped.extend(args.iter().cloned());
    (PathBuf::from(SANDBOX_EXEC), wrapped)
}

/// Whether `sandbox-exec` is present.
pub fn available() -> bool {
    Path::new(SANDBOX_EXEC).is_file()
}

#[cfg(test)]
mod tests {
    use ferrite_sandbox::{GameFiles, Host, HostOs, SandboxLevel};

    use super::*;

    fn policy(level: SandboxLevel) -> Policy {
        let files = GameFiles {
            java_executable: "/Library/Java/JavaVirtualMachines/x.jdk/Contents/Home/bin/java"
                .into(),
            game_dir: "/Users/u/Library/Application Support/ferrite/instances/p".into(),
            read_only: vec!["/Users/u/Library/Application Support/ferrite/libraries".into()],
            writable: vec!["/Users/u/Library/Application Support/ferrite/assets/skins".into()],
        };
        let host = Host {
            os: HostOs::MacOs,
            home: Some("/Users/u".into()),
            env: vec![],
            dev_entries: vec![],
            controllers: None,
            headless: false,
            xauthority: None,
        };
        ferrite_sandbox::policy(level, &files, &host).unwrap()
    }

    // Paths of a UNIX system are not absolute on Windows, which never
    // builds this profile.
    #[cfg(unix)]
    #[test]
    fn filesystem_profile() {
        let p = profile(&policy(SandboxLevel::Filesystem));
        assert!(p.starts_with("(version 1)\n(allow default)\n"));
        assert!(p.contains("(deny file-write*)"));
        assert!(
            p.contains("(subpath \"/Users/u/Library/Application Support/ferrite/instances/p\")")
        );
        assert!(p.contains("(deny file-read-data (subpath \"/Users/u\"))"));
        assert!(p.contains("ferrite/libraries\")"));
        assert!(p.contains("(subpath \"/Library/Java/JavaVirtualMachines/x.jdk\")"));
        assert!(p.contains("(deny appleevent-send)"));
        assert!(!p.contains("network"));
        // The allow rules come after the deny rules they override.
        assert!(p.find("(deny file-write*)").unwrap() < p.find("(allow file-write*").unwrap());
        assert!(p.find("(deny file-read-data").unwrap() < p.find("(allow file-read-data").unwrap());
        // Parentheses balance.
        let depth = p.chars().fold(0i32, |d, c| match c {
            '(' => d + 1,
            ')' => d - 1,
            _ => d,
        });
        assert_eq!(depth, 0);
    }

    #[test]
    fn strict_profile_blocks_network() {
        let p = profile(&policy(SandboxLevel::Strict));
        assert!(p.contains("(deny network*)"));
        assert!(p.contains("(allow network* (local unix-socket) (remote unix-socket))"));
    }

    #[test]
    fn quoting() {
        assert_eq!(quote(r#"a"b\c"#), r#""a\"b\\c""#);
    }

    #[test]
    fn wrapping() {
        let (program, args) = wrap("(version 1)", Path::new("/j/bin/java"), &["-Xmx1G".into()]);
        assert_eq!(program, Path::new(SANDBOX_EXEC));
        assert_eq!(args, ["-p", "(version 1)", "/j/bin/java", "-Xmx1G"]);
    }
}
