//! Telling why a game crashed: following a game while it runs
//! ([`CrashWatch`]) and explaining its crash when it has ended, or later
//! from the files it left ([`last`]).

use std::collections::BTreeSet;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::ExitStatus;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime};

use ferrite_launcher::{CrashExplanation, CrashRecord, Launcher, LauncherError, Prepared, Profile};
use ferrite_process::LineHandler;
use ferrite_process::crash::{FailureKind, StartLog};

/// A report written this shortly before or after the log's last line
/// belongs to the same game.
const TOGETHER: Duration = Duration::from_secs(10);

/// Follows the log and the crash reports of one game.
pub struct CrashWatch {
    reports: PathBuf,
    old: BTreeSet<PathBuf>,
    log: Arc<Mutex<StartLog>>,
}

impl CrashWatch {
    /// For a game that is about to start in `game_dir`.
    pub fn new(game_dir: &Path) -> Self {
        let reports = game_dir.join("crash-reports");
        Self {
            old: report_files(&reports),
            reports,
            log: Arc::default(),
        }
    }

    /// `on_line`, with every line also read here.
    pub fn following(&self, on_line: Arc<LineHandler>) -> Arc<LineHandler> {
        let log = self.log.clone();
        Arc::new(move |stream, line: &str| {
            // Only the game's own lines tell how far it got.
            if stream != ferrite_process::Stream::Sandbox {
                log.lock().unwrap().line(line, Instant::now());
            }
            on_line(stream, line);
        })
    }

    /// The log so far.
    pub fn log(&self) -> std::sync::MutexGuard<'_, StartLog> {
        self.log.lock().unwrap()
    }

    /// The newest crash report that this game wrote.
    pub fn report(&self) -> Option<PathBuf> {
        // Their names hold the time.
        report_files(&self.reports)
            .into_iter()
            .rfind(|p| !self.old.contains(p))
    }

    /// Explain the crash of the game that ended with `status`, not stopped
    /// by the player. `None` when it did not crash.
    pub(crate) fn explain(
        &self,
        launcher: &Launcher,
        prepared: &Prepared,
        pid: u32,
        status: ExitStatus,
    ) -> Option<CrashExplanation> {
        let record = self.record(pid, status)?;
        Some(launcher.explain_crash(prepared, record))
    }

    fn record(&self, pid: u32, status: ExitStatus) -> Option<CrashRecord> {
        let report = self.report();
        let log = self.log();
        let failures = log.failures(report.as_deref().and_then(read).as_deref());
        // NeoForge shows errors of mods in the game, which then ends as if
        // all was well, and so do some versions without a window. Other
        // errors in the log of such a game did not end it.
        let ended_badly = !status.success()
            || report.is_some()
            || failures.iter().any(|f| f.kind == FailureKind::NoWindow);
        ended_badly.then(|| CrashRecord {
            failures,
            report,
            refused: log.refused(),
            killed: was_killed(status),
            pid: Some(pid),
        })
    }
}

#[cfg(unix)]
fn was_killed(status: ExitStatus) -> bool {
    use std::os::unix::process::ExitStatusExt;
    const SIGKILL: i32 = 9;
    status.signal() == Some(SIGKILL)
}

#[cfg(not(unix))]
fn was_killed(_: ExitStatus) -> bool {
    false
}

fn read(path: &Path) -> Option<String> {
    let bytes = fs::read(path).ok()?;
    Some(String::from_utf8_lossy(&bytes).into_owned())
}

fn report_files(dir: &Path) -> BTreeSet<PathBuf> {
    fs::read_dir(dir)
        .into_iter()
        .flatten()
        .filter_map(|e| Some(e.ok()?.path()))
        .filter(|p| p.extension().is_some_and(|e| e == "txt"))
        .collect()
}

/// Explain the last crash of `profile` from the files in its game
/// directory: the crash report of the last game, what Java wrote when it
/// crashed itself, or the log, else the newest report there is. `None` when none of them tells of a crash.
pub fn last(
    launcher: &Launcher,
    profile: &Profile,
) -> Result<Option<CrashExplanation>, LauncherError> {
    let dir = launcher.game_dir_of(profile)?;
    match last_record(&dir) {
        Some(record) => launcher.explain_profile_crash(profile, record).map(Some),
        None => Ok(None),
    }
}

/// Explain the crash that `file`, a crash report or a log, tells of, as
/// one of `profile`.
pub fn of_file(
    launcher: &Launcher,
    profile: &Profile,
    file: &Path,
) -> Result<Option<CrashExplanation>, CrashFileError> {
    let text = fs::read(file).map_err(|source| CrashFileError::Read {
        path: file.to_owned(),
        source,
    })?;
    let text = String::from_utf8_lossy(&text);
    let mut record = CrashRecord::default();
    if text
        .trim_start()
        .starts_with("---- Minecraft Crash Report ----")
    {
        record.failures = StartLog::default().failures(Some(&text));
        record.report = Some(file.to_owned());
    } else {
        record = of_log(&text);
        if record.failures.is_empty() && !record.refused {
            return Ok(None);
        }
    }
    Ok(Some(launcher.explain_profile_crash(profile, record)?))
}

#[derive(Debug, thiserror::Error)]
pub enum CrashFileError {
    #[error("could not read {path}")]
    Read {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },
    #[error(transparent)]
    Launcher(#[from] LauncherError),
}

fn of_log(text: &str) -> CrashRecord {
    let (mut log, now) = (StartLog::default(), Instant::now());
    text.lines().for_each(|line| log.line(line, now));
    CrashRecord {
        failures: log.failures(None),
        refused: log.refused(),
        ..CrashRecord::default()
    }
}

fn last_record(game_dir: &Path) -> Option<CrashRecord> {
    let log_file = game_dir.join("logs/latest.log");
    let log = read(&log_file).unwrap_or_default();
    let report = report_files(&game_dir.join("crash-reports")).pop_last();
    let written = |path: &Path| fs::metadata(path).and_then(|m| m.modified()).ok();
    if let Some((time, pid, path)) = java_crash(game_dir) {
        let later = [Some(log_file.as_path()), report.as_deref()]
            .into_iter()
            .flatten()
            .filter_map(written)
            .any(|other| other > time + TOGETHER);
        // It begins with the lines that Java also printed.
        let record = read(&path).map(|text| of_log(&text)).unwrap_or_default();
        if !later && !record.failures.is_empty() {
            return Some(CrashRecord {
                pid: Some(pid),
                ..record
            });
        }
    }
    let of_report = |path: PathBuf| {
        let text = read(&path)?;
        Some(CrashRecord {
            failures: StartLog::default().failures(Some(&text)),
            report: Some(path),
            ..CrashRecord::default()
        })
    };
    // A game that was closed says so.
    let closed = log
        .lines()
        .rev()
        .take(20)
        .any(|l| l.ends_with(": Stopping!"));
    let of_log = || {
        let record = of_log(&log);
        let crashed = !closed && (record.refused || !record.failures.is_empty());
        crashed.then_some(record)
    };
    let Some(report) = report else {
        return of_log();
    };
    let together = match (written(&report), written(&log_file)) {
        (Some(a), Some(b)) => apart(a, b) <= TOGETHER,
        _ => false,
    };
    // NeoForge names the file in the log, and can go on for a while.
    let named = report
        .file_name()
        .is_some_and(|name| log.contains(&*name.to_string_lossy()));
    if !together && !named {
        if let Some(record) = of_log() {
            return Some(record);
        }
    }
    of_report(report)
}

/// The newest file that Java wrote because it crashed itself, with its
/// time and the process id in its name.
fn java_crash(game_dir: &Path) -> Option<(SystemTime, u32, PathBuf)> {
    let files = fs::read_dir(game_dir).into_iter().flatten().flatten();
    files
        .filter_map(|file| {
            let name = file.file_name().to_string_lossy().into_owned();
            let pid = name.strip_prefix("hs_err_pid")?.strip_suffix(".log")?;
            let time = file.metadata().ok()?.modified().ok()?;
            Some((time, pid.parse().ok()?, file.path()))
        })
        .max()
}

fn apart(a: SystemTime, b: SystemTime) -> Duration {
    a.duration_since(b).unwrap_or_else(|e| e.duration())
}

#[cfg(test)]
mod tests {
    use super::*;

    const REPORT: &str = "---- Minecraft Crash Report ----
Description: Unexpected error

java.lang.IllegalStateException: in the report
\tat a.B.c(B.java:1)
";
    const LOG: &str = "[1] [main/INFO]: Loading
Exception in thread \"main\" java.lang.IllegalStateException: in the log
\tat a.B.c(B.java:1)
";

    fn write(dir: &Path, name: &str, text: &str) -> PathBuf {
        let path = dir.join(name);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(&path, text).unwrap();
        path
    }

    fn error(record: Option<CrashRecord>) -> String {
        let summary = record.unwrap().failures[0].summary.clone();
        summary.rsplit(": ").next().unwrap().to_owned()
    }

    #[cfg(unix)]
    fn status(raw: i32) -> ExitStatus {
        std::os::unix::process::ExitStatusExt::from_raw(raw)
    }

    #[cfg(windows)]
    fn status(raw: i32) -> ExitStatus {
        std::os::windows::process::ExitStatusExt::from_raw(raw as u32)
    }

    #[test]
    fn only_a_new_report_counts() {
        let dir = tempfile::tempdir().unwrap();
        assert_eq!(CrashWatch::new(&dir.path().join("none")).report(), None);
        let name = |n: &str| format!("crash-reports/crash-2026-12-23_{n}");
        write(dir.path(), &name("18.32.44-client.txt"), "x");
        let watch = CrashWatch::new(dir.path());
        assert_eq!(watch.report(), None);
        let new = write(dir.path(), &name("18.33.50-fml.txt"), "x");
        write(dir.path(), &name("18.33.51-client.txt.tmp"), "x");
        assert_eq!(watch.report(), Some(new));
    }

    #[test]
    fn a_game_that_ends_well_did_not_crash() {
        let dir = tempfile::tempdir().unwrap();
        let watch = CrashWatch::new(dir.path());
        let on_line = watch.following(Arc::new(|_, _: &str| {}));
        for line in LOG.lines() {
            on_line(ferrite_process::Stream::Stdout, line);
        }
        assert!(watch.record(1, status(0)).is_none());
        assert_eq!(error(watch.record(1, status(256))), "in the log");
        // A report is one of a crash whatever comes after.
        write(dir.path(), "crash-reports/crash-1.txt", REPORT);
        assert_eq!(error(watch.record(1, status(0))), "in the report");
    }

    #[test]
    fn no_window_is_a_crash_that_ends_well() {
        let dir = tempfile::tempdir().unwrap();
        let watch = CrashWatch::new(dir.path());
        let on_line = watch.following(Arc::new(|_, _: &str| {}));
        on_line(
            ferrite_process::Stream::Stdout,
            "GLFW error 65542: GLX: GLX extension not found.",
        );
        assert!(watch.record(1, status(0)).is_some());
    }

    #[test]
    fn the_last_crash_is_found_in_the_files() {
        let dir = tempfile::tempdir().unwrap();
        let dir = dir.path();
        assert!(last_record(dir).is_none());
        let log = write(dir, "logs/latest.log", LOG);
        assert_eq!(error(last_record(dir)), "in the log");
        fs::write(&log, format!("{LOG}[2] [Render thread/INFO]: Stopping!\n")).unwrap();
        assert!(last_record(dir).is_none());
        fs::write(&log, LOG).unwrap();
        // Written together: the report says more.
        let report = write(dir, "crash-reports/crash-1.txt", REPORT);
        assert_eq!(error(last_record(dir)), "in the report");
        // The log is of a later game.
        let hour_ago = SystemTime::now() - Duration::from_secs(3600);
        let file = fs::File::options().append(true).open(&report).unwrap();
        file.set_modified(hour_ago).unwrap();
        assert_eq!(error(last_record(dir)), "in the log");
        // The later game went well, or it was the one with the report.
        fs::write(&log, "[1] [main/INFO]: Stopping!\n").unwrap();
        assert_eq!(error(last_record(dir)), "in the report");
        fs::write(&log, format!("[1] saved to /x/crash-1.txt\n{LOG}")).unwrap();
        assert_eq!(error(last_record(dir)), "in the report");
        // Java crashed after that.
        let java = "#\n# Problematic frame:\n# C  [libx.so+0x1]\n";
        let java = write(dir, "hs_err_pid7.log", java);
        let record = last_record(dir).unwrap();
        assert_eq!(record.pid, Some(7));
        assert_eq!(record.failures[0].summary, "Java crashed in libx.so");
        let file = fs::File::options().append(true).open(&java).unwrap();
        file.set_modified(hour_ago).unwrap();
        assert_eq!(error(last_record(dir)), "in the report");
    }
}
