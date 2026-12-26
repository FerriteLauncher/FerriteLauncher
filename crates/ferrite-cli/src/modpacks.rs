//! `ferrite modpack ...`: search for Modrinth and CurseForge modpacks,
//! import them as new profiles or add them to one, switch them off and on,
//! update them,
//! and put files that had to be downloaded by hand in place.

use std::path::PathBuf;

use anyhow::{Context, Result, bail};
use clap::{Args, Subcommand};
use ferrite_launcher::modpacks::{self, Modpack, Outside, PackState};
use ferrite_launcher::{
    BlockedFile, Downloads, FillReport, Filling, ImportEvent, ImportPlan, Launcher, LauncherConfig,
    LeftOutReason, ModManager, ModSource, ModpackQuery, PackFormat, PackMemory, PackRecord,
    PackRuns, PackSource, Profile, pack_reference,
};
use ferrite_net::download::CancelToken;

use crate::{modpack_update, progress};
use ferrite_app::flows;

/// Whose modpacks.
#[derive(Args)]
pub struct Whose {
    /// Profile (name or id); defaults to the selected one.
    #[arg(long)]
    profile: Option<String>,
    /// The packs of the profile's server, not those of the profile.
    #[arg(long)]
    server: bool,
}

impl Whose {
    pub fn open(&self, launcher: &Launcher) -> Result<(Profile, PackRuns, ModManager)> {
        let profile = resolve(launcher, self.profile.as_deref())?;
        let runs = match self.server {
            true => PackRuns::Server,
            false => PackRuns::Client,
        };
        let mods = flows::modpack::mods_of(launcher, &profile, runs)?;
        Ok((profile, runs, mods))
    }
}

#[derive(Args)]
pub struct SwitchArgs {
    /// Name of the pack (or its project id).
    pack: String,
    #[command(flatten)]
    whose: Whose,
    /// Also switch the mods outside of the pack that need it off, or those
    /// that it needs on.
    #[arg(long)]
    with_needed: bool,
}

#[derive(Subcommand)]
pub enum ModpackAction {
    /// Search for modpacks. The address of a pack's page finds that pack.
    Search {
        text: Vec<String>,
        #[arg(long, default_value = "modrinth")]
        source: ModSource,
        /// Only packs that can be added to this profile (name or id).
        #[arg(long)]
        profile: Option<String>,
        /// Only packs for this Minecraft version.
        #[arg(long, conflicts_with = "profile")]
        minecraft: Option<String>,
        #[arg(long, default_value_t = 20)]
        limit: u32,
        #[arg(long, default_value_t = 0)]
        offset: u32,
        /// Print the results as JSON.
        #[arg(long)]
        json: bool,
    },
    /// Import a modpack as a new profile: the pack's Minecraft version and
    /// mod loader, its mods and its other files. The game itself is
    /// installed at the first launch (or with `ferrite profile install`).
    Import {
        /// A `.mrpack` or CurseForge modpack zip, or `modrinth:<slug>` /
        /// `curseforge:<slug>` (or project id) to download it.
        pack: String,
        /// Version to download: a Modrinth version id or version number,
        /// or a CurseForge file id (default: the newest release).
        #[arg(long)]
        version: Option<String>,
        /// Name of the new profile (default: the pack's name).
        #[arg(long)]
        name: Option<String>,
        /// Leave out the files the pack marks as optional.
        #[arg(long)]
        no_optional: bool,
        /// Look in this folder for files that have to be downloaded by
        /// hand (repeatable), e.g. your Downloads folder.
        #[arg(long = "from")]
        from: Vec<PathBuf>,
        /// Select the new profile.
        #[arg(long)]
        select: bool,
        /// Import even when the pack's Minecraft or loader version could
        /// not be found in the version lists.
        #[arg(long)]
        force: bool,
        /// Only show what would be imported.
        #[arg(long)]
        dry_run: bool,
    },
    /// Add a modpack to a profile, beside the mods it has. The pack has to
    /// be for the profile's Minecraft version and mod loader. Mods and
    /// files that are there already stay as they are.
    Add {
        /// As for `import`.
        pack: String,
        /// As for `import` (default: the newest release that fits).
        #[arg(long)]
        version: Option<String>,
        #[command(flatten)]
        whose: Whose,
        /// Leave out the files the pack marks as optional.
        #[arg(long)]
        no_optional: bool,
        /// Look in this folder for files that have to be downloaded by
        /// hand (repeatable), e.g. your Downloads folder.
        #[arg(long = "from")]
        from: Vec<PathBuf>,
        /// Only show what would be added.
        #[arg(long)]
        dry_run: bool,
    },
    /// Switch all mods of a modpack off. Those that other mods need stay on.
    Off(SwitchArgs),
    /// Switch a modpack on again, without the mods that were off before.
    On(SwitchArgs),
    /// Remove a modpack: its mods and its files, except those that were
    /// changed since and mods that others need.
    Remove {
        /// Name of the pack (or its project id).
        pack: String,
        #[command(flatten)]
        whose: Whose,
        /// Only show what would be removed.
        #[arg(long)]
        dry_run: bool,
    },
    /// Put the newest version of a modpack in place as a whole. Mods that
    /// you changed, removed or added stay as they are, and so do settings
    /// that were changed. Worlds are not touched.
    Update(modpack_update::UpdateArgs),
    /// Go back to the version of a modpack from before its last update.
    Undo(modpack_update::UndoArgs),
    /// Make the update of a modpack again that was undone.
    Redo(modpack_update::UndoArgs),
    /// Show the modpacks in a profile, and the files that still have to be
    /// downloaded by hand.
    Status {
        #[command(flatten)]
        whose: Whose,
    },
    /// Put files of the profile's modpack that had to be downloaded by
    /// hand in place. Files are recognised by their checksum, so a
    /// browser that renamed them does not matter.
    Fill {
        /// Profile (name or id); defaults to the selected one.
        #[arg(long)]
        profile: Option<String>,
        /// Folder with the downloaded files (repeatable; default: your
        /// Downloads folder).
        #[arg(long = "from")]
        from: Vec<PathBuf>,
        /// Stay and put each file in place when its download is finished,
        /// until none is missing.
        #[arg(long)]
        watch: bool,
    },
}

fn parse_source(pack: &str, version: Option<String>) -> Result<PackSource> {
    let path = PathBuf::from(pack);
    if path.is_file() {
        if version.is_some() {
            bail!("--version only applies to packs downloaded from Modrinth or CurseForge");
        }
        return Ok(PackSource::File(path));
    }
    match (pack_reference(pack), version) {
        (Some((ModSource::Modrinth, project)), version) => {
            Ok(PackSource::Modrinth { project, version })
        }
        (Some((ModSource::CurseForge, project)), file) => {
            Ok(PackSource::CurseForge { project, file })
        }
        (None, _) => bail!(
            "{pack:?} is not a file; to download a pack, write modrinth:<slug> or \
             curseforge:<slug>, or the address of its page"
        ),
    }
}

pub fn run(mut cfg: LauncherConfig, action: ModpackAction) -> Result<()> {
    if let ModpackAction::Update(args) = &action {
        cfg.shown_versions = args.shown.into();
    }
    let launcher = Launcher::new(cfg);
    let result = match action {
        ModpackAction::Import {
            pack,
            version,
            name,
            no_optional,
            from,
            select,
            force,
            dry_run,
        } => {
            let source = parse_source(&pack, version)?;
            import(
                &launcher,
                &source,
                name.as_deref(),
                no_optional,
                &from,
                select,
                force,
                dry_run,
            )
        }
        ModpackAction::Search {
            text,
            source,
            profile,
            minecraft,
            limit,
            offset,
            json,
        } => {
            let mut query = ModpackQuery::new(text.join(" "));
            query.game_version = minecraft;
            if let Some(profile) = profile {
                let mods = launcher.mods(&resolve(&launcher, Some(&profile))?)?;
                query.game_version = Some(mods.target().game_version.clone());
                query.loader = Some(mods.target().loader);
            }
            (query.limit, query.offset) = (limit, offset);
            search(&launcher, source, &query, json)
        }
        ModpackAction::Add {
            pack,
            version,
            whose,
            no_optional,
            from,
            dry_run,
        } => {
            let source = parse_source(&pack, version)?;
            add(&launcher, &source, &whose, no_optional, &from, dry_run)
        }
        ModpackAction::Off(args) => switch(&launcher, &args, false),
        ModpackAction::On(args) => switch(&launcher, &args, true),
        ModpackAction::Remove {
            pack,
            whose,
            dry_run,
        } => remove(&launcher, &pack, &whose, dry_run),
        ModpackAction::Update(args) => modpack_update::update(&launcher, &args),
        ModpackAction::Undo(args) => modpack_update::undo(&launcher, &args, false),
        ModpackAction::Redo(args) => modpack_update::undo(&launcher, &args, true),
        ModpackAction::Status { whose } => status(&launcher, &whose),
        ModpackAction::Fill {
            profile,
            from,
            watch,
        } => {
            let profile = resolve(&launcher, profile.as_deref())?;
            let dirs = if from.is_empty() {
                flows::modpack::default_downloads()
            } else {
                from
            };
            if dirs.is_empty() {
                bail!("no Downloads folder found; say where the files are with --from <folder>");
            }
            let report = launcher.fill_modpack(&profile, &dirs)?;
            if watch && !report.missing.is_empty() {
                return watch_downloads(&launcher, &profile, &dirs, report);
            }
            print_fill(&report, &profile);
            if report.missing.is_empty() {
                print_all_there(&report, &profile);
            } else {
                print_blocked(&report.missing, &profile);
            }
            match report.failed.len() {
                0 => Ok(()),
                n => bail!("{n} file(s) could not be put in place"),
            }
        }
    };
    result.map_err(crate::mods::hint)
}

fn resolve(launcher: &Launcher, profile: Option<&str>) -> Result<Profile> {
    launcher
        .profiles()
        .resolve(profile)
        .context("no profile given and none selected (use --profile)")
}

#[allow(clippy::too_many_arguments)]
fn import(
    launcher: &Launcher,
    source: &PackSource,
    name: Option<&str>,
    no_optional: bool,
    from: &[PathBuf],
    select: bool,
    force: bool,
    dry_run: bool,
) -> Result<()> {
    let progress = progress::Printer::new();
    let cancel = CancelToken::new();
    if !matches!(source, PackSource::File(_)) {
        eprintln!("Downloading the modpack...");
    }
    let mut pack =
        launcher.open_modpack(source, None, &cancel, &|p| progress.download("modpack", p))?;
    progress.finish();
    eprintln!("Reading {}...", pack.archive.info().title());
    let plan = launcher.plan_modpack(&mut pack, no_optional)?;
    print_plan(&plan, |mb| match launcher.memory_for_pack(mb) {
        PackMemory::Own { less: false, .. } => "; the profile is set to that".to_owned(),
        PackMemory::Own { mb, less: true } => {
            format!("; the profile gets {mb} MiB, as this computer has no more to give")
        }
        PackMemory::Default { mb } => {
            format!("; the default for all profiles, {mb} MiB, is enough")
        }
    });

    let (candidate, _) = launcher.modpack_profile(&plan, name)?;
    crate::profile::check_versions(launcher, &candidate, force)?;
    if dry_run {
        println!(
            "Would create the profile {:?} ({} {}).",
            candidate.name,
            candidate.version,
            candidate.loader_label()
        );
        return Ok(());
    }

    let dirs = if from.is_empty() {
        flows::modpack::default_downloads()
    } else {
        from.to_vec()
    };
    let imported =
        flows::modpack::import(launcher, &mut pack, &plan, name, &dirs, &cancel, &|e| {
            print_event(&progress, &e)
        })?;
    progress.finish();
    let profile = &imported.profile;
    if select {
        launcher.profiles().select(&profile.id)?;
    }
    println!(
        "Imported {} as the profile {:?} (id {}): {} {}.",
        plan.info.title(),
        profile.name,
        profile.id,
        profile.version,
        profile.loader_label()
    );

    if let Some(report) = &imported.filled {
        for (path, src) in &report.placed {
            println!("Put {path} in place from {}", src.display());
        }
    }
    let blocked = imported.missing();
    if blocked.is_empty() {
        println!("Start it with `ferrite profile launch {}`.", profile.id);
    } else {
        print_blocked(blocked, profile);
    }
    Ok(())
}

pub fn print_event(progress: &progress::Printer, event: &ImportEvent) {
    match event {
        ImportEvent::Download(p) => progress.download("pack files", p),
        ImportEvent::Overrides { done, total } if done == total => {
            progress.finish();
            eprintln!("  copied {total} file(s) from the pack's overrides");
        }
        ImportEvent::Overrides { .. } => {}
    }
}

/// `memory` says what the profile has when that much is recommended.
fn print_plan(plan: &ImportPlan, memory: impl Fn(u32) -> String) {
    let info = &plan.info;
    let loader = info
        .loader
        .as_ref()
        .map_or("no mod loader".to_owned(), |l| l.to_string());
    eprintln!(
        "{} ({} modpack): Minecraft {}, {loader}",
        info.title(),
        info.format,
        info.minecraft
    );
    if let Some(author) = &info.author {
        eprintln!("  by {author}");
    }
    eprintln!(
        "  {} file(s) to download ({:.1} MiB), {} file(s) in the overrides",
        plan.files.len(),
        plan.download_bytes() as f64 / 1048576.0,
        plan.override_files
    );
    let optional: Vec<&str> = plan
        .files
        .iter()
        .filter(|f| f.side == ferrite_launcher::PackSide::Optional)
        .map(|f| f.path.as_str())
        .collect();
    if !optional.is_empty() {
        let names: Vec<&str> = optional
            .iter()
            .take(5)
            .map(|p| p.rsplit('/').next().unwrap_or(p))
            .collect();
        let more = optional.len().saturating_sub(names.len());
        eprintln!(
            "  {} optional file(s) installed (leave them out with --no-optional): {}{}",
            optional.len(),
            names.join(", "),
            if more > 0 {
                format!(" and {more} more")
            } else {
                String::new()
            }
        );
    }
    for l in &plan.left_out {
        let why = match l.reason {
            LeftOutReason::ServerOnly => "only for servers",
            LeftOutReason::ClientOnly => "only for the game",
            LeftOutReason::Optional => "optional, left out with --no-optional",
            LeftOutReason::Disabled => "switched off by the pack's author",
        };
        eprintln!("  not installed: {} ({why})", l.what);
    }
    if !plan.blocked.is_empty() {
        eprintln!(
            "  {} file(s) may not be downloaded by other launchers and have to be downloaded by hand (listed at the end)",
            plan.blocked.len()
        );
    }
    if let Some(mb) = plan.recommended_ram_mb {
        eprintln!("  the pack recommends {mb} MiB of memory{}", memory(mb));
    }
    for note in &plan.notes {
        eprintln!("warning: {note}");
    }
}

pub fn print_blocked(blocked: &[BlockedFile], profile: &Profile) {
    print_list(blocked);
    println!(
        "Then run `ferrite modpack fill --profile {} --from <folder with the files>` \
         (without --from, your Downloads folder is searched; with --watch, it puts each file \
         in place as it arrives). The game may not start without them.",
        profile.id
    );
}

fn print_list(blocked: &[BlockedFile]) {
    println!();
    println!(
        "{} file(s) of the pack were NOT installed: their authors only allow downloads from CurseForge itself.",
        blocked.len()
    );
    println!("Download each one from its page (keep the file name the site gives you):");
    for b in blocked {
        let title = b.title.as_deref().unwrap_or(b.file_name());
        let page = b.page_url.as_deref().unwrap_or("(no page known)");
        println!("  - {title}: {} -> {page}", b.file_name());
    }
}

fn print_fill(report: &FillReport, profile: &Profile) {
    for (path, src) in &report.placed {
        println!("Put {path} in place from {}", src.display());
    }
    for (path, src) in &report.mismatched {
        println!(
            "warning: {} has the name of {path} but other contents; it was not used",
            src.display()
        );
    }
    for (path, src) in &report.occupied {
        println!(
            "warning: {path} was not put in place from {}: another file is there \
             (`ferrite modpack fill --profile {}` replaces it)",
            src.display(),
            profile.id
        );
    }
    for (path, why) in &report.failed {
        println!("warning: {path} could not be put in place: {why}");
    }
}

fn print_all_there(report: &FillReport, profile: &Profile) {
    if report.placed.is_empty() && report.already_there.is_empty() {
        println!("Nothing is missing.");
    } else {
        println!(
            "All files are in place. Start it with `ferrite profile launch {}`.",
            profile.id
        );
    }
}

/// Put the files that `first` still misses in place as they arrive in
/// `dirs`. Ends when none is missing (or with Ctrl+C).
fn watch_downloads(
    launcher: &Launcher,
    profile: &Profile,
    dirs: &[PathBuf],
    first: FillReport,
) -> Result<()> {
    print_fill(&first, profile);
    print_list(&first.missing);
    let watched: Vec<String> = dirs.iter().map(|d| d.display().to_string()).collect();
    println!(
        "Watching {}: each file is put in place when its download is finished. Ctrl+C stops.",
        watched.join(", ")
    );
    let mut downloads = Downloads::default();
    // Each problem is told once, not at every look.
    let mut told = FillReport {
        mismatched: first.mismatched,
        failed: first.failed,
        ..Default::default()
    };
    let mut unreadable = Vec::new();
    loop {
        std::thread::sleep(flows::downloads::INTERVAL);
        for (dir, e) in downloads.look(dirs) {
            if !unreadable.contains(&dir) {
                println!("warning: {} cannot be read: {e}", dir.display());
                unreadable.push(dir);
            }
        }
        let report = launcher.fill_modpack_from(profile, &mut downloads, Filling::ByItself)?;
        let new = FillReport {
            mismatched: unseen(&report.mismatched, &mut told.mismatched),
            occupied: unseen(&report.occupied, &mut told.occupied),
            failed: unseen(&report.failed, &mut told.failed),
            ..report
        };
        print_fill(&new, profile);
        if new.missing.is_empty() {
            print_all_there(&new, profile);
            return Ok(());
        }
        let arrived = new.placed.len() + new.already_there.len();
        if arrived > 0 {
            println!("{} file(s) still missing.", new.missing.len());
        }
    }
}

/// Those of `now` that are not in `told`, which has them all afterwards.
fn unseen<T: Clone + PartialEq>(now: &[T], told: &mut Vec<T>) -> Vec<T> {
    let new: Vec<T> = now.iter().filter(|n| !told.contains(n)).cloned().collect();
    told.extend(new.iter().cloned());
    new
}

fn search(launcher: &Launcher, source: ModSource, query: &ModpackQuery, json: bool) -> Result<()> {
    let page = launcher.search_modpacks(source, query)?;
    if json {
        println!("{}", serde_json::to_string_pretty(&page.hits)?);
        return Ok(());
    }
    let count = page.total.map_or_else(|| "?".to_owned(), |t| t.to_string());
    let version = query.game_version.as_ref();
    let version = version.map_or(String::new(), |v| format!(" for Minecraft {v}"));
    let loader = query.loader.map_or(String::new(), |l| format!(" with {l}"));
    eprintln!("{count} modpacks on {source}{version}{loader}:");
    for p in &page.hits {
        println!(
            "  {:<32} {:<24} {:>10} downloads  {}",
            crate::mods::truncate(&p.title, 32),
            p.slug.as_deref().unwrap_or(&p.id),
            p.downloads,
            crate::mods::truncate(&p.summary, 60)
        );
    }
    if page.hits.is_empty() {
        eprintln!("Nothing found.");
    } else {
        let source = source.key();
        eprintln!(
            "Make a profile of one with `ferrite modpack import {source}:<slug>`, or add it to \
             one with `ferrite modpack add {source}:<slug>`."
        );
    }
    Ok(())
}

fn add(
    launcher: &Launcher,
    source: &PackSource,
    whose: &Whose,
    no_optional: bool,
    from: &[PathBuf],
    dry_run: bool,
) -> Result<()> {
    let (profile, runs, _) = whose.open(launcher)?;
    let progress = progress::Printer::new();
    let cancel = CancelToken::new();
    let mut prepared = flows::modpack::prepare_add(
        launcher,
        source,
        &profile,
        runs,
        no_optional,
        &cancel,
        &|p| progress.download("modpack", p),
    )?;
    progress.finish();
    print_plan(&prepared.plan.import, |mb| {
        match launcher.memory_now(&profile, runs) {
            Some(now) if now < mb => format!("; there are only {now} MiB now"),
            _ => String::new(),
        }
    });
    print_already(&prepared.plan.already);
    let title = prepared.plan.import.info.title();
    let place = place_name(&profile, runs);
    if dry_run {
        println!("Would add {title} to {place}.");
        return Ok(());
    }
    let dirs = if from.is_empty() {
        flows::modpack::default_downloads()
    } else {
        from.to_vec()
    };
    let known = prepared.plan.already.len();
    let on_event = |e| print_event(&progress, &e);
    let added = flows::modpack::add(launcher, &mut prepared, &profile, &dirs, &cancel, &on_event);
    let (added, filled) = added?;
    progress.finish();
    print_already(&added.already[known..]);
    for name in &added.client_only {
        println!("Left out {name}: it only runs in the game");
    }
    for path in &added.kept {
        println!("Kept your own {path}; the pack has another");
    }
    let mods = added.record.files.iter().filter(|p| p.is_in("mods"));
    println!("Added {title} to {place}: {} mod(s).", mods.count());
    let filled = filled.unwrap_or_default();
    for (path, src) in &filled.placed {
        println!("Put {path} in place from {}", src.display());
    }
    let missing = match filled.placed.is_empty() && filled.missing.is_empty() {
        true => added.record.blocked,
        false => filled.missing,
    };
    if !missing.is_empty() {
        print_blocked(&missing, &profile);
    }
    Ok(())
}

pub fn place_name(profile: &Profile, runs: PackRuns) -> String {
    match runs {
        PackRuns::Client => profile.name.clone(),
        PackRuns::Server => format!("the server of {}", profile.name),
    }
}

fn print_already(already: &[modpacks::AlreadyThere]) {
    for a in already {
        let off = if a.off { " (switched off)" } else { "" };
        println!("Already there: {}{off}", a.title);
    }
}

pub fn find_pack(mods: &ModManager, name: &str) -> Result<Modpack> {
    let packs = modpacks::modpacks(mods)?;
    if let Some(pack) = modpacks::find(&packs, name) {
        return Ok(pack.clone());
    }
    let names: Vec<&str> = packs.iter().map(|p| p.record.name.as_str()).collect();
    match names.as_slice() {
        [] => bail!("no modpack {name:?}; there is none here"),
        _ => bail!("no modpack {name:?}; there is {}", names.join(", ")),
    }
}

fn switch(launcher: &Launcher, args: &SwitchArgs, on: bool) -> Result<()> {
    let (profile, runs, mods) = args.whose.open(launcher)?;
    let pack = find_pack(&mods, &args.pack)?;
    let plan = modpacks::plan_switch(&mods, &pack.key, on)?;
    let outside = match args.with_needed {
        true => Outside::Switch,
        false => Outside::Leave,
    };
    if !args.with_needed {
        for a in &plan.needed {
            println!("Stays on: {} ({} needs it)", a.title, a.because.join(", "));
        }
        for a in plan.outside.iter().filter(|_| on) {
            let because = a.because.join(", ");
            eprintln!(
                "warning: {} is off, and {because} needs it (--with-needed switches it on)",
                a.title
            );
        }
    }
    for title in &plan.stay_off {
        println!("Stays off: {title} (it was off before)");
    }
    let changed = modpacks::switch(&mods, &plan, outside)?;
    println!(
        "Switched {} {} in {}: {} mod(s).",
        pack.record.name,
        if on { "on" } else { "off" },
        place_name(&profile, runs),
        changed.len()
    );
    Ok(())
}

fn remove(launcher: &Launcher, name: &str, whose: &Whose, dry_run: bool) -> Result<()> {
    let (profile, runs, mods) = whose.open(launcher)?;
    let pack = find_pack(&mods, name)?;
    let plan = modpacks::plan_remove(&mods, &pack.key)?;
    for a in &plan.needed {
        println!("Stays: {} ({} needs it)", a.title, a.because.join(", "));
    }
    for m in &plan.other_packs {
        println!("Stays: {} (another modpack has it too)", m.title);
    }
    for path in &plan.changed {
        println!("Stays: {path} (it was changed)");
    }
    if plan.settings_stay {
        println!("The settings that came with the pack stay.");
    }
    let what = format!(
        "{} from {}: {} mod(s), {} other file(s)",
        pack.record.name,
        place_name(&profile, runs),
        plan.mods.len(),
        plan.packs.len() + plan.files.len()
    );
    if dry_run {
        println!("Would remove {what}.");
        return Ok(());
    }
    launcher.remove_modpack(&profile, &mods, &plan)?;
    println!("Removed {what}.");
    Ok(())
}

fn status(launcher: &Launcher, whose: &Whose) -> Result<()> {
    let profile = resolve(launcher, whose.profile.as_deref())?;
    if profile.loader.is_none() {
        // A pack without mods, which a profile without a loader can have.
        match launcher.modpack_record(&profile)? {
            Some(record) => print_record(&record, &profile.name),
            None => println!("No modpack in {}.", profile.name),
        }
        return Ok(());
    }
    let (profile, runs, mods) = whose.open(launcher)?;
    let packs = modpacks::modpacks(&mods)?;
    if packs.is_empty() {
        println!("No modpack in {}.", place_name(&profile, runs));
    }
    for (i, pack) in packs.iter().enumerate() {
        if i > 0 {
            println!();
        }
        print_record(&pack.record, &place_name(&profile, runs));
        let off = pack.members.iter().filter(|m| m.off).count();
        let state = match pack.state() {
            PackState::On => String::new(),
            PackState::Partly => format!(", {off} of them off"),
            PackState::Off => ", the pack is off".to_owned(),
        };
        println!("  mods      {}{state}", pack.members.len());
        if pack.record.blocked.is_empty() {
            println!("  missing   none");
        } else {
            print_blocked(&pack.record.blocked, &profile);
        }
    }
    Ok(())
}

fn print_record(r: &PackRecord, place: &str) {
    let source = match (r.format, &r.project_id) {
        (PackFormat::Modrinth, Some(id)) => format!("Modrinth project {id}"),
        (PackFormat::CurseForge, Some(id)) => format!("CurseForge project {id}"),
        (format, None) => format!("a {format} pack file"),
    };
    println!("{} in {place}", r.title());
    println!("  from      {source}");
    println!(
        "  for       Minecraft {}{}",
        r.minecraft,
        r.loader
            .as_ref()
            .map(|l| format!(
                ", {} {}",
                l.kind,
                l.version.as_deref().unwrap_or("(newest)")
            ))
            .unwrap_or_default()
    );
    println!("  files     {}", r.files.len());
    if !r.left_out.is_empty() {
        let list: Vec<&str> = r.left_out.iter().map(|p| p.as_str()).collect();
        println!("  left out  {}", list.join(", "));
    }
}
