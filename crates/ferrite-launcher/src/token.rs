//! What a game gets for the account's Minecraft access token.
//!
//! A game without a sandbox gets the token: its mods could read it from the
//! keychain just as well. A sandboxed one gets a stand-in, and the token
//! stays with the launcher, which a [`Relay`] puts into the game's requests
//! to Mojang. Where that cannot be done, the game gets the token and a
//! warning says so.

use std::path::PathBuf;
use std::sync::Arc;

use ferrite_accounts::auth::{Session, UserType};
use ferrite_process::{LineHandler, Stream};
use ferrite_token_relay::{Addresses, Event, Options, Relay, Services};

use crate::{LaunchEvent, Launcher, LauncherConfig, LauncherError, Prepared};

/// Whether a sandboxed game can reach the launcher on this system. An
/// AppContainer of Windows cannot reach other programs on its computer,
/// unless an administrator allows it.
pub const TOKEN_CAN_STAY_HERE: bool = !cfg!(windows);

/// Java properties that the relay needs, by how they begin.
const PROPERTIES: [&str; 2] = ["-Dminecraft.api.", "-Drealms.environment="];

/// What a game needs to ask a relay; empty without one.
#[derive(Default)]
pub(crate) struct AsksRelay {
    pub jvm_args: Vec<String>,
    /// Ports of `127.0.0.1` that it has to reach.
    pub ports: Vec<u16>,
}

pub(crate) struct GameToken {
    /// The session as the game gets it.
    pub session: Session,
    pub asks: AsksRelay,
    /// To be kept for as long as the game runs.
    pub relay: Option<Relay>,
}

/// What to do about the token of a launch.
#[derive(Debug, PartialEq, Eq)]
enum Plan {
    /// Hand it over; with the reason, if that is not what was asked for.
    HandOver(Option<&'static str>),
    /// Give a stand-in that nobody can use: the game has no network.
    StandIn,
    Relay(Addresses),
}

/// Decide for a launch with `config` of a version with `libraries`.
fn plan(config: &LauncherConfig, session: &Session, libraries: &[PathBuf]) -> Plan {
    let level = config.sandbox;
    if !level.is_enabled() || config.real_token || session.user_type == UserType::Legacy {
        return Plan::HandOver(None);
    }
    if level.blocks_network() {
        return Plan::StandIn;
    }
    if !TOKEN_CAN_STAY_HERE {
        return Plan::HandOver(Some(
            "the game gets the account's token, because Windows does not let it ask Ferrite",
        ));
    }
    let sets_addresses = |a: &String| PROPERTIES.iter().any(|p| a.starts_with(p));
    if config.extra_jvm_args.iter().any(sets_addresses) {
        return Plan::HandOver(Some(
            "the game gets the account's token, because the Java arguments set the addresses of Minecraft's services",
        ));
    }
    let is_authlib = |p: &&PathBuf| {
        let name = p.file_name().and_then(|n| n.to_str());
        name.is_some_and(|n| n.starts_with("authlib-"))
    };
    match libraries
        .iter()
        .find(is_authlib)
        .and_then(|p| Addresses::of(p))
    {
        Some(addresses) => Plan::Relay(addresses),
        None => Plan::HandOver(Some(
            "the game gets the account's token, because only Minecraft 1.16 and newer can do without it",
        )),
    }
}

impl Launcher {
    /// The session to start the game with, and the relay it needs. What
    /// happens to the account while the game runs is written to its log.
    pub(crate) fn token_for_game(
        &self,
        prepared: &Prepared,
        session: &Session,
        on_event: &(dyn Fn(LaunchEvent) + Sync),
        on_line: &Arc<LineHandler>,
    ) -> Result<GameToken, LauncherError> {
        // Before anything is started: may this account play at all?
        self.require_owner(session)?;
        let warn = |text: &str| on_event(LaunchEvent::Warning(format!("sandbox: {text}")));
        let with = |stand_in: String| Session {
            access_token: stand_in,
            ..session.clone()
        };
        let addresses = match plan(
            &self.config,
            session,
            &prepared.installed.libraries.classpath,
        ) {
            Plan::HandOver(reason) => {
                if let Some(reason) = reason {
                    warn(reason);
                }
                return Ok(GameToken {
                    session: session.clone(),
                    asks: AsksRelay::default(),
                    relay: None,
                });
            }
            Plan::StandIn => {
                return Ok(GameToken {
                    session: with(ferrite_token_relay::stand_in().map_err(LauncherError::Relay)?),
                    asks: AsksRelay::default(),
                    relay: None,
                });
            }
            Plan::Relay(addresses) => addresses,
        };
        let on_line = on_line.clone();
        let relay = Relay::start(Options {
            client: self.client.clone(),
            services: Services::at(&self.config.services_url),
            addresses,
            player: session.uuid.clone(),
            token: session.access_token.clone(),
            on_event: Arc::new(move |event| on_line(Stream::Stdout, &log_line(&event))),
        })
        .map_err(LauncherError::Relay)?;
        if !relay.has_realms() {
            warn("Realms does not work in this game: another program uses port 8080");
        }
        Ok(GameToken {
            session: with(relay.stand_in().to_owned()),
            asks: AsksRelay {
                jvm_args: relay.jvm_args(),
                ports: relay.ports(),
            },
            relay: Some(relay),
        })
    }
}

fn log_line(event: &Event) -> String {
    match event {
        Event::Joined => "[Ferrite] The account was used to join a server.".to_owned(),
        Event::Refused(what) => format!(
            "[Ferrite] The game or a mod asked for something with the account that Ferrite does not allow: {what}"
        ),
    }
}

#[cfg(test)]
mod tests {
    use ferrite_sandbox::SandboxLevel;

    use super::*;

    fn session() -> Session {
        Session {
            user_type: UserType::Msa,
            ..ferrite_accounts::auth::offline("Alex").unwrap()
        }
    }

    fn config(sandbox: SandboxLevel) -> LauncherConfig {
        LauncherConfig {
            sandbox,
            ..LauncherConfig::new("root")
        }
    }

    #[test]
    fn who_gets_the_token() {
        let given = Plan::HandOver(None);
        let files = config(SandboxLevel::Filesystem);
        assert_eq!(plan(&config(SandboxLevel::Off), &session(), &[]), given);
        let asked = LauncherConfig {
            real_token: true,
            ..files.clone()
        };
        assert_eq!(plan(&asked, &session(), &[]), given);
        // An offline session has none.
        let steve = ferrite_accounts::auth::offline("Steve").unwrap();
        assert_eq!(plan(&files, &steve, &[]), given);
        let strict = config(SandboxLevel::Strict);
        assert_eq!(plan(&strict, &session(), &[]), Plan::StandIn);
    }

    #[test]
    fn a_game_that_cannot_do_without_it_gets_it_with_a_warning() {
        let files = config(SandboxLevel::Filesystem);
        let warned = |config: &LauncherConfig| match plan(config, &session(), &[]) {
            Plan::HandOver(Some(reason)) => reason,
            other => panic!("{other:?}"),
        };
        if cfg!(windows) {
            assert!(warned(&files).contains("Windows"));
            return;
        }
        assert!(warned(&files).contains("1.16"));
        let own = LauncherConfig {
            extra_jvm_args: vec!["-Dminecraft.api.session.host=https://a.example".into()],
            ..files
        };
        assert!(warned(&own).contains("Java arguments"));
    }
}
