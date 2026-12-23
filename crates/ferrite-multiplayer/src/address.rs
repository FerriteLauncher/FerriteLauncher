//! Addresses of multiplayer servers, read the way the game reads them:
//! `host`, `host:port`, an IPv6 address on its own, or `[IPv6]:port`.
//!
//! An address may come from a file someone else wrote (a modpack's server
//! list) and ends up on the game's command line, so one that could be
//! taken for an option or that no server can have is refused.

use std::fmt;
use std::str::FromStr;

/// The port a server uses when the address names none.
pub const DEFAULT_PORT: u16 = 25565;
/// Longest address accepted, as in the game's own address box.
pub const MAX_LEN: usize = 128;

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum AddressError {
    #[error("the server address is empty")]
    Empty,
    #[error("the server address is longer than {MAX_LEN} characters")]
    TooLong,
    #[error(
        "{0:?} is not a server address (use a host name or an IP address, like play.example.org)"
    )]
    Host(String),
    #[error("{0:?} is not a port (use a number from 1 to 65535)")]
    Port(String),
}

/// A server address.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Address {
    /// Host name or IP address; an IPv6 address without its brackets.
    pub host: String,
    /// `None` when the address names no port. The game then asks DNS for
    /// one and falls back to [`DEFAULT_PORT`].
    pub port: Option<u16>,
}

impl Address {
    pub fn port_or_default(&self) -> u16 {
        self.port.unwrap_or(DEFAULT_PORT)
    }
}

impl FromStr for Address {
    type Err = AddressError;

    /// Exact: spaces around the address are not taken off, because the
    /// game would look for them too.
    fn from_str(s: &str) -> Result<Self, AddressError> {
        if s.is_empty() {
            return Err(AddressError::Empty);
        }
        if s.chars().count() > MAX_LEN {
            return Err(AddressError::TooLong);
        }
        let bad_host = || AddressError::Host(s.to_owned());
        // Looked for in all of it, so a web address is called what it is
        // and not a wrong port.
        let odd = |c: char| {
            c.is_whitespace() || c.is_control() || matches!(c, '/' | '\\' | '@' | '?' | '#' | '"')
        };
        if s.contains(odd) {
            return Err(bad_host());
        }
        let (host, port) = if let Some(rest) = s.strip_prefix('[') {
            let (host, after) = rest.split_once(']').ok_or_else(bad_host)?;
            if host.parse::<std::net::Ipv6Addr>().is_err() {
                return Err(bad_host());
            }
            match after.strip_prefix(':') {
                Some(port) => (host, Some(port)),
                None if after.is_empty() => (host, None),
                None => return Err(bad_host()),
            }
        } else if s.parse::<std::net::Ipv6Addr>().is_ok() {
            (s, None)
        } else {
            match s.split_once(':') {
                Some((host, port)) => (host, Some(port)),
                None => (s, None),
            }
        };
        if host.is_empty() || host.starts_with('-') {
            return Err(bad_host());
        }
        let port = match port {
            None => None,
            Some(p) => Some(
                Some(p)
                    .filter(|p| p.bytes().all(|b| b.is_ascii_digit()))
                    .and_then(|p| p.parse::<u16>().ok())
                    .filter(|p| *p != 0)
                    .ok_or_else(|| AddressError::Port(p.to_owned()))?,
            ),
        };
        Ok(Self {
            host: host.to_owned(),
            port,
        })
    }
}

impl fmt::Display for Address {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self.port {
            Some(port) if self.host.contains(':') => write!(f, "[{}]:{port}", self.host),
            Some(port) => write!(f, "{}:{port}", self.host),
            None => f.write_str(&self.host),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(s: &str) -> Result<(String, Option<u16>), AddressError> {
        s.parse::<Address>().map(|a| (a.host, a.port))
    }

    #[test]
    fn reads_hosts_and_ports() {
        for (text, host, port) in [
            ("play.example.org", "play.example.org", None),
            ("play.example.org:25570", "play.example.org", Some(25570)),
            ("192.168.1.20:1", "192.168.1.20", Some(1)),
            ("localhost", "localhost", None),
            ("my_server.lan", "my_server.lan", None),
            ("サーバー.example", "サーバー.example", None),
            ("::1", "::1", None),
            ("[2001:db8::7]", "2001:db8::7", None),
            ("[2001:db8::7]:25566", "2001:db8::7", Some(25566)),
        ] {
            assert_eq!(parse(text), Ok((host.to_owned(), port)), "{text}");
        }
    }

    #[test]
    fn refuses_what_is_no_address() {
        assert_eq!(parse(""), Err(AddressError::Empty));
        assert_eq!(parse(&"a".repeat(129)), Err(AddressError::TooLong));
        for text in [
            ":25565",
            " play.example.org",
            "play example",
            "https://play.example.org",
            "user@play.example.org",
            "--accessToken",
            "-x:25565",
            "[play.example.org]:1",
            "[::1",
            "[::1]x",
        ] {
            assert!(matches!(parse(text), Err(AddressError::Host(_))), "{text}");
        }
        for text in ["a:", "a:0", "a:65536", "a:+1", "a:b", "a:1:2"] {
            assert!(matches!(parse(text), Err(AddressError::Port(_))), "{text}");
        }
    }

    #[test]
    fn writes_what_it_read() {
        for text in ["a.example", "a.example:2", "::1", "[::1]:2"] {
            assert_eq!(text.parse::<Address>().unwrap().to_string(), text);
        }
        assert_eq!("a".parse::<Address>().unwrap().port_or_default(), 25565);
        assert_eq!("a:7".parse::<Address>().unwrap().port_or_default(), 7);
    }
}
