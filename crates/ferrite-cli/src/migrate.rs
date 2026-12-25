//! `ferrite migrate ...`: list what other launchers have, and copy it into
//! profiles.

use std::path::PathBuf;

use anyhow::{Context as _, Result, bail};
use clap::{Args, Subcommand};
use ferrite_app::flows::migrate::{self, Obstacle, Offer, Source, Step};
use ferrite_app::problems::Problem;
use ferrite_launcher::{
    Instance, Launcher, LauncherConfig, LauncherError, LauncherKind, MigrateChoice, MigrateError,
    MigrateEvent, MigratePlan, ModsChoice, Part, RESERVE_BYTES, Recognised, size_text,
};
use ferrite_net::download::CancelToken;

use crate::progress;

#[derive(Subcommand)]
pub enum MigrateAction {
    /// List the profiles of the other launchers on this computer.
    List {
        #[command(flatten)]
        place: Place,
    },
    /// Copy profiles of another launcher into Ferrite. Nothing of the other
    /// launcher is changed, and accounts are not taken over.
    Copy {
        /// The profiles to copy, by name (see `ferrite migrate list`).
        #[arg(required_unless_present = "all")]
        names: Vec<String>,
        /// Copy all that Ferrite can run and that were not copied before.
        /// Of those that use one folder together, the one played last.
        #[arg(long, conflicts_with = "names")]
        all: bool,
        #[command(flatten)]
        place: Place,
        /// Name of the new profile (default: the one it has).
        #[arg(long)]
        name: Option<String>,
        /// Its Minecraft version, when that is not known or is to be
        /// another one.
        #[arg(long)]
        version: Option<String>,
        /// Copy it without its mods and mod loader, for example when
        /// Ferrite does not support the loader.
        #[arg(long)]
        without_mods: bool,
        /// Use Fabric in the place of Quilt.
        #[arg(long, conflicts_with = "without_mods")]
        with_fabric: bool,
        /// Copy only these parts: worlds, mods, packs, settings,
        /// screenshots, other (separated by commas).
        #[arg(long, value_delimiter = ',', conflicts_with = "skip")]
        only: Vec<Part>,
        /// Leave out these parts.
        #[arg(long, value_delimiter = ',')]
        skip: Vec<Part>,
        /// Copy what links lead to that go to other places on this
        /// computer.
        #[arg(long)]
        follow_links: bool,
        /// Copy it even when its Minecraft or loader version could not be
        /// found in the version lists.
        #[arg(long)]
        force: bool,
        /// Only show what would be copied, and what not.
        #[arg(long)]
        dry_run: bool,
    },
    /// Take over how long profiles were played in the other launcher, for
    /// those that were copied before. `copy` does this for new ones. Doing it
    /// again adds only what was played there since.
    PlayTime {
        /// The other launcher's profiles, by name; all that were copied when
        /// none is given.
        names: Vec<String>,
        #[command(flatten)]
        place: Place,
    },
    /// Look up again where the mods and packs of a copied profile are from,
    /// so that Ferrite can update them. `copy` does this too, but it needs
    /// the network.
    LookUp {
        /// Profile (name or id); defaults to the selected one.
        #[arg(long)]
        profile: Option<String>,
    },
}

/// Where to look.
#[derive(Args)]
pub struct Place {
    /// Look only at this launcher: official, prism, multimc, curseforge,
    /// modrinth, atlauncher, gdlauncher or pandora.
    #[arg(long)]
    from: Option<LauncherKind>,
    /// Look in this folder: that of a launcher, of one of its profiles, or
    /// any game folder.
    #[arg(long)]
    folder: Option<PathBuf>,
}

impl Place {
    fn sources(&self, launcher: &Launcher) -> Result<Vec<Source>> {
        let mut sources = match &self.folder {
            Some(folder) => vec![migrate::look_in(launcher, folder)?],
            None => migrate::find(launcher)?,
        };
        sources.retain(|s| self.from.is_none_or(|k| s.kind == k));
        Ok(sources)
    }
}

pub fn run(cfg: LauncherConfig, action: MigrateAction) -> Result<()> {
    let launcher = Launcher::new(cfg);
    match action {
        MigrateAction::List { place } => {
            list(&place.sources(&launcher)?);
            Ok(())
        }
        MigrateAction::PlayTime { names, place } => {
            let sources = place.sources(&launcher)?;
            let offers: Vec<&Offer> = match names.as_slice() {
                [] => sources.iter().flat_map(|s| &s.offers).collect(),
                names => names
                    .iter()
                    .map(|n| find(&sources, n))
                    .collect::<Result<_>>()?,
            };
            let changed = migrate::take_over_play_time(&launcher, offers)?;
            if changed.is_empty() {
                println!("There is no play time to add.");
            }
            for p in changed {
                println!("{:?} counts {} of play now.", p.name, p.play_time);
            }
            Ok(())
        }
        MigrateAction::LookUp { profile } => {
            let profile = launcher
                .profiles()
                .resolve(profile.as_deref())
                .context("no profile given and none selected (use --profile)")?;
            print_recognised(&launcher.recognise(&profile)?);
            Ok(())
        }
        MigrateAction::Copy {
            names,
            all,
            place,
            name,
            version,
            without_mods,
            with_fabric,
            only,
            skip,
            follow_links,
            force,
            dry_run,
        } => {
            let sources = place.sources(&launcher)?;
            let chosen: Vec<&Offer> = if all {
                let offers = sources.iter().flat_map(|s| &s.offers);
                offers.filter(|o| o.suggested).collect()
            } else {
                names
                    .iter()
                    .map(|n| find(&sources, n))
                    .collect::<Result<_>>()?
            };
            if chosen.is_empty() {
                println!("There is nothing to copy.");
                return Ok(());
            }
            if name.is_some() && chosen.len() > 1 {
                bail!("--name is for one profile, not for {}", chosen.len());
            }
            let items: Vec<(Instance, MigrateChoice)> = chosen
                .into_iter()
                .map(|o| {
                    let mut choice = MigrateChoice::for_instance(&o.instance);
                    // Said explicitly, so that mods do not stay behind
                    // unnoticed.
                    choice.mods = match (without_mods, with_fabric) {
                        (true, _) => ModsChoice::Without,
                        (_, true) => ModsChoice::WithFabric,
                        _ => ModsChoice::Keep,
                    };
                    choice.name = name.clone();
                    choice.minecraft = version.clone();
                    choice.follow_links = follow_links;
                    if !only.is_empty() {
                        choice.parts = only.iter().copied().collect();
                    }
                    choice.parts.retain(|p| !skip.contains(p));
                    (o.instance.clone(), choice)
                })
                .collect();
            copy(&launcher, &items, force, dry_run)
        }
    }
}

fn find<'a>(sources: &'a [Source], name: &str) -> Result<&'a Offer> {
    let of = |is: &dyn Fn(&Instance) -> bool| -> Vec<(&'a Source, &'a Offer)> {
        sources
            .iter()
            .flat_map(|s| s.offers.iter().map(move |o| (s, o)))
            .filter(|(_, o)| is(&o.instance))
            .collect()
    };
    let mut found = of(&|i| i.name.to_lowercase() == name.to_lowercase());
    // Two with one name are told apart by their folders.
    if found.len() != 1 {
        let by_key = of(&|i| i.key == name);
        if by_key.len() == 1 {
            found = by_key;
        }
    }
    match found.as_slice() {
        [(_, offer)] => Ok(offer),
        [] => bail!("no profile {name:?} was found (see `ferrite migrate list`)"),
        several => {
            let lines: Vec<String> = several
                .iter()
                .map(|(s, o)| {
                    let i = &o.instance;
                    format!("  {} ({}): {}", i.key, s.kind, i.game_dir.display())
                })
                .collect();
            bail!(
                "there are {} profiles {name:?}; use --from or one of these names:\n{}",
                several.len(),
                lines.join("\n")
            )
        }
    }
}

fn list(sources: &[Source]) {
    if sources.is_empty() {
        println!("No other launcher was found. Say where its folder is with --folder <folder>.");
        return;
    }
    for (n, s) in sources.iter().enumerate() {
        if n > 0 {
            println!();
        }
        println!("{} ({})", s.kind, s.root.display());
        for o in &s.offers {
            println!(
                "  {}: {}",
                o.instance.name,
                migrate::versions_text(&o.instance)
            );
            if let Some(time) = migrate::played_text(&o.instance) {
                println!("      played for {time}");
            }
            if let Some(profile) = &o.already {
                println!("      copied before, as {profile:?}");
            }
            if o.lacks_time {
                println!(
                    "      that profile does not count all of this time; `ferrite migrate \
                     play-time` adds it"
                );
            }
            match &o.obstacle {
                Some(Obstacle::NoVersion) => {
                    println!("      say which Minecraft it is with --version");
                }
                Some(Obstacle::Loader { name, is_quilt }) => println!(
                    "      Ferrite does not support {name}; copy it with --without-mods{}",
                    if *is_quilt { " or --with-fabric" } else { "" }
                ),
                None => {}
            }
            if o.shared_with > 0 {
                println!(
                    "      uses one folder together with {} other(s); each gets a copy of it",
                    o.shared_with
                );
            }
        }
        for (name, why) in &s.unreadable {
            println!("  {name}: cannot be read ({why})");
        }
    }
    println!();
    println!("Copy with `ferrite migrate copy <name>...` or `ferrite migrate copy --all`.");
}

fn copy(
    launcher: &Launcher,
    items: &[(Instance, MigrateChoice)],
    force: bool,
    dry_run: bool,
) -> Result<()> {
    let cancel = CancelToken::new();
    let mut needed = 0;
    let mut free = None;
    for (instance, choice) in items {
        let plan = launcher
            .plan_migration(instance, choice, &cancel)
            .map_err(|e| hint(e, instance))?;
        print_plan(&plan);
        crate::profile::check_versions(launcher, &plan.profile, force)?;
        needed += plan.needed;
        free = plan.free;
    }
    eprintln!(
        "Space on the disk: {} needed{}",
        size_text(needed),
        free.map_or(String::new(), |f| format!(", {} free", size_text(f)))
    );
    if free.is_some_and(|f| f < needed + RESERVE_BYTES) {
        bail!("there is not enough space on the disk");
    }
    if dry_run {
        return Ok(());
    }

    let progress = progress::Printer::new();
    let outcomes = migrate::run(launcher, items, &cancel, &|e| match e.step {
        Step::Migrate(MigrateEvent::Looking) => eprintln!("Copying {}...", e.title),
        Step::Migrate(MigrateEvent::Copying(p)) => progress.copying(&p),
        Step::Recognising => {
            progress.finish();
            eprintln!("Looking up the mods...");
        }
    });
    progress.finish();
    let mut failed = 0;
    for o in &outcomes {
        let done = match &o.result {
            Ok(d) => d,
            Err(e) => {
                failed += 1;
                eprintln!(
                    "error: {:?} was not copied: {}",
                    o.name,
                    Problem::from_error(e)
                );
                continue;
            }
        };
        let m = &done.migrated;
        println!(
            "Copied {:?} as the profile {:?} (id {}): {} file(s), {}.",
            o.name,
            m.profile.name,
            m.profile.id,
            m.files,
            size_text(m.bytes)
        );
        for (path, why) in &m.unreadable {
            eprintln!("warning: {} could not be read: {why}", path.display());
        }
        if let Some(why) = &m.play_time_lost {
            eprintln!("warning: how long it was played could not be noted: {why}");
            eprintln!("  `ferrite migrate play-time` tries again.");
        }
        if let Some(r) = &done.recognised {
            print_recognised(r);
        }
        println!("  Start it with `ferrite profile launch {}`.", m.profile.id);
    }
    match failed {
        0 => Ok(()),
        n => bail!("{n} of {} were not copied", items.len()),
    }
}

/// `e` with the option that settles it.
fn hint(e: LauncherError, instance: &Instance) -> anyhow::Error {
    let is_quilt = instance.loader.as_ref().is_some_and(|l| l.is_quilt());
    let hint = match &e {
        LauncherError::Migrate(MigrateError::NoVersion(_)) => "say it with --version",
        LauncherError::Migrate(MigrateError::Unsupported { .. }) if is_quilt => {
            "it can be copied with --with-fabric or with --without-mods"
        }
        LauncherError::Migrate(MigrateError::Unsupported { .. }) => {
            "it can be copied with --without-mods"
        }
        _ => return e.into(),
    };
    anyhow::anyhow!("{e} ({hint})")
}

fn print_recognised(r: &Recognised) {
    if r.known > 0 {
        println!(
            "  {} mod(s) and pack(s) can be updated by Ferrite.",
            r.known
        );
    }
    if !r.unknown.is_empty() {
        println!("  Not known where these are from: {}", r.unknown.join(", "));
    }
    for note in &r.notes {
        eprintln!("warning: {note}");
        eprintln!("  `ferrite migrate look-up` asks again.");
    }
}

fn part_name(part: Part) -> &'static str {
    match part {
        Part::Worlds => "worlds",
        Part::Mods => "mods and their settings",
        Part::Packs => "resource packs and shaders",
        Part::Settings => "game settings and servers",
        Part::Screenshots => "screenshots",
        Part::Other => "other files",
    }
}

fn print_plan(plan: &MigratePlan) {
    let p = &plan.profile;
    eprintln!(
        "{} from {}: becomes the profile {:?}, Minecraft {}, {}",
        plan.instance.name,
        plan.instance.kind,
        p.name,
        p.version,
        p.loader_label()
    );
    for (part, amount) in plan.survey.amounts() {
        let (what, size) = (part_name(part), size_text(amount.bytes));
        let not = if plan.parts.contains(&part) {
            ""
        } else {
            " (not copied)"
        };
        eprintln!("  {what}: {} file(s), {size}{not}", amount.files);
    }
    if let Some(packs) = migrate::modpacks_text(plan) {
        eprintln!("  {packs}");
    }
    if let Some(mb) = p.max_memory_mb {
        eprintln!("  memory: {mb} MiB");
    }
    if let Some(time) = migrate::played_text(&plan.instance) {
        eprintln!("  play time: {time}");
    }
    if !p.jvm_args.is_empty() {
        eprintln!("  Java arguments: {}", p.jvm_args.join(" "));
    }
    let settings = plan.instance.not_taken.iter().map(migrate::not_taken_text);
    for line in migrate::not_copied_text(plan).into_iter().chain(settings) {
        eprintln!("  not taken over - {line}");
    }
    for w in migrate::warnings(plan) {
        eprintln!("warning: {w}");
    }
}
