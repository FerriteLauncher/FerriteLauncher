//! What a sandboxed game tried to reach outside its own files, as the
//! sandbox tells the launcher and as the launcher keeps it for the player.

use std::fmt;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::network::{Connection, Protocol, Site};

/// How many different things are kept for a profile.
const MAX_KEPT: usize = 300;

/// Something that the game tried to reach.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Target {
    /// A file or folder outside what every game may use.
    File {
        path: PathBuf,
        /// Whether the game wanted to write to it, and not only read it.
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        write: bool,
    },
    Network {
        protocol: Protocol,
        /// A name, or an IP address when the game used no name.
        host: String,
        port: u16,
        /// Known for `http`, and for `https` where a rule is about a path.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        path: Option<String>,
    },
}

impl fmt::Display for Target {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Target::File { path, write: true } => write!(f, "writing {}", path.display()),
            Target::File { path, write: false } => write!(f, "reading {}", path.display()),
            Target::Network { .. } => f.write_str(
                &self
                    .sites()
                    .first()
                    .map(Site::to_string)
                    .unwrap_or_default(),
            ),
        }
    }
}

impl Target {
    /// What rules for the network see of it; `None` for a file.
    pub fn connection(&self) -> Option<Connection<'_>> {
        match self {
            Target::File { .. } => None,
            Target::Network {
                protocol,
                host,
                port,
                path,
            } => Some(Connection {
                host,
                port: Some(*port),
                protocol: Some(*protocol),
                path: path.as_deref(),
            }),
        }
    }

    /// The rules that could be made about it, the narrowest first; none for a
    /// file. The last one is about the whole host.
    pub fn sites(&self) -> Vec<Site> {
        let Target::Network {
            protocol,
            host,
            port,
            path,
        } = self
        else {
            return Vec::new();
        };
        let whole = Site::host(host);
        let web = matches!(protocol, Protocol::Https | Protocol::Http);
        let origin = Site {
            protocol: (*protocol != Protocol::Udp).then_some(*protocol),
            port: Some(*port).filter(|p| protocol.usual_port() != Some(*p)),
            ..whole.clone()
        };
        let mut sites = Vec::new();
        if let Some(path) = path.as_deref().filter(|p| web && *p != "/") {
            let path = Some(path.trim_end_matches('/').to_owned());
            sites.push(Site {
                path: path.clone(),
                ..origin.clone()
            });
            sites.push(Site {
                path,
                ..whole.clone()
            });
        }
        sites.push(origin);
        sites.push(whole);
        sites
    }
}

/// A thing the game tried, as the sandbox tells it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Attempt {
    pub target: Target,
    pub allowed: bool,
    /// How many times since the game started.
    pub times: u64,
}

/// A line that carries an [`Attempt`] begins with this.
const LINE: &str = "tried ";

impl Attempt {
    pub fn to_line(&self) -> String {
        let json = serde_json::to_string(self).unwrap_or_default();
        format!("{LINE}{json}")
    }

    /// The attempt in a line of the sandbox, if it carries one.
    pub fn in_line(line: &str) -> Option<Self> {
        serde_json::from_str(line.strip_prefix(LINE)?).ok()
    }
}

/// An [`Attempt`] in a [`Log`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Entry {
    pub target: Target,
    /// Whether the last try was let through.
    pub allowed: bool,
    pub times: u64,
    /// When the last try was, in seconds since 1970.
    pub last: u64,
}

/// What the games of a profile tried to reach, the latest first.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Log {
    pub entries: Vec<Entry>,
}

impl Log {
    /// Take up what a game tried at `now`. `before` is how often it had tried
    /// the same when that was last told.
    pub fn add(&mut self, attempt: Attempt, before: u64, now: u64) {
        let more = attempt.times.saturating_sub(before);
        let known = self.entries.iter().position(|e| e.target == attempt.target);
        let times = known.map_or(0, |i| self.entries.remove(i).times);
        self.entries.insert(
            0,
            Entry {
                target: attempt.target,
                allowed: attempt.allowed,
                times: times.saturating_add(more),
                last: now,
            },
        );
        self.entries.truncate(MAX_KEPT);
    }

    pub fn files(&self) -> impl Iterator<Item = &Entry> {
        self.entries
            .iter()
            .filter(|e| matches!(e.target, Target::File { .. }))
    }

    pub fn network(&self) -> impl Iterator<Item = &Entry> {
        self.entries
            .iter()
            .filter(|e| matches!(e.target, Target::Network { .. }))
    }
}

/// The folder to give a game that tried `path`: the path itself if it is a
/// folder, otherwise the one it is in.
pub fn folder_of(path: &Path) -> &Path {
    match path.is_dir() {
        true => path,
        false => path.parent().unwrap_or(path),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn network(protocol: Protocol, port: u16, path: Option<&str>) -> Target {
        Target::Network {
            protocol,
            host: "example.com".into(),
            port,
            path: path.map(str::to_owned),
        }
    }

    #[test]
    fn rules_are_offered_from_narrow_to_wide() {
        let offered =
            |t: Target| -> Vec<String> { t.sites().iter().map(Site::to_string).collect() };
        assert_eq!(
            offered(network(Protocol::Https, 443, Some("/a/b"))),
            [
                "https://example.com/a/b",
                "example.com/a/b",
                "https://example.com",
                "example.com"
            ]
        );
        assert_eq!(
            offered(network(Protocol::Http, 8080, Some("/"))),
            ["http://example.com:8080", "example.com"]
        );
        assert_eq!(
            offered(network(Protocol::Tcp, 25565, None)),
            ["tcp://example.com:25565", "example.com"]
        );
        for site in network(Protocol::Https, 443, Some("/a/b/")).sites() {
            assert_eq!(site.to_string().parse::<Site>().unwrap(), site);
        }
    }

    #[test]
    fn attempts_go_through_lines() {
        let attempt = Attempt {
            target: network(Protocol::Http, 80, Some("/a\nb")),
            allowed: false,
            times: 3,
        };
        let line = attempt.to_line();
        assert!(!line.contains('\n'));
        assert_eq!(Attempt::in_line(&line), Some(attempt));
        assert_eq!(Attempt::in_line("refused x"), None);
        assert_eq!(Attempt::in_line("tried x"), None);
    }

    #[test]
    fn the_log_counts_and_keeps_the_latest() {
        let mut log = Log::default();
        let file = |n: usize| Target::File {
            path: format!("/home/u/{n}").into(),
            write: false,
        };
        let tried = |n, times, allowed| Attempt {
            target: file(n),
            allowed,
            times,
        };
        log.add(tried(1, 1, false), 0, 10);
        log.add(tried(2, 1, false), 0, 11);
        log.add(tried(1, 4, false), 1, 12);
        // The next game counts anew.
        log.add(tried(1, 2, true), 0, 20);
        assert_eq!(log.entries.len(), 2);
        let first = &log.entries[0];
        assert_eq!((first.times, first.last, first.allowed), (6, 20, true));
        for n in 0..2 * MAX_KEPT {
            log.add(tried(n, 1, false), 0, 30);
        }
        assert_eq!(log.entries.len(), MAX_KEPT);
        assert_eq!((log.files().count(), log.network().count()), (MAX_KEPT, 0));
    }
}
