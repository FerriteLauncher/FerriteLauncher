//! `ferrite mod undo` and `ferrite mod redo`: go back to the mods from
//! before the last update, and forward again.

use anyhow::{Context, Result, bail};
use clap::Args;
use ferrite_app::flows::undo;
use ferrite_launcher::{Launcher, ModUndo, UndoPlan, UndoStep};

use crate::output::note;

#[derive(Args)]
pub struct UndoArgs {
    #[arg(long)]
    profile: Option<String>,
    /// Only show what would change.
    #[arg(long)]
    check: bool,
}

/// Go back, or (`again`) make the undone update again.
pub fn run(launcher: &Launcher, args: &UndoArgs, again: bool) -> Result<()> {
    let profile = launcher
        .profiles()
        .resolve(args.profile.as_deref())
        .context("no profile given and none selected (use --profile)")?;
    let found = launcher.plan_mod_undo(&profile)?;
    let Some(plan) = found.filter(|u| u.plan.again == again) else {
        if again {
            bail!("no update of the mods of {} was undone", profile.name);
        }
        bail!("no update of the mods of {} is kept to undo", profile.name);
    };
    for line in plan.plan.steps.iter().map(step) {
        println!("{line}");
    }
    for line in notes(&plan) {
        eprintln!("{line}");
    }
    if args.check {
        return Ok(());
    }
    undo::undo(launcher, &profile, &plan)?;
    if again {
        println!("The update of {} is made again.", profile.name);
    } else {
        println!(
            "The mods of {} are as before the update. `ferrite mod redo` makes it again.",
            profile.name
        );
    }
    Ok(())
}

fn step(s: &UndoStep) -> String {
    let title = &s.title;
    match (&s.from, &s.to) {
        (Some(from), Some(to)) => format!("{title} {from} -> {to}"),
        (None, Some(to)) if s.made_way => format!("{title} {to} comes back"),
        (None, Some(to)) => format!("{title} {to} comes back (it was removed since)"),
        (Some(from), None) => format!("{title} {from} goes (it came with the update)"),
        (None, None) => title.clone(),
    }
}

fn notes(undo: &ModUndo) -> Vec<String> {
    let plan = &undo.plan;
    let mut out = Vec::new();
    for s in plan.steps.iter().filter(|s| s.changed_by_hand) {
        out.push(format!(
            "warning: {} was changed by hand; it is kept only until the next update",
            s.takes_out.as_deref().unwrap_or(&s.title)
        ));
    }
    for title in &plan.not_kept {
        out.push(format!(
            "warning: {title} stays updated: its old file was missing at the update"
        ));
    }
    if let Some(target) = &plan.other_target {
        out.push(format!(
            "warning: the old versions are for {target}, which the profile no longer uses"
        ));
    }
    for p in &undo.problems {
        let who = p.mod_id.as_deref().unwrap_or(&p.file);
        out.push(format!("warning: then {who} {}", p.message()));
    }
    if !undo.worlds.is_empty() {
        out.push(format!(
            "warning: opened since the update: {}. Things in them that only the newer mods \
             know may be lost when you open them with the older ones; copy them first",
            undo.worlds.join(", ")
        ));
    }
    for (title, by) in &plan.still_needed {
        out.push(if by.is_empty() {
            format!("note: {title} stays: you added it yourself since")
        } else {
            format!("note: {title} stays: {} needs it now", by.join(", "))
        });
    }
    if !plan.added_since.is_empty() {
        let titles = plan.added_since.join(", ");
        out.push(format!("note: added since, and stays: {titles}"));
    }
    if !plan.removed_since.is_empty() {
        let titles = plan.removed_since.join(", ");
        out.push(format!("note: removed since, and stays removed: {titles}"));
    }
    out
}

/// After the game failed: say that there is a way back.
pub fn offer(plan: &UndoPlan) {
    let n = undo::updated(plan);
    let were = if n == 1 { "mod was" } else { "mods were" };
    note!(
        "{n} {were} updated since the game last ran well. `ferrite mod undo` goes back to the \
         mods from before."
    );
}
