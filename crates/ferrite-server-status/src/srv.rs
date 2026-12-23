//! The DNS entry (SRV) with which a domain names the host and port of its
//! Minecraft server. The system is asked for it where it can be; Unix has
//! no such call that every libc offers, so there a DNS server of the
//! system's is asked directly.

#[cfg(target_os = "macos")]
#[path = "srv/macos.rs"]
mod system;
#[cfg(all(unix, not(target_os = "macos")))]
#[path = "srv/unix.rs"]
mod system;
#[cfg(windows)]
#[path = "srv/windows.rs"]
mod system;

/// The number of this kind of entry.
const TYPE_SRV: u16 = 33;

/// One entry.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Record {
    pub priority: u16,
    pub weight: u16,
    pub port: u16,
    pub host: String,
}

/// The entries of `name`; none when there are none, or when nobody can be
/// asked.
pub(crate) fn look_up(name: &str) -> Vec<Record> {
    system::look_up(name)
}

/// The host and port to use: the lowest priority, then the most weight.
pub(crate) fn choose(records: Vec<Record>) -> Option<(String, u16)> {
    records
        .into_iter()
        .map(|mut r| {
            let end = r.host.trim_end_matches('.').len();
            r.host.truncate(end);
            r
        })
        // "." says that there is no such server.
        .filter(|r| !r.host.is_empty() && r.port != 0)
        .min_by_key(|r| (r.priority, std::cmp::Reverse(r.weight)))
        .map(|r| (r.host, r.port))
}

/// The value of an entry, `data` starting at `at` in `message`, where the
/// names it shortens are.
#[cfg(unix)]
fn read_value(message: &[u8], at: usize) -> Option<Record> {
    let number = |i: usize| {
        let bytes = message.get(at + i * 2..)?.first_chunk::<2>()?;
        Some(u16::from_be_bytes(*bytes))
    };
    Some(Record {
        priority: number(0)?,
        weight: number(1)?,
        port: number(2)?,
        host: read_name(message, at + 6)?.0,
    })
}

/// The name at `at` in `message`, and where what follows it starts.
#[cfg(unix)]
fn read_name(message: &[u8], mut at: usize) -> Option<(String, usize)> {
    let mut name = String::new();
    let mut after = None;
    // Each part has two bytes or more, and a name at most 255; a name that
    // points in circles ends here.
    for _ in 0..128 {
        let length = usize::from(*message.get(at)?);
        match length {
            0 => return Some((name, after.unwrap_or(at + 1))),
            // The rest of the name is elsewhere in the message.
            0xc0..=0xff => {
                let low = usize::from(*message.get(at + 1)?);
                after = after.or(Some(at + 2));
                at = (length & 0x3f) << 8 | low;
            }
            1..=63 => {
                let part = message.get(at + 1..at + 1 + length)?;
                // Only what a host name can have: it goes on to the
                // system's resolver.
                let is_host = |b: &u8| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_');
                if !part.iter().all(is_host) || name.len() + length > 253 {
                    return None;
                }
                name.push_str(std::str::from_utf8(part).ok()?);
                name.push('.');
                at += 1 + length;
            }
            _ => return None,
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    fn record(priority: u16, weight: u16, host: &str) -> Record {
        Record {
            priority,
            weight,
            port: 25570,
            host: host.into(),
        }
    }

    #[test]
    fn chooses_by_priority_then_weight() {
        let choice = choose(vec![
            record(5, 9, "c."),
            record(1, 1, "b.example."),
            record(1, 7, "a.example."),
        ]);
        assert_eq!(choice, Some(("a.example".into(), 25570)));
        assert_eq!(choose(vec![record(0, 0, ".")]), None);
        assert_eq!(choose(vec![]), None);
    }

    /// Asks the system for real, which has no such entry or no network.
    #[test]
    fn a_name_without_entry_has_none() {
        assert_eq!(look_up("_minecraft._tcp.no-such-server.invalid"), []);
        assert_eq!(look_up("a..b"), []);
    }

    #[cfg(unix)]
    #[test]
    fn reads_names_and_never_runs_in_circles() {
        let m = b"\x01a\x07example\x00\x04play\xc0\x02rest\xc0\x18";
        assert_eq!(read_name(m, 0), Some(("a.example.".into(), 11)));
        assert_eq!(read_name(m, 11), Some(("play.example.".into(), 18)));
        assert_eq!(read_name(b"\xc0\x00", 0), None);
        assert_eq!(read_name(b"\x05ab", 0), None);
        assert_eq!(read_name(b"\x03a b\x00", 0), None);
        assert_eq!(read_name(b"\x80\x00", 0), None);
        assert_eq!(read_name(b"", 0), None);
    }
}
