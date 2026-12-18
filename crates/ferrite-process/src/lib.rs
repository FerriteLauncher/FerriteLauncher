//! Starts the game JVM and forwards its output line by line.

use std::io::{BufRead, BufReader, Read};
use std::path::PathBuf;
use std::process::{Child, Command, ExitStatus, Stdio};
use std::sync::Arc;
use std::thread::JoinHandle;

#[derive(Debug, thiserror::Error)]
pub enum ProcessError {
    #[error("failed to start {program}")]
    Spawn {
        program: PathBuf,
        #[source]
        source: std::io::Error,
    },
    #[error("failed to wait for the game process")]
    Wait(#[source] std::io::Error),
    #[error("confining the game process is not supported on this OS")]
    ConfineUnsupported,
    #[error("working directory {path} could not be created")]
    WorkingDir {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LaunchSpec {
    pub program: PathBuf,
    pub args: Vec<String>,
    pub working_dir: PathBuf,
    /// Extra environment variables.
    pub env: Vec<(String, String)>,
    /// Start from an empty environment instead of the launcher's, so the
    /// game sees only `env`.
    pub clear_env: bool,
}

/// Restrictions the game process puts on itself right before the game
/// starts (for example a sandbox).
pub trait Confine: Send + Sync {
    /// Called in the child process between `fork` and `exec` on Unix.
    /// It must only make async-signal-safe calls: no allocation, no
    /// locks.
    fn enter(&self) -> std::io::Result<()>;
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Stream {
    Stdout,
    Stderr,
}

pub type LineHandler = dyn Fn(Stream, &str) + Send + Sync;

/// A running game.
pub struct GameProcess {
    child: Child,
    readers: Vec<JoinHandle<()>>,
}

impl GameProcess {
    pub fn id(&self) -> u32 {
        self.child.id()
    }

    /// `Some(status)` if the process has exited.
    pub fn try_wait(&mut self) -> Result<Option<ExitStatus>, ProcessError> {
        self.child.try_wait().map_err(ProcessError::Wait)
    }

    /// Wait for the process to exit and for its output to be drained.
    pub fn wait(mut self) -> Result<ExitStatus, ProcessError> {
        let status = self.child.wait().map_err(ProcessError::Wait)?;
        for r in self.readers.drain(..) {
            let _ = r.join();
        }
        Ok(status)
    }

    pub fn kill(&mut self) -> Result<(), ProcessError> {
        self.child.kill().map_err(ProcessError::Wait)
    }
}

/// Start the process. Each output line is passed to `on_line` from a
/// background thread.
pub fn spawn(spec: &LaunchSpec, on_line: Arc<LineHandler>) -> Result<GameProcess, ProcessError> {
    spawn_confined(spec, on_line, None)
}

/// Like [`spawn`], with `confine` entered by the child process before it
/// executes the program.
pub fn spawn_confined(
    spec: &LaunchSpec,
    on_line: Arc<LineHandler>,
    confine: Option<Arc<dyn Confine>>,
) -> Result<GameProcess, ProcessError> {
    std::fs::create_dir_all(&spec.working_dir).map_err(|source| ProcessError::WorkingDir {
        path: spec.working_dir.clone(),
        source,
    })?;
    let mut cmd = Command::new(&spec.program);
    cmd.args(&spec.args)
        .current_dir(&spec.working_dir)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    if spec.clear_env {
        cmd.env_clear();
    }
    for (k, v) in &spec.env {
        cmd.env(k, v);
    }
    if let Some(confine) = confine {
        add_confinement(&mut cmd, confine)?;
    }
    let mut child = cmd.spawn().map_err(|source| ProcessError::Spawn {
        program: spec.program.clone(),
        source,
    })?;

    let mut readers = Vec::new();
    if let Some(out) = child.stdout.take() {
        readers.push(forward(out, Stream::Stdout, on_line.clone()));
    }
    if let Some(err) = child.stderr.take() {
        readers.push(forward(err, Stream::Stderr, on_line));
    }
    Ok(GameProcess { child, readers })
}

#[cfg(unix)]
fn add_confinement(cmd: &mut Command, confine: Arc<dyn Confine>) -> Result<(), ProcessError> {
    use std::os::unix::process::CommandExt;
    // SAFETY: `Confine::enter` is documented to be async-signal-safe.
    unsafe {
        cmd.pre_exec(move || confine.enter());
    }
    Ok(())
}

#[cfg(not(unix))]
fn add_confinement(_cmd: &mut Command, _confine: Arc<dyn Confine>) -> Result<(), ProcessError> {
    Err(ProcessError::ConfineUnsupported)
}

fn forward(
    source: impl Read + Send + 'static,
    stream: Stream,
    on_line: Arc<LineHandler>,
) -> JoinHandle<()> {
    std::thread::spawn(move || {
        let mut reader = BufReader::new(source);
        let mut buf = Vec::new();
        loop {
            buf.clear();
            match reader.read_until(b'\n', &mut buf) {
                Ok(0) | Err(_) => break,
                Ok(_) => {
                    let line = String::from_utf8_lossy(&buf);
                    on_line(stream, line.trim_end_matches(['\r', '\n']));
                }
            }
        }
    })
}

#[cfg(all(test, unix))]
mod tests {
    use std::sync::Mutex;

    use super::*;

    #[test]
    fn captures_output_and_status() {
        let lines = Arc::new(Mutex::new(Vec::new()));
        let sink = lines.clone();
        let dir = std::env::temp_dir().join("ferrite-process-test");
        let spec = LaunchSpec {
            program: "/bin/sh".into(),
            args: vec!["-c".into(), "echo out; echo err >&2; pwd; exit 3".into()],
            working_dir: dir.clone(),
            env: vec![],
            clear_env: false,
        };
        let p = spawn(
            &spec,
            Arc::new(move |s, l| sink.lock().unwrap().push((s, l.to_owned()))),
        )
        .unwrap();
        let status = p.wait().unwrap();
        assert_eq!(status.code(), Some(3));
        let lines = lines.lock().unwrap();
        assert!(lines.contains(&(Stream::Stdout, "out".into())));
        assert!(lines.contains(&(Stream::Stderr, "err".into())));
        let canonical = std::fs::canonicalize(&dir).unwrap();
        assert!(
            lines
                .iter()
                .any(|(_, l)| std::path::Path::new(l) == canonical)
        );
    }

    #[test]
    fn spawn_error() {
        let spec = LaunchSpec {
            program: "/nonexistent/java".into(),
            args: vec![],
            working_dir: std::env::temp_dir(),
            env: vec![],
            clear_env: false,
        };
        assert!(matches!(
            spawn(&spec, Arc::new(|_, _| {})),
            Err(ProcessError::Spawn { .. })
        ));
    }

    #[test]
    fn clean_environment_and_confinement() {
        struct Marker;
        impl Confine for Marker {
            fn enter(&self) -> std::io::Result<()> {
                // Runs in the child: fail with a recognisable error.
                Err(std::io::Error::from_raw_os_error(1))
            }
        }

        let lines = Arc::new(Mutex::new(Vec::new()));
        let sink = lines.clone();
        // SAFETY: tests in this module do not read this variable concurrently.
        unsafe { std::env::set_var("FERRITE_PROCESS_TEST_SECRET", "1") };
        let spec = LaunchSpec {
            program: "/bin/sh".into(),
            args: vec![
                "-c".into(),
                "echo \"[$FERRITE_PROCESS_TEST_SECRET][$KEPT]\"".into(),
            ],
            working_dir: std::env::temp_dir(),
            env: vec![("KEPT".into(), "yes".into())],
            clear_env: true,
        };
        let p = spawn(
            &spec,
            Arc::new(move |_, l| sink.lock().unwrap().push(l.to_owned())),
        )
        .unwrap();
        p.wait().unwrap();
        assert_eq!(*lines.lock().unwrap(), vec!["[][yes]".to_owned()]);

        let err = spawn_confined(&spec, Arc::new(|_, _| {}), Some(Arc::new(Marker)));
        match err {
            Err(ProcessError::Spawn { source, .. }) => {
                assert_eq!(source.raw_os_error(), Some(1))
            }
            _ => panic!("confinement error was not reported"),
        }
    }
}
