//! `ferrite server ...`: the dedicated server of a profile.

use std::io::BufRead;
use std::sync::Arc;

use anyhow::{Context, Result, bail};
use clap::Subcommand;
use ferrite_app::flows::mod_projects::Builds;
use ferrite_app::flows::server::{self as flow, ServerProperties, ServerRunError, ServerRunEvent};
use ferrite_launcher::{
    HistoryKind, InstallRequest, JavaSetting, Launcher, LauncherConfig, ModCheck, ModSource,
    Profile, ServerEvent, ServerSetting, ServerStep,
};
use ferrite_net::download::CancelToken;
use ferrite_process::Stream;
use ferrite_server::mods::{Basis, SharedMod};

use crate::mods::{AddFiles, add_files, is_local, parse_channel, split_source};
use crate::{output, progress};

#[derive(Subcommand)]
pub enum ServerAction {
    /// Give the profile a server (nothing is downloaded yet).
    Create {
        #[arg(long)]
        profile: Option<String>,
        /// Maximum heap of the server in MiB.
        #[arg(long)]
        memory: Option<u32>,
    },
    /// Show the server: what is installed, the EULA, the port and mods.
    Show {
        #[arg(long)]
        profile: Option<String>,
    },
    /// Download the server files for the profile's Minecraft version and
    /// loader (again, when they changed).
    Install {
        #[arg(long)]
        profile: Option<String>,
    },
    /// Show the Minecraft EULA, or record that you agree to it.
    Eula {
        #[arg(long)]
        profile: Option<String>,
        /// You have read the Minecraft EULA and agree to it.
        #[arg(long)]
        agree: bool,
    },
    /// Start the server and pass what you type to its console (`stop`
    /// stops it).
    Start {
        #[arg(long)]
        profile: Option<String>,
        /// Start even when the server's mods check finds errors.
        #[arg(long)]
        force: bool,
        /// Do not build the mods from projects that changed (see `ferrite mod
        /// project`); start with the jars that are there.
        #[arg(long)]
        no_build: bool,
        /// Install and copy the mods as for a start, then print the
        /// command instead of running it.
        #[arg(long)]
        dry_run: bool,
    },
    /// Change the server's settings.
    Set {
        #[arg(long)]
        profile: Option<String>,
        /// Maximum heap in MiB, or `default`.
        #[arg(long)]
        memory: Option<String>,
        /// `auto`, a major version (`21`) or a path to `java`.
        #[arg(long, value_parser = crate::profile::parse_java)]
        java: Option<JavaSetting>,
        /// Extra JVM argument (repeatable; replaces the stored list).
        #[arg(long = "jvm-arg", allow_hyphen_values = true)]
        jvm_args: Vec<String>,
        #[arg(long, conflicts_with = "jvm_args")]
        clear_jvm_args: bool,
        /// The port players connect to (server.properties).
        #[arg(long)]
        port: Option<u16>,
        /// The text shown in the server list (server.properties).
        #[arg(long)]
        motd: Option<String>,
        /// Most players at once (server.properties).
        #[arg(long)]
        max_players: Option<u32>,
    },
    /// The server's mods: the profile's mods it shares and its own.
    Mod {
        #[command(subcommand)]
        action: ServerModAction,
    },
    /// Git history of the server directory, in a repository of its own
    /// (with its own remote), committed before the server starts and
    /// after it stops.
    Git {
        #[command(subcommand)]
        action: crate::history::GitAction,
    },
    /// Remove the server from the profile, and its directory with the
    /// world.
    Delete {
        #[arg(long)]
        profile: Option<String>,
        /// Delete the server directory, world included.
        #[arg(long)]
        delete_world: bool,
    },
}

#[derive(Subcommand)]
pub enum ServerModAction {
    /// List the profile's mods (shared or left out) and the server's own.
    List {
        #[arg(long)]
        profile: Option<String>,
        /// Print the shared mods as JSON.
        #[arg(long)]
        json: bool,
    },
    /// Leave profile mods off the server (name, file name, project id).
    LeaveOut {
        #[arg(required = true)]
        mods: Vec<String>,
        #[arg(long)]
        profile: Option<String>,
    },
    /// Put profile mods on the server, also ones made for the client only.
    Share {
        #[arg(required = true)]
        mods: Vec<String>,
        #[arg(long)]
        profile: Option<String>,
    },
    /// Download mods for the server alone, or copy `.jar` files there, with
    /// their dependencies.
    Add {
        /// Project ids or slugs, or paths of `.jar` files.
        #[arg(required = true)]
        projects: Vec<String>,
        #[arg(long)]
        profile: Option<String>,
        /// `modrinth` (default) or `curseforge` for names without a
        /// `source:` prefix.
        #[arg(long, default_value = "modrinth", value_parser = crate::mods::parse_source)]
        source: ModSource,
        #[arg(long, default_value = "release", value_parser = parse_channel)]
        channel: ferrite_launcher::Channel,
        #[arg(long)]
        dry_run: bool,
    },
    /// Remove a mod the server has alone.
    Remove {
        r#mod: String,
        #[arg(long)]
        profile: Option<String>,
        /// Remove it even when other server mods need it.
        #[arg(long)]
        force: bool,
    },
}

/// Opens a profile that has a server, with a launcher set up for it.
type OpenServer<'a> = dyn Fn(Option<&str>) -> Result<(Profile, Launcher)> + 'a;

pub fn run(cfg: LauncherConfig, action: ServerAction) -> Result<()> {
    let base = Launcher::new(cfg.clone());
    let open = |key: Option<&str>| -> Result<(Profile, Launcher)> {
        let profile = base
            .profiles()
            .resolve(key)
            .context("no profile given and none selected (use --profile)")?;
        // The profile's own settings (Java downloads, overrides) apply.
        let mut cfg = cfg.clone();
        cfg.apply_profile(&profile);
        Ok((profile, Launcher::new(cfg)))
    };
    let with_server = |key: Option<&str>| -> Result<(Profile, Launcher)> {
        let (p, l) = open(key)?;
        if p.server.is_none() {
            bail!(
                "profile {} has no server; create one with `ferrite server create --profile {}`",
                p.name,
                p.id
            );
        }
        Ok((p, l))
    };
    match action {
        ServerAction::Create { profile, memory } => {
            let (mut p, launcher) = open(profile.as_deref())?;
            if p.server.is_some() {
                bail!("profile {} already has a server", p.name);
            }
            p.server = Some(ServerSetting {
                max_memory_mb: memory,
                ..ServerSetting::default()
            });
            p.validate()?;
            launcher.profiles().save(&p)?;
            println!(
                "Profile {} has a server now, in {}.",
                p.name,
                launcher.server_dir(&p).path().display()
            );
            println!(
                "It shares the profile's mods that work on a server; start it with `ferrite server start --profile {}`.",
                p.id
            );
            Ok(())
        }
        ServerAction::Show { profile } => {
            let (p, launcher) = with_server(profile.as_deref())?;
            show(&launcher, &p)
        }
        ServerAction::Install { profile } => {
            let (p, launcher) = with_server(profile.as_deref())?;
            let printer = progress::Printer::new();
            let record = launcher
                .install_server(&p, &CancelToken::new(), &|e| print_install(&printer, &e))?;
            printer.finish();
            println!(
                "Installed the server: Minecraft {} (needs Java {}).",
                record.label(),
                record.java_major
            );
            Ok(())
        }
        ServerAction::Eula { profile, agree } => {
            let (p, launcher) = with_server(profile.as_deref())?;
            let state = launcher.server_state(&p)?;
            if agree {
                flow::accept_eula(&launcher, &p)?;
                println!(
                    "Recorded that you agree to the Minecraft EULA ({}) for the server of {}.",
                    flow::EULA_URL,
                    p.name
                );
            } else if state.eula {
                println!(
                    "You agreed to the Minecraft EULA ({}) for this server.",
                    flow::EULA_URL
                );
            } else {
                println!(
                    "The server only starts once you agree to the Minecraft EULA. Read it at {}",
                    flow::EULA_URL
                );
                println!(
                    "If you agree, run `ferrite server eula --agree --profile {}`.",
                    p.id
                );
            }
            Ok(())
        }
        ServerAction::Start {
            profile,
            force,
            no_build,
            dry_run,
        } => {
            let (p, launcher) = with_server(profile.as_deref())?;
            if dry_run {
                return dry_run_command(&launcher, &p);
            }
            // Without the agreement nothing starts, so nothing is built either.
            if launcher.server_state(&p)?.eula {
                crate::mod_projects::before_start(&launcher, &p, no_build)?;
            }
            start(&launcher, &p, force)
        }
        ServerAction::Set {
            profile,
            memory,
            java,
            jvm_args,
            clear_jvm_args,
            port,
            motd,
            max_players,
        } => {
            let (mut p, launcher) = with_server(profile.as_deref())?;
            let s = p.server.as_mut().expect("checked");
            if let Some(m) = memory {
                s.max_memory_mb = if m == "default" {
                    None
                } else {
                    Some(m.parse().with_context(|| {
                        format!("invalid memory size {m:?} (MiB, e.g. 4096, or `default`)")
                    })?)
                };
            }
            if let Some(j) = java {
                s.java = j;
            }
            if clear_jvm_args || !jvm_args.is_empty() {
                s.jvm_args = jvm_args;
            }
            p.validate()?;
            launcher.profiles().save(&p)?;
            if port.is_some() || motd.is_some() || max_players.is_some() {
                flow::save_properties(
                    &launcher,
                    &p,
                    &ServerProperties {
                        port,
                        motd,
                        max_players,
                        online_mode: None,
                    },
                )?;
            }
            println!("Saved the server settings of {}.", p.name);
            Ok(())
        }
        ServerAction::Mod { action } => mods(action, &with_server),
        ServerAction::Delete {
            profile,
            delete_world,
        } => {
            let (mut p, launcher) = with_server(profile.as_deref())?;
            if !delete_world {
                bail!(
                    "this deletes the server's directory, world included ({}); pass --delete-world to go ahead",
                    launcher.server_dir(&p).path().display()
                );
            }
            launcher.delete_server(&p)?;
            p.server = None;
            launcher.profiles().save(&p)?;
            println!("Removed the server of {} and its world.", p.name);
            let repo = launcher.server_repo(&p);
            if repo.exists() {
                println!(
                    "Its git history was kept at {} (it goes with the profile)",
                    repo.git_dir().display()
                );
            }
            Ok(())
        }
        ServerAction::Git { action } => crate::history::run_of(&base, HistoryKind::Server, action),
    }
}

fn print_install(printer: &progress::Printer, e: &ServerEvent) {
    match e {
        ServerEvent::Step(step) => {
            printer.finish();
            eprintln!(
                "{}",
                match step {
                    ServerStep::Version => "Reading the version...",
                    ServerStep::Loader => "Picking the mod loader version...",
                    ServerStep::Files => "Downloading the server files...",
                    ServerStep::Installer => "Downloading the NeoForge installer...",
                    ServerStep::RunInstaller => "Running the NeoForge installer...",
                }
            );
        }
        ServerEvent::Download(p) => printer.download("server files", p),
        ServerEvent::Launch(e) => printer.launch(e),
        // The installer is chatty; its last lines are in errors.
        ServerEvent::InstallerOutput(_) => {}
    }
}

fn basis(m: &SharedMod) -> &'static str {
    match (m.runs_on_server, m.basis) {
        (Some(true), Basis::Source) => "works on servers, says its source",
        (Some(false), Basis::Source) => "client only, says its source",
        (Some(true), Basis::Jar) => "works on servers, says its jar",
        (Some(false), Basis::Jar) => "client only, says its jar",
        _ => "nobody says whether it works on servers",
    }
}

fn show(launcher: &Launcher, p: &Profile) -> Result<()> {
    let state = launcher.server_state(p)?;
    let s = p.server.as_ref().expect("checked");
    println!("Server of {}", p.name);
    println!("  Directory: {}", launcher.server_dir(p).path().display());
    match &state.record {
        Some(r) if state.fits => println!("  Installed: Minecraft {}", r.label()),
        Some(r) => println!(
            "  Installed: Minecraft {} (the profile changed; it is installed again at the next start)",
            r.label()
        ),
        None => println!("  Installed: not yet (installed at the first start)"),
    }
    println!(
        "  EULA: {}",
        if state.eula {
            "you agreed"
        } else {
            "not agreed yet (`ferrite server eula`)"
        }
    );
    println!("  Port: {}", state.port);
    if let Some(motd) = &state.motd {
        println!("  Message: {motd}");
    }
    println!(
        "  Memory: {}",
        s.max_memory_mb
            .map_or_else(|| "Java's default".to_owned(), |m| format!("{m} MiB"))
    );
    println!("  Java: {}", s.java.label());
    println!(
        "  Git history: {}",
        match &s.git {
            Some(g) if g.push =>
                format!("on, pushes to {} (`ferrite server git status`)", g.remote),
            Some(_) => "on (`ferrite server git status`)".to_owned(),
            None => "off (`ferrite server git enable`)".to_owned(),
        }
    );
    if p.loader.is_some() {
        let shared = launcher.server_shared_mods(p)?;
        let on = shared.iter().filter(|m| m.included).count();
        println!("  Profile mods on the server: {on} of {}", shared.len());
        let own = launcher.server_mods(p)?.manifest()?.mods.len();
        println!("  Mods of the server alone: {own}");
    }
    Ok(())
}

fn dry_run_command(launcher: &Launcher, p: &Profile) -> Result<()> {
    let printer = progress::Printer::new();
    let cancel = CancelToken::new();
    let record = flow::ensure_installed(launcher, p, &cancel, &|e| {
        if let ServerRunEvent::Install(e) = e {
            print_install(&printer, &e)
        }
    })?;
    printer.finish();
    if p.loader.is_some() {
        let report = launcher.sync_server_mods(p)?;
        eprintln!(
            "Mods: {} copied from the profile, {} taken out",
            report.copied.len(),
            report.removed.len()
        );
    }
    let java = launcher.server_java(p, &record, &cancel, &|e| printer.launch(&e))?;
    let spec = launcher.server_command(p, &record, &java)?.spec;
    println!("cd {}", spec.working_dir.display());
    println!("{} {}", spec.program.display(), spec.args.join(" "));
    Ok(())
}

fn start(launcher: &Launcher, p: &Profile, force: bool) -> Result<()> {
    let (control, rx) = flow::ServerControl::new();
    // What is typed goes to the server's console.
    let input = control.clone();
    std::thread::spawn(move || {
        for line in std::io::stdin().lock().lines() {
            let Ok(line) = line else { break };
            if !input.send(&line) {
                break;
            }
        }
    });
    let printer = progress::Printer::new();
    let on_line = Arc::new(|stream: Stream, line: &str| output::line(stream, line));
    let mode = if force { ModCheck::Off } else { p.mod_check };
    let result = flow::run(
        launcher,
        p,
        mode,
        Builds::None,
        &control,
        rx,
        on_line,
        &|e| match e {
            ServerRunEvent::Install(e) => print_install(&printer, &e),
            // That was done before, where Ctrl+C reaches it.
            ServerRunEvent::Build(_) => {}
            ServerRunEvent::Ready(r) => {
                printer.finish();
                eprintln!("Server: Minecraft {}", r.label());
            }
            ServerRunEvent::Synced(r) => {
                if r.changed() {
                    eprintln!(
                        "Mods: {} copied from the profile, {} taken out",
                        r.copied.len(),
                        r.removed.len()
                    );
                }
                for f in &r.conflicts {
                    eprintln!(
                        "warning: the server already has another file named {f}; the profile's copy was not put there"
                    );
                }
                for f in &r.missing {
                    eprintln!("warning: {f} is missing from the profile's mods folder");
                }
            }
            ServerRunEvent::LookUpFailed(why) => {
                eprintln!("warning: could not ask Modrinth which mods work on servers: {why}")
            }
            ServerRunEvent::ModCheck(report) => {
                eprintln!("The server's mods check found {}:", report.summary());
                crate::check::print(&report, false);
            }
            ServerRunEvent::Started { pid, label } => {
                output::note!(
                    "Started the server (Minecraft {label}, process {pid}); type `stop` to stop it."
                )
            }
            ServerRunEvent::Command(_) => {}
            ServerRunEvent::Stopping => output::note!("Stopping the server..."),
            ServerRunEvent::Killed => {
                output::note!("The server did not stop in time and was killed.")
            }
            ServerRunEvent::Exited(exit) => match exit.status.code() {
                Some(0) => output::note!("The server stopped."),
                Some(c) => output::note!("The server exited with code {c}."),
                None => output::note!("The server was ended."),
            },
            ServerRunEvent::History(e) => printer.launch(&e),
        },
    );
    printer.finish();
    match result {
        Ok(_) => Ok(()),
        Err(ServerRunError::EulaNotAccepted) => bail!(
            "the server only starts once you agree to the Minecraft EULA; read it at {}, then run `ferrite server eula --agree --profile {}` if you agree",
            flow::EULA_URL,
            p.id
        ),
        Err(ServerRunError::ModCheckFailed(report)) => {
            crate::check::print(&report, false);
            bail!(
                "the server's mods check found {}; fix the mods or pass --force",
                report.summary()
            )
        }
        Err(e) => Err(e.into()),
    }
}

/// The profile mods that `key` names: key, title, file name, project id
/// or slug, ignoring case.
fn find<'a>(shared: &'a [SharedMod], key: &str) -> Result<&'a SharedMod> {
    let k = key.to_lowercase();
    let matches: Vec<&SharedMod> = shared
        .iter()
        .filter(|m| {
            m.key.to_lowercase() == k
                || m.title.to_lowercase() == k
                || m.file_name.to_lowercase() == k
                || m.project_id
                    .as_deref()
                    .is_some_and(|p| p.to_lowercase() == k)
                || m.slug.as_deref().is_some_and(|p| p.to_lowercase() == k)
        })
        .collect();
    match matches.as_slice() {
        [one] => Ok(one),
        [] => bail!("the profile has no mod {key:?}"),
        many => bail!(
            "{key:?} matches several mods: {}; use the key",
            many.iter()
                .map(|m| m.key.as_str())
                .collect::<Vec<_>>()
                .join(", ")
        ),
    }
}

fn mods(action: ServerModAction, with_server: &OpenServer<'_>) -> Result<()> {
    match action {
        ServerModAction::List { profile, json } => {
            let (p, launcher) = with_server(profile.as_deref())?;
            let (shared, failed) = flow::shared_mods(&launcher, &p)?;
            if json {
                println!("{}", serde_json::to_string_pretty(&shared)?);
                return Ok(());
            }
            if let Some(why) = failed {
                eprintln!("warning: could not ask Modrinth which mods work on servers: {why}");
            }
            println!(
                "Profile mods ({} of {} on the server):",
                shared.iter().filter(|m| m.included).count(),
                shared.len()
            );
            for m in &shared {
                let mark = if m.included { "on " } else { "off" };
                println!("  [{mark}] {:<32} {} ({})", m.title, m.key, basis(m));
                if !m.needs_left_out.is_empty() {
                    println!(
                        "        needs {}, which the server leaves out",
                        m.needs_left_out.join(", ")
                    );
                }
            }
            let own = launcher.server_mods(&p)?.manifest()?.mods;
            println!("Mods of the server alone ({}):", own.len());
            for m in &own {
                println!("  {} {} [{}]", m.title, m.version_number, m.file_name);
            }
            Ok(())
        }
        ServerModAction::LeaveOut { mods, profile } => {
            set_shared(with_server, profile, &mods, false)
        }
        ServerModAction::Share { mods, profile } => set_shared(with_server, profile, &mods, true),
        ServerModAction::Add {
            projects,
            profile,
            source,
            channel,
            dry_run,
        } => {
            let (p, launcher) = with_server(profile.as_deref())?;
            let manager = launcher.server_mods(&p)?;
            let (files, projects): (Vec<_>, Vec<_>) =
                projects.into_iter().partition(|p| is_local(p));
            let options = AddFiles {
                dependencies: true,
                incompatible: None,
                dry_run,
            };
            let runs = ferrite_launcher::PackRuns::Server;
            let mut added = add_files(&launcher, runs, &p, &manager, &files, options)?;
            let requests: Vec<InstallRequest> = projects
                .iter()
                .map(|spec| {
                    let (source, project) = split_source(spec, source);
                    InstallRequest {
                        channel,
                        ..InstallRequest::new(source, project)
                    }
                })
                .collect();
            let plan = manager.plan_install_many(&requests)?;
            added += crate::mods::apply(&manager, &plan, dry_run)?;
            if !dry_run {
                println!("{added} mod(s) added to the server of {}.", p.name);
            }
            Ok(())
        }
        ServerModAction::Remove {
            r#mod,
            profile,
            force,
        } => {
            let (p, launcher) = with_server(profile.as_deref())?;
            let manager = launcher.server_mods(&p)?;
            let removed = manager.remove(&r#mod, None, force, false)?;
            for m in &removed.mods {
                println!("Removed {} {} from the server", m.title, m.version_number);
            }
            Ok(())
        }
    }
}

fn set_shared(
    with_server: &OpenServer<'_>,
    profile: Option<String>,
    names: &[String],
    on: bool,
) -> Result<()> {
    let (mut p, launcher) = with_server(profile.as_deref())?;
    let shared = launcher.server_shared_mods(&p)?;
    let s = p.server.as_mut().expect("checked");
    for name in names {
        let m = find(&shared, name)?;
        s.set_included(&m.key, m.runs_on_server, on);
        if on {
            println!("{} goes onto the server.", m.title);
        } else {
            println!("{} stays off the server.", m.title);
        }
    }
    launcher.profiles().save(&p)?;
    if launcher.server_state(&p)?.record.is_some() {
        let report = launcher.sync_server_mods(&p)?;
        if report.changed() {
            println!(
                "Server mods folder: {} copied, {} taken out.",
                report.copied.len(),
                report.removed.len()
            );
        }
    }
    Ok(())
}
