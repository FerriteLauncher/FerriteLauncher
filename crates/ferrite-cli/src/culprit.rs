//! `ferrite mod culprit ...`: find the mods behind a problem of a profile.

use std::collections::BTreeSet;
use std::io::{BufRead as _, Write as _};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc;

use anyhow::{Context, Result, bail};
use clap::{Args, Subcommand, ValueEnum};
use ferrite_app::flows::culprit::{
    self, CulpritControl, CulpritEnd, CulpritEvent, CulpritRunError, Reply,
};
use ferrite_app::flows::play::PlayEvent;
use ferrite_launcher::{
    AnsweredBy, Copied, CulpritAttempt, CulpritError, CulpritNext, CulpritOptions, CulpritOutcome,
    CulpritProblem, CulpritPurpose, CulpritSearch, CulpritVerdict, Launcher, LauncherConfig,
    LauncherError, ModCheck, Profile,
};
use ferrite_net::download::CancelToken;

use crate::{output, progress, resolve_session};

#[derive(Subcommand)]
pub enum CulpritAction {
    /// Begin a search, or go on with the one there is. A crash while the
    /// game starts is noticed by itself; for anything else you are asked
    /// after each start whether the problem is there.
    Find(Box<FindArgs>),
    /// Show how far the search is, or what it found.
    Status {
        #[arg(long)]
        profile: Option<String>,
        /// Print it as JSON.
        #[arg(long)]
        json: bool,
    },
    /// Take back the last answer.
    Undo {
        #[arg(long)]
        profile: Option<String>,
    },
    /// Forget the search and delete its copy of the game directory.
    Forget {
        #[arg(long)]
        profile: Option<String>,
    },
}

#[derive(Clone, Copy, ValueEnum)]
enum ProblemArg {
    /// The game crashes before its title screen.
    StartCrash,
    /// Anything you can see or that happens later.
    Other,
}

#[derive(Args)]
pub struct FindArgs {
    /// Profile (name or id); defaults to the selected one.
    #[arg(long)]
    profile: Option<String>,
    /// What to look for (for a new search; default: start-crash).
    #[arg(long, value_enum)]
    problem: Option<ProblemArg>,
    /// Open a copy of this world each time: the name of its folder in
    /// `saves`, or its name in the game. Without it the game has no worlds.
    #[arg(long)]
    world: Option<String>,
    /// A mod that stays in all the time, with what it requires, because
    /// the problem cannot be seen without it: mod id or file name
    /// (repeatable, or separated by commas).
    #[arg(long, value_delimiter = ',')]
    keep: Vec<String>,
    /// A requirement the mods do not declare: MOD does not start without
    /// each DEP. Mod ids or file names (repeatable).
    #[arg(long, value_name = "MOD=DEP[,DEP...]", value_parser = parse_needs)]
    needs: Vec<(String, Vec<String>)>,
    /// Forget an earlier search and begin a new one.
    #[arg(long)]
    start_over: bool,
    /// Do not check the mods first (a search normally begins only with
    /// mods that go together).
    #[arg(long)]
    skip_mod_check: bool,
    /// Play offline under this name (see `ferrite launch`).
    #[arg(long, conflicts_with = "account")]
    offline: Option<String>,
    /// Stored account (name or id); defaults to the profile's.
    #[arg(long)]
    account: Option<String>,
    /// Show the game's output.
    #[arg(long)]
    log: bool,
}

fn parse_needs(text: &str) -> Result<(String, Vec<String>), String> {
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

pub fn run(launcher: &Launcher, action: CulpritAction) -> Result<()> {
    match action {
        CulpritAction::Find(args) => find(launcher, *args),
        CulpritAction::Status { profile, json } => {
            let (launcher, profile) = open(launcher, profile.as_deref())?;
            status(&launcher, &profile, json)
        }
        CulpritAction::Undo { profile } => {
            let (launcher, profile) = open(launcher, profile.as_deref())?;
            match culprit::undo(&launcher, &profile)? {
                Some(start) => println!(
                    "Took back the last answer ({}). Go on with `ferrite mod culprit find`.",
                    outcome(start.trial.outcome)
                ),
                None => println!("There is no answer to take back."),
            }
            Ok(())
        }
        CulpritAction::Forget { profile } => {
            let (launcher, profile) = open(launcher, profile.as_deref())?;
            launcher.delete_culprit_search(&profile.id)?;
            println!("The search in {} is forgotten.", profile.name);
            Ok(())
        }
    }
}

/// The profile, and a launcher with its settings.
fn open(launcher: &Launcher, profile: Option<&str>) -> Result<(Launcher, Profile)> {
    let profile = launcher
        .profiles()
        .resolve(profile)
        .context("no profile given and none selected (use --profile)")?;
    let mut config: LauncherConfig = launcher.config().clone();
    config.apply_profile(&profile);
    Ok((Launcher::new(config), profile))
}

fn find(launcher: &Launcher, args: FindArgs) -> Result<()> {
    let (launcher, profile) = open(launcher, args.profile.as_deref())?;
    // First, so a bad account fails before anything else.
    let account = args.account.as_deref().or(profile.account.as_deref());
    let session = resolve_session(&launcher, args.offline.as_deref(), account)?;

    let describes = args.problem.is_some()
        || args.world.is_some()
        || !args.keep.is_empty()
        || !args.needs.is_empty();
    let earlier = if args.start_over {
        None
    } else {
        launcher
            .culprit_search(&profile.id)
            .context("begin a new one with --start-over")?
    };
    let search = match earlier {
        Some(_) if describes => bail!(
            "{} has a search already; go on with it without these options, or begin a new one with \
             --start-over",
            profile.name
        ),
        Some(search) => search,
        None => {
            let world = args
                .world
                .as_deref()
                .map(|w| crate::worlds::to_open(&launcher, w))
                .transpose()?;
            launcher.new_culprit_search(
                &profile,
                &CulpritOptions {
                    problem: match args.problem.unwrap_or(ProblemArg::StartCrash) {
                        ProblemArg::StartCrash => CulpritProblem::StartCrash,
                        ProblemArg::Other => CulpritProblem::Other,
                    },
                    world,
                    keep: args.keep,
                    needs: args.needs,
                },
            )?
        }
    };
    let mod_check = if args.skip_mod_check {
        ModCheck::Off
    } else {
        launcher.config().mod_check
    };

    let (ask, asked) = mpsc::channel();
    let (send, replies) = ferrite_app::jobs::channel();
    std::thread::spawn(move || read_answers(&asked, &send));
    // The messages of a launch are of interest once.
    let installed = AtomicBool::new(false);
    let copied_before = AtomicU64::new(0);
    let progress = progress::Printer::new();
    let on_event = |e: CulpritEvent| match e {
        CulpritEvent::Play(e) => match e {
            PlayEvent::Launch(e) if !installed.load(Ordering::Relaxed) => progress.launch(&e),
            PlayEvent::Prepared(_) => {
                installed.store(true, Ordering::Relaxed);
                progress.finish();
            }
            PlayEvent::ModCheck(report) => crate::check::print(&report, false),
            _ => {}
        },
        CulpritEvent::Start { number, attempt } => {
            copied_before.store(0, Ordering::Relaxed);
            output::note!("\n{}", start_line(number, &attempt, &search))
        }
        CulpritEvent::Copying(Copied { bytes, .. }) => {
            // Usually it is little; a large one is worth a line now and then.
            let steps = bytes / (500 << 20);
            if copied_before.swap(steps, Ordering::Relaxed) < steps {
                output::note!("Copying the game directory: {} MiB so far", bytes >> 20);
            }
        }
        CulpritEvent::Ask {
            number,
            running,
            crash,
        } => {
            if let Some(crash) = crash {
                output::note!("The game crashed: {}", crash.summary);
            } else if !running {
                output::note!("The game has closed.");
            }
            let _ = ask.send((number, running));
        }
        CulpritEvent::Answered(start) => {
            if let (AnsweredBy::Launcher, Some(crash)) = (start.by, &start.crash) {
                output::note!("The game crashed: {}", crash.summary);
            }
            output::note!("-> {}", outcome(start.trial.outcome));
        }
        CulpritEvent::TakenBack(start) => {
            output::note!(
                "Took back the last answer ({}).",
                outcome(start.trial.outcome)
            )
        }
    };
    let show = args.log;
    let end = culprit::run(
        &launcher,
        &profile,
        &session,
        mod_check,
        &CulpritControl {
            cancel: CancelToken::new(),
            replies,
        },
        Arc::new(move |stream, line| {
            if show {
                output::line(stream, line);
            }
        }),
        &on_event,
    );
    match end {
        Ok(CulpritEnd::Done(verdict)) => {
            println!();
            print_verdict(&verdict, &search);
            Ok(())
        }
        Ok(CulpritEnd::Paused) => {
            println!("Paused. `ferrite mod culprit find` goes on from here.");
            Ok(())
        }
        Err(CulpritRunError::ModCheckFailed(report)) => {
            crate::check::print(&report, false);
            // Nothing was started, so there is nothing to go on with.
            launcher.delete_culprit_search(&profile.id)?;
            bail!(
                "the mods check found {}, which can be the problem itself; fix the mods first, or \
                 pass --skip-mod-check",
                report.summary()
            )
        }
        Err(CulpritRunError::Launcher(LauncherError::Culprit(
            e @ CulpritError::ModsChanged(_),
        ))) => {
            bail!("{e}; put them back, or begin a new search with --start-over")
        }
        Err(e) => Err(e.into()),
    }
}

/// A start to ask about, and whether its game runs.
type Asked = (usize, bool);

/// Read an answer from standard input for each start that is `asked`
/// about, and pass it on.
fn read_answers(asked: &mpsc::Receiver<Asked>, send: &ferrite_app::jobs::Sender<(usize, Reply)>) {
    let mut answered = 0;
    let mut lines = std::io::stdin().lock().lines();
    while let Ok((mut number, running)) = asked.recv() {
        // Asked again when the game closed, but answered before that.
        if number <= answered {
            continue;
        }
        let reply = loop {
            let closes = if running { " (closes the game)" } else { "" };
            eprint!(
                "Is the problem there? [y]es, [n]o, [?] cannot tell, [a]gain, [u]ndo, [p]ause{closes}: "
            );
            let _ = std::io::stderr().flush();
            // Without anyone to answer, the search waits for later.
            let Some(Ok(line)) = lines.next() else {
                break Reply::Pause;
            };
            if let Some(reply) = parse_reply(&line) {
                break reply;
            }
        };
        // A crash may have answered for the player, and the next start
        // begun, while they typed.
        while let Ok((newer, _)) = asked.try_recv() {
            number = newer;
        }
        // The same number comes again after "again" and "undo".
        answered = match reply {
            Reply::Answer(_) => number,
            _ => 0,
        };
        if send.send_blocking((number, reply)).is_err() {
            return;
        }
    }
}

fn parse_reply(line: &str) -> Option<Reply> {
    Some(match line.trim().to_ascii_lowercase().as_str() {
        "y" | "yes" => Reply::Answer(CulpritOutcome::Happens),
        "n" | "no" => Reply::Answer(CulpritOutcome::Gone),
        "?" => Reply::Answer(CulpritOutcome::Unclear),
        "a" | "again" => Reply::Again,
        "u" | "undo" => Reply::Undo,
        "p" | "pause" | "q" | "quit" => Reply::Pause,
        _ => return None,
    })
}

fn outcome(outcome: CulpritOutcome) -> &'static str {
    match outcome {
        CulpritOutcome::Happens => "the problem is there",
        CulpritOutcome::Gone => "the problem is gone",
        CulpritOutcome::Unclear => "cannot be told",
    }
}

/// `Sodium 0.6.0 (sodium.jar)`.
fn label(file: &str, search: &CulpritSearch) -> String {
    match search.jar(file) {
        Some(j) if j.name.is_some() => match &j.version {
            Some(v) => format!("{} {v} ({file})", j.title()),
            None => format!("{} ({file})", j.title()),
        },
        _ => file.to_owned(),
    }
}

fn labels(files: &BTreeSet<String>, search: &CulpritSearch) -> String {
    files
        .iter()
        .map(|f| label(f, search))
        .collect::<Vec<_>>()
        .join(", ")
}

fn start_line(number: usize, attempt: &CulpritAttempt, search: &CulpritSearch) -> String {
    let (n, all) = (attempt.mods.len(), search.jars.len());
    let what = match attempt.purpose {
        CulpritPurpose::Reproduce => format!("with all {all} mods, to see the problem"),
        CulpritPurpose::WithoutMods if n == 0 => "without mods, to see it gone".to_owned(),
        CulpritPurpose::WithoutMods => format!("with only the {n} mods that stay in"),
        CulpritPurpose::Narrow => format!(
            "with {n} of {all} mods; {} may still be the cause",
            attempt.suspects.len()
        ),
        CulpritPurpose::Alone => format!(
            "with only {} and what {}",
            labels(&attempt.suspects, search),
            if attempt.suspects.len() == 1 {
                "it requires"
            } else {
                "they require"
            }
        ),
        CulpritPurpose::Confirm => format!("without {}", labels(&attempt.suspects, search)),
    };
    let left = match attempt.starts_left {
        1 => "the last start if all goes well".to_owned(),
        n => format!("about {n} starts left"),
    };
    format!("Start {number}: {what} ({left})")
}

fn print_verdict(verdict: &CulpritVerdict, search: &CulpritSearch) {
    match verdict {
        CulpritVerdict::NotReproduced => println!(
            "The problem did not show up with all mods in, so there was nothing to search. The \
             search uses a copy without your worlds; if it is about a world, pass --world."
        ),
        CulpritVerdict::NotMods { kept } if kept.is_empty() => println!(
            "The problem is there without any mods, so no mod causes it. Look at the Minecraft and \
             loader version, Java, the graphics driver, resource packs and settings."
        ),
        CulpritVerdict::NotMods { kept } => println!(
            "The problem is there with only the mods that stay in, so it is one of them or the \
             game itself: {}",
            labels(kept, search)
        ),
        CulpritVerdict::Found {
            culprits,
            leave_out,
            confirmed,
        } => {
            for (i, c) in culprits.iter().enumerate() {
                if i > 0 {
                    println!("Another one causes it too:");
                }
                match c.parts.as_slice() {
                    [one] if one.files.len() == 1 => {
                        println!("Found: {}", labels(&one.files, search))
                    }
                    [one] => println!(
                        "Found: one of these, which could not be told apart: {}",
                        labels(&one.files, search)
                    ),
                    parts => {
                        println!("Found: these cause it together:");
                        for p in parts {
                            let or = if p.files.len() > 1 { "one of " } else { "" };
                            println!("  {or}{}", labels(&p.files, search));
                        }
                    }
                }
            }
            println!(
                "{} {}",
                if *confirmed {
                    "The problem was gone without:"
                } else {
                    "It could not be told whether the problem is gone without:"
                },
                labels(leave_out, search)
            );
            println!(
                "Nothing was changed in the profile. `ferrite mod remove` takes a mod out, and \
                 `ferrite mod update` looks for a newer version."
            );
        }
    }
}

fn status(launcher: &Launcher, profile: &Profile, json: bool) -> Result<()> {
    let Some(state) = culprit::state(launcher, profile)? else {
        if json {
            println!("null");
        } else {
            println!("No search in {}.", profile.name);
        }
        return Ok(());
    };
    let search = &state.search;
    if json {
        let next = match &state.next {
            Ok(next) => serde_json::to_value(next)?,
            Err(change) => serde_json::json!({
                "state": "mods_changed",
                "added": change.added, "removed": change.removed, "replaced": change.replaced,
            }),
        };
        let value = serde_json::json!({ "search": search, "next": next });
        println!("{}", serde_json::to_string_pretty(&value)?);
        return Ok(());
    }
    for (i, start) in search.starts.iter().enumerate() {
        println!(
            "Start {}: {} of {} mods: {}",
            i + 1,
            start.trial.mods.len(),
            search.jars.len(),
            outcome(start.trial.outcome)
        );
    }
    match &state.next {
        Ok(CulpritNext::Done(verdict)) => print_verdict(verdict, search),
        Ok(CulpritNext::Try(attempt)) => println!(
            "Next: {}",
            start_line(search.starts.len() + 1, attempt, search)
        ),
        Err(change) => println!(
            "It cannot go on: the mods changed since it began ({change}). Put them back, or begin a \
             new one with `ferrite mod culprit find --start-over`."
        ),
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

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
    fn replies() {
        assert_eq!(
            parse_reply(" Yes "),
            Some(Reply::Answer(CulpritOutcome::Happens))
        );
        assert_eq!(
            parse_reply("?"),
            Some(Reply::Answer(CulpritOutcome::Unclear))
        );
        assert_eq!(parse_reply("q"), Some(Reply::Pause));
        assert_eq!(parse_reply("maybe"), None);
    }
}
