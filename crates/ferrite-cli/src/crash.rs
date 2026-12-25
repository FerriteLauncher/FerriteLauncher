//! `ferrite crash`, and what is printed after a game crashed: what is
//! known about why, and what to try.

use std::path::PathBuf;

use anyhow::Result;
use clap::Args;
use ferrite_app::flows::{crash, undo};
use ferrite_launcher::{CrashBasis, CrashExplanation, Launcher};

use crate::output::note;

#[derive(Args)]
pub struct CrashArgs {
    #[arg(long)]
    profile: Option<String>,
    /// Read this crash report or log instead of the profile's last one.
    #[arg(long)]
    file: Option<PathBuf>,
    /// Print the result as JSON.
    #[arg(long)]
    json: bool,
}

pub fn run(launcher: &Launcher, args: &CrashArgs) -> Result<()> {
    let (launcher, profile) = crate::culprit::open(launcher, args.profile.as_deref())?;
    let found = match &args.file {
        Some(file) => crash::of_file(&launcher, &profile, file)?,
        None => crash::last(&launcher, &profile)?,
    };
    if args.json {
        println!("{}", serde_json::to_string_pretty(&found)?);
        return Ok(());
    }
    match &found {
        Some(found) => {
            for line in lines(found) {
                println!("{line}");
            }
            if profile.loader.is_some() && !found.is_certain() {
                println!("{}", find_hint());
            }
            if args.file.is_none() {
                if let Some(plan) = undo::offer(&launcher, &profile) {
                    crate::undo::offer(&plan);
                } else if let Some(plan) = undo::offer_pack(&launcher, &profile) {
                    crate::modpack_update::offer(&plan);
                }
            }
        }
        None => println!("No crash of {:?} was found.", profile.name),
    }
    Ok(())
}

/// Print why the game that just ended crashed. `searchable`: it has a
/// profile whose mods can be searched.
pub fn print(crash: &CrashExplanation, searchable: bool) {
    note!("");
    for line in lines(crash) {
        note!("{line}");
    }
    if searchable && !crash.is_certain() {
        note!("{}", find_hint());
    }
}

fn find_hint() -> &'static str {
    "`ferrite mod culprit find` finds the mod behind a crash by trying parts of the mods."
}

fn lines(crash: &CrashExplanation) -> Vec<String> {
    let mut out = Vec::new();
    for (basis, heading) in [
        (CrashBasis::Record, "What the crash says:"),
        (CrashBasis::Guess, "What may be behind it (a guess):"),
    ] {
        let causes = crash.causes.iter().filter(|c| c.basis == basis);
        for (i, cause) in causes.enumerate() {
            if i == 0 {
                out.push(heading.to_owned());
            }
            out.push(format!("  {}", cause.message()));
            out.extend(cause.fixes.iter().map(|f| format!("    - {}", f.message())));
        }
    }
    if crash.causes.is_empty() {
        out.push("The crash does not say what caused it.".to_owned());
    }
    // Causes in the record tell the error themselves.
    out.extend(crash.error_line().filter(|_| !crash.is_certain()));
    if let Some(report) = &crash.report {
        out.push(format!("Crash report: {}", report.display()));
    }
    out
}
