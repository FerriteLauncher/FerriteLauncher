//! Reading the small files other launchers keep their settings in.

use std::collections::BTreeMap;
use std::fs::File;
use std::io::{self, Read as _};
use std::path::Path;

/// Largest settings file that is read. CurseForge writes all it knows of
/// each mod into one file, which gets to several megabytes.
const MAX_FILE: u64 = 64 << 20;

/// The text of the file `path`, whichever Unicode encoding it is in.
pub fn read(path: &Path) -> io::Result<String> {
    // Reading a pipe would never end.
    if !std::fs::metadata(path)?.is_file() {
        return Err(io::Error::new(io::ErrorKind::InvalidData, "not a file"));
    }
    let mut bytes = Vec::new();
    File::open(path)?
        .take(MAX_FILE + 1)
        .read_to_end(&mut bytes)?;
    if bytes.len() as u64 > MAX_FILE {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "the file is too large",
        ));
    }
    let utf16 = |order: fn([u8; 2]) -> u16| {
        let units: Vec<u16> = bytes[2..]
            .chunks_exact(2)
            .map(|c| order([c[0], c[1]]))
            .collect();
        String::from_utf16_lossy(&units)
    };
    Ok(match &bytes[..] {
        [0xff, 0xfe, ..] => utf16(u16::from_le_bytes),
        [0xfe, 0xff, ..] => utf16(u16::from_be_bytes),
        [0xef, 0xbb, 0xbf, rest @ ..] => String::from_utf8_lossy(rest).into_owned(),
        _ => String::from_utf8_lossy(&bytes).into_owned(),
    })
}

/// The JSON file `path` as `T`, which names only what is needed: whatever
/// else is in the file is not kept.
pub fn read_json<T: serde::de::DeserializeOwned>(path: &Path) -> io::Result<T> {
    serde_json::from_str(&read(path)?)
        .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, format!("not as expected: {e}")))
}

/// The settings in a `.cfg` file of MultiMC or Prism Launcher.
///
/// Prism writes them with Qt's `QSettings` since version 8; the file then
/// has a `ConfigVersion`. MultiMC and older versions of Prism have a form of
/// their own without sections or quotes.
#[derive(Debug, Default)]
pub struct Config(BTreeMap<String, String>);

impl Config {
    pub fn read(path: &Path) -> io::Result<Config> {
        Ok(Config::parse(&read(path)?))
    }

    pub fn parse(text: &str) -> Config {
        let by_qt = text
            .lines()
            .any(|l| l.trim_start().starts_with("ConfigVersion="));
        let mut out = BTreeMap::new();
        let mut section = "General".to_owned();
        for line in text.lines() {
            let line = line.trim();
            if let Some(name) = line.strip_prefix('[').and_then(|l| l.strip_suffix(']')) {
                section = name.to_owned();
                continue;
            }
            let Some((key, value)) = line.split_once('=') else {
                continue;
            };
            if line.starts_with([';', '#']) || section != "General" {
                continue;
            }
            let value = match by_qt {
                true => unescape_qt(value),
                false => unescape(value),
            };
            out.insert(key.trim().to_owned(), value);
        }
        Config(out)
    }

    /// The value of `key`, unless it is empty.
    pub fn get(&self, key: &str) -> Option<&str> {
        self.0
            .get(key)
            .map(|v| v.trim())
            .filter(|v| !v.is_empty() && *v != "@Invalid()")
    }

    pub fn is_on(&self, key: &str) -> bool {
        self.get(key)
            .is_some_and(|v| v.eq_ignore_ascii_case("true") || v == "1")
    }

    pub fn number(&self, key: &str) -> Option<u64> {
        self.get(key)?.parse().ok()
    }
}

/// A value as MultiMC writes it. What follows a `#` is a comment.
fn unescape(value: &str) -> String {
    let mut out = String::new();
    let mut chars = value.trim().chars();
    while let Some(c) = chars.next() {
        match c {
            '\\' => match chars.next() {
                Some('n') => out.push('\n'),
                Some('t') => out.push('\t'),
                Some(c) => out.push(c),
                None => {}
            },
            '#' => break,
            c => out.push(c),
        }
    }
    let quoted = out.len() > 1 && out.starts_with('"') && out.ends_with('"');
    if quoted && out.contains([';', '=', ',']) {
        return out[1..out.len() - 1].to_owned();
    }
    out.trim().to_owned()
}

/// A value as `QSettings` writes it.
fn unescape_qt(value: &str) -> String {
    let mut out = String::new();
    let mut chars = value.trim().chars().peekable();
    let mut quoted = false;
    while let Some(c) = chars.next() {
        match c {
            '"' => quoted = !quoted,
            ';' if !quoted => break,
            '\\' => match chars.next() {
                Some('x') => {
                    let mut code = 0u32;
                    while let Some(digit) = chars.peek().and_then(|c| c.to_digit(16)) {
                        code = code.wrapping_mul(16).wrapping_add(digit);
                        chars.next();
                    }
                    out.push(char::from_u32(code).unwrap_or(char::REPLACEMENT_CHARACTER));
                }
                Some('n') => out.push('\n'),
                Some('r') => out.push('\r'),
                Some('t') => out.push('\t'),
                Some('0') | None => {}
                Some(c) => out.push(c),
            },
            c => out.push(c),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn config_of_prism() {
        let c = Config::parse(
            "[General]\nConfigVersion=1.3\nname=\\x3084\\x307e \\\"x\\\"\n\
             JvmArgs=\"-XX:+UseZGC -Da=b;c, d\"\nInstanceDir=C:/Games/my instances\n\
             OverrideMemory=true\nMaxMemAlloc=6144\nPreLaunchCommand=\n\n\
             [UI]\nname=other\n",
        );
        assert_eq!(c.get("name"), Some("やま \"x\""));
        assert_eq!(c.get("JvmArgs"), Some("-XX:+UseZGC -Da=b;c, d"));
        assert_eq!(c.get("InstanceDir"), Some("C:/Games/my instances"));
        assert!(c.is_on("OverrideMemory"));
        assert_eq!(c.number("MaxMemAlloc"), Some(6144));
        assert_eq!(c.get("PreLaunchCommand"), None);
        assert_eq!(c.get("missing"), None);
        // Text that is not ASCII, written as it is.
        let c = Config::parse("[General]\r\nConfigVersion=1.2\r\nname=やま\r\n");
        assert_eq!(c.get("name"), Some("やま"));
    }

    #[test]
    fn config_of_multimc() {
        let c = Config::parse(
            "InstanceType=OneSix\nname=A \\#1 = b\\\\c # comment\nnotes=one\\ntwo\n\
             JvmArgs=\"-Da=b\"\nOverrideMemory=false\n",
        );
        assert_eq!(c.get("name"), Some("A #1 = b\\c"));
        assert_eq!(c.get("notes"), Some("one\ntwo"));
        assert_eq!(c.get("JvmArgs"), Some("-Da=b"));
        assert!(!c.is_on("OverrideMemory"));
    }

    #[test]
    fn text_in_other_encodings() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("t");
        let utf16: Vec<u8> = [0xfeff]
            .into_iter()
            .chain("{\"a\": \"é\"}".encode_utf16())
            .flat_map(u16::to_le_bytes)
            .collect();
        for bytes in [utf16, "\u{feff}{\"a\": \"é\"}".as_bytes().to_vec()] {
            std::fs::write(&path, bytes).unwrap();
            let json: serde_json::Value = read_json(&path).unwrap();
            assert_eq!(json["a"], "é");
        }
        assert!(read(dir.path()).is_err());
    }
}
