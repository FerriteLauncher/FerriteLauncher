//! `ferrite resourcepack ...` and `ferrite shader ...`: search Modrinth and
//! CurseForge, add packs (or local `.zip` files), switch them on and off,
//! update and remove them.

use std::path::Path;

use anyhow::{Context, Result, bail};
use clap::{Args, Subcommand};
use ferrite_download::CancelToken;
use ferrite_launcher::{
    Channel, Launcher, LauncherConfig, LauncherError, ModSource, PackAddRequest, PackKind,
    PackManager, PackPlan, Profile, RemovedPack, ShaderSupport,
};

use crate::mods::{parse_channel, parse_source, split_source, truncate};
use crate::progress;

#[derive(Subcommand)]
pub enum PackAction {
    /// Search for packs that fit the profile's Minecraft version.
    Search {
        /// Search text (may be empty to list popular packs).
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
    /// List the versions of a pack that fit the profile, newest first.
    Versions {
        /// Project id or slug (prefix with `modrinth:` or `curseforge:` to
        /// pick the source).
        project: String,
        #[command(flatten)]
        common: Common,
    },
    /// Download packs into the profile, or copy local `.zip` files there,
    /// and switch the last one on.
    Add {
        /// Project ids or slugs (prefix with `modrinth:` or `curseforge:`
        /// to pick the source), or paths of `.zip` files.
        #[arg(required = true)]
        packs: Vec<String>,
        #[command(flatten)]
        common: Common,
        /// Install this version (Modrinth version id, CurseForge file id)
        /// instead of the newest fitting one. Only with one project.
        #[arg(long)]
        version: Option<String>,
        /// Least stable versions to accept: release, beta or alpha.
        #[arg(long, default_value = "release", value_parser = parse_channel)]
        channel: Channel,
        /// Only put the packs into the folder; do not switch them on.
        #[arg(long)]
        no_enable: bool,
        /// Shaders: do not add Iris (or Oculus) when the profile has no
        /// shader mod.
        #[arg(long)]
        no_shader_mod: bool,
        /// Only show what would be installed.
        #[arg(long)]
        dry_run: bool,
    },
    /// List the packs in the profile and which are on.
    List {
        #[arg(long)]
        profile: Option<String>,
        /// Print the record as JSON.
        #[arg(long)]
        json: bool,
    },
    /// Switch a pack on: a resource pack at the highest priority, or the
    /// shader pack the game uses.
    Enable {
        /// Name, slug, project id or file name of a pack in the profile.
        pack: String,
        #[arg(long)]
        profile: Option<String>,
    },
    /// Switch a resource pack off, or shaders off.
    Disable {
        /// The resource pack (not needed for shaders).
        pack: Option<String>,
        #[arg(long)]
        profile: Option<String>,
    },
    /// Update installed packs to the newest fitting version.
    Update {
        /// Only these packs (name, slug, project id or file name).
        packs: Vec<String>,
        #[arg(long)]
        profile: Option<String>,
        /// Only show available updates.
        #[arg(long)]
        check: bool,
    },
    /// Remove a pack from the profile. A file added by hand is removed
    /// when its exact file name is given.
    Remove {
        /// Name, slug, project id or file name of the pack.
        pack: String,
        #[arg(long)]
        profile: Option<String>,
        /// Only look at packs from this source.
        #[arg(long, value_parser = parse_source)]
        source: Option<ModSource>,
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
    /// Also take packs made for other Minecraft versions.
    #[arg(long)]
    any_version: bool,
}

pub fn run(cfg: LauncherConfig, kind: PackKind, action: PackAction) -> Result<()> {
    let launcher = Launcher::new(cfg);
    let result = match action {
        PackAction::Search {
            query,
            common,
            limit,
            offset,
            json,
        } => search(
            &launcher,
            kind,
            &common,
            &query.join(" "),
            limit,
            offset,
            json,
        ),
        PackAction::Versions { project, common } => versions(&launcher, kind, &common, &project),
        PackAction::Add {
            packs,
            common,
            version,
            channel,
            no_enable,
            no_shader_mod,
            dry_run,
        } => {
            if version.is_some() && packs.len() > 1 {
                bail!("--version needs exactly one project");
            }
            let options = AddOptions {
                version,
                channel,
                enable: !no_enable,
                shader_mod: !no_shader_mod,
                dry_run,
            };
            add(&launcher, kind, &common, &packs, &options)
        }
        PackAction::List { profile, json } => list(&launcher, kind, profile.as_deref(), json),
        PackAction::Enable { pack, profile } => {
            let (profile, packs) = open(&launcher, profile.as_deref())?;
            let file = file_of(&packs, kind, &pack)?;
            if kind == PackKind::Shader {
                warn_shader_support(&launcher.shader_support(&profile)?);
            }
            launcher.enable_pack(&profile, kind, &file)?;
            println!("{} {file} is on in {}.", capital(kind), profile.name);
            Ok(())
        }
        PackAction::Disable { pack, profile } => {
            let (profile, packs) = open(&launcher, profile.as_deref())?;
            match (kind, pack) {
                (PackKind::Shader, _) => {
                    launcher.disable_pack(&profile, kind, None)?;
                    println!("Shaders are off in {}.", profile.name);
                }
                (PackKind::ResourcePack, None) => bail!("name the resource pack to switch off"),
                (PackKind::ResourcePack, Some(pack)) => {
                    let file = file_of(&packs, kind, &pack)?;
                    if launcher.disable_pack(&profile, kind, Some(&file))? {
                        println!("Resource pack {file} is off in {}.", profile.name);
                    } else {
                        println!("Resource pack {file} was not on.");
                    }
                }
            }
            Ok(())
        }
        PackAction::Update {
            packs,
            profile,
            check,
        } => update(&launcher, kind, profile.as_deref(), &packs, check),
        PackAction::Remove {
            pack,
            profile,
            source,
        } => {
            let (profile, packs) = open(&launcher, profile.as_deref())?;
            let file = match packs.remove(kind, &pack, source)? {
                RemovedPack::Recorded(p) => {
                    println!("Removed {} {}", p.title, p.version_number);
                    p.file_name
                }
                RemovedPack::Local(l) => {
                    println!("Removed {}", l.name);
                    l.name
                }
            };
            launcher.forget_pack(&profile, kind, &file)?;
            Ok(())
        }
    };
    result.map_err(crate::mods::hint)
}

fn capital(kind: PackKind) -> &'static str {
    match kind {
        PackKind::ResourcePack => "Resource pack",
        PackKind::Shader => "Shader pack",
    }
}

fn command(kind: PackKind) -> &'static str {
    match kind {
        PackKind::ResourcePack => "resourcepack",
        PackKind::Shader => "shader",
    }
}

fn open(launcher: &Launcher, profile: Option<&str>) -> Result<(Profile, PackManager)> {
    let profile = launcher
        .profiles()
        .resolve(profile)
        .context("no profile given and none selected (use --profile)")?;
    let packs = launcher.packs(&profile)?;
    Ok((profile, packs))
}

/// The file name of the pack `key` names: a recorded pack, or a file or
/// folder in the pack folder with exactly that name.
fn file_of(packs: &PackManager, kind: PackKind, key: &str) -> Result<String> {
    let manifest = packs.manifest()?;
    match manifest.find(kind, key, None).as_slice() {
        [one] => return Ok(one.file_name.clone()),
        [] => {}
        many => bail!(
            "{key:?} matches several {}s: {}; use the file name",
            kind,
            many.iter()
                .map(|p| p.file_name.as_str())
                .collect::<Vec<_>>()
                .join(", ")
        ),
    }
    if ferrite_launcher::pack_exists(packs.game_dir(), kind, key) {
        return Ok(key.to_owned());
    }
    bail!(
        "no {kind} named {key:?} in the {} folder; see `ferrite {} list`",
        kind.folder(),
        command(kind)
    )
}

fn search(
    launcher: &Launcher,
    kind: PackKind,
    common: &Common,
    text: &str,
    limit: u32,
    offset: u32,
    json: bool,
) -> Result<()> {
    let (profile, packs) = open(launcher, common.profile.as_deref())?;
    let page = packs.search(kind, common.source, text, limit, offset, common.any_version)?;
    if json {
        println!("{}", serde_json::to_string_pretty(&page.hits)?);
        return Ok(());
    }
    let game = if common.any_version {
        "any Minecraft version".to_owned()
    } else {
        format!("Minecraft {}", packs.game_version())
    };
    eprintln!(
        "{} {kind}s on {} for {game} ({}):",
        page.total.map_or_else(|| "?".to_owned(), |t| t.to_string()),
        common.source,
        profile.name
    );
    let manifest = packs.manifest()?;
    for p in &page.hits {
        let mark = if manifest.get(kind, p.source, &p.id).is_some() {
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
            "Add one with `ferrite {} add {}:<slug>`.",
            command(kind),
            common.source.key()
        );
    }
    Ok(())
}

fn versions(launcher: &Launcher, kind: PackKind, common: &Common, spec: &str) -> Result<()> {
    let (_, packs) = open(launcher, common.profile.as_deref())?;
    let (source, project) = split_source(spec, common.source);
    let (project, versions) = packs.versions(kind, source, project, common.any_version)?;
    if versions.is_empty() {
        println!(
            "{} has no version for Minecraft {} (try --any-version).",
            project.title,
            packs.game_version()
        );
    }
    for v in versions {
        let note = if v.file.url.is_none() {
            "  (manual download only)"
        } else {
            ""
        };
        let games = match v.game_versions.as_slice() {
            [] => String::new(),
            [one] => one.clone(),
            [first, .., last] => format!("{first} - {last}"),
        };
        println!(
            "{:<12} {:<8} {:<28} {:<10} {}{note}",
            v.id,
            v.channel.key(),
            truncate(&v.version_number, 28),
            v.published.get(..10).unwrap_or(&v.published),
            games,
        );
    }
    Ok(())
}

struct AddOptions {
    version: Option<String>,
    channel: Channel,
    enable: bool,
    shader_mod: bool,
    dry_run: bool,
}

fn is_local(spec: &str) -> bool {
    spec.to_ascii_lowercase().ends_with(".zip")
}

fn add(
    launcher: &Launcher,
    kind: PackKind,
    common: &Common,
    specs: &[String],
    options: &AddOptions,
) -> Result<()> {
    let (profile, packs) = open(launcher, common.profile.as_deref())?;
    let mut added: Vec<String> = Vec::new();
    for spec in specs {
        if is_local(spec) {
            let path = Path::new(spec);
            if options.dry_run {
                println!("Copy {} into {}", path.display(), kind.folder());
                continue;
            }
            let local = packs.add_local(kind, path)?;
            println!("Copied {} into {}", local.file_name, kind.folder());
            if let Some(w) = &local.warning {
                eprintln!("warning: {}: {w}", local.file_name);
            }
            added.push(local.file_name);
            continue;
        }
        let (source, project) = split_source(spec, common.source);
        let request = PackAddRequest {
            kind,
            source,
            project: project.to_owned(),
            version: options.version.clone(),
            channel: options.channel,
            any_version: common.any_version,
        };
        let plan = packs.plan_add(&request)?;
        added.extend(apply(launcher, &profile, &packs, &plan, options.dry_run)?);
    }
    if kind == PackKind::Shader {
        shader_mod(launcher, &profile, options)?;
    }
    if options.dry_run {
        return Ok(());
    }
    if options.enable {
        let last = match kind {
            // The highest priority is the last one switched on, so the
            // first pack named ends up on top.
            PackKind::ResourcePack => added.iter().rev().collect::<Vec<_>>(),
            // Only one shader pack can be in use: the first one named.
            PackKind::Shader => added.iter().take(1).collect(),
        };
        for file in last {
            launcher.enable_pack(&profile, kind, file)?;
            println!("{} {file} is on.", capital(kind));
        }
    }
    println!("{} {kind}(s) ready in {}.", added.len(), profile.name);
    Ok(())
}

/// Shader packs need a shader mod: add Iris (or Oculus) unless asked not
/// to, or say what is missing.
fn shader_mod(launcher: &Launcher, profile: &Profile, options: &AddOptions) -> Result<()> {
    let support = launcher.shader_support(profile)?;
    if support.loader.is_none() || support.shader_mod.is_some() {
        warn_shader_support(&support);
        return Ok(());
    }
    if !options.shader_mod {
        warn_shader_support(&support);
        return Ok(());
    }
    let planned = match launcher.plan_shader_mod(profile) {
        Ok(p) => p,
        Err(e @ LauncherError::NoShaderMod(_)) => {
            eprintln!("warning: {e}");
            return Ok(());
        }
        Err(e) => {
            eprintln!(
                "warning: could not add a shader mod ({e:#}); add Iris with `ferrite mod add iris` \
                 for shader packs to load"
            );
            return Ok(());
        }
    };
    let name = planned.shader_mod.name();
    for m in &planned.plan.mods {
        let why = m
            .required_by
            .as_deref()
            .map(|t| format!(" (required by {t})"))
            .unwrap_or_else(|| " (loads shader packs)".to_owned());
        println!(
            "Add mod {} {} {}{why}",
            m.project.title, m.version.version_number, m.version.file.file_name
        );
    }
    if options.dry_run || planned.plan.is_empty() {
        return Ok(());
    }
    let mods = launcher.mods(profile)?;
    let printer = progress::Printer::new();
    mods.apply(&planned.plan, &CancelToken::new(), &|p| {
        printer.download("mods", p)
    })?;
    printer.finish();
    println!(
        "Added {name}, which shader packs need; remove it with `ferrite mod remove {}`.",
        name.to_ascii_lowercase()
    );
    Ok(())
}

fn warn_shader_support(support: &ShaderSupport) {
    if support.loader.is_none() {
        eprintln!(
            "warning: the profile has no mod loader, so shader packs will not load; set Fabric or \
             NeoForge (`ferrite profile edit <profile> --loader fabric`) and add Iris"
        );
    } else if support.shader_mod.is_none() {
        eprintln!(
            "warning: the profile has no shader mod, so shader packs will not load; add Iris with \
             `ferrite mod add iris`"
        );
    }
}

/// Print the plan and, unless `dry_run`, carry it out. Returns the file
/// names installed.
fn apply(
    launcher: &Launcher,
    profile: &Profile,
    packs: &PackManager,
    plan: &PackPlan,
    dry_run: bool,
) -> Result<Vec<String>> {
    for p in &plan.unchanged {
        println!("{} {} is already installed.", p.title, p.version_number);
    }
    for p in &plan.packs {
        let action = match &p.replaces {
            Some(old) if old.version_id != p.version.id => {
                format!("Update {} {} -> ", p.project.title, old.version_number)
            }
            Some(_) => format!("Reinstall {} ", p.project.title),
            None => format!("Add {} ", p.project.title),
        };
        println!(
            "{action}{} [{}] {}",
            p.version.version_number, p.version.channel, p.version.file.file_name
        );
    }
    let mut files: Vec<String> = plan.unchanged.iter().map(|p| p.file_name.clone()).collect();
    if dry_run || plan.is_empty() {
        return Ok(files);
    }
    let printer = progress::Printer::new();
    let installed = packs.apply(plan, &CancelToken::new(), &|p| printer.download("packs", p))?;
    printer.finish();
    launcher.carry_pack_settings(profile, plan)?;
    files.extend(installed.into_iter().map(|p| p.file_name));
    Ok(files)
}

fn list(launcher: &Launcher, kind: PackKind, profile: Option<&str>, json: bool) -> Result<()> {
    let (profile, packs) = open(launcher, profile)?;
    let manifest = packs.manifest()?;
    let local = packs.local_packs(kind)?;
    let on: Vec<String> = match kind {
        PackKind::ResourcePack => launcher.enabled_resource_packs(&profile)?,
        PackKind::Shader => {
            let sel = launcher.shader_selection(&profile)?;
            sel.pack.filter(|_| sel.enabled).into_iter().collect()
        }
    };
    if json {
        let recorded: Vec<_> = manifest.of_kind(kind).collect();
        let local: Vec<_> = local
            .iter()
            .map(|l| serde_json::json!({"name": l.name, "folder": l.is_dir}))
            .collect();
        println!(
            "{}",
            serde_json::to_string_pretty(&serde_json::json!({
                "installed": recorded, "local": local, "enabled": on,
            }))?
        );
        return Ok(());
    }
    println!(
        "{}s of {} (Minecraft {}):",
        capital(kind),
        profile.name,
        packs.game_version()
    );
    let is_on = |name: &str| on.iter().any(|o| o == name);
    let mark = |name: &str| if is_on(name) { "on " } else { "   " };
    let mut any = false;
    for p in manifest.of_kind(kind) {
        any = true;
        let mut notes = Vec::new();
        match &p.game_version {
            Some(g) if g != packs.game_version() => {
                notes.push(format!(
                    "picked for {g}; run `ferrite {} update`",
                    command(kind)
                ));
            }
            None => notes.push("any Minecraft version".to_owned()),
            _ => {}
        }
        if !packs.dir(kind).join(&p.file_name).is_file() {
            notes.push("file missing; add it again".to_owned());
        }
        let notes = if notes.is_empty() {
            String::new()
        } else {
            format!("  ({})", notes.join(", "))
        };
        println!(
            "  {} {:<28} {:<20} {:<10} {}{notes}",
            mark(&p.file_name),
            truncate(&p.title, 28),
            truncate(&p.version_number, 20),
            p.source.key(),
            p.file_name
        );
    }
    for l in &local {
        any = true;
        let what = if l.is_dir { "folder" } else { "added by hand" };
        println!("  {} {:<28} {what}", mark(&l.name), truncate(&l.name, 28));
    }
    if !any {
        println!(
            "  none yet; find some with `ferrite {} search <text>`",
            command(kind)
        );
    }
    if kind == PackKind::ResourcePack && !on.is_empty() {
        println!("On, highest priority first: {}", on.join(", "));
    }
    if kind == PackKind::Shader {
        let support = launcher.shader_support(&profile)?;
        if let Some(m) = support.shader_mod {
            println!("Shader mod: {}", m.name());
        }
        warn_shader_support(&support);
    }
    Ok(())
}

fn update(
    launcher: &Launcher,
    kind: PackKind,
    profile: Option<&str>,
    names: &[String],
    check: bool,
) -> Result<()> {
    let (profile, packs) = open(launcher, profile)?;
    let manifest = packs.manifest()?;
    for name in names {
        match manifest.find(kind, name, None).len() {
            0 => bail!("no installed {kind} matches {name:?}"),
            1 => {}
            _ => bail!("{name:?} matches several installed {kind}s; use the project id"),
        }
    }
    let mut result = packs.check_updates(Some(kind))?;
    if !names.is_empty() {
        result
            .updates
            .retain(|u| names.iter().any(|n| u.installed.matches(n)));
        result.no_fit.retain(|p| names.iter().any(|n| p.matches(n)));
    }
    for p in &result.no_fit {
        eprintln!(
            "note: {} has no version for Minecraft {} yet; the one for {} stays",
            p.title,
            packs.game_version(),
            p.game_version.as_deref().unwrap_or("?")
        );
    }
    if result.updates.is_empty() {
        println!("All {kind}s of {} are up to date.", profile.name);
        return Ok(());
    }
    let plan = packs.plan_update(&result.updates)?;
    apply(launcher, &profile, &packs, &plan, check)?;
    if !check {
        println!(
            "{} {kind}(s) updated in {}.",
            plan.packs.len(),
            profile.name
        );
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn zip_names_are_local_files() {
        assert!(is_local("~/Downloads/My Pack.ZIP"));
        assert!(is_local("pack.zip"));
        assert!(!is_local("faithful-32x"));
        assert!(!is_local("modrinth:complementary-reimagined"));
    }
}
