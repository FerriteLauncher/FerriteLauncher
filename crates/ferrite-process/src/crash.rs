//! What a start of the game that went wrong leaves behind: a crash report,
//! or the end of the log.
//!
//! [`Crash`] holds what tells one crash from another, so that two starts
//! can be compared ([`Crash::same_as`]). [`StartLog`] follows the log of a
//! game that is starting: whether it got through loading, and what the
//! mod loader refused. [`Failure`] is what the text says about the cause:
//! the mods it names, the kind of error, and whose code was running.
//!
//! Reads text only; finding the report file is up to the caller.

use std::collections::{BTreeSet, VecDeque};
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};

mod clues;
pub use clues::{Failure, FailureKind, Frame, NamedMod, frames_of_java_crash};

/// Lines of the log kept for reading a crash.
const KEPT_LINES: usize = 3000;
/// Longest summary; an exception's message can hold whole files.
const MAX_SUMMARY: usize = 300;
/// How many of the program's own frames tell where an exception came from.
const FRAMES: usize = 2;
/// The game has settled when nothing was logged for this long after the
/// last sign that it finished loading...
const QUIET: Duration = Duration::from_secs(10);
/// ...or this long after that sign, if it keeps logging.
const SETTLED: Duration = Duration::from_secs(60);

/// One crash of the game.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Crash {
    /// The exception that caused it, or the best there is, in one line.
    pub summary: String,
    /// Where each exception behind it came from, without what changes
    /// from start to start (messages, generated names).
    pub marks: BTreeSet<String>,
    /// The mod loader refused the set of mods before the game started.
    #[serde(default)]
    pub refused: bool,
}

impl Crash {
    /// Whether both have a cause in common.
    pub fn same_as(&self, other: &Crash) -> bool {
        !self.marks.is_disjoint(&other.marks)
    }

    /// Read a file from `crash-reports`.
    pub fn from_report(text: &str) -> Crash {
        let lines: Vec<&str> = text.lines().collect();
        let mut out = Crash::default();
        // NeoForge lists each mod that failed, with its own exception; the
        // exception at the top says only that there are some.
        for (i, line) in lines.iter().enumerate() {
            let Some(header) = line.trim().strip_prefix("Exception message: ") else {
                continue;
            };
            if is_exception(header) {
                let end = lines[i + 1..]
                    .iter()
                    .position(|l| l.starts_with("-- "))
                    .map_or(lines.len(), |n| i + 1 + n);
                out.add(header, &lines[i + 1..end]);
            } else if let Some(message) = lines[..i]
                .iter()
                .rev()
                .take_while(|l| !l.starts_with("-- "))
                .find_map(|l| l.trim().strip_prefix("Failure message: "))
            {
                out.add(message, &[]);
            }
        }
        if out.marks.is_empty() {
            let end = lines
                .iter()
                .position(|l| l.starts_with("A detailed walkthrough of the error"))
                .unwrap_or(lines.len());
            if let Some((header, frames)) = root_cause(&lines[..end]) {
                out.add(header, frames);
            }
        }
        if out.marks.is_empty() {
            let description = lines
                .iter()
                .find_map(|l| l.strip_prefix("Description: "))
                .unwrap_or("the game wrote a crash report");
            out.add(description, &[]);
        }
        out
    }

    fn add(&mut self, header: &str, frames: &[&str]) {
        if self.summary.is_empty() {
            self.summary = shorten(header);
        }
        let class = header.split(':').next().unwrap_or(header).trim();
        let own: Vec<String> = frames
            .iter()
            .map(|l| l.trim_start())
            // A message can go on for some lines.
            .skip_while(|l| !l.starts_with("at "))
            .map_while(|l| l.strip_prefix("at "))
            .filter_map(frame)
            .filter(|f| !is_jdk(f))
            .take(FRAMES)
            .collect();
        self.marks.insert(if own.is_empty() {
            shorten(header)
        } else {
            format!("{class} at {}", own.join(", "))
        });
    }
}

fn shorten(text: &str) -> String {
    match text.char_indices().nth(MAX_SUMMARY) {
        Some((end, _)) => format!("{}...", &text[..end]),
        None => text.to_owned(),
    }
}

/// Whether `text` begins with the class of an exception.
fn is_exception(text: &str) -> bool {
    let class = text.split([':', ' ']).next().unwrap_or_default();
    let name = class.rsplit(['.', '$']).next().unwrap_or_default();
    class.contains('.')
        && class
            .chars()
            .all(|c| c.is_alphanumeric() || matches!(c, '.' | '$' | '_'))
        && ["Exception", "Error", "Throwable", "Failure"]
            .iter()
            .any(|end| name.ends_with(end))
}

/// The innermost cause of the last exception in `lines`, with the lines
/// after it.
fn root_cause<'a, 'b>(lines: &'b [&'a str]) -> Option<(&'a str, &'b [&'a str])> {
    let mut found = None;
    for (i, line) in lines.iter().enumerate() {
        // Causes of suppressed exceptions are indented.
        let header = line
            .strip_prefix("Caused by: ")
            .or_else(|| {
                let rest = line.strip_prefix("Exception in thread \"")?;
                rest.split_once("\" ").map(|(_, header)| header)
            })
            .unwrap_or(line);
        if is_exception(header) {
            found = Some((header, &lines[i + 1..]));
        }
    }
    found
}

/// The method and line of a stack trace line (without its `at `), as the
/// loaders write them: `knot//a.b.C.d(C.java:1)`,
/// `TRANSFORMER/mod@1.0/a.b.C.d(C.java:1) ~[mod.jar:?] {re:mixin}`.
fn frame(text: &str) -> Option<String> {
    let (method, rest) = text.split_once('(')?;
    let (place, _) = rest.split_once(')')?;
    let method = method.rsplit('/').next().unwrap_or(method);
    // Mixin numbers the methods it adds anew at each start:
    // `handler$zza000$mod$name`.
    let method: Vec<&str> = method.split('$').filter(|p| !is_generated(p)).collect();
    Some(format!("{}({place})", method.join("$")))
}

/// Whether a part of a method's name is a number from Mixin (`zza000`).
fn is_generated(part: &str) -> bool {
    let b = part.as_bytes();
    b.len() == 6
        && b[..3].iter().all(u8::is_ascii_lowercase)
        && b[3..].iter().all(u8::is_ascii_digit)
}

fn is_jdk(frame: &str) -> bool {
    ["java.", "javax.", "jdk.", "sun.", "com.sun."]
        .iter()
        .any(|p| frame.starts_with(p))
}

/// Texts with which the loaders refuse a set of mods. (Fabric's own
/// heading is translated; the names of its exceptions are not.)
const REFUSALS: [&str; 5] = [
    "Mod resolution failed",
    "ModResolutionException",
    "Missing or unsupported mandatory dependencies",
    "Unsupported installed optional dependencies",
    "Incompatibilities between mods:",
];

/// The log of a game that is starting.
#[derive(Debug, Default)]
pub struct StartLog {
    lines: VecDeque<String>,
    refused: bool,
    /// When the last sign of finished loading was logged.
    loaded: Option<Instant>,
    last: Option<Instant>,
}

impl StartLog {
    /// Take in a line that was logged at `now`.
    pub fn line(&mut self, line: &str, now: Instant) {
        if self.lines.len() == KEPT_LINES {
            self.lines.pop_front();
        }
        self.last = Some(now);
        self.refused |= REFUSALS.iter().any(|r| line.contains(r));
        if is_loaded_sign(line) {
            self.loaded = Some(now);
        }
        self.lines.push_back(line.to_owned());
    }

    /// Whether the game got through loading and has settled since, so that
    /// it stands at its title screen.
    pub fn settled(&self, now: Instant) -> bool {
        let since = |t: Option<Instant>| t.map(|t| now.saturating_duration_since(t));
        match (since(self.loaded), since(self.last)) {
            (Some(loaded), Some(last)) => last >= QUIET || loaded >= SETTLED,
            _ => false,
        }
    }

    /// Whether the game got through loading.
    pub fn loaded(&self) -> bool {
        self.loaded.is_some()
    }

    /// Whether nothing was logged for `time`, though loading has not
    /// finished: the game may hang.
    pub fn silent_for(&self, time: Duration, now: Instant) -> bool {
        self.loaded.is_none()
            && self
                .last
                .is_some_and(|last| now.saturating_duration_since(last) >= time)
    }

    /// The mod loader refused the mods.
    pub fn refused(&self) -> bool {
        self.refused
    }

    /// The crash of a game that stopped with `code` (`None`: killed),
    /// having written `report`.
    pub fn crash(&self, code: Option<i32>, report: Option<&str>) -> Crash {
        let mut crash = match report {
            Some(text) => Crash::from_report(text),
            None => self.read_log(code),
        };
        crash.refused = self.refused;
        crash
    }

    /// What the game that stopped, having written `report`, says about why.
    /// Empty when nothing in it is certain to be what ended the game.
    pub fn failures(&self, report: Option<&str>) -> Vec<Failure> {
        let of_report = report.map(clues::of_report).unwrap_or_default();
        if !of_report.is_empty() {
            return of_report;
        }
        let lines: Vec<&str> = self.lines.iter().map(String::as_str).collect();
        clues::of_log(&lines, self.loaded()).into_iter().collect()
    }

    fn read_log(&self, code: Option<i32>) -> Crash {
        let lines: Vec<&str> = self.lines.iter().map(String::as_str).collect();
        let mut out = Crash::default();
        // The Java itself crashed, usually in a graphics driver.
        let native = lines
            .iter()
            .position(|l| l.starts_with("# Problematic frame:"))
            .and_then(|i| lines.get(i + 1));
        if let Some(line) = native {
            let line = line.trim_start_matches('#').trim();
            // Without the address inside the library.
            let library = line.split("+0x").next().unwrap_or(line);
            out.summary = shorten(&format!("Java crashed in {line}"));
            out.marks.insert(format!("Java crashed in {library}"));
        } else if let Some((header, frames)) = root_cause(&lines) {
            out.add(header, frames);
        } else {
            out.add(
                &match code {
                    Some(code) => format!("the game stopped with exit code {code}"),
                    None => "the game was stopped by the system".to_owned(),
                },
                &[],
            );
        }
        out
    }
}

/// Lines the game logs when it has loaded its resources, right before the
/// title screen: the sound engine (started or not) and each texture atlas.
fn is_loaded_sign(line: &str) -> bool {
    line.contains("Sound engine started")
        || line.contains("Error starting SoundSystem")
        || (line.contains("Created: ") && line.contains("textures/atlas/"))
}

#[cfg(test)]
mod tests;
