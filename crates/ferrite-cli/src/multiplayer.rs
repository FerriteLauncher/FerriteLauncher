//! `ferrite multiplayer ...`: the servers in the game's Multiplayer list
//! of a profile, and which one `ferrite profile launch --server` means.

use anyhow::{Context, Result, bail};
use clap::Subcommand;
use ferrite_launcher::{
    Launcher, LauncherConfig, LauncherError, ListedServer, Profile, ServerListError,
};
use ferrite_server_address::Address;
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
