//! Opening a pack's zip and copying its overrides.

use std::collections::BTreeMap;
use std::fs::{self, File};
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};

use crate::cfpack::CfPack;
use crate::mrpack::Mrpack;
use crate::{PackInfo, PackPath, Runs, WrittenFile};
use ferrite_net::download::CancelToken;

use crate::import::{ImportError, Limits, io_err};

/// What the zip holds.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Pack {
    Modrinth(Mrpack),
    CurseForge(CfPack),
}

impl Pack {
    pub fn info(&self) -> &PackInfo {
        match self {
            Pack::Modrinth(p) => &p.info,
            Pack::CurseForge(p) => &p.info,
        }
    }

    /// Folders of the zip copied into the game directory, in order; a
    /// later one replaces files of an earlier one.
    pub fn override_dirs(&self, runs: Runs) -> Vec<String> {
        match self {
            Pack::Modrinth(_) => vec![
                crate::mrpack::OVERRIDES.to_owned(),
                match runs {
                    Runs::Client => crate::mrpack::CLIENT_OVERRIDES.to_owned(),
                    Runs::Server => crate::mrpack::SERVER_OVERRIDES.to_owned(),
                },
            ],
            Pack::CurseForge(p) => vec![p.overrides.clone()],
        }
    }
}

/// An open modpack zip (`.mrpack` or a CurseForge modpack zip).
pub struct PackArchive {
    path: PathBuf,
    zip: zip::ZipArchive<File>,
    pack: Pack,
}

/// One file of the overrides, before it is copied.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OverrideEntry {
    pub path: PackPath,
    pub size: u64,
}

impl PackArchive {
    /// Open the zip at `path` and read its index. Which format it is
    /// follows from the index file it contains, not from its name.
    pub fn open(path: &Path) -> Result<Self, ImportError> {
        let not_a_pack = |message: String| ImportError::NotAPack {
            path: path.to_owned(),
            message,
        };
        let file = File::open(path).map_err(io_err(path))?;
        let mut zip = zip::ZipArchive::new(file).map_err(|e| not_a_pack(e.to_string()))?;
        let pack = if let Some(bytes) = read_entry(&mut zip, crate::mrpack::INDEX_FILE, path)? {
            Pack::Modrinth(crate::mrpack::parse(&bytes)?)
        } else if let Some(bytes) = read_entry(&mut zip, crate::cfpack::MANIFEST_FILE, path)? {
            Pack::CurseForge(crate::cfpack::parse(&bytes)?)
        } else {
            return Err(not_a_pack(format!(
                "it has neither {} (Modrinth) nor {} (CurseForge)",
                crate::mrpack::INDEX_FILE,
                crate::cfpack::MANIFEST_FILE
            )));
        };
        Ok(Self {
            path: path.to_owned(),
            zip,
            pack,
        })
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    pub fn pack(&self) -> &Pack {
        &self.pack
    }

    pub fn info(&self) -> &PackInfo {
        self.pack.info()
    }

    /// The files the overrides folders `dirs` will put into the game directory,
    /// in the order they are copied. Fails on a path that is not a plain
    /// relative path, on symbolic links, and when there are more entries
    /// than `limits` allow.
    pub fn overrides(
        &mut self,
        dirs: &[String],
        limits: &Limits,
    ) -> Result<Vec<OverrideEntry>, ImportError> {
        if self.zip.len() > limits.max_entries {
            return Err(ImportError::TooManyEntries(limits.max_entries));
        }
        let mut out = Vec::new();
        for dir in dirs {
            let prefix = format!("{dir}/");
            for i in 0..self.zip.len() {
                let entry = self
                    .zip
                    .by_index_raw(i)
                    .map_err(|e| zip_err(&self.path, e))?;
                let Some(rest) = entry.name().strip_prefix(&prefix) else {
                    continue;
                };
                if rest.is_empty() || entry.is_dir() {
                    continue;
                }
                if entry.is_symlink() {
                    return Err(ImportError::Symlink(entry.name().to_owned()));
                }
                let path = PackPath::parse(rest)?;
                out.push(OverrideEntry {
                    path,
                    size: entry.size(),
                });
            }
        }
        Ok(out)
    }

    /// The checksums of the files that the overrides folders `dirs` put into
    /// the game directory, each file once.
    pub fn override_sums(
        &mut self,
        dirs: &[String],
        limits: &Limits,
        cancel: &CancelToken,
    ) -> Result<Vec<WrittenFile>, ImportError> {
        self.overrides(dirs, limits)?;
        let mut total: u64 = 0;
        let mut sums: BTreeMap<String, WrittenFile> = BTreeMap::new();
        for dir in dirs {
            let prefix = format!("{dir}/");
            for i in 0..self.zip.len() {
                if cancel.is_cancelled() {
                    return Err(ImportError::Cancelled);
                }
                let mut entry = self.zip.by_index(i).map_err(|e| zip_err(&self.path, e))?;
                let Some(rest) = entry.name().strip_prefix(&prefix) else {
                    continue;
                };
                if rest.is_empty() || entry.is_dir() {
                    continue;
                }
                let path = PackPath::parse(rest)?;
                let budget = limits
                    .max_file_bytes
                    .min(limits.max_total_bytes.saturating_sub(total));
                let mut sum = Sum(sha1_smol::Sha1::new());
                total += copy_limited(&mut entry, &mut sum, budget)
                    .map_err(io_err(&self.path))?
                    .ok_or_else(|| ImportError::TooLarge(format!("{dir}/{path}")))?;
                let sha1 = sum.0.digest().to_string();
                sums.insert(path.key(), WrittenFile { path, sha1 });
            }
        }
        Ok(sums.into_values().collect())
    }

    /// Copy the overrides folders `dirs` into `game_dir`. Returns the paths written.
    /// Sizes are counted as the data is read, so a zip that claims small
    /// sizes cannot write more than `limits` allow.
    pub fn extract_overrides(
        &mut self,
        dirs: &[String],
        game_dir: &Path,
        limits: &Limits,
        cancel: &CancelToken,
        on_file: &dyn Fn(usize, usize),
    ) -> Result<Vec<PackPath>, ImportError> {
        let entries = self.overrides(dirs, limits)?;
        let mut total: u64 = 0;
        let mut written = Vec::new();
        let mut done = 0;
        for dir in dirs {
            let prefix = format!("{dir}/");
            for i in 0..self.zip.len() {
                if cancel.is_cancelled() {
                    return Err(ImportError::Cancelled);
                }
                let mut entry = self.zip.by_index(i).map_err(|e| zip_err(&self.path, e))?;
                let Some(rest) = entry.name().strip_prefix(&prefix) else {
                    continue;
                };
                if rest.is_empty() || entry.is_dir() {
                    continue;
                }
                let path = PackPath::parse(rest)?;
                let dest = path.under(game_dir);
                if let Some(parent) = dest.parent() {
                    fs::create_dir_all(parent).map_err(io_err(parent))?;
                }
                let budget = limits
                    .max_file_bytes
                    .min(limits.max_total_bytes.saturating_sub(total));
                let tmp = part_path(&dest);
                let result = (|| {
                    let mut out = File::create(&tmp).map_err(io_err(&tmp))?;
                    let n = copy_limited(&mut entry, &mut out, budget)
                        .map_err(io_err(&tmp))?
                        .ok_or_else(|| ImportError::TooLarge(format!("{dir}/{path}")))?;
                    out.flush().map_err(io_err(&tmp))?;
                    drop(out);
                    replace(&tmp, &dest)?;
                    Ok::<u64, ImportError>(n)
                })();
                match result {
                    Ok(n) => total += n,
                    Err(e) => {
                        let _ = fs::remove_file(&tmp);
                        return Err(e);
                    }
                }
                written.push(path);
                done += 1;
                on_file(done, entries.len());
            }
        }
        Ok(written)
    }
}

/// What is written is only counted into a checksum.
struct Sum(sha1_smol::Sha1);

impl Write for Sum {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        self.0.update(bytes);
        Ok(bytes.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

fn zip_err(path: &Path, e: zip::result::ZipError) -> ImportError {
    ImportError::NotAPack {
        path: path.to_owned(),
        message: e.to_string(),
    }
}

/// Read a small entry (the index), or `None` when the zip has none.
fn read_entry(
    zip: &mut zip::ZipArchive<File>,
    name: &str,
    path: &Path,
) -> Result<Option<Vec<u8>>, ImportError> {
    let mut entry = match zip.by_name(name) {
        Ok(e) => e,
        Err(zip::result::ZipError::FileNotFound) => return Ok(None),
        Err(e) => return Err(zip_err(path, e)),
    };
    let mut buf = Vec::new();
    match copy_limited(&mut entry, &mut buf, crate::import::MAX_INDEX_BYTES) {
        Ok(Some(_)) => Ok(Some(buf)),
        Ok(None) => Err(ImportError::TooLarge(name.to_owned())),
        Err(e) => Err(ImportError::NotAPack {
            path: path.to_owned(),
            message: format!("cannot read {name}: {e}"),
        }),
    }
}

/// Copy at most `limit` bytes; `None` when there was more.
fn copy_limited(from: &mut dyn Read, to: &mut dyn Write, limit: u64) -> io::Result<Option<u64>> {
    let n = io::copy(&mut from.take(limit), to)?;
    if n == limit {
        let mut probe = [0u8; 1];
        if from.read(&mut probe)? > 0 {
            return Ok(None);
        }
    }
    Ok(Some(n))
}

pub(crate) fn part_path(dest: &Path) -> PathBuf {
    let mut name = dest.file_name().unwrap_or_default().to_os_string();
    name.push(".ferrite-part");
    dest.with_file_name(name)
}

/// Move `tmp` to `dest`, replacing a file there (also on Windows, where a
/// rename does not replace).
pub(crate) fn replace(tmp: &Path, dest: &Path) -> Result<(), ImportError> {
    match fs::symlink_metadata(dest) {
        Ok(m) if m.is_dir() => {
            return Err(ImportError::Io {
                path: dest.to_owned(),
                error: io::Error::new(io::ErrorKind::AlreadyExists, "a directory is in the way"),
            });
        }
        Ok(_) if cfg!(windows) => fs::remove_file(dest).map_err(io_err(dest))?,
        _ => {}
    }
    fs::rename(tmp, dest).map_err(io_err(dest))
}
