//! Installing and playing a profile as jobs, and the Log tab: progress,
//! the mods check, and the game's console.

use std::sync::Arc;

use ferrite_app::flows::mod_projects::Builds;
use ferrite_app::flows::play::{self, PlayControl, PlayError, PlayEvent, PlayTarget};
use ferrite_app::flows::session::{self, SessionError};
use ferrite_app::jobs::CancelToken;
use ferrite_app::progress::{NoteLevel, note};
use ferrite_app::{Hint, LogStream, Problem};
use ferrite_launcher::{
    ModCheck, ModCheckReport, ModProblem, PackRuns, Profile, QuickPlay, Severity,
};
use gpui::{App, Entity};
use gpui_kit_assets::IconName;

use super::mod_project::{build_problem, fold_build};
use super::multiplayer_tab::shown_name;
use crate::models::jobs::{Destination, Job, JobKind, JobSpec, JobState, JobsModel, Reporter};
use crate::state::AppState;
use crate::strings as s;

/// What a play job reports.
pub enum PlayMsg {
    Event(PlayEvent),
    Line(LogStream, String),
}

enum PlayFailure {
    Session(SessionError),
    Play(PlayError),
}

/// Install (if needed) and start `profile`, as a job, and go straight to
/// `destination` if there is one. `mod_check` replaces the profile's mode for
/// this launch (`Off` starts anyway). `builds` says whether mods from projects
/// that changed are built first.
pub fn start_play(
    profile: &Profile,
    mod_check: Option<ModCheck>,
    builds: Builds,
    destination: Option<Destination>,
    cx: &mut App,
) -> Entity<Job> {
    let services = AppState::services(cx);
    let profile = profile.clone();
    let stop = CancelToken::new();
    let spec = JobSpec {
        kind: JobKind::Play,
        title: match &destination {
            Some(Destination::Server(server)) => s::job_join(&profile.name, &shown_name(server)),
            Some(Destination::World(world)) => s::job_open_world(&profile.name, &world.name),
            None => s::job_play(&profile.name),
        },
        profile: Some(profile.id.clone()),
        stop: Some(stop.clone()),
    };
    let quick_play = destination.as_ref().map(|d| match d {
        Destination::Server(server) => QuickPlay::Multiplayer(server.address.clone()),
        Destination::World(world) => QuickPlay::Singleplayer(world.folder.clone()),
    });
    let jobs = AppState::jobs(cx);
    let job = jobs.update(cx, |jobs: &mut JobsModel, cx| {
        jobs.start(
            spec,
            move |r: &Reporter<PlayMsg>| -> Result<play::Exit, PlayFailure> {
                let launcher = services.launcher_into(&profile, quick_play);
                // The account first, so a bad one fails before downloads.
                let session = session::resolve(&launcher, None, profile.account.as_deref())
                    .map_err(PlayFailure::Session)?;
                let mode = mod_check.unwrap_or(profile.mod_check);
                let control = PlayControl {
                    cancel: r.cancel.clone(),
                    stop,
                };
                let lines = r.clone();
                let on_line = Arc::new(move |stream, line: &str| {
                    lines.emit({
                        let (stream, line) = LogStream::line(stream, line);
                        PlayMsg::Line(stream, line)
                    })
                });
                play::run(
                    &launcher,
                    &PlayTarget::profile(&profile),
                    &session,
                    mode,
                    builds,
                    &control,
                    on_line,
                    &|e| r.emit(PlayMsg::Event(e)),
                )
                .map_err(PlayFailure::Play)
            },
            |job: &mut Job, msg: PlayMsg| {
                // For Discord, which tells of the game that is played.
                if let PlayMsg::Event(PlayEvent::Started { version, .. }) = &msg {
                    job.played_version = Some(version.clone());
                    job.playing_since = Some(std::time::SystemTime::now());
                }
                fold_play(job, msg)
            },
            |job, result, cx| {
                // The launch and the play time were recorded on the profile.
                let profiles = AppState::get(cx).profiles.clone();
                profiles.update(cx, |m, cx| m.reload(cx));
                job.game_running = false;
                match result {
                    Ok(exit) if exit.stopped => JobState::Succeeded,
                    Ok(exit) if !exit.success() => {
                        JobState::Failed(Problem::new(s::game_exited_with(exit.code())))
                    }
                    // Some errors are shown in the game, which then ends
                    // as if all was well.
                    Ok(_) if job.crash.is_some() => {
                        JobState::Failed(Problem::new(s::GAME_HAD_ERROR))
                    }
                    Ok(_) => JobState::Succeeded,
                    // Not every step says that it ended for that (the
                    // download of a Java runtime does not).
                    Err(_) if job.cancel.is_cancelled() => JobState::Cancelled,
                    Err(PlayFailure::Session(SessionError::NoAccount)) => JobState::Failed(
                        Problem::new(s::NO_ACCOUNT_TO_PLAY).with_hint(Hint::AddAccount),
                    ),
                    Err(PlayFailure::Session(e)) => failed(&e),
                    Err(PlayFailure::Play(PlayError::ModCheckFailed(report))) => {
                        let problem = Problem::new(s::mod_check_stopped(&report.summary()))
                            .with_hint(Hint::FixMods);
                        // The Mods tab shows it too, with ways to settle it.
                        if let (Some(id), at) = (&job.profile, job.id) {
                            AppState::checks(cx).update(cx, |m, cx| {
                                let report = (*report).clone();
                                m.found(id, PackRuns::Client, Some(at), report, cx)
                            });
                        }
                        job.mod_check = Some(report);
                        JobState::Failed(problem)
                    }
                    Err(PlayFailure::Play(PlayError::Build(e))) => {
                        if let Some(project) = &mut job.project {
                            project.failed = true;
                        }
                        let why = build_problem(&e.error);
                        let mut problem = Problem::new(e.to_string());
                        problem.causes = std::iter::once(why.title).chain(why.causes).collect();
                        JobState::Failed(problem)
                    }
                    Err(PlayFailure::Play(e)) => failed(&e),
                }
            },
            cx,
        )
    });
    job.update(cx, |job, _| {
        let line = destination.as_ref().map(|d| match d {
            Destination::Server(server) => s::joining(&shown_name(server), &server.address),
            Destination::World(world) => s::opening_world(&world.name, &world.folder),
        });
        if let Some(line) = line {
            job.log.push(LogStream::Launcher, line);
        }
        job.destination = destination;
        job.builds = builds;
    });
    job
}

/// Download and install what `profile` needs, as a job.
pub fn start_install(profile: &Profile, cx: &mut App) -> Entity<Job> {
    let services = AppState::services(cx);
    let mut profile = profile.clone();
    // The setting is about launches; this is how to repair files.
    profile.verify_files = true;
    let spec = JobSpec {
        kind: JobKind::Install,
        title: s::job_install(&profile.name),
        profile: Some(profile.id.clone()),
        stop: None,
    };
    let jobs = AppState::jobs(cx);
    jobs.update(cx, |jobs, cx| {
        jobs.start(
            spec,
            move |r: &Reporter<PlayMsg>| {
                let launcher = services.launcher_for(&profile);
                play::prepare(&launcher, &PlayTarget::profile(&profile), &r.cancel, &|e| {
                    r.emit(PlayMsg::Event(e))
                })
                .map(|p| p.installed.version.id)
            },
            fold_play,
            |job, result, _| match result {
                Ok(id) => {
                    job.notes.push(s::installed(&id));
                    JobState::Succeeded
                }
                Err(_) if job.cancel.is_cancelled() => JobState::Cancelled,
                Err(e) => failed(&e),
            },
            cx,
        )
    })
}

fn failed(e: &(dyn std::error::Error + 'static)) -> JobState {
    JobState::Failed(Problem::from_error(e))
}

/// Fold one play event into the job.
pub(super) fn fold_play(job: &mut Job, msg: PlayMsg) {
    match msg {
        PlayMsg::Line(stream, line) => job.log.push(stream, line),
        PlayMsg::Event(e) => match e {
            PlayEvent::Launch(e) => {
                job.progress.apply(&e);
                if let Some((level, text)) = note(&e) {
                    job.log.push(LogStream::Launcher, text.clone());
                    match level {
                        NoteLevel::Warning => job.warnings.push(text),
                        NoteLevel::Info => job.notes.push(text),
                    }
                }
            }
            PlayEvent::Build(e) => fold_build(job, e),
            PlayEvent::Prepared(p) => {
                job.progress.stage(s::starting(&p.installed.version.id));
            }
            PlayEvent::ModCheck(report) => {
                job.warnings.push(s::mod_check_warnings(&report.summary()));
                job.mod_check = Some(report);
            }
            PlayEvent::Started {
                pid,
                version,
                player,
                protection,
            } => {
                job.game_running = true;
                job.protection = Some(protection);
                job.progress.stage(s::running(&version, &player));
                job.log
                    .push(LogStream::Launcher, s::started(&version, &player, pid));
            }
            PlayEvent::LookPutBack(done) => {
                let text = s::look_put_back(done.skin, done.cape);
                job.log.push(LogStream::Launcher, text.clone());
                job.notes.push(text);
            }
            PlayEvent::LookNotPutBack(problem) => {
                let text = s::look_not_put_back(&problem);
                job.log.push(LogStream::Launcher, text.clone());
                job.warnings.push(text);
            }
            PlayEvent::RecordFailed(problem) => job.warnings.push(problem),
            PlayEvent::TimeNotRecorded(problem) => {
                job.warnings.push(s::play_time_not_recorded(&problem))
            }
            PlayEvent::Exited(exit) => {
                job.game_running = false;
                let text = if exit.stopped {
                    s::GAME_STOPPED.to_owned()
                } else {
                    s::game_exited_with(exit.code())
                };
                job.progress.stage(text.clone());
                job.log.push(LogStream::Launcher, text);
            }
            PlayEvent::Crashed(crash) => job.crash = Some(crash),
            PlayEvent::FailedAfterUpdate(plan) => job.undo = Some(plan),
            PlayEvent::FailedAfterPackUpdate(last) => job.undo_pack = Some(last),
            PlayEvent::ModsChanged(changes) => {
                job.log
                    .push(LogStream::Launcher, s::mods_changed_line(&changes));
                job.mods_changed = Some(changes);
            }
            PlayEvent::ModsNotNoted(problem) => {
                let text = s::mods_not_watched(&problem);
                job.log.push(LogStream::Launcher, text.clone());
                job.warnings.push(text);
            }
        },
    }
}

/// The report's problems worth showing, one line each.
pub fn report_lines(report: &ModCheckReport) -> Vec<(Severity, String)> {
    report
        .at_least(Severity::Warning)
        .map(|p| (p.severity, problem_line(p)))
        .collect()
}

pub fn problem_line(p: &ModProblem) -> String {
    let who = p.mod_id.as_deref().unwrap_or(&p.file);
    format!("{who}: {}", p.message())
}

/// The button that ends the running `job`: its icon and label, and whether
/// it ends a game that is being played.
pub fn stop_button(job: &Job) -> (IconName, &'static str, bool) {
    match (job.kind == JobKind::Culprit, job.game_running) {
        (true, _) => (IconName::Pause, s::PAUSE_SEARCH, false),
        (false, true) => (IconName::Square, s::STOP, true),
        (false, false) => (IconName::X, s::CANCEL, false),
    }
}

/// Stop the game, or cancel the preparation, of `job`.
pub fn stop_or_cancel(job: &Entity<Job>, cx: &App) {
    let job = job.read(cx);
    match (&job.stop, job.game_running) {
        (Some(stop), true) => stop.cancel(),
        _ => job.cancel.cancel(),
    }
}
