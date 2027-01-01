//! `ferrite template ...`: profile templates, and new profiles made from
//! them (`ferrite profile create --template`).

use anyhow::{Result, bail};
use clap::Subcommand;
use ferrite_app::flows::templates::{self as flow, Fit, TemplatePlan};
use ferrite_launcher::{
    Channel, GameDir, Launcher, LauncherConfig, ModCheck, ModSource, NetworkAccess, NetworkRules,
    OldSandboxLevel, ProfileEdit, SandboxChoice, Template, TemplateItemKind,
};
use ferrite_net::download::CancelToken;

use crate::mods::{parse_channel, parse_source, split_source};
use crate::progress;

#[derive(Subcommand)]
pub enum TemplateAction {
    /// List templates (default).
    List {
        /// Print the templates as JSON.
        #[arg(long)]
        json: bool,
    },
    /// Show a template's loader, mods, packs and settings.
    Show {
        template: String,
        /// Print the template as JSON.
        #[arg(long)]
        json: bool,
    },
    /// Create a template, empty or from a profile.
    New {
        /// Display name (the id is derived from it).
        name: String,
        /// Take the loader, the mods added on purpose, the recorded
        /// resource and shader packs and the settings of this profile.
        #[arg(long, conflicts_with = "loader")]
        from: Option<String>,
        /// `fabric`, `neoforge` or `none` (default) for an empty template.
        #[arg(long, value_parser = parse_loader)]
        loader: Option<LoaderArg>,
        #[arg(long)]
        description: Option<String>,
    },
    /// Change a template's name, description, loader or settings.
    Edit {
        template: String,
        #[arg(long)]
        name: Option<String>,
        #[arg(long)]
        description: Option<String>,
        /// `fabric`, `neoforge` or `none` (removes the template's mods).
        #[arg(long, value_parser = parse_loader)]
        loader: Option<LoaderArg>,
        /// Maximum heap in MiB, or `default`.
        #[arg(long, value_parser = parse_memory)]
        memory: Option<OrDefault<u32>>,
        /// Initial heap in MiB, or `default`.
        #[arg(long, value_parser = parse_memory)]
        min_memory: Option<OrDefault<u32>>,
        /// Extra JVM argument (repeatable; replaces the stored list).
        #[arg(long = "jvm-arg", allow_hyphen_values = true)]
        jvm_args: Vec<String>,
        #[arg(long, conflicts_with = "jvm_args")]
        clear_jvm_args: bool,
        /// Extra game argument (repeatable; replaces the stored list).
        #[arg(long = "game-arg", allow_hyphen_values = true)]
        game_args: Vec<String>,
        #[arg(long, conflicts_with = "game_args")]
        clear_game_args: bool,
        /// Keep files and other programs from the game: `on`, `off`, or
        /// `default`.
        #[arg(long, value_name = "ON|OFF|DEFAULT", value_parser = parse_switch)]
        sandbox_files: Option<OrDefault<bool>>,
        /// `allowed`, `blocked`, or `default`. Rules are something for a single
        /// profile.
        #[arg(long, value_name = "ALLOWED|BLOCKED|DEFAULT", value_parser = parse_network)]
        sandbox_network: Option<OrDefault<NetworkAccess>>,
        /// Give the game the account's access token itself: `on`, `off`, or
        /// `default`.
        #[arg(long, value_name = "ON|OFF|DEFAULT", value_parser = parse_switch)]
        real_token: Option<OrDefault<bool>>,
        /// The three at once, as in older versions: `off`, `filesystem`,
        /// `strict`, or `default`.
        #[arg(long, value_name = "LEVEL|DEFAULT", value_parser = parse_sandbox)]
        sandbox: Option<OrDefault<OldSandboxLevel>>,
        /// `strict`, `warn`, `off`, or `default`.
        #[arg(long, value_parser = parse_mod_check)]
        mod_check: Option<OrDefault<ModCheck>>,
    },
    /// Add mods or packs to a template (looked up at their source).
    Add {
        template: String,
        /// Project ids or slugs (prefix with `modrinth:` or `curseforge:`
        /// to pick the source).
        #[arg(required = true)]
        projects: Vec<String>,
        /// `mod` (default), `resource-pack` or `shader`.
        #[arg(long, default_value = "mod")]
        kind: TemplateItemKind,
        /// Source of projects without a prefix.
        #[arg(long, value_parser = parse_source, default_value = "modrinth")]
        source: ModSource,
        /// Least stable versions to accept: release, beta or alpha.
        #[arg(long, default_value = "release", value_parser = parse_channel)]
        channel: Channel,
        /// Packs: take versions made for any Minecraft version.
        #[arg(long)]
        any_version: bool,
        /// Packs: switch them on in new profiles.
        #[arg(long)]
        on: bool,
    },
    /// Take mods or packs out of a template (by title, slug or id).
    Remove {
        template: String,
        #[arg(required = true)]
        items: Vec<String>,
        /// `mod` (default), `resource-pack` or `shader`.
        #[arg(long, default_value = "mod")]
        kind: TemplateItemKind,
    },
    /// Delete a template. Profiles made from it stay as they are.
    Delete { template: String },
}

#[derive(Clone, Copy)]
pub enum LoaderArg {
    None,
    Some(ferrite_launcher::ModLoader),
}

impl LoaderArg {
    fn get(self) -> Option<ferrite_launcher::ModLoader> {
        match self {
            LoaderArg::None => None,
            LoaderArg::Some(l) => Some(l),
        }
    }
}

fn parse_loader(s: &str) -> Result<LoaderArg, String> {
    if s.eq_ignore_ascii_case("none") || s.eq_ignore_ascii_case("vanilla") {
        return Ok(LoaderArg::None);
    }
    s.parse().map(LoaderArg::Some)
}

/// A value given on the command line, or `default` (`None`).
#[derive(Clone)]
pub struct OrDefault<T>(Option<T>);

fn default_or<T>(
    s: &str,
    parse: impl FnOnce(&str) -> Result<T, String>,
) -> Result<OrDefault<T>, String> {
    if s == "default" {
        Ok(OrDefault(None))
    } else {
        parse(s).map(|v| OrDefault(Some(v)))
    }
}

fn parse_memory(s: &str) -> Result<OrDefault<u32>, String> {
    default_or(s, |s| {
        s.parse()
            .map_err(|_| format!("invalid memory size {s:?} (MiB, e.g. 4096, or `default`)"))
    })
}

fn parse_sandbox(s: &str) -> Result<OrDefault<OldSandboxLevel>, String> {
    default_or(s, |s| s.parse())
}

fn parse_switch(s: &str) -> Result<OrDefault<bool>, String> {
    default_or(s, crate::sandbox::on_or_off)
}

fn parse_network(s: &str) -> Result<OrDefault<NetworkAccess>, String> {
    default_or(s, |s| match s.parse()? {
        NetworkAccess::Rules => Err("a template has no rules for the network".to_owned()),
        access => Ok(access),
    })
}

fn parse_mod_check(s: &str) -> Result<OrDefault<ModCheck>, String> {
    default_or(s, |s| s.parse())
}

pub fn run(cfg: LauncherConfig, action: TemplateAction) -> Result<()> {
    let launcher = Launcher::new(cfg);
    let store = launcher.templates();
    match action {
        TemplateAction::List { json } => {
            let list = store.list()?;
            for (path, problem) in &list.problems {
                eprintln!("warning: skipped {}: {problem:#}", path.display());
            }
            if json {
                println!("{}", serde_json::to_string_pretty(&list.templates)?);
                return Ok(());
            }
            if list.templates.is_empty() {
                println!(
                    "No templates. Make one with `ferrite template new <name> --from <profile>`."
                );
            }
            for t in &list.templates {
                println!("{:<24} {:<44} {}", t.name, t.summary(), t.id);
            }
        }
        TemplateAction::Show { template, json } => {
            let t = store.find(&template)?;
            if json {
                println!("{}", serde_json::to_string_pretty(&t)?);
            } else {
                show(&t);
            }
        }
        TemplateAction::New {
            name,
            from,
            loader,
            description,
        } => {
            let mut template = match &from {
                Some(profile) => {
                    let profile = launcher.profiles().find(profile)?;
                    let made = flow::from_profile(&launcher, &profile, &name)?;
                    for l in &made.left_out {
                        eprintln!(
                            "note: {} {} was added by hand; templates only hold what is on Modrinth or CurseForge",
                            l.kind, l.name
                        );
                    }
                    if !made.switched_off.is_empty() {
                        eprintln!(
                            "note: switched off in the profile, so not in the template: {}",
                            made.switched_off.join(", ")
                        );
                    }
                    if !made.dependencies.is_empty() {
                        eprintln!(
                            "note: not kept, because they were only installed for other mods (they are found again for each new profile): {}",
                            made.dependencies.join(", ")
                        );
                    }
                    made.template
                }
                None => Template::new(String::new(), name.trim(), loader.and_then(LoaderArg::get)),
            };
            if let Some(d) = description {
                template.description = d.trim().to_owned();
            }
            let t = store.insert(template)?;
            println!(
                "Created template {:?} (id {}): {}",
                t.name,
                t.id,
                t.summary()
            );
        }
        TemplateAction::Edit {
            template,
            name,
            description,
            loader,
            memory,
            min_memory,
            jvm_args,
            clear_jvm_args,
            game_args,
            clear_game_args,
            sandbox_files,
            sandbox_network,
            real_token,
            sandbox,
            mod_check,
        } => {
            let mut t = store.find(&template)?;
            let before = t.clone();
            if let Some(n) = name {
                t.name = n.trim().to_owned();
            }
            if let Some(d) = description {
                t.description = d.trim().to_owned();
            }
            if let Some(l) = loader {
                for m in t.set_loader(l.get()) {
                    eprintln!(
                        "Removed {} (a template without a loader holds no mods or modpacks)",
                        m.title
                    );
                }
            }
            let s = &mut t.settings;
            if let Some(OrDefault(m)) = memory {
                s.max_memory_mb = m;
            }
            if let Some(OrDefault(m)) = min_memory {
                s.min_memory_mb = m;
            }
            if clear_jvm_args || !jvm_args.is_empty() {
                s.jvm_args = jvm_args;
            }
            if clear_game_args || !game_args.is_empty() {
                s.game_args = game_args;
            }
            if let Some(OrDefault(level)) = sandbox {
                s.sandbox = level.map_or_else(SandboxChoice::default, |level| {
                    level.parts(&NetworkRules::default(), false)
                });
            }
            if let Some(OrDefault(files)) = sandbox_files {
                s.sandbox.files = files;
            }
            if let Some(OrDefault(access)) = sandbox_network {
                s.sandbox.network = access;
            }
            if let Some(OrDefault(real)) = real_token {
                s.sandbox.real_token = real;
            }
            if let Some(OrDefault(check)) = mod_check {
                s.mod_check = check;
            }
            if t == before {
                bail!("nothing to change; see `ferrite template edit --help`");
            }
            store.save(&t)?;
            println!("Updated template {:?}: {}", t.name, t.summary());
        }
        TemplateAction::Add {
            template,
            projects,
            kind,
            source,
            channel,
            any_version,
            on,
        } => {
            let mut t = store.find(&template)?;
            let of_loader = matches!(kind, TemplateItemKind::Mod | TemplateItemKind::Modpack);
            if of_loader && t.loader.is_none() {
                bail!(
                    "template {:?} has no mod loader; set one with `ferrite template edit {} --loader fabric`",
                    t.name,
                    t.id
                );
            }
            if of_loader && (any_version || on) {
                bail!("--any-version and --on are for resource and shader packs");
            }
            for spec in &projects {
                let (source, id) = split_source(spec, source);
                let project = flow::look_up(&launcher, kind, source, id)?;
                let mut item = flow::item_of(&project);
                item.channel = channel;
                item.any_version = any_version;
                if t.add(kind, item) {
                    if on && kind == TemplateItemKind::Shader {
                        t.set_shader_on(Some((project.source, &project.id)));
                    } else if on {
                        t.items_mut(kind).last_mut().expect("just added").on = true;
                    }
                    println!("Added {} ({})", project.title, project.source);
                } else {
                    println!("{} is already in the template", project.title);
                }
            }
            store.save(&t)?;
        }
        TemplateAction::Remove {
            template,
            items,
            kind,
        } => {
            let mut t = store.find(&template)?;
            for key in &items {
                let found: Vec<(ModSource, String, String)> = t
                    .find(kind, key)
                    .into_iter()
                    .map(|i| (i.source, i.project_id.clone(), i.title.clone()))
                    .collect();
                match found.as_slice() {
                    [] => bail!("template {:?} has no {kind} {key:?}", t.name),
                    [(source, id, title)] => {
                        t.remove(kind, *source, id);
                        println!("Removed {title}");
                    }
                    several => bail!(
                        "{key:?} matches several {}: {}; use `source:id`",
                        kind.plural(),
                        several
                            .iter()
                            .map(|(s, id, _)| format!("{}:{id}", s.key()))
                            .collect::<Vec<_>>()
                            .join(", ")
                    ),
                }
            }
            store.save(&t)?;
        }
        TemplateAction::Delete { template } => {
            let t = store.delete(&template)?;
            println!("Deleted template {:?}", t.name);
        }
    }
    Ok(())
}

fn show(t: &Template) {
    println!("{} ({})", t.name, t.id);
    if !t.description.is_empty() {
        println!("  {}", t.description);
    }
    println!(
        "Mod loader: {}",
        t.loader.map_or("none (vanilla)", |l| l.name())
    );
    for kind in TemplateItemKind::ALL {
        let items = t.items(kind);
        if items.is_empty() {
            continue;
        }
        println!("{} ({}):", capital(kind.plural()), items.len());
        for i in items {
            let mut extra = Vec::new();
            if i.channel != Channel::Release {
                extra.push(format!("{} allowed", i.channel.key()));
            }
            if i.any_version {
                extra.push("any Minecraft version".to_owned());
            }
            if i.on {
                extra.push(if kind == TemplateItemKind::Shader {
                    "in use".to_owned()
                } else {
                    "on".to_owned()
                });
            }
            let extra = if extra.is_empty() {
                String::new()
            } else {
                format!(" ({})", extra.join(", "))
            };
            println!(
                "  {:<32} {}:{}{extra}",
                i.title,
                i.source.key(),
                i.slug.as_deref().unwrap_or(&i.project_id)
            );
        }
    }
    let s = &t.settings;
    if let Some(m) = s.max_memory_mb {
        println!("Memory: {m} MiB");
    }
    if let Some(m) = s.min_memory_mb {
        println!("Initial memory: {m} MiB");
    }
    if !s.jvm_args.is_empty() {
        println!("JVM arguments: {}", s.jvm_args.join(" "));
    }
    if !s.game_args.is_empty() {
        println!("Game arguments: {}", s.game_args.join(" "));
    }
    if let Some(files) = s.sandbox.files {
        let whose = if files { "only the game's own" } else { "all" };
        println!("Files: {whose}");
    }
    if let Some(access) = s.sandbox.network {
        println!("Network: {access}");
    }
    if let Some(real) = s.sandbox.real_token {
        let how = if real { "given to" } else { "kept from" };
        println!("Token: {how} the game");
    }
    if let Some(check) = s.mod_check {
        println!("Mods check: {check}");
    }
}

fn capital(s: &str) -> String {
    let mut c = s.chars();
    c.next()
        .map(|f| f.to_uppercase().chain(c).collect())
        .unwrap_or_default()
}

/// `ferrite profile create NAME VERSION --template T`: plan, print, and
/// unless `dry_run`, create the profile and install the plan.
pub fn create_profile(
    launcher: &Launcher,
    template: &str,
    name: &str,
    version: &str,
    place: &ProfileEdit,
    force: bool,
    dry_run: bool,
) -> Result<Option<ferrite_launcher::Profile>> {
    let template = launcher.templates().find(template)?;
    let cancel = CancelToken::new();
    let game_dir = place.game_dir.clone().unwrap_or(GameDir::Instance);
    let mut plan = flow::plan(launcher, &template, name, version, game_dir, force, &cancel)?;
    plan.profile.group = place.group.clone().flatten();
    print_plan(&template, &plan);
    if !plan.check.is_ok() && !force {
        bail!("nothing was saved; change the versions, or pass --force to save anyway");
    }
    if dry_run {
        return Ok(None);
    }
    let (profile, plan) = match flow::create(launcher, &template, plan, force, &cancel) {
        Ok(created) => created,
        Err(flow::CreateError::Save(e)) => return Err(e.into()),
        Err(flow::CreateError::Launcher(e)) => return Err(e.into()),
    };
    println!(
        "Created profile {:?} (id {}) from template {:?}",
        profile.name, profile.id, template.name
    );
    let printer = progress::Printer::new();
    let installed = flow::install(launcher, &template, &profile, &plan, &cancel, &|p| {
        printer.download("mods and packs", p)
    });
    printer.finish();
    let installed = installed.map_err(|e| {
        anyhow::Error::new(e).context(format!(
            "the profile {:?} was created, but its mods and packs were not all installed; \
             add them with `ferrite mod add` and `ferrite resourcepack add`",
            profile.name
        ))
    })?;
    if installed.modpacks > 0 {
        println!("Installed {} modpack(s)", installed.modpacks);
    }
    if !installed.missing.is_empty() {
        println!(
            "{} file(s) of them have to be downloaded by hand: see `ferrite modpack status \
             --profile {}`",
            installed.missing.len(),
            profile.id
        );
    }
    println!(
        "Installed {} mods and {} packs{}",
        installed.mods,
        installed.packs,
        if installed.switched_on > 0 {
            format!(" ({} switched on)", installed.switched_on)
        } else {
            String::new()
        }
    );
    Ok(Some(profile))
}

fn print_plan(template: &Template, plan: &TemplatePlan) {
    for w in &plan.check.warnings {
        eprintln!("warning: {w}");
    }
    for e in &plan.check.errors {
        eprintln!("error: {e}");
    }
    let target = match (&plan.minecraft, template.loader) {
        (Some(mc), Some(l)) => format!("Minecraft {mc} with {l}"),
        (Some(mc), None) => format!("Minecraft {mc}"),
        (None, _) => plan.profile.version.clone(),
    };
    println!(
        "Profile {:?} from template {:?} for {target}",
        plan.profile.name, template.name
    );
    if plan.items_unchecked {
        eprintln!("note: mods and packs were not looked up because the versions cannot be used");
        return;
    }
    for f in &plan.fits {
        match &f.fit {
            Fit::Version(v) => println!("  {:<14} {} {v}", f.kind.to_string(), f.title),
            Fit::NoVersion => println!(
                "  {:<14} {}: no version for {target}; left out",
                f.kind.to_string(),
                f.title
            ),
            Fit::Manual {
                file_name,
                page_url,
            } => println!(
                "  {:<14} {}: its author only allows downloading {file_name} on {}{}; left out",
                f.kind.to_string(),
                f.title,
                f.source.name(),
                page_url
                    .as_deref()
                    .map(|u| format!(" ({u})"))
                    .unwrap_or_default()
            ),
            Fit::Failed(why) => println!(
                "  {:<14} {}: could not be looked up ({why}); left out",
                f.kind.to_string(),
                f.title
            ),
        }
    }
    for m in plan.mods.mods.iter().filter(|m| !m.explicit) {
        println!(
            "  {:<14} {} {} (required by {})",
            "dependency",
            m.project.title,
            m.version.version_number,
            m.required_by.as_deref().unwrap_or("a mod")
        );
    }
    for note in plan.notes.iter().chain(&plan.mods.notes) {
        eprintln!("note: {note}");
    }
    for missing in &plan.mods.missing {
        eprintln!("warning: {missing}");
    }
    let left = plan.left_out().count();
    if left > 0 {
        eprintln!(
            "note: {left} of the template's mods and packs have no version that can be installed for {target}"
        );
    }
}
