//! Keeps the Minecraft access token of an account out of the game.
//!
//! Whoever has the token can use the account for about a day, and every mod
//! can read what the game is given. So the game gets a stand-in that means
//! nothing to Mojang's servers, and is told ([`Addresses`]) to send what it
//! asks them to a [`Relay`] on this computer. The relay puts the token into
//! the requests that the game itself makes ([`rules`]) and sends them on.
//!
//! A mod can still use the relay while the game runs, for example to join a
//! server as the player. It cannot take the token along, change the
//! account's name, skin or cape, or do anything after the game.
//!
//! The Modrinth App does the same; what differs here is that only the
//! requests of the game are let through, and that no Java agent is needed.

mod addresses;
mod http;
mod realms;
mod rules;

use std::collections::{HashMap, HashSet};
use std::io::{self, Read, Write};
use std::sync::atomic::AtomicBool;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use ferrite_net::{Body, Client, Method};

pub use addresses::Addresses;
use http::{Answer, Request, Server};

/// The most that is read of an answer.
const ANSWER_LIMIT: u64 = 32 * 1024 * 1024;

/// The addresses of the servers behind the relay.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Services {
    /// Joining servers.
    pub session: String,
    /// Everything else about an account.
    pub services: String,
    /// The list of addresses that Minecraft reads from 26.3 on.
    pub list: String,
    pub realms: String,
    /// The servers that a part of the players of Realms are sent to.
    pub realms_other: String,
    /// The part of Realms with addresses under `/api/`.
    pub realms_api: String,
    /// Set when one server stands in for all of them (tests, mirrors).
    replaced: Option<String>,
}

impl Default for Services {
    fn default() -> Self {
        Self {
            session: "https://sessionserver.mojang.com".into(),
            services: "https://api.minecraftservices.com".into(),
            list: "https://discovery.minecraftservices.com/minecraft/client".into(),
            realms: "https://pc.realms.minecraft.net".into(),
            realms_other: "https://java.frontendlegacy.realms.minecraft-services.net".into(),
            realms_api: "https://java.frontend.realms.minecraft-services.net".into(),
            replaced: None,
        }
    }
}

impl Services {
    /// Mojang's servers, or the one at `services` for all of them if that
    /// is not the usual address of Minecraft services.
    pub fn at(services: &str) -> Self {
        let usual = Self::default();
        let base = services.trim_end_matches('/');
        if base == usual.services {
            return usual;
        }
        Self {
            session: base.into(),
            services: base.into(),
            list: format!("{base}/minecraft/client"),
            realms: base.into(),
            realms_other: base.into(),
            realms_api: base.into(),
            replaced: Some(base.into()),
        }
    }

    /// Whether the token may be sent to `url`, which the list of addresses
    /// named.
    fn trusts(&self, url: &str) -> bool {
        if let Some(base) = &self.replaced {
            return url.starts_with(&format!("{base}/"));
        }
        let Some(rest) = url.strip_prefix("https://") else {
            return false;
        };
        let host = rest.split(['/', '?', '#']).next().unwrap_or_default();
        host.bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'.' || b == b'-')
            && [
                ".mojang.com",
                ".minecraftservices.com",
                ".minecraft-services.net",
                ".minecraft.net",
            ]
            .iter()
            .any(|domain| host.ends_with(domain))
    }
}

/// What a front end may want to tell.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Event {
    /// The account was used to join a server.
    Joined,
    /// Something in the game asked for what the game itself never does, for
    /// example `PUT /minecraft/profile/name/Other`. Told once for each.
    Refused(String),
}

pub struct Options {
    pub client: Client,
    pub services: Services,
    pub addresses: Addresses,
    /// The account's UUID, without dashes.
    pub player: String,
    /// The account's Minecraft access token.
    pub token: String,
    pub on_event: Arc<dyn Fn(Event) + Send + Sync>,
}

/// One game's account at the relay.
pub(crate) struct Account {
    client: Client,
    services: Services,
    addresses: Addresses,
    player: String,
    token: String,
    stand_in: String,
    on_event: Arc<dyn Fn(Event) + Send + Sync>,
    /// Addresses from the list, by the names that the game gets for them.
    listed: Mutex<HashMap<String, String>>,
    refused: Mutex<HashSet<String>>,
    /// Whether Realms sent this account to its other servers.
    other_realms: AtomicBool,
}

/// Answers the requests of one game until it is dropped.
pub struct Relay {
    addresses: Addresses,
    stand_in: String,
    door: Door,
    realms: Option<realms::Guest>,
}

/// Where the game's requests come in.
enum Door {
    /// A port of this computer's own address.
    Listening(Server),
    /// Someone else listens on `port` for the game and brings what comes
    /// ([`Answerer`]): on Windows, a program in the game's sandbox.
    Given {
        port: u16,
        realms: bool,
        answerer: Answerer,
    },
}

/// Answers what comes to a relay that does not listen itself.
#[derive(Clone)]
pub struct Answerer {
    account: Arc<Account>,
    port: u16,
}

impl Answerer {
    /// Answer the one request that the game sent on `stream`: to the port of
    /// the relay, or with `realms` to that of Realms.
    pub fn serve(&self, mut stream: impl Read + Write, realms: bool) -> io::Result<()> {
        if realms {
            let account = &self.account;
            return http::serve_stream(&mut stream, realms::PORT, &|_, request| match account
                .is_named_by(request)
            {
                true => realms::answer(account, request),
                false => Answer::error(401, "no game of Ferrite asks this"),
            });
        }
        http::serve_stream(&mut stream, self.port, &|port, request| {
            rules::answer(&self.account, port, request)
        })
    }
}

impl Relay {
    pub fn start(options: Options) -> io::Result<Self> {
        let account = Arc::new(Account::new(options)?);
        let answering = account.clone();
        let server = Server::start(0, move |port, request| {
            rules::answer(&answering, port, request)
        })?;
        Ok(Self {
            addresses: account.addresses,
            stand_in: account.stand_in.clone(),
            realms: realms::Guest::arrive(account),
            door: Door::Listening(server),
        })
    }

    /// A relay that does not listen itself: the game is told to ask `port`
    /// of this computer, and with `realms` also the port of Realms, and
    /// whoever listens there brings the requests to the relay's
    /// [`Answerer`]. For Windows, where a sandboxed game cannot reach a port
    /// of other programs.
    pub fn without_listening(options: Options, port: u16, realms: bool) -> io::Result<Self> {
        let account = Arc::new(Account::new(options)?);
        Ok(Self {
            addresses: account.addresses,
            stand_in: account.stand_in.clone(),
            realms: None,
            door: Door::Given {
                port,
                realms,
                answerer: Answerer { account, port },
            },
        })
    }

    /// What answers the requests of a relay that does not listen itself.
    pub fn answerer(&self) -> Option<Answerer> {
        match &self.door {
            Door::Listening(_) => None,
            Door::Given { answerer, .. } => Some(answerer.clone()),
        }
    }

    fn port(&self) -> u16 {
        match &self.door {
            Door::Listening(server) => server.port(),
            Door::Given { port, .. } => *port,
        }
    }

    /// What the game gets in place of the token.
    pub fn stand_in(&self) -> &str {
        &self.stand_in
    }

    /// Whether Realms works in this game. It does not when another program
    /// uses the only port that the game would ask.
    pub fn has_realms(&self) -> bool {
        match &self.door {
            Door::Listening(_) => self.realms.is_some(),
            Door::Given { realms, .. } => *realms,
        }
    }

    /// The ports of `127.0.0.1` that the game has to reach.
    pub fn ports(&self) -> Vec<u16> {
        let realms = self.has_realms().then_some(realms::PORT);
        std::iter::once(self.port()).chain(realms).collect()
    }

    /// The Java arguments that make the game use the relay.
    pub fn jvm_args(&self) -> Vec<String> {
        let mut args = self.addresses.jvm_args(self.port());
        if self.has_realms() {
            args.push("-Drealms.environment=local".into());
        }
        args
    }
}

/// What a game gets in place of a token: a random text. Without a
/// [`Relay`] it is good for nothing, which is enough for a game without a
/// network.
pub fn stand_in() -> io::Result<String> {
    let mut bytes = [0; 24];
    getrandom::fill(&mut bytes).map_err(io::Error::other)?;
    let hex: String = bytes.iter().map(|b| format!("{b:02x}")).collect();
    Ok(format!("ferrite-stand-in-{hex}"))
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Headers of a request that are about this one connection, or that are
/// written anew.
const NOT_SENT_ON: [&str; 9] = [
    "host",
    "connection",
    "keep-alive",
    "te",
    "upgrade",
    "expect",
    "accept-encoding",
    "content-length",
    "content-type",
];

/// Headers of a request in which the game sends the token: that of Minecraft
/// services, and that of Realms. In any other the stand-in stays.
const WITH_TOKEN: [&str; 2] = ["authorization", "cookie"];

/// How many refused requests are told, so that a mod cannot fill the memory.
const TOLD: usize = 100;

/// Headers of an answer that the game reads.
const GIVEN_BACK: [&str; 4] = ["content-type", "etag", "retry-after", "www-authenticate"];

impl Account {
    fn new(options: Options) -> io::Result<Self> {
        Ok(Self {
            client: options.client,
            services: options.services,
            addresses: options.addresses,
            player: options.player,
            token: options.token,
            stand_in: stand_in()?,
            on_event: options.on_event,
            listed: Mutex::default(),
            refused: Mutex::default(),
            other_realms: AtomicBool::new(false),
        })
    }

    /// Whether `request` shows the stand-in in a header for tokens.
    fn is_named_by(&self, request: &Request) -> bool {
        request
            .headers
            .iter()
            .any(|(name, value)| takes_token(name) && value.contains(&self.stand_in))
    }

    /// The body to send for a request to join a server that carries the
    /// stand-in: the only one with a token in its body.
    fn joins(&self, request: &Request) -> Option<Vec<u8>> {
        let mut body: serde_json::Value = serde_json::from_slice(&request.body).ok()?;
        let token = body.get_mut("accessToken")?;
        if token.as_str() != Some(&self.stand_in) {
            return None;
        }
        *token = self.token.clone().into();
        let player = body.get("selectedProfile")?.as_str()?.replace('-', "");
        // The account of the token, and no other.
        (player == self.player).then(|| body.to_string().into_bytes())
    }

    fn refuse(&self, request: &Request, path: &str) -> Answer {
        let what = format!("{} {path}", request.method);
        let mut refused = lock(&self.refused);
        let is_told = refused.len() < TOLD && refused.insert(what.clone());
        drop(refused);
        if is_told {
            (self.on_event)(Event::Refused(what));
        }
        Answer::error(
            403,
            "Ferrite does not let the game do this with the account",
        )
    }

    /// Send `request` on to `url` with the token in place of the stand-in.
    /// Without the stand-in in it, it goes on as it is.
    fn send(&self, request: &Request, url: String) -> Answer {
        self.send_with(request, url, request.body.clone())
    }

    fn send_with(&self, request: &Request, url: String, body: Vec<u8>) -> Answer {
        let method = match request.method.as_str() {
            "GET" => Method::Get,
            "POST" => Method::Post,
            "PUT" => Method::Put,
            "DELETE" => Method::Delete,
            _ => return Answer::error(405, "not a method of these servers"),
        };
        let headers = request
            .headers
            .iter()
            .filter(|(name, _)| !NOT_SENT_ON.iter().any(|n| name.eq_ignore_ascii_case(n)))
            .map(|(name, value)| {
                let value = if takes_token(name) {
                    value.replace(&self.stand_in, &self.token)
                } else {
                    value.clone()
                };
                (name.clone(), value)
            })
            .collect();
        let body = if matches!(method, Method::Post | Method::Put) {
            Body::Raw {
                content_type: request
                    .header("content-type")
                    .unwrap_or("application/json; charset=utf-8")
                    .to_owned(),
                bytes: body,
            }
        } else {
            Body::Empty
        };
        let sent = self.client.send(ferrite_net::Request {
            method,
            url,
            headers,
            body,
            // The token goes to this server and no other.
            follows_redirects: false,
        });
        let Ok(mut response) = sent else {
            return Answer::error(502, "the server cannot be reached");
        };
        let headers = GIVEN_BACK
            .iter()
            .filter_map(|name| Some(((*name).to_owned(), response.header(name)?.to_owned())))
            .filter(|(_, value)| !value.contains(&self.token))
            .collect();
        let mut body = Vec::new();
        let read = (&mut response.body)
            .take(ANSWER_LIMIT + 1)
            .read_to_end(&mut body);
        if read.is_err() || body.len() as u64 > ANSWER_LIMIT {
            return Answer::error(502, "the answer of the server cannot be read");
        }
        if contains(&body, self.token.as_bytes()) {
            // No server repeats it, as far as is known.
            return Answer::error(502, "the answer holds the token");
        }
        Answer {
            status: response.status,
            headers,
            body,
        }
    }
}

fn takes_token(header: &str) -> bool {
    WITH_TOKEN.iter().any(|h| header.eq_ignore_ascii_case(h))
}

fn contains(text: &[u8], part: &[u8]) -> bool {
    !part.is_empty() && text.windows(part.len()).any(|w| w == part)
}

#[cfg(test)]
mod tests;
