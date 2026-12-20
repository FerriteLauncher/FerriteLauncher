//! `ferrite mod ...`: search Modrinth and CurseForge, and add, list,
//! update, check and remove the mods of a profile that has a mod loader.

use anyhow::{Context, Result, bail};
use clap::{Args, Subcommand};
use ferrite_download::CancelToken;
use ferrite_launcher::{
    Channel, InstallPlan, InstallRequest, Launcher, LauncherConfig, LauncherError, ModManager,
    ModSource, ModpackError, ModsError, PacksError, Profile, ProviderError,
};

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
    },
    /// Download mods (and their required dependencies) into the profile.
    Add {
        /// Project ids or slugs (prefix with `modrinth:` or `curseforge:`
        /// to pick the source).
        #[arg(required = true)]
        projects: Vec<String>,
        #[command(flatten)]
        common: Common,
        /// Install this version (Modrinth version id, CurseForge file id)
        /// instead of the newest fitting one. Only with one project.
        #[arg(long)]
        version: Option<String>,
        /// Least stable versions to accept: release, beta or alpha.
        #[arg(long, default_value = "release", value_parser = parse_channel)]
        channel: Channel,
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
    /// Update installed mods to the newest fitting version.
    Update {
        /// Only these mods (name, slug, project id or file name).
        mods: Vec<String>,
        #[arg(long)]
        profile: Option<String>,
        /// Only show available updates.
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

pub(crate) fn parse_source(s: &str) -> Result<ModSource, String> {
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

pub fn run(cfg: LauncherConfig, action: ModAction) -> Result<()> {
    let launcher = Launcher::new(cfg);
    let result = match action {
        ModAction::Search {
            query,
            common,
            limit,
            offset,
            json,
        } => search(&launcher, &common, &query.join(" "), limit, offset, json),
        ModAction::Versions { project, common } => versions(&launcher, &common, &project),
        ModAction::Add {
            projects,
            common,
            version,
            channel,
            no_deps,
            dry_run,
        } => {
            if version.is_some() && projects.len() > 1 {
                bail!("--version needs exactly one project");
            }
            let (profile, mods) = open(&launcher, common.profile.as_deref())?;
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
                        channel,
                        dependencies: !no_deps,
                    }
                })
                .collect();
            let plan = mods.plan_install_many(&requests)?;
            let added = apply(&mods, &plan, dry_run)?;
            if !dry_run {
                println!("{added} mod(s) added to {}.", profile.name);
            }
            Ok(())
        }
        ModAction::List { profile, json } => list(&launcher, profile.as_deref(), json),
        ModAction::Update {
            mods: names,
            profile,
            check,
        } => update(&launcher, profile.as_deref(), &names, check),
        ModAction::Check {
            profile,
            verbose,
            json,
        } => check(&launcher, profile.as_deref(), verbose, json),
        ModAction::Override { action } => crate::overrides::run(&launcher, action),
        ModAction::Remove {
            r#mod,
            profile,
            source,
            force,
            with_unused,
            keep_deps: _,
        } => {
            let (profile, mods) = open(&launcher, profile.as_deref())?;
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
        c.downcast_ref::<ModsError>().is_some_and(not_configured)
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
             --curseforge-api-key (see the README)",
        )
    } else {
        e
    }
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

fn versions(launcher: &Launcher, common: &Common, spec: &str) -> Result<()> {
    let (_, mods) = open(launcher, common.profile.as_deref())?;
    let (source, project) = split_source(spec, common.source);
    let (project, versions) = mods.versions(source, project)?;
    if versions.is_empty() {
        println!("{} has no version for {}.", project.title, mods.target());
    }
    for v in versions {
        let note = if v.file.url.is_none() {
            "  (manual download only)"
        } else {
            ""
        };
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

/// Print the plan and, unless `dry_run`, carry it out. Returns how many
/// mods were installed.
fn apply(mods: &ModManager, plan: &InstallPlan, dry_run: bool) -> Result<usize> {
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
        println!(
            "{action}{} [{}] {}{why}",
            m.version.version_number, m.version.channel, m.version.file.file_name
        );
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
    Ok(installed.len())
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
        if row.other_target {
            notes.push(format!("picked for {}; run `ferrite mod update`", m.target));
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
    if !list.untracked.is_empty() {
        println!(
            "Other jar files in the mods folder (not managed): {}",
            list.untracked.join(", ")
        );
    }
    Ok(())
}

fn update(launcher: &Launcher, profile: Option<&str>, names: &[String], check: bool) -> Result<()> {
    let (profile, mods) = open(launcher, profile)?;
    let Some((_, plan)) = flows::mods::updates(&mods, names)? else {
        println!("All mods of {} are up to date.", profile.name);
        return Ok(());
    };
    let n = apply(&mods, &plan, check)?;
    if !check {
        println!("{n} mod(s) updated or added in {}.", profile.name);
    }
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
