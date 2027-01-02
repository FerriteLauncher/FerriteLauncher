//! What is known of a mod project.

use std::collections::BTreeMap;
use std::path::PathBuf;

use serde::{Deserialize, Serialize};

use crate::{JarPattern, ProjectError, Result};

/// What the user says about a project.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProjectSettings {
    /// Where the command runs.
    pub folder: PathBuf,
    /// The command line that builds the mod.
    pub command: String,
    /// Where the jar is then, in the folder (see [`JarPattern`]).
    pub jar: String,
    /// Build it before the game starts when git says that it changed.
    #[serde(default = "yes")]
    pub auto_build: bool,
}

fn yes() -> bool {
    true
}

impl ProjectSettings {
    /// The same with what was typed cleaned up, if it can be used.
    pub fn checked(mut self) -> Result<Self> {
        self.command = self.command.trim().to_owned();
        if self.command.is_empty() {
            return Err(ProjectError::NoCommand);
        }
        if self.command.chars().any(|c| c.is_control() && c != '\t') {
            return Err(ProjectError::CommandLines);
        }
        if !self.folder.is_absolute() {
            return Err(ProjectError::NotAbsolute(self.folder));
        }
        if !self.folder.is_dir() {
            return Err(ProjectError::NoFolder(self.folder));
        }
        self.jar = JarPattern::parse_in(&self.folder, &self.jar)?.to_string();
        Ok(self)
    }
}

/// The last build that made a jar.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Built {
    /// Unix seconds.
    pub at: u64,
    /// The trees of git that the source had: building these again makes
    /// nothing new. Empty without git.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub source: Vec<String>,
    /// Lowercase hex SHA-1 of the jar.
    pub sha1: String,
    /// What the jar says its mod is.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub version: Option<String>,
}

/// A project whose mod is in a profile.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ModProject {
    /// Made from the name of the folder; it never changes.
    pub id: String,
    #[serde(flatten)]
    pub settings: ProjectSettings,
    /// The name of its jar in the mods folder while the mod is on.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub file: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub built: Option<Built>,
    /// Unix seconds of a build since then that failed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub failed_at: Option<u64>,
    /// Fields written by a newer launcher, kept as they are.
    #[serde(flatten)]
    pub extra: BTreeMap<String, serde_json::Value>,
}

impl ModProject {
    /// The name of the mod, or of the folder until it was built.
    pub fn title(&self) -> String {
        let built = self.built.as_ref().and_then(|b| b.title.clone());
        built.unwrap_or_else(|| self.folder_name())
    }

    pub fn version(&self) -> Option<&str> {
        self.built.as_ref()?.version.as_deref()
    }

    pub(crate) fn folder_name(&self) -> String {
        folder_name(&self.settings)
    }

    /// Whether `key` names this project: its id, the name of its mod or
    /// folder, or its jar.
    pub fn matches(&self, key: &str) -> bool {
        let same = |name: &str| name.eq_ignore_ascii_case(key);
        self.id == key
            || same(&self.title())
            || same(&self.folder_name())
            || self.file.as_deref().is_some_and(same)
    }
}

pub(crate) fn folder_name(settings: &ProjectSettings) -> String {
    let name = settings.folder.file_name();
    name.unwrap_or(settings.folder.as_os_str())
        .to_string_lossy()
        .into_owned()
}
