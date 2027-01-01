//! What a game gets for the account's Minecraft access token.
//!
//! That is for the player to choose, apart from the rest of the sandbox: the
//! token itself, or a stand-in. Then the token stays with the launcher, which
//! a [`Relay`] puts into the game's requests to Mojang. Where that cannot be
//! done, the game gets the token and a warning says so. When the files are
//! open to the game, a mod can still read the token where the system keeps
//! it.
//!
//! In an AppContainer of Windows the game cannot reach a port of the
//! launcher, so the relay does not listen itself: a doorway of the launcher's
//! in the game's container listens for it and brings the requests through
//! named pipes (`ferrite_confine::doorway`).

use std::path::PathBuf;
use std::sync::Arc;

use ferrite_accounts::auth::{Session, UserType};
use ferrite_process::{LineHandler, Stream};
use ferrite_token_relay::{Addresses, Event, Options, Relay, Services};

use crate::{LaunchEvent, Launcher, LauncherConfig, LauncherError, Prepared};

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
    /// To be kept for as long as the game runs: the relay and what brings
    /// the game to it.
    pub relay: Option<Box<dyn std::any::Any + Send>>,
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
    if config.sandbox.real_token || session.user_type == UserType::Legacy {
        return Plan::HandOver(None);
    }
    if config.sandbox.blocks_network() {
        return Plan::StandIn;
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
        let options = Options {
            client: self.client.clone(),
            services: Services::at(&self.config.services_url),
            addresses,
            player: session.uuid.clone(),
            token: session.access_token.clone(),
            on_event: Arc::new(move |event| on_line(Stream::Stdout, &log_line(&event))),
        };
        #[cfg(windows)]
        let through_doorway = match self.config.sandbox.files {
            true => self.relay_through_doorway(options),
            false => listening_relay(options),
        };
        #[cfg(windows)]
        let started = match through_doorway {
            Ok(started) => started,
            Err(e) => {
                warn(&format!(
                    "the game gets the account's token, because the way from the sandbox to Ferrite could not be opened: {e}"
                ));
                return Ok(GameToken {
                    session: session.clone(),
                    asks: AsksRelay::default(),
                    relay: None,
                });
            }
        };
        #[cfg(not(windows))]
        let started = listening_relay(options)?;
        let (relay, kept) = started;
        if !relay.has_realms() {
            warn("Realms does not work in this game: another program uses port 8080");
        }
        Ok(GameToken {
            session: with(relay.stand_in().to_owned()),
            asks: AsksRelay {
                jvm_args: relay.jvm_args(),
                ports: relay.ports(),
            },
            relay: Some(Box::new((relay, kept))),
        })
    }

    /// A relay that the game reaches through a doorway in its sandbox, and
    /// what has to be kept for that.
    #[cfg(windows)]
    fn relay_through_doorway(
        &self,
        options: Options,
    ) -> Result<(Relay, Box<dyn std::any::Any + Send>), LauncherError> {
        use ferrite_confine::doorway::{self, PipeServer, Route};

        let error = LauncherError::Relay;
        // The same folder that names the game's container (see `sandbox`).
        let game_dir = self.game_dir();
        std::fs::create_dir_all(&game_dir).map_err(error)?;
        // A name nobody can guess, so that no other program takes it first.
        let name = format!(
            "ferrite-relay-{}",
            ferrite_token_relay::stand_in().map_err(error)?
        );
        let routes = [
            Route {
                port: 0,
                pipe: name.clone(),
            },
            Route {
                port: REALMS_PORT,
                pipe: format!("{name}-realms"),
            },
        ];
        let program = std::env::current_exe().map_err(error)?;
        let door = doorway::open(&game_dir, &program, &routes).map_err(error)?;
        let (Some(port), realms) = (door.ports()[0], door.ports()[1]) else {
            return Err(error(std::io::Error::other("the doorway has no port")));
        };
        let relay = Relay::without_listening(options, port, realms.is_some()).map_err(error)?;
        let answerer = relay.answerer().expect("a relay that does not listen");
        let mut pipes = Vec::new();
        for (route, for_realms) in routes.iter().zip([false, true]) {
            let answerer = answerer.clone();
            let server = PipeServer::start(&route.pipe, &game_dir, move |file| {
                let _ = answerer.serve(file, for_realms);
            })
            .map_err(error)?;
            pipes.push(server);
        }
        Ok((relay, Box::new((pipes, door))))
    }
}

/// A relay that the game reaches on a port of this computer, and what has to
/// be kept for that: nothing.
fn listening_relay(
    options: Options,
) -> Result<(Relay, Box<dyn std::any::Any + Send>), LauncherError> {
    let relay = Relay::start(options).map_err(LauncherError::Relay)?;
    Ok((relay, Box::new(())))
}

/// The port that the game asks for Realms with `-Drealms.environment=local`.
#[cfg(windows)]
const REALMS_PORT: u16 = 8080;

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
    use ferrite_sandbox::network::NetworkAccess;
    use ferrite_sandbox::settings::SandboxSettings;

    use super::*;

    fn session() -> Session {
        Session {
            user_type: UserType::Msa,
            ..ferrite_accounts::auth::offline("Alex").unwrap()
        }
    }

    fn config(files: bool, access: NetworkAccess) -> LauncherConfig {
        let mut sandbox = SandboxSettings {
            files,
            real_token: false,
            ..SandboxSettings::default()
        };
        sandbox.network.access = access;
        LauncherConfig {
            sandbox,
            ..LauncherConfig::new("root")
        }
    }

    #[test]
    fn who_gets_the_token() {
        let given = Plan::HandOver(None);
        assert_eq!(plan(&LauncherConfig::new("root"), &session(), &[]), given);
        // The files have no say in it.
        for files in [false, true] {
            let allowed = config(files, NetworkAccess::Allowed);
            // Handed over only for want of a library that takes addresses.
            let kept = plan(&allowed, &session(), &[]);
            assert!(matches!(kept, Plan::HandOver(Some(_))), "{kept:?}");
            let mut asked = allowed.clone();
            asked.sandbox.real_token = true;
            assert_eq!(plan(&asked, &session(), &[]), given);
            // An offline session has none.
            let steve = ferrite_accounts::auth::offline("Steve").unwrap();
            assert_eq!(plan(&allowed, &steve, &[]), given);
            let blocked = config(files, NetworkAccess::Blocked);
            assert_eq!(plan(&blocked, &session(), &[]), Plan::StandIn);
        }
    }

    #[test]
    fn a_game_that_cannot_do_without_it_gets_it_with_a_warning() {
        let files = config(true, NetworkAccess::Allowed);
        let warned = |config: &LauncherConfig| match plan(config, &session(), &[]) {
            Plan::HandOver(Some(reason)) => reason,
            other => panic!("{other:?}"),
        };
        assert!(warned(&files).contains("1.16"));
        let own = LauncherConfig {
            extra_jvm_args: vec!["-Dminecraft.api.session.host=https://a.example".into()],
            ..files
        };
        assert!(warned(&own).contains("Java arguments"));
    }
}
