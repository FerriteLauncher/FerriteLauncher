//! `ferrite mod ...`: search Modrinth and CurseForge, and add, list,
//! update, check and remove the mods of a profile that has a mod loader.

use std::path::PathBuf;

use anyhow::{Context, Result, bail};
use clap::{Args, Subcommand};
use ferrite_launcher::modpacks;
use ferrite_launcher::{
    Channel, InstallPlan, InstallRequest, JarNews, JarWay, Launcher, LauncherConfig, LauncherError,
    ModChanges, ModListError, ModListFormat, ModManager, ModSource, ModUpdate, ModpackError,
    ModsError, PackRuns, PacksError, Profile, ProviderError, ShownVersions, Update,
};
use ferrite_net::download::CancelToken;

use crate::progress;
use ferrite_app::flows;
use ferrite_app::flows::mods::PlanAction;

#[derive(Subcommand)]
pub enum ModAction {
    /// Search for mods that fit the profile's Minecraft version and loader.
    Search {
        /// Search text (may be empty to list popular mods).
        #[arg(num_args = 0..)]
        query: Vec<String>,
        #[command(flatten)]
        common: Common,
        /// Results per page.
        #[arg(long, default_value_t = 10)]
        limit: u32,
        /// Skip this many results.
        #[arg(long, default_value_t = 0)]
        offset: u32,
        /// Print the results as JSON.
        #[arg(long)]
        json: bool,
    },
    /// List the versions of a mod that fit the profile, newest first.
    Versions {
        /// Project id or slug (prefix with `modrinth:` or `curseforge:` to
        /// pick the source).
        project: String,
        #[command(flatten)]
        common: Common,
        /// Also those for other Minecraft versions and loaders.
        #[arg(long)]
        incompatible: bool,
    },
    /// Download mods into the profile, or copy `.jar` files there, with
    /// their required dependencies.
    ///
    /// A file is recognised by its contents: one that Modrinth or CurseForge
    /// knows is updated like a downloaded mod. An older copy of the same mod
    /// makes way.
    Add {
        /// Project ids or slugs (prefix with `modrinth:` or `curseforge:`
        /// to pick the source), or paths of `.jar` files.
        #[arg(required = true)]
        projects: Vec<String>,
        #[command(flatten)]
        common: Common,
        /// Install this version (Modrinth version id, CurseForge file id)
        /// instead of the newest fitting one. Only with one project.
        #[arg(long)]
        version: Option<String>,
        #[command(flatten)]
        shown: Shown,
        /// Do not install required dependencies.
        #[arg(long)]
        no_deps: bool,
        /// Only show what would be installed.
        #[arg(long)]
        dry_run: bool,
    },
    /// List the mods installed in the profile.
    List {
        #[arg(long)]
        profile: Option<String>,
        /// Print the record as JSON.
        #[arg(long)]
        json: bool,
    },
    /// Update installed mods to the newest version. The mods of a modpack
    /// are left out: `ferrite modpack update` updates the pack.
    Update {
        /// Only these mods (name, slug, project id or file name), and those
        /// that do not fit their new versions otherwise.
        mods: Vec<String>,
        #[arg(long)]
        profile: Option<String>,
        #[command(flatten)]
        shown: Shown,
        /// Only show available updates.
        #[arg(long)]
        check: bool,
    },
    /// Put another version of an installed mod in its place, a newer or an
    /// older one. Works for the mods of a modpack too.
    Change {
        /// Name, slug, project id or file name of the installed mod.
        r#mod: String,
        /// The version: its id or number, as `versions` lists them. The
        /// newest one by default.
        #[arg(long)]
        version: Option<String>,
        #[arg(long)]
        profile: Option<String>,
        #[command(flatten)]
        shown: Shown,
        /// Only show what would change.
        #[arg(long)]
        check: bool,
    },
    /// Switch mods off without removing them. The jar stays in the mods
    /// folder with `.disabled` behind its name, which the loaders pass over
    /// and other launchers know too.
    Off(SwitchArgs),
    /// Switch mods on again.
    On(SwitchArgs),
    /// Go back to the mods from before the last update, without a
    /// download. Worlds, settings and mods added since stay as they are.
    /// Updates made before the game ran well again are undone together.
    Undo(crate::undo::UndoArgs),
    /// Make the update again that `undo` took back.
    Redo(crate::undo::UndoArgs),
    /// Put the files in the mods folder back as they were when the last
    /// sandboxed game of the profile started: what the game changed or
    /// removed comes back from the copies kept outside the game folder, and
    /// what it added is moved out of the mods folder.
    Restore {
        #[arg(long)]
        profile: Option<String>,
        /// Only show what would change.
        #[arg(long)]
        check: bool,
    },
    /// Check that every mod in the profile's mods folder has what it
    /// requires (other mods, Minecraft, the loader, Java) in a fitting
    /// version, and that no incompatible mods are installed. Installs
    /// nothing. Exits with an error when there are errors.
    Check {
        #[arg(long)]
        profile: Option<String>,
        /// Also show notes about missing optional mods and jars without
        /// problems.
        #[arg(long, short)]
        verbose: bool,
        /// Print the report as JSON.
        #[arg(long)]
        json: bool,
    },
    /// Dependency overrides: make the loader ignore what a mod declares
    /// about another mod, without changing the mod's jar.
    Override {
        #[command(subcommand)]
        action: crate::overrides::OverrideAction,
    },
    /// Mods that are built from a project of yours: give its folder, the
    /// command that builds it and where the jar is then.
    Project {
        #[command(subcommand)]
        action: crate::mod_projects::ProjectAction,
    },
    /// Find the mod behind a problem: the game is started again and again
    /// with parts of the mods, in a copy of the game directory, until it is
    /// clear which one causes it. The profile's own files stay as they are.
    Culprit {
        #[command(subcommand)]
        action: crate::culprit::CulpritAction,
    },
    /// Write the profile's mods as a mod list another launcher can read:
    /// a Modrinth .mrpack (default) or a CurseForge modpack zip. The list
    /// names where each mod comes from; it holds no jar files, so mods
    /// the source does not know (built or downloaded by hand from
    /// elsewhere) are left out and named.
    Export {
        #[arg(long)]
        profile: Option<String>,
        /// modrinth or curseforge.
        #[arg(long, default_value = "modrinth", value_parser = parse_format)]
        format: ModListFormat,
        /// Where to write it (default: the profile's name in the current
        /// folder, with .mrpack or .zip).
        #[arg(long, short)]
        output: Option<std::path::PathBuf>,
        /// Only show what the list would name.
        #[arg(long)]
        dry_run: bool,
    },
    /// Add the mods of a mod list (a Modrinth .mrpack or a CurseForge
    /// modpack zip) to the profile, with their dependencies. Versions are
    /// checked against the profile; a listed version that does not fit is
    /// replaced by the newest fitting one. Mods already installed stay as
    /// they are, and files of the list's overrides are not copied.
    Import {
        /// The list file.
        file: std::path::PathBuf,
        #[arg(long)]
        profile: Option<String>,
        /// Leave out mods the list marks as optional.
        #[arg(long)]
        no_optional: bool,
        /// Only show what would be installed.
        #[arg(long)]
        dry_run: bool,
    },
    /// Remove a mod from the profile.
    Remove {
        /// Name, slug, project id or file name of the installed mod.
        r#mod: String,
        #[arg(long)]
        profile: Option<String>,
        /// Only look at mods from this source.
        #[arg(long, value_parser = parse_source)]
        source: Option<ModSource>,
        /// Remove it even if other installed mods require it.
        #[arg(long)]
        force: bool,
        /// Also remove the mods that only this one still needed. They
        /// stay by default: a mod pulled in as a dependency (Sodium with
        /// Iris) may be one you use on its own.
        #[arg(long)]
        with_unused: bool,
        /// Accepted for older scripts; unused mods are kept by default now.
        #[arg(long, hide = true, conflicts_with = "with_unused")]
        keep_deps: bool,
    },
}

#[derive(Args)]
pub struct Common {
    /// Profile (name or id); defaults to the selected one.
    #[arg(long)]
    profile: Option<String>,
    /// Where to search: modrinth (default) or curseforge.
    #[arg(long, value_parser = parse_source, default_value = "modrinth")]
    source: ModSource,
}

/// Which versions the newest is picked from.
#[derive(Args, Clone, Copy)]
pub struct Shown {
    /// Least stable versions to accept: release, beta or alpha.
    #[arg(long, default_value = "release", value_parser = parse_channel)]
    channel: Channel,
    /// Also accept versions for another Minecraft version or loader. The
    /// game may not start with them.
    #[arg(long)]
    incompatible: bool,
}

impl From<Shown> for ShownVersions {
    fn from(shown: Shown) -> Self {
        ShownVersions {
            channel: shown.channel,
            unfit: shown.incompatible,
        }
    }
}

#[derive(Args)]
pub struct SwitchArgs {
    /// Name, slug, project id or file name of the mods.
    #[arg(required = true)]
    mods: Vec<String>,
    #[arg(long)]
    profile: Option<String>,
    /// Also switch the mods that need them off, or those that they need on.
    #[arg(long)]
    with_needed: bool,
    /// Switch only these, although others need them or they need others.
    #[arg(long, conflicts_with = "with_needed")]
    only: bool,
}

pub(crate) fn parse_source(s: &str) -> Result<ModSource, String> {
    s.parse()
}

fn parse_format(s: &str) -> Result<ModListFormat, String> {
    s.parse()
}

pub(crate) fn parse_channel(s: &str) -> Result<Channel, String> {
    s.parse()
}

/// `modrinth:sodium` -> (Modrinth, "sodium"); no prefix -> the default.
pub(crate) fn split_source(spec: &str, default: ModSource) -> (ModSource, &str) {
    if let Some((prefix, rest)) = spec.split_once(':') {
        if let Ok(source) = prefix.parse() {
            return (source, rest);
        }
    }
    (default, spec)
}

pub fn run(mut cfg: LauncherConfig, action: ModAction) -> Result<()> {
    if let ModAction::Update { shown, .. } | ModAction::Change { shown, .. } = &action {
        cfg.shown_versions = (*shown).into();
    }
    let launcher = Launcher::new(cfg);
    let result = match action {
        ModAction::Search {
            query,
            common,
            limit,
            offset,
            json,
        } => search(&launcher, &common, &query.join(" "), limit, offset, json),
        ModAction::Versions {
            project,
            common,
            incompatible,
        } => versions(&launcher, &common, &project, incompatible),
        ModAction::Add {
            projects,
            common,
            version,
            shown,
            no_deps,
            dry_run,
        } => {
            if version.is_some() && projects.len() > 1 {
                bail!("--version needs exactly one project");
            }
            let (profile, mods) = open(&launcher, common.profile.as_deref())?;
            let (files, projects): (Vec<_>, Vec<_>) =
                projects.into_iter().partition(|p| is_local(p));
            let options = AddFiles {
                dependencies: !no_deps,
                incompatible: Some(shown.incompatible),
                dry_run,
            };
            let runs = PackRuns::Client;
            let mut added = add_files(&launcher, runs, &profile, &mods, &files, options)?;
            // One plan for all of them, so shared dependencies are
            // checked together and nothing is downloaded unless every
            // mod can be installed.
            let requests: Vec<InstallRequest> = projects
                .iter()
                .map(|spec| {
                    let (source, project) = split_source(spec, common.source);
                    InstallRequest {
                        source,
                        project: project.to_owned(),
                        version: version.clone(),
                        unfit: shown.incompatible,
                        channel: shown.channel,
                        dependencies: !no_deps,
                    }
                })
                .collect();
            let plan = mods.plan_install_many(&requests)?;
            added += apply(&mods, &plan, dry_run)?;
            if !dry_run {
                println!("{added} mod(s) added to {}.", profile.name);
            }
            Ok(())
        }
        ModAction::List { profile, json } => list(&launcher, profile.as_deref(), json),
        ModAction::Update {
            mods: names,
            profile,
            shown: _,
            check,
        } => update(&launcher, profile.as_deref(), &names, check),
        ModAction::Change {
            r#mod,
            version,
            profile,
            shown: _,
            check,
        } => change(
            &launcher,
            profile.as_deref(),
            &r#mod,
            version.as_deref(),
            check,
        ),
        ModAction::Off(args) => switch(&launcher, &args, false),
        ModAction::On(args) => switch(&launcher, &args, true),
        ModAction::Undo(args) => crate::undo::run(&launcher, &args, false),
        ModAction::Redo(args) => crate::undo::run(&launcher, &args, true),
        ModAction::Restore { profile, check } => restore(&launcher, profile.as_deref(), check),
        ModAction::Check {
            profile,
            verbose,
            json,
        } => check(&launcher, profile.as_deref(), verbose, json),
        ModAction::Override { action } => crate::overrides::run(&launcher, action),
        ModAction::Project { action } => crate::mod_projects::run(&launcher, action),
        ModAction::Culprit { action } => crate::culprit::run(&launcher, action),
        ModAction::Export {
            profile,
            format,
            output,
            dry_run,
        } => export(&launcher, profile.as_deref(), format, output, dry_run),
        ModAction::Import {
            file,
            profile,
            no_optional,
            dry_run,
        } => import(&launcher, profile.as_deref(), &file, no_optional, dry_run),
        ModAction::Remove {
            r#mod,
            profile,
            source,
            force,
            with_unused,
            keep_deps: _,
        } => {
            let (profile, mods) = open(&launcher, profile.as_deref())?;
            if let Ok(project) = launcher.mod_projects(&profile.id).find(&r#mod) {
                if mods.manifest()?.find(&r#mod, source).is_empty() {
                    bail!(
                        "{} is built from a project; take it out with `ferrite mod project remove {}`",
                        project.title(),
                        project.id
                    );
                }
            }
            let removed = mods.remove(&r#mod, source, force, with_unused)?;
            for (i, m) in removed.mods.iter().enumerate() {
                let why = if i == 0 { "" } else { " (no longer needed)" };
                println!("Removed {} {}{why}", m.title, m.version_number);
            }
            println!(
                "{} mod(s) removed from {}.",
                removed.mods.len(),
                profile.name
            );
            if !removed.kept_unused.is_empty() {
                let titles: Vec<&str> = removed
                    .kept_unused
                    .iter()
                    .map(|m| m.title.as_str())
                    .collect();
                let it = if titles.len() == 1 { "it" } else { "them" };
                println!(
                    "Kept {}, which no other mod needs now. Remove {it} with \
                     `ferrite mod remove` if you do not use {it} on its own.",
                    titles.join(", ")
                );
            }
            Ok(())
        }
    };
    result.map_err(hint)
}

/// Add what to do about a missing CurseForge key.
pub(crate) fn hint(e: anyhow::Error) -> anyhow::Error {
    let not_configured = |m: &ModsError| {
        matches!(
            m,
            ModsError::Provider {
                error: ProviderError::NotConfigured { .. },
                ..
            }
        )
    };
    let pack_not_configured = |p: &PacksError| {
        matches!(
            p,
            PacksError::Provider {
                error: ProviderError::NotConfigured { .. },
                ..
            }
        )
    };
    let missing_key = e.chain().any(|c| {
        matches!(
            c.downcast_ref::<ModListError>(),
            Some(ModListError::Provider(ProviderError::NotConfigured { .. }))
        ) || matches!(c.downcast_ref::<ModListError>(), Some(ModListError::Mods(m)) if not_configured(m))
            || c.downcast_ref::<ModsError>().is_some_and(not_configured)
            || c.downcast_ref::<PacksError>().is_some_and(pack_not_configured)
            || matches!(c.downcast_ref::<LauncherError>(), Some(LauncherError::Packs(p)) if pack_not_configured(p))
            || matches!(c.downcast_ref::<LauncherError>(), Some(LauncherError::Mods(m)) if not_configured(m))
            || matches!(
                c.downcast_ref::<LauncherError>(),
                Some(LauncherError::Modpack(ModpackError::Provider(ProviderError::NotConfigured { .. })))
            )
    });
    if missing_key {
        e.context(
            "CurseForge needs an API key: set FERRITE_CURSEFORGE_API_KEY or pass \
             --curseforge-api-key (see docs/usage.md)",
        )
    } else {
        e
    }
}

fn switch(launcher: &Launcher, args: &SwitchArgs, on: bool) -> Result<()> {
    let (profile, mods) = open(launcher, args.profile.as_deref())?;
    let files = flows::mods::files_named(&mods, &args.mods)?;
    let plan = mods.plan_switch(&files, on)?;
    let word = if on { "on" } else { "off" };
    for a in &plan.also {
        let because = a.because.join(", ");
        match on {
            true => eprintln!("{} is off, and {because} needs it", a.title),
            false => eprintln!("{} needs {because}", a.title),
        }
    }
    if !plan.is_plain() && !args.with_needed && !args.only {
        bail!(
            "nothing was switched {word}: pass --with-needed to switch {} {word} too, or --only",
            if plan.also.len() == 1 { "it" } else { "them" }
        );
    }
    for (id, title) in &plan.missing {
        eprintln!("warning: {title} needs the mod `{id}`, which is not installed");
    }
    let files = match args.with_needed {
        true => plan.all_files(),
        false => plan.files,
    };
    let done = modpacks::switch_mods(&mods, &files, on)?;
    for file in &done {
        println!("Switched {word}: {file}");
    }
    println!("{} mod(s) switched {word} in {}.", done.len(), profile.name);
    Ok(())
}

fn check(launcher: &Launcher, profile: Option<&str>, verbose: bool, json: bool) -> Result<()> {
    let profile = launcher
        .profiles()
        .resolve(profile)
        .context("no profile given and none selected (use --profile)")?;
    // The profile's Java setting decides which Java is checked.
    let mut cfg = launcher.config().clone();
    cfg.apply_profile(&profile);
    let report = Launcher::new(cfg).check_mods(&profile)?;
    if json {
        println!("{}", serde_json::to_string_pretty(&report)?);
    } else {
        eprintln!("Checking the mods of {}", profile.name);
        crate::check::print(&report, verbose);
    }
    if report.has_errors() {
        bail!("the mods of {} have {}", profile.name, report.summary());
    }
    Ok(())
}

fn open(launcher: &Launcher, profile: Option<&str>) -> Result<(Profile, ModManager)> {
    let profile = launcher
        .profiles()
        .resolve(profile)
        .context("no profile given and none selected (use --profile)")?;
    let mods = launcher.mods(&profile)?;
    Ok((profile, mods))
}

fn search(
    launcher: &Launcher,
    common: &Common,
    text: &str,
    limit: u32,
    offset: u32,
    json: bool,
) -> Result<()> {
    let (profile, mods) = open(launcher, common.profile.as_deref())?;
    let page = mods.search(common.source, text, limit, offset)?;
    if json {
        println!("{}", serde_json::to_string_pretty(&page.hits)?);
        return Ok(());
    }
    eprintln!(
        "{} results on {} for {} ({}):",
        page.total.map_or_else(|| "?".to_owned(), |t| t.to_string()),
        common.source,
        mods.target(),
        profile.name
    );
    let manifest = mods.manifest()?;
    for p in &page.hits {
        let mark = if manifest.get(p.source, &p.id).is_some() {
            "*"
        } else {
            " "
        };
        println!(
            "{mark} {:<32} {:<24} {:>10} downloads  {}",
            truncate(&p.title, 32),
            p.slug.as_deref().unwrap_or(&p.id),
            p.downloads,
            truncate(&p.summary, 60)
        );
    }
    if page.hits.is_empty() {
        eprintln!("Nothing found.");
    } else {
        eprintln!(
            "Add one with `ferrite mod add {}:<slug>`.",
            common.source.key()
        );
    }
    Ok(())
}

fn versions(launcher: &Launcher, common: &Common, spec: &str, all: bool) -> Result<()> {
    let (_, mods) = open(launcher, common.profile.as_deref())?;
    let (source, project) = split_source(spec, common.source);
    let (project, mut versions) = mods.versions(source, project)?;
    if all {
        versions = mods.versions_of(source, &project.id, true)?;
    }
    if versions.is_empty() {
        println!("{} has no version for {}.", project.title, mods.target());
    }
    for v in versions {
        let mut note = String::new();
        if !v.supports(mods.target()) {
            let made_for = [v.loaders.join(", "), v.game_versions.join(", ")].join(" ");
            note = format!("  (for {made_for})");
        }
        if v.file.url.is_none() {
            note.push_str("  (manual download only)");
        }
        println!(
            "{:<12} {:<8} {:<28} {}{note}",
            v.id,
            v.channel.key(),
            truncate(&v.version_number, 28),
            v.published.get(..10).unwrap_or(&v.published),
        );
    }
    Ok(())
}

/// Whether `spec` is a file and not a project.
pub(crate) fn is_local(spec: &str) -> bool {
    spec.to_ascii_lowercase().ends_with(".jar")
}

/// How [`add_files`] adds.
pub(crate) struct AddFiles {
    pub dependencies: bool,
    /// Also add files that do not fit. `None` when there is no flag for it.
    pub incompatible: Option<bool>,
    pub dry_run: bool,
}

/// Copy the jars `files` into the mods folder of `profile`, or of its server,
/// with what they need. Returns how many mods that added. Nothing changes
/// when one of them does not fit.
pub(crate) fn add_files(
    launcher: &Launcher,
    runs: PackRuns,
    profile: &Profile,
    mods: &ModManager,
    files: &[String],
    options: AddFiles,
) -> Result<usize> {
    if files.is_empty() {
        return Ok(0);
    }
    let paths: Vec<PathBuf> = files.iter().map(PathBuf::from).collect();
    let offer = launcher.offer_jars(runs, profile, &paths)?;
    if offer.maybe_known() {
        for (source, why) in &offer.not_asked {
            eprintln!(
                "warning: could not ask {source} which mods the files are ({why}); one that only \
                 {source} knows gets no updates. Add it again to have it looked up."
            );
        }
    }
    let mut chosen = Vec::new();
    let mut misfits = 0;
    for jar in offer.jars {
        let name = jar.file.name();
        let anyway = options.incompatible == Some(true) && jar.ways.contains(&JarWay::Add);
        let is_double = matches!(jar.news[..], [JarNews::Double(_)]);
        let way = match &jar.ways[0] {
            way @ (JarWay::Add | JarWay::SwitchOn) => way.clone(),
            JarWay::Leave if jar.is_there() || is_double => JarWay::Leave,
            _ if anyway => JarWay::Add,
            _ => {
                misfits += 1;
                JarWay::Leave
            }
        };
        for news in jar.news_for(&way) {
            println!("{name}: {}", news.message(&offer.target));
        }
        if way == JarWay::Leave {
            for other in &jar.ways {
                if let (JarWay::Instead(v), Some(published)) = (other, &jar.file.published) {
                    let (source, id) = (v.source.key(), &published.0);
                    let id = id.slug.as_ref().unwrap_or(&id.id);
                    println!(
                        "{name}: version {} fits; give {source}:{id} in place of the file to \
                         download it.",
                        v.version_number
                    );
                }
            }
            if options.incompatible.is_some() && jar.ways.contains(&JarWay::Add) {
                println!("{name}: --incompatible adds the file all the same.");
            }
        }
        chosen.push((jar, way));
    }
    if misfits > 0 {
        bail!("{misfits} file(s) cannot be added; nothing was changed");
    }
    let update = launcher.plan_jars(runs, profile, &chosen, options.dependencies)?;
    for p in &update.problems {
        let who = p.mod_id.as_deref().unwrap_or(&p.file);
        eprintln!("warning: then {who} {}", p.message());
    }
    apply(mods, &update.plan, options.dry_run)
}

/// Print the plan and, unless `dry_run`, carry it out. Returns how many
/// mods were installed.
pub(crate) fn apply(mods: &ModManager, plan: &InstallPlan, dry_run: bool) -> Result<usize> {
    for m in &plan.unchanged {
        println!("{} {} is already installed.", m.title, m.version_number);
    }
    for m in &plan.mods {
        let action = match flows::mods::action(m) {
            PlanAction::Update { from } => format!("Update {} {from} -> ", m.project.title),
            PlanAction::Reinstall => format!("Reinstall {} ", m.project.title),
            PlanAction::Add => format!("Add {} ", m.project.title),
        };
        let why = m
            .required_by
            .as_deref()
            .map(|t| format!(" (required by {t})"))
            .unwrap_or_default();
        let why = match m.unfit {
            true => format!(" (not made for {}){why}", mods.target()),
            false => why,
        };
        println!(
            "{action}{} [{}] {}{why}",
            m.version.version_number, m.version.channel, m.version.file.file_name
        );
    }
    for j in &plan.jars {
        let version = j.version.as_deref().unwrap_or_default();
        println!(
            "Add {} {version} {} (no source knows it, so it is not updated)",
            j.title, j.file_name
        );
    }
    for l in &plan.leaving {
        let version = l.version.as_deref().unwrap_or_default();
        println!("Take out {} {version} {}", l.title, l.file);
    }
    for s in &plan.switch_on {
        let why = s.required_by.as_ref();
        let why = why
            .map(|t| format!(" (required by {t})"))
            .unwrap_or_default();
        println!("Switch on {}{why}", s.title);
    }
    for note in &plan.notes {
        eprintln!("note: {note}");
    }
    for (source, id, by) in &plan.optional {
        eprintln!(
            "note: {by} can use optional {} project {id} (not installed)",
            source.key()
        );
    }
    for missing in &plan.missing {
        eprintln!("warning: {missing}");
    }
    if dry_run || plan.is_empty() {
        return Ok(0);
    }
    let printer = progress::Printer::new();
    let installed = mods.apply(plan, &CancelToken::new(), &|p| printer.download("mods", p))?;
    printer.finish();
    Ok(installed.len() + plan.jars.len())
}

fn list(launcher: &Launcher, profile: Option<&str>, json: bool) -> Result<()> {
    let (profile, mods) = open(launcher, profile)?;
    if json {
        println!("{}", serde_json::to_string_pretty(&mods.manifest()?)?);
        return Ok(());
    }
    let list = flows::mods::installed(&mods)?;
    println!("Mods of {} ({}):", profile.name, list.target);
    if list.rows.is_empty() {
        println!("  none yet; find some with `ferrite mod search <text>`");
    }
    for row in &list.rows {
        let m = &row.installed;
        let mut notes = Vec::new();
        if !row.required_by.is_empty() {
            notes.push(format!("required by {}", row.required_by.join(", ")));
        }
        if m.unfit {
            notes.push(format!("not made for {}", list.target));
        }
        if row.other_target {
            notes.push(format!("picked for {}; run `ferrite mod update`", m.target));
        }
        if m.off {
            notes.push("off".to_owned());
        }
        if row.file_missing {
            notes.push("file missing; run `ferrite mod update` or add it again".to_owned());
        }
        let notes = if notes.is_empty() {
            String::new()
        } else {
            format!("  ({})", notes.join(", "))
        };
        println!(
            "  {:<28} {:<20} {:<10} {}{notes}",
            truncate(&m.title, 28),
            truncate(&m.version_number, 20),
            m.source.key(),
            m.file_name
        );
    }
    let projects = launcher.mod_projects(&profile.id).list()?;
    for p in &projects {
        let jar = list.untracked.iter();
        let mut jar = jar.filter(|u| p.file.as_deref() == Some(u.file.as_str()));
        let (file, note) = match jar.next() {
            Some(u) if u.off => (u.file.as_str(), "  (off)"),
            Some(u) => (u.file.as_str(), ""),
            None => (
                "-",
                "  (not in the mods folder; run `ferrite mod project build`)",
            ),
        };
        println!(
            "  {:<28} {:<20} {:<10} {file}{note}",
            truncate(&p.title(), 28),
            truncate(p.version().unwrap_or("-"), 20),
            "project",
        );
    }
    let is_project = |file: &str| projects.iter().any(|p| p.file.as_deref() == Some(file));
    let by_hand = list.untracked.iter().filter(|u| !is_project(&u.file));
    let by_hand: Vec<String> = by_hand.map(|u| u.disk_name()).collect();
    if !by_hand.is_empty() {
        println!(
            "Other jar files in the mods folder (not managed): {}",
            by_hand.join(", ")
        );
    }
    Ok(())
}

fn update(launcher: &Launcher, profile: Option<&str>, names: &[String], check: bool) -> Result<()> {
    let (profile, mods) = open(launcher, profile)?;
    let Some(updating) = flows::mods::updates(launcher, &profile, names)? else {
        println!("All mods of {} are up to date.", profile.name);
        return Ok(());
    };
    for Update { installed, latest } in &updating.by_hand {
        eprintln!(
            "warning: {} {} is left out: its author wants it to be downloaded by hand",
            installed.title, latest.version_number
        );
    }
    make_update(&profile, &mods, updating.update, check)
}

fn change(
    launcher: &Launcher,
    profile: Option<&str>,
    name: &str,
    version: Option<&str>,
    check: bool,
) -> Result<()> {
    let (profile, mods) = open(launcher, profile)?;
    let manifest = mods.manifest()?;
    let installed = match manifest.find(name, None)[..] {
        [one] => one,
        [] => bail!("no installed mod matches {name:?}"),
        _ => bail!("{name:?} matches several installed mods; use the project id"),
    };
    let Some(update) = mods.change_to(installed, version)? else {
        let (title, version) = (&installed.title, &installed.version_number);
        println!("{title} {version} is installed; there is no other version to take.");
        return Ok(());
    };
    let update = launcher.plan_mod_update(&profile, &[update], &[])?;
    make_update(&profile, &mods, update, check)
}

/// Say what `update` does and, unless this is only a `check`, do it.
fn make_update(profile: &Profile, mods: &ModManager, update: ModUpdate, check: bool) -> Result<()> {
    let along = update.along_titles();
    if !along.is_empty() {
        println!(
            "To fit the new versions, these are updated too: {}",
            along.join(", ")
        );
    }
    for p in &update.problems {
        let who = p.mod_id.as_deref().unwrap_or(&p.file);
        eprintln!("warning: then {who} {}", p.message());
    }
    let plan = update.plan;
    let n = apply(mods, &plan, check)?;
    if !check {
        println!("{n} mod(s) updated or added in {}.", profile.name);
        let another = |m| matches!(flows::mods::action(m), PlanAction::Update { .. });
        if plan.mods.iter().any(another) {
            println!("If the game fails with them, `ferrite mod undo` brings the old ones back.");
        }
    }
    Ok(())
}

fn export(
    launcher: &Launcher,
    profile: Option<&str>,
    format: ModListFormat,
    output: Option<std::path::PathBuf>,
    dry_run: bool,
) -> Result<()> {
    let (profile, _) = open(launcher, profile)?;
    eprintln!("Looking up the mods of {} on {format}", profile.name);
    let plan = launcher.plan_mod_list_export(&profile, format)?;
    let r = &plan.request;
    println!(
        "{} list of {} (Minecraft {}, {}):",
        format, r.name, r.minecraft, r.loader
    );
    for l in &plan.listed {
        println!("  {:<32} {}", truncate(&l.title, 32), l.file_name);
    }
    for note in &plan.notes {
        eprintln!("note: {note}");
    }
    for l in &plan.left_out {
        eprintln!(
            "left out: {} ({}): {}",
            l.title,
            l.file_name,
            l.reason.describe(format)
        );
    }
    if plan.listed.is_empty() {
        bail!(
            "none of the mods of {} could be named in a {format} list",
            profile.name
        );
    }
    if dry_run {
        return Ok(());
    }
    let dest = output.unwrap_or_else(|| format.file_name(&profile.name).into());
    launcher.write_mod_list(&plan, &dest)?;
    println!(
        "Wrote {} mod(s) to {}{}.",
        plan.listed.len(),
        dest.display(),
        if plan.left_out.is_empty() {
            String::new()
        } else {
            format!("; {} left out (see above)", plan.left_out.len())
        }
    );
    Ok(())
}

fn import(
    launcher: &Launcher,
    profile: Option<&str>,
    file: &std::path::Path,
    no_optional: bool,
    dry_run: bool,
) -> Result<()> {
    let (profile, mods) = open(launcher, profile)?;
    let cancel = CancelToken::new();
    let plan = launcher.plan_mod_list_import(&profile, file, no_optional, &cancel)?;
    let info = &plan.info;
    eprintln!(
        "{} list {} (Minecraft {}{}) into {} ({})",
        info.format,
        info.title(),
        info.minecraft,
        info.loader
            .as_ref()
            .map(|l| format!(", {l}"))
            .unwrap_or_default(),
        profile.name,
        mods.target()
    );
    for k in &plan.kept {
        if k.version.is_empty() {
            println!("{} is already in the mods folder.", k.title);
        } else {
            println!("{} {} is already installed; kept.", k.title, k.version);
        }
    }
    for v in &plan.other_versions {
        eprintln!(
            "note: {} {} does not fit {}; {} is installed instead",
            v.title,
            v.listed,
            mods.target(),
            v.chosen
        );
    }
    for d in &plan.direct {
        println!(
            "Add {} (not on Modrinth; from the list's own address)",
            d.file_name
        );
    }
    for t in &plan.unavailable {
        eprintln!(
            "warning: {t} has no version for {}; not added",
            mods.target()
        );
    }
    for m in &plan.manual {
        eprintln!(
            "warning: the author of {} does not allow downloads outside CurseForge; download {} yourself{} and put it into the mods folder",
            m.title,
            m.file_name,
            m.page_url
                .as_deref()
                .map(|u| format!(" from {u}"))
                .unwrap_or_default()
        );
    }
    for u in &plan.unknown {
        eprintln!(
            "warning: {u} could not be found, and the list gives no address it may be \
             downloaded from; not added"
        );
    }
    for l in &plan.left_out {
        eprintln!("note: left out {l}");
    }
    if plan.not_mods > 0 {
        eprintln!(
            "note: {} file(s) of the list are not mods (resource packs, shaders, settings); \
             import the file as a modpack to get them",
            plan.not_mods
        );
    }
    if plan.override_files > 0 {
        eprintln!(
            "note: the list carries {} file(s) of its own (overrides); they are not copied",
            plan.override_files
        );
    }
    for note in &plan.notes {
        eprintln!("note: {note}");
    }
    // The install plan prints as `mod add` does; it installs nothing here.
    apply(&mods, &plan.install, true)?;
    if dry_run {
        return Ok(());
    }
    if plan.is_empty() {
        println!("Nothing to add to {}.", profile.name);
        return Ok(());
    }
    let printer = progress::Printer::new();
    let applied =
        launcher.import_mod_list(&profile, &plan, &cancel, &|p| printer.download("mods", p))?;
    printer.finish();
    println!(
        "{} mod(s) added to {}.",
        applied.installed.len() + applied.copied.len(),
        profile.name
    );
    Ok(())
}

pub(crate) fn truncate(s: &str, max: usize) -> String {
    let s = s.replace(['\n', '\r', '\t'], " ");
    if s.chars().count() <= max {
        s
    } else {
        let mut out: String = s.chars().take(max.saturating_sub(1)).collect();
        out.push('~');
        out
    }
}

/// Say what a sandboxed game changed in its mods folder, after it exited.
pub fn tell_changed(changes: &ModChanges) {
    crate::output::note!("warning: the game changed its mods folder while it ran:");
    for (what, names) in [
        ("changed", &changes.changed),
        ("added", &changes.added),
        ("removed", &changes.removed),
    ] {
        for name in names {
            crate::output::note!("  {what}: {name}");
        }
    }
    crate::output::note!(
        "A mod may be trying to stay or to spread. `ferrite mod restore` puts the files back as they were before the game started."
    );
}

fn restore(launcher: &Launcher, profile: Option<&str>, check: bool) -> Result<()> {
    let profile = launcher
        .profiles()
        .resolve(profile)
        .context("no profile given and none selected (use --profile)")?;
    let Some(changes) = launcher.mods_of_profile_changed(&profile)? else {
        bail!(
            "nothing was noted of the mods of {} (that happens when its game starts in the sandbox)",
            profile.name
        );
    };
    if changes.is_empty() {
        println!(
            "The mods of {} are as they were when its game last started.",
            profile.name
        );
        return Ok(());
    }
    for (what, names) in [
        ("comes back as it was", &changes.changed),
        ("is moved out", &changes.added),
        ("comes back", &changes.removed),
    ] {
        for name in names {
            println!("{name} {what}");
        }
    }
    if check {
        return Ok(());
    }
    let done = launcher.put_mods_of_profile_back(&profile)?;
    if let Some(dir) = &done.taken_out {
        println!("Moved {} file(s) to {}", done.moved.len(), dir.display());
    }
    if !done.missing.is_empty() {
        bail!(
            "the copies of {} are gone, so they could not be put back",
            done.missing.join(", ")
        );
    }
    println!(
        "The mods of {} are as they were when its game last started.",
        profile.name
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn source_prefixes() {
        assert_eq!(
            split_source("curseforge:238222", ModSource::Modrinth),
            (ModSource::CurseForge, "238222")
        );
        assert_eq!(
            split_source("sodium", ModSource::CurseForge),
            (ModSource::CurseForge, "sodium")
        );
        assert_eq!(
            split_source("odd:name", ModSource::Modrinth),
            (ModSource::Modrinth, "odd:name")
        );
    }

    #[test]
    fn truncates_by_characters() {
        assert_eq!(truncate("abc", 5), "abc");
        assert_eq!(truncate("abcdef", 4), "abc~");
        assert_eq!(truncate("a\nb", 5), "a b");
    }
}
