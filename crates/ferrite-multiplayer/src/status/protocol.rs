//! The two ways to ask: the status request of 1.7 and later, and the one
//! of the versions before.

use std::io::{self, BufReader, Read, Write};
use std::net::TcpStream;
use std::time::{Duration, Instant};

use base64::Engine as _;
use base64::alphabet;
use base64::engine::{DecodePaddingMode, GeneralPurpose, GeneralPurposeConfig};
use serde_json::Value;

use crate::status::text;
use crate::status::{Players, Status, StatusError};

/// Longest packet, as in the game (three bytes of length).
const MAX_PACKET: usize = (1 << 21) - 1;
/// How much of the time left the newer request may take, so that some
/// remains for the older one. Old servers may just stay silent.
const MODERN_SHARE: f64 = 0.7;
/// Longest wait for the answer to the ping. The status is there by then,
/// and the time it took says about the same.
const PING_LIMIT: Duration = Duration::from_secs(3);
/// Edge of a server's icon in pixels; the game takes no other.
const ICON_EDGE: u32 = 64;
/// Longest version name kept.
const MAX_VERSION_CHARS: usize = 64;
/// How many of the players' names are kept, and how much of each.
const MAX_SAMPLE: usize = 12;
const MAX_SAMPLE_CHARS: usize = 64;

/// A connection whose reads and writes end at a fixed time, however slowly
/// the other side sends.
struct Wire {
    stream: TcpStream,
    end: Instant,
}

impl Wire {
    fn left(&self) -> io::Result<Option<Duration>> {
        let left = self.end.saturating_duration_since(Instant::now());
        if left.is_zero() {
            return Err(io::ErrorKind::TimedOut.into());
        }
        Ok(Some(left))
    }
}

impl Read for Wire {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        self.stream.set_read_timeout(self.left()?)?;
        self.stream.read(buf)
    }
}

impl Write for Wire {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        self.stream.set_write_timeout(self.left()?)?;
        self.stream.write(buf)
    }

    fn flush(&mut self) -> io::Result<()> {
        self.stream.flush()
    }
}

/// What a failed exchange means. A connection that is closed or carries
/// something else is one of a server that does not know the request.
fn exchange_error(e: io::Error) -> StatusError {
    match e.kind() {
        // The first is what Unix calls it.
        io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut => StatusError::TimedOut,
        _ => StatusError::NotMinecraft,
    }
}

fn invalid() -> io::Error {
    io::ErrorKind::InvalidData.into()
}

fn put_var_int(out: &mut Vec<u8>, mut value: u32) {
    while value >= 0x80 {
        out.push(value as u8 | 0x80);
        value >>= 7;
    }
    out.push(value as u8);
}

fn put_string(out: &mut Vec<u8>, text: &str) {
    put_var_int(out, text.len() as u32);
    out.extend(text.as_bytes());
}

/// `body` with its length in front.
fn packet(body: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(body.len() + 3);
    put_var_int(&mut out, body.len() as u32);
    out.extend(body);
    out
}

fn read_var_int(from: &mut impl Read) -> io::Result<usize> {
    let mut value = 0u32;
    for shift in (0..35).step_by(7) {
        let mut byte = [0];
        from.read_exact(&mut byte)?;
        value |= u32::from(byte[0] & 0x7f) << shift;
        if byte[0] & 0x80 == 0 {
            return Ok(value as usize);
        }
    }
    Err(invalid())
}

/// The body of the next packet, which has to be of the kind `id`.
fn read_packet(from: &mut impl Read, id: u8) -> io::Result<Vec<u8>> {
    let length = read_var_int(from)?;
    if !(1..=MAX_PACKET).contains(&length) {
        return Err(invalid());
    }
    let mut kind = [0];
    from.read_exact(&mut kind)?;
    if kind[0] != id {
        return Err(invalid());
    }
    // Grows with what arrives, not with what was announced.
    let mut body = Vec::new();
    from.take(length as u64 - 1).read_to_end(&mut body)?;
    if body.len() != length - 1 {
        return Err(io::ErrorKind::UnexpectedEof.into());
    }
    Ok(body)
}

/// The status request of 1.7 and later.
pub(crate) fn modern(
    stream: TcpStream,
    (host, port): (&str, u16),
    end: Instant,
) -> Result<Status, StatusError> {
    let left = end.saturating_duration_since(Instant::now());
    let end = Instant::now() + left.mul_f64(MODERN_SHARE);
    let mut wire = BufReader::new(Wire { stream, end });

    let mut hello = vec![0];
    // No version of the game in particular (-1).
    put_var_int(&mut hello, u32::MAX);
    put_string(&mut hello, host);
    hello.extend(port.to_be_bytes());
    put_var_int(&mut hello, 1);
    let mut request = packet(&hello);
    request.extend(packet(&[0]));

    let asked = Instant::now();
    let answer = wire
        .get_mut()
        .write_all(&request)
        .and_then(|()| read_packet(&mut wire, 0))
        .map_err(exchange_error)?;
    let answered_after = asked.elapsed();
    let mut status = read_status(&answer).ok_or(StatusError::NotMinecraft)?;

    let ping_end = Instant::now() + PING_LIMIT;
    wire.get_mut().end = end.min(ping_end);
    status.ping = ping(&mut wire).unwrap_or(answered_after);
    Ok(status)
}

fn ping(wire: &mut BufReader<Wire>) -> io::Result<Duration> {
    const PAYLOAD: [u8; 8] = *b"\0Ferrite";
    let mut body = vec![1];
    body.extend(PAYLOAD);
    let sent = Instant::now();
    wire.get_mut().write_all(&packet(&body))?;
    if read_packet(wire, 1)? != PAYLOAD {
        return Err(invalid());
    }
    Ok(sent.elapsed())
}

fn read_status(mut body: &[u8]) -> Option<Status> {
    let length = read_var_int(&mut body).ok()?;
    let json: Value = serde_json::from_slice(body.get(..length)?).ok()?;
    // Everything in it may be missing, but it is a group of values.
    let json = json.as_object()?;
    Some(Status {
        motd: json
            .get("description")
            .map(text::from_json)
            .unwrap_or_default(),
        players: json.get("players").and_then(read_players),
        version: json
            .get("version")
            .and_then(|v| v.get("name")?.as_str())
            .and_then(|v| text::label(v, MAX_VERSION_CHARS)),
        icon: json
            .get("favicon")
            .and_then(Value::as_str)
            .and_then(read_icon),
        ping: Duration::ZERO,
    })
}

fn read_players(players: &Value) -> Option<Players> {
    Some(Players {
        online: players.get("online")?.as_i64()?,
        max: players.get("max")?.as_i64()?,
        sample: players
            .get("sample")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .filter_map(|p| text::label(p.get("name")?.as_str()?, MAX_SAMPLE_CHARS))
            .take(MAX_SAMPLE)
            .collect(),
    })
}

fn read_icon(url: &str) -> Option<Vec<u8>> {
    const LENIENT: GeneralPurpose = GeneralPurpose::new(
        &alphabet::STANDARD,
        GeneralPurposeConfig::new().with_decode_padding_mode(DecodePaddingMode::Indifferent),
    );
    let text = url.strip_prefix("data:image/png;base64,")?;
    // Old versions wrapped the text into lines.
    let text: String = text.split_ascii_whitespace().collect();
    let bytes = LENIENT.decode(text).ok()?;
    let (width, height) = png_size(&bytes)?;
    (width == ICON_EDGE && height == ICON_EDGE).then_some(bytes)
}

/// The size in the header of a PNG file.
fn png_size(bytes: &[u8]) -> Option<(u32, u32)> {
    let header = bytes.strip_prefix(b"\x89PNG\r\n\x1a\n\0\0\0\x0dIHDR")?;
    let (width, rest) = header.split_first_chunk::<4>()?;
    let (height, _) = rest.split_first_chunk::<4>()?;
    Some((u32::from_be_bytes(*width), u32::from_be_bytes(*height)))
}

/// The request of the versions before 1.7, as 1.6 sends it. Older servers
/// read only its first byte or two.
pub(crate) fn legacy(
    stream: TcpStream,
    (host, port): (&str, u16),
    end: Instant,
) -> Result<Status, StatusError> {
    let utf16 = |text: &str| -> Vec<u8> {
        let units: Vec<u16> = text.encode_utf16().collect();
        let mut out = (units.len() as u16).to_be_bytes().to_vec();
        out.extend(units.iter().flat_map(|u| u.to_be_bytes()));
        out
    };
    let mut about_us = vec![74]; // 1.6.2
    about_us.extend(utf16(host));
    about_us.extend(u32::from(port).to_be_bytes());
    let mut request = vec![0xfe, 0x01, 0xfa];
    request.extend(utf16("MC|PingHost"));
    request.extend((about_us.len() as u16).to_be_bytes());
    request.extend(about_us);

    let mut wire = Wire { stream, end };
    let asked = Instant::now();
    let mut read = || -> io::Result<Vec<u16>> {
        wire.write_all(&request)?;
        // It answers by turning the player away with a text.
        let mut start = [0; 3];
        wire.read_exact(&mut start)?;
        if start[0] != 0xff {
            return Err(invalid());
        }
        let length = usize::from(u16::from_be_bytes([start[1], start[2]]));
        let mut text = vec![0; length * 2];
        wire.read_exact(&mut text)?;
        Ok(text
            .chunks_exact(2)
            .map(|u| u16::from_be_bytes([u[0], u[1]]))
            .collect())
    };
    let answer = read().map_err(exchange_error)?;
    let ping = asked.elapsed();
    read_legacy(&String::from_utf16_lossy(&answer), ping).ok_or(StatusError::NotMinecraft)
}

fn read_legacy(answer: &str, ping: Duration) -> Option<Status> {
    let (motd, online, max, version) = if let Some(rest) = answer.strip_prefix("§1\0") {
        // From 1.4: protocol, version, message, players, places.
        let mut parts = rest.split('\0').skip(1);
        let (version, motd) = (parts.next()?, parts.next()?);
        (motd, parts.next()?, parts.next()?, Some(version))
    } else {
        // Before: message, players, places.
        let mut parts = answer.rsplitn(3, '§');
        let (max, online) = (parts.next()?, parts.next()?);
        (parts.next()?, online, max, None)
    };
    Some(Status {
        motd: text::from_codes(motd),
        players: Some(Players {
            online: online.parse().ok()?,
            max: max.parse().ok()?,
            sample: Vec::new(),
        }),
        version: version.and_then(|v| text::label(v, MAX_VERSION_CHARS)),
        icon: None,
        ping,
    })
}
