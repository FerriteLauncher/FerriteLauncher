//! Runs the post-processing steps ("processors") of Forge-style mod loader
//! installers.
//!
//! Each processor is a Java program from a maven artifact. It is started
//! as `java -cp <jar>:<classpath> <Main-Class> <args>`, the same way the
//! reference installer does. A processor whose declared outputs already
//! exist with the expected SHA-1 is skipped, so running an install twice
//! only does the work once. After a processor runs, its outputs are
//! checked.

use std::collections::VecDeque;
use std::io::{BufRead, BufReader, Read};
use std::path::{Path, PathBuf};
use std::process::{ExitStatus, Stdio};
use std::sync::mpsc;
use std::thread;

use ferrite_install_profile::ResolvedProcessor;
use ferrite_jar::{Jar, JarError};
use ferrite_net::download::{CancelToken, file_sha1};

/// Lines of output kept for error messages.
const TAIL_LINES: usize = 20;

#[derive(Debug, thiserror::Error)]
pub enum ProcessorError {
    #[error(transparent)]
    Jar(#[from] JarError),
    #[error("processor file is missing: {0}")]
    MissingFile(PathBuf),
    #[error("failed to start {java}")]
    Spawn {
        java: PathBuf,
        #[source]
        source: std::io::Error,
    },
    #[error("failed to wait for processor {main_class}")]
    Wait {
        main_class: String,
        #[source]
        source: std::io::Error,
    },
    #[error("processor {main_class} failed with {status}; last output:\n{tail}")]
    Failed {
        main_class: String,
        status: ExitStatus,
        tail: String,
    },
    #[error("processor {main_class} did not produce {path} with SHA-1 {expected} (got {actual})")]
    Output {
        main_class: String,
        path: PathBuf,
        expected: String,
        actual: String,
    },
    #[error("cancelled")]
    Cancelled,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ProcessorEvent {
    /// Outputs were already present and valid.
    Skipped {
        index: usize,
        total: usize,
    },
    Started {
        index: usize,
        total: usize,
        main_class: String,
    },
    /// A line the processor printed.
    Output(String),
    Finished {
        index: usize,
        total: usize,
    },
}

/// Whether every output exists and matches its SHA-1. A processor without
/// declared outputs is never considered done.
pub fn outputs_valid(processor: &ResolvedProcessor) -> bool {
    !processor.outputs.is_empty()
        && processor
            .outputs
            .iter()
            .all(|(path, sha1)| output_matches(path, sha1))
}

fn output_matches(path: &Path, expected: &str) -> bool {
    if !path.is_file() {
        return false;
    }
    expected.is_empty() || file_sha1(path).is_ok_and(|a| a.eq_ignore_ascii_case(expected))
}

/// Run `processors` in order with `java`, in `working_dir`.
/// Returns how many actually ran.
pub fn run_all(
    java: &Path,
    processors: &[ResolvedProcessor],
    working_dir: &Path,
    cancel: &CancelToken,
    on_event: &dyn Fn(ProcessorEvent),
) -> Result<usize, ProcessorError> {
    let total = processors.len();
    let mut ran = 0;
    for (index, p) in processors.iter().enumerate() {
        if cancel.is_cancelled() {
            return Err(ProcessorError::Cancelled);
        }
        if outputs_valid(p) {
            on_event(ProcessorEvent::Skipped { index, total });
            continue;
        }
        run_one(java, p, working_dir, index, total, on_event)?;
        ran += 1;
    }
    Ok(ran)
}

fn run_one(
    java: &Path,
    p: &ResolvedProcessor,
    working_dir: &Path,
    index: usize,
    total: usize,
    on_event: &dyn Fn(ProcessorEvent),
) -> Result<(), ProcessorError> {
    for file in std::iter::once(&p.jar).chain(&p.classpath) {
        if !file.is_file() {
            return Err(ProcessorError::MissingFile(file.clone()));
        }
    }
    let main_class = Jar::open(&p.jar)?.main_class()?;
    on_event(ProcessorEvent::Started {
        index,
        total,
        main_class: main_class.clone(),
    });

    let classpath = std::env::join_paths(std::iter::once(&p.jar).chain(&p.classpath))
        .map_err(|_| ProcessorError::MissingFile(p.jar.clone()))?;
    // Outputs are written by the processor; make sure it can create them.
    for (path, _) in &p.outputs {
        if let Some(parent) = path.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
    }
    let mut child = ferrite_process::command::command(java)
        .arg("-cp")
        .arg(&classpath)
        .arg(&main_class)
        .args(&p.args)
        .current_dir(working_dir)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|source| ProcessorError::Spawn {
            java: java.to_path_buf(),
            source,
        })?;

    let (tx, rx) = mpsc::channel::<String>();
    let readers: Vec<_> = [
        child
            .stdout
            .take()
            .map(|s| Box::new(s) as Box<dyn Read + Send>),
        child
            .stderr
            .take()
            .map(|s| Box::new(s) as Box<dyn Read + Send>),
    ]
    .into_iter()
    .flatten()
    .map(|stream| {
        let tx = tx.clone();
        thread::spawn(move || {
            for line in BufReader::new(stream).lines().map_while(Result::ok) {
                if tx.send(line).is_err() {
                    break;
                }
            }
        })
    })
    .collect();
    drop(tx);

    let mut tail = VecDeque::with_capacity(TAIL_LINES);
    for line in rx {
        if tail.len() == TAIL_LINES {
            tail.pop_front();
        }
        tail.push_back(line.clone());
        on_event(ProcessorEvent::Output(line));
    }
    for r in readers {
        let _ = r.join();
    }
    let status = child.wait().map_err(|source| ProcessorError::Wait {
        main_class: main_class.clone(),
        source,
    })?;
    if !status.success() {
        return Err(ProcessorError::Failed {
            main_class,
            status,
            tail: tail.into_iter().collect::<Vec<_>>().join("\n"),
        });
    }
    for (path, expected) in &p.outputs {
        if !output_matches(path, expected) {
            return Err(ProcessorError::Output {
                main_class,
                path: path.clone(),
                expected: expected.clone(),
                actual: file_sha1(path).unwrap_or_else(|_| "missing".into()),
            });
        }
    }
    on_event(ProcessorEvent::Finished { index, total });
    Ok(())
}

// `java` is a shell script in these.
#[cfg(all(test, unix))]
mod tests {
    use std::fs::{self, File};
    use std::io::Write;
    use std::sync::Mutex;

    use ferrite_net::download::bytes_sha1;

    use super::*;

    /// A jar whose manifest names `main`; the tests only need the manifest
    /// because `java` is replaced by a shell script.
    fn jar(path: &Path, main: &str) {
        let mut zip = zip::ZipWriter::new(File::create(path).unwrap());
        zip.start_file(
            "META-INF/MANIFEST.MF",
            zip::write::SimpleFileOptions::default(),
        )
        .unwrap();
        write!(zip, "Manifest-Version: 1.0\r\nMain-Class: {main}\r\n\r\n").unwrap();
        zip.finish().unwrap();
    }

    /// A fake `java` that writes "out" to the path after `--out`.
    fn fake_java(dir: &Path, exit: i32) -> PathBuf {
        use std::os::unix::fs::PermissionsExt;
        let path = dir.join(format!("java-{exit}"));
        fs::write(
            &path,
            format!(
                "#!/bin/sh\necho \"args: $*\"\necho warn >&2\nwhile [ $# -gt 0 ]; do\n  if [ \"$1\" = --out ]; then printf out > \"$2\"; fi\n  shift\ndone\nexit {exit}\n"
            ),
        )
        .unwrap();
        fs::set_permissions(&path, fs::Permissions::from_mode(0o755)).unwrap();
        path
    }

    #[test]
    fn runs_then_skips_when_outputs_are_valid() {
        let dir = tempfile::tempdir().unwrap();
        let tool = dir.path().join("tool.jar");
        jar(&tool, "example.Tool");
        let out = dir.path().join("gen/out.jar");
        let p = ResolvedProcessor {
            jar: tool,
            classpath: vec![],
            args: vec!["--out".into(), out.to_string_lossy().into_owned()],
            outputs: vec![(out.clone(), bytes_sha1(b"out"))],
        };
        let java = fake_java(dir.path(), 0);
        let events = Mutex::new(Vec::new());
        let on = |e| events.lock().unwrap().push(e);
        let ran = run_all(
            &java,
            std::slice::from_ref(&p),
            dir.path(),
            &CancelToken::new(),
            &on,
        )
        .unwrap();
        assert_eq!(ran, 1);
        assert_eq!(fs::read(&out).unwrap(), b"out");
        let ev = events.lock().unwrap().clone();
        assert!(ev.contains(&ProcessorEvent::Started {
            index: 0,
            total: 1,
            main_class: "example.Tool".into()
        }));
        assert!(ev.iter().any(|e| matches!(e, ProcessorEvent::Output(l) if l.starts_with("args: -cp ") && l.contains("example.Tool --out"))));
        assert!(ev.contains(&ProcessorEvent::Output("warn".into())));

        let ran = run_all(&java, &[p], dir.path(), &CancelToken::new(), &|_| {}).unwrap();
        assert_eq!(ran, 0);
    }

    #[test]
    fn reports_failures_and_bad_outputs() {
        let dir = tempfile::tempdir().unwrap();
        let tool = dir.path().join("tool.jar");
        jar(&tool, "example.Tool");
        let out = dir.path().join("out.jar");
        let p = ResolvedProcessor {
            jar: tool.clone(),
            classpath: vec![],
            args: vec!["--out".into(), out.to_string_lossy().into_owned()],
            outputs: vec![(out.clone(), "0".repeat(40))],
        };
        let err = run_all(
            &fake_java(dir.path(), 3),
            std::slice::from_ref(&p),
            dir.path(),
            &CancelToken::new(),
            &|_| {},
        )
        .unwrap_err();
        assert!(matches!(&err, ProcessorError::Failed { tail, .. } if tail.contains("warn")));
        let err = run_all(
            &fake_java(dir.path(), 0),
            &[p],
            dir.path(),
            &CancelToken::new(),
            &|_| {},
        )
        .unwrap_err();
        assert!(matches!(err, ProcessorError::Output { .. }));

        let missing = ResolvedProcessor {
            jar: tool,
            classpath: vec![dir.path().join("nope.jar")],
            args: vec![],
            outputs: vec![],
        };
        assert!(matches!(
            run_all(
                Path::new("java"),
                &[missing],
                dir.path(),
                &CancelToken::new(),
                &|_| {}
            ),
            Err(ProcessorError::MissingFile(_))
        ));
    }
}
