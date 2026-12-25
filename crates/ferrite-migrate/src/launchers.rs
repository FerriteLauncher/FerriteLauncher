//! The other launchers: where each keeps its instances and how it describes
//! them.
//!
//! Only descriptions are read here, each into a type that names no more than
//! what is needed. Files with accounts are never opened, and the accounts
//! that a file holds besides are not looked at.

use std::fmt;
use std::fs;
use std::path::{Path, PathBuf};
use std::str::FromStr;

use ferrite_mods::model::{Channel, ModSource};

use crate::java::Arguments;
use crate::places::Places;
use crate::version::Loader;

mod atlauncher;
mod curseforge;
mod folder;
mod gdlauncher;
mod modrinth;
mod official;
pub mod pandora;
mod prism;

pub(crate) use atlauncher::DISABLED_MODS as ATLAUNCHER_DISABLED;

/// The launchers that instances can be moved from.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Kind {
    Official,
    /// Prism Launcher, and PolyMC, from which it came.
    Prism,
    MultiMc,
    CurseForge,
    Modrinth,
    AtLauncher,
    GdLauncher,
    Pandora,
    /// A game directory by itself, of whatever launcher.
    Folder,
}

impl Kind {
    pub const ALL: [Kind; 9] = [
        Kind::Official,
        Kind::Prism,
        Kind::MultiMc,
        Kind::CurseForge,
        Kind::Modrinth,
        Kind::AtLauncher,
        Kind::GdLauncher,
        Kind::Pandora,
        Kind::Folder,
    ];

    pub fn name(self) -> &'static str {
        match self {
            Kind::Official => "Minecraft Launcher",
            Kind::Prism => "Prism Launcher",
            Kind::MultiMc => "MultiMC",
            Kind::CurseForge => "CurseForge",
            Kind::Modrinth => "Modrinth App",
            Kind::AtLauncher => "ATLauncher",
            Kind::GdLauncher => "GDLauncher",
            Kind::Pandora => "Pandora Launcher",
            Kind::Folder => "Game folder",
        }
    }

    /// The key used in files and on the command line.
    pub fn key(self) -> &'static str {
        match self {
            Kind::Official => "official",
            Kind::Prism => "prism",
            Kind::MultiMc => "multimc",
            Kind::CurseForge => "curseforge",
            Kind::Modrinth => "modrinth",
            Kind::AtLauncher => "atlauncher",
            Kind::GdLauncher => "gdlauncher",
            Kind::Pandora => "pandora",
            Kind::Folder => "folder",
        }
    }
}

impl fmt::Display for Kind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.name())
    }
}

impl FromStr for Kind {
    type Err = String;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        Kind::ALL
            .into_iter()
            .find(|k| k.key().eq_ignore_ascii_case(s))
            .ok_or_else(|| {
                let keys = Kind::ALL.map(Kind::key).join(", ");
                format!("unknown launcher {s:?} (expected one of {keys})")
            })
    }
}

/// A launcher's data on this computer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Install {
    pub kind: Kind,
    pub root: PathBuf,
    pub instances: Vec<Instance>,
    /// Instances that could not be read, by name, and why.
    pub unreadable: Vec<(String, String)>,
}

/// An instance, profile or installation of another launcher.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Instance {
    pub kind: Kind,
    /// Tells it from the others of its launcher, also when its name changes.
    pub key: String,
    pub name: String,
    pub group: Option<String>,
    /// Where its game files are. Need not exist: some launchers make it at
    /// the first start.
    pub game_dir: PathBuf,
    /// Where its mods are, when that is not `mods` in the game directory.
    pub mods_dir: Option<PathBuf>,
    /// The launcher's own folders. A link in the game directory that leads
    /// into one of them is a part of the instance.
    pub own: Vec<PathBuf>,
    /// The game directories of other instances that are inside this one's.
    pub others: Vec<PathBuf>,
    /// The Minecraft version, or `latest-release` / `latest-snapshot`;
    /// `None` when it cannot be told.
    pub minecraft: Option<String>,
    pub loader: Option<Loader>,
    pub java: Arguments,
    pub resolution: Option<(u32, u32)>,
    /// In seconds since 1970.
    pub last_played: Option<u64>,
    /// For how many seconds it was played, over all games, when its launcher
    /// keeps that.
    pub played: Option<u64>,
    /// Where its mods and packs come from, as far as its launcher noted it.
    pub origins: Vec<Origin>,
    /// Settings that are not taken over.
    pub not_taken: Vec<NotTaken>,
}

impl Instance {
    pub(crate) fn new(
        kind: Kind,
        key: impl Into<String>,
        name: impl Into<String>,
        game_dir: PathBuf,
    ) -> Self {
        Self {
            kind,
            key: key.into(),
            name: name.into(),
            group: None,
            own: vec![game_dir.clone()],
            others: Vec::new(),
            game_dir,
            mods_dir: None,
            minecraft: None,
            loader: None,
            java: Arguments::default(),
            resolution: None,
            last_played: None,
            played: None,
            origins: Vec::new(),
            not_taken: Vec::new(),
        }
    }
}

/// A setting of an instance that a profile does not get.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum NotTaken {
    /// The Java it was set to; Ferrite picks a fitting one itself.
    Java(String),
    /// Java arguments that can do more than tune.
    Arguments(Vec<String>),
    /// Commands to run before, around or after the game.
    Commands,
    /// Environment variables for the game.
    Environment,
    /// Changes to the game's own files or libraries.
    Components(Vec<String>),
    /// That it runs in a sandbox; Ferrite has one of its own.
    Sandbox,
}

/// Where a file of an instance comes from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Origin {
    /// Its name, without a `.disabled` at the end.
    pub file_name: String,
    pub source: ModSource,
    pub project_id: String,
    pub version_id: String,
    pub title: Option<String>,
    pub version: Option<String>,
    pub channel: Channel,
    /// The checksum of the file the note is about.
    pub hash: Option<Hash>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Hash {
    Sha1(String),
    Sha512(String),
}

impl Hash {
    /// A checksum by its length; others than these two are of no use.
    fn of_length(text: &str) -> Option<Hash> {
        let text = text.trim().to_ascii_lowercase();
        let is_hex = text.bytes().all(|b| b.is_ascii_hexdigit());
        match text.len() {
            40 if is_hex => Some(Hash::Sha1(text)),
            128 if is_hex => Some(Hash::Sha512(text)),
            _ => None,
        }
    }
}

/// Why nothing was found in a folder.
#[derive(Debug, thiserror::Error)]
pub enum FindError {
    #[error("{path} cannot be read: {source}")]
    Io {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },
    #[error("{0} is not a folder")]
    NotAFolder(PathBuf),
    #[error("{0} is neither the folder of a launcher Ferrite knows nor a game folder")]
    Unknown(PathBuf),
}

/// The launchers in their usual places that have something to move.
pub fn find(places: &Places) -> Vec<Install> {
    let mut out: Vec<Install> = Vec::new();
    let mut seen: Vec<PathBuf> = Vec::new();
    for kind in Kind::ALL {
        for root in usual_folders(kind, places) {
            if !root.is_dir() {
                continue;
            }
            // One folder can have several names.
            let real = fs::canonicalize(&root).unwrap_or_else(|_| root.clone());
            if seen.contains(&real) {
                continue;
            }
            let Some(install) = read(kind, &root) else {
                continue;
            };
            seen.push(real);
            if !install.instances.is_empty() || !install.unreadable.is_empty() {
                out.push(install);
            }
        }
    }
    out
}

/// The folders where `kind` keeps its data unless it is told otherwise.
pub fn usual_folders(kind: Kind, places: &Places) -> Vec<PathBuf> {
    match kind {
        Kind::Official => official::usual_folders(places),
        Kind::Prism => prism::usual_folders(places),
        Kind::MultiMc => prism::usual_folders_of_multimc(places),
        Kind::CurseForge => curseforge::usual_folders(places),
        Kind::Modrinth => modrinth::usual_folders(places),
        Kind::AtLauncher => atlauncher::usual_folders(places),
        Kind::GdLauncher => gdlauncher::usual_folders(places),
        Kind::Pandora => pandora::usual_folders(places),
        Kind::Folder => Vec::new(),
    }
}

/// The data of `kind` in `root`; `None` when it has none there.
fn read(kind: Kind, root: &Path) -> Option<Install> {
    let mut install = match kind {
        Kind::Official => official::read(root),
        Kind::Prism | Kind::MultiMc => prism::read(root),
        Kind::CurseForge => curseforge::read(root),
        Kind::Modrinth => modrinth::read(root),
        Kind::AtLauncher => atlauncher::read(root),
        Kind::GdLauncher => gdlauncher::read(root),
        Kind::Pandora => pandora::read(root),
        Kind::Folder => folder::read(root),
    }?;
    let dirs: Vec<PathBuf> = install
        .instances
        .iter()
        .map(|i| i.game_dir.clone())
        .collect();
    for i in &mut install.instances {
        let inside = |d: &&PathBuf| **d != i.game_dir && d.starts_with(&i.game_dir);
        i.others = dirs.iter().filter(inside).cloned().collect();
    }
    Some(install)
}

/// What is in the folder the user chose: the data of a launcher, one of its
/// instances, or a game directory by itself.
pub fn look_in(path: &Path) -> Result<Install, FindError> {
    let meta = fs::metadata(path).map_err(|source| FindError::Io {
        path: path.to_owned(),
        source,
    })?;
    // People pick a launcher's program or a file in its folder too.
    let path = match (meta.is_dir(), path.parent()) {
        (true, _) => path,
        (false, Some(parent)) => parent,
        (false, None) => return Err(FindError::NotAFolder(path.to_owned())),
    };
    let known = |root: &Path| {
        Kind::ALL
            .into_iter()
            .filter(|k| *k != Kind::Folder)
            .filter_map(|k| read(k, root))
            .find(|i| !i.instances.is_empty() || !i.unreadable.is_empty())
    };
    if let Some(install) = known(path) {
        return Ok(install);
    }
    // The folder of the instances, or of one of them: up from there is the
    // launcher, which knows more about it than the folder tells.
    for (up, root) in path.ancestors().enumerate().skip(1).take(3) {
        let Some(mut install) = known(root) else {
            continue;
        };
        let is_inside = |i: &Instance| {
            i.game_dir.starts_with(path) || (up > 1 && path.starts_with(&i.game_dir))
        };
        install.instances.retain(is_inside);
        install.unreadable.clear();
        // The official launcher's folder is around much that is not its own.
        if !install.instances.is_empty() && install.kind != Kind::Official {
            return Ok(install);
        }
    }
    folder::read(path)
        .or_else(|| {
            [".minecraft", "minecraft"]
                .iter()
                .find_map(|n| folder::read(&path.join(n)))
        })
        .ok_or_else(|| FindError::Unknown(path.to_owned()))
}

/// The folders in `dir`, by name.
fn folders_in(dir: &Path) -> Vec<PathBuf> {
    let mut out: Vec<PathBuf> = fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.is_dir())
        .collect();
    out.sort();
    out
}

/// The name of the folder `path`, for people.
fn folder_name(path: &Path) -> String {
    path.file_name().map_or_else(
        || path.display().to_string(),
        |n| n.to_string_lossy().into_owned(),
    )
}

/// Milliseconds since 1970 as seconds, without the zeros and the times
/// before that stand for never.
fn seconds(milliseconds: i64) -> Option<u64> {
    u64::try_from(milliseconds / 1000).ok().filter(|s| *s > 0)
}

/// The number in `value`, without its fraction, when it is above zero.
/// Nothing else about an instance depends on it, so anything else is just not
/// known.
fn count(value: Option<&serde_json::Value>) -> Option<u64> {
    let value = value?;
    let whole = value.as_u64().or_else(|| value.as_f64().map(|n| n as u64));
    whole.filter(|n| *n > 0)
}

/// A time such as `2024-03-04T05:06:07.123Z` in seconds since 1970.
fn seconds_of_text(text: &str) -> Option<u64> {
    let number = |range: std::ops::Range<usize>| text.get(range)?.parse::<i64>().ok();
    let (y, m, d) = (number(0..4)?, number(5..7)?, number(8..10)?);
    let (h, min, s) = (number(11..13)?, number(14..16)?, number(17..19)?);
    if !(1..=12).contains(&m) || !(1..=31).contains(&d) {
        return None;
    }
    // Days since 1970, counting years from March.
    let (y, m) = if m > 2 { (y, m - 3) } else { (y - 1, m + 9) };
    let days = 365 * y + y / 4 - y / 100 + y / 400 + (153 * m + 2) / 5 + d - 719_469;
    let mut seconds = days * 86400 + h * 3600 + min * 60 + s;
    let zone = text[19..].trim_start_matches(|c: char| c == '.' || c.is_ascii_digit());
    if let Some(sign) = zone.chars().next().filter(|c| matches!(c, '+' | '-')) {
        let digits: String = zone.chars().filter(char::is_ascii_digit).collect();
        let offset = digits.get(..2)?.parse::<i64>().ok()? * 3600
            + digits
                .get(2..4)
                .map_or(Some(0), |m| m.parse::<i64>().ok())?
                * 60;
        seconds -= if sign == '+' { offset } else { -offset };
    }
    // A year or so after 1970 also stands for never.
    u64::try_from(seconds).ok().filter(|s| *s > 86400 * 365)
}

/// The stability that CurseForge gives as a number.
fn channel_of_number(release_type: Option<u64>) -> Channel {
    match release_type {
        Some(2) => Channel::Beta,
        Some(3) => Channel::Alpha,
        _ => Channel::Release,
    }
}

fn channel_of_name(name: Option<&str>) -> Channel {
    match name.map(str::to_ascii_lowercase).as_deref() {
        Some("beta") => Channel::Beta,
        Some("alpha") => Channel::Alpha,
        _ => Channel::Release,
    }
}

/// Take what the arguments and the memory fields of an instance say. The
/// fields win, as they do in the launchers.
fn set_java(instance: &mut Instance, args: Vec<String>, min_mb: Option<u64>, max_mb: Option<u64>) {
    let mut java = Arguments::sort(args);
    let megabytes = |mb: Option<u64>| mb.and_then(|m| u32::try_from(m).ok()).filter(|m| *m > 0);
    java.max_memory_mb = megabytes(max_mb).or(java.max_memory_mb);
    java.min_memory_mb = megabytes(min_mb).or(java.min_memory_mb);
    if !java.left.is_empty() {
        instance
            .not_taken
            .push(NotTaken::Arguments(java.left.clone()));
    }
    instance.java = java;
}

#[cfg(test)]
mod tests;
