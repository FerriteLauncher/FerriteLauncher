//! Starts the game JVM and forwards its output line by line. Log events
//! that log4j writes as XML are forwarded as plain lines. What a start that
//! went wrong leaves behind is read by [`crash`]. Starting any other
//! program goes through [`command`], and a command line that the user typed
//! through [`shell`]. How much memory the computer has for it
//! is told by [`computer_memory_mb`]. Lines that are not UTF-8 are read as
//! [`text`] says.

pub mod command;
mod computer;
pub mod crash;
pub mod local_time;
mod log4j;
pub mod shell;
#[cfg(unix)]
pub mod testing;
pub mod text;

pub use computer::computer_memory_mb;

use std::io::{BufRead, BufReader, Read, Write};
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

/// A running process started by a [`Spawner`].
pub trait Process: Send {
    fn id(&self) -> u32;
    fn try_wait(&mut self) -> std::io::Result<Option<ExitStatus>>;
    fn wait(&mut self) -> std::io::Result<ExitStatus>;
    fn kill(&mut self) -> std::io::Result<()>;
}

/// What a [`Spawner`] returns: the process and our ends of its pipes.
pub struct Spawned {
    pub process: Box<dyn Process>,
    /// Its input, if one was asked for.
    pub stdin: Option<Box<dyn Write + Send>>,
    pub stdout: Box<dyn Read + Send>,
    pub stderr: Box<dyn Read + Send>,
    /// Lines of the sandbox about what it refused the game, if it says
    /// any ([`Stream::Sandbox`]).
    pub reports: Option<Box<dyn Read + Send>>,
    /// Takes orders for the sandbox while the game runs, if it can change.
    pub control: Option<Box<dyn Write + Send>>,
}

/// Starts the game in a way `std::process::Command` cannot, for example
/// inside a Windows AppContainer. It must honour every field of the
/// [`LaunchSpec`] (environment, working directory).
pub trait Spawner: Send + Sync {
    /// Start the process, with a pipe to its input if `input` is set and
    /// without any input otherwise.
    fn spawn(&self, spec: &LaunchSpec, input: bool) -> std::io::Result<Spawned>;
}

/// How the game process is isolated.
#[derive(Clone, Default)]
pub enum Isolation {
    /// Started like any other program.
    #[default]
    None,
    /// The child confines itself before it executes the program (Unix).
    Confine(Arc<dyn Confine>),
    /// A backend starts the process itself.
    Spawner(Arc<dyn Spawner>),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Stream {
    Stdout,
    Stderr,
    /// What the sandbox refused the game, one thing a line. Written by the
    /// sandbox, not the game.
    Sandbox,
}

pub type LineHandler = dyn Fn(Stream, &str) + Send + Sync;

impl Process for Child {
    fn id(&self) -> u32 {
        Child::id(self)
    }

    fn try_wait(&mut self) -> std::io::Result<Option<ExitStatus>> {
        Child::try_wait(self)
    }

    fn wait(&mut self) -> std::io::Result<ExitStatus> {
        Child::wait(self)
    }

    fn kill(&mut self) -> std::io::Result<()> {
        Child::kill(self)
    }
}

/// A running game.
pub struct GameProcess {
    process: Box<dyn Process>,
    readers: Vec<JoinHandle<()>>,
    /// The process's input, for programs that read commands from it
    /// (see [`spawn_with_input`]).
    stdin: Option<Box<dyn Write + Send>>,
    kept: Vec<Box<dyn std::any::Any + Send>>,
    control: Option<Box<dyn Write + Send>>,
}

impl GameProcess {
    /// Drop `thing` only with this, so after the process has exited if it
    /// is waited for: something that the process uses while it runs.
    pub fn keep(&mut self, thing: impl std::any::Any + Send) {
        self.kept.push(Box::new(thing));
    }

    /// Take what gives orders to the sandbox while the game runs.
    pub fn take_control(&mut self) -> Option<Box<dyn Write + Send>> {
        self.control.take()
    }

    /// Send one line to the process's input, as typed in its console.
    /// Fails for a process started without input.
    pub fn send_line(&mut self, line: &str) -> std::io::Result<()> {
        let stdin = self.stdin.as_mut().ok_or_else(|| {
            std::io::Error::new(
                std::io::ErrorKind::BrokenPipe,
                "the process was started without input",
            )
        })?;
        let line = line.trim_end_matches(['\r', '\n']);
        stdin.write_all(line.as_bytes())?;
        stdin.write_all(b"\n")?;
        stdin.flush()
    }

    pub fn id(&self) -> u32 {
        self.process.id()
    }

    /// `Some(status)` if the process has exited.
    pub fn try_wait(&mut self) -> Result<Option<ExitStatus>, ProcessError> {
        self.process.try_wait().map_err(ProcessError::Wait)
    }

    /// Wait for the process to exit and for its output to be drained.
    pub fn wait(mut self) -> Result<ExitStatus, ProcessError> {
        let status = self.process.wait().map_err(ProcessError::Wait)?;
        for r in self.readers.drain(..) {
            let _ = r.join();
        }
        Ok(status)
    }

    pub fn kill(&mut self) -> Result<(), ProcessError> {
        self.process.kill().map_err(ProcessError::Wait)
    }
}

/// Start the process. Each output line is passed to `on_line` from a
/// background thread; a log event that log4j wrote as XML is passed as the
/// lines of its text.
pub fn spawn(spec: &LaunchSpec, on_line: Arc<LineHandler>) -> Result<GameProcess, ProcessError> {
    spawn_isolated(spec, on_line, Isolation::None)
}

/// Like [`spawn`], with `confine` entered by the child process before it
/// executes the program.
pub fn spawn_confined(
    spec: &LaunchSpec,
    on_line: Arc<LineHandler>,
    confine: Option<Arc<dyn Confine>>,
) -> Result<GameProcess, ProcessError> {
    let isolation = match confine {
        Some(c) => Isolation::Confine(c),
        None => Isolation::None,
    };
    spawn_isolated(spec, on_line, isolation)
}

/// Like [`spawn`], with a pipe to the process's input, so that lines can
/// be sent to it with [`GameProcess::send_line`] (a server's console).
pub fn spawn_with_input(
    spec: &LaunchSpec,
    on_line: Arc<LineHandler>,
) -> Result<GameProcess, ProcessError> {
    start(spec, on_line, Isolation::None, true)
}

/// Like [`spawn_with_input`], with the process isolated as `isolation` says.
pub fn spawn_isolated_with_input(
    spec: &LaunchSpec,
    on_line: Arc<LineHandler>,
    isolation: Isolation,
) -> Result<GameProcess, ProcessError> {
    start(spec, on_line, isolation, true)
}

/// Like [`spawn`], with the process isolated as `isolation` says.
pub fn spawn_isolated(
    spec: &LaunchSpec,
    on_line: Arc<LineHandler>,
    isolation: Isolation,
) -> Result<GameProcess, ProcessError> {
    start(spec, on_line, isolation, false)
}

fn start(
    spec: &LaunchSpec,
    on_line: Arc<LineHandler>,
    isolation: Isolation,
    input: bool,
) -> Result<GameProcess, ProcessError> {
    std::fs::create_dir_all(&spec.working_dir).map_err(|source| ProcessError::WorkingDir {
        path: spec.working_dir.clone(),
        source,
    })?;
    let confine = match isolation {
        Isolation::None => None,
        Isolation::Confine(c) => Some(c),
        Isolation::Spawner(spawner) => {
            let spawned = spawner
                .spawn(spec, input)
                .map_err(|source| ProcessError::Spawn {
                    program: spec.program.clone(),
                    source,
                })?;
            let mut readers = vec![
                forward(spawned.stdout, Stream::Stdout, on_line.clone()),
                forward(spawned.stderr, Stream::Stderr, on_line.clone()),
            ];
            if let Some(reports) = spawned.reports {
                readers.push(forward(reports, Stream::Sandbox, on_line));
            }
            return Ok(GameProcess {
                process: spawned.process,
                readers,
                stdin: spawned.stdin,
                kept: Vec::new(),
                control: spawned.control,
            });
        }
    };
    let mut cmd = crate::command::command(&spec.program);
    cmd.args(&spec.args)
        .current_dir(&spec.working_dir)
        .stdin(if input { Stdio::piped() } else { Stdio::null() })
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
    let stdin = child.stdin.take().map(|s| Box::new(s) as _);
    Ok(GameProcess {
        process: Box::new(child),
        readers,
        stdin,
        kept: Vec::new(),
        control: None,
    })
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
        let mut decoder = crate::log4j::Decoder::new(local_time::time_of_day);
        let mut out = |line: &str| on_line(stream, line);
        loop {
            buf.clear();
            match reader.read_until(b'\n', &mut buf) {
                Ok(0) | Err(_) => break,
                Ok(_) => {
                    let line = text::decode(&buf);
                    decoder.line(line.trim_end_matches(['\r', '\n']), &mut out);
                }
            }
        }
        decoder.finish(&mut out);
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
    fn xml_events_of_log4j_are_passed_as_plain_lines() {
        let lines = Arc::new(Mutex::new(Vec::new()));
        let sink = lines.clone();
        // The second event is cut off, as when the game crashes.
        let script = r#"
            event() {
                printf '  <log4j:Event logger="a" timestamp="1700000000000"'
                printf ' level="%s" thread="main">\r\n' "$1"
                printf '    <log4j:Message><![CDATA[%s' "$2"
            }
            echo before
            event INFO hello
            printf ']]></log4j:Message>\r\n  </log4j:Event>\r\n'
            event ERROR 'cut o'"#;
        let spec = LaunchSpec {
            program: "/bin/sh".into(),
            args: vec!["-c".into(), script.into()],
            working_dir: std::env::temp_dir(),
            env: vec![],
            clear_env: false,
        };
        let p = spawn(
            &spec,
            Arc::new(move |_, l| sink.lock().unwrap().push(l.to_owned())),
        )
        .unwrap();
        assert!(p.wait().unwrap().success());
        let time = local_time::time_of_day(1_700_000_000_000);
        assert_eq!(
            *lines.lock().unwrap(),
            [
                "before".to_owned(),
                format!("[{time}] [main/INFO]: hello"),
                format!("[{time}] [main/ERROR]: cut o"),
            ]
        );
    }

    #[test]
    fn lines_reach_the_input_of_a_process_started_with_one() {
        let lines = Arc::new(Mutex::new(Vec::new()));
        let sink = lines.clone();
        let spec = LaunchSpec {
            program: "/bin/sh".into(),
            args: vec![
                "-c".into(),
                "while read l; do echo \"got $l\"; [ \"$l\" = stop ] && exit 0; done".into(),
            ],
            working_dir: std::env::temp_dir(),
            env: vec![],
            clear_env: false,
        };
        let mut p = spawn_with_input(
            &spec,
            Arc::new(move |_, l| sink.lock().unwrap().push(l.to_owned())),
        )
        .unwrap();
        p.send_line("list\n").unwrap();
        p.send_line("stop").unwrap();
        assert!(p.wait().unwrap().success());
        assert_eq!(*lines.lock().unwrap(), ["got list", "got stop"]);

        let mut p = spawn(&spec, Arc::new(|_, _| {})).unwrap();
        assert!(p.send_line("stop").is_err());
        p.wait().unwrap();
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

        let err = spawn_isolated(
            &spec,
            Arc::new(|_, _| {}),
            Isolation::Confine(Arc::new(Marker)),
        );
        match err {
            Err(ProcessError::Spawn { source, .. }) => {
                assert_eq!(source.raw_os_error(), Some(1))
            }
            _ => panic!("confinement error was not reported"),
        }
    }

    #[test]
    fn custom_spawner() {
        struct Fake;
        struct Done;
        impl Process for Done {
            fn id(&self) -> u32 {
                42
            }
            fn try_wait(&mut self) -> std::io::Result<Option<ExitStatus>> {
                self.wait().map(Some)
            }
            fn wait(&mut self) -> std::io::Result<ExitStatus> {
                use std::os::unix::process::ExitStatusExt;
                Ok(ExitStatus::from_raw(7 << 8))
            }
            fn kill(&mut self) -> std::io::Result<()> {
                Ok(())
            }
        }
        impl Spawner for Fake {
            fn spawn(&self, spec: &LaunchSpec, input: bool) -> std::io::Result<Spawned> {
                assert!(!input);
                Ok(Spawned {
                    process: Box::new(Done),
                    stdin: None,
                    stdout: Box::new(std::io::Cursor::new(format!("{}\n", spec.args[0]))),
                    stderr: Box::new(std::io::Cursor::new("e1\r\ne2")),
                    reports: Some(Box::new(std::io::Cursor::new("refused x\n"))),
                    control: None,
                })
            }
        }

        let lines = Arc::new(Mutex::new(Vec::new()));
        let sink = lines.clone();
        let spec = LaunchSpec {
            program: "game".into(),
            args: vec!["hello".into()],
            working_dir: std::env::temp_dir(),
            env: vec![],
            clear_env: true,
        };
        let p = spawn_isolated(
            &spec,
            Arc::new(move |s, l| sink.lock().unwrap().push((s, l.to_owned()))),
            Isolation::Spawner(Arc::new(Fake)),
        )
        .unwrap();
        assert_eq!(p.id(), 42);
        assert_eq!(p.wait().unwrap().code(), Some(7));
        let mut lines = lines.lock().unwrap().clone();
        let order = |s: &Stream| {
            [Stream::Stdout, Stream::Stderr, Stream::Sandbox]
                .iter()
                .position(|x| x == s)
        };
        lines.sort_by_key(|(s, l)| (order(s), l.clone()));
        assert_eq!(
            lines,
            vec![
                (Stream::Stdout, "hello".to_owned()),
                (Stream::Stderr, "e1".to_owned()),
                (Stream::Stderr, "e2".to_owned()),
                (Stream::Sandbox, "refused x".to_owned()),
            ]
        );
    }
}
