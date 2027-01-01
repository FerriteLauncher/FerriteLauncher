//! Which addresses a sandboxed game may use: rules that the player writes,
//! such as `mc.example.com`, `https://example.com` or `example.com/api`.
//!
//! What is known about a connection grows while it is made: first the
//! address, then the protocol, then the path. [`NetworkRules::decide`] says
//! at each point whether that is enough ([`Verdict`]).

use std::fmt;
use std::net::{IpAddr, Ipv6Addr};
use std::str::FromStr;

use serde::{Deserialize, Serialize};

/// Names that a game whose other connections are blocked may still use: the
/// services that sign the player in on a server, the player's own profile
/// and the skins. Without them no online server can be joined. A rule of the
/// player's can block them.
pub const GAME_SERVICES: &[&str] = &[
    "sessionserver.mojang.com",
    "api.minecraftservices.com",
    "api.mojang.com",
    "textures.minecraft.net",
];

/// What is spoken over a connection.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Protocol {
    /// Anything encrypted with TLS, which is nearly always a website.
    Https,
    Http,
    /// Anything else over TCP, such as the game's own connection to a server.
    Tcp,
    /// Never allowed or blocked by name; only told in the list of what the
    /// game tried.
    Udp,
}

impl Protocol {
    pub fn key(self) -> &'static str {
        match self {
            Protocol::Https => "https",
            Protocol::Http => "http",
            Protocol::Tcp => "tcp",
            Protocol::Udp => "udp",
        }
    }

    /// The port that an address without one means.
    pub fn usual_port(self) -> Option<u16> {
        match self {
            Protocol::Https => Some(443),
            Protocol::Http => Some(80),
            Protocol::Tcp | Protocol::Udp => None,
        }
    }

    /// What is most likely spoken with `port`.
    pub fn usual_for(port: u16) -> Self {
        match port {
            443 => Protocol::Https,
            80 => Protocol::Http,
            _ => Protocol::Tcp,
        }
    }

    fn has_paths(self) -> bool {
        matches!(self, Protocol::Https | Protocol::Http)
    }
}

impl fmt::Display for Protocol {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.key())
    }
}

/// The part of the network that a rule is about, as the player writes it:
/// `[protocol://]host[:port][/path]`. The host is a name, an IP address, or
/// `*.name` for every name below it. A path covers everything below it.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Site {
    pub protocol: Option<Protocol>,
    /// In lower case, without `*.`.
    pub host: String,
    /// Whether the rule is about the names below `host`, and not itself.
    pub below: bool,
    pub port: Option<u16>,
    /// Starts with `/` and does not end with one.
    pub path: Option<String>,
}

impl Site {
    /// The whole of a host, with every protocol and port.
    pub fn host(host: &str) -> Self {
        Site {
            protocol: None,
            host: host.to_ascii_lowercase(),
            below: false,
            port: None,
            path: None,
        }
    }

    /// The port that the rule is about, if it is about one.
    fn port(&self) -> Option<u16> {
        self.port.or_else(|| self.protocol?.usual_port())
    }

    /// Whether the rule is about the path of an encrypted connection.
    pub fn needs_a_look_inside(&self) -> bool {
        self.path.is_some() && self.protocol != Some(Protocol::Http)
    }

    /// Which of two rules about the same connection counts: the narrower.
    fn narrowness(&self) -> impl Ord + use<> {
        (
            !self.below,
            self.host.len(),
            self.path.as_ref().map_or(0, String::len),
            self.port().is_some(),
            self.protocol.is_some(),
        )
    }

    /// Whether the rule is about something at `host`.
    pub fn is_about_host(&self, host: &str) -> bool {
        match self.below {
            true => host
                .strip_suffix(&self.host)
                .is_some_and(|rest| rest.len() > 1 && rest.ends_with('.')),
            false => host == self.host,
        }
    }

    /// Whether the rule is about a connection; `None` when that depends on
    /// something not known yet.
    fn is_about(&self, c: &Connection<'_>) -> Option<bool> {
        let host = self.is_about_host(c.host);
        let no = |known: Option<bool>| known == Some(false);
        let port = match (self.port(), c.port) {
            (None, _) => Some(true),
            (Some(want), have) => have.map(|have| have == want),
        };
        let protocol = match (self.protocol, c.protocol) {
            (Some(want), Some(have)) => Some(want == have),
            (Some(_), None) => None,
            (None, Some(have)) if self.path.is_some() => Some(have.has_paths()),
            (None, None) if self.path.is_some() => None,
            (None, _) => Some(true),
        };
        let path = match (&self.path, c.path) {
            (None, _) => Some(true),
            (Some(want), Some(have)) => Some(
                have.strip_prefix(want.as_str())
                    .is_some_and(|rest| rest.is_empty() || rest.starts_with('/')),
            ),
            (Some(_), None) => None,
        };
        if !host || no(port) || no(protocol) || no(path) {
            return Some(false);
        }
        (port.is_some() && protocol.is_some() && path.is_some()).then_some(true)
    }
}

impl fmt::Display for Site {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if let Some(p) = self.protocol {
            write!(f, "{p}://")?;
        }
        if self.below {
            f.write_str("*.")?;
        }
        write_host(f, &self.host, self.port)?;
        f.write_str(self.path.as_deref().unwrap_or_default())
    }
}

fn write_host(f: &mut fmt::Formatter<'_>, host: &str, port: Option<u16>) -> fmt::Result {
    match (port, host.contains(':')) {
        (None, true) => write!(f, "[{host}]"),
        (None, false) => f.write_str(host),
        (Some(p), true) => write!(f, "[{host}]:{p}"),
        (Some(p), false) => write!(f, "{host}:{p}"),
    }
}

impl FromStr for Site {
    type Err = String;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        let s = s.trim();
        let bad = || {
            format!(
                "{s:?} is not an address (like mc.example.com, *.example.com, https://example.com or example.com/api)"
            )
        };
        let (protocol, rest) = match s.split_once("://") {
            None => (None, s),
            Some((p, rest)) => {
                let known = [Protocol::Https, Protocol::Http, Protocol::Tcp]
                    .into_iter()
                    .find(|k| k.key().eq_ignore_ascii_case(p))
                    .ok_or_else(|| {
                        format!("{p:?} in {s:?} is not a protocol (expected https, http or tcp)")
                    })?;
                (Some(known), rest)
            }
        };
        let (host, path) = match rest.find('/') {
            Some(at) => (&rest[..at], Some(&rest[at..])),
            None => (rest, None),
        };
        let path = match path.map(|p| p.trim_end_matches('/')) {
            None | Some("") => None,
            Some(p) => Some(
                plain_path(p)
                    .filter(|_| !p.contains(['?', '#', '*']))
                    .ok_or_else(|| {
                        format!("{p:?} in {s:?} is not a plain path (without ?, *, .. or //)")
                    })?,
            ),
        };
        if path.is_some() && protocol == Some(Protocol::Tcp) {
            return Err(format!("{s:?} has a path, which only http and https have"));
        }
        let (host, below) = match host.strip_prefix("*.") {
            Some(h) => (h, true),
            None => (host, false),
        };
        let number = |p: &str| p.parse::<u16>().ok().filter(|p| *p > 0).ok_or_else(bad);
        let (host, port) = if let Ok(ip) = host.parse::<Ipv6Addr>() {
            (ip.to_string(), None)
        } else if let Some(rest) = host.strip_prefix('[') {
            let (ip, after) = rest.split_once(']').ok_or_else(bad)?;
            let ip: Ipv6Addr = ip.parse().map_err(|_| bad())?;
            let port = match after {
                "" => None,
                p => Some(number(p.strip_prefix(':').ok_or_else(bad)?)?),
            };
            (ip.to_string(), port)
        } else {
            match host.rsplit_once(':') {
                Some((host, p)) => (host.to_owned(), Some(number(p)?)),
                None => (host.to_owned(), None),
            }
        };
        let is_ip = host.parse::<IpAddr>().is_ok();
        let label_ok = |l: &str| {
            !l.is_empty()
                && l.len() <= 63
                && l.bytes()
                    .all(|c| c.is_ascii_alphanumeric() || c == b'-' || c == b'_')
        };
        let host = host.trim_end_matches('.').to_ascii_lowercase();
        if (is_ip && below) || (!is_ip && (host.len() > 253 || !host.split('.').all(label_ok))) {
            return Err(bad());
        }
        Ok(Site {
            protocol,
            host,
            below,
            port,
            path,
        })
    }
}

/// `path` in the one form that rules are compared in: without a query, and
/// with letters that need no `%` written plainly. `None` for a path that
/// servers read in different ways, such as one with `..` or `%2f`.
pub fn plain_path(path: &str) -> Option<String> {
    let path = path.split(['?', '#']).next()?;
    if !path.starts_with('/') {
        return None;
    }
    let mut plain = Vec::with_capacity(path.len());
    let mut bytes = path.bytes();
    while let Some(b) = bytes.next() {
        if b != b'%' {
            plain.push(b);
            continue;
        }
        let hex = |b: Option<u8>| (b? as char).to_digit(16);
        let value = u8::try_from(hex(bytes.next())? * 16 + hex(bytes.next())?).ok()?;
        match value {
            b if b.is_ascii_alphanumeric() || b"-_.~".contains(&b) => plain.push(b),
            b'/' | b'\\' | b'%' | 0..=31 | 127 => return None,
            b => plain.extend(format!("%{b:02X}").bytes()),
        }
    }
    let plain = String::from_utf8(plain).ok()?;
    let odd = |part: &str| part == "." || part == ".." || part.contains(['\\', ';']);
    let parts = plain[1..].split('/');
    let last = parts.clone().count() - 1;
    let is_plain = parts
        .enumerate()
        .all(|(i, part)| !odd(part) && (!part.is_empty() || i == last));
    is_plain.then_some(plain)
}

/// One line of the player's list.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct NetworkRule {
    pub allow: bool,
    pub site: Site,
}

/// As it is in a file: `{"allow": "example.com"}` or `{"block": "…"}`.
#[derive(Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
enum WrittenRule {
    Allow(String),
    Block(String),
}

impl Serialize for NetworkRule {
    fn serialize<S: serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        let site = self.site.to_string();
        match self.allow {
            true => WrittenRule::Allow(site),
            false => WrittenRule::Block(site),
        }
        .serialize(s)
    }
}

impl<'de> Deserialize<'de> for NetworkRule {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let (allow, site) = match WrittenRule::deserialize(d)? {
            WrittenRule::Allow(s) => (true, s),
            WrittenRule::Block(s) => (false, s),
        };
        let site = site.parse().map_err(serde::de::Error::custom)?;
        Ok(NetworkRule { allow, site })
    }
}

/// How far a game gets the network.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum NetworkAccess {
    /// Nothing is between the game and the network.
    #[default]
    Allowed,
    /// Every connection is looked at, and goes by the [`NetworkRules`]. That
    /// always takes some time.
    Rules,
    /// The game may not open IP connections at all.
    Blocked,
}

impl NetworkAccess {
    pub const ALL: [NetworkAccess; 3] = [
        NetworkAccess::Allowed,
        NetworkAccess::Rules,
        NetworkAccess::Blocked,
    ];

    /// The lowercase key used in files and on the command line.
    pub fn key(self) -> &'static str {
        match self {
            NetworkAccess::Allowed => "allowed",
            NetworkAccess::Rules => "rules",
            NetworkAccess::Blocked => "blocked",
        }
    }
}

impl fmt::Display for NetworkAccess {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.key())
    }
}

impl FromStr for NetworkAccess {
    type Err = String;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        NetworkAccess::ALL
            .into_iter()
            .find(|a| a.key().eq_ignore_ascii_case(s))
            .ok_or_else(|| {
                format!("unknown network setting {s:?} (expected allowed, rules or blocked)")
            })
    }
}

/// What the network of a game goes by. The rules are kept while they do not
/// count.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct NetworkSettings {
    pub access: NetworkAccess,
    #[serde(default)]
    pub rules: NetworkRules,
}

impl NetworkSettings {
    /// Rules, and that they count.
    pub fn following(rules: NetworkRules) -> Self {
        NetworkSettings {
            access: NetworkAccess::Rules,
            rules,
        }
    }

    pub fn decide(&self, connection: &Connection<'_>) -> Verdict {
        match self.access {
            NetworkAccess::Allowed => Verdict::Allow,
            NetworkAccess::Rules => self.rules.decide(connection),
            NetworkAccess::Blocked => Verdict::Block,
        }
    }

    /// Whether some rule that counts is about a path that only shows when an
    /// encrypted connection is opened.
    pub fn need_a_look_inside(&self) -> bool {
        self.access == NetworkAccess::Rules && self.rules.need_a_look_inside()
    }
}

/// What a game may connect to whose network follows rules.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct NetworkRules {
    /// Whether what no rule is about is blocked, but for the
    /// [`GAME_SERVICES`].
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub block_others: bool,
    /// Whether `https` connections are never opened to see their path. Then
    /// the game gets no certificate to trust, and rules about such paths are
    /// kept but do not count ([`Self::counts`]).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub keep_https_closed: bool,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub rules: Vec<NetworkRule>,
}

/// What a rule about a site is good for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Counts {
    Fully,
    /// It is about a path, and those of `https` are not looked at.
    OnlyForHttp,
    /// It is about a path of `https`, which is not looked at.
    Not,
}

/// What is known of a connection so far.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Connection<'a> {
    /// A name in lower case, or an IP address.
    pub host: &'a str,
    pub port: Option<u16>,
    pub protocol: Option<Protocol>,
    /// As [`plain_path`] gives it.
    pub path: Option<&'a str>,
}

/// What the rules say about a connection.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Verdict {
    Allow,
    Block,
    /// It depends on something that is not known yet.
    Depends,
}

impl NetworkRules {
    /// Whether some rule is about a path that only shows when an encrypted
    /// connection is opened.
    pub fn need_a_look_inside(&self) -> bool {
        !self.keep_https_closed && self.rules.iter().any(|r| r.site.needs_a_look_inside())
    }

    /// What a rule about `site` is good for here.
    pub fn counts(&self, site: &Site) -> Counts {
        match self.keep_https_closed && site.needs_a_look_inside() {
            false => Counts::Fully,
            true if site.protocol.is_none() => Counts::OnlyForHttp,
            true => Counts::Not,
        }
    }

    /// Whether the encrypted connections to the host of `site` are let
    /// through when nobody looks into them.
    pub fn allow_closed_https(&self, site: &Site) -> bool {
        // For a rule about all names below one, what no rule about a single
        // one of them changes.
        let host = match site.below {
            true => format!("*.{}", site.host),
            false => site.host.clone(),
        };
        let connection = Connection {
            host: &host,
            port: site.port.or(Protocol::Https.usual_port()),
            protocol: Some(Protocol::Https),
            path: None,
        };
        self.decide(&connection) == Verdict::Allow
    }

    /// Whether the path of `connection` stays out of sight.
    fn is_closed(&self, connection: &Connection<'_>) -> bool {
        self.keep_https_closed && connection.protocol == Some(Protocol::Https)
    }

    /// Of the rules about a connection the narrowest counts, and of two that
    /// are as narrow the one that blocks.
    ///
    /// Where `https` stays closed, a site of which only some paths are allowed
    /// is blocked as a whole: neither does a rule that allows a path open the
    /// others, nor is one that blocks a path passed over.
    pub fn decide(&self, connection: &Connection<'_>) -> Verdict {
        let is_closed = self.is_closed(connection);
        let connection = &Connection {
            path: connection.path.filter(|_| !is_closed),
            ..*connection
        };
        let mut rules: Vec<_> = self.rules.iter().collect();
        rules.sort_by_key(|r| std::cmp::Reverse((r.site.narrowness(), !r.allow)));
        let (mut may, mut may_not) = (false, false);
        let mut settled = false;
        for rule in rules {
            let about = rule.site.is_about(connection);
            if about != Some(false) {
                may |= rule.allow;
                may_not |= !rule.allow;
            }
            if about == Some(true) {
                settled = true;
                break;
            }
        }
        if !settled {
            let allowed = !self.block_others || GAME_SERVICES.contains(&connection.host);
            may |= allowed;
            may_not |= !allowed;
        }
        match (may, may_not) {
            // Nothing more will be known.
            (true, true) if is_closed && connection.port.is_some() => Verdict::Block,
            (true, true) => Verdict::Depends,
            (true, false) => Verdict::Allow,
            _ => Verdict::Block,
        }
    }

    /// Whether a connection may be let through: with a rule about its path,
    /// that only shows when it is opened.
    pub fn may_allow(&self, connection: &Connection<'_>) -> bool {
        self.decide(connection) != Verdict::Block
    }

    /// Have `rule`, which is about `connection`, count for it: the narrower
    /// ones that say otherwise go.
    pub fn settle(&mut self, connection: &Connection<'_>, rule: NetworkRule) {
        let is_closed = self.is_closed(connection);
        let connection = &Connection {
            path: connection.path.filter(|_| !is_closed),
            ..*connection
        };
        self.rules.retain(|r| {
            let is_in_the_way = match r.site.is_about(connection) {
                Some(about) => about,
                // A blocked path that is out of sight blocks the whole site.
                None => is_closed && rule.allow,
            };
            r.allow == rule.allow || r.site.narrowness() < rule.site.narrowness() || !is_in_the_way
        });
        self.set(rule);
    }

    /// Put `rule` in the list, in the place of one about the same site.
    pub fn set(&mut self, rule: NetworkRule) {
        match self.rules.iter_mut().find(|r| r.site == rule.site) {
            Some(r) => *r = rule,
            None => self.rules.push(rule),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rules(block_others: bool, list: &[&str]) -> NetworkRules {
        let rules = list
            .iter()
            .map(|r| {
                let (allow, site) = (r.starts_with('+'), &r[1..]);
                NetworkRule {
                    allow,
                    site: site.parse().unwrap(),
                }
            })
            .collect();
        NetworkRules {
            block_others,
            rules,
            ..NetworkRules::default()
        }
    }

    /// `host:port`, then what is known of the rest.
    fn ask(r: &NetworkRules, to: &str, protocol: Option<Protocol>, path: Option<&str>) -> Verdict {
        let (host, port) = to.split_once(':').unwrap();
        r.decide(&Connection {
            host,
            port: port.parse().ok(),
            protocol,
            path,
        })
    }

    #[test]
    fn sites_are_read_and_written() {
        for (given, written) in [
            ("mc.example.com", "mc.example.com"),
            (" MC.Example.com:25566 ", "mc.example.com:25566"),
            ("*.example.com", "*.example.com"),
            ("HTTPS://example.com/", "https://example.com"),
            (
                "https://example.com:8443/a/b/",
                "https://example.com:8443/a/b",
            ),
            ("example.com/%7Eme", "example.com/~me"),
            ("tcp://203.0.113.7", "tcp://203.0.113.7"),
            ("2001:DB8::1", "[2001:db8::1]"),
            ("[2001:db8::1]:25565", "[2001:db8::1]:25565"),
            ("http://[2001:db8::1]/x", "http://[2001:db8::1]/x"),
            ("localhost", "localhost"),
        ] {
            let site: Site = given.parse().unwrap();
            assert_eq!(site.to_string(), written, "{given}");
            assert_eq!(written.parse::<Site>().unwrap(), site, "{given}");
        }
        for bad in [
            "",
            "mc.example.com:0",
            "mc.example.com:x",
            "a b",
            "[::1",
            "a..b",
            "*",
            "*.203.0.113.7",
            "a.*.com",
            "ftp://example.com",
            "udp://example.com",
            "tcp://example.com/x",
            "example.com/a/../b",
            "example.com/a?b=c",
            "example.com//a",
            "https://",
            "user@example.com",
        ] {
            assert!(bad.parse::<Site>().is_err(), "{bad}");
        }
    }

    #[test]
    fn paths_have_one_form() {
        for (given, plain) in [
            ("/", Some("/")),
            ("/a/b?c=../d", Some("/a/b")),
            ("/%61/%2D", Some("/a/-")),
            ("/a%20b/", Some("/a%20b/")),
            ("/a/../b", None),
            ("/a/%2e%2E/b", None),
            ("/a%2fb", None),
            ("/a//b", None),
            ("/a\\b", None),
            ("/a/..;/b", None),
            ("/%zz", None),
            ("/%4", None),
            ("a", None),
        ] {
            assert_eq!(plain_path(given).as_deref(), plain, "{given}");
        }
    }

    #[test]
    fn a_name_alone_is_everything_there() {
        let r = rules(true, &["+mc.example.com"]);
        for port in ["25565", "443", "x"] {
            let to = format!("mc.example.com:{port}");
            assert_eq!(ask(&r, &to, None, None), Verdict::Allow);
        }
        assert_eq!(ask(&r, "example.com:443", None, None), Verdict::Block);
        assert_eq!(ask(&r, "amc.example.com:443", None, None), Verdict::Block);
        // The services stay, unless a rule says otherwise.
        let service = "sessionserver.mojang.com:443";
        assert_eq!(ask(&r, service, None, None), Verdict::Allow);
        let r = rules(true, &["-*.mojang.com"]);
        assert_eq!(ask(&r, service, None, None), Verdict::Block);
        assert_eq!(ask(&r, "mojang.com:443", None, None), Verdict::Block);
        let r = rules(false, &["-*.mojang.com"]);
        assert_eq!(ask(&r, "mojang.com:443", None, None), Verdict::Allow);
    }

    #[test]
    fn a_protocol_shows_after_the_address() {
        let r = rules(true, &["+https://example.com"]);
        assert_eq!(ask(&r, "example.com:x", None, None), Verdict::Depends);
        assert_eq!(ask(&r, "example.com:443", None, None), Verdict::Depends);
        assert_eq!(ask(&r, "example.com:25565", None, None), Verdict::Block);
        let https = Some(Protocol::Https);
        assert_eq!(ask(&r, "example.com:443", https, None), Verdict::Allow);
        let tcp = Some(Protocol::Tcp);
        assert_eq!(ask(&r, "example.com:443", tcp, None), Verdict::Block);
    }

    #[test]
    fn a_path_shows_last_and_the_narrower_rule_counts() {
        let r = rules(
            true,
            &["+example.com/api", "-https://example.com/api/private"],
        );
        let https = Some(Protocol::Https);
        let at = |path| ask(&r, "example.com:443", https, path);
        assert_eq!(at(None), Verdict::Depends);
        assert_eq!(at(Some("/api")), Verdict::Allow);
        assert_eq!(at(Some("/api/x")), Verdict::Allow);
        assert_eq!(at(Some("/apix")), Verdict::Block);
        assert_eq!(at(Some("/")), Verdict::Block);
        assert_eq!(at(Some("/api/private/x")), Verdict::Block);
        let http = Some(Protocol::Http);
        let private = Some("/api/private");
        assert_eq!(ask(&r, "example.com:80", http, private), Verdict::Allow);
        let tcp = Some(Protocol::Tcp);
        assert_eq!(ask(&r, "example.com:25565", tcp, None), Verdict::Block);

        let r = rules(false, &["-example.com", "+example.com/ok"]);
        assert_eq!(
            ask(&r, "example.com:443", https, Some("/ok")),
            Verdict::Allow
        );
        assert_eq!(ask(&r, "example.com:443", https, Some("/")), Verdict::Block);
        // As narrow: blocked.
        let r = rules(false, &["+example.com", "-example.com"]);
        assert_eq!(ask(&r, "example.com:1", None, None), Verdict::Block);
    }

    #[test]
    fn rules_are_kept_in_files() {
        let mut r = rules(true, &["+mc.example.com", "-https://example.com/x"]);
        let json = serde_json::to_string(&r).unwrap();
        assert_eq!(
            json,
            r#"{"block_others":true,"rules":[{"allow":"mc.example.com"},{"block":"https://example.com/x"}]}"#
        );
        assert_eq!(serde_json::from_str::<NetworkRules>(&json).unwrap(), r);
        assert!(r.need_a_look_inside());
        r.set(NetworkRule {
            allow: true,
            site: "https://example.com/x".parse().unwrap(),
        });
        assert_eq!(
            r,
            rules(true, &["+mc.example.com", "+https://example.com/x"])
        );
        assert!(serde_json::from_str::<NetworkRule>(r#"{"allow":"a b"}"#).is_err());
    }

    #[test]
    fn a_rule_can_be_made_to_count_for_a_connection() {
        let mut r = rules(
            true,
            &[
                "-https://example.com/api",
                "+example.com/api/v1",
                "-example.com",
                "-*.com",
                "-https://example.com/other",
            ],
        );
        let to = Connection {
            host: "example.com",
            port: Some(443),
            protocol: Some(Protocol::Https),
            path: Some("/api"),
        };
        assert!(!r.may_allow(&to));
        let whole = NetworkRule {
            allow: true,
            site: Site::host("example.com"),
        };
        r.settle(&to, whole);
        assert!(r.may_allow(&to));
        let left: Vec<_> = (r.rules.iter())
            .map(|r| format!("{}{}", if r.allow { '+' } else { '-' }, r.site))
            .collect();
        let expected = [
            "+example.com/api/v1",
            "-*.com",
            "-https://example.com/other",
            "+example.com",
        ];
        assert_eq!(left, expected);
    }

    /// Of `https` nobody sees the path here.
    fn closed(block_others: bool, list: &[&str]) -> NetworkRules {
        NetworkRules {
            keep_https_closed: true,
            ..rules(block_others, list)
        }
    }

    #[test]
    fn closed_https_is_decided_by_the_whole_site() {
        let https = Some(Protocol::Https);
        let http = Some(Protocol::Http);
        for (block_others, list, whole, sites) in [
            // An allowed path does not open the others.
            (
                true,
                &["+https://example.com/api"][..],
                Verdict::Block,
                false,
            ),
            (true, &["+example.com/api"], Verdict::Block, false),
            // A blocked one is not passed over.
            (false, &["-https://example.com/api"], Verdict::Block, false),
            (
                false,
                &["-https://example.com/api", "+https://example.com"],
                Verdict::Block,
                false,
            ),
            // What all rules agree on needs no look.
            (false, &["+https://example.com/api"], Verdict::Allow, true),
            (
                true,
                &["+https://example.com/api", "+example.com"],
                Verdict::Allow,
                true,
            ),
            (false, &["-http://example.com/api"], Verdict::Allow, true),
        ] {
            let r = closed(block_others, list);
            assert!(!r.need_a_look_inside());
            // Also a path that the log has from before is not looked at.
            for path in [None, Some("/api"), Some("/other")] {
                assert_eq!(
                    ask(&r, "example.com:443", https, path),
                    whole,
                    "{list:?} {path:?}"
                );
            }
            let site = "https://example.com/x".parse().unwrap();
            assert_eq!(r.allow_closed_https(&site), sites, "{list:?}");
        }
        // A path of http can be seen as before.
        let r = closed(true, &["+example.com/api"]);
        assert_eq!(ask(&r, "example.com:80", http, None), Verdict::Depends);
        let api = Some("/api/x");
        assert_eq!(ask(&r, "example.com:80", http, api), Verdict::Allow);
        assert_eq!(ask(&r, "example.com:443", None, None), Verdict::Depends);

        let below = closed(false, &["-https://*.example.com/x", "+a.example.com"]);
        assert!(!below.allow_closed_https(&"https://*.example.com/x".parse().unwrap()));
        assert!(below.allow_closed_https(&"https://a.example.com/x".parse().unwrap()));
    }

    #[test]
    fn rules_about_paths_of_closed_https_are_kept() {
        let list = ["+https://example.com/x", "+example.com/x", "+http://a/x"];
        let counts = |r: &NetworkRules| -> Vec<_> {
            r.rules.iter().map(|rule| r.counts(&rule.site)).collect()
        };
        let mut r = closed(true, &list);
        assert_eq!(
            counts(&r),
            [Counts::Not, Counts::OnlyForHttp, Counts::Fully]
        );
        let json = serde_json::to_string(&r).unwrap();
        assert!(json.contains(r#""keep_https_closed":true"#), "{json}");
        assert_eq!(serde_json::from_str::<NetworkRules>(&json).unwrap(), r);
        r.keep_https_closed = false;
        assert_eq!(r, rules(true, &list));
        assert_eq!(counts(&r), [Counts::Fully; 3]);
        assert!(r.need_a_look_inside());
    }

    #[test]
    fn a_closed_site_can_be_allowed_as_a_whole() {
        let list = [
            "-https://example.com/api",
            "+example.com/ok",
            "-http://example.com/x",
        ];
        let mut r = closed(false, &list);
        let to = Connection {
            host: "example.com",
            port: Some(443),
            protocol: Some(Protocol::Https),
            path: Some("/ok"),
        };
        assert!(!r.may_allow(&to));
        let whole = |allow| NetworkRule {
            allow,
            site: Site::host("example.com"),
        };
        r.settle(&to, whole(true));
        assert!(r.may_allow(&to));
        assert_eq!(
            r.rules,
            rules(
                false,
                &["+example.com/ok", "-http://example.com/x", "+example.com"]
            )
            .rules
        );
        r.settle(&to, whole(false));
        assert!(!r.may_allow(&to));
        assert_eq!(r.rules.len(), 3);
    }
}
