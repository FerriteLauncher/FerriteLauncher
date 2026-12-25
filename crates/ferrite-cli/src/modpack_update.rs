//! `ferrite modpack update`, `undo` and `redo`: put a newer version of a
//! modpack in place as a whole, and take that back.

use std::path::PathBuf;

use anyhow::{Result, bail};
use clap::Args;
use ferrite_app::flows::modpack::{self, PreparedUpdate};
use ferrite_launcher::modpacks::{self, FileChange, LastUpdate, Take, UpdatePlan};
use ferrite_launcher::{Launcher, PackRuns, Profile};
use ferrite_net::download::CancelToken;

use crate::modpacks::{Whose, find_pack, place_name, print_blocked, print_event};
use crate::mods::Shown;
use crate::output::note;
use crate::progress;

#[derive(Args)]
pub struct UpdateArgs {
    /// Name of the pack (or its project id); all when left out.
    pack: Option<String>,
    /// Put this version in place, a newer or an older one: a Modrinth
    /// version id or version number, or a CurseForge file id.
    #[arg(long, requires = "pack")]
    version: Option<String>,
    #[command(flatten)]
    whose: Whose,
    #[command(flatten)]
    pub shown: Shown,
    /// Mods that you changed to another version: take the pack's.
    #[arg(long)]
    take_mods: bool,
    /// Settings and other files that were changed: take the pack's. Your
    /// options.txt and list of servers stay all the same.
    #[arg(long)]
    take_files: bool,
    /// Look in this folder for files that have to be downloaded by hand
    /// (repeatable), e.g. your Downloads folder.
    #[arg(long = "from")]
    from: Vec<PathBuf>,
    /// Only show what would change.
    #[arg(long)]
    check: bool,
}

#[derive(Args)]
pub struct UndoArgs {
    #[command(flatten)]
    whose: Whose,
    /// Only show what would change.
    #[arg(long)]
    check: bool,
}

pub fn update(launcher: &Launcher, args: &UpdateArgs) -> Result<()> {
    let (profile, runs, mods) = args.whose.open(launcher)?;
    let place = place_name(&profile, runs);
    let wanted = args.pack.as_ref().map(|name| find_pack(&mods, name));
    let wanted = wanted.transpose()?;
    if let (Some(pack), Some(version)) = (&wanted, &args.version) {
        return one(launcher, args, &profile, runs, &pack.key, version);
    }
    let packs = modpacks::modpacks(&mods)?;
    if packs.is_empty() {
        println!("No modpack in {place}.");
        return Ok(());
    }
    let asked = |key: &str| wanted.as_ref().is_none_or(|p| p.key == key);
    for pack in packs.iter().filter(|p| asked(&p.key)) {
        if pack.record.project_id.is_none() {
            let name = pack.record.title();
            println!("{name} was added from a file: newer versions cannot be looked for.");
        }
    }
    let (found, failed) = launcher.check_modpacks(&mods)?;
    let found: Vec<_> = found.into_iter().filter(|u| asked(&u.key)).collect();
    for e in &failed {
        eprintln!("warning: {e}");
    }
    if found.is_empty() && failed.is_empty() {
        println!("No newer version of a modpack of {place} was found.");
    }
    for u in &found {
        let version = &u.latest.version_number;
        if !u.fits {
            let made_for = u.latest.game_versions.join(", ");
            println!(
                "{} {version} is for Minecraft {made_for}, and {} has another version. Make a \
                 new profile of it with `ferrite modpack import {}:{} --version {}`.",
                u.name,
                profile.name,
                u.source.key(),
                u.project_id,
                u.latest.id
            );
            continue;
        }
        one(launcher, args, &profile, runs, &u.key, &u.latest.id)?;
    }
    match failed.len() {
        0 => Ok(()),
        n => bail!("{n} modpack(s) could not be looked up"),
    }
}

fn one(
    launcher: &Launcher,
    args: &UpdateArgs,
    profile: &Profile,
    runs: PackRuns,
    key: &str,
    version: &str,
) -> Result<()> {
    let progress = progress::Printer::new();
    let cancel = CancelToken::new();
    let mut prepared =
        modpack::prepare_update(launcher, profile, runs, key, version, &cancel, &|p| {
            progress.download("modpack", p)
        })?;
    progress.finish();
    let take = Take {
        mods: args.take_mods,
        files: args.take_files,
    };
    print_plan(&prepared.plan, take);
    if args.check {
        return Ok(());
    }
    carry_out(launcher, args, profile, &mut prepared, take)
}

fn carry_out(
    launcher: &Launcher,
    args: &UpdateArgs,
    profile: &Profile,
    prepared: &mut PreparedUpdate,
    take: Take,
) -> Result<()> {
    let progress = progress::Printer::new();
    let cancel = CancelToken::new();
    let dirs = match args.from.is_empty() {
        true => modpack::default_downloads(),
        false => args.from.clone(),
    };
    let on_event = |e| print_event(&progress, &e);
    let done = modpack::update(launcher, prepared, take, profile, &dirs, &cancel, &on_event);
    let (updated, filled) = done?;
    progress.finish();
    for title in &updated.already {
        println!("Already there: {title}");
    }
    for name in &updated.client_only {
        println!("Left out {name}: it only runs in the game");
    }
    let place = place_name(profile, prepared.runs);
    println!("Updated {place} to {}.", updated.record.title());
    note!("`ferrite modpack undo` takes the update back.");
    let missing = filled.map_or(updated.record.blocked, |f| f.missing);
    if !missing.is_empty() {
        print_blocked(&missing, profile);
    }
    Ok(())
}

fn version(v: &Option<String>) -> &str {
    v.as_deref().unwrap_or("?")
}

fn print_plan(plan: &UpdatePlan, take: Take) {
    println!(
        "{} {} -> {}:",
        plan.name,
        version(&plan.from),
        version(&plan.to)
    );
    if plan.is_empty() {
        println!("  no mods and files change");
    }
    for m in &plan.mods {
        match (&m.from, &m.to) {
            (Some(from), Some(to)) => println!("  update  {} {from} -> {to}", m.title),
            (None, _) => println!("  add     {}", m.name()),
            (Some(_), None) => println!("  remove  {}", m.name()),
        }
    }
    for (path, change) in &plan.files {
        let what = match change {
            FileChange::Added => "add   ",
            FileChange::Changed => "change",
            FileChange::Removed => "remove",
        };
        println!("  {what}  {path}");
    }
    if let Some(l) = &plan.loader {
        println!("  loader  {} -> {}", version(&l.from), version(&l.to));
    }
    let (stays, instead) = ("stays", "the pack's comes");
    for m in &plan.own_mods {
        let what = if take.mods { instead } else { stays };
        let (title, yours, theirs) = (&m.title, &m.version, &m.of_pack);
        println!("  yours   {title} {yours} {what} (the pack has {theirs})");
    }
    for path in &plan.own_files {
        let what = if take.files { instead } else { stays };
        println!("  yours   {path} {what}");
    }
    for title in &plan.gone {
        println!("  yours   {title} stays removed");
    }
    for a in &plan.needed {
        let because = a.because.join(", ");
        println!(
            "  yours   {} stays: the pack drops it, and {because} needs it",
            a.title
        );
    }
    if plan.guessed {
        eprintln!(
            "note: the files of {} could not be had, so every file that differs counts as yours",
            version(&plan.from)
        );
    }
    if !plan.by_hand.is_empty() {
        println!(
            "  {} file(s) have to be downloaded by hand",
            plan.by_hand.len()
        );
    }
}

/// Go back, or (`again`) make the undone update again.
pub fn undo(launcher: &Launcher, args: &UndoArgs, again: bool) -> Result<()> {
    let (profile, runs, _) = args.whose.open(launcher)?;
    let place = place_name(&profile, runs);
    let plan = launcher.plan_modpack_undo(runs, &profile)?;
    let Some(plan) = plan.filter(|u| u.update.again == again) else {
        match again {
            true => bail!("no update of a modpack of {place} was undone"),
            false => bail!("no update of a modpack of {place} is kept to undo"),
        }
    };
    let update = &plan.update;
    println!(
        "{} {} -> {}",
        update.name,
        version(&update.from),
        version(&update.to)
    );
    for title in &plan.mods_stay {
        println!("  {title} stays: you changed it since");
    }
    for path in &plan.files_stay {
        println!("  {path} stays: it was changed since");
    }
    if args.check {
        return Ok(());
    }
    launcher.undo_modpack_update(runs, &profile, &plan)?;
    println!("{place} has {} {} now.", update.name, version(&update.to));
    Ok(())
}

/// After the game failed: say that there is a way back.
pub fn offer(plan: &LastUpdate) {
    note!(
        "{} was updated to {} since the game last ran well. `ferrite modpack undo` goes back \
         to {}.",
        plan.name,
        version(&plan.from),
        version(&plan.to)
    );
}
