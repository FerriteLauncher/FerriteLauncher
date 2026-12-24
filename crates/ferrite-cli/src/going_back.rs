//! `ferrite profile git log`, `show` and `restore` (and the same for
//! `ferrite server git`): the commits of a history, and going back to one.

use anyhow::{Result, bail};
use clap::Args;
use ferrite_app::flows::history::{
    GoingBack, HistoryKind, HistoryPart, ItemChange, LOG_PAGE, PartChange, WorldChange,
    default_parts, worlds_at_risk,
};
use ferrite_launcher::{Launcher, Profile};

/// The most lines printed for one part.
const MOST: usize = 30;

#[derive(Args)]
pub struct LogArgs {
    /// Profile (default: the selected one).
    pub profile: Option<String>,
    /// How many commits to show, the newest first.
    #[arg(long, short = 'n', default_value_t = LOG_PAGE, conflicts_with = "all")]
    count: usize,
    /// Show all commits.
    #[arg(long)]
    all: bool,
}

#[derive(Args)]
pub struct ShowArgs {
    /// The commit: its hash, or the start of it.
    commit: String,
    /// Profile (default: the selected one).
    #[arg(long)]
    pub profile: Option<String>,
}

#[derive(Args)]
pub struct RestoreArgs {
    /// The commit: its hash, or the start of it (see `log`).
    commit: String,
    /// Profile (default: the selected one).
    #[arg(long)]
    pub profile: Option<String>,
    /// Only show what would change.
    #[arg(long)]
    check: bool,
    /// Put the mods back, with the Minecraft version and the loader of
    /// then. Without any choice, mods, packs and settings go back.
    #[arg(long)]
    mods: bool,
    /// Put the resource packs and shader packs back.
    #[arg(long)]
    packs: bool,
    /// Put the options and the settings of mods back.
    #[arg(long)]
    settings: bool,
    /// Put this world back (its name or its folder; can be repeated).
    #[arg(long, value_name = "WORLD")]
    world: Vec<String>,
    /// Put all other files back, for example screenshots and maps.
    #[arg(long)]
    other: bool,
}

impl RestoreArgs {
    /// The parts that were asked for.
    fn parts(&self, plan: &GoingBack) -> Result<Vec<HistoryPart>> {
        let mut out: Vec<HistoryPart> = [
            (self.mods, HistoryPart::Mods),
            (self.packs, HistoryPart::Packs),
            (self.settings, HistoryPart::Settings),
            (self.other, HistoryPart::Other),
        ]
        .into_iter()
        .filter_map(|(on, part)| on.then_some(part))
        .collect();
        for text in &self.world {
            out.push(find_world(plan, text)?);
        }
        if out.is_empty() {
            out = default_parts(plan);
        }
        Ok(out)
    }
}

/// The world of `plan` that `text` means.
fn find_world(plan: &GoingBack, text: &str) -> Result<HistoryPart> {
    let worlds = || {
        plan.parts.iter().filter_map(|p| match (&p.part, &p.world) {
            (HistoryPart::World(folder), Some(w)) => Some((folder, w)),
            _ => None,
        })
    };
    if let Some((folder, _)) = worlds().find(|(folder, _)| *folder == text) {
        return Ok(HistoryPart::World(folder.clone()));
    }
    let named: Vec<_> = worlds()
        .filter(|(_, w)| w.name.to_lowercase() == text.trim().to_lowercase())
        .map(|(folder, _)| folder.clone())
        .collect();
    match named.as_slice() {
        [folder] => Ok(HistoryPart::World(folder.clone())),
        [] if plan.worlds_since.iter().any(|w| w == text) => {
            bail!("the world {text:?} did not exist then; it stays as it is")
        }
        [] => bail!("no world {text:?} is different from then"),
        _ => bail!(
            "{text:?} is the name of more than one world; use the folder: {}",
            named.join(", ")
        ),
    }
}

pub fn log(launcher: &Launcher, p: &Profile, kind: HistoryKind, args: &LogArgs) -> Result<()> {
    let count = if args.all { usize::MAX } else { args.count };
    let commits = launcher.history_log(p, kind, 0, count)?;
    if commits.is_empty() {
        println!("No commits yet");
    }
    for c in &commits {
        let info = &c.commit;
        println!("{}  {}  {}", info.short_hash(), info.date, info.subject);
        if !c.parts.is_empty() {
            let parts = c.parts.iter().map(|(part, n)| match n {
                1 => format!("{} (1 file)", name(part)),
                n => format!("{} ({n} files)", name(part)),
            });
            println!("{:<12}{}", "", parts.collect::<Vec<_>>().join(", "));
        }
    }
    Ok(())
}

pub fn show(launcher: &Launcher, p: &Profile, kind: HistoryKind, args: &ShowArgs) -> Result<()> {
    let commit = launcher.find_in_history(p, kind, &args.commit)?;
    let info = &commit.commit;
    println!("{}  {}  {}", info.short_hash(), info.date, info.subject);
    for part in launcher.commit_changes(p, kind, &commit)? {
        println!("{}:", heading(&part.part));
        match &part.world {
            Some(w) => println!("  {}", world(w, false)),
            None if part.items.is_empty() => println!("  changed"),
            None => print_items(&part.items),
        }
    }
    Ok(())
}

pub fn restore(
    launcher: &Launcher,
    p: &Profile,
    kind: HistoryKind,
    args: &RestoreArgs,
) -> Result<()> {
    let plan = launcher.plan_going_back(p, kind, &args.commit)?;
    let info = &plan.commit;
    println!("{}  {}  {}", info.short_hash(), info.date, info.subject);
    if plan.parts.is_empty() {
        println!("Everything is as it was then");
        return Ok(());
    }
    let chosen = args.parts(&plan)?;
    let (go, stay): (Vec<&PartChange>, Vec<_>) =
        plan.parts.iter().partition(|c| chosen.contains(&c.part));
    for part in &go {
        println!("{}:", heading(&part.part));
        if let (HistoryPart::Mods, Some(v)) = (&part.part, &plan.version) {
            println!("  {} -> {}", v.from, v.to);
        }
        match &part.world {
            Some(w) => println!("  {}", world(w, true)),
            None => print_items(&part.items),
        }
    }
    for part in &go {
        for file in &part.left_out {
            eprintln!("warning: {file} stays: the history leaves it out now");
        }
    }
    let risk = worlds_at_risk(&plan, &chosen);
    if !risk.is_empty() {
        eprintln!(
            "warning: played since then: {}. Older mods or an older Minecraft may lose things in \
             them, or not open them; put them back too with --world, or keep a copy",
            risk.join(", ")
        );
    }
    if !stay.is_empty() {
        let parts: Vec<String> = stay.iter().map(|c| stays(c)).collect();
        eprintln!("note: different from then, and stays: {}", parts.join(", "));
    }
    if !plan.worlds_since.is_empty() {
        let worlds = plan.worlds_since.join(", ");
        eprintln!("note: made since then, and stays: {worlds}");
    }
    if chosen.is_empty() {
        println!("Mods, packs and settings are as they were then");
    }
    if args.check || chosen.is_empty() {
        return Ok(());
    }
    let went = launcher.go_back(p, kind, &args.commit, &chosen)?;
    match &went.not_committed {
        None => println!("Done. This part of {} is as it was then.", p.name),
        Some(problem) => eprintln!("warning: it is done, but not committed: {problem}"),
    }
    let command = match kind {
        HistoryKind::Game => "ferrite profile git restore",
        HistoryKind::Server => "ferrite server git restore",
    };
    println!(
        "Everything as it was before is in commit {}; `{command} {}` goes back to it.",
        went.before.short_hash(),
        went.before.short_hash()
    );
    Ok(())
}

fn print_items(items: &[ItemChange]) {
    for i in items.iter().take(MOST) {
        println!("  {}", item(i));
    }
    if items.len() > MOST {
        println!("  ... and {} more", items.len() - MOST);
    }
}

fn item(i: &ItemChange) -> String {
    let name = &i.name;
    match (i.from.as_deref(), i.to.as_deref()) {
        (Some(""), Some("")) => format!("{name} (changed)"),
        (Some(from), Some(to)) => format!("{name} {from} -> {to}"),
        (None, Some(to)) => format!("+ {name} {to}").trim_end().to_owned(),
        (Some(from), None) => format!("- {name} {from}").trim_end().to_owned(),
        (None, None) => name.clone(),
    }
}

/// `back`: the change is about to be made, and leads to an earlier time.
fn world(w: &WorldChange, back: bool) -> String {
    let what = match (w.existed, w.exists) {
        (false, _) if back => "comes back",
        (false, _) => "is new",
        (_, false) => "is gone",
        _ if back => "goes back; how it is now stays in the history",
        _ => "changed",
    };
    format!("{} {what}", w.name)
}

/// What a part that does not go back is called, and why it cannot.
fn stays(c: &PartChange) -> String {
    let label = match &c.world {
        Some(w) => format!("world {:?} (--world)", w.name),
        None => match c.part {
            HistoryPart::Other => "other files (--other)".to_owned(),
            _ => name(&c.part),
        },
    };
    if c.can_go() {
        label
    } else {
        format!("{label}, which cannot go back: the history leaves files of it out")
    }
}

fn name(part: &HistoryPart) -> String {
    match part {
        HistoryPart::Mods => "mods".into(),
        HistoryPart::Packs => "packs".into(),
        HistoryPart::Settings => "settings".into(),
        HistoryPart::World(folder) => format!("world {folder:?}"),
        HistoryPart::Other => "other files".into(),
        HistoryPart::Profile => "profile settings".into(),
    }
}

fn heading(part: &HistoryPart) -> String {
    match part {
        HistoryPart::World(_) => "World".into(),
        HistoryPart::Mods => "Mods".into(),
        HistoryPart::Packs => "Resource and shader packs".into(),
        HistoryPart::Settings => "Settings".into(),
        HistoryPart::Other => "Other files".into(),
        HistoryPart::Profile => "Profile settings".into(),
    }
}
