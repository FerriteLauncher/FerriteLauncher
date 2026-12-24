//! `ferrite modpack ...`: import Modrinth and CurseForge modpacks as new
//! profiles, show what was imported, and put files that had to be
//! downloaded by hand in place.

use std::path::PathBuf;

use anyhow::{Context, Result, bail};
use clap::Subcommand;
use ferrite_launcher::{
    BlockedFile, Downloads, FillReport, Filling, ImportEvent, ImportPlan, Launcher, LauncherConfig,
    LeftOutReason, PackFormat, PackRecord, PackSource, Profile,
};
use ferrite_net::download::CancelToken;

use crate::progress;
use ferrite_app::flows;

#[derive(Subcommand)]
pub enum ModpackAction {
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
    /// Show the modpack imported into a profile, and the files that still
    /// have to be downloaded by hand.
    Status {
        /// Profile (name or id); defaults to the selected one.
        #[arg(long)]
        profile: Option<String>,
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
    match pack.split_once(':') {
        Some(("modrinth", project)) if !project.is_empty() => Ok(PackSource::Modrinth {
            project: project.to_owned(),
            version,
        }),
        Some(("curseforge", project)) if !project.is_empty() => Ok(PackSource::CurseForge {
            project: project.to_owned(),
            file: version,
        }),
        _ => bail!(
            "{pack:?} is not a file; to download a pack, write modrinth:<slug> or curseforge:<slug>"
        ),
    }
}

pub fn run(cfg: LauncherConfig, action: ModpackAction) -> Result<()> {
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
        ModpackAction::Status { profile } => status(&launcher, profile.as_deref()),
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
    let mut pack = launcher.open_modpack(source, &cancel, &|p| progress.download("modpack", p))?;
    progress.finish();
    eprintln!("Reading {}...", pack.archive.info().title());
    let plan = launcher.plan_modpack(&mut pack, no_optional)?;
    print_plan(&plan);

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
    let imported = flows::modpack::import(
        launcher,
        &mut pack,
        &plan,
        name,
        &dirs,
        &cancel,
        &|e| match e {
            ImportEvent::Download(p) => progress.download("pack files", &p),
            ImportEvent::Overrides { done, total } if done == total => {
                progress.finish();
                eprintln!("  copied {total} file(s) from the pack's overrides");
            }
            ImportEvent::Overrides { .. } => {}
        },
    )?;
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

fn print_plan(plan: &ImportPlan) {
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
        eprintln!("  the pack recommends {mb} MiB of memory; the profile is set to that");
    }
    for note in &plan.notes {
        eprintln!("warning: {note}");
    }
}

fn print_blocked(blocked: &[BlockedFile], profile: &Profile) {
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

fn status(launcher: &Launcher, profile: Option<&str>) -> Result<()> {
    let profile = resolve(launcher, profile)?;
    let Some(record) = launcher.modpack_record(&profile)? else {
        println!("No modpack was imported into {}.", profile.name);
        return Ok(());
    };
    print_record(&record, &profile);
    Ok(())
}

fn print_record(r: &PackRecord, profile: &Profile) {
    let source = match (r.format, &r.project_id) {
        (PackFormat::Modrinth, Some(id)) => format!("Modrinth project {id}"),
        (PackFormat::CurseForge, Some(id)) => format!("CurseForge project {id}"),
        (format, None) => format!("a {format} pack file"),
    };
    println!(
        "{}{} in {}",
        r.name,
        r.version
            .as_deref()
            .map(|v| format!(" {v}"))
            .unwrap_or_default(),
        profile.name
    );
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
    if r.blocked.is_empty() {
        println!("  missing   none");
    } else {
        print_blocked(&r.blocked, profile);
    }
}
