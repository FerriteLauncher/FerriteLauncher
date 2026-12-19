//! `ferrite profile ...`: create, inspect, change, delete and launch profiles.

use std::path::PathBuf;

use anyhow::{Context, Result, bail};
use clap::{Args, Subcommand};
use ferrite_download::CancelToken;
use ferrite_launch_args::QuickPlay;
use ferrite_launcher::{
    GameDir, JavaSetting, LaunchEvent, Launcher, LauncherConfig, ModCheck, ModLoader, Profile,
    ProfileEdit, Resolution, SandboxLevel, VersionCheck,
};

use crate::{progress, resolve_session, start};

#[derive(Subcommand)]
pub enum ProfileAction {
    /// List profiles (default). `*` marks the selected one.
    List {
        /// Print the profiles as JSON.
        #[arg(long)]
        json: bool,
    },
    /// Show all settings of a profile (default: the selected one).
    Show {
        profile: Option<String>,
        /// Print the profile as JSON.
        #[arg(long)]
        json: bool,
    },
    /// Create a profile.
    Create {
        /// Display name (the id is derived from it).
        name: String,
        /// Minecraft version, or `latest-release` / `latest-snapshot`.
        version: String,
        #[command(flatten)]
        settings: Box<SettingArgs>,
        /// Select the new profile.
        #[arg(long)]
        select: bool,
        /// Save even when the Minecraft, loader or Java version cannot
        /// be used as given (unknown version, loader that does not
        /// support it).
        #[arg(long)]
        force: bool,
    },
    /// Change settings of a profile.
    Edit {
        profile: String,
        /// New display name (the id stays the same).
        #[arg(long)]
        name: Option<String>,
        /// Minecraft version, or `latest-release` / `latest-snapshot`.
        /// A pinned NeoForge version is unpinned (each NeoForge build is
        /// for one Minecraft version) unless --loader-version is given.
        #[arg(long)]
        version: Option<String>,
        #[command(flatten)]
        settings: Box<SettingArgs>,
        /// Save even when the Minecraft, loader or Java version cannot
        /// be used as given (unknown version, loader that does not
        /// support it).
        #[arg(long)]
        force: bool,
    },
    /// Copy a profile's settings into a new profile (game files are not copied).
    Copy { profile: String, new_name: String },
    /// Delete a profile.
    Delete {
        profile: String,
        /// Also delete the profile's own game directory (saves, mods,
        /// options). Shared and custom directories are never deleted.
        #[arg(long)]
        delete_game_dir: bool,
    },
    /// Make a profile the default for `ferrite profile launch`.
    Select { profile: String },
    /// Install (if needed) and start a profile (default: the selected one).
    Launch(Box<ProfileLaunchArgs>),
    /// Download and install everything a launch of the profile needs
    /// (game version, mod loader, libraries with the overrides applied,
    /// Java) without starting it, e.g. after changing versions.
    Install { profile: Option<String> },
    /// Change the libraries of the profile's version: another version of
    /// a library, a local jar instead, a library left out or added.
    Library {
        #[command(subcommand)]
        action: crate::libraries::LibraryAction,
    },
    /// Keep the profile's game directory in git (commits before each
    /// launch and after the game exits, optional push).
    Git {
        #[command(subcommand)]
        action: crate::history::GitAction,
    },
}

/// Settings shared by `create` and `edit`. Every flag is optional; on
/// `edit`, only the flags given change anything.
#[derive(Args, Default)]
pub struct SettingArgs {
    /// `fabric`, `neoforge` or `none`.
    #[arg(long, value_parser = parse_loader)]
    loader: Option<LoaderChoice>,
    /// Pin the loader version, or `latest` for the newest stable one.
    #[arg(long, value_parser = parse_latest)]
    loader_version: Option<Latest>,
    /// `instance` (own directory, the default), `shared`, or a path.
    #[arg(long, value_parser = parse_game_dir)]
    game_dir: Option<GameDir>,
    /// `auto` (what the Minecraft version asks for), a Java version such
    /// as `21`, or the path of a java executable.
    #[arg(long, value_parser = parse_java)]
    java: Option<JavaSetting>,
    /// Never download a Java runtime for this profile.
    #[arg(long, conflicts_with = "java_download")]
    no_java_download: bool,
    /// Allow downloading a Java runtime again.
    #[arg(long)]
    java_download: bool,
    /// Maximum heap in MiB, or `default`.
    #[arg(long, value_parser = parse_memory)]
    memory: Option<Reset<u32>>,
    /// Initial heap in MiB, or `default`.
    #[arg(long, value_parser = parse_memory)]
    min_memory: Option<Reset<u32>>,
    /// Window size as WIDTHxHEIGHT, or `default`.
    #[arg(long, value_parser = parse_resolution)]
    resolution: Option<Reset<Resolution>>,
    /// Extra JVM argument (repeatable; replaces the stored list).
    #[arg(long = "jvm-arg", allow_hyphen_values = true)]
    jvm_args: Vec<String>,
    /// Remove all extra JVM arguments.
    #[arg(long, conflicts_with = "jvm_args")]
    clear_jvm_args: bool,
    /// Extra game argument (repeatable; replaces the stored list).
    #[arg(long = "game-arg", allow_hyphen_values = true)]
    game_args: Vec<String>,
    /// Remove all extra game arguments.
    #[arg(long, conflicts_with = "game_args")]
    clear_game_args: bool,
    /// Stored account to play as, or `default` for the selected account.
    #[arg(long)]
    account: Option<String>,
    /// Isolate the game: `off`, `filesystem` (only its own files, network
    /// allowed) or `strict` (filesystem, and no network).
    #[arg(long)]
    sandbox: Option<SandboxLevel>,
    /// Check the mods before each launch: `strict` (default; do not start
    /// when there are errors), `warn` (only report) or `off`.
    #[arg(long)]
    mod_check: Option<ModCheck>,
}

#[derive(Args)]
pub struct ProfileLaunchArgs {
    profile: Option<String>,
    /// Play offline under this name instead of the profile's account.
    #[arg(long, conflicts_with = "account")]
    offline: Option<String>,
    /// Play as this stored account instead of the profile's account.
    #[arg(long)]
    account: Option<String>,
    /// Join this server on start (1.20+).
    #[arg(long, conflicts_with = "world")]
    server: Option<String>,
    /// Open this singleplayer world on start (1.20+).
    #[arg(long)]
    world: Option<String>,
    /// Start in demo mode.
    #[arg(long)]
    demo: bool,
    /// Use this sandbox level for this launch instead of the profile's.
    #[arg(long)]
    sandbox: Option<SandboxLevel>,
    /// Do not check the mods before this launch.
    #[arg(long)]
    skip_mod_check: bool,
    /// Print the command instead of starting the game.
    #[arg(long)]
    dry_run: bool,
    /// Do not forward the game's output.
    #[arg(long)]
    quiet: bool,
}

#[derive(Clone, Copy)]
enum LoaderChoice {
    None,
    Some(ModLoader),
}

#[derive(Clone)]
enum Latest {
    Latest,
    Version(String),
}

#[derive(Clone)]
enum Reset<T> {
    Default,
    Value(T),
}

impl<T> Reset<T> {
    fn into_option(self) -> Option<T> {
        match self {
            Reset::Default => None,
            Reset::Value(v) => Some(v),
        }
    }
}

fn parse_loader(s: &str) -> Result<LoaderChoice, String> {
    if s.eq_ignore_ascii_case("none") || s.eq_ignore_ascii_case("vanilla") {
        return Ok(LoaderChoice::None);
    }
    s.parse().map(LoaderChoice::Some)
}

fn parse_latest(s: &str) -> Result<Latest, String> {
    Ok(if s.eq_ignore_ascii_case("latest") {
        Latest::Latest
    } else {
        Latest::Version(s.to_owned())
    })
}

fn parse_game_dir(s: &str) -> Result<GameDir, String> {
    Ok(match s {
        "instance" => GameDir::Instance,
        "shared" => GameDir::Shared,
        path => GameDir::Custom {
            path: absolute(path)?,
        },
    })
}

pub(crate) fn parse_java(s: &str) -> Result<JavaSetting, String> {
    if s == "auto" {
        return Ok(JavaSetting::Auto);
    }
    // A Java version: `21`, `java21`, `java-21` or `1.8`.
    let digits = s
        .strip_prefix("java")
        .map(|r| r.trim_start_matches('-'))
        .unwrap_or(s);
    if !digits.is_empty() && digits.chars().all(|c| c.is_ascii_digit() || c == '.') {
        let major = ferrite_java::parse_major(digits)
            .filter(|_| !digits.contains('.') || digits.starts_with("1."))
            .ok_or_else(|| {
                format!("invalid Java version {s:?} (use the major version, e.g. 8, 17 or 21)")
            })?;
        return Ok(JavaSetting::Version { major });
    }
    // A bare command name (`java`) is looked up on PATH at launch time.
    let path = if s.contains(['/', '\\']) {
        absolute(s)?
    } else {
        PathBuf::from(s)
    };
    Ok(JavaSetting::Path { path })
}

fn absolute(path: &str) -> Result<PathBuf, String> {
    std::path::absolute(path).map_err(|e| format!("invalid path {path:?}: {e}"))
}

fn parse_memory(s: &str) -> Result<Reset<u32>, String> {
    if s == "default" {
        return Ok(Reset::Default);
    }
    s.parse()
        .map(Reset::Value)
        .map_err(|_| format!("invalid memory size {s:?} (MiB, e.g. 4096, or `default`)"))
}

fn parse_resolution(s: &str) -> Result<Reset<Resolution>, String> {
    if s == "default" {
        return Ok(Reset::Default);
    }
    s.parse().map(Reset::Value)
}

impl SettingArgs {
    fn edit(&self) -> ProfileEdit {
        let list = |values: &Vec<String>, clear: bool| {
            (clear || !values.is_empty()).then(|| values.clone())
        };
        ProfileEdit {
            loader: self.loader.map(|l| match l {
                LoaderChoice::None => None,
                LoaderChoice::Some(kind) => Some(kind),
            }),
            loader_version: self.loader_version.clone().map(|v| match v {
                Latest::Latest => None,
                Latest::Version(v) => Some(v),
            }),
            game_dir: self.game_dir.clone(),
            java: self.java.clone(),
            download_java: if self.no_java_download {
                Some(false)
            } else if self.java_download {
                Some(true)
            } else {
                None
            },
            max_memory_mb: self.memory.clone().map(Reset::into_option),
            min_memory_mb: self.min_memory.clone().map(Reset::into_option),
            resolution: self.resolution.clone().map(Reset::into_option),
            jvm_args: list(&self.jvm_args, self.clear_jvm_args),
            game_args: list(&self.game_args, self.clear_game_args),
            account: self.account.clone().map(|a| (a != "default").then_some(a)),
            sandbox: self.sandbox,
            mod_check: self.mod_check,
            ..Default::default()
        }
    }
}

pub fn run(mut cfg: LauncherConfig, action: ProfileAction) -> Result<()> {
    let launcher = Launcher::new(cfg.clone());
    let store = launcher.profiles();
    match action {
        ProfileAction::List { json } => {
            let list = store.list()?;
            for (path, problem) in &list.problems {
                eprintln!("warning: skipped {}: {problem:#}", path.display());
            }
            if json {
                println!("{}", serde_json::to_string_pretty(&list.profiles)?);
                return Ok(());
            }
            if list.profiles.is_empty() {
                println!("No profiles. Create one with `ferrite profile create <name> <version>`.");
            }
            let selected = store.selected()?;
            for p in &list.profiles {
                let mark = if selected.as_deref() == Some(p.id.as_str()) {
                    "*"
                } else {
                    " "
                };
                println!(
                    "{mark} {:<24} {:<16} {:<20} {}",
                    p.name,
                    p.version,
                    p.loader_label(),
                    p.id
                );
            }
        }
        ProfileAction::Show { profile, json } => {
            let p = store.resolve(profile.as_deref())?;
            if json {
                println!("{}", serde_json::to_string_pretty(&p)?);
            } else {
                show(&launcher, &p);
            }
        }
        ProfileAction::Create {
            name,
            version,
            settings,
            select,
            force,
        } => {
            warn_unknown_account(&launcher, settings.account.as_deref());
            let edit = settings.edit();
            let mut candidate = Profile::new("new", name.trim(), &version);
            edit.apply(&mut candidate)?;
            check_versions(&launcher, &candidate, force)?;
            let p = store.create(&name, &version, &edit)?;
            if select {
                store.select(&p.id)?;
            }
            println!("Created profile {:?} (id {})", p.name, p.id);
        }
        ProfileAction::Edit {
            profile,
            name,
            version,
            settings,
            force,
        } => {
            let edit = ProfileEdit {
                name,
                version,
                ..settings.edit()
            };
            if edit.is_empty() {
                bail!("nothing to change; see `ferrite profile edit --help`");
            }
            warn_unknown_account(&launcher, settings.account.as_deref());
            let before = store.find(&profile)?;
            let mut after = before.clone();
            edit.apply(&mut after)?;
            let versions_changed = before.version != after.version || before.loader != after.loader;
            let check = if versions_changed || before.java != after.java {
                Some(check_versions(&launcher, &after, force)?)
            } else {
                None
            };
            let p = store.update(&profile, &edit)?;
            println!("Updated profile {:?}", p.name);
            if versions_changed {
                after_version_change(&launcher, &before, &p, &edit, check.as_ref());
            }
        }
        ProfileAction::Copy { profile, new_name } => {
            let p = store.duplicate(&profile, &new_name)?;
            println!("Created profile {:?} (id {})", p.name, p.id);
        }
        ProfileAction::Delete {
            profile,
            delete_game_dir,
        } => {
            let deleted = store.delete(&profile, delete_game_dir)?;
            println!("Deleted profile {:?}", deleted.profile.name);
            let dir = deleted.profile.game_dir_path(launcher.layout());
            match deleted.game_dir {
                Some(dir) => println!("Deleted its game directory {}", dir.display()),
                None if deleted.profile.game_dir.is_owned() && dir.exists() => {
                    println!("Its game directory was kept: {}", dir.display())
                }
                None => {}
            }
            let repo = launcher.layout().profile_repo(&deleted.profile.id);
            match deleted.repo {
                Some(repo) => println!("Deleted its git history {}", repo.display()),
                None if repo.exists() => println!("Its git history was kept: {}", repo.display()),
                None => {}
            }
        }
        ProfileAction::Git { action } => return crate::history::run(&launcher, action),
        ProfileAction::Library { action } => return crate::libraries::run(&launcher, action),
        ProfileAction::Select { profile } => {
            let p = store.select(&profile)?;
            println!("Selected profile {:?}", p.name);
        }
        ProfileAction::Install { profile } => {
            let profile = store.resolve(profile.as_deref()).with_context(|| {
                if profile.is_none() {
                    "pass a profile name or run `ferrite profile select <name>`"
                } else {
                    "see `ferrite profile list`"
                }
            })?;
            cfg.apply_profile(&profile);
            let launcher = Launcher::new(cfg);
            let progress = progress::Printer::new();
            let prepared =
                launcher.prepare_profile(&profile, &CancelToken::new(), &|e: LaunchEvent| {
                    progress.launch(&e)
                })?;
            progress.finish();
            println!(
                "Installed {} for profile {:?}; it runs on Java {} ({})",
                prepared.installed.version.id,
                profile.name,
                prepared.java.version,
                prepared.java.executable.display()
            );
        }
        ProfileAction::Launch(args) => {
            let profile = store.resolve(args.profile.as_deref()).with_context(|| {
                if args.profile.is_none() {
                    "pass a profile name or run `ferrite profile select <name>`"
                } else {
                    "see `ferrite profile list`"
                }
            })?;
            cfg.apply_profile(&profile);
            if let Some(level) = args.sandbox {
                cfg.sandbox = level;
            }
            if args.skip_mod_check {
                cfg.mod_check = ModCheck::Off;
            }
            cfg.demo = args.demo;
            cfg.quick_play = match (&args.server, &args.world) {
                (Some(s), _) => Some(QuickPlay::Multiplayer(s.clone())),
                (_, Some(w)) => Some(QuickPlay::Singleplayer(w.clone())),
                _ => None,
            };
            let launcher = Launcher::new(cfg);
            let account = args.account.as_deref().or(profile.account.as_deref());
            let session = resolve_session(&launcher, args.offline.as_deref(), account)?;

            eprintln!(
                "Profile {:?}: {} {}",
                profile.name,
                profile.version,
                profile.loader_label()
            );
            let progress = progress::Printer::new();
            let prepared =
                launcher.prepare_profile(&profile, &CancelToken::new(), &|e: LaunchEvent| {
                    progress.launch(&e)
                })?;
            progress.finish();
            crate::check::before_launch(&launcher, &prepared, launcher.config().mod_check)?;
            start(
                &launcher,
                &prepared,
                &session,
                args.dry_run,
                args.quiet,
                || {
                    if let Err(e) = launcher.record_played(&profile.id) {
                        eprintln!("warning: could not record the launch: {e:#}");
                    }
                },
            )?;
        }
    }
    Ok(())
}

/// Check the versions of a profile about to be saved. Fails (nothing is
/// saved) when they cannot work, unless `force`.
pub(crate) fn check_versions(
    launcher: &Launcher,
    p: &Profile,
    force: bool,
) -> Result<VersionCheck> {
    let check = launcher.check_versions(p);
    for w in &check.warnings {
        eprintln!("warning: {w}");
    }
    if !check.is_ok() {
        for e in &check.errors {
            eprintln!("error: {e}");
        }
        if !force {
            bail!("nothing was saved; change the versions, or pass --force to save anyway");
        }
    }
    Ok(check)
}

/// What else changes for a profile whose Minecraft or loader version
/// changed.
fn after_version_change(
    launcher: &Launcher,
    before: &Profile,
    after: &Profile,
    edit: &ProfileEdit,
    check: Option<&VersionCheck>,
) {
    let newest = check
        .and_then(|c| c.loader_version.as_deref())
        .map(|v| format!(" ({v})"))
        .unwrap_or_default();
    if let (Some(old), Some(new)) = (&before.loader, &after.loader) {
        if old.kind == ModLoader::NeoForge
            && new.kind == ModLoader::NeoForge
            && old.version.is_some()
            && new.version.is_none()
            && edit.loader_version.is_none()
        {
            println!(
                "NeoForge {} was made for Minecraft {}; the profile now uses the newest NeoForge for {}{newest}.",
                old.version.as_deref().unwrap_or_default(),
                before.version,
                after.version
            );
        }
    }
    if let Some(n) = launcher.mods_for_other_versions(after).filter(|n| *n > 0) {
        println!(
            "{n} mod(s) were added for another Minecraft version or loader: `ferrite mod update --profile {id}` gets versions for this one, `ferrite mod check --profile {id}` shows what no longer fits.",
            id = after.id
        );
    }
    if !after.library_overrides.is_empty() {
        println!(
            "The profile has {} library override(s); check them with `ferrite profile library list --profile {}` once the new version is installed.",
            after.library_overrides.len(),
            after.id
        );
    }
    println!(
        "The new version is installed at the next launch, or now with `ferrite profile install {}`.",
        after.id
    );
}

fn warn_unknown_account(launcher: &Launcher, account: Option<&str>) {
    let Some(account) = account.filter(|a| *a != "default") else {
        return;
    };
    if let Ok(accounts) = launcher.load_accounts() {
        if accounts.find(Some(account)).is_none() {
            eprintln!(
                "warning: no stored account {account:?} yet; add it before launching (see `ferrite accounts`)"
            );
        }
    }
}

fn show(launcher: &Launcher, p: &Profile) {
    let or_default = |v: Option<String>| v.unwrap_or_else(|| "default".to_owned());
    let game_dir = match &p.game_dir {
        GameDir::Instance => "own",
        GameDir::Shared => "shared",
        GameDir::Custom { .. } => "custom",
    };
    let java = p.java.label();
    let rows = [
        ("Name", p.name.clone()),
        ("Id", p.id.clone()),
        ("Version", p.version.clone()),
        ("Loader", p.loader_label()),
        (
            "Game dir",
            format!(
                "{} ({game_dir})",
                p.game_dir_path(launcher.layout()).display()
            ),
        ),
        (
            "Java",
            format!(
                "{java}{}",
                if p.download_java {
                    ""
                } else {
                    " (no downloads)"
                }
            ),
        ),
        (
            "Memory",
            format!(
                "max {}, min {}",
                or_default(p.max_memory_mb.map(|m| format!("{m} MiB"))),
                or_default(p.min_memory_mb.map(|m| format!("{m} MiB")))
            ),
        ),
        ("Window", or_default(p.resolution.map(|r| r.to_string()))),
        ("JVM args", p.jvm_args.join(" ")),
        ("Game args", p.game_args.join(" ")),
        ("Account", or_default(p.account.clone())),
        (
            "Sandbox",
            format!("{} ({})", p.sandbox, p.sandbox.description()),
        ),
        (
            "Mod check",
            format!("{} ({})", p.mod_check, p.mod_check.description()),
        ),
        (
            "Overrides",
            if p.dependency_overrides.is_empty() {
                "none".to_owned()
            } else {
                p.dependency_overrides
                    .iter()
                    .map(ToString::to_string)
                    .collect::<Vec<_>>()
                    .join(", ")
            },
        ),
        (
            "Libraries",
            if p.library_overrides.is_empty() {
                "as the version has them".to_owned()
            } else {
                p.library_overrides
                    .iter()
                    .map(ToString::to_string)
                    .collect::<Vec<_>>()
                    .join(", ")
            },
        ),
        (
            "Git",
            match &p.git {
                None => "off".to_owned(),
                Some(g) if g.push => format!("on, pushes to {}", g.remote),
                Some(_) => "on".to_owned(),
            },
        ),
        (
            "Last played",
            p.last_played
                .map(|t| format!("{t} (Unix time)"))
                .unwrap_or_else(|| "never".to_owned()),
        ),
    ];
    for (key, value) in rows {
        println!("{key:<12} {value}");
    }
}
