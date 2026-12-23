//! Finding a Java runtime to run the game with.
//!
//! * [`candidates`] lists `java` executables in well-known places.
//! * [`probe`] runs one to read its version and architecture.
//! * [`JavaMemory`] keeps what was read, to run only changed Javas again.
//! * [`select`] picks the best install for a required major version.
//! * [`jre`] downloads the runtime that Mojang publishes for a version.

use std::collections::{BTreeMap, HashSet};
use std::path::{Path, PathBuf};

mod flight;
pub mod jre;
mod memory;

pub use memory::JavaMemory;

#[derive(Debug, thiserror::Error)]
pub enum JavaError {
    #[error("failed to run {path}")]
    Spawn {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },
    #[error("could not read the Java version reported by {path} ({status}){}", output_note(.output))]
    UnknownVersion {
        path: PathBuf,
        status: std::process::ExitStatus,
        /// The end of what the program printed, to show why it failed.
        output: String,
    },
}

impl JavaError {
    /// The same error again, for each of several callers.
    fn copy(&self) -> Self {
        match self {
            Self::Spawn { path, source } => Self::Spawn {
                path: path.clone(),
                source: match source.raw_os_error() {
                    Some(code) => std::io::Error::from_raw_os_error(code),
                    None => std::io::Error::new(source.kind(), source.to_string()),
                },
            },
            Self::UnknownVersion {
                path,
                status,
                output,
            } => Self::UnknownVersion {
                path: path.clone(),
                status: *status,
                output: output.clone(),
            },
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct JavaInstall {
    /// The `java` (or `java.exe`) executable.
    pub executable: PathBuf,
    /// Full version string, e.g. `21.0.3` or `1.8.0_412`.
    pub version: String,
    pub major: u32,
    /// `os.arch` as reported by the JVM, e.g. `amd64`, `aarch64`.
    pub arch: Option<String>,
    pub vendor: Option<String>,
}

impl JavaInstall {
    /// Executable to launch a GUI program with. On Windows this is
    /// `javaw.exe` (no console window) when it exists.
    pub fn gui_executable(&self) -> PathBuf {
        if cfg!(windows) {
            let javaw = self.executable.with_file_name("javaw.exe");
            if javaw.is_file() {
                return javaw;
            }
        }
        self.executable.clone()
    }

    /// Whether the JVM's architecture matches the running process.
    pub fn matches_host_arch(&self) -> bool {
        match self.arch.as_deref() {
            None => true,
            Some(arch) => normalize_arch(arch) == normalize_arch(std::env::consts::ARCH),
        }
    }
}

fn normalize_arch(arch: &str) -> &str {
    match arch {
        "amd64" | "x86_64" | "x64" => "x86_64",
        "aarch64" | "arm64" => "aarch64",
        "x86" | "i386" | "i486" | "i586" | "i686" => "x86",
        other => other,
    }
}

/// Major version from a Java version string.
///
/// `1.8.0_412` -> 8, `17.0.2` -> 17, `21` -> 21, `22-ea` -> 22.
pub fn parse_major(version: &str) -> Option<u32> {
    let mut parts = version.split(|c: char| !c.is_ascii_digit());
    let first: u32 = parts.next()?.parse().ok()?;
    if first == 1 {
        parts.next()?.parse().ok()
    } else {
        Some(first)
    }
}

/// Parse `-XshowSettings:properties` output into a map.
pub fn parse_properties(output: &str) -> BTreeMap<String, String> {
    let mut map = BTreeMap::new();
    for line in output.lines() {
        let line = line.trim();
        if let Some((k, v)) = line.split_once(" = ") {
            map.insert(k.trim().to_owned(), v.trim().to_owned());
        }
    }
    map
}

/// Lines of output kept for [`JavaError::UnknownVersion`].
const OUTPUT_LINES: usize = 8;

fn output_note(output: &str) -> String {
    if output.is_empty() {
        String::new()
    } else {
        format!("; it printed:\n{output}")
    }
}

/// The last lines of `text`, without the JVM's note about
/// `JAVA_TOOL_OPTIONS`, which says nothing about the failure.
fn output_tail(text: &str) -> String {
    let lines: Vec<&str> = text
        .lines()
        .filter(|l| !l.trim().is_empty() && !l.starts_with("Picked up "))
        .collect();
    lines[lines.len().saturating_sub(OUTPUT_LINES)..].join("\n")
}

/// Run `java -XshowSettings:properties -version` and read the result.
pub fn probe(executable: &Path) -> Result<JavaInstall, JavaError> {
    run_probe(executable).map(|probed| probed.install)
}

struct Probed {
    install: JavaInstall,
    /// `java.home`, the directory of the Java that answered.
    home: Option<PathBuf>,
}

fn run_probe(executable: &Path) -> Result<Probed, JavaError> {
    let output = ferrite_process::command::command(executable)
        .args(["-XshowSettings:properties", "-version"])
        .env_remove("_JAVA_OPTIONS")
        .output()
        .map_err(|source| JavaError::Spawn {
            path: executable.to_path_buf(),
            source,
        })?;
    // Settings and version go to stderr.
    let text = String::from_utf8_lossy(&output.stderr);
    let unknown = || JavaError::UnknownVersion {
        path: executable.to_path_buf(),
        status: output.status,
        output: output_tail(&format!(
            "{}\n{text}",
            String::from_utf8_lossy(&output.stdout)
        )),
    };
    let props = parse_properties(&text);
    let version = props
        .get("java.version")
        .cloned()
        .or_else(|| version_from_banner(&text))
        .ok_or_else(unknown)?;
    let major = parse_major(&version).ok_or_else(unknown)?;
    Ok(Probed {
        install: JavaInstall {
            executable: executable.to_path_buf(),
            version,
            major,
            arch: props.get("os.arch").cloned(),
            vendor: props.get("java.vendor").cloned(),
        },
        home: props.get("java.home").map(PathBuf::from),
    })
}

/// Fallback: read `version "x"` from the `-version` banner.
fn version_from_banner(text: &str) -> Option<String> {
    let start = text.find("version \"")? + "version \"".len();
    let end = text[start..].find('"')? + start;
    Some(text[start..end].to_owned())
}

fn exe_name() -> &'static str {
    if cfg!(windows) { "java.exe" } else { "java" }
}

/// `bin/java` inside a Java home, handling the macOS bundle layout.
pub fn executable_in_home(home: &Path) -> Option<PathBuf> {
    [
        home.join("bin").join(exe_name()),
        home.join("Contents")
            .join("Home")
            .join("bin")
            .join(exe_name()),
        home.join("jre.bundle")
            .join("Contents")
            .join("Home")
            .join("bin")
            .join(exe_name()),
    ]
    .into_iter()
    .find(|p| p.is_file())
}

/// Well-known directories that contain one Java home per subdirectory.
fn well_known_parents() -> Vec<PathBuf> {
    let mut dirs: Vec<PathBuf> = Vec::new();
    let home = std::env::var_os("HOME")
        .or_else(|| std::env::var_os("USERPROFILE"))
        .map(PathBuf::from);
    if cfg!(target_os = "linux") {
        dirs.extend(
            [
                "/usr/lib/jvm",
                "/usr/lib64/jvm",
                "/usr/java",
                "/opt/java",
                "/opt/jdk",
                "/opt",
            ]
            .map(PathBuf::from),
        );
    }
    if cfg!(target_os = "macos") {
        dirs.push("/Library/Java/JavaVirtualMachines".into());
        dirs.push("/opt/homebrew/opt".into());
        if let Some(h) = &home {
            dirs.push(h.join("Library/Java/JavaVirtualMachines"));
        }
    }
    if cfg!(windows) {
        for var in ["ProgramFiles", "ProgramFiles(x86)", "ProgramW6432"] {
            if let Some(pf) = std::env::var_os(var).map(PathBuf::from) {
                for vendor in [
                    "Java",
                    "Eclipse Adoptium",
                    "Microsoft",
                    "Zulu",
                    "Amazon Corretto",
                    "BellSoft",
                ] {
                    dirs.push(pf.join(vendor));
                }
            }
        }
    }
    if let Some(h) = &home {
        dirs.push(h.join(".sdkman/candidates/java"));
        dirs.push(h.join(".jdks"));
    }
    dirs
}

/// Candidate `java` executables, most specific first:
/// `JAVA_HOME`, `PATH`, `extra_homes_parents` (e.g. the launcher's own
/// runtimes directory), then well-known install directories.
pub fn candidates(extra_parents: &[PathBuf]) -> Vec<PathBuf> {
    let mut out = Vec::new();
    if let Some(home) = std::env::var_os("JAVA_HOME") {
        if let Some(exe) = executable_in_home(Path::new(&home)) {
            out.push(exe);
        }
    }
    if let Some(path) = std::env::var_os("PATH") {
        for dir in std::env::split_paths(&path) {
            let exe = dir.join(exe_name());
            if exe.is_file() {
                out.push(exe);
            }
        }
    }
    for parent in extra_parents.iter().cloned().chain(well_known_parents()) {
        let Ok(entries) = std::fs::read_dir(&parent) else {
            continue;
        };
        for entry in entries.flatten() {
            if let Some(exe) = executable_in_home(&entry.path()) {
                out.push(exe);
            }
        }
    }
    let mut seen = HashSet::new();
    out.retain(|p| seen.insert(std::fs::canonicalize(p).unwrap_or_else(|_| p.clone())));
    out
}

/// Probe every candidate, ignoring ones that fail to run.
pub fn discover(extra_parents: &[PathBuf]) -> Vec<JavaInstall> {
    candidates(extra_parents)
        .iter()
        .filter_map(|p| probe(p).ok())
        .collect()
}

/// Pick the best install for `required_major`.
///
/// An exact major version match on the host architecture is preferred.
/// For Java 16 and newer requirements a newer Java is accepted, because
/// modern versions run on later runtimes; older versions (Java 8) often
/// break on newer runtimes, so only an exact match is accepted for them.
pub fn select(installs: &[JavaInstall], required_major: u32) -> Option<&JavaInstall> {
    let host: Vec<&JavaInstall> = installs.iter().filter(|j| j.matches_host_arch()).collect();
    if let Some(exact) = host.iter().find(|j| j.major == required_major) {
        return Some(exact);
    }
    if required_major >= 16 {
        return host
            .iter()
            .filter(|j| j.major > required_major)
            .min_by_key(|j| j.major)
            .copied();
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn majors() {
        assert_eq!(parse_major("1.8.0_412"), Some(8));
        assert_eq!(parse_major("17.0.2"), Some(17));
        assert_eq!(parse_major("21"), Some(21));
        assert_eq!(parse_major("22-ea"), Some(22));
        assert_eq!(parse_major(""), None);
    }

    #[test]
    fn properties() {
        let out = "Property settings:\n    java.version = 21.0.3\n    os.arch = amd64\n    java.vendor = Eclipse Adoptium\n\nopenjdk version \"21.0.3\"";
        let p = parse_properties(out);
        assert_eq!(p["java.version"], "21.0.3");
        assert_eq!(p["os.arch"], "amd64");
        assert_eq!(version_from_banner(out).as_deref(), Some("21.0.3"));
    }

    fn install(major: u32) -> JavaInstall {
        JavaInstall {
            executable: format!("/j{major}/bin/java").into(),
            version: major.to_string(),
            major,
            arch: None,
            vendor: None,
        }
    }

    #[test]
    fn selection() {
        let all = [install(8), install(17), install(25)];
        assert_eq!(select(&all, 8).unwrap().major, 8);
        assert_eq!(select(&all, 21).unwrap().major, 25);
        assert_eq!(select(&all, 17).unwrap().major, 17);
        assert!(select(&[install(17)], 8).is_none());
    }

    #[test]
    fn probes_system_java_if_present() {
        // Not an assertion on the environment: only checks that probing a
        // real JVM, when one is installed, yields a sane result.
        if let Some(exe) = candidates(&[]).first() {
            let j = probe(exe).unwrap();
            assert!(j.major >= 8);
        }
    }

    #[cfg(unix)]
    #[test]
    fn failed_probe_reports_what_the_program_printed() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let exe = dir.path().join("java");
        std::fs::write(
            &exe,
            "#!/bin/sh\necho 'Picked up JAVA_TOOL_OPTIONS: -Dx' >&2\necho 'Error: Could not reserve enough space' >&2\nexit 1\n",
        )
        .unwrap();
        std::fs::set_permissions(&exe, std::fs::Permissions::from_mode(0o755)).unwrap();
        let err = probe(&exe).unwrap_err().to_string();
        assert!(err.contains("Could not reserve enough space"), "{err}");
        assert!(err.contains("exit status: 1"), "{err}");
        assert!(!err.contains("Picked up"), "{err}");
    }
}
