//! Applies a sandbox [`Policy`] to the game process with the backend of
//! the running OS.
//!
//! | OS      | Files                          | Network                 |
//! |---------|--------------------------------|-------------------------|
//! | Linux   | Landlock (`ferrite-sandbox-linux`) | seccomp + Landlock TCP |
//! | macOS   | Seatbelt via `sandbox-exec` (`ferrite-sandbox-macos`) | Seatbelt |
//! | Windows | not supported, [`prepare`] fails | not supported          |
//!
//! [`prepare`] never falls back to an unsandboxed launch: when the OS
//! cannot enforce a policy at all it returns an error, and the caller
//! decides whether to launch without a sandbox. Protections that only
//! newer kernels provide are reported in [`Sandbox::warnings`].

use std::io;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use ferrite_process::{Confine, LaunchSpec};
use ferrite_sandbox::{Policy, SandboxLevel};

#[derive(Debug, thiserror::Error)]
pub enum SandboxError {
    #[error("the game sandbox is not available on {0} yet; set the sandbox to off to play")]
    UnsupportedOs(&'static str),
    #[cfg(target_os = "linux")]
    #[error(transparent)]
    Linux(#[from] ferrite_sandbox_linux::LinuxSandboxError),
    #[error("{0} is missing, so the game cannot be sandboxed")]
    MissingTool(PathBuf),
    #[error("sandbox directory {path} could not be created")]
    PrivateDir {
        path: PathBuf,
        #[source]
        source: io::Error,
    },
}

/// What the running OS can enforce, for status pages and `ferrite
/// sandbox check`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Support {
    /// Whether [`prepare`] can succeed for this level.
    pub available: bool,
    /// The mechanism that would be used, or why there is none.
    pub mechanism: String,
    /// Protections the OS cannot provide.
    pub missing: Vec<String>,
}

/// Report what `level` would get on this machine.
pub fn support(level: SandboxLevel) -> Support {
    if !level.is_enabled() {
        return Support {
            available: true,
            mechanism: "none (sandbox off)".to_owned(),
            missing: Vec::new(),
        };
    }
    imp::support(level)
}

enum Kind {
    #[cfg(target_os = "linux")]
    Linux(Arc<LinuxConfine>),
    #[cfg(target_os = "macos")]
    Seatbelt(String),
    /// No backend on this OS; never constructed.
    #[cfg(not(any(target_os = "linux", target_os = "macos")))]
    #[allow(dead_code)]
    Never(std::convert::Infallible),
}

/// A prepared sandbox for one launch.
pub struct Sandbox {
    level: SandboxLevel,
    mechanism: String,
    warnings: Vec<String>,
    env: Vec<(String, String)>,
    jvm_args: Vec<String>,
    kind: Kind,
}

impl std::fmt::Debug for Sandbox {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Sandbox")
            .field("level", &self.level)
            .field("mechanism", &self.mechanism)
            .field("warnings", &self.warnings)
            .finish_non_exhaustive()
    }
}

impl Sandbox {
    pub fn level(&self) -> SandboxLevel {
        self.level
    }

    /// The kernel or OS feature doing the work, e.g. `Landlock ABI 7`.
    pub fn mechanism(&self) -> &str {
        &self.mechanism
    }

    /// One line for the launch log.
    pub fn summary(&self) -> String {
        format!(
            "{} sandbox ({}): {}",
            self.level,
            self.mechanism,
            self.level.description()
        )
    }

    /// Protections this OS does not provide for this launch.
    pub fn warnings(&self) -> &[String] {
        &self.warnings
    }

    /// JVM arguments to add after the version's own JVM arguments.
    pub fn jvm_args(&self) -> &[String] {
        &self.jvm_args
    }

    /// Give `spec` the sandbox's environment, and on macOS run it through
    /// `sandbox-exec`.
    pub fn apply(&self, spec: &mut LaunchSpec) {
        let mut env = self.env.clone();
        env.append(&mut spec.env);
        spec.env = env;
        spec.clear_env = true;
        match &self.kind {
            #[cfg(target_os = "linux")]
            Kind::Linux(_) => {}
            #[cfg(target_os = "macos")]
            Kind::Seatbelt(profile) => {
                let (program, args) =
                    ferrite_sandbox_macos::wrap(profile, &spec.program, &spec.args);
                spec.program = program;
                spec.args = args;
            }
            #[cfg(not(any(target_os = "linux", target_os = "macos")))]
            Kind::Never(never) => match *never {},
        }
    }

    /// The restriction the game process enters before it starts, if the
    /// backend works that way.
    pub fn confinement(&self) -> Option<Arc<dyn Confine>> {
        match &self.kind {
            #[cfg(target_os = "linux")]
            Kind::Linux(c) => Some(c.clone() as Arc<dyn Confine>),
            #[cfg(target_os = "macos")]
            Kind::Seatbelt(_) => None,
            #[cfg(not(any(target_os = "linux", target_os = "macos")))]
            Kind::Never(never) => match *never {},
        }
    }
}

/// Create the sandbox's private directories and prepare the backend.
pub fn prepare(policy: &Policy) -> Result<Sandbox, SandboxError> {
    for dir in &policy.private_dirs {
        create_private_dir(dir).map_err(|source| SandboxError::PrivateDir {
            path: dir.clone(),
            source,
        })?;
    }
    imp::prepare(policy)
}

/// Create `<game>/<private>/<name>` such that neither of the last two
/// components is a symlink. The game can write to its game directory, so
/// it could have replaced them with links to elsewhere; the launcher,
/// which is not sandboxed, must not create or use directories through
/// such links.
fn create_private_dir(dir: &Path) -> io::Result<()> {
    let parent = dir.parent().ok_or(io::ErrorKind::InvalidInput)?;
    let game = parent.parent().ok_or(io::ErrorKind::InvalidInput)?;
    std::fs::create_dir_all(game)?;
    real_dir(parent)?;
    real_dir(dir)
}

fn real_dir(path: &Path) -> io::Result<()> {
    match path.symlink_metadata() {
        Ok(m) if m.is_dir() => Ok(()),
        Ok(_) => {
            std::fs::remove_file(path)?;
            std::fs::create_dir(path)
        }
        Err(e) if e.kind() == io::ErrorKind::NotFound => std::fs::create_dir(path),
        Err(e) => Err(e),
    }
}

#[cfg(target_os = "linux")]
struct LinuxConfine(ferrite_sandbox_linux::Confinement);

#[cfg(target_os = "linux")]
impl Confine for LinuxConfine {
    fn enter(&self) -> io::Result<()> {
        self.0.enter()
    }
}

#[cfg(target_os = "linux")]
mod imp {
    use super::*;
    use ferrite_sandbox_linux as linux;

    pub fn support(level: SandboxLevel) -> Support {
        let s = linux::support();
        match s.landlock_abi {
            None => Support {
                available: false,
                mechanism:
                    "none: this kernel has no Landlock (needs Linux 5.13+ with Landlock enabled)"
                        .to_owned(),
                missing: Vec::new(),
            },
            Some(_) if level.blocks_network() && !s.seccomp => Support {
                available: false,
                mechanism: "none: this kernel has no seccomp filters".to_owned(),
                missing: Vec::new(),
            },
            Some(abi) => Support {
                available: true,
                mechanism: if level.blocks_network() {
                    format!("Landlock ABI {abi} + seccomp network filter")
                } else {
                    format!("Landlock ABI {abi}")
                },
                missing: linux::missing_features(abi, !level.blocks_network()),
            },
        }
    }

    pub fn prepare(policy: &Policy) -> Result<Sandbox, SandboxError> {
        let prepared = linux::prepare(policy)?;
        Ok(Sandbox {
            level: policy.level,
            mechanism: prepared.mechanism,
            warnings: prepared.missing,
            env: policy.env.clone(),
            jvm_args: policy.jvm_args.clone(),
            kind: Kind::Linux(Arc::new(LinuxConfine(prepared.confinement))),
        })
    }
}

#[cfg(target_os = "macos")]
mod imp {
    use super::*;
    use ferrite_sandbox_macos as macos;

    const MISSING: &[&str] = &[
        "the sandbox starts from allowing everything and only hides your home directory and blocks writes; system services stay reachable",
    ];

    pub fn support(_level: SandboxLevel) -> Support {
        if macos::available() {
            Support {
                available: true,
                mechanism: "Seatbelt (sandbox-exec)".to_owned(),
                missing: MISSING.iter().map(|s| (*s).to_owned()).collect(),
            }
        } else {
            Support {
                available: false,
                mechanism: format!("none: {} is missing", macos::SANDBOX_EXEC),
                missing: Vec::new(),
            }
        }
    }

    pub fn prepare(policy: &Policy) -> Result<Sandbox, SandboxError> {
        if !macos::available() {
            return Err(SandboxError::MissingTool(macos::SANDBOX_EXEC.into()));
        }
        let profile = macos::profile(&macos::resolve(policy));
        Ok(Sandbox {
            level: policy.level,
            mechanism: "Seatbelt (sandbox-exec)".to_owned(),
            warnings: MISSING.iter().map(|s| (*s).to_owned()).collect(),
            env: policy.env.clone(),
            jvm_args: policy.jvm_args.clone(),
            kind: Kind::Seatbelt(profile),
        })
    }
}

#[cfg(not(any(target_os = "linux", target_os = "macos")))]
mod imp {
    use super::*;

    fn os() -> &'static str {
        if cfg!(windows) { "Windows" } else { "this OS" }
    }

    pub fn support(_level: SandboxLevel) -> Support {
        Support {
            available: false,
            mechanism: format!("none: not implemented on {}", os()),
            missing: Vec::new(),
        }
    }

    pub fn prepare(_policy: &Policy) -> Result<Sandbox, SandboxError> {
        Err(SandboxError::UnsupportedOs(os()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(unix)]
    #[test]
    fn private_dirs_replace_symlinks() {
        let dir = tempfile::tempdir().unwrap();
        let game = dir.path().join("game");
        let outside = dir.path().join("outside");
        std::fs::create_dir_all(game.join(".ferrite-sandbox")).unwrap();
        std::fs::create_dir_all(&outside).unwrap();
        std::os::unix::fs::symlink(&outside, game.join(".ferrite-sandbox/tmp")).unwrap();
        create_private_dir(&game.join(".ferrite-sandbox/tmp")).unwrap();
        let m = game
            .join(".ferrite-sandbox/tmp")
            .symlink_metadata()
            .unwrap();
        assert!(m.is_dir() && !m.file_type().is_symlink());
        assert!(outside.exists());

        std::fs::remove_dir_all(game.join(".ferrite-sandbox")).unwrap();
        std::os::unix::fs::symlink(&outside, game.join(".ferrite-sandbox")).unwrap();
        create_private_dir(&game.join(".ferrite-sandbox/home")).unwrap();
        assert!(game.join(".ferrite-sandbox/home").is_dir());
        assert!(!outside.join("home").exists());
    }

    #[test]
    fn off_is_always_available() {
        assert!(support(SandboxLevel::Off).available);
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn linux_support_matches_the_kernel() {
        let s = support(SandboxLevel::Filesystem);
        assert_eq!(s.available, ferrite_sandbox_linux::landlock_abi().is_some());
    }
}
