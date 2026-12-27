//! The logs that the games of a folder left there: what the game wrote to
//! `logs`, also the compressed ones of earlier games, its crash reports, and
//! the files Java writes when it crashes itself.

use std::fs::{self, File};
use std::io::{self, BufReader, Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::sync::OnceLock;
use std::time::{Duration, SystemTime};

use flate2::read::MultiGzDecoder;
use regex::Regex;

use super::{LogBuffer, LogStream};
use crate::jobs::CancelToken;

/// How often a log that the game may still write is looked at.
const LOOK_AGAIN: Duration = Duration::from_millis(500);
/// A line that is still longer than this is cut.
const LONGEST: usize = 1 << 20;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LogKind {
    /// The log of a game.
    Game,
    /// Another log beside it, such as NeoForge's debug.log.
    Other,
    CrashReport,
    /// What Java wrote when it crashed itself.
    JavaCrash,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LogFile {
    pub path: PathBuf,
    pub kind: LogKind,
    /// When the game started, or crashed, by the clock of the computer:
    /// `2026-12-26 21:04`. Only the day if no more is known, and `None`
    /// when not even that is.
    pub time: Option<String>,
    /// When it was last written to.
    pub written: SystemTime,
}

impl LogFile {
    pub fn name(&self) -> String {
        let name = self.path.file_name().unwrap_or_default();
        name.to_string_lossy().into_owned()
    }

    /// Whether this is the log of the running or the last game, which the
    /// next game replaces.
    pub fn is_latest(&self) -> bool {
        self.kind == LogKind::Game && self.name() == "latest.log"
    }
}

/// The logs in `game_dir`, the newest first. Reads the beginning of each.
pub fn log_files(game_dir: &Path) -> Vec<LogFile> {
    let logs = files(game_dir.join("logs"), |name| {
        let log = name.ends_with(".log") || name.ends_with(".log.gz");
        let game = name == "latest.log" || dated(name).is_some_and(|(at, ..)| at == 0);
        log.then_some(if game { LogKind::Game } else { LogKind::Other })
    });
    let reports = files(game_dir.join("crash-reports"), |name| {
        name.ends_with(".txt").then_some(LogKind::CrashReport)
    });
    let java = files(game_dir.to_owned(), |name| {
        let crash = name.starts_with("hs_err_pid") && name.ends_with(".log");
        crash.then_some(LogKind::JavaCrash)
    });
    let mut found: Vec<_> = logs.chain(reports).chain(java).collect();
    found.sort_by_cached_key(|f| {
        // What a game wrote beside its log comes after it.
        let game = f.kind == LogKind::Game;
        std::cmp::Reverse((f.time.clone(), game, f.written, f.name()))
    });
    found
}

fn files(
    folder: PathBuf,
    kind_of: impl Fn(&str) -> Option<LogKind>,
) -> impl Iterator<Item = LogFile> {
    let entries = fs::read_dir(folder).into_iter().flatten().flatten();
    entries.filter_map(move |entry| {
        let name = entry.file_name();
        let name = name.to_str()?;
        let kind = kind_of(name)?;
        let path = entry.path();
        // Of what a link leads to.
        let about = fs::metadata(&path).ok().filter(|m| m.is_file())?;
        let written = about.modified().unwrap_or(SystemTime::UNIX_EPOCH);
        Some(LogFile {
            time: time_of(&path, name, kind, written),
            path,
            kind,
            written,
        })
    })
}

/// The day in a file's name, where it is, and the time behind it.
fn dated(name: &str) -> Option<(usize, String, Option<String>)> {
    static DATED: OnceLock<Regex> = OnceLock::new();
    let dated = DATED.get_or_init(|| {
        Regex::new(r"(\d{4}-\d\d-\d\d)(?:_(\d\d)\.(\d\d)\.\d\d)?").expect("a valid pattern")
    });
    let found = dated.captures(name)?;
    let day = found.get(1)?;
    let time = found.get(2).zip(found.get(3));
    let time = time.map(|(h, m)| format!("{}:{}", h.as_str(), m.as_str()));
    Some((day.start(), day.as_str().to_owned(), time))
}

fn time_of(path: &Path, name: &str, kind: LogKind, written: SystemTime) -> Option<String> {
    let since = written.duration_since(SystemTime::UNIX_EPOCH).ok();
    let written = since
        .and_then(|t| i64::try_from(t.as_millis()).ok())
        .and_then(ferrite_process::local_time::day_and_time);
    if let LogKind::JavaCrash = kind {
        return written.map(|(day, time)| format!("{day} {time}"));
    }
    let start = || match kind {
        LogKind::Game | LogKind::Other => first_time(path),
        _ => None,
    };
    if let Some((_, day, time)) = dated(name) {
        // An old log is compressed when the next game starts, so when it was
        // written tells nothing.
        return Some(match time.or_else(start) {
            Some(time) => format!("{day} {time}"),
            None => day,
        });
    }
    let (day, end) = written?;
    // It may have started the day before.
    let time = start().filter(|start| *start <= end).unwrap_or(end);
    Some(format!("{day} {time}"))
}

/// The hour and minute of the first line of a log.
fn first_time(path: &Path) -> Option<String> {
    static TIME: OnceLock<Regex> = OnceLock::new();
    let time = TIME.get_or_init(|| Regex::new(r"\b(\d\d:\d\d):\d\d\b").expect("a valid pattern"));
    let mut start = Vec::new();
    let mut reader = open(path).ok()?.0.take(4096);
    // What is there of a damaged file is enough.
    reader.read_to_end(&mut start).ok();
    let start = String::from_utf8_lossy(&start);
    Some(time.captures(&start)?.get(1)?.as_str().to_owned())
}

/// The text of a log, and whether it was compressed.
fn open(path: &Path) -> io::Result<(Box<dyn Read>, bool)> {
    let mut file = File::open(path)?;
    let mut start = Vec::new();
    Read::by_ref(&mut file).take(2).read_to_end(&mut start)?;
    file.rewind()?;
    Ok(if start == [0x1f, 0x8b] {
        (Box::new(MultiGzDecoder::new(BufReader::new(file))), true)
    } else {
        (Box::new(file), false)
    })
}

/// Put the lines of the file `path` in `log`. With `follow`, go on with those
/// that are added to it later, until `stop` or until another file has its
/// place. Calls `more` when there are more lines.
pub fn read(
    path: &Path,
    follow: bool,
    log: &LogBuffer,
    stop: &CancelToken,
    more: &dyn Fn(),
) -> io::Result<()> {
    let mut lines = Lines {
        log,
        rest: Vec::new(),
    };
    let (text, compressed) = open(path)?;
    let read = lines.read(text, stop, more);
    if read.is_err() || compressed || !follow {
        lines.end();
        more();
        return read.map(drop);
    }
    let mut at = read?;
    while !stop.is_cancelled() {
        std::thread::sleep(LOOK_AGAIN);
        // It is not kept open: Windows would not let the next game replace it.
        let size = match fs::metadata(path) {
            Ok(about) => about.len(),
            Err(_) => 0,
        };
        if size > at {
            let mut file = File::open(path)?;
            file.seek(SeekFrom::Start(at))?;
            at += lines.read(file, stop, more)?;
        } else {
            // It does not end in the middle of a line.
            if lines.end() {
                more();
            }
            if size < at {
                break;
            }
        }
    }
    Ok(())
}

struct Lines<'a> {
    log: &'a LogBuffer,
    /// The line that has not ended yet.
    rest: Vec<u8>,
}

impl Lines<'_> {
    /// Returns how many bytes there were.
    fn read(
        &mut self,
        mut text: impl Read,
        stop: &CancelToken,
        more: &dyn Fn(),
    ) -> io::Result<u64> {
        let (mut buffer, mut size) = (vec![0; 64 << 10], 0);
        while !stop.is_cancelled() {
            let n = match text.read(&mut buffer) {
                Ok(0) => break,
                Ok(n) => n,
                Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
                Err(e) => return Err(e),
            };
            size += n as u64;
            for part in buffer[..n].split_inclusive(|b| *b == b'\n') {
                self.rest.extend(part);
                if part.ends_with(b"\n") || self.rest.len() > LONGEST {
                    self.push();
                }
            }
            more();
        }
        Ok(size)
    }

    /// Whether there was a line that had not ended.
    fn end(&mut self) -> bool {
        let unfinished = !self.rest.is_empty();
        if unfinished {
            self.push();
        }
        unfinished
    }

    fn push(&mut self) {
        let line = self.rest.strip_suffix(b"\n").unwrap_or(&self.rest);
        let line = line.strip_suffix(b"\r").unwrap_or(line);
        self.log.push(LogStream::Stdout, decode(line));
        self.rest.clear();
    }
}

fn decode(line: &[u8]) -> String {
    match std::str::from_utf8(line) {
        Ok(line) => line.to_owned(),
        Err(_) => decode_other(line).unwrap_or_else(|| String::from_utf8_lossy(line).into_owned()),
    }
}

/// Before Java 18, the game writes its logs in the code page of Windows, such
/// as Shift JIS.
#[cfg(windows)]
fn decode_other(line: &[u8]) -> Option<String> {
    use windows_sys::Win32::Globalization::{CP_ACP, MultiByteToWideChar};
    let size = i32::try_from(line.len()).ok()?;
    let convert = |to: &mut [u16]| {
        // SAFETY: both pointers are valid for the sizes given with them. With
        // no room for the text, only its size is returned.
        let n = unsafe {
            MultiByteToWideChar(
                CP_ACP,
                0,
                line.as_ptr(),
                size,
                to.as_mut_ptr(),
                to.len() as i32,
            )
        };
        usize::try_from(n).ok().filter(|n| *n > 0)
    };
    let mut wide = vec![0; convert(&mut [])?];
    convert(&mut wide)?;
    Some(String::from_utf16_lossy(&wide))
}

#[cfg(not(windows))]
fn decode_other(_: &[u8]) -> Option<String> {
    None
}

#[cfg(test)]
mod tests {
    use std::io::Write;

    use flate2::Compression;
    use flate2::write::GzEncoder;

    use super::*;

    fn write(dir: &Path, name: &str, text: &[u8]) -> PathBuf {
        let path = dir.join(name);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(&path, text).unwrap();
        path
    }

    fn compressed(text: &str) -> Vec<u8> {
        let mut gz = GzEncoder::new(Vec::new(), Compression::default());
        gz.write_all(text.as_bytes()).unwrap();
        gz.finish().unwrap()
    }

    #[test]
    fn lists_the_newest_first() {
        let dir = tempfile::tempdir().unwrap();
        let dir = dir.path();
        assert_eq!(log_files(dir), []);
        let line = |time: &str| format!("[{time}] [main/INFO]: Loading\n[23:59:59] later\n");
        for (name, time) in [
            ("2026-12-25-1.log.gz", "20:15:00"),
            ("2026-12-26-1.log.gz", "09:30:10"),
            ("2026-12-26-2.log.gz", "21:04:33"),
        ] {
            write(dir, &format!("logs/{name}"), &compressed(&line(time)));
        }
        // What NeoForge writes at the start of a line.
        let neoforge = "[26Dec2026 10:20:30.123] [main/INFO] [mojang/Launcher]: Go\n";
        write(dir, "logs/2026-12-26-3.log", neoforge.as_bytes());
        write(dir, "logs/2026-12-24-1.log.gz", b"damaged");
        write(dir, "logs/latest.log", b"[00:00:00] [main/INFO]: Loading\n");
        write(dir, "logs/debug.log", b"nothing that looks like a time");
        write(dir, "logs/telemetry/2026-12-26-1.json", b"{}");
        write(dir, "logs/notes.txt", b"");
        write(
            dir,
            "crash-reports/crash-2026-12-26_21.30.05-client.txt",
            b"",
        );
        write(dir, "hs_err_pid123.log", b"");
        write(dir, "options.txt", b"");

        let found = log_files(dir);
        let today = ferrite_process::local_time::day_and_time(
            SystemTime::now()
                .duration_since(SystemTime::UNIX_EPOCH)
                .unwrap()
                .as_millis() as i64,
        );
        let (today, _) = today.unwrap();
        // Written just now, all of them.
        let (new, old) = found.split_at(3);
        let latest = new.iter().find(|f| f.is_latest()).unwrap();
        assert_eq!(latest.time, Some(format!("{today} 00:00")));
        assert!(
            new.iter()
                .all(|f| f.time.as_ref().unwrap().starts_with(&today))
        );
        assert_eq!(
            [LogKind::Other, LogKind::JavaCrash]
                .map(|k| new.iter().filter(|f| f.kind == k).count()),
            [1, 1]
        );
        let old: Vec<_> = old
            .iter()
            .map(|f| (f.kind, f.time.as_deref().unwrap()))
            .collect();
        assert_eq!(
            old,
            [
                (LogKind::CrashReport, "2026-12-26 21:30"),
                (LogKind::Game, "2026-12-26 21:04"),
                (LogKind::Game, "2026-12-26 10:20"),
                (LogKind::Game, "2026-12-26 09:30"),
                (LogKind::Game, "2026-12-25 20:15"),
                (LogKind::Game, "2026-12-24"),
            ]
        );
    }

    #[test]
    fn reads_compressed_and_plain_files() {
        let dir = tempfile::tempdir().unwrap();
        let text = "one\r\n\n三つ目\nno line feed";
        let gz = compressed(text);
        let read_all = |content: &[u8]| {
            let path = write(dir.path(), "a.log", content);
            let log = LogBuffer::default();
            let result = read(&path, false, &log, &CancelToken::new(), &|| ());
            (log.text(usize::MAX).0, result.is_ok())
        };
        let expected = "one\n\n三つ目\nno line feed\n".to_owned();
        assert_eq!(read_all(text.as_bytes()), (expected.clone(), true));
        assert_eq!(read_all(&gz), (expected.clone(), true));
        // Two of them in one file are one text.
        let twice = read_all(&[gz.clone(), gz].concat()).0;
        assert_eq!(twice, format!("one\n\n三つ目\nno line feed{expected}"));
        assert_eq!(read_all(b""), (String::new(), true));
        // The computer went off while it was written.
        let long = compressed(
            &(0..100_000)
                .map(|i| format!("line {i}\n"))
                .collect::<String>(),
        );
        let (part, complete) = read_all(&long[..long.len() / 2]);
        assert!(!complete && part.starts_with("line 0\nline 1\n") && part.len() > 100_000);

        let missing = dir.path().join("missing.log");
        let log = LogBuffer::default();
        assert!(read(&missing, true, &log, &CancelToken::new(), &|| ()).is_err());
    }

    #[test]
    fn follows_a_log_until_the_next_game() {
        let dir = tempfile::tempdir().unwrap();
        let path = write(dir.path(), "latest.log", b"one\ntw");
        let (log, stop) = (LogBuffer::default(), CancelToken::new());
        let wait_for = |lines: u64| {
            let start = std::time::Instant::now();
            while log.lines() < lines {
                assert!(start.elapsed() < Duration::from_secs(20));
                std::thread::sleep(Duration::from_millis(5));
            }
        };
        std::thread::scope(|scope| {
            let reader = scope.spawn(|| read(&path, true, &log, &stop, &|| ()));
            wait_for(1);
            let mut file = File::options().append(true).open(&path).unwrap();
            file.write_all(b"o\nthree\n").unwrap();
            wait_for(3);
            fs::write(&path, b"new").unwrap();
            reader.join().unwrap().unwrap();
        });
        assert_eq!(log.text(usize::MAX).0, "one\ntwo\nthree\n");

        std::thread::scope(|scope| {
            let reader = scope.spawn(|| read(&path, true, &log, &stop, &|| ()));
            wait_for(4);
            stop.cancel();
            reader.join().unwrap().unwrap();
        });
    }
}
