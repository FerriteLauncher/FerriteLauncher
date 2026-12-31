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
//!   `/dev` and the per-user temporary folders under `/private/var/folders`,
//!   and making links, which the launcher would follow;
//! * reading file contents or listing directories inside the home
//!   directory, other users' ones, other disks and the shared temporary
//!   folders, except the paths of the policy;
//! * UNIX sockets outside the game directory (SSH agents, Docker);
//! * with networking forbidden, every network operation;
//! * what [`EXTRAS`] lists: ways to have a program outside the sandbox do
//!   something, the keychain, Spotlight, and other programs.
//!
//! For a game whose files are open, only its network is taken away; nothing
//! of the above but that is in the profile then.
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

/// The socket of the service that looks up names.
const RESOLVER: &str = "/private/var/run/mDNSResponder";

/// What there is to do with a UNIX socket, and which end of it a rule names.
const SOCKET_OPERATIONS: [(&str, &str); 3] = [
    ("network-outbound", "remote"),
    ("network-bind", "local"),
    ("network-inbound", "local"),
];

/// Where files of users are, beside the home directory.
const PRIVATE: &[&str] = &["/Users", "/Volumes", "/private/tmp", "/private/var/tmp"];

/// A part of the profile that a macOS may not know: the language of these
/// profiles is not documented and has changed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Extra {
    pub rules: &'static str,
    /// What the game can do without it.
    pub without: &'static str,
}

pub const EXTRAS: &[Extra] = &[
    Extra {
        rules: "(deny appleevent-send)",
        without: "the game can control other applications with Apple events",
    },
    Extra {
        rules: "(deny lsopen)",
        without: "the game can open applications and files outside the sandbox",
    },
    Extra {
        rules: "(deny job-creation)",
        without: "the game can have the system start programs outside the sandbox",
    },
    Extra {
        rules: "(deny mach-lookup\n    (global-name \"com.apple.SecurityServer\")\n    (global-name \"com.apple.securityd.xpc\"))",
        without: "the game can ask for passwords in the keychain",
    },
    Extra {
        rules: "(deny file-write-create (vnode-type SYMLINK))",
        without: "the game can make links that the launcher follows",
    },
    Extra {
        rules: "(deny file-link)",
        without: "the game can make links that the launcher follows",
    },
    Extra {
        rules: "(deny signal)\n(allow signal (target self))\n(allow signal (target same-sandbox))",
        without: "the game can end other programs",
    },
    Extra {
        rules: "(deny mach-lookup (global-name-regex #\"^com\\.apple\\.metadata\\.mds\"))",
        without: "the game can search your files with Spotlight",
    },
    Extra {
        rules: "(deny user-preference-write)",
        without: "the game can change the settings of other applications",
    },
];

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
/// against. `extras` are the parts of [`EXTRAS`] that this macOS knows.
pub fn profile(policy: &Policy, extras: &[Extra]) -> String {
    if !policy.protects.files {
        return open_files_profile(policy);
    }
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
    let private: Vec<PathBuf> = PRIVATE
        .iter()
        .map(PathBuf::from)
        .chain(policy.home.clone())
        .collect();
    out.push_str("\n; What belongs to users is private, except the game's files.\n");
    out.push_str(&format!("(deny file-read-data{})\n", filter_list(&private)));
    if !readable.is_empty() {
        out.push_str(&format!(
            "(allow file-read-data{})\n",
            filter_list(&readable)
        ));
    }
    if !policy.has_network() {
        out.push_str("\n; No network.\n(deny network*)\n");
    }
    out.push_str("\n; UNIX sockets of the game itself and no others.\n");
    out.push_str("(deny network-outbound (remote unix-socket))\n");
    // A rule for `network*` would not count against the one above: rules that
    // name the operation go first, wherever they stand.
    for (operation, end) in SOCKET_OPERATIONS {
        for dir in &writable {
            let dir = subpath(dir);
            out.push_str(&format!("(allow {operation} ({end} unix-socket {dir}))\n"));
        }
    }
    if policy.has_network() {
        out.push_str(&format!(
            "(allow network-outbound (literal {}))\n",
            quote(RESOLVER)
        ));
    }
    out.push_str("\n; Nothing outside the sandbox does something for the game.\n");
    for e in extras {
        out.push_str(e.rules);
        out.push('\n');
    }
    out
}

/// The profile for a game whose files are open: at most without a network.
/// Other programs can be reached through their UNIX sockets, but not the one
/// that looks up names, which are sent out.
fn open_files_profile(policy: &Policy) -> String {
    let mut out = String::from("(version 1)\n(allow default)\n");
    if !policy.has_network() {
        out.push_str("\n; No network.\n(deny network*)\n");
        for (operation, end) in SOCKET_OPERATIONS {
            out.push_str(&format!("(allow {operation} ({end} unix-socket))\n"));
        }
        out.push_str(&format!(
            "(deny network-outbound (literal {}))\n",
            quote(RESOLVER)
        ));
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

/// The parts of [`EXTRAS`] that this macOS takes, and those that it does
/// not. Asked once, by starting a program that does nothing under each.
#[cfg(target_os = "macos")]
pub fn extras() -> &'static (Vec<Extra>, Vec<Extra>) {
    static KNOWN: std::sync::OnceLock<(Vec<Extra>, Vec<Extra>)> = std::sync::OnceLock::new();
    KNOWN.get_or_init(|| {
        let all: Vec<&str> = EXTRAS.iter().map(|e| e.rules).collect();
        if accepted(&all.join("\n")) {
            return (EXTRAS.to_vec(), Vec::new());
        }
        EXTRAS.iter().partition(|e| accepted(e.rules))
    })
}

/// Whether a program starts with `rules` in its profile.
#[cfg(target_os = "macos")]
fn accepted(rules: &str) -> bool {
    let profile = format!("(version 1)\n(allow default)\n{rules}\n");
    let (program, args) = wrap(&profile, Path::new("/usr/bin/true"), &[]);
    ferrite_process::command::command(program)
        .args(args)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .status()
        .is_ok_and(|s| s.success())
}

/// Whether the system lets this program sandbox another one. It does not
/// when this program is in a sandbox itself.
#[cfg(target_os = "macos")]
pub fn allowed() -> bool {
    static KNOWN: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *KNOWN.get_or_init(|| accepted("(deny file-write* (subpath \"/nowhere\"))"))
}

/// Whether `sandbox-exec` is present.
pub fn available() -> bool {
    Path::new(SANDBOX_EXEC).is_file()
}

#[cfg(test)]
mod tests {
    use ferrite_sandbox::{GameFiles, Host, HostOs, Protection};

    use super::*;

    const BLOCKED: Protection = Protection {
        files: true,
        network: ferrite_sandbox::network::NetworkAccess::Blocked,
    };

    fn policy(protects: Protection) -> Policy {
        let files = GameFiles {
            java_executable: "/Library/Java/JavaVirtualMachines/x.jdk/Contents/Home/bin/java"
                .into(),
            game_dir: "/Users/u/Library/Application Support/ferrite/instances/p".into(),
            read_only: vec!["/Users/u/Library/Application Support/ferrite/libraries".into()],
            writable: vec!["/Users/u/Library/Application Support/ferrite/assets/skins".into()],
            chosen: Vec::new(),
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
        ferrite_sandbox::policy(protects, &files, &host).unwrap()
    }

    // Paths of a UNIX system are not absolute on Windows, which never
    // builds this profile.
    #[cfg(unix)]
    #[test]
    fn filesystem_profile() {
        let p = profile(&policy(Protection::FILES), EXTRAS);
        assert!(p.starts_with("(version 1)\n(allow default)\n"));
        assert!(p.contains("(deny file-write*)"));
        assert!(
            p.contains("(subpath \"/Users/u/Library/Application Support/ferrite/instances/p\")")
        );
        for private in ["/Users", "/Users/u", "/Volumes", "/private/tmp"] {
            let (deny, _) = p.split_once("(allow file-read-data").unwrap();
            assert!(deny.contains(&subpath(Path::new(private))), "{private}");
        }
        assert!(p.contains("ferrite/libraries\")"));
        assert!(p.contains("(subpath \"/Library/Java/JavaVirtualMachines/x.jdk\")"));
        assert!(p.contains("(deny appleevent-send)"));
        assert!(!p.contains("(deny network*)"));
        assert!(p.contains(RESOLVER));
        let sockets = p.find("(deny network-outbound (remote unix-socket))");
        assert!(sockets.unwrap() < p.find("(allow network-outbound").unwrap());
        assert!(!p.contains("(allow network*"));
        // The allow rules come after the deny rules they override.
        assert!(p.find("(deny file-write*)").unwrap() < p.find("(allow file-write*").unwrap());
        assert!(p.find("(deny file-read-data").unwrap() < p.find("(allow file-read-data").unwrap());
        // Every part has an end, and says what is missing without it.
        for text in EXTRAS.iter().map(|e| e.rules).chain([p.as_str()]) {
            assert_eq!(depth(text), 0, "{text}");
        }
        assert!(
            EXTRAS
                .iter()
                .all(|e| e.without.starts_with("the game can "))
        );
    }

    fn depth(text: &str) -> i32 {
        text.chars().fold(0i32, |d, c| match c {
            '(' => d + 1,
            ')' => d - 1,
            _ => d,
        })
    }

    #[test]
    fn strict_profile_blocks_network() {
        let p = profile(&policy(BLOCKED), &[]);
        assert!(p.contains("(deny network*)"));
        assert!(!p.contains(RESOLVER));
        assert!(!p.contains("appleevent"));
    }

    #[test]
    fn open_files_leave_only_the_network_out() {
        let p = profile(
            &policy(Protection {
                files: false,
                ..BLOCKED
            }),
            EXTRAS,
        );
        assert_eq!(depth(&p), 0);
        assert!(!p.contains("file-"));
        assert!(!p.contains("appleevent"));
        let at = |rule: &str| p.find(rule).unwrap();
        let resolver = at(&format!(
            "(deny network-outbound (literal {}))",
            quote(RESOLVER)
        ));
        assert!(at("(deny network*)") < at("(allow network-outbound (remote unix-socket))"));
        assert!(at("(allow network-outbound (remote unix-socket))") < resolver);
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
