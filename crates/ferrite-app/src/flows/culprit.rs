//! Finding the mods behind a problem of a profile: starting the game again
//! and again with parts of the mods, in a copy of the game directory, until
//! the ones that cause it are known.
//!
//! [`run`] makes one start after another. A crash while the game starts is
//! noticed here, and so is one that the search is about when it comes back,
//! so a search for a crash at start needs nobody. For everything else the
//! player says whether the problem is there ([`Reply`]), while the game
//! runs or after it: the answer closes the game.
//!
//! The search is saved after every answer (see `ferrite_launcher`'s
//! `culprit` module). It can be paused at any time and goes on with the
//! start it was at.

use std::collections::BTreeSet;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use async_channel::Receiver;
use ferrite_accounts::auth::Session;
use ferrite_launcher::{
    AnsweredBy, Copied, CulpritAttempt, CulpritError, CulpritNext, CulpritOutcome, CulpritProblem,
    CulpritPurpose, CulpritSearch, CulpritStart, CulpritTrial, CulpritVerdict, Launcher,
    LauncherError, ModCheck, ModCheckReport, ModsChange, Prepared, Profile,
};
use ferrite_net::download::CancelToken;
use ferrite_process::crash::StartLog;
use ferrite_process::{GameProcess, LineHandler};

pub use ferrite_process::crash::Crash;

use crate::flows::play::{self, PlayError, PlayEvent, PlayTarget};

/// How often a running game is looked at.
const POLL: Duration = Duration::from_millis(200);
/// How long a game that wrote a crash report may take to close by itself.
/// NeoForge shows its errors in the game and stays open.
const CLOSING: Duration = Duration::from_secs(5);
/// A start that logs nothing for this long may hang; the player is asked.
const SILENT: Duration = Duration::from_secs(120);

/// What the player says.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Reply {
    /// The problem is there, is not there, or cannot be told.
    Answer(CulpritOutcome),
    /// Start the game again with the same mods.
    Again,
    /// Take back the answer before this one.
    Undo,
    /// Stop here, to go on another time.
    Pause,
}

/// Steering a search from outside.
#[derive(Debug, Clone)]
pub struct CulpritControl {
    /// Pauses the search, also while files are downloaded or copied.
    pub cancel: CancelToken,
    /// What the player says about the start with this number. About any
    /// other one it comes too late and is passed over.
    pub replies: Receiver<(usize, Reply)>,
}

/// What happens during a search, in order.
#[derive(Debug)]
pub enum CulpritEvent {
    /// Installing, and starting the game.
    Play(PlayEvent),
    /// A start begins.
    Start {
        /// From 1, over the whole search.
        number: usize,
        attempt: CulpritAttempt,
    },
    /// Bringing the copy of the game directory up to date.
    Copying(Copied),
    /// The player has to say what they saw. Sent when the game runs, if
    /// only the player can tell, and when it has closed without an answer.
    Ask {
        number: usize,
        running: bool,
        /// How the game crashed, if it did.
        crash: Option<Crash>,
    },
    /// The start has its answer, and it is saved.
    Answered(CulpritStart),
    /// The last answer was taken back.
    TakenBack(CulpritStart),
}

/// How [`run`] ended.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CulpritEnd {
    Done(CulpritVerdict),
    Paused,
}

#[derive(Debug, thiserror::Error)]
pub enum CulpritRunError {
    #[error("profile {0:?} has no search to go on with")]
    NoSearch(String),
    /// As for a launch in `strict` mode; the front end may run again with
    /// [`ModCheck::Off`].
    #[error("the mods check found {}; the game was not started", .0.summary())]
    ModCheckFailed(Box<ModCheckReport>),
    /// With all mods in, the loader refused to start. It says itself what
    /// is wrong, so there is nothing to search.
    #[error("the mod loader does not accept the mods together: {}", .0.summary)]
    Refused(Crash),
    #[error(transparent)]
    Launcher(#[from] LauncherError),
}

/// A search as a front end shows it while nothing runs.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CulpritState {
    pub search: CulpritSearch,
    /// What comes next, or how the mods changed since it began, so that
    /// it cannot go on.
    pub next: Result<CulpritNext, ModsChange>,
}

/// Read `MOD=DEP[,DEP...]`, a requirement the jars do not declare, for
/// [`CulpritOptions::needs`](ferrite_launcher::CulpritOptions::needs).
pub fn parse_needs(text: &str) -> Result<(String, Vec<String>), String> {
    let example = "expected MOD=DEP[,DEP...], for example mymod=cloth-config";
    let (one, needed) = text.split_once('=').ok_or(example)?;
    let needed: Vec<String> = needed
        .split(',')
        .map(|d| d.trim().to_owned())
        .filter(|d| !d.is_empty())
        .collect();
    if one.trim().is_empty() || needed.is_empty() {
        return Err(example.to_owned());
    }
    Ok((one.trim().to_owned(), needed))
}

/// The search of `profile`, if there is one.
pub fn state(
    launcher: &Launcher,
    profile: &Profile,
) -> Result<Option<CulpritState>, LauncherError> {
    let Some(search) = launcher.culprit_search(&profile.id)? else {
        return Ok(None);
    };
    if let Some(verdict) = search.verdict.clone() {
        let next = Ok(CulpritNext::Done(verdict));
        return Ok(Some(CulpritState { search, next }));
    }
    let next = match launcher.culprit_suspects(profile, &search) {
        Ok(suspects) => Ok(search.next(&suspects)),
        Err(LauncherError::Culprit(CulpritError::ModsChanged(change))) => Err(change),
        Err(e) => return Err(e),
    };
    Ok(Some(CulpritState { search, next }))
}

/// Take back the last answer of the search of `profile` while nothing
/// runs, also when the search is done.
pub fn undo(launcher: &Launcher, profile: &Profile) -> Result<Option<CulpritStart>, LauncherError> {
    let Some(mut search) = launcher.culprit_search(&profile.id)? else {
        return Ok(None);
    };
    let last = search.starts.pop();
    if last.is_some() {
        search.verdict = None;
        launcher.save_culprit_search(&profile.id, &search)?;
    }
    Ok(last)
}

/// Go on with the search of `profile` until it is done or paused.
/// `launcher` has the settings of the profile. `mod_check` is the mode of
/// the mods check before the first start.
pub fn run(
    launcher: &Launcher,
    profile: &Profile,
    session: &Session,
    mod_check: ModCheck,
    control: &CulpritControl,
    on_line: Arc<LineHandler>,
    on_event: &(dyn Fn(CulpritEvent) + Sync),
) -> Result<CulpritEnd, CulpritRunError> {
    let result = search(
        launcher, profile, session, mod_check, control, on_line, on_event,
    );
    match result {
        Err(CulpritRunError::Launcher(LauncherError::Cancelled)) => Ok(CulpritEnd::Paused),
        other => other,
    }
}

fn search(
    launcher: &Launcher,
    profile: &Profile,
    session: &Session,
    mod_check: ModCheck,
    control: &CulpritControl,
    on_line: Arc<LineHandler>,
    on_event: &(dyn Fn(CulpritEvent) + Sync),
) -> Result<CulpritEnd, CulpritRunError> {
    let mut search = launcher
        .culprit_search(&profile.id)?
        .ok_or_else(|| CulpritRunError::NoSearch(profile.name.clone()))?;
    if let Some(verdict) = search.verdict {
        return Ok(CulpritEnd::Done(verdict));
    }
    let play_event = |e| on_event(CulpritEvent::Play(e));
    let target = PlayTarget::profile(profile);
    let prepared = play::prepare(launcher, &target, &control.cancel, &play_event)?;
    if search.starts.is_empty() {
        play::check(launcher, &prepared, mod_check, &play_event).map_err(|e| match e {
            PlayError::ModCheckFailed(report) => CulpritRunError::ModCheckFailed(report),
            PlayError::Launcher(e) => e.into(),
        })?;
    }
    let suspects = launcher.culprit_suspects(profile, &search)?;
    let runner = Runner {
        launcher: launcher.for_culprit(profile, &search, &prepared),
        prepared,
        session,
        control,
        on_line,
        on_event,
    };
    loop {
        let attempt = match search.next(&suspects) {
            CulpritNext::Done(verdict) => {
                search.verdict = Some(verdict.clone());
                launcher.save_culprit_search(&profile.id, &search)?;
                launcher.delete_culprit_copy(&profile.id)?;
                return Ok(CulpritEnd::Done(verdict));
            }
            CulpritNext::Try(attempt) => attempt,
        };
        let number = search.starts.len() + 1;
        on_event(CulpritEvent::Start {
            number,
            attempt: attempt.clone(),
        });
        launcher.set_up_culprit_start(
            profile,
            &search,
            &attempt.mods,
            &control.cancel,
            &|copied| on_event(CulpritEvent::Copying(copied)),
        )?;
        match runner.start(number, &attempt, &search)? {
            Shown::Answer(outcome, by, crash) => {
                let start = CulpritStart {
                    trial: CulpritTrial {
                        mods: attempt.mods,
                        outcome,
                    },
                    by,
                    crash,
                };
                search.starts.push(start.clone());
                launcher.save_culprit_search(&profile.id, &search)?;
                on_event(CulpritEvent::Answered(start));
            }
            Shown::Undo => {
                if let Some(start) = search.starts.pop() {
                    launcher.save_culprit_search(&profile.id, &search)?;
                    on_event(CulpritEvent::TakenBack(start));
                }
            }
            Shown::Again => {}
            Shown::Pause => return Ok(CulpritEnd::Paused),
        }
    }
}

/// What came of one start.
enum Shown {
    Answer(CulpritOutcome, AnsweredBy, Option<Crash>),
    Again,
    Undo,
    Pause,
}

impl Shown {
    fn by_player(reply: Reply, crash: Option<Crash>) -> Self {
        match reply {
            Reply::Answer(outcome) => Shown::Answer(outcome, AnsweredBy::Player, crash),
            Reply::Again => Shown::Again,
            Reply::Undo => Shown::Undo,
            Reply::Pause => Shown::Pause,
        }
    }
}

/// How the game came to an end.
enum Ended {
    /// The player answered, or stopped the search, while it ran.
    Reply(Reply),
    /// It got to its title screen, in a search for a crash at start.
    Started,
    Crashed(Crash),
    /// Closed as if by the player.
    Closed,
}

/// Makes the starts of one search.
struct Runner<'a> {
    /// Starts the game in the copy.
    launcher: Launcher,
    prepared: Prepared,
    session: &'a Session,
    control: &'a CulpritControl,
    on_line: Arc<LineHandler>,
    on_event: &'a (dyn Fn(CulpritEvent) + Sync),
}

impl Runner<'_> {
    fn start(
        &self,
        number: usize,
        attempt: &CulpritAttempt,
        search: &CulpritSearch,
    ) -> Result<Shown, CulpritRunError> {
        let crash = match self.watch(number, search.problem)? {
            Ended::Reply(reply) => return Ok(Shown::by_player(reply, None)),
            Ended::Started => {
                return Ok(Shown::Answer(
                    CulpritOutcome::Gone,
                    AnsweredBy::Launcher,
                    None,
                ));
            }
            Ended::Closed => None,
            Ended::Crashed(crash) => Some(crash),
        };
        if let Some(crash) = &crash {
            if attempt.purpose == CulpritPurpose::Reproduce && crash.refused {
                return Err(CulpritRunError::Refused(crash.clone()));
            }
            if let Some(outcome) = judge(search, attempt.purpose, crash) {
                return Ok(Shown::Answer(
                    outcome,
                    AnsweredBy::Launcher,
                    Some(crash.clone()),
                ));
            }
        }
        (self.on_event)(CulpritEvent::Ask {
            number,
            running: false,
            crash: crash.clone(),
        });
        loop {
            if let Some(reply) = self.reply(number) {
                return Ok(Shown::by_player(reply, crash));
            }
            std::thread::sleep(POLL);
        }
    }

    /// What the player said about the start `number`, if anything.
    fn reply(&self, number: usize) -> Option<Reply> {
        if self.control.cancel.is_cancelled() {
            return Some(Reply::Pause);
        }
        while let Ok((about, reply)) = self.control.replies.try_recv() {
            if about == number || reply == Reply::Pause {
                return Some(reply);
            }
        }
        None
    }

    /// Run the game until it ends or its start is answered.
    fn watch(&self, number: usize, problem: CulpritProblem) -> Result<Ended, LauncherError> {
        let reports = self.launcher.game_dir().join("crash-reports");
        let old = report_files(&reports);
        let log = Arc::new(Mutex::new(StartLog::default()));
        let (lines, on_line) = (log.clone(), self.on_line.clone());
        let mut game = self.launcher.launch(
            &self.prepared,
            self.session,
            &|e| (self.on_event)(CulpritEvent::Play(PlayEvent::Launch(e))),
            Arc::new(move |stream, line: &str| {
                lines.lock().unwrap().line(line, Instant::now());
                on_line(stream, line);
            }),
        )?;
        (self.on_event)(CulpritEvent::Play(PlayEvent::Started {
            pid: game.id(),
            version: self.prepared.installed.version.id.clone(),
            player: self.session.name.clone(),
        }));
        let ask = || {
            (self.on_event)(CulpritEvent::Ask {
                number,
                running: true,
                crash: None,
            })
        };
        let watches_start = problem == CulpritProblem::StartCrash;
        let mut asked = !watches_start;
        if asked {
            ask();
        }
        // When the game wrote a crash report.
        let mut reported: Option<Instant> = None;
        loop {
            if let Some(reply) = self.reply(number) {
                stop(game)?;
                return Ok(Ended::Reply(reply));
            }
            let now = Instant::now();
            if game.try_wait()?.is_some() {
                break;
            }
            if reported.is_none() && new_report(&reports, &old).is_some() {
                reported = Some(now);
            }
            if let Some(since) = reported {
                if now.duration_since(since) >= CLOSING {
                    game.kill()?;
                    break;
                }
            } else if watches_start {
                let (settled, silent) = {
                    let log = log.lock().unwrap();
                    (log.settled(now), log.silent_for(SILENT, now))
                };
                if settled {
                    stop(game)?;
                    return Ok(Ended::Started);
                }
                if silent && !asked {
                    asked = true;
                    ask();
                }
            }
            std::thread::sleep(POLL);
        }
        // Also reads the rest of the log.
        let status = game.wait()?;
        let report = new_report(&reports, &old);
        if report.is_none() && status.success() {
            return Ok(Ended::Closed);
        }
        let text = report.and_then(|path| fs::read(path).ok());
        let text = text.map(|bytes| String::from_utf8_lossy(&bytes).into_owned());
        let log = log.lock().unwrap();
        Ok(Ended::Crashed(log.crash(status.code(), text.as_deref())))
    }
}

fn stop(mut game: GameProcess) -> Result<(), LauncherError> {
    game.kill()?;
    game.wait()?;
    Ok(())
}

/// What a crash says about the problem, when that is certain.
fn judge(search: &CulpritSearch, purpose: CulpritPurpose, crash: &Crash) -> Option<CulpritOutcome> {
    if purpose == CulpritPurpose::Reproduce {
        // Only the player knows whether a crash is what they mean.
        return (search.problem == CulpritProblem::StartCrash).then_some(CulpritOutcome::Happens);
    }
    if crash.refused {
        // The part of the mods does not go together, so the game did not
        // get as far as the problem.
        return Some(CulpritOutcome::Unclear);
    }
    search.known_crash(crash)
}

fn report_files(dir: &Path) -> BTreeSet<PathBuf> {
    fs::read_dir(dir)
        .into_iter()
        .flatten()
        .filter_map(|e| Some(e.ok()?.path()))
        .filter(|p| p.extension().is_some_and(|e| e == "txt"))
        .collect()
}

/// The newest report in `dir` that is not one of `old`; their names hold
/// the time.
fn new_report(dir: &Path, old: &BTreeSet<PathBuf>) -> Option<PathBuf> {
    report_files(dir).into_iter().rfind(|p| !old.contains(p))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn crash(mark: &str, refused: bool) -> Crash {
        Crash {
            summary: mark.to_owned(),
            marks: BTreeSet::from([mark.to_owned()]),
            refused,
        }
    }

    fn search(problem: &str, starts: &[(&str, &Crash)]) -> CulpritSearch {
        let starts: Vec<serde_json::Value> = starts
            .iter()
            .map(|(outcome, crash)| {
                serde_json::json!({
                    "mods": ["a.jar"], "outcome": outcome, "by": "player", "crash": crash,
                })
            })
            .collect();
        serde_json::from_value(serde_json::json!({
            "schema": 1, "problem": problem, "world": null, "started": 0, "jars": [],
            "starts": starts,
        }))
        .unwrap()
    }

    #[test]
    fn a_crash_answers_only_when_it_is_certain() {
        use CulpritOutcome::{Gone, Happens, Unclear};
        use CulpritPurpose::{Narrow, Reproduce};
        let (a, b) = (crash("a", false), crash("b", false));
        // With all mods in, any crash at start is the one looked for; what
        // else a player looks for only the player knows.
        assert_eq!(
            judge(&search("start_crash", &[]), Reproduce, &a),
            Some(Happens)
        );
        assert_eq!(judge(&search("other", &[]), Reproduce, &a), None);
        for problem in ["start_crash", "other"] {
            let s = search(problem, &[("happens", &a)]);
            assert_eq!(judge(&s, Narrow, &a), Some(Happens));
            assert_eq!(judge(&s, Narrow, &b), None);
            assert_eq!(judge(&s, Narrow, &crash("a", true)), Some(Unclear));
            // The player is asked about each crash once.
            for (outcome, expected) in [("happens", Happens), ("gone", Gone), ("unclear", Unclear)]
            {
                let s = search(problem, &[("happens", &a), (outcome, &b)]);
                assert_eq!(judge(&s, Narrow, &b), Some(expected));
            }
        }
        // Two reasons at once, one of them the problem.
        let mut both = a.clone();
        both.marks.extend(b.marks.clone());
        let s = search("start_crash", &[("happens", &a), ("unclear", &b)]);
        assert_eq!(judge(&s, Narrow, &both), Some(Happens));
        // A problem that is no crash.
        assert_eq!(judge(&search("other", &[]), Narrow, &a), None);
    }

    #[test]
    fn needs_are_a_mod_and_a_list() {
        let ok = parse_needs(" mymod = cloth-config, library.jar ,").unwrap();
        assert_eq!(
            ok,
            (
                "mymod".to_owned(),
                vec!["cloth-config".to_owned(), "library.jar".to_owned()]
            )
        );
        for wrong in ["mymod", "=a", "mymod=", "mymod= ,"] {
            assert!(parse_needs(wrong).is_err(), "{wrong}");
        }
    }

    #[test]
    fn only_a_new_report_counts() {
        let dir = tempfile::tempdir().unwrap();
        let write = |name: &str| fs::write(dir.path().join(name), "x").unwrap();
        assert_eq!(new_report(&dir.path().join("none"), &BTreeSet::new()), None);
        write("crash-2026-12-23_18.32.44-client.txt");
        let old = report_files(dir.path());
        assert_eq!(new_report(dir.path(), &old), None);
        write("crash-2026-12-23_18.33.50-fml.txt");
        write("crash-2026-12-23_18.33.51-client.txt.tmp");
        let new = new_report(dir.path(), &old).unwrap();
        assert!(new.ends_with("crash-2026-12-23_18.33.50-fml.txt"));
    }
}
