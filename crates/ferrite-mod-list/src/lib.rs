//! Mod lists: the mods of a game directory written down in a format other
//! launchers read, and read back into a profile.
//!
//! A list is a modpack file that holds only references: for each mod,
//! where to download it and the hashes to check it with. No jar file and
//! no overrides go into it, so it stays small and holds nothing that may
//! not be passed on. Two formats are written ([`ListFormat`]):
//!
//! - **Modrinth** (`.mrpack`, `modrinth.index.json`): each mod by its
//!   download URL on Modrinth's CDN with its SHA-1 and SHA-512. Read by
//!   the Modrinth App, Prism Launcher, ATLauncher and others.
//! - **CurseForge** (`.zip`, `manifest.json`): each mod by its CurseForge
//!   project and file id. Read by the CurseForge app, Prism Launcher and
//!   others.
//!
//! Exporting ([`export::plan`]) asks the source which file each jar in
//! the mods folder is, by hash, so a mod added by hand is listed too when
//! the source knows it. A jar the source does not know cannot be named
//! without packing the file itself and is left out
//! ([`export::ExportPlan::left_out`]).
//!
//! Importing ([`import::plan`]) adds the listed mods to an existing
//! profile through the same planning as adding mods by hand: each listed
//! version is checked against the profile's Minecraft version and loader
//! (a fitting version of the same mod is picked when the listed one does
//! not fit), and required dependencies are added. Lists made by other
//! launchers may carry files of their own in overrides; a mod list import
//! does not copy them (importing the file as a modpack does).

pub mod export;
pub mod import;

use std::fmt;
use std::io;
use std::path::{Path, PathBuf};

use ferrite_modpack_import::ImportError;
use ferrite_mods::ModsError;
use ferrite_mods::model::ProviderError;

pub use ferrite_modpack::{PackFormat, PackLoader};
pub use ferrite_modpack_import::Sources;

/// The format of a mod list.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum ListFormat {
    /// A Modrinth `.mrpack`.
    #[default]
    Modrinth,
    /// A CurseForge modpack zip.
    CurseForge,
}

impl ListFormat {
    pub const ALL: [ListFormat; 2] = [ListFormat::Modrinth, ListFormat::CurseForge];

    pub fn name(self) -> &'static str {
        match self {
            ListFormat::Modrinth => "Modrinth",
            ListFormat::CurseForge => "CurseForge",
        }
    }

    pub fn key(self) -> &'static str {
        match self {
            ListFormat::Modrinth => "modrinth",
            ListFormat::CurseForge => "curseforge",
        }
    }

    /// File extension, without the dot.
    pub fn extension(self) -> &'static str {
        match self {
            ListFormat::Modrinth => "mrpack",
            ListFormat::CurseForge => "zip",
        }
    }

    /// `name` with this format's extension, made safe as a file name.
    pub fn file_name(self, name: &str) -> String {
        let mut stem: String = name
            .chars()
            .map(|c| {
                if c.is_control() || r#"/\:*?"<>|"#.contains(c) {
                    '_'
                } else {
                    c
                }
            })
            .collect();
        stem = stem.trim().trim_matches('.').to_owned();
        if stem.is_empty() {
            stem = "mods".to_owned();
        }
        format!("{stem}.{}", self.extension())
    }
}

impl fmt::Display for ListFormat {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.name())
    }
}

impl std::str::FromStr for ListFormat {
    type Err = String;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s.to_ascii_lowercase().as_str() {
            "modrinth" | "mrpack" => Ok(ListFormat::Modrinth),
            "curseforge" | "cf" => Ok(ListFormat::CurseForge),
            _ => Err(format!(
                "unknown mod list format {s:?} (use modrinth or curseforge)"
            )),
        }
    }
}

impl From<PackFormat> for ListFormat {
    fn from(f: PackFormat) -> Self {
        match f {
            PackFormat::Modrinth => ListFormat::Modrinth,
            PackFormat::CurseForge => ListFormat::CurseForge,
        }
    }
}

#[derive(Debug, thiserror::Error)]
pub enum ListError {
    /// The source's error already names the source and what was asked.
    #[error(transparent)]
    Provider(#[from] ProviderError),
    #[error(transparent)]
    Mods(#[from] ModsError),
    #[error(transparent)]
    Read(#[from] ImportError),
    #[error("{}: {error}", path.display())]
    Io {
        path: PathBuf,
        #[source]
        error: io::Error,
    },
    #[error("could not write {}: {message}", path.display())]
    Zip { path: PathBuf, message: String },
    #[error("the mods folder has no mod that can be listed")]
    Empty,
    #[error("cancelled")]
    Cancelled,
}

pub(crate) fn io_err(path: &Path) -> impl FnOnce(io::Error) -> ListError + '_ {
    move |error| ListError::Io {
        path: path.to_owned(),
        error,
    }
}

#[cfg(test)]
mod tests;
