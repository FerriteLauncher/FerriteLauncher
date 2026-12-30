//! `ferrite`: command line front end. It only parses arguments and prints;
//! all launcher logic lives in `ferrite-launcher`.

mod check;
mod crash;
mod culprit;
mod going_back;
mod groups;
mod history;
mod libraries;
mod migrate;
mod modpack_update;
mod modpacks;
mod mods;
mod multiplayer;
mod order;
mod output;
mod overrides;
mod packs;
mod profile;
mod progress;
mod server;
mod skins;
mod templates;
mod undo;
mod worlds;

use std::io::Write;
use std::path::PathBuf;
use std::sync::Arc;

use anyhow::{Context, Result, bail};
use clap::{Args, Parser, Subcommand};
use ferrite_accounts::Account;
use ferrite_accounts::auth::Session;
use ferrite_app::Hint;
use ferrite_app::flows::play::{self, PlayEvent, PlayTarget};
use ferrite_app::flows::session::{self, SessionError};
use ferrite_app::settings::client_id_or_default;
use ferrite_install::{ManifestSource, VersionType};
use ferrite_launcher::{
    JavaChoice, JavaSetting, Launcher, LauncherConfig, LoaderKind, LoaderRequest, ModCheck,
    Prepared, QuickPlay, SandboxLevel,
};
use ferrite_net::download::CancelToken;

#[derive(Parser)]
#[command(name = "ferrite", version, about = "Minecraft: Java Edition launcher")]
struct Cli {
    #[command(flatten)]
    global: Global,
    #[command(subcommand)]
    command: Command,
}

#[derive(Args)]
struct Global {
    /// Launcher data directory (versions, libraries, assets, runtimes).
    #[arg(long, global = true, env = "FERRITE_ROOT")]
    root: Option<PathBuf>,
    /// Version manifest URL (for mirrors).
    #[arg(long, global = true, env = "FERRITE_MANIFEST_URL")]
    manifest_url: Option<String>,
    /// Asset objects base URL (for mirrors).
    #[arg(long, global = true, env = "FERRITE_ASSETS_URL")]
    assets_url: Option<String>,
    /// Java runtime index URL (for mirrors).
    #[arg(long, global = true, env = "FERRITE_RUNTIME_INDEX_URL")]
    runtime_index_url: Option<String>,
    /// Fabric metadata service URL (for mirrors).
    #[arg(long, global = true, env = "FERRITE_FABRIC_META_URL")]
    fabric_meta_url: Option<String>,
    /// NeoForge maven repository URL (for mirrors).
    #[arg(long, global = true, env = "FERRITE_NEOFORGE_MAVEN_URL")]
    neoforge_maven_url: Option<String>,
    /// Modrinth API base URL (for mirrors and tests).
    #[arg(long, global = true, env = "FERRITE_MODRINTH_URL")]
    modrinth_url: Option<String>,
    /// CurseForge API base URL (for proxies and tests).
    #[arg(long, global = true, env = "FERRITE_CURSEFORGE_URL")]
    curseforge_url: Option<String>,
    /// Minecraft services base URL (sign-in, skins and capes; for tests).
    #[arg(long, global = true, env = "FERRITE_SERVICES_URL")]
    services_url: Option<String>,
    /// CurseForge API key. CurseForge answers only requests that carry
    /// one; the launcher ships none.
    #[arg(
        long,
        global = true,
        env = "FERRITE_CURSEFORGE_API_KEY",
        hide_env_values = true
    )]
    curseforge_api_key: Option<String>,
    /// Parallel downloads.
    #[arg(long, global = true, default_value_t = 16)]
    concurrency: usize,
}

#[derive(Subcommand)]
enum Command {
    /// List available versions.
    Versions {
        /// Include snapshots and old alpha/beta versions.
        #[arg(long)]
        all: bool,
        /// Only versions installed locally.
        #[arg(long)]
        installed: bool,
    },
    /// Download everything a version needs without starting it.
    Install {
        version: String,
        #[command(flatten)]
        loader: LoaderArgs,
    },
    /// List or install mod loaders (Fabric, NeoForge).
    Loader {
        #[command(subcommand)]
        action: LoaderAction,
    },
    /// Install (if needed) and start a version.
    Launch(Box<LaunchArgs>),
    /// Sign in with a Microsoft account (device code flow).
    Login {
        /// Azure application (client) id to use instead of Ferrite's own;
        /// it must be approved for the Minecraft API.
        #[arg(long, env = "FERRITE_CLIENT_ID")]
        client_id: Option<String>,
    },
    /// Manage stored accounts.
    Accounts {
        #[command(subcommand)]
        action: Option<AccountsAction>,
    },
    /// Show or change a Microsoft account's skin, or draw a preview.
    Skin {
        #[command(subcommand)]
        action: skins::SkinAction,
    },
    /// List, show or hide a Microsoft account's capes.
    Cape {
        #[command(subcommand)]
        action: Option<skins::CapeAction>,
    },
    /// Manage launch profiles (saved sets of launch settings).
    Profile {
        #[command(subcommand)]
        action: Option<profile::ProfileAction>,
    },
    /// Profile templates: a mod loader, mods, packs and settings to start
    /// new profiles from (`ferrite profile create --template`).
    #[command(alias = "templates")]
    Template {
        #[command(subcommand)]
        action: Option<templates::TemplateAction>,
    },
    /// The dedicated server of a profile: install, EULA, start, mods.
    Server {
        #[command(subcommand)]
        action: server::ServerAction,
    },
    /// The singleplayer worlds of a profile.
    #[command(alias = "worlds")]
    World {
        #[command(subcommand)]
        action: worlds::WorldAction,
    },
    /// The game's Multiplayer list of a profile: servers to join. (The
    /// server that Ferrite runs itself is `ferrite server`.)
    Multiplayer {
        #[command(subcommand)]
        action: multiplayer::MultiplayerAction,
    },
    /// Search Modrinth and CurseForge, and manage the mods of a profile.
    Mod {
        #[command(subcommand)]
        action: mods::ModAction,
    },
    /// Search Modrinth and CurseForge, and manage the resource packs of a
    /// profile.
    #[command(alias = "resourcepacks", alias = "rp")]
    Resourcepack {
        #[command(subcommand)]
        action: packs::PackAction,
    },
    /// Search Modrinth and CurseForge, and manage the shader packs of a
    /// profile (they load through Iris, which is added when missing).
    #[command(alias = "shaders", alias = "shaderpack")]
    Shader {
        #[command(subcommand)]
        action: packs::PackAction,
    },
    /// Say why the last game of a profile crashed, as far as its crash
    /// report, its log and the mods tell, and what to try.
    Crash(crash::CrashArgs),
    /// Move profiles from other launchers: the official one, Prism Launcher,
    /// MultiMC, CurseForge, the Modrinth App, ATLauncher, GDLauncher and Pandora Launcher, or
    /// from any game folder. They are copied; the other launcher keeps its
    /// own.
    Migrate {
        #[command(subcommand)]
        action: migrate::MigrateAction,
    },
    /// Import Modrinth (.mrpack) and CurseForge modpacks as new profiles.
    Modpack {
        #[command(subcommand)]
        action: modpacks::ModpackAction,
    },
    /// List Java runtimes found on this machine.
    Java,
    /// Show which sandbox levels this machine can enforce.
    Sandbox,
}

#[derive(Subcommand)]
enum AccountsAction {
    /// List accounts (default).
    List,
    /// Add an offline account. Needs a signed-in Microsoft account that
    /// owns Minecraft.
    AddOffline { name: String },
    /// Make an account the default.
    Select { account: String },
    /// Remove an account.
    Remove { account: String },
}

#[derive(Args, Clone)]
struct LoaderArgs {
    /// Install this mod loader on top of the Minecraft version.
    #[arg(long, value_parser = parse_kind)]
    loader: Option<LoaderKind>,
    /// Mod loader version (default: newest stable for the Minecraft version).
    #[arg(long, requires = "loader")]
    loader_version: Option<String>,
}

impl LoaderArgs {
    fn get(&self) -> Option<(LoaderKind, Option<String>)> {
        self.loader.map(|k| (k, self.loader_version.clone()))
    }
}

fn parse_kind(s: &str) -> Result<LoaderKind, String> {
    s.parse()
}

#[derive(Subcommand)]
enum LoaderAction {
    /// List loader versions, newest first.
    List {
        /// `fabric` or `neoforge`
        #[arg(value_parser = parse_kind)]
        loader: LoaderKind,
        /// Only versions for this Minecraft version.
        #[arg(long)]
        game: Option<String>,
        /// Include unstable (beta) versions.
        #[arg(long)]
        all: bool,
    },
    /// Install a loader and print the version id to launch.
    Install {
        /// `fabric` or `neoforge`
        #[arg(value_parser = parse_kind)]
        loader: LoaderKind,
        /// Minecraft version (optional for NeoForge with --loader-version).
        minecraft: Option<String>,
        /// Loader version (default: newest stable).
        #[arg(long)]
        loader_version: Option<String>,
    },
}

#[derive(Args)]
struct LaunchArgs {
    /// Version id, or `latest-release` / `latest-snapshot`. With
    /// `--loader`, the Minecraft version to install the loader for.
    version: String,
    #[command(flatten)]
    loader: LoaderArgs,
    /// Play offline under this name. Needs a signed-in Microsoft account
    /// that owns Minecraft, but no network.
    #[arg(long, conflicts_with = "account")]
    offline: Option<String>,
    /// Stored account (name or id); defaults to the selected one.
    #[arg(long)]
    account: Option<String>,
    /// Game directory (saves, options, mods).
    #[arg(long)]
    game_dir: Option<PathBuf>,
    /// Use this java executable, or a Java version such as `21` (found
    /// installed, or the Mojang runtime of that version downloaded).
    #[arg(long, value_parser = profile::parse_java)]
    java: Option<JavaSetting>,
    /// Never download a Java runtime.
    #[arg(long)]
    no_runtime_download: bool,
    /// Maximum heap in MiB.
    #[arg(long)]
    memory: Option<u32>,
    #[arg(long, requires = "height")]
    width: Option<u32>,
    #[arg(long, requires = "width")]
    height: Option<u32>,
    /// Start in demo mode.
    #[arg(long)]
    demo: bool,
    /// Join the server at this address when the game starts (from
    /// Minecraft 1.6 on).
    #[arg(long, conflicts_with = "world")]
    server: Option<String>,
    /// Open this singleplayer world when the game starts: the name of its
    /// folder in `saves`, or its name in the game. Works from Minecraft
    /// 1.20 on.
    #[arg(long)]
    world: Option<String>,
    /// Extra JVM argument (repeatable).
    #[arg(long = "jvm-arg", allow_hyphen_values = true)]
    jvm_args: Vec<String>,
    /// Isolate the game: `off` (default), `filesystem` (only its own
    /// files, network allowed) or `strict` (filesystem, and no network).
    #[arg(long, default_value_t = SandboxLevel::Off)]
    sandbox: SandboxLevel,
    /// Give a sandboxed game the account's access token itself, instead of
    /// keeping it here.
    #[arg(long)]
    real_token: bool,
    /// Do not check the mods before starting (a version with a mod loader
    /// is checked, and not started when the check finds errors).
    #[arg(long)]
    skip_mod_check: bool,
    /// Print the command instead of starting the game.
    #[arg(long)]
    dry_run: bool,
    /// Do not forward the game's output.
    #[arg(long)]
    quiet: bool,
    /// Extra game arguments after `--`.
    #[arg(last = true)]
    game_args: Vec<String>,
}

fn main() {
    // The helper of a sandboxed game is this program too.
    ferrite_launcher::run_sandbox_helper_if_asked();
    if let Err(e) = run() {
        let hint = e
            .chain()
            .find_map(Hint::of)
            .and_then(|h| cli_hint(&h))
            .unwrap_or_default();
        eprintln!("error: {e:#}{hint}");
        std::process::exit(1);
    }
}

/// What to do about an error, in terms of this program's commands. The
/// launcher's own error texts name no commands.
fn cli_hint(hint: &Hint) -> Option<&'static str> {
    Some(match hint {
        Hint::SignInAgain { .. } => "; run `ferrite login` again",
        Hint::ConfirmOwnership => "; sign in with one using `ferrite login`",
        Hint::ChooseJava { .. } => " (install one, pass --java, or allow runtime downloads)",
        Hint::InstallFirst => "; install it with `ferrite profile install`",
        Hint::AddRemote { .. } => "; give one with --remote",
        Hint::ChooseFolder => "; see `ferrite profile folder`",
        Hint::AgreeToEula => "; read it, then agree with `ferrite server eula --agree`",
        _ => return None,
    })
}

fn config(global: &Global) -> Result<LauncherConfig> {
    let root = match &global.root {
        Some(r) => r.clone(),
        None => ferrite_paths::Layout::default_root()
            .context("cannot determine a data directory; pass --root")?,
    };
    let mut c = LauncherConfig::new(root);
    if let Some(u) = &global.manifest_url {
        c.endpoints.manifest_url = u.clone();
    }
    if let Some(u) = &global.assets_url {
        c.endpoints.assets_base_url = u.clone();
    }
    if let Some(u) = &global.runtime_index_url {
        c.runtime_index_url = u.clone();
    }
    if let Some(u) = &global.fabric_meta_url {
        c.loader_endpoints.fabric_meta_url = u.clone();
    }
    if let Some(u) = &global.neoforge_maven_url {
        c.loader_endpoints.neoforge_maven_url = u.clone();
    }
    if let Some(u) = &global.modrinth_url {
        c.mod_endpoints.modrinth_url = u.clone();
    }
    if let Some(u) = &global.curseforge_url {
        c.mod_endpoints.curseforge_url = u.clone();
    }
    if let Some(u) = &global.services_url {
        c.services_url = u.clone();
    }
    c.mod_endpoints.curseforge_api_key = global.curseforge_api_key.clone();
    c.concurrency = global.concurrency;
    if let Err(e) = c.read_profile_defaults() {
        let e = anyhow::Error::from(e);
        eprintln!("warning: the default memory of all profiles is not used: {e:#}");
    }
    Ok(c)
}

fn run() -> Result<()> {
    let cli = Cli::parse();
    let mut cfg = config(&cli.global)?;
    match cli.command {
        Command::Versions { all, installed } => versions(&Launcher::new(cfg), all, installed),
        Command::Install { version, loader } => {
            let launcher = Launcher::new(cfg);
            let progress = progress::Printer::new();
            let cancel = CancelToken::new();
            let version = match loader.get() {
                Some((kind, loader_version)) => launcher.install_loader(
                    &LoaderRequest {
                        kind,
                        minecraft: Some(version),
                        version: loader_version,
                    },
                    &cancel,
                    &|e| progress.launch(&e),
                )?,
                None => version,
            };
            let installed =
                launcher
                    .installer()
                    .install(&version, &launcher.game_dir(), &cancel, &|e| {
                        progress.install(&e)
                    })?;
            progress.finish();
            println!(
                "Installed {} (needs Java {})",
                installed.version.id,
                installed.java_major()
            );
            Ok(())
        }
        Command::Launch(args) => {
            apply_launch_args(&mut cfg, &args)?;
            launch(Launcher::new(cfg), *args)
        }
        Command::Loader { action } => loader(&Launcher::new(cfg), action),
        Command::Login { client_id } => login(
            &Launcher::new(cfg),
            client_id_or_default(client_id.as_deref()),
        ),
        Command::Accounts { action } => {
            accounts(&Launcher::new(cfg), action.unwrap_or(AccountsAction::List))
        }
        Command::Skin { action } => skins::run_skin(cfg, action),
        Command::Cape { action } => skins::run_cape(
            cfg,
            action.unwrap_or(skins::CapeAction::List {
                account: skins::AccountArg::default(),
            }),
        ),
        Command::Profile { action } => profile::run(
            cfg,
            action.unwrap_or(profile::ProfileAction::List {
                json: false,
                group: None,
            }),
        ),
        Command::Template { action } => templates::run(
            cfg,
            action.unwrap_or(templates::TemplateAction::List { json: false }),
        ),
        Command::Mod { action } => mods::run(cfg, action),
        Command::Server { action } => server::run(cfg, action),
        Command::World { action } => worlds::run(cfg, action),
        Command::Multiplayer { action } => multiplayer::run(cfg, action),
        Command::Resourcepack { action } => {
            packs::run(cfg, ferrite_launcher::PackKind::ResourcePack, action)
        }
        Command::Shader { action } => packs::run(cfg, ferrite_launcher::PackKind::Shader, action),
        Command::Crash(args) => crash::run(&Launcher::new(cfg), &args),
        Command::Migrate { action } => migrate::run(cfg, action),
        Command::Modpack { action } => modpacks::run(cfg, action),
        Command::Sandbox => {
            sandbox_report();
            Ok(())
        }
        Command::Java => {
            let found = ferrite_java::discover(&[]);
            if found.is_empty() {
                println!("No Java runtime found.");
            }
            for j in found {
                println!(
                    "Java {:<3} {:<14} {:<8} {}",
                    j.major,
                    j.version,
                    j.arch.as_deref().unwrap_or("?"),
                    j.executable.display()
                );
            }
            Ok(())
        }
    }
}

fn versions(launcher: &Launcher, all: bool, installed: bool) -> Result<()> {
    let installer = launcher.installer();
    let local = installer.installed_versions();
    if installed {
        for id in local {
            println!("{id}");
        }
        return Ok(());
    }
    let (manifest, source) = installer.manifest()?;
    if source == ManifestSource::Cache {
        eprintln!("(offline: showing the cached version list)");
    }
    println!(
        "latest release: {}  latest snapshot: {}",
        manifest.latest.release, manifest.latest.snapshot
    );
    for v in &manifest.versions {
        if !all && v.kind != VersionType::Release {
            continue;
        }
        let mark = if local.contains(&v.id) { "*" } else { " " };
        println!("{mark} {:<24} {}", v.id, v.kind.as_str());
    }
    Ok(())
}

fn loader(launcher: &Launcher, action: LoaderAction) -> Result<()> {
    let loaders = launcher.loaders();
    match action {
        LoaderAction::List { loader, game, all } => {
            let versions: Vec<(String, String, bool)> = match loader {
                LoaderKind::Fabric => {
                    let fabric = loaders.fabric();
                    let list = match &game {
                        Some(g) => fabric.loaders_for(g)?,
                        None => fabric.loader_versions()?,
                    };
                    list.into_iter()
                        .map(|l| (l.version, game.clone().unwrap_or_default(), l.stable))
                        .collect()
                }
                LoaderKind::NeoForge => {
                    let neo = loaders.neoforge();
                    let list = match &game {
                        Some(g) => neo.versions_for(g)?,
                        None => neo.versions()?,
                    };
                    list.into_iter()
                        .map(|v| (v.version, v.minecraft.unwrap_or_default(), v.stable))
                        .collect()
                }
            };
            let mut shown = 0;
            for (version, minecraft, stable) in versions {
                if !all && !stable {
                    continue;
                }
                let note = if stable { "" } else { " (beta)" };
                if minecraft.is_empty() {
                    println!("{version}{note}");
                } else {
                    println!("{version:<24} minecraft {minecraft}{note}");
                }
                shown += 1;
            }
            if shown == 0 {
                eprintln!("No {loader} versions found (try --all).");
            }
            Ok(())
        }
        LoaderAction::Install {
            loader,
            minecraft,
            loader_version,
        } => {
            let progress = progress::Printer::new();
            let id = launcher.install_loader(
                &LoaderRequest {
                    kind: loader,
                    minecraft,
                    version: loader_version,
                },
                &CancelToken::new(),
                &|e| progress.launch(&e),
            )?;
            progress.finish();
            println!("Installed {id}; start it with `ferrite launch {id}`");
            Ok(())
        }
    }
}

fn apply_launch_args(cfg: &mut LauncherConfig, a: &LaunchArgs) -> Result<()> {
    cfg.game_dir = a.game_dir.clone();
    if let Some(j) = &a.java {
        cfg.java = JavaChoice::from(j);
    }
    cfg.download_runtime = !a.no_runtime_download;
    cfg.max_memory_mb = a.memory;
    cfg.resolution = a.width.zip(a.height);
    cfg.demo = a.demo;
    cfg.quick_play = match (&a.server, &a.world) {
        (Some(s), _) => Some(QuickPlay::Multiplayer(s.clone())),
        (_, Some(w)) => Some(QuickPlay::Singleplayer(worlds::to_open(
            &Launcher::new(cfg.clone()),
            w,
        )?)),
        _ => None,
    };
    cfg.extra_jvm_args = a.jvm_args.clone();
    cfg.extra_game_args = a.game_args.clone();
    cfg.sandbox = a.sandbox;
    cfg.real_token = a.real_token;
    if a.skip_mod_check {
        cfg.mod_check = ModCheck::Off;
    }
    Ok(())
}

fn launch(launcher: Launcher, args: LaunchArgs) -> Result<()> {
    // Resolve the player first so a bad account fails before downloads.
    let session = resolve_session(&launcher, args.offline.as_deref(), args.account.as_deref())?;
    let target = PlayTarget {
        version: args.version.clone(),
        loader: args.loader.get(),
        profile_id: None,
    };
    let prepared = prepare(&launcher, &target)?;
    check::before_launch(&launcher, &prepared, launcher.config().mod_check, None)?;
    start(
        &launcher,
        &prepared,
        &session,
        None,
        args.dry_run,
        args.quiet,
    )
}

/// Install what `target` needs and pick Java, printing the progress.
fn prepare(launcher: &Launcher, target: &PlayTarget) -> Result<Prepared> {
    let progress = progress::Printer::new();
    let prepared = play::prepare(launcher, target, &CancelToken::new(), &|e| {
        if let PlayEvent::Launch(e) = e {
            progress.launch(&e)
        }
    })?;
    progress.finish();
    Ok(prepared)
}

/// The session to play with: offline under `offline`, or the stored
/// account `account` (the selected one when `None`), refreshed if needed.
fn resolve_session(
    launcher: &Launcher,
    offline: Option<&str>,
    account: Option<&str>,
) -> Result<Session> {
    match session::resolve(launcher, offline, account) {
        Ok(s) => Ok(s),
        Err(SessionError::UnknownAccount(account)) => {
            bail!("no account {account:?}; see `ferrite accounts`")
        }
        Err(SessionError::NoAccount) => bail!(
            "no account; run `ferrite login` with a Microsoft account that owns Minecraft: Java Edition"
        ),
        Err(SessionError::Launcher(e)) => Err(e.into()),
    }
}

/// Print the command (`dry_run`) or start the game and wait for it.
/// The launch is recorded on `profile_id` once the game process exists.
fn start(
    launcher: &Launcher,
    prepared: &Prepared,
    session: &Session,
    profile_id: Option<&str>,
    dry_run: bool,
    quiet: bool,
) -> Result<()> {
    if dry_run {
        let command = launcher.command(prepared, session)?;
        for w in &command.warnings {
            eprintln!("Warning: {w}");
        }
        if let Some(sandbox) = &command.sandbox {
            eprintln!("Sandbox: {}", sandbox.summary());
        }
        for (i, a) in ferrite_launcher::redact(&command.spec, &session.access_token)
            .iter()
            .enumerate()
        {
            println!("{}{a}", if i == 0 { "" } else { "  " });
        }
        return Ok(());
    }

    let progress = progress::Printer::new();
    let on_event = |e: PlayEvent| match e {
        PlayEvent::Launch(e) => progress.launch(&e),
        PlayEvent::Started {
            pid,
            version,
            player,
        } => output::note!("Started {version} as {player} (pid {pid})"),
        PlayEvent::LookPutBack(done) => output::note!(
            "Put back the kept {}",
            match (done.skin, done.cape) {
                (true, true) => "skin and cape",
                (true, false) => "skin",
                _ => "cape",
            }
        ),
        PlayEvent::LookNotPutBack(problem) => {
            output::note!("warning: the kept skin and cape were not put back: {problem}")
        }
        PlayEvent::RecordFailed(problem) => {
            output::note!("warning: could not record the launch: {problem}")
        }
        PlayEvent::TimeNotRecorded(problem) => {
            output::note!("warning: could not record how long you played: {problem}")
        }
        PlayEvent::Exited(exit) => output::note!("Game exited with {}", exit.status),
        PlayEvent::Crashed(crash) => crash::print(&crash, profile_id.is_some()),
        PlayEvent::FailedAfterUpdate(plan) => undo::offer(&plan),
        PlayEvent::FailedAfterPackUpdate(plan) => modpack_update::offer(&plan),
        PlayEvent::ModsChanged(changes) => mods::tell_changed(&changes),
        PlayEvent::ModsNotNoted(problem) => {
            output::note!("warning: the mods of the sandboxed game are not watched: {problem}")
        }
        PlayEvent::Prepared(_) | PlayEvent::ModCheck(_) => {}
    };
    let game = play::start(
        launcher,
        prepared,
        session,
        profile_id,
        Arc::new(move |stream, line| {
            if !quiet {
                output::line(stream, line);
            }
        }),
        &on_event,
    )?;
    // The CLI has no stop button; Ctrl-C reaches the game directly.
    let exit = play::wait(launcher, prepared, game, &CancelToken::new(), &on_event)?;
    if !exit.success() {
        std::process::exit(exit.code().unwrap_or(1));
    }
    Ok(())
}

fn sandbox_report() {
    for level in SandboxLevel::ALL {
        let s = ferrite_launcher::sandbox_support(level);
        let state = if s.available {
            "available"
        } else {
            "not available"
        };
        println!("{:<11} {state}: {}", level.key(), s.mechanism);
        if level.is_enabled() {
            println!("            {}", level.description());
        }
        for m in &s.missing {
            println!("            not protected: {m}");
        }
    }
}

fn login(launcher: &Launcher, client_id: &str) -> Result<()> {
    // The tokens go to the system keychain; `login::start` finds out
    // before the player signs in whether that will work.
    let device = ferrite_app::flows::login::start(launcher, client_id)?;
    let code = device.code();
    eprintln!();
    eprintln!(
        "To sign in, open {} and enter the code {}",
        code.verification_uri, code.user_code
    );
    eprintln!("Waiting for you to finish signing in...");
    std::io::stderr().flush().ok();
    let name = device.finish(launcher, &CancelToken::new())?;
    println!("Signed in as {name}.");
    Ok(())
}

fn accounts(launcher: &Launcher, action: AccountsAction) -> Result<()> {
    let mut accounts = launcher.load_accounts()?;
    match action {
        AccountsAction::List => {
            if accounts.accounts.is_empty() {
                println!("No accounts.");
            }
            for a in &accounts.accounts {
                let selected = accounts.selected.as_deref() == Some(&a.id());
                let kind = match a {
                    Account::Offline { .. } => "offline",
                    Account::Microsoft { .. } => "microsoft",
                };
                println!(
                    "{} {:<16} {:<9} {}",
                    if selected { "*" } else { " " },
                    a.name(),
                    kind,
                    a.id()
                );
            }
            let offline = |a: &Account| matches!(a, Account::Offline { .. });
            if accounts.accounts.iter().any(offline)
                && !accounts.accounts.iter().any(Account::owns_minecraft)
            {
                eprintln!(
                    "Offline accounts cannot play until `ferrite login` confirms an account that owns Minecraft: Java Edition."
                );
            }
            return Ok(());
        }
        AccountsAction::AddOffline { name } => {
            launcher.add_offline_account(&mut accounts, &name)?;
        }
        AccountsAction::Select { account } => {
            let id = accounts
                .find(Some(&account))
                .map(Account::id)
                .with_context(|| format!("no account {account:?}"))?;
            accounts.selected = Some(id);
        }
        AccountsAction::Remove { account } => {
            let removed = accounts
                .remove(&account)
                .with_context(|| format!("no account {account:?}"))?;
            launcher.save_accounts(&accounts)?;
            if let Err(e) = ferrite_app::flows::kept_look::forget_account(launcher, &removed) {
                eprintln!(
                    "warning: {} was removed, but its kept skin could not be deleted: {e}",
                    removed.name()
                );
            }
            if let Err(e) = launcher.forget_tokens(&removed) {
                eprintln!(
                    "warning: {} was removed, but its tokens could not be deleted from the keychain: {e}",
                    removed.name()
                );
            }
            return Ok(());
        }
    }
    launcher.save_accounts(&accounts)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn login_takes_a_client_id_but_needs_none() {
        let given = |args: &[&str]| match Cli::try_parse_from(args).unwrap().command {
            Command::Login { client_id } => client_id,
            _ => panic!("expected login"),
        };
        let own = given(&["ferrite", "login", "--client-id", "my-own"]);
        assert_eq!(client_id_or_default(own.as_deref()), "my-own");
        // Only when the variable is not set; tests do not set it.
        if std::env::var_os("FERRITE_CLIENT_ID").is_none() {
            assert_eq!(given(&["ferrite", "login"]), None);
        }
    }
}
