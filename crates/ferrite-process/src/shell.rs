//! Running a command line that the user typed, such as the one that builds
//! their mod.
//!
//! The shell of the system reads it, `sh` or Windows' `cmd`, so what works in
//! a terminal works here, `cd fabric && ./gradlew build` too. It has no input,
//! so a program that asks a question gets no answer and does not wait for one.

use std::borrow::Cow;
use std::io::{self, BufRead as _, BufReader, Read};
use std::path::Path;
use std::process::{Child, Command, ExitStatus, Stdio};
use std::sync::mpsc::{RecvTimeoutError, Sender, channel};
use std::time::{Duration, Instant};

use crate::text;

/// How often it is asked whether to go on.
const POLL: Duration = Duration::from_millis(100);
/// How long the output may be silent after the command has ended, before it
/// counts as over. A program that stays behind, like Gradle's daemon, can keep
/// it open for hours.
const SILENCE: Duration = Duration::from_millis(500);

/// How a command line ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Ended {
    Exited(ExitStatus),
    /// It was stopped, because `cancelled` said so.
    Cancelled,
}

/// Run `line` in `folder` and wait for it. What it writes, to its output and
/// to its errors, goes to `on_line` line by line.
///
/// With `cancelled`, it is asked now and then, and once it says yes, the
/// command and everything that it started ends. Without it, the command stays
/// with the terminal that this program runs in, whose Ctrl+C ends both.
pub fn run(
    line: &str,
    folder: &Path,
    cancelled: Option<&dyn Fn() -> bool>,
    on_line: &mut dyn FnMut(&str),
) -> io::Result<Ended> {
    let mut cmd = shell(line);
    cmd.current_dir(folder)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    #[cfg(unix)]
    if cancelled.is_some() {
        // So that all of it can be ended at once.
        std::os::unix::process::CommandExt::process_group(&mut cmd, 0);
    }
    let mut child = cmd.spawn()?;
    let (to, lines) = channel();
    if let Some(out) = child.stdout.take() {
        read_lines(out, to.clone());
    }
    if let Some(err) = child.stderr.take() {
        read_lines(err, to);
    }

    let mut ended: Option<(ExitStatus, Instant)> = None;
    loop {
        match lines.recv_timeout(POLL) {
            Ok(line) => {
                on_line(&line);
                if let Some((_, last)) = &mut ended {
                    *last = Instant::now();
                }
            }
            Err(RecvTimeoutError::Disconnected) => break,
            Err(RecvTimeoutError::Timeout) => {
                if ended.is_some_and(|(_, last)| last.elapsed() >= SILENCE) {
                    break;
                }
            }
        }
        if ended.is_none() {
            if cancelled.is_some_and(|c| c()) {
                end(&mut child);
                child.wait()?;
                return Ok(Ended::Cancelled);
            }
            ended = child.try_wait()?.map(|status| (status, Instant::now()));
        }
    }
    // It may have closed its output and go on.
    loop {
        if let Some(status) = child.try_wait()? {
            return Ok(Ended::Exited(status));
        }
        if cancelled.is_some_and(|c| c()) {
            end(&mut child);
            child.wait()?;
            return Ok(Ended::Cancelled);
        }
        std::thread::sleep(POLL);
    }
}

#[cfg(not(windows))]
fn shell(line: &str) -> Command {
    let mut cmd = crate::command::command("/bin/sh");
    cmd.arg("-c").arg(line);
    cmd
}

#[cfg(windows)]
fn shell(line: &str) -> Command {
    use std::os::windows::process::CommandExt as _;
    let mut cmd = crate::command::command("cmd.exe");
    // With /S, `cmd` takes off the outer quotes and no others, so the line
    // gets there as it is. /D leaves out what the registry has it run first.
    cmd.args(["/D", "/S", "/C"]);
    cmd.raw_arg(format!("\"{}\"", for_cmd(line)));
    cmd
}

/// `line` with the programs that it names as `./gradlew` named as Windows
/// wants them, `.\gradlew`. `cmd` reads what follows a `/` as an option, and
/// looks for `.`. So the same line builds a project on every system.
#[cfg_attr(not(windows), allow(dead_code))]
fn for_cmd(line: &str) -> Cow<'_, str> {
    let mut out = String::with_capacity(line.len());
    let mut begins = true;
    for word in line.split_inclusive(' ') {
        let is_program = begins && (word.starts_with("./") || word.starts_with("../"));
        match is_program {
            true => out.push_str(&word.replace('/', "\\")),
            false => out.push_str(word),
        }
        let word = word.trim_end();
        begins = match word {
            "" => begins,
            _ => matches!(word, "&&" | "||" | "&" | "|"),
        };
    }
    match out == line {
        true => Cow::Borrowed(line),
        false => Cow::Owned(out),
    }
}

fn read_lines(source: impl Read + Send + 'static, to: Sender<String>) {
    std::thread::spawn(move || {
        let mut reader = BufReader::new(source);
        let mut line = Vec::new();
        loop {
            line.clear();
            match reader.read_until(b'\n', &mut line) {
                Ok(0) | Err(_) => break,
                Ok(_) => {}
            }
            let text = text::decode(&line);
            let text = text.trim_end_matches(['\r', '\n']);
            // What a terminal would show in the end, where each of them is
            // written over the one before.
            let text = text.rsplit('\r').next().unwrap_or(text);
            if to.send(text.to_owned()).is_err() {
                break;
            }
        }
    });
}

/// End the shell with everything that it started.
fn end(child: &mut Child) {
    #[cfg(unix)]
    {
        let group = -(child.id() as libc::pid_t);
        // SAFETY: only sends signals. The group is the child's own, and its
        // number is not used again before the child was waited for.
        unsafe { libc::kill(group, libc::SIGTERM) };
        let asked = Instant::now();
        while asked.elapsed() < Duration::from_secs(2) {
            if !matches!(child.try_wait(), Ok(None)) {
                break;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        // What did not want to end, also when the shell itself has.
        // SAFETY: as above. A group lasts as long as something is in it, and
        // with nothing in it there is nobody to get the signal.
        unsafe { libc::kill(group, libc::SIGKILL) };
    }
    #[cfg(windows)]
    {
        let id = child.id().to_string();
        let mut all = crate::command::command("taskkill.exe");
        all.args(["/T", "/F", "/PID", &id]);
        let _ = all.stdout(Stdio::null()).stderr(Stdio::null()).status();
    }
    let _ = child.kill();
}

#[cfg(test)]
mod tests {
    use super::*;

    fn lines_of(line: &str, folder: &Path) -> (Ended, Vec<String>) {
        let mut lines = Vec::new();
        let ended = run(line, folder, None, &mut |l| lines.push(l.to_owned())).unwrap();
        (ended, lines)
    }

    fn code(ended: Ended) -> Option<i32> {
        match ended {
            Ended::Exited(status) => status.code(),
            Ended::Cancelled => None,
        }
    }

    #[test]
    fn a_line_runs_as_in_a_terminal() {
        let dir = tempfile::tempdir().unwrap();
        let folder = dir.path().join("with a space");
        std::fs::create_dir(&folder).unwrap();
        let (ended, lines) = lines_of("echo \"a  b\" && mkdir made && exit 3", &folder);
        assert_eq!(code(ended), Some(3));
        // `cmd` prints the quotes.
        assert_eq!(lines[0].trim().trim_matches('"'), "a  b");
        assert!(folder.join("made").is_dir());
    }

    #[test]
    fn programs_beside_the_project_have_one_name_on_every_system() {
        assert_eq!(for_cmd("./gradlew build"), ".\\gradlew build");
        assert_eq!(
            for_cmd("cd a/b &&  ../gradlew x -Pdir=./c && ./d/e"),
            "cd a/b &&  ..\\gradlew x -Pdir=./c && .\\d\\e"
        );
        assert!(matches!(for_cmd("mvn package"), Cow::Borrowed(_)));

        let dir = tempfile::tempdir().unwrap();
        #[cfg(unix)]
        crate::testing::write_script(&dir.path().join("gradlew"), "#!/bin/sh\necho \"got $1\"\n");
        #[cfg(windows)]
        std::fs::write(dir.path().join("gradlew.bat"), "@echo got %1\r\n").unwrap();
        let (ended, lines) = lines_of("./gradlew build", dir.path());
        assert_eq!((code(ended), lines), (Some(0), vec!["got build".into()]));
    }

    #[cfg(unix)]
    #[test]
    fn a_program_that_stays_behind_is_not_waited_for() {
        let dir = tempfile::tempdir().unwrap();
        let start = Instant::now();
        let (ended, lines) = lines_of("echo built; sleep 60 & exit 0", dir.path());
        assert_eq!((code(ended), lines), (Some(0), vec!["built".into()]));
        assert!(start.elapsed() < Duration::from_secs(30));
    }

    #[cfg(unix)]
    #[test]
    fn cancelling_ends_all_that_it_started() {
        let dir = tempfile::tempdir().unwrap();
        let started = std::cell::Cell::new(false);
        let mut ids = Vec::new();
        // One of them does not want to end.
        let line = "sh -c 'trap \"\" TERM; echo $$; sleep 60; sleep 60' & sleep 61 & echo $!; wait";
        let ended = run(line, dir.path(), Some(&|| started.get()), &mut |l| {
            ids.push(l.parse::<libc::pid_t>().unwrap());
            started.set(ids.len() == 2);
        });
        assert_eq!(ended.unwrap(), Ended::Cancelled);
        let gone = |id: libc::pid_t| {
            let stat = std::fs::read_to_string(format!("/proc/{id}/stat"));
            // SAFETY: signal 0 only asks.
            let there = unsafe { libc::kill(id, 0) } == 0;
            !there || stat.is_ok_and(|s| s.contains(") Z "))
        };
        let asked = Instant::now();
        while !ids.iter().all(|id| gone(*id)) {
            assert!(asked.elapsed() < Duration::from_secs(20), "{ids:?}");
            std::thread::sleep(Duration::from_millis(20));
        }
    }
}
