//! The local connection of the Discord app ("RPC over IPC").
//!
//! Discord listens on `discord-ipc-0` to `discord-ipc-9`: named pipes on
//! Windows, UNIX sockets in the runtime or temporary folder elsewhere
//! (inside the folder of a Flatpak or Snap Discord too). Each message is a
//! frame: an opcode and a length, both 32-bit little-endian, and as many
//! bytes of JSON. A program says who it is with a handshake, Discord
//! answers `READY`, and from then on each command gets an answer.

use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use crate::Activity;

const OP_HANDSHAKE: u32 = 0;
const OP_FRAME: u32 = 1;
const OP_CLOSE: u32 = 2;

/// Larger answers are not Discord's.
const MAX_FRAME: u32 = 1 << 20;
/// How long Discord has to answer (where a timeout can be set).
const TIMEOUT: Duration = Duration::from_secs(5);

#[cfg(unix)]
type Stream = std::os::unix::net::UnixStream;
#[cfg(windows)]
type Stream = std::fs::File;

/// A connection to the Discord app, after the handshake.
pub struct Connection {
    stream: Stream,
}

impl Connection {
    /// Connect to the Discord app that runs for this user, as
    /// `application_id`. Fails when none runs.
    pub fn open(application_id: &str) -> io::Result<Connection> {
        let mut last = io::Error::from(io::ErrorKind::NotFound);
        for path in candidates() {
            match connect(&path) {
                Ok(stream) => match Connection::handshake(stream, application_id) {
                    Ok(c) => return Ok(c),
                    Err(e) => last = e,
                },
                Err(e) => last = e,
            }
        }
        Err(last)
    }

    fn handshake(stream: Stream, application_id: &str) -> io::Result<Connection> {
        let mut c = Connection { stream };
        let hello = serde_json::json!({ "v": 1, "client_id": application_id });
        c.send(OP_HANDSHAKE, &hello)?;
        let ready = c.receive()?;
        if ready.get("evt").and_then(|e| e.as_str()) != Some("READY") {
            return Err(refused(&ready));
        }
        Ok(c)
    }

    /// Show `activity` on the profile, or take it down with `None`. The
    /// presence belongs to Ferrite's process, so Discord takes it down
    /// itself when Ferrite ends without a word.
    pub fn set_activity(&mut self, activity: Option<&Activity>) -> io::Result<()> {
        let command = serde_json::json!({
            "cmd": "SET_ACTIVITY",
            "args": {
                "pid": std::process::id(),
                "activity": activity.map(Activity::to_json),
            },
            "nonce": nonce(),
        });
        self.send(OP_FRAME, &command)?;
        let answer = self.receive()?;
        if answer.get("evt").and_then(|e| e.as_str()) == Some("ERROR") {
            return Err(refused(&answer));
        }
        Ok(())
    }

    fn send(&mut self, op: u32, json: &serde_json::Value) -> io::Result<()> {
        let body = serde_json::to_vec(json).map_err(io::Error::other)?;
        let mut frame = Vec::with_capacity(8 + body.len());
        frame.extend_from_slice(&op.to_le_bytes());
        frame.extend_from_slice(&(body.len() as u32).to_le_bytes());
        frame.extend_from_slice(&body);
        self.stream.write_all(&frame)?;
        self.stream.flush()
    }

    /// The next answer. A closing frame is an error: Discord let go.
    fn receive(&mut self) -> io::Result<serde_json::Value> {
        let mut head = [0u8; 8];
        self.stream.read_exact(&mut head)?;
        let op = u32::from_le_bytes(head[..4].try_into().expect("4 bytes"));
        let len = u32::from_le_bytes(head[4..].try_into().expect("4 bytes"));
        if len > MAX_FRAME {
            return Err(io::Error::new(io::ErrorKind::InvalidData, "frame too long"));
        }
        let mut body = vec![0u8; len as usize];
        self.stream.read_exact(&mut body)?;
        let json: serde_json::Value = serde_json::from_slice(&body)
            .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))?;
        if op == OP_CLOSE {
            return Err(refused(&json));
        }
        Ok(json)
    }
}

impl Drop for Connection {
    fn drop(&mut self) {
        let _ = self.send(OP_CLOSE, &serde_json::json!({}));
    }
}

fn refused(answer: &serde_json::Value) -> io::Error {
    let message = answer
        .pointer("/data/message")
        .or_else(|| answer.get("message"))
        .and_then(|m| m.as_str())
        .unwrap_or("Discord refused");
    io::Error::new(io::ErrorKind::ConnectionRefused, message.to_owned())
}

/// A tag for one command, which Discord sends back with its answer.
fn nonce() -> String {
    static NEXT: AtomicU64 = AtomicU64::new(0);
    let n = NEXT.fetch_add(1, Ordering::Relaxed);
    format!("ferrite-{}-{n}", std::process::id())
}

#[cfg(unix)]
fn connect(path: &Path) -> io::Result<Stream> {
    let stream = Stream::connect(path)?;
    stream.set_read_timeout(Some(TIMEOUT))?;
    stream.set_write_timeout(Some(TIMEOUT))?;
    Ok(stream)
}

#[cfg(windows)]
fn connect(path: &Path) -> io::Result<Stream> {
    // A pipe has no timeout; Discord answers each command at once, and the
    // presence has a thread of its own.
    let _ = TIMEOUT;
    std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .open(path)
}

/// Where a Discord app may listen, in the order to try.
#[cfg(windows)]
fn candidates() -> Vec<PathBuf> {
    (0..10)
        .map(|i| PathBuf::from(format!(r"\\?\pipe\discord-ipc-{i}")))
        .collect()
}

#[cfg(unix)]
fn candidates() -> Vec<PathBuf> {
    let env = |name| std::env::var_os(name).map(PathBuf::from);
    candidates_in(
        ["XDG_RUNTIME_DIR", "TMPDIR", "TMP", "TEMP"]
            .into_iter()
            .filter_map(env)
            .chain([PathBuf::from("/tmp")]),
    )
}

/// The sockets in `folders`, and in the folders that a Flatpak or Snap
/// Discord (or Vesktop) keeps them in there.
#[cfg(unix)]
fn candidates_in(folders: impl Iterator<Item = PathBuf>) -> Vec<PathBuf> {
    const INSIDE: [&str; 4] = [
        "",
        "app/com.discordapp.Discord",
        "snap.discord",
        ".flatpak/dev.vencord.Vesktop/xdg-run",
    ];
    let mut out = Vec::new();
    for folder in folders {
        for inside in INSIDE {
            for i in 0..10 {
                let path = folder.join(inside).join(format!("discord-ipc-{i}"));
                if !out.contains(&path) {
                    out.push(path);
                }
            }
        }
    }
    out
}

#[cfg(all(test, unix))]
mod tests {
    use std::os::unix::net::UnixListener;

    use super::*;

    fn read_frame(s: &mut impl Read) -> (u32, serde_json::Value) {
        let mut head = [0u8; 8];
        s.read_exact(&mut head).unwrap();
        let op = u32::from_le_bytes(head[..4].try_into().unwrap());
        let len = u32::from_le_bytes(head[4..].try_into().unwrap());
        let mut body = vec![0u8; len as usize];
        s.read_exact(&mut body).unwrap();
        (op, serde_json::from_slice(&body).unwrap())
    }

    fn write_frame(s: &mut impl Write, op: u32, json: serde_json::Value) {
        let body = serde_json::to_vec(&json).unwrap();
        s.write_all(&op.to_le_bytes()).unwrap();
        s.write_all(&(body.len() as u32).to_le_bytes()).unwrap();
        s.write_all(&body).unwrap();
    }

    #[test]
    fn the_sockets_are_looked_for_in_each_folder() {
        let found =
            candidates_in([PathBuf::from("/run/user/1"), PathBuf::from("/tmp")].into_iter());
        assert_eq!(found[0], PathBuf::from("/run/user/1/discord-ipc-0"));
        assert!(found.contains(&PathBuf::from(
            "/run/user/1/app/com.discordapp.Discord/discord-ipc-3"
        )));
        assert!(found.contains(&PathBuf::from("/tmp/snap.discord/discord-ipc-0")));
        assert_eq!(found.len(), 2 * 4 * 10);
    }

    /// A Discord that answers as the real one does.
    #[test]
    fn handshake_activity_and_close() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("discord-ipc-0");
        let listener = UnixListener::bind(&path).unwrap();
        let discord = std::thread::spawn(move || {
            let (mut s, _) = listener.accept().unwrap();
            let (op, hello) = read_frame(&mut s);
            assert_eq!(op, OP_HANDSHAKE);
            assert_eq!(hello["client_id"], crate::FERRITE_APPLICATION_ID);
            write_frame(
                &mut s,
                OP_FRAME,
                serde_json::json!({"cmd": "DISPATCH", "evt": "READY"}),
            );
            let mut commands = Vec::new();
            loop {
                let (op, json) = read_frame(&mut s);
                if op == OP_CLOSE {
                    break;
                }
                assert_eq!(json["cmd"], "SET_ACTIVITY");
                assert_eq!(json["args"]["pid"], std::process::id());
                let nonce = json["nonce"].clone();
                commands.push(json["args"]["activity"].clone());
                write_frame(
                    &mut s,
                    OP_FRAME,
                    serde_json::json!({"cmd": "SET_ACTIVITY", "data": {}, "nonce": nonce}),
                );
            }
            commands
        });
        let stream = connect(&path).unwrap();
        let mut c = Connection::handshake(stream, crate::FERRITE_APPLICATION_ID).unwrap();
        let a = Activity {
            details: Some("Survival".into()),
            ..Activity::default()
        };
        c.set_activity(Some(&a)).unwrap();
        c.set_activity(None).unwrap();
        drop(c);
        let commands = discord.join().unwrap();
        assert_eq!(commands[0]["details"], "Survival");
        assert!(commands[1].is_null());
    }

    #[test]
    fn a_refused_command_is_an_error() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("discord-ipc-0");
        let listener = UnixListener::bind(&path).unwrap();
        let discord = std::thread::spawn(move || {
            let (mut s, _) = listener.accept().unwrap();
            read_frame(&mut s);
            write_frame(&mut s, OP_FRAME, serde_json::json!({"evt": "READY"}));
            read_frame(&mut s);
            let error = serde_json::json!({"evt": "ERROR", "data": {"code": 4000, "message": "child \"activity\" fails"}});
            write_frame(&mut s, OP_FRAME, error);
            // Hold on until the other side lets go.
            let _ = s.read(&mut [0u8; 64]);
        });
        let mut c = Connection::handshake(connect(&path).unwrap(), "1").unwrap();
        let e = c.set_activity(Some(&Activity::default())).unwrap_err();
        assert!(e.to_string().contains("activity"));
        drop(c);
        discord.join().unwrap();
    }

    #[test]
    fn an_unknown_application_is_turned_down() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("discord-ipc-0");
        let listener = UnixListener::bind(&path).unwrap();
        let discord = std::thread::spawn(move || {
            let (mut s, _) = listener.accept().unwrap();
            read_frame(&mut s);
            write_frame(
                &mut s,
                OP_CLOSE,
                serde_json::json!({"code": 4000, "message": "Invalid Client ID"}),
            );
        });
        let e = Connection::handshake(connect(&path).unwrap(), "0")
            .err()
            .unwrap();
        assert!(e.to_string().contains("Invalid Client ID"));
        discord.join().unwrap();
    }
}
