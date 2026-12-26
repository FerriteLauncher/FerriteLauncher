//! The files of a folder or of a zip file, listed, read and copied the same
//! way. People have a world or a pack as either, and a zip often has all of
//! it one folder down.
//!
//! Such files come from anywhere, so a [`Tree`] trusts nothing in them. A
//! name in a zip that leads elsewhere, and a link, end a copy before it
//! begins. No file gets longer than the zip says, so [`Tree::bytes`] is known
//! to be the most that a copy writes.

use std::fs::{self, File, FileTimes};
use std::io::{self, Read, Write as _};
use std::path::{Path, PathBuf};

use zip::ZipArchive;
use zip::result::ZipError;
use zip::write::SimpleFileOptions;

/// Most files and folders in a tree.
const MAX_ENTRIES: usize = 1_000_000;
/// How many of a folder are looked at to see what it is.
const MAX_LOOKED_AT: usize = 20_000;
const BUFFER_BYTES: usize = 1 << 20;

#[derive(Debug, thiserror::Error)]
pub enum TreeError {
    #[error("cancelled")]
    Cancelled,
    #[error("{path} cannot be read: {source}")]
    Read {
        path: PathBuf,
        #[source]
        source: io::Error,
    },
    #[error("{path} cannot be written: {source}")]
    Write {
        path: PathBuf,
        #[source]
        source: io::Error,
    },
    #[error("{path} cannot be read as a zip file: {message}")]
    Zip { path: PathBuf, message: String },
    #[error("it has no file {0}")]
    Missing(String),
    #[error("its file {0} has a name that leads elsewhere")]
    UnsafeName(String),
    #[error("{0} in it is a link, and Ferrite does not follow links")]
    Link(String),
    #[error("its file {0} is larger than it says")]
    Longer(String),
    #[error("it has more than {MAX_ENTRIES} files")]
    TooMany,
}

type Result<T> = std::result::Result<T, TreeError>;

/// How far a copy is.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Progress {
    pub files: u64,
    pub total_files: u64,
    pub bytes: u64,
    pub total_bytes: u64,
}

/// Told how far a copy is; the copy ends when it answers `false`.
pub type Step<'a> = &'a dyn Fn(Progress) -> bool;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Kind {
    File,
    Folder,
    Link,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct Entry {
    /// Its path from the root of the tree, with `/` between the parts.
    name: String,
    kind: Kind,
    size: u64,
    /// Its place in the zip.
    index: usize,
}

/// What is in a folder, or in a folder of a zip file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Tree {
    /// The zip file, or the folder itself.
    path: PathBuf,
    is_zip: bool,
    entries: Vec<Entry>,
}

impl Tree {
    /// All that is in the folder or zip file `path`.
    pub fn read(path: &Path) -> Result<Self> {
        match path.is_dir() {
            true => Self::of_folder(path, usize::MAX, MAX_ENTRIES),
            false => Self::of_zip(path),
        }
    }

    /// The same, but of a folder only what is at most `depth` folders down:
    /// it may be somebody's whole disk. Enough to see what it is.
    pub fn look(path: &Path, depth: usize) -> Result<Self> {
        match path.is_dir() {
            true => match Self::of_folder(path, depth, MAX_LOOKED_AT) {
                Err(TreeError::TooMany) => Self::of_folder(path, 0, MAX_ENTRIES),
                other => other,
            },
            false => Self::of_zip(path),
        }
    }

    fn of_folder(path: &Path, depth: usize, most: usize) -> Result<Self> {
        let mut entries = Vec::new();
        let mut open = vec![(path.to_owned(), String::new(), 0)];
        while let Some((dir, prefix, level)) = open.pop() {
            let read = |source| TreeError::Read {
                path: dir.clone(),
                source,
            };
            let mut inside = Vec::new();
            for entry in fs::read_dir(&dir).map_err(read)? {
                let entry = entry.map_err(read)?;
                let name = entry.file_name();
                let name = name.to_str().ok_or_else(|| {
                    TreeError::UnsafeName(entry.path().to_string_lossy().into_owned())
                })?;
                // Not `metadata`, which on some systems follows a link.
                let meta = fs::symlink_metadata(entry.path()).map_err(read)?;
                let kind = match meta.file_type() {
                    t if t.is_dir() => Kind::Folder,
                    t if t.is_file() => Kind::File,
                    _ => Kind::Link,
                };
                let name = format!("{prefix}{name}");
                if kind == Kind::Folder && level < depth {
                    inside.push((entry.path(), format!("{name}/"), level + 1));
                }
                entries.push(Entry {
                    name,
                    kind,
                    size: if kind == Kind::File { meta.len() } else { 0 },
                    index: 0,
                });
                if entries.len() > most {
                    return Err(TreeError::TooMany);
                }
            }
            open.append(&mut inside);
        }
        entries.sort_by(|a, b| a.name.cmp(&b.name));
        Ok(Self {
            path: path.to_owned(),
            is_zip: false,
            entries,
        })
    }

    fn of_zip(path: &Path) -> Result<Self> {
        let mut zip = open_zip(path)?;
        if zip.len() > MAX_ENTRIES {
            return Err(TreeError::TooMany);
        }
        let mut entries = Vec::with_capacity(zip.len());
        for index in 0..zip.len() {
            let entry = zip.by_index_raw(index).map_err(|e| zip_error(path, e))?;
            // Some Windows programs write these.
            let name = entry.name().replace('\\', "/");
            let kind = match name.ends_with('/') {
                _ if entry.is_symlink() => Kind::Link,
                true => Kind::Folder,
                false => Kind::File,
            };
            let name = name.strip_suffix('/').unwrap_or(&name);
            // The whole of it, which some zips list too.
            if matches!(name, "" | ".") && kind == Kind::Folder {
                continue;
            }
            entries.push(Entry {
                name: name.to_owned(),
                kind,
                size: entry.size(),
                index,
            });
        }
        Ok(Self {
            path: path.to_owned(),
            is_zip: true,
            entries,
        })
    }

    /// The zip file or folder it was read from.
    pub fn path(&self) -> &Path {
        &self.path
    }

    pub fn is_zip(&self) -> bool {
        self.is_zip
    }

    /// The files, by their paths with `/` between the parts.
    pub fn files(&self) -> impl Iterator<Item = &str> {
        self.of_kind(Kind::File).map(|e| e.name.as_str())
    }

    fn of_kind(&self, kind: Kind) -> impl Iterator<Item = &Entry> {
        self.entries.iter().filter(move |e| e.kind == kind)
    }

    pub fn has_file(&self, name: &str) -> bool {
        self.files().any(|f| f == name)
    }

    /// Whether there is a folder `name`, with something in it.
    pub fn has_folder(&self, name: &str) -> bool {
        self.entries.iter().any(|e| {
            let rest = e.name.strip_prefix(name);
            rest.is_some_and(|rest| rest.starts_with('/'))
        })
    }

    /// How much its files hold.
    pub fn bytes(&self) -> u64 {
        let sizes = self.of_kind(Kind::File).map(|e| e.size);
        sizes.fold(0, u64::saturating_add)
    }

    /// What is in its folder `name`; all of it when that is empty. Of a
    /// folder that was only looked at, everything is read now.
    pub fn sub(&self, name: &str) -> Result<Self> {
        if !self.is_zip {
            return Self::read(&self.path.join(name));
        }
        let mut sub = self.clone();
        if !name.is_empty() {
            let prefix = format!("{name}/");
            sub.entries
                .retain_mut(|e| match e.name.strip_prefix(&prefix) {
                    Some(rest) => {
                        e.name = rest.to_owned();
                        true
                    }
                    None => false,
                });
        }
        Ok(sub)
    }

    /// The same without what `keep` answers `false` to.
    pub fn only(mut self, keep: impl Fn(&str) -> bool) -> Self {
        self.entries.retain(|e| keep(&e.name));
        self
    }

    /// What the file `name` holds, unless it is more than `limit`.
    pub fn read_file(&self, name: &str, limit: u64) -> Result<Vec<u8>> {
        let entry = self.of_kind(Kind::File).find(|e| e.name == name);
        let entry = entry.ok_or_else(|| TreeError::Missing(name.to_owned()))?;
        if entry.size > limit {
            return Err(TreeError::Longer(name.to_owned()));
        }
        let mut zip = self.is_zip.then(|| open_zip(&self.path)).transpose()?;
        let mut bytes = Vec::new();
        let mut from = self.open(entry, zip.as_mut())?.0.take(limit + 1);
        from.read_to_end(&mut bytes)
            .map_err(|e| self.read_error(entry, e))?;
        if bytes.len() as u64 > limit {
            return Err(TreeError::Longer(name.to_owned()));
        }
        Ok(bytes)
    }

    /// Put everything into the folder `dest`, which is made. When it fails,
    /// what is in `dest` is to be deleted. The files that `last` names come
    /// at the end.
    pub fn copy_to(&self, dest: &Path, last: &[&str], step: Step<'_>) -> Result<()> {
        self.check()?;
        let write = |path: &Path| {
            let path = path.to_owned();
            move |source| TreeError::Write { path, source }
        };
        fs::create_dir_all(dest).map_err(write(dest))?;
        for folder in self.of_kind(Kind::Folder) {
            let path = under(dest, &folder.name);
            fs::create_dir_all(&path).map_err(write(&path))?;
        }
        let is_last = |e: &&Entry| last.contains(&e.name.as_str());
        let first = self.of_kind(Kind::File).filter(|e| !is_last(e));
        let files = first.chain(self.of_kind(Kind::File).filter(is_last));
        self.each(files, step, |entry, from, times| {
            let path = under(dest, &entry.name);
            // A zip need not list its folders.
            let parent = path.parent().expect("it is in `dest`");
            fs::create_dir_all(parent).map_err(write(parent))?;
            // Never over a file, such as one whose name differs in its case.
            let mut to = File::create_new(&path).map_err(write(&path))?;
            from(&mut |bytes| to.write_all(bytes).map_err(write(&path)))?;
            if let Some(times) = times {
                // Some mods, and people, go by the times of files.
                let _ = to.set_times(times);
            }
            Ok(())
        })
    }

    /// Put everything into a new zip file `dest`. When it fails, `dest` is to
    /// be deleted.
    pub fn zip_to(&self, dest: &Path, step: Step<'_>) -> Result<()> {
        self.check()?;
        let write = |source| TreeError::Write {
            path: dest.to_owned(),
            source,
        };
        let file = File::create_new(dest).map_err(write)?;
        let mut zip = zip::ZipWriter::new(io::BufWriter::new(file));
        self.each(self.of_kind(Kind::File), step, |entry, from, _| {
            let options = SimpleFileOptions::default().large_file(entry.size > u32::MAX.into());
            zip.start_file(entry.name.as_str(), options)
                .map_err(|e| zip_error(dest, e))?;
            from(&mut |bytes| zip.write_all(bytes).map_err(write))
        })?;
        let file = zip.finish().map_err(|e| zip_error(dest, e))?;
        file.into_inner().map_err(|e| write(e.into_error()))?;
        Ok(())
    }

    /// Hand each of `files` to `put`, with what gives its bytes and its times.
    fn each<'a>(
        &'a self,
        files: impl Iterator<Item = &'a Entry>,
        step: Step<'_>,
        mut put: impl FnMut(&Entry, Pour<'_>, Option<FileTimes>) -> Result<()>,
    ) -> Result<()> {
        let mut zip = self.is_zip.then(|| open_zip(&self.path)).transpose()?;
        let mut buffer = vec![0; BUFFER_BYTES];
        let mut progress = Progress {
            total_files: self.files().count() as u64,
            total_bytes: self.bytes(),
            ..Progress::default()
        };
        let tell = |progress| match step(progress) {
            true => Ok(()),
            false => Err(TreeError::Cancelled),
        };
        tell(progress)?;
        for entry in files {
            let (mut from, times) = self.open(entry, zip.as_mut())?;
            let mut left = entry.size;
            let mut pour = |to: &mut dyn FnMut(&[u8]) -> Result<()>| {
                loop {
                    let n = match from.read(&mut buffer) {
                        Ok(0) => return Ok(()),
                        Ok(n) => n,
                        Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
                        Err(e) => return Err(self.read_error(entry, e)),
                    };
                    left = (left.checked_sub(n as u64))
                        .ok_or_else(|| TreeError::Longer(entry.name.clone()))?;
                    to(&buffer[..n])?;
                    progress.bytes += n as u64;
                    tell(progress)?;
                }
            };
            put(entry, &mut pour, times)?;
            progress.files += 1;
            tell(progress)?;
        }
        Ok(())
    }

    /// The file `entry`, and its times when they are known.
    fn open<'a>(
        &self,
        entry: &Entry,
        zip: Option<&'a mut ZipArchive<File>>,
    ) -> Result<(Box<dyn Read + 'a>, Option<FileTimes>)> {
        if let Some(zip) = zip {
            let file = zip.by_index(entry.index);
            return Ok((Box::new(file.map_err(|e| zip_error(&self.path, e))?), None));
        }
        let file = File::open(under(&self.path, &entry.name));
        let file = file.map_err(|e| self.read_error(entry, e))?;
        let modified = file.metadata().and_then(|m| m.modified()).ok();
        let times = modified.map(|t| FileTimes::new().set_modified(t));
        Ok((Box::new(file), times))
    }

    fn read_error(&self, entry: &Entry, source: io::Error) -> TreeError {
        TreeError::Read {
            path: self.path.join(&entry.name),
            source,
        }
    }

    /// Fails when something in it may not be copied.
    fn check(&self) -> Result<()> {
        for entry in &self.entries {
            if entry.kind == Kind::Link {
                return Err(TreeError::Link(entry.name.clone()));
            }
            // The names in a folder are ones that this system has.
            if self.is_zip && !is_safe(&entry.name, cfg!(windows)) {
                return Err(TreeError::UnsafeName(entry.name.clone()));
            }
        }
        Ok(())
    }
}

/// Gives the bytes of a file, a part at a time.
type Pour<'a> = &'a mut dyn FnMut(&mut dyn FnMut(&[u8]) -> Result<()>) -> Result<()>;

fn open_zip(path: &Path) -> Result<ZipArchive<File>> {
    let file = File::open(path).map_err(|source| TreeError::Read {
        path: path.to_owned(),
        source,
    })?;
    ZipArchive::new(file).map_err(|e| zip_error(path, e))
}

fn zip_error(path: &Path, e: ZipError) -> TreeError {
    match e {
        ZipError::Io(source) => TreeError::Read {
            path: path.to_owned(),
            source,
        },
        e => TreeError::Zip {
            path: path.to_owned(),
            message: e.to_string(),
        },
    }
}

fn under(base: &Path, name: &str) -> PathBuf {
    let mut path = base.to_owned();
    path.extend(name.split('/'));
    path
}

/// Whether the path `name` stays inside the folder it is put into, and
/// Windows, if it is `on_windows`, takes it as it is.
fn is_safe(name: &str, on_windows: bool) -> bool {
    name.split('/').all(|part| {
        let is_plain = !matches!(part, "" | "." | "..") && !part.contains('\0');
        is_plain && (!on_windows || is_windows_name(part))
    })
}

/// Whether Windows can have a file or folder with this name.
pub fn is_windows_name(name: &str) -> bool {
    const DEVICES: [&str; 4] = ["con", "prn", "aux", "nul"];
    let has_bad = |c: char| c.is_control() || r#"\/:*?"<>|"#.contains(c);
    let lower = name.to_ascii_lowercase();
    let stem = lower.split('.').next().unwrap_or_default().trim_end();
    let number = stem.strip_prefix("com").or(stem.strip_prefix("lpt"));
    let is_port = number.is_some_and(|n| {
        let mut chars = n.chars();
        chars.next().is_some_and(|c| "123456789¹²³".contains(c)) && chars.next().is_none()
    });
    let is_device = DEVICES.contains(&stem) || is_port;
    !name.is_empty() && !name.ends_with([' ', '.']) && !name.contains(has_bad) && !is_device
}

#[cfg(test)]
mod tests;
