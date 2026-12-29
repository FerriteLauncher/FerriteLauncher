//! Looks up names for a watched game, so that its connections can be told
//! and allowed by name.
//!
//! The C library of the game sends its questions over TCP
//! ([`super::connect`] leads them here), and gets the answers that the
//! runner gets from its own C library. A name that the rules block is not
//! looked up at all, as the question alone could carry data to whoever runs
//! that name's servers. The game gets an address for it that leads nowhere,
//! which shows here what it would have connected to.

use std::collections::HashMap;
use std::io::{self, Read, Write};
use std::net::{IpAddr, Ipv4Addr, TcpStream, ToSocketAddrs as _};
use std::sync::{Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

/// How many names are remembered; a game needs a few dozen.
const MAX_NAMES: usize = 4096;
/// The C library asks for each kind of address by itself.
const FRESH: Duration = Duration::from_secs(5);
/// How long the game may keep an answer, in seconds.
const KEEP: u32 = 10;
/// A name in a question that has not come in full by then never does.
const PATIENCE: Duration = Duration::from_secs(60);

const A: u16 = 1;
const AAAA: u16 = 28;
const NO_ERROR: u8 = 0;
const SERVER_FAILURE: u8 = 2;
const NO_SUCH_NAME: u8 = 3;

/// The names that the game asked for, and what they led to.
#[derive(Debug, Default)]
pub struct Names {
    known: Mutex<Known>,
}

#[derive(Debug, Default)]
struct Known {
    /// The names that led to an address, the one asked for last at the end.
    by_address: HashMap<IpAddr, Vec<String>>,
    found: HashMap<String, (Instant, Result<Vec<IpAddr>, NotFound>)>,
    /// Addresses that lead nowhere, by the names they were given for.
    nowhere: HashMap<String, Ipv4Addr>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NotFound {
    NoSuchName,
    /// The network or the servers for names are out of reach.
    NoAnswer,
}

/// `number` as an address in 198.18.0.0/15, which is set aside for tests and
/// used nowhere on the internet.
fn nowhere(number: usize) -> Ipv4Addr {
    let number = u32::try_from(number % (1 << 17)).unwrap_or(0);
    Ipv4Addr::from(u32::from(Ipv4Addr::new(198, 18, 0, 0)) + number)
}

impl Names {
    fn known(&self) -> MutexGuard<'_, Known> {
        self.known.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// The real addresses of `name`.
    pub fn look_up(&self, name: &str) -> Result<Vec<IpAddr>, NotFound> {
        if let Some((when, found)) = self.known().found.get(name) {
            if when.elapsed() < FRESH {
                return found.clone();
            }
        }
        let found = match (name, 0).to_socket_addrs() {
            Ok(found) => {
                let mut addresses = Vec::new();
                for ip in found.map(|a| a.ip().to_canonical()) {
                    if !addresses.contains(&ip) {
                        addresses.push(ip);
                    }
                }
                Ok(addresses)
            }
            Err(e) if e.to_string().contains("Temporary failure") => Err(NotFound::NoAnswer),
            Err(_) => Err(NotFound::NoSuchName),
        };
        self.remember(name, found.clone());
        found
    }

    fn remember(&self, name: &str, found: Result<Vec<IpAddr>, NotFound>) {
        let mut known = self.known();
        if known.found.len() >= MAX_NAMES {
            known.found.clear();
            known.by_address.clear();
        }
        for ip in found.iter().flatten() {
            let names = known.by_address.entry(*ip).or_default();
            names.retain(|n| n != name);
            names.push(name.to_owned());
        }
        known.found.insert(name.to_owned(), (Instant::now(), found));
    }

    /// An address that leads nowhere, for a blocked `name`.
    fn lead_nowhere(&self, name: &str) -> Ipv4Addr {
        let mut known = self.known();
        if known.nowhere.len() >= MAX_NAMES {
            known.nowhere.clear();
        }
        let next = nowhere(known.nowhere.len() + 1);
        *known.nowhere.entry(name.to_owned()).or_insert(next)
    }

    /// The name whose place the address `ip` took, if it leads nowhere.
    pub fn blocked_name(&self, ip: IpAddr) -> Option<String> {
        let known = self.known();
        let (name, _) = known.nowhere.iter().find(|(_, a)| IpAddr::V4(**a) == ip)?;
        Some(name.clone())
    }

    /// The names under which the game may mean `ip`, the likeliest last.
    /// `is_named` tells the names that a rule is about.
    pub fn of(&self, ip: IpAddr, is_named: &dyn Fn(&str) -> bool) -> Vec<String> {
        if let Some(names) = self.known().by_address.get(&ip) {
            return names.clone();
        }
        // The C library reads these from a file and does not ask for them.
        // They are names of one computer, so one without a rule adds nothing.
        let mut names = match std::fs::read_to_string("/etc/hosts") {
            Ok(hosts) => names_in_hosts(&hosts, ip),
            Err(_) => Vec::new(),
        };
        if ip.is_loopback() {
            names.retain(|n| n != "localhost");
            names.push("localhost".to_owned());
        }
        if names.iter().any(|n| is_named(n)) {
            names.retain(|n| is_named(n));
        } else {
            names.drain(..names.len().saturating_sub(1));
        }
        names
    }

    /// Answer the questions that arrive on `stream` until it ends. `blocked`
    /// says which names lead nowhere.
    pub fn serve(&self, mut stream: TcpStream, blocked: &dyn Fn(&str) -> bool) -> io::Result<()> {
        stream.set_read_timeout(Some(PATIENCE))?;
        stream.set_nodelay(true)?;
        loop {
            let mut length = [0; 2];
            stream.read_exact(&mut length)?;
            let mut question = vec![0; usize::from(u16::from_be_bytes(length))];
            stream.read_exact(&mut question)?;
            let answer = self
                .answer(&question, blocked)
                .ok_or(io::ErrorKind::InvalidData)?;
            let length = u16::try_from(answer.len()).map_err(|_| io::ErrorKind::InvalidData)?;
            let mut message = length.to_be_bytes().to_vec();
            message.extend(answer);
            stream.write_all(&message)?;
        }
    }

    fn answer(&self, message: &[u8], blocked: &dyn Fn(&str) -> bool) -> Option<Vec<u8>> {
        let question = Question::read(message)?;
        let (code, addresses) = match (question.kind, &question.name) {
            (A | AAAA, Some(name)) if blocked(name) => {
                let ip = IpAddr::V4(self.lead_nowhere(name));
                (NO_ERROR, vec![ip])
            }
            (A | AAAA, Some(name)) => match self.look_up(name) {
                Ok(addresses) => (NO_ERROR, addresses),
                Err(NotFound::NoSuchName) => (NO_SUCH_NAME, Vec::new()),
                Err(NotFound::NoAnswer) => (SERVER_FAILURE, Vec::new()),
            },
            // The names of addresses, and what else there is: not known here.
            _ => (NO_SUCH_NAME, Vec::new()),
        };
        Some(question.answer(code, &addresses))
    }
}

/// The names of `ip` in the text of a hosts file.
fn names_in_hosts(hosts: &str, ip: IpAddr) -> Vec<String> {
    let mut names = Vec::new();
    for line in hosts.lines() {
        let mut words = line.split('#').next().unwrap_or("").split_whitespace();
        let of_line = words.next().and_then(|w| w.parse::<IpAddr>().ok());
        if of_line.map(|i| i.to_canonical()) == Some(ip) {
            names.extend(words.map(str::to_ascii_lowercase));
        }
    }
    names
}

/// The one question of a message (RFC 1035).
struct Question {
    id: [u8; 2],
    recursion_desired: bool,
    /// The question as it was asked: the name, the kind and the class.
    asked: Vec<u8>,
    /// `None` for one with characters that no host name has.
    name: Option<String>,
    kind: u16,
}

impl Question {
    fn read(message: &[u8]) -> Option<Self> {
        let header = message.first_chunk::<12>()?;
        // A question of the ordinary kind, and one of them.
        if header[2] & 0xf8 != 0 || header[4..6] != [0, 1] {
            return None;
        }
        let mut at = 12;
        let mut labels = Vec::new();
        loop {
            let length = usize::from(*message.get(at)?);
            at += 1;
            if length == 0 {
                break;
            }
            // Longer ones would point to another place in the message.
            if length > 63 {
                return None;
            }
            labels.push(message.get(at..at + length)?);
            at += length;
        }
        let kind = u16::from_be_bytes(*message.get(at..)?.first_chunk::<2>()?);
        let class = message.get(at + 2..at + 4)?;
        let is_plain = |b: &u8| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_');
        let name = (class == [0, 1]
            && !labels.is_empty()
            && labels.iter().all(|l| l.iter().all(is_plain)))
        .then(|| {
            let labels: Vec<_> = labels.iter().map(|l| String::from_utf8_lossy(l)).collect();
            labels.join(".").to_ascii_lowercase()
        });
        Some(Question {
            id: [header[0], header[1]],
            recursion_desired: header[2] & 1 != 0,
            asked: message[12..at + 4].to_vec(),
            name,
            kind,
        })
    }

    fn answer(&self, code: u8, addresses: &[IpAddr]) -> Vec<u8> {
        let wanted: Vec<Vec<u8>> = addresses
            .iter()
            .filter_map(|ip| match ip {
                IpAddr::V4(ip) if self.kind == A => Some(ip.octets().to_vec()),
                IpAddr::V6(ip) if self.kind == AAAA => Some(ip.octets().to_vec()),
                _ => None,
            })
            .take(64)
            .collect();
        let mut out = self.id.to_vec();
        // An answer, and recursion was available.
        out.push(0x80 | u8::from(self.recursion_desired));
        out.push(0x80 | code);
        out.extend([0, 1, 0, wanted.len() as u8, 0, 0, 0, 0]);
        out.extend(&self.asked);
        for address in wanted {
            // The name is the one at offset 12.
            out.extend([0xc0, 12]);
            out.extend(self.kind.to_be_bytes());
            out.extend([0, 1]);
            out.extend(KEEP.to_be_bytes());
            out.extend((address.len() as u16).to_be_bytes());
            out.extend(address);
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn question(name: &str, kind: u16) -> Vec<u8> {
        let mut m = vec![7, 9, 1, 0, 0, 1, 0, 0, 0, 0, 0, 0];
        for label in name.split('.') {
            m.push(label.len() as u8);
            m.extend(label.bytes());
        }
        m.push(0);
        m.extend(kind.to_be_bytes());
        m.extend([0, 1]);
        m
    }

    #[test]
    fn a_blocked_name_leads_nowhere_and_is_known_by_that() {
        let names = Names::default();
        let ask = |name: &str, kind| names.answer(&question(name, kind), &|_| true).unwrap();
        let answer = ask("Mods.Example.com", A);
        assert_eq!(answer[..4], [7, 9, 0x81, 0x80]);
        assert_eq!(answer[6..8], [0, 1]);
        let ip = Ipv4Addr::from(*answer.last_chunk::<4>().unwrap());
        assert_eq!(ip, Ipv4Addr::new(198, 18, 0, 1));
        assert_eq!(
            names.blocked_name(ip.into()).as_deref(),
            Some("mods.example.com")
        );
        assert_eq!(ask("mods.example.com", A), {
            let mut again = answer.clone();
            again[13..17].copy_from_slice(b"mods");
            again[18..25].copy_from_slice(b"example");
            again
        });
        assert_ne!(
            ask("other.example.com", A).last_chunk::<4>(),
            answer.last_chunk()
        );
        // There is one address, and it is no IPv6 one.
        assert_eq!(ask("mods.example.com", AAAA)[6..8], [0, 0]);
        assert_eq!(names.blocked_name("192.0.2.1".parse().unwrap()), None);
    }

    #[test]
    fn an_allowed_name_has_its_addresses() {
        let names = Names::default();
        let ip: IpAddr = "203.0.113.7".parse().unwrap();
        names.remember("a.example.com", Ok(vec![ip]));
        names.remember("b.example.com", Ok(vec![ip]));
        names.remember("a.example.com", Ok(vec![ip]));
        let answer = names
            .answer(&question("a.example.com", A), &|_| false)
            .unwrap();
        assert_eq!(answer.last_chunk(), Some(&[203, 0, 113, 7]));
        assert_eq!(names.of(ip, &|_| false), ["b.example.com", "a.example.com"]);
        assert_eq!(
            names.of("127.0.0.1".parse().unwrap(), &|_| false),
            ["localhost"]
        );
        names.remember("no.example.com", Err(NotFound::NoSuchName));
        let answer = names.answer(&question("no.example.com", A), &|_| false);
        assert_eq!(answer.unwrap()[3], 0x80 | NO_SUCH_NAME);
    }

    #[test]
    fn odd_questions_do_no_harm() {
        let names = Names::default();
        let ask = |m: &[u8]| names.answer(m, &|_| panic!("asked for a name"));
        assert_eq!(ask(&[]), None);
        assert_eq!(ask(&question("a.example.com", A)[..20]), None);
        let mut pointer = question("a.example.com", A);
        pointer[12] = 0xc0;
        assert_eq!(ask(&pointer), None);
        // A mail server, and a name with a space.
        assert_eq!(ask(&question("a.example.com", 15)).unwrap()[3], 0x83);
        assert_eq!(ask(&question("a b.example.com", A)).unwrap()[3], 0x83);
    }

    #[test]
    fn hosts_files_are_read() {
        let hosts = "127.0.0.1 localhost\n# 10.0.0.2 no\n10.0.0.2\tServer.lan server # mine\n";
        assert_eq!(
            names_in_hosts(hosts, "10.0.0.2".parse().unwrap()),
            ["server.lan", "server"]
        );
    }
}
