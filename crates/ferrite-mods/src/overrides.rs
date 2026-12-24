//! Put a profile's dependency overrides into the mod loader's own
//! override file before a launch, and take out the ones that no longer
//! apply.
//!
//! - Fabric Loader: `config/fabric_loader_dependencies.json` (see
//!   [`fabric`]).
//! - NeoForge: `dependencyOverrides` in `config/fml.toml` (see
//!   [`neoforge`]).
//!
//! [`plan()`] turns the overrides (and, for NeoForge, what the mods
//! declare) into entries for the launching loader's file.
//!
//! The jars in `mods` are never changed. What the launcher wrote is
//! recorded in [`STATE_FILE`] in the game directory, so a later
//! [`sync`] removes exactly those entries again (when the override is
//! deleted, the profile changes loader, or another profile launches in
//! the same directory) and leaves entries the player wrote by hand
//! alone. An entry the player wrote that is identical to one the
//! launcher wrote cannot be told apart and is removed with it.
//!
//! The game directory is writable by the game, so files and folders that
//! turn out to be symbolic links are refused instead of followed.

use std::fs;
use std::io::{self, Write};
use std::path::{Path, PathBuf};

use ferrite_profile::ModLoader;
use ferrite_profile::dep_override::DependencyOverride;
use serde::{Deserialize, Serialize};

pub mod fabric;
pub mod neoforge;
pub mod plan;

pub use plan::{Declared, Plan, plan};

/// What the launcher wrote, relative to the game directory.
pub const STATE_FILE: &str = ".ferrite/dependency-overrides.json";

#[derive(Debug, thiserror::Error)]
pub enum FileError {
    #[error("{file} cannot be edited: {reason}")]
    Invalid { file: &'static str, reason: String },
}

#[derive(Debug, thiserror::Error)]
pub enum SyncError {
    #[error(transparent)]
    File(#[from] FileError),
    #[error("{0} is a symbolic link; refusing to write through it")]
    Symlink(PathBuf),
    #[error("{0} is not a regular file")]
    NotAFile(PathBuf),
    #[error("could not read or write {path}")]
    Io {
        path: PathBuf,
        #[source]
        source: io::Error,
    },
    #[error("{path} is not valid: {source}")]
    State {
        path: PathBuf,
        #[source]
        source: serde_json::Error,
    },
}

type Result<T> = std::result::Result<T, SyncError>;

fn io_err(path: &Path) -> impl FnOnce(io::Error) -> SyncError + '_ {
    move |source| SyncError::Io {
        path: path.to_owned(),
        source,
    }
}

/// The state file: what the launcher wrote into each loader's file.
#[derive(Serialize, Deserialize)]
struct StateFile {
    version: u32,
    #[serde(flatten)]
    plan: Plan,
}

const STATE_VERSION: u32 = 2;

/// The first state files listed overrides (all removals), not entries.
#[derive(Deserialize)]
struct LegacyState {
    #[serde(default)]
    fabric: Vec<DependencyOverride>,
    #[serde(default)]
    neoforge: Vec<DependencyOverride>,
}

impl Plan {
    fn for_loader(&self, loader: ModLoader) -> (Vec<fabric::Entry>, Vec<neoforge::Entry>) {
        match loader {
            ModLoader::Fabric => (self.fabric.clone(), Vec::new()),
            ModLoader::NeoForge => (Vec::new(), self.neoforge.clone()),
        }
    }
}

/// First Fabric Loader version that reads [`fabric::FILE`].
pub const FABRIC_SINCE: &str = "0.12.12";
/// First FancyModLoader major version that reads [`neoforge::TABLE`]
/// (NeoForge for Minecraft 1.21.1).
pub const FML_SINCE_MAJOR: u64 = 4;

/// Whether this loader version reads its override file. `None` when that
/// cannot be told (a NeoForge install whose FancyModLoader version is
/// unknown, or a version that cannot be compared).
pub fn reads_overrides(
    loader: ModLoader,
    loader_version: &str,
    fml_version: Option<&str>,
) -> Option<bool> {
    match loader {
        ModLoader::Fabric => crate::version::is_comparable(loader_version)
            .then(|| crate::version::compare(loader_version, FABRIC_SINCE).is_ge()),
        ModLoader::NeoForge => {
            let major = fml_version?.split('.').next()?.parse::<u64>().ok()?;
            Some(major >= FML_SINCE_MAJOR)
        }
    }
}

/// The loader's override file, relative to the game directory.
pub fn file_for(loader: ModLoader) -> &'static str {
    match loader {
        ModLoader::Fabric => fabric::FILE,
        ModLoader::NeoForge => neoforge::FILE,
    }
}

/// What [`sync`] did.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SyncReport {
    /// Files that were written, relative to the game directory.
    pub written: Vec<&'static str>,
}

/// Make the override files in `game_dir` hold exactly the entries of
/// `plan` for `loader` (see [`plan()`]), and nothing else the launcher
/// wrote earlier for any loader. `loader` is `None` for a game without a
/// mod loader, which removes everything the launcher wrote.
pub fn sync(game_dir: &Path, loader: Option<ModLoader>, plan: &Plan) -> Result<SyncReport> {
    let state_path = game_dir.join(STATE_FILE);
    let old = read_state(game_dir)?;
    let new = match loader {
        Some(l) => {
            let (fabric, neoforge) = plan.for_loader(l);
            Plan { fabric, neoforge }
        }
        None => Plan::default(),
    };
    let mut report = SyncReport::default();
    if old.is_empty() && new.is_empty() {
        return Ok(report);
    }

    for l in ModLoader::ALL {
        let rel = file_for(l);
        let path = game_dir.join(rel);
        let changed = match l {
            ModLoader::Fabric if !(old.fabric.is_empty() && new.fabric.is_empty()) => {
                let text = read_text(game_dir, &path)?;
                fabric::edit(text.as_deref(), &old.fabric, &new.fabric)?
            }
            ModLoader::NeoForge if !(old.neoforge.is_empty() && new.neoforge.is_empty()) => {
                let text = read_text(game_dir, &path)?;
                neoforge::edit(text.as_deref(), &old.neoforge, &new.neoforge)?
            }
            _ => None,
        };
        if let Some(out) = changed {
            write_file(game_dir, &path, out.as_bytes())?;
            report.written.push(rel);
        }
    }

    if new.is_empty() {
        match fs::symlink_metadata(&state_path) {
            Ok(_) => fs::remove_file(&state_path).map_err(io_err(&state_path))?,
            Err(e) if e.kind() == io::ErrorKind::NotFound => {}
            Err(e) => return Err(io_err(&state_path)(e)),
        }
    } else if new != old {
        let file = StateFile {
            version: STATE_VERSION,
            plan: new,
        };
        let bytes = serde_json::to_vec_pretty(&file).expect("state serializes");
        write_file(game_dir, &state_path, &bytes)?;
    }
    Ok(report)
}

/// The entries the launcher last wrote in `game_dir`.
pub fn read_written(game_dir: &Path) -> Result<Plan> {
    read_state(game_dir)
}

fn read_state(game_dir: &Path) -> Result<Plan> {
    let path = &game_dir.join(STATE_FILE);
    let Some(text) = read_text(game_dir, path)? else {
        return Ok(Plan::default());
    };
    let err = |source| SyncError::State {
        path: path.to_owned(),
        source,
    };
    let value: serde_json::Value = serde_json::from_str(&text).map_err(err)?;
    if value.get("version").is_some() {
        let file: StateFile = serde_json::from_value(value).map_err(err)?;
        return Ok(file.plan);
    }
    let legacy: LegacyState = serde_json::from_value(value).map_err(err)?;
    let none = Declared::default();
    let fabric = plan::plan(
        ModLoader::Fabric,
        &legacy.fabric.into_iter().collect(),
        &none,
    );
    let neoforge = plan::plan(
        ModLoader::NeoForge,
        &legacy.neoforge.into_iter().collect(),
        &none,
    );
    Ok(Plan {
        fabric: fabric.fabric,
        neoforge: neoforge.neoforge,
    })
}

/// Fail if any folder between `game_dir` and `path` is a symbolic link.
fn check_parents(game_dir: &Path, path: &Path) -> Result<()> {
    let Ok(rel) = path.strip_prefix(game_dir) else {
        return Ok(());
    };
    let mut dir = game_dir.to_owned();
    let parts: Vec<_> = rel.components().collect();
    for part in &parts[..parts.len().saturating_sub(1)] {
        dir.push(part);
        match fs::symlink_metadata(&dir) {
            Ok(m) if m.file_type().is_symlink() => return Err(SyncError::Symlink(dir)),
            Ok(m) if !m.is_dir() => return Err(SyncError::NotAFile(dir)),
            Ok(_) => {}
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(()),
            Err(e) => return Err(io_err(&dir)(e)),
        }
    }
    Ok(())
}

fn read_text(game_dir: &Path, path: &Path) -> Result<Option<String>> {
    check_parents(game_dir, path)?;
    read_regular(path)
}

/// Read a file that must be a regular file, not following a link.
fn read_regular(path: &Path) -> Result<Option<String>> {
    match fs::symlink_metadata(path) {
        Ok(m) if m.file_type().is_symlink() => Err(SyncError::Symlink(path.to_owned())),
        Ok(m) if !m.is_file() => Err(SyncError::NotAFile(path.to_owned())),
        Ok(_) => fs::read_to_string(path).map(Some).map_err(io_err(path)),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(io_err(path)(e)),
    }
}

/// Write through a new temporary file and a rename, which replaces a
/// link rather than following it.
fn write_file(game_dir: &Path, path: &Path, bytes: &[u8]) -> Result<()> {
    check_parents(game_dir, path)?;
    let dir = path.parent().expect("files live in the game directory");
    fs::create_dir_all(dir).map_err(io_err(dir))?;
    check_parents(game_dir, path)?;
    if let Ok(m) = fs::symlink_metadata(path) {
        if m.file_type().is_symlink() {
            return Err(SyncError::Symlink(path.to_owned()));
        }
    }
    let name = path
        .file_name()
        .expect("files have names")
        .to_string_lossy()
        .into_owned();
    let tmp = dir.join(format!(".{name}.ferrite-part"));
    match fs::remove_file(&tmp) {
        Ok(()) => {}
        Err(e) if e.kind() == io::ErrorKind::NotFound => {}
        Err(e) => return Err(io_err(&tmp)(e)),
    }
    let mut f = fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&tmp)
        .map_err(io_err(&tmp))?;
    f.write_all(bytes).map_err(io_err(&tmp))?;
    f.sync_all().map_err(io_err(&tmp))?;
    drop(f);
    fs::rename(&tmp, path).map_err(io_err(path))
}

#[cfg(test)]
mod tests;
