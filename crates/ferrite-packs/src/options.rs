//! Which resource packs and which shader pack the game uses.
//!
//! Putting a pack into its folder only makes it show up in the game's
//! menus. What is switched on is kept in two files of the game directory,
//! and this module edits them the way the game reads them:
//!
//! - `options.txt` (Minecraft): `resourcePacks` is a JSON list of pack
//!   ids, lowest priority first, so the last entry wins. A pack from the
//!   `resourcepacks` folder has the id `file/<file name>`. The game drops
//!   an entry for a pack whose format is too old or too new unless it is
//!   also listed in `incompatibleResourcePacks`, so enabling a pack lists
//!   it there too; the game removes it from that list by itself when the
//!   pack fits.
//! - `config/iris.properties` (Iris) or `config/oculus.properties`
//!   (Oculus): `shaderPack` is the file or folder name in `shaderpacks`
//!   and `enableShaders` switches shaders on or off. Both are Java
//!   properties files.
//!
//! Every other line of these files is kept as it is. The game rewrites
//! both files when it saves its settings, so edits are best made while it
//! is not running.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};

/// File name of the game's settings in the game directory.
pub const OPTIONS_FILE: &str = "options.txt";
const RESOURCE_PACKS_KEY: &str = "resourcePacks";
const INCOMPATIBLE_KEY: &str = "incompatibleResourcePacks";

#[derive(Debug, thiserror::Error)]
pub enum OptionsError {
    #[error("{path}: {error}")]
    Io {
        path: PathBuf,
        #[source]
        error: io::Error,
    },
    #[error("{path}: the {key} line is not a list of pack names: {message}")]
    BadList {
        path: PathBuf,
        key: &'static str,
        message: String,
    },
}

type Result<T, E = OptionsError> = std::result::Result<T, E>;

fn io_err(path: &Path) -> impl FnOnce(io::Error) -> OptionsError + '_ {
    move |error| OptionsError::Io {
        path: path.to_owned(),
        error,
    }
}

fn read_optional(path: &Path) -> Result<String> {
    match fs::read(path) {
        Ok(bytes) => Ok(String::from_utf8_lossy(&bytes).into_owned()),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(String::new()),
        Err(e) => Err(io_err(path)(e)),
    }
}

fn write_atomic(path: &Path, text: &str) -> Result<()> {
    if let Some(dir) = path.parent() {
        fs::create_dir_all(dir).map_err(io_err(dir))?;
    }
    let mut tmp = path.as_os_str().to_owned();
    tmp.push(".ferrite-tmp");
    let tmp = PathBuf::from(tmp);
    fs::write(&tmp, text).map_err(io_err(&tmp))?;
    fs::rename(&tmp, path).map_err(|e| {
        let _ = fs::remove_file(&tmp);
        io_err(path)(e)
    })
}

/// The id `options.txt` uses for a pack in the `resourcepacks` folder.
pub fn resource_pack_id(file_name: &str) -> String {
    format!("file/{file_name}")
}

/// `options.txt` of one game directory, line by line.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GameOptions {
    path: PathBuf,
    lines: Vec<String>,
}

impl GameOptions {
    /// Read `options.txt` of `game_dir`; a missing file reads as empty.
    pub fn load(game_dir: &Path) -> Result<Self> {
        let path = game_dir.join(OPTIONS_FILE);
        let text = read_optional(&path)?;
        Ok(Self {
            lines: text.lines().map(str::to_owned).collect(),
            path,
        })
    }

    /// Write the file back (through a temporary file).
    pub fn save(&self) -> Result<()> {
        let mut text = self.lines.join("\n");
        text.push('\n');
        write_atomic(&self.path, &text)
    }

    fn value(&self, key: &str) -> Option<&str> {
        self.lines
            .iter()
            .find_map(|l| l.split_once(':').filter(|(k, _)| *k == key).map(|(_, v)| v))
    }

    fn set_value(&mut self, key: &str, value: String) {
        let line = format!("{key}:{value}");
        match self
            .lines
            .iter_mut()
            .find(|l| l.split_once(':').is_some_and(|(k, _)| k == key))
        {
            Some(slot) => *slot = line,
            None => self.lines.push(line),
        }
    }

    fn list(&self, key: &'static str) -> Result<Vec<String>> {
        let Some(value) = self.value(key) else {
            return Ok(Vec::new());
        };
        if value.trim().is_empty() {
            return Ok(Vec::new());
        }
        serde_json::from_str(value).map_err(|e| OptionsError::BadList {
            path: self.path.clone(),
            key,
            message: e.to_string(),
        })
    }

    fn set_list(&mut self, key: &str, list: &[String]) {
        self.set_value(key, serde_json::to_string(list).expect("strings serialize"));
    }

    /// The ids of the resource packs that are on, lowest priority first.
    pub fn resource_packs(&self) -> Result<Vec<String>> {
        self.list(RESOURCE_PACKS_KEY)
    }

    /// Switch on the pack `file_name` of the `resourcepacks` folder at
    /// the highest priority (moving it there if it was on already).
    /// Returns whether anything changed.
    pub fn enable_resource_pack(&mut self, file_name: &str) -> Result<bool> {
        let id = resource_pack_id(file_name);
        let mut packs = self.resource_packs()?;
        let mut incompatible = self.list(INCOMPATIBLE_KEY)?;
        let before = (packs.clone(), incompatible.clone());
        packs.retain(|p| p != &id);
        packs.push(id.clone());
        if !incompatible.contains(&id) {
            incompatible.push(id);
        }
        if (packs.clone(), incompatible.clone()) == before {
            return Ok(false);
        }
        self.set_list(RESOURCE_PACKS_KEY, &packs);
        self.set_list(INCOMPATIBLE_KEY, &incompatible);
        Ok(true)
    }

    /// Switch off the pack `file_name`. Returns whether it was on.
    pub fn disable_resource_pack(&mut self, file_name: &str) -> Result<bool> {
        let id = resource_pack_id(file_name);
        let mut packs = self.resource_packs()?;
        let mut incompatible = self.list(INCOMPATIBLE_KEY)?;
        let was_on = packs.contains(&id);
        let listed = incompatible.contains(&id);
        if !was_on && !listed {
            return Ok(false);
        }
        packs.retain(|p| p != &id);
        incompatible.retain(|p| p != &id);
        self.set_list(RESOURCE_PACKS_KEY, &packs);
        self.set_list(INCOMPATIBLE_KEY, &incompatible);
        Ok(was_on)
    }

    /// Point entries for `old` at `new` (after an update renamed the
    /// file), keeping its place. Returns whether it was on.
    pub fn rename_resource_pack(&mut self, old: &str, new: &str) -> Result<bool> {
        let (old, new) = (resource_pack_id(old), resource_pack_id(new));
        let mut changed = false;
        for key in [RESOURCE_PACKS_KEY, INCOMPATIBLE_KEY] {
            let mut list = self.list(key)?;
            if let Some(slot) = list.iter_mut().find(|p| **p == old) {
                *slot = new.clone();
                list.dedup();
                self.set_list(key, &list);
                changed |= key == RESOURCE_PACKS_KEY;
            }
        }
        Ok(changed)
    }

    /// File names of the packs from the `resourcepacks` folder that are
    /// on, highest priority first.
    pub fn enabled_files(&self) -> Result<Vec<String>> {
        Ok(self
            .resource_packs()?
            .into_iter()
            .rev()
            .filter_map(|id| id.strip_prefix("file/").map(str::to_owned))
            .collect())
    }
}

/// The mod that loads shader packs, which decides the settings file.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ShaderMod {
    Iris,
    Oculus,
}

impl ShaderMod {
    /// Mod id inside the mod's jar.
    pub fn mod_id(self) -> &'static str {
        match self {
            ShaderMod::Iris => "iris",
            ShaderMod::Oculus => "oculus",
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            ShaderMod::Iris => "Iris",
            ShaderMod::Oculus => "Oculus",
        }
    }

    /// The settings file, relative to the game directory.
    pub fn config_file(self) -> &'static str {
        match self {
            ShaderMod::Iris => "config/iris.properties",
            ShaderMod::Oculus => "config/oculus.properties",
        }
    }
}

/// The shader setting of one game directory.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ShaderSelection {
    /// File or folder name in `shaderpacks`, if one was ever picked.
    pub pack: Option<String>,
    pub enabled: bool,
}

/// What the shader mod's settings file says (no file: nothing picked,
/// shaders on, as Iris starts).
pub fn shader_selection(game_dir: &Path, shader_mod: ShaderMod) -> Result<ShaderSelection> {
    let path = game_dir.join(shader_mod.config_file());
    let props = Properties::parse(&read_optional(&path)?);
    Ok(ShaderSelection {
        pack: props
            .get("shaderPack")
            .filter(|p| !p.is_empty())
            .map(str::to_owned),
        enabled: props
            .get("enableShaders")
            .is_none_or(|v| !v.eq_ignore_ascii_case("false")),
    })
}

/// Pick `pack` (a name in `shaderpacks`) and switch shaders on, or with
/// `None` switch shaders off and keep the pick. Returns whether the file
/// changed.
pub fn select_shader(game_dir: &Path, shader_mod: ShaderMod, pack: Option<&str>) -> Result<bool> {
    let path = game_dir.join(shader_mod.config_file());
    let text = read_optional(&path)?;
    let mut props = Properties::parse(&text);
    if let Some(pack) = pack {
        props.set("shaderPack", pack);
    }
    props.set(
        "enableShaders",
        if pack.is_some() { "true" } else { "false" },
    );
    let new = props.render();
    if new == text {
        return Ok(false);
    }
    write_atomic(&path, &new)?;
    Ok(true)
}

/// After an update renamed a shader pack's file: point the setting of
/// every shader mod that picked `old` at `new`. Returns whether any did.
pub fn rename_shader(game_dir: &Path, old: &str, new: &str) -> Result<bool> {
    let mut changed = false;
    for m in [ShaderMod::Iris, ShaderMod::Oculus] {
        let path = game_dir.join(m.config_file());
        let text = read_optional(&path)?;
        let mut props = Properties::parse(&text);
        if props.get("shaderPack") == Some(old) {
            props.set("shaderPack", new);
            write_atomic(&path, &props.render())?;
            changed = true;
        }
    }
    Ok(changed)
}

/// After a shader pack was removed: switch shaders off for every shader
/// mod that picked it, so the game does not look for it. Returns whether
/// any did.
pub fn forget_shader(game_dir: &Path, name: &str) -> Result<bool> {
    let mut changed = false;
    for m in [ShaderMod::Iris, ShaderMod::Oculus] {
        let path = game_dir.join(m.config_file());
        let text = read_optional(&path)?;
        let mut props = Properties::parse(&text);
        if props.get("shaderPack") == Some(name) {
            props.remove("shaderPack");
            props.set("enableShaders", "false");
            write_atomic(&path, &props.render())?;
            changed = true;
        }
    }
    Ok(changed)
}

/// A Java properties file, edited in place: lines for other keys,
/// comments and blank lines are kept as they are.
struct Properties {
    /// Logical lines; a value line is (raw text, key, value).
    lines: Vec<PropLine>,
}

enum PropLine {
    Other(String),
    Entry {
        raw: String,
        key: String,
        value: String,
    },
}

impl Properties {
    fn parse(text: &str) -> Self {
        let mut lines = Vec::new();
        let mut physical = text.lines();
        while let Some(first) = physical.next() {
            let mut raw = first.to_owned();
            // A line ending in an odd number of backslashes continues.
            while ends_with_odd_backslashes(&raw) {
                match physical.next() {
                    Some(next) => {
                        raw.push('\n');
                        raw.push_str(next);
                    }
                    None => break,
                }
            }
            let trimmed = raw.trim_start();
            if trimmed.is_empty() || trimmed.starts_with('#') || trimmed.starts_with('!') {
                lines.push(PropLine::Other(raw));
                continue;
            }
            let logical = join_continuations(trimmed);
            let (key, value) = split_entry(&logical);
            lines.push(PropLine::Entry {
                raw,
                key: unescape(&key),
                value: unescape(&value),
            });
        }
        Self { lines }
    }

    fn get(&self, key: &str) -> Option<&str> {
        self.lines.iter().rev().find_map(|l| match l {
            PropLine::Entry { key: k, value, .. } if k == key => Some(value.as_str()),
            _ => None,
        })
    }

    fn set(&mut self, key: &str, value: &str) {
        let raw = format!("{}={}", escape(key, true), escape(value, false));
        let mut found = false;
        self.lines.retain_mut(|l| match l {
            PropLine::Entry { key: k, .. } if k == key => {
                if found {
                    return false;
                }
                found = true;
                *l = PropLine::Entry {
                    raw: raw.clone(),
                    key: key.to_owned(),
                    value: value.to_owned(),
                };
                true
            }
            _ => true,
        });
        if !found {
            self.lines.push(PropLine::Entry {
                raw,
                key: key.to_owned(),
                value: value.to_owned(),
            });
        }
    }

    fn remove(&mut self, key: &str) {
        self.lines
            .retain(|l| !matches!(l, PropLine::Entry { key: k, .. } if k == key));
    }

    fn render(&self) -> String {
        let mut out = String::new();
        for l in &self.lines {
            match l {
                PropLine::Other(raw) | PropLine::Entry { raw, .. } => out.push_str(raw),
            }
            out.push('\n');
        }
        out
    }
}

fn ends_with_odd_backslashes(s: &str) -> bool {
    s.chars().rev().take_while(|c| *c == '\\').count() % 2 == 1
}

/// Remove `\` + newline + leading whitespace of continued lines.
fn join_continuations(s: &str) -> String {
    let mut out = String::new();
    let mut parts = s.split('\n');
    if let Some(first) = parts.next() {
        out.push_str(first);
    }
    for part in parts {
        out.pop();
        out.push_str(part.trim_start());
    }
    out
}

/// Split a logical line at the first unescaped `=`, `:` or whitespace.
fn split_entry(line: &str) -> (String, String) {
    let chars: Vec<char> = line.chars().collect();
    let mut i = 0;
    while i < chars.len() {
        match chars[i] {
            '\\' => i += 2,
            '=' | ':' | ' ' | '\t' | '\x0c' => break,
            _ => i += 1,
        }
    }
    let i = i.min(chars.len());
    let key: String = chars[..i].iter().collect();
    let mut rest = &chars[i..];
    while let [' ' | '\t' | '\x0c', tail @ ..] = rest {
        rest = tail;
    }
    if let ['=' | ':', tail @ ..] = rest {
        rest = tail;
    }
    while let [' ' | '\t' | '\x0c', tail @ ..] = rest {
        rest = tail;
    }
    (key, rest.iter().collect())
}

fn unescape(s: &str) -> String {
    let mut out = String::new();
    let mut chars = s.chars();
    while let Some(c) = chars.next() {
        if c != '\\' {
            out.push(c);
            continue;
        }
        match chars.next() {
            Some('t') => out.push('\t'),
            Some('n') => out.push('\n'),
            Some('r') => out.push('\r'),
            Some('f') => out.push('\x0c'),
            Some('u') => {
                let hex: String = chars.by_ref().take(4).collect();
                let Ok(unit) = u16::from_str_radix(&hex, 16) else {
                    out.push_str(&hex);
                    continue;
                };
                let mut units = vec![unit];
                // A surrogate pair is written as two escapes.
                if (0xD800..0xDC00).contains(&unit) && chars.as_str().starts_with("\\u") {
                    let low = chars
                        .as_str()
                        .get(2..6)
                        .and_then(|h| u16::from_str_radix(h, 16).ok());
                    if let Some(low) = low.filter(|l| (0xDC00..0xE000).contains(l)) {
                        units.push(low);
                        chars.by_ref().take(6).for_each(drop);
                    }
                }
                out.extend(char::decode_utf16(units).map(|c| c.unwrap_or('\u{FFFD}')));
            }
            Some(other) => out.push(other),
            None => {}
        }
    }
    out
}

/// Escape as `java.util.Properties.store` does, with characters outside
/// ASCII as `\uXXXX` so the file reads the same in any encoding.
fn escape(s: &str, is_key: bool) -> String {
    let mut out = String::new();
    for (i, c) in s.chars().enumerate() {
        match c {
            ' ' if is_key || i == 0 => out.push_str("\\ "),
            '\\' => out.push_str("\\\\"),
            '\t' => out.push_str("\\t"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\x0c' => out.push_str("\\f"),
            '=' | ':' | '#' | '!' => {
                out.push('\\');
                out.push(c);
            }
            c if (' '..='~').contains(&c) => out.push(c),
            c => {
                let mut buf = [0u16; 2];
                for unit in c.encode_utf16(&mut buf) {
                    out.push_str(&format!("\\u{unit:04X}"));
                }
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn enables_and_disables_resource_packs() {
        let dir = tempfile::tempdir().unwrap();
        fs::write(
            dir.path().join(OPTIONS_FILE),
            "version:3955\nresourcePacks:[\"vanilla\",\"fabric\"]\nlang:ja_jp\n",
        )
        .unwrap();
        let mut o = GameOptions::load(dir.path()).unwrap();
        assert!(o.enable_resource_pack("A.zip").unwrap());
        assert!(o.enable_resource_pack("B \"x\".zip").unwrap());
        assert!(
            !o.enable_resource_pack("B \"x\".zip").unwrap(),
            "already on top"
        );
        assert!(o.enable_resource_pack("A.zip").unwrap(), "moved to the top");
        o.save().unwrap();
        let text = fs::read_to_string(dir.path().join(OPTIONS_FILE)).unwrap();
        assert_eq!(
            text,
            "version:3955\n\
             resourcePacks:[\"vanilla\",\"fabric\",\"file/B \\\"x\\\".zip\",\"file/A.zip\"]\n\
             lang:ja_jp\n\
             incompatibleResourcePacks:[\"file/A.zip\",\"file/B \\\"x\\\".zip\"]\n"
        );
        let o = GameOptions::load(dir.path()).unwrap();
        assert_eq!(o.enabled_files().unwrap(), ["A.zip", "B \"x\".zip"]);

        let mut o = GameOptions::load(dir.path()).unwrap();
        assert!(o.rename_resource_pack("A.zip", "A2.zip").unwrap());
        assert!(o.disable_resource_pack("B \"x\".zip").unwrap());
        assert!(!o.disable_resource_pack("B \"x\".zip").unwrap());
        assert_eq!(
            o.resource_packs().unwrap(),
            ["vanilla", "fabric", "file/A2.zip"]
        );
    }

    #[test]
    fn a_missing_options_file_is_created() {
        let dir = tempfile::tempdir().unwrap();
        let mut o = GameOptions::load(dir.path()).unwrap();
        assert!(o.resource_packs().unwrap().is_empty());
        o.enable_resource_pack("A.zip").unwrap();
        o.save().unwrap();
        let text = fs::read_to_string(dir.path().join(OPTIONS_FILE)).unwrap();
        assert!(
            text.starts_with("resourcePacks:[\"file/A.zip\"]\n"),
            "{text}"
        );
    }

    #[test]
    fn a_broken_list_is_reported() {
        let dir = tempfile::tempdir().unwrap();
        fs::write(dir.path().join(OPTIONS_FILE), "resourcePacks:[vanilla\n").unwrap();
        let mut o = GameOptions::load(dir.path()).unwrap();
        assert!(matches!(
            o.enable_resource_pack("A.zip"),
            Err(OptionsError::BadList { .. })
        ));
    }

    #[test]
    fn selects_shaders_and_keeps_other_settings() {
        let dir = tempfile::tempdir().unwrap();
        let cfg = dir.path().join("config/iris.properties");
        fs::create_dir_all(cfg.parent().unwrap()).unwrap();
        fs::write(
            &cfg,
            "#This file stores configuration options for Iris\n\
             #Thu Dec 19 10:00:00 JST 2026\n\
             colorSpace=SRGB\n\
             shaderPack=Old.zip\n\
             enableShaders=false\n",
        )
        .unwrap();
        let sel = shader_selection(dir.path(), ShaderMod::Iris).unwrap();
        assert_eq!(sel.pack.as_deref(), Some("Old.zip"));
        assert!(!sel.enabled);

        assert!(select_shader(dir.path(), ShaderMod::Iris, Some("Compl: r5 é.zip")).unwrap());
        let text = fs::read_to_string(&cfg).unwrap();
        assert!(text.contains("colorSpace=SRGB\n"));
        assert!(
            text.contains("shaderPack=Compl\\: r5 \\u00E9.zip\n"),
            "{text}"
        );
        assert!(text.contains("enableShaders=true\n"));
        let sel = shader_selection(dir.path(), ShaderMod::Iris).unwrap();
        assert_eq!(sel.pack.as_deref(), Some("Compl: r5 é.zip"));
        assert!(sel.enabled);
        assert!(!select_shader(dir.path(), ShaderMod::Iris, Some("Compl: r5 é.zip")).unwrap());

        assert!(rename_shader(dir.path(), "Compl: r5 é.zip", "New.zip").unwrap());
        assert_eq!(
            shader_selection(dir.path(), ShaderMod::Iris)
                .unwrap()
                .pack
                .as_deref(),
            Some("New.zip")
        );
        assert!(select_shader(dir.path(), ShaderMod::Iris, None).unwrap());
        let sel = shader_selection(dir.path(), ShaderMod::Iris).unwrap();
        assert_eq!(sel.pack.as_deref(), Some("New.zip"), "the pick is kept");
        assert!(!sel.enabled);
        assert!(forget_shader(dir.path(), "New.zip").unwrap());
        assert_eq!(
            shader_selection(dir.path(), ShaderMod::Iris).unwrap().pack,
            None
        );
        assert!(!forget_shader(dir.path(), "New.zip").unwrap());
    }

    #[test]
    fn oculus_has_its_own_file_and_missing_files_read_as_defaults() {
        let dir = tempfile::tempdir().unwrap();
        let sel = shader_selection(dir.path(), ShaderMod::Oculus).unwrap();
        assert_eq!(
            sel,
            ShaderSelection {
                pack: None,
                enabled: true
            }
        );
        select_shader(dir.path(), ShaderMod::Oculus, Some("S.zip")).unwrap();
        assert!(dir.path().join("config/oculus.properties").is_file());
        assert!(!dir.path().join("config/iris.properties").exists());
    }

    #[test]
    fn properties_parsing() {
        let p = Properties::parse(
            "  key\\ one = a\\\n    b\nother:x\n! note\nlast  value with space\nk=\\u0041\\=",
        );
        assert_eq!(p.get("key one"), Some("ab"));
        assert_eq!(p.get("other"), Some("x"));
        assert_eq!(p.get("last"), Some("value with space"));
        assert_eq!(p.get("k"), Some("A="));
        assert_eq!(p.get("note"), None);
        assert_eq!(escape(" lead", false), "\\ lead");
        assert_eq!(escape("a b", true), "a\\ b");
        assert_eq!(escape("😀", false), "\\uD83D\\uDE00");
        assert_eq!(unescape("\\uD83D\\uDE00"), "😀");
        assert_eq!(unescape("\\uD83Dx"), "\u{FFFD}x");
    }
}
