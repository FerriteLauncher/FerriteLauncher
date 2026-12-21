//! `server.properties`: read a few settings and change them, keeping
//! every other line (comments, settings Ferrite does not know) as it is.

use std::fs;
use std::io;

use crate::{Result, ServerDir, io_err, refuse_symlink};

pub const PROPERTIES_FILE: &str = "server.properties";
/// The port players connect to.
pub const PORT: &str = "server-port";
/// The text shown in the server list.
pub const MOTD: &str = "motd";
/// Most players at once.
pub const MAX_PLAYERS: &str = "max-players";
/// Whether players must sign in with a Microsoft account.
pub const ONLINE_MODE: &str = "online-mode";
/// The port Minecraft uses unless `server.properties` names another.
pub const DEFAULT_PORT: u16 = 25565;

/// The lines of a `server.properties` file.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Properties {
    lines: Vec<String>,
}

impl Properties {
    pub fn parse(text: &str) -> Self {
        Self {
            lines: text.lines().map(str::to_owned).collect(),
        }
    }

    /// The file in `dir`; empty when the server has not written one yet.
    pub fn load(dir: &ServerDir) -> Result<Self> {
        let path = dir.path().join(PROPERTIES_FILE);
        match fs::read_to_string(&path) {
            Ok(t) => Ok(Self::parse(&t)),
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(Self::default()),
            Err(e) => Err(io_err(&path)(e)),
        }
    }

    pub fn save(&self, dir: &ServerDir) -> Result<()> {
        dir.create()?;
        let path = dir.path().join(PROPERTIES_FILE);
        refuse_symlink(&path)?;
        fs::write(&path, self.to_text()).map_err(io_err(&path))
    }

    pub fn to_text(&self) -> String {
        let mut s = self.lines.join("\n");
        s.push('\n');
        s
    }

    fn entry(line: &str) -> Option<(&str, &str)> {
        let t = line.trim_start();
        if t.starts_with('#') || t.starts_with('!') {
            return None;
        }
        let (k, v) = t.split_once('=').or_else(|| t.split_once(':'))?;
        Some((k.trim(), v.trim_start()))
    }

    /// The value of `key`, unescaped.
    pub fn get(&self, key: &str) -> Option<String> {
        self.lines
            .iter()
            .filter_map(|l| Self::entry(l))
            .rfind(|(k, _)| *k == key)
            .map(|(_, v)| unescape(v))
    }

    /// Set `key`, replacing its line or adding one at the end.
    pub fn set(&mut self, key: &str, value: &str) {
        let line = format!("{key}={}", escape(value));
        let mut found = false;
        self.lines.retain_mut(|l| {
            if Self::entry(l).is_some_and(|(k, _)| k == key) {
                if found {
                    return false;
                }
                found = true;
                *l = line.clone();
            }
            true
        });
        if !found {
            self.lines.push(line);
        }
    }

    /// The port players connect to.
    pub fn port(&self) -> u16 {
        self.get(PORT)
            .and_then(|p| p.trim().parse().ok())
            .unwrap_or(DEFAULT_PORT)
    }
}

fn escape(value: &str) -> String {
    let mut out = String::new();
    for c in value.chars() {
        match c {
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            '=' | ':' => {
                out.push('\\');
                out.push(c);
            }
            c => out.push(c),
        }
    }
    out
}

fn unescape(value: &str) -> String {
    let mut out = String::new();
    let mut chars = value.chars();
    while let Some(c) = chars.next() {
        if c != '\\' {
            out.push(c);
            continue;
        }
        match chars.next() {
            Some('n') => out.push('\n'),
            Some('r') => out.push('\r'),
            Some('t') => out.push('\t'),
            Some('u') => {
                let hex: String = chars.by_ref().take(4).collect();
                match u32::from_str_radix(&hex, 16).ok().and_then(char::from_u32) {
                    Some(c) => out.push(c),
                    None => out.push_str(&hex),
                }
            }
            Some(c) => out.push(c),
            None => {}
        }
    }
    out
}
