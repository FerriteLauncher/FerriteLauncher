//! Where a profile's game directory was found.
//!
//! A profile's settings say where its game directory is meant to be; its
//! folder may have got another name since, in a file manager for example.
//! [`crate::store`] looks for it when it reads a profile and notes the
//! result here. None of this is part of the profile's file.

use std::path::{Path, PathBuf};

/// What the store found out about a profile's game directory.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Folder {
    /// Where it is, when that is not where the settings say.
    pub moved_to: Option<PathBuf>,
    /// Why it is not known which folder it is. Nothing may be read from
    /// or written to the game directory until the user has said.
    pub problem: Option<Box<FolderProblem>>,
}

/// A game directory that was not found, or not for certain.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FolderProblem {
    pub kind: FolderProblemKind,
    /// Where it was the last time.
    pub expected: PathBuf,
    /// Folders it could be.
    pub candidates: Vec<FolderCandidate>,
}

impl FolderProblem {
    /// What is wrong, for the profile named `profile`.
    pub fn message(&self, profile: &str) -> String {
        let expected = self.expected.display();
        match self.kind {
            FolderProblemKind::Missing => {
                format!("the game folder of {profile:?} was not found; it was {expected}")
            }
            FolderProblemKind::Unsure => format!(
                "it is not certain which folder is the game folder of {profile:?}; it was {expected}"
            ),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FolderProblemKind {
    /// No folder is known to be it.
    Missing,
    /// More than one folder could be it: another one stands where it was.
    Unsure,
}

/// A folder that could be a profile's game directory, and what tells it
/// apart from others.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FolderCandidate {
    pub path: PathBuf,
    /// Whether it is the folder the profile used before.
    pub used_before: bool,
    /// Jars in `mods`.
    pub mods: usize,
    /// Worlds in `saves`.
    pub worlds: usize,
}

impl FolderCandidate {
    /// The folder's own name.
    pub fn name(&self) -> String {
        folder_name(&self.path)
    }
}

/// The last part of `path`, or all of it when it has none.
pub(crate) fn folder_name(path: &Path) -> String {
    path.file_name()
        .unwrap_or(path.as_os_str())
        .to_string_lossy()
        .into_owned()
}
