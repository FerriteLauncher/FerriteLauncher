//! Ask a multiplayer server what the game's server list shows about it:
//! its message (MOTD), icon, players, version and how long it takes to
//! answer.
//!
//! A server is asked the way the game does it: the DNS entry (SRV) that
//! may name another host and port, then the status request of 1.7 and
//! later, then, when the server does not know that one, the request of
//! older versions. Nothing about the player is sent, only the address the
//! server is listed under.
//!
//! The answer comes from a stranger's computer. It is limited in size and
//! time, its text is freed from control characters and cut to what a list
//! can show, and a picture is taken only in the size the game accepts.

mod protocol;
mod srv;
mod text;

use std::io;
use std::net::{IpAddr, SocketAddr, TcpStream, ToSocketAddrs as _};
use std::time::{Duration, Instant};

use ferrite_server_address::{Address, DEFAULT_PORT};

pub use text::{Line, Span};

/// How long a server is given by [`query`], from the first connection to
/// the last byte. A server that is there answers within a second.
pub const TIME_LIMIT: Duration = Duration::from_secs(10);
/// How long one of a host's IP addresses is tried before the next one.
const CONNECT_LIMIT: Duration = Duration::from_secs(5);
/// How many of a host's IP addresses are tried.
const MAX_IPS: usize = 4;

/// What a server says about itself.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Status {
    /// The message, at most two lines like in the game.
    pub motd: Vec<Line>,
    /// `None` when the server keeps it to itself.
    pub players: Option<Players>,
    /// The version as the server names it, often with the server software
    /// ("Paper 1.21.1") or a range.
    pub version: Option<String>,
    /// A PNG picture of 64 x 64 pixels.
    pub icon: Option<Vec<u8>>,
    /// How long a small message takes to the server and back.
    pub ping: Duration,
}

impl Status {
    /// The message without its formatting.
    pub fn motd_text(&self) -> String {
        self.motd
            .iter()
            .map(|line| line.iter().map(|s| s.text.as_str()).collect::<String>())
            .collect::<Vec<_>>()
            .join("\n")
    }
}

/// How many players a server says it has. Nothing keeps it to the truth.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Players {
    pub online: i64,
    pub max: i64,
    /// Some of the players' names, or lines of text that the server put in
    /// their place.
    pub sample: Vec<String>,
}

#[derive(Debug, thiserror::Error)]
pub enum StatusError {
    #[error("the host {0} cannot be found")]
    UnknownHost(String),
    #[error("the server cannot be reached")]
    Unreachable(#[source] io::Error),
    #[error("the server did not answer in time")]
    TimedOut,
    #[error("what answers there is not a Minecraft server")]
    NotMinecraft,
}

/// Ask the server at `address`. Blocks for at most [`TIME_LIMIT`] and the
/// time the system takes to look up the host.
pub fn query(address: &Address) -> Result<Status, StatusError> {
    query_within(address, TIME_LIMIT, srv::look_up)
}

fn query_within(
    address: &Address,
    limit: Duration,
    look_up_srv: impl Fn(&str) -> Vec<srv::Record>,
) -> Result<Status, StatusError> {
    let host = ascii_host(&address.host)?;
    let target = target(&host, address.port, look_up_srv);
    let ips = resolve(&target)?;
    let end = Instant::now() + limit;
    // The server is told the address from the list, not the one behind the
    // DNS entry: one computer may answer for several.
    let named = (host.as_str(), address.port_or_default());
    let connect = || connect(&ips, end);
    match protocol::modern(connect()?, named, end) {
        // From before 1.7, or no Minecraft server at all.
        Err(first @ (StatusError::NotMinecraft | StatusError::TimedOut)) => {
            let again = connect().and_then(|stream| protocol::legacy(stream, named, end));
            again.map_err(|_| first)
        }
        answer => answer,
    }
}

/// `host` as the DNS and the server know it.
fn ascii_host(host: &str) -> Result<String, StatusError> {
    if host.is_ascii() {
        return Ok(host.to_owned());
    }
    idna::domain_to_ascii(host).map_err(|_| StatusError::UnknownHost(host.to_owned()))
}

/// The host and port to connect to: those of the DNS entry for Minecraft
/// if the address leaves the port to it and there is one.
fn target(
    host: &str,
    port: Option<u16>,
    look_up_srv: impl Fn(&str) -> Vec<srv::Record>,
) -> (String, u16) {
    let port = port.unwrap_or(DEFAULT_PORT);
    // The game looks for one with the usual port written out, too. Names
    // without a dot are computers in the local network.
    let may_have_entry =
        port == DEFAULT_PORT && host.contains('.') && host.parse::<IpAddr>().is_err();
    may_have_entry
        .then(|| srv::choose(look_up_srv(&format!("_minecraft._tcp.{host}"))))
        .flatten()
        .unwrap_or_else(|| (host.to_owned(), port))
}

fn resolve((host, port): &(String, u16)) -> Result<Vec<SocketAddr>, StatusError> {
    let mut ips: Vec<_> = (host.as_str(), *port)
        .to_socket_addrs()
        .map_err(|_| StatusError::UnknownHost(host.clone()))?
        .collect();
    if ips.is_empty() {
        return Err(StatusError::UnknownHost(host.clone()));
    }
    // Like Java: many home connections have no working IPv6.
    ips.sort_by_key(SocketAddr::is_ipv6);
    ips.dedup();
    ips.truncate(MAX_IPS);
    Ok(ips)
}

fn connect(ips: &[SocketAddr], end: Instant) -> Result<TcpStream, StatusError> {
    let mut failed = StatusError::TimedOut;
    for ip in ips {
        let left = end.saturating_duration_since(Instant::now());
        if left.is_zero() {
            break;
        }
        match TcpStream::connect_timeout(ip, left.min(CONNECT_LIMIT)) {
            Ok(stream) => {
                // Without it the ping could wait for more to send.
                let _ = stream.set_nodelay(true);
                return Ok(stream);
            }
            Err(e) if e.kind() == io::ErrorKind::TimedOut => {}
            Err(e) => failed = StatusError::Unreachable(e),
        }
    }
    Err(failed)
}

#[cfg(test)]
mod tests;
