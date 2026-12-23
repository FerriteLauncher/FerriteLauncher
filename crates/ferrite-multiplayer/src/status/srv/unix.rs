//! Asks the DNS servers in `/etc/resolv.conf`.

use std::hash::{BuildHasher as _, RandomState};
use std::io;
use std::net::{IpAddr, Ipv4Addr, SocketAddr, UdpSocket};
use std::time::{Duration, Instant};

use super::{Record, TYPE_SRV, read_name, read_value};

const RESOLV_CONF: &str = "/etc/resolv.conf";
/// How long one DNS server is waited for, and how many are asked.
const WAIT: Duration = Duration::from_millis(1500);
const MAX_SERVERS: usize = 2;
const CLASS_INTERNET: u16 = 1;

pub(super) fn look_up(name: &str) -> Vec<Record> {
    let conf = std::fs::read_to_string(RESOLV_CONF).unwrap_or_default();
    servers(&conf)
        .into_iter()
        .take(MAX_SERVERS)
        .find_map(|ip| ask(SocketAddr::new(ip, 53), name).ok())
        .unwrap_or_default()
}

fn servers(conf: &str) -> Vec<IpAddr> {
    let named: Vec<IpAddr> = conf
        .lines()
        .filter_map(|l| {
            let mut words = l.split_whitespace();
            (words.next()? == "nameserver").then(|| words.next()?.parse().ok())?
        })
        .collect();
    if named.is_empty() {
        // What the libc does.
        return vec![Ipv4Addr::LOCALHOST.into()];
    }
    named
}

/// The entries of `name` as `server` knows them; an error when it gives no
/// answer that can be read.
fn ask(server: SocketAddr, name: &str) -> io::Result<Vec<Record>> {
    let any: SocketAddr = match server {
        SocketAddr::V4(_) => (Ipv4Addr::UNSPECIFIED, 0).into(),
        SocketAddr::V6(_) => (std::net::Ipv6Addr::UNSPECIFIED, 0).into(),
    };
    // Connected: only what this server sends arrives.
    let socket = UdpSocket::bind(any)?;
    socket.connect(server)?;
    // Hard to guess, for others who would like to answer.
    let id = RandomState::new().hash_one(name) as u16;
    let question = question(id, name).ok_or(io::ErrorKind::InvalidInput)?;
    socket.send(&question)?;
    let end = Instant::now() + WAIT;
    let mut buffer = [0; 4096];
    loop {
        let left = end.saturating_duration_since(Instant::now());
        if left.is_zero() {
            return Err(io::ErrorKind::TimedOut.into());
        }
        socket.set_read_timeout(Some(left))?;
        let n = socket.recv(&mut buffer)?;
        // Anything else may be a late or forged answer; the right one can
        // still come.
        if let Some(records) = answers(&buffer[..n], &question) {
            return Ok(records);
        }
    }
}

fn question(id: u16, name: &str) -> Option<Vec<u8>> {
    let mut out = id.to_be_bytes().to_vec();
    // One question, and please ask others for the answer.
    out.extend([1, 0, 0, 1, 0, 0, 0, 0, 0, 0]);
    let name = name.trim_end_matches('.');
    if name.len() > 253 {
        return None;
    }
    for part in name.split('.') {
        if !(1..=63).contains(&part.len()) {
            return None;
        }
        out.push(part.len() as u8);
        out.extend(part.as_bytes());
    }
    out.push(0);
    out.extend(TYPE_SRV.to_be_bytes());
    out.extend(CLASS_INTERNET.to_be_bytes());
    Some(out)
}

/// The entries in `message` if it answers `question`. One that was cut
/// short has those that fit.
fn answers(message: &[u8], question: &[u8]) -> Option<Vec<Record>> {
    let is_answer = message.get(2)? & 0x80 != 0;
    let same_question = message
        .get(12..question.len())?
        .eq_ignore_ascii_case(&question[12..]);
    if message[..2] != question[..2] || !is_answer || !same_question {
        return None;
    }
    let count = u16::from_be_bytes([message[6], message[7]]);
    let mut records = Vec::new();
    let mut at = question.len();
    for _ in 0..count {
        let Some((kind, value, next)) = entry(message, at) else {
            break;
        };
        if kind == TYPE_SRV {
            records.extend(read_value(message, value));
        }
        at = next;
    }
    Some(records)
}

/// The kind of the entry at `at`, where its value starts and where the
/// next entry does.
fn entry(message: &[u8], at: usize) -> Option<(u16, usize, usize)> {
    let (_, at) = read_name(message, at)?;
    // Kind, class, how long it holds (4 bytes), length of the value.
    let head = message.get(at..)?.first_chunk::<10>()?;
    let kind = u16::from_be_bytes([head[0], head[1]]);
    let length = usize::from(u16::from_be_bytes([head[8], head[9]]));
    let value = at + 10;
    message.get(value..value + length)?;
    Some((kind, value, value + length))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_the_dns_servers() {
        let conf = "# nameserver 9.9.9.9\nsearch lan\nnameserver 192.168.1.1\n nameserver\tfe80::1\nnameserver fe80::1%eth0\nnameservers 1.1.1.1\n";
        let ips: [IpAddr; 2] = ["192.168.1.1".parse().unwrap(), "fe80::1".parse().unwrap()];
        assert_eq!(servers(conf), ips);
        assert_eq!(servers(""), [IpAddr::from([127, 0, 0, 1])]);
    }

    #[test]
    fn asks_a_dns_server() {
        let name = "_minecraft._tcp.example.org";
        let server = UdpSocket::bind("127.0.0.1:0").unwrap();
        let address = server.local_addr().unwrap();
        let thread = std::thread::spawn(move || {
            let mut buffer = [0; 512];
            let (n, from) = server.recv_from(&mut buffer).unwrap();
            let question = buffer[..n].to_vec();
            let mut answer = question.clone();
            answer[2] = 0x81;
            answer[7] = 2;
            // An alias first: its value is not looked at.
            answer.extend(b"\xc0\x0c\0\x05\0\x01\0\0\0\x3c\0\x02\xc0\x0c");
            // 5 0 25570 mc.example.org, the domain shortened.
            answer.extend(b"\xc0\x0c\0\x21\0\x01\0\0\0\x3c\0\x0b\0\x05\0\0\x63\xe2\x02mc\xc0\x1c");
            // Forged: another number, then no answer at all.
            let mut forged = answer.clone();
            forged[0] ^= 1;
            server.send_to(&forged, from).unwrap();
            server.send_to(b"x", from).unwrap();
            server.send_to(&answer, from).unwrap();
            question
        });
        let records = ask(address, name).unwrap();
        let question = thread.join().unwrap();
        assert_eq!(
            question[12..],
            *b"\x0a_minecraft\x04_tcp\x07example\x03org\0\0\x21\0\x01"
        );
        assert_eq!(
            records,
            [Record {
                priority: 5,
                weight: 0,
                port: 25570,
                host: "mc.example.org.".into()
            }]
        );
    }

    #[test]
    fn a_broken_answer_gives_nothing() {
        let question = question(7, "a.b").unwrap();
        let mut answer = question.clone();
        assert_eq!(answers(&answer, &question), None, "still a question");
        answer[2] = 0x81;
        answer[7] = 200;
        assert_eq!(answers(&answer, &question), Some(vec![]));
        // Every way to cut an answer short.
        answer.extend(b"\xc0\x0c\0\x21\0\x01\0\0\0\x3c\0\x09\0\x05\0\0\x63\xe2\x01m\0");
        assert_eq!(answers(&answer, &question).unwrap().len(), 1);
        for n in 0..answer.len() {
            assert!(answers(&answer[..n], &question).is_none_or(|r| r.is_empty()));
        }
        assert_eq!(super::question(7, "a..b"), None);
        assert_eq!(super::question(7, &"a".repeat(64)), None);
    }
}
