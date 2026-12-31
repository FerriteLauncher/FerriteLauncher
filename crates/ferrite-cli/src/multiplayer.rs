//! `ferrite multiplayer ...`: the servers in the game's Multiplayer list
//! of a profile, and which one `ferrite profile launch --server` means.

use anyhow::{Context, Result, bail};
use clap::Subcommand;
use ferrite_launcher::{
    Launcher, LauncherConfig, LauncherError, ListedServer, Profile, ServerList, ServerListError,
};
use ferrite_multiplayer::address::Address;
use ferrite_multiplayer::status::Status;
use serde_json::json;

#[derive(Subcommand)]
pub enum MultiplayerAction {
    /// List the servers, in the game's order.
    List {
        /// Profile (name or id); defaults to the selected one.
        #[arg(long)]
        profile: Option<String>,
        /// Print the list as JSON.
        #[arg(long)]
        json: bool,
    },
    /// Ask the servers for their message, players, version and ping.
    Status {
        /// Name, address or number in the list, or an address that is not
        /// in it; all of the list if left out.
        server: Option<String>,
        /// Profile (name or id); defaults to the selected one.
        #[arg(long)]
        profile: Option<String>,
        /// Print the answers as JSON.
        #[arg(long)]
        json: bool,
    },
    /// Add a server at the end of the list.
    Add {
        /// Host name or IP address, with `:port` when it is not 25565.
        address: String,
        /// Name in the list (default: the address).
        #[arg(long)]
        name: Option<String>,
        /// Profile (name or id); defaults to the selected one.
        #[arg(long)]
        profile: Option<String>,
    },
    /// Change a server's name or address.
    #[command(group = clap::ArgGroup::new("change").required(true).multiple(true))]
    Edit {
        /// Name, address or number in the list.
        server: String,
        #[arg(long, group = "change")]
        name: Option<String>,
        #[arg(long, group = "change")]
        address: Option<String>,
        /// Profile (name or id); defaults to the selected one.
        #[arg(long)]
        profile: Option<String>,
    },
    /// Move a server to another place in the list.
    Move {
        /// Name, address or number in the list.
        server: String,
        /// The new place, counted from 1.
        #[arg(value_parser = clap::value_parser!(u32).range(1..))]
        to: u32,
        /// Profile (name or id); defaults to the selected one.
        #[arg(long)]
        profile: Option<String>,
    },
    /// Take a server out of the list.
    Remove {
        /// Name, address or number in the list.
        server: String,
        /// Profile (name or id); defaults to the selected one.
        #[arg(long)]
        profile: Option<String>,
    },
}

pub fn run(cfg: LauncherConfig, action: MultiplayerAction) -> Result<()> {
    let launcher = Launcher::new(cfg);
    let open = |profile: Option<&str>| -> Result<_> {
        let profile = launcher
            .profiles()
            .resolve(profile)
            .context("pass --profile, or see `ferrite profile list`")?;
        let list = launcher.server_list(&profile)?;
        Ok((profile, list))
    };
    match action {
        MultiplayerAction::List { profile, json } => {
            let (profile, list) = open(profile.as_deref())?;
            let servers = list.servers();
            if json {
                let rows: Vec<_> = servers
                    .iter()
                    .map(|s| json!({ "name": s.plain_name(), "address": s.address }))
                    .collect();
                println!("{}", serde_json::to_string_pretty(&rows)?);
                return Ok(());
            }
            if servers.is_empty() {
                println!(
                    "No servers in {}. Add one with `ferrite multiplayer add <address>`.",
                    profile.name
                );
            }
            for (i, s) in servers.iter().enumerate() {
                println!("{:>3}  {:<30} {}", i + 1, s.plain_name(), s.address);
            }
        }
        MultiplayerAction::Status {
            server,
            profile,
            json,
        } => {
            let (profile, list) = open(profile.as_deref())?;
            status(&profile, &list, server.as_deref(), json)?;
        }
        MultiplayerAction::Add {
            address,
            name,
            profile,
        } => {
            let (profile, mut list) = open(profile.as_deref())?;
            let at = list.add(name.as_deref().unwrap_or_default(), &address)?;
            list.save()?;
            let added = &list.servers()[at];
            println!("Added {} to {}.", label(added), profile.name);
        }
        MultiplayerAction::Edit {
            server,
            name,
            address,
            profile,
        } => {
            let (_, mut list) = open(profile.as_deref())?;
            let at = list.find(&server)?;
            let old = &list.servers()[at];
            list.edit(
                at,
                name.as_deref().unwrap_or(&old.name),
                address.as_deref().unwrap_or(&old.address),
            )?;
            list.save()?;
            println!("Changed to {}.", label(&list.servers()[at]));
        }
        MultiplayerAction::Move {
            server,
            to,
            profile,
        } => {
            let (_, mut list) = open(profile.as_deref())?;
            let at = list.find(&server)?;
            let count = list.servers().len();
            let to = to as usize;
            if to > count {
                bail!("the list has {count} server(s), so there is no place {to}");
            }
            list.move_to(at, to - 1)?;
            list.save()?;
            println!("{} is number {to} now.", label(&list.servers()[to - 1]));
        }
        MultiplayerAction::Remove { server, profile } => {
            let (profile, mut list) = open(profile.as_deref())?;
            let at = list.find(&server)?;
            let removed = list.remove(at)?;
            list.save()?;
            println!("Removed {} from {}.", label(&removed), profile.name);
        }
    }
    Ok(())
}

/// How many servers are asked at once.
const ASKED_AT_ONCE: usize = 16;

fn status(profile: &Profile, list: &ServerList, server: Option<&str>, json: bool) -> Result<()> {
    let mut servers = list.servers();
    let mut from_list = true;
    if let Some(text) = server {
        servers = match list.find(text) {
            Ok(at) => vec![servers.swap_remove(at)],
            Err(ServerListError::NotFound(_)) => {
                from_list = false;
                let address = text.trim().parse::<Address>();
                vec![ListedServer {
                    name: String::new(),
                    address: address
                        .with_context(|| {
                            format!("no server {text:?} in the list of {}", profile.name)
                        })?
                        .to_string(),
                    icon: None,
                }]
            }
            Err(e) => return Err(e.into()),
        };
    }
    // The game can write the list. Asking for a name it put there would
    // carry something out of a sandbox that has no network.
    if from_list && profile.sandbox.blocks_network() {
        bail!(
            "the network of {} is blocked in its sandbox settings, so the servers in its list are not asked",
            profile.name
        );
    }
    let mut rows = Vec::new();
    for some in servers.chunks(ASKED_AT_ONCE) {
        let answers: Vec<_> = std::thread::scope(|scope| {
            let asked: Vec<_> = some.iter().map(|s| scope.spawn(|| ask(s))).collect();
            let answers = asked.into_iter().map(|a| a.join());
            answers
                .map(|a| a.unwrap_or_else(|_| bail!("asking the server failed")))
                .collect()
        });
        for (server, answer) in some.iter().zip(answers) {
            if json {
                rows.push(status_json(server, &answer));
            } else {
                print_status(server, &answer);
            }
        }
    }
    if json {
        println!("{}", serde_json::to_string_pretty(&rows)?);
    } else if servers.is_empty() {
        println!("No servers in {}.", profile.name);
    }
    Ok(())
}

fn ask(server: &ListedServer) -> Result<Status> {
    Ok(ferrite_multiplayer::status::query(
        &server.address.parse()?,
    )?)
}

fn print_status(server: &ListedServer, answer: &Result<Status>) {
    println!("{}", label(server));
    let status = match answer {
        Ok(status) => status,
        Err(e) => return println!("    {e:#}"),
    };
    for line in status.motd_text().lines() {
        println!("    {line}");
    }
    let players = match &status.players {
        Some(p) => format!("{}/{} players", p.online, p.max),
        None => "players unknown".to_owned(),
    };
    let version = status.version.as_deref().unwrap_or("version unknown");
    println!("    {players}, {} ms, {version}", status.ping.as_millis());
}

fn status_json(server: &ListedServer, answer: &Result<Status>) -> serde_json::Value {
    let (name, address) = (server.plain_name(), &server.address);
    match answer {
        Ok(status) => json!({
            "name": name,
            "address": address,
            "motd": status.motd_text(),
            "players": status.players.as_ref().map(|p| json!({
                "online": p.online,
                "max": p.max,
                "sample": p.sample,
            })),
            "version": status.version,
            "ping_ms": status.ping.as_millis() as u64,
            "has_icon": status.icon.is_some(),
        }),
        Err(e) => json!({ "name": name, "address": address, "error": format!("{e:#}") }),
    }
}

/// `Name (address)`, or the address alone when it is the name too.
fn label(s: &ListedServer) -> String {
    let name = s.plain_name();
    if name.is_empty() || name == s.address {
        s.address.clone()
    } else {
        format!("{name} ({})", s.address)
    }
}

/// The address `ferrite profile launch --server <text>` joins: that of an
/// entry in the profile's list, or `text` itself.
pub fn to_join(launcher: &Launcher, profile: &Profile, text: &str) -> Result<String> {
    let found = launcher
        .server_list(profile)
        .and_then(|list| Ok(list.servers().swap_remove(list.find(text)?)));
    match found {
        Ok(server) => {
            eprintln!("Joining {}", label(&server));
            return Ok(server.address);
        }
        Err(LauncherError::ServerList(ServerListError::NotFound(_))) => {}
        Err(LauncherError::ServerList(e @ ServerListError::Ambiguous(_))) => return Err(e.into()),
        // A list that cannot be read does not keep anyone from an address.
        Err(e) => eprintln!("warning: {e}"),
    }
    let text = text.trim();
    text.parse::<Address>()
        .with_context(|| format!("no server {text:?} in the list of {}", profile.name))?;
    eprintln!("Joining {text} (not in the list of {})", profile.name);
    Ok(text.to_owned())
}
