//! The game's list of multiplayer servers, `servers.dat` in the game
//! directory: the entries of its Multiplayer screen, read and changed
//! without the game.
//!
//! - The file is the game's. It has no copy elsewhere, so what the player
//!   changes in the game shows up here and the other way round. The game
//!   reads it whenever its Multiplayer screen opens and writes it when
//!   something changes there, so edits are best made while it is not
//!   running.
//! - Everything an edit is not about is kept: icons, the answer about a
//!   server's resource pack, values of newer game versions or mods.
//! - Servers the player joined through Direct Connect are in the file too,
//!   marked as hidden. They are not part of the list and stay where they
//!   are.
//! - A file that cannot be read is never written over. The game would show
//!   an empty list and lose the old one at its next change.
//! - The version before a change is kept as `servers.dat_old`, like the
//!   game does.

mod nbt;

use std::fs;
use std::io::{self, Read as _, Write as _};
use std::path::{Path, PathBuf};

use base64::Engine as _;
use base64::alphabet;
use base64::engine::{DecodePaddingMode, GeneralPurpose, GeneralPurposeConfig};
use ferrite_server_address::{Address, AddressError};

pub use nbt::NbtError;
use nbt::{COMPOUND, Compound, Document, Tag};

/// File name of the server list in the game directory.
pub const SERVERS_FILE: &str = "servers.dat";
/// The version before the last change, written by the game and here.
pub const SERVERS_OLD_FILE: &str = "servers.dat_old";
/// Longest server name accepted here (the game shows about 30 characters).
pub const MAX_NAME_LEN: usize = 128;
/// Largest file read. An icon takes some ten kilobytes.
const MAX_FILE_BYTES: u64 = 32 << 20;

const SERVERS: &str = "servers";
const NAME: &str = "name";
const ADDRESS: &str = "ip";
const ICON: &str = "icon";
const HIDDEN: &str = "hidden";
/// What the player answered for the server at an address; it does not
/// carry over to another one.
const ABOUT_THE_ADDRESS: [&str; 3] = [ICON, "acceptTextures", "acceptedCodeOfConduct"];

#[derive(Debug, thiserror::Error)]
pub enum ServerListError {
    #[error("{path}: {error}")]
    Io {
        path: PathBuf,
        #[source]
        error: io::Error,
    },
    #[error("the server list {path} is damaged; the game would show no servers and replace it")]
    Damaged {
        path: PathBuf,
        #[source]
        error: DamageError,
    },
    #[error("the server list {0} is a symbolic link; change the file it points to instead")]
    SymbolicLink(PathBuf),
    /// The file or the entry is not what it was when it was read.
    #[error("the server list was changed by something else meanwhile; look at it again")]
    Changed,
    #[error(transparent)]
    Address(#[from] AddressError),
    #[error("a server name can have at most {MAX_NAME_LEN} characters")]
    NameTooLong,
    #[error("a server name cannot have line breaks or other control characters")]
    NameWithControlCharacters,
    #[error("no server {0:?} in the list")]
    NotFound(String),
    #[error("{0:?} fits more than one server in the list; use its number")]
    Ambiguous(String),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum DamageError {
    #[error(transparent)]
    Nbt(#[from] NbtError),
    #[error("it is larger than {} MiB", MAX_FILE_BYTES >> 20)]
    TooLarge,
    #[error("its servers are not a list of entries")]
    NoList,
}

type Result<T, E = ServerListError> = std::result::Result<T, E>;

fn io_err(path: &Path) -> impl FnOnce(io::Error) -> ServerListError + '_ {
    move |error| ServerListError::Io {
        path: path.to_owned(),
        error,
    }
}

/// One entry of the list.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Server {
    /// As it is in the file, with the game's formatting codes if it has
    /// any (see [`Server::plain_name`]).
    pub name: String,
    /// As it is in the file. It may be no address at all: the game does
    /// not check what it is given.
    pub address: String,
    /// The picture the server sent when the game last asked it (a PNG
    /// file).
    pub icon: Option<Vec<u8>>,
}

impl Server {
    /// The name without formatting codes (`§` and the character after
    /// it), which the game turns into colors.
    pub fn plain_name(&self) -> String {
        let mut out = String::with_capacity(self.name.len());
        let mut chars = self.name.chars();
        while let Some(c) = chars.next() {
            if c == '§' {
                chars.next();
            } else {
                out.push(c);
            }
        }
        out.trim().to_owned()
    }

    fn read(c: &Compound) -> Self {
        Self {
            name: c.text(NAME).unwrap_or_default(),
            address: c.text(ADDRESS).unwrap_or_default(),
            icon: c.text(ICON).as_deref().and_then(decode_icon),
        }
    }

    /// Whether `other` is this entry; the icon changes whenever the game
    /// asks the server.
    fn same_entry(&self, other: &Server) -> bool {
        self.name == other.name && self.address == other.address
    }
}

fn decode_icon(text: &str) -> Option<Vec<u8>> {
    const LENIENT: GeneralPurpose = GeneralPurpose::new(
        &alphabet::STANDARD,
        GeneralPurposeConfig::new().with_decode_padding_mode(DecodePaddingMode::Indifferent),
    );
    // Old versions wrapped the text into lines.
    let text: String = text.split_ascii_whitespace().collect();
    let bytes = LENIENT.decode(text).ok()?;
    bytes.starts_with(b"\x89PNG\r\n\x1a\n").then_some(bytes)
}

/// The name to store for what the user typed: trimmed, and the address
/// when it is empty.
fn checked_name(name: &str, address: &str) -> Result<String> {
    let name = name.trim();
    if name.chars().count() > MAX_NAME_LEN {
        return Err(ServerListError::NameTooLong);
    }
    if name.chars().any(char::is_control) {
        return Err(ServerListError::NameWithControlCharacters);
    }
    Ok(if name.is_empty() { address } else { name }.to_owned())
}

fn checked_address(address: &str) -> Result<String> {
    let address = address.trim();
    address.parse::<Address>()?;
    Ok(address.to_owned())
}

/// The server list of one game directory. Changes are in memory until
/// [`ServerList::save`].
#[derive(Debug, Clone)]
pub struct ServerList {
    path: PathBuf,
    /// The file as it was read; `None` when there was none.
    read: Option<Vec<u8>>,
    doc: Document,
}

impl ServerList {
    /// Read the list of `game_dir`; a missing file reads as an empty list.
    pub fn load(game_dir: &Path) -> Result<Self> {
        let path = game_dir.join(SERVERS_FILE);
        let read = read_file(&path)?;
        let doc = match &read {
            None => Document::default(),
            Some(bytes) => {
                let doc = Document::parse(bytes).map_err(|e| damaged(&path, e.into()))?;
                match doc.root.get(SERVERS) {
                    None => {}
                    Some(Tag::List { kind, items }) if *kind == COMPOUND || items.is_empty() => {}
                    Some(_) => return Err(damaged(&path, DamageError::NoList)),
                }
                doc
            }
        };
        Ok(Self { path, read, doc })
    }

    fn items(&self) -> &[Tag] {
        match self.doc.root.get(SERVERS) {
            Some(Tag::List { items, .. }) => items,
            _ => &[],
        }
    }

    fn items_mut(&mut self) -> &mut Vec<Tag> {
        if !matches!(self.doc.root.get(SERVERS), Some(Tag::List { kind, .. }) if *kind == COMPOUND)
        {
            // Missing, or empty with no type for its items.
            self.doc.root.set(
                SERVERS,
                Tag::List {
                    kind: COMPOUND,
                    items: Vec::new(),
                },
            );
        }
        match self.doc.root.get_mut(SERVERS) {
            Some(Tag::List { items, .. }) => items,
            _ => unreachable!("the list was just made sure of"),
        }
    }

    /// Where the entries of the list are among all entries.
    fn slots(&self) -> Vec<usize> {
        self.items()
            .iter()
            .enumerate()
            .filter(|(_, t)| matches!(t, Tag::Compound(c) if !is_hidden(c)))
            .map(|(i, _)| i)
            .collect()
    }

    fn slot(&self, index: usize) -> Result<usize> {
        self.slots()
            .get(index)
            .copied()
            .ok_or(ServerListError::Changed)
    }

    fn entry_mut(&mut self, slot: usize) -> &mut Compound {
        match &mut self.items_mut()[slot] {
            Tag::Compound(c) => c,
            _ => unreachable!("slots are groups of values"),
        }
    }

    /// The entries, in the game's order.
    pub fn servers(&self) -> Vec<Server> {
        self.items()
            .iter()
            .filter_map(|t| match t {
                Tag::Compound(c) if !is_hidden(c) => Some(Server::read(c)),
                _ => None,
            })
            .collect()
    }

    /// The position of `server`, which was at `index` when it was shown.
    /// Fails when another entry is there now, so that an edit never hits
    /// the wrong one.
    pub fn still_at(&self, index: usize, server: &Server) -> Result<usize> {
        match self.servers().get(index) {
            Some(s) if s.same_entry(server) => Ok(index),
            _ => Err(ServerListError::Changed),
        }
    }

    /// The position of the entry `text` means: its address, its name
    /// (without formatting codes, in any case) or its number, counted
    /// from 1.
    pub fn find(&self, text: &str) -> Result<usize> {
        let servers = self.servers();
        let text = text.trim();
        let fits = |test: &dyn Fn(&Server) -> bool| -> Option<Result<usize>> {
            let mut hits = servers.iter().enumerate().filter(|(_, s)| test(s));
            let (first, _) = hits.next()?;
            Some(match hits.next() {
                None => Ok(first),
                Some(_) => Err(ServerListError::Ambiguous(text.to_owned())),
            })
        };
        let lower = text.to_lowercase();
        fits(&|s| s.address.eq_ignore_ascii_case(text))
            .or_else(|| fits(&|s| s.name == text))
            .or_else(|| fits(&|s| s.plain_name().to_lowercase() == lower))
            .or_else(|| {
                let n: usize = text.parse().ok()?;
                (1..=servers.len()).contains(&n).then(|| Ok(n - 1))
            })
            .unwrap_or_else(|| Err(ServerListError::NotFound(text.to_owned())))
    }

    /// Add a server at the end of the list and return its position. An
    /// empty name becomes the address. A server at this address that was
    /// joined through Direct Connect moves into the list, as it does when
    /// it is added in the game.
    pub fn add(&mut self, name: &str, address: &str) -> Result<usize> {
        let address = checked_address(address)?;
        let name = checked_name(name, &address)?;
        let slots = self.slots();
        let items = self.items_mut();
        let known = items.iter().position(|t| {
            matches!(t, Tag::Compound(c) if is_hidden(c) && c.text(ADDRESS).as_deref() == Some(&*address))
        });
        // The game writes the list first, then the hidden entries.
        let mut at = slots.last().map_or(0, |last| last + 1);
        let mut entry = match known {
            None => Compound::default(),
            Some(i) => {
                if i < at {
                    at -= 1;
                }
                match items.remove(i) {
                    Tag::Compound(c) => c,
                    _ => unreachable!("only groups of values were looked at"),
                }
            }
        };
        entry.set_text(NAME, &name);
        entry.set_text(ADDRESS, &address);
        entry.remove(HIDDEN);
        items.insert(at, Tag::Compound(entry));
        Ok(slots.len())
    }

    /// Give the entry at `index` another name and address. With another
    /// address, the icon and what the player answered for the old server
    /// go.
    pub fn edit(&mut self, index: usize, name: &str, address: &str) -> Result<()> {
        let slot = self.slot(index)?;
        let entry = self.entry_mut(slot);
        let old = entry.text(ADDRESS).unwrap_or_default();
        // An address the game was given and Ferrite would refuse stays
        // possible while only the name changes.
        let address = if address.trim() == old.trim() {
            old.clone()
        } else {
            checked_address(address)?
        };
        let name = checked_name(name, &address)?;
        if address != old {
            for key in ABOUT_THE_ADDRESS {
                entry.remove(key);
            }
            entry.set_text(ADDRESS, &address);
        }
        if entry.text(NAME).as_deref() != Some(&*name) {
            entry.set_text(NAME, &name);
        }
        Ok(())
    }

    /// Take the entry at `index` out and return it.
    pub fn remove(&mut self, index: usize) -> Result<Server> {
        let slot = self.slot(index)?;
        let removed = Server::read(self.entry_mut(slot));
        self.items_mut().remove(slot);
        Ok(removed)
    }

    /// Move the entry at `from` to the position `to`; those between them
    /// make room.
    pub fn move_to(&mut self, from: usize, to: usize) -> Result<()> {
        let slots = self.slots();
        if from >= slots.len() || to >= slots.len() {
            return Err(ServerListError::Changed);
        }
        let items = self.items_mut();
        // One swap at a time, through the slots of the list only, so the
        // hidden entries stay where they are.
        let mut at = from;
        while at != to {
            let next = if to > at { at + 1 } else { at - 1 };
            items.swap(slots[at], slots[next]);
            at = next;
        }
        Ok(())
    }

    /// Write the list if it changed, keeping the version before as
    /// [`SERVERS_OLD_FILE`]. Fails with [`ServerListError::Changed`] when
    /// the file is no longer the one that was read.
    pub fn save(&mut self) -> Result<()> {
        let bytes = self.doc.to_bytes();
        if self.read.as_ref() == Some(&bytes) {
            return Ok(());
        }
        if read_file(&self.path)? != self.read {
            return Err(ServerListError::Changed);
        }
        if let Some(dir) = self.path.parent() {
            fs::create_dir_all(dir).map_err(io_err(dir))?;
        }
        if let Some(old) = &self.read {
            replace(&self.path.with_file_name(SERVERS_OLD_FILE), old)?;
        }
        replace(&self.path, &bytes)?;
        self.read = Some(bytes);
        Ok(())
    }
}

/// The marker of entries that only Direct Connect made.
fn is_hidden(c: &Compound) -> bool {
    matches!(c.get(HIDDEN), Some(Tag::Byte(b)) if *b != 0)
}

fn damaged(path: &Path, error: DamageError) -> ServerListError {
    ServerListError::Damaged {
        path: path.to_owned(),
        error,
    }
}

fn read_file(path: &Path) -> Result<Option<Vec<u8>>> {
    match fs::symlink_metadata(path) {
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(io_err(path)(e)),
        // Writing would replace the link, not the file behind it. A game
        // in a sandbox could also point it at a file outside.
        Ok(m) if m.is_symlink() => return Err(ServerListError::SymbolicLink(path.to_owned())),
        Ok(_) => {}
    }
    let mut bytes = Vec::new();
    fs::File::open(path)
        .and_then(|f| f.take(MAX_FILE_BYTES + 1).read_to_end(&mut bytes))
        .map_err(io_err(path))?;
    if bytes.len() as u64 > MAX_FILE_BYTES {
        return Err(damaged(path, DamageError::TooLarge));
    }
    Ok(Some(bytes))
}

/// Put `bytes` at `path` in one step, through a new file next to it. The
/// game can write in this directory, so whatever has the name of the new
/// file is removed first, not written through.
fn replace(path: &Path, bytes: &[u8]) -> Result<()> {
    let mut tmp = path.as_os_str().to_owned();
    tmp.push(".ferrite-tmp");
    let tmp = PathBuf::from(tmp);
    match fs::remove_file(&tmp) {
        Err(e) if e.kind() != io::ErrorKind::NotFound => return Err(io_err(&tmp)(e)),
        _ => {}
    }
    fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&tmp)
        .and_then(|mut f| f.write_all(bytes))
        .and_then(|()| fs::rename(&tmp, path))
        .map_err(|e| {
            let _ = fs::remove_file(&tmp);
            io_err(path)(e)
        })
}

#[cfg(test)]
mod tests;
