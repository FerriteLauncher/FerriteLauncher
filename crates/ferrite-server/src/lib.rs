//! The dedicated server of a profile.
//!
//! A profile with a [`ServerSetting`] has a server directory of its own
//! (`<root>/servers/<profile id>`): the server's world, its
//! `server.properties` and `eula.txt`, and its `mods` folder. This crate
//! knows what goes into that directory:
//!
//! - [`install`]: the server files for vanilla Minecraft (Mojang's
//!   server jar), Fabric (its server libraries and the vanilla jar) and
//!   NeoForge (its installer run with `--installServer`), and the record
//!   of what was installed ([`ServerRecord`], `ferrite-server.json`).
//! - [`mods`]: which of the profile's mods the server shares (the ones
//!   that work on a server, minus those the user left out, plus those the
//!   user kept), copying them into the server's `mods` folder and taking
//!   out the ones no longer shared. Mods added to the server alone are
//!   recorded in the server directory's own `.ferrite/mods.json` by
//!   `ferrite-mods`, which sees the shared jars as files it must not
//!   touch.
//! - [`eula`]: whether the user agreed to the Minecraft EULA. Ferrite
//!   never agrees for the user: [`eula::accept`] is only called when the
//!   user agreed in the launcher.
//! - [`properties`]: reading and changing `server.properties` lines,
//!   keeping every other line.
//! - [`command`]: the command line that starts the server.
//! - [`SERVER_GITIGNORE`]: what the server's own git history leaves out
//!   (the history itself is run by `ferrite-launcher`).
//!
//! Downloads and running Java are left to the caller (`ferrite-launcher`);
//! this crate plans them and works on the files.

use std::collections::BTreeMap;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

pub use ferrite_profile::{ModLoader, ServerSetting, shared_mod_key};
use serde::{Deserialize, Serialize};

pub mod eula;
pub mod install;
pub mod mods;
pub mod properties;

/// File name of the server record inside the server directory.
pub const RECORD_FILE: &str = "ferrite-server.json";
/// File name of Mojang's server jar inside the server directory.
pub const SERVER_JAR: &str = "server.jar";
/// Argument that keeps the server from opening its own window.
pub const NOGUI: &str = "nogui";
/// Version of the record format written by this crate.
pub const SCHEMA_VERSION: u32 = 1;
/// File in the server directory that holds the profile's server setting,
/// written before each commit of the server's history. Ferrite only
/// writes it; it never reads it back.
pub const SETTING_SNAPSHOT_FILE: &str = ".ferrite/server-setting.json";

/// `.gitignore` written into a server directory that has none when its
/// history is turned on. It leaves out files that change on every start,
/// and the server jar and libraries the install downloads again (what
/// was installed is in [`RECORD_FILE`], which is kept). The world, the
/// settings, the player lists and the mods are kept.
pub const SERVER_GITIGNORE: &str = "\
# Written by Ferrite when git history was turned on for this server.
# Files that change on every start, and files the install downloads again.
/logs/
/crash-reports/
/debug/
/libraries/
/versions/
/server.jar
/.fabric/
/.mixin.out/
/.cache/
/usercache.json
/usernamecache.json
*.jar.log
session.lock
*.tmp
*.ferrite-part
.DS_Store
Thumbs.db
";

#[derive(Debug, thiserror::Error)]
pub enum ServerError {
    #[error("Minecraft {0} has no server download")]
    NoServerDownload(String),
    #[error("the server is not installed yet")]
    NotInstalled,
    #[error("invalid server record {path}: {message}")]
    BadRecord { path: PathBuf, message: String },
    #[error("server record format {0} is newer than this launcher supports ({SCHEMA_VERSION})")]
    UnsupportedSchema(u32),
    #[error("Fabric server profile: {0}")]
    FabricProfile(String),
    #[error("the NeoForge installer did not finish: {0}")]
    InstallerFailed(String),
    #[error("the NeoForge installer left no {0}")]
    NoArgsFile(String),
    #[error("library list: {0}")]
    Libraries(#[from] ferrite_install::libraries::LibraryError),
    #[error("{path} is a symbolic link; the server directory must not lead elsewhere")]
    Symlink { path: PathBuf },
    #[error("{path}: {error}")]
    Io {
        path: PathBuf,
        #[source]
        error: io::Error,
    },
}

pub type Result<T, E = ServerError> = std::result::Result<T, E>;

pub(crate) fn io_err(path: &Path) -> impl FnOnce(io::Error) -> ServerError + '_ {
    move |error| ServerError::Io {
        path: path.to_owned(),
        error,
    }
}

/// How the installed server starts.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "lowercase")]
pub enum Launch {
    /// `java -jar <jar> nogui`; the jar is relative to the server
    /// directory (vanilla).
    Jar { jar: String },
    /// `java -cp <classpath> <main class> nogui` with the vanilla server
    /// jar named to the loader (Fabric).
    Classpath {
        main_class: String,
        classpath: Vec<PathBuf>,
        /// JVM arguments the loader asks for (system properties).
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        jvm_args: Vec<String>,
    },
    /// `java @<args file> nogui`; the file is relative to the server
    /// directory and holds the loader's arguments (NeoForge's
    /// `unix_args.txt` or `win_args.txt`).
    ArgsFile { file: String },
}

/// A mod loader as installed on the server.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct InstalledLoader {
    pub kind: ModLoader,
    pub version: String,
}

/// What is installed in a server directory (`ferrite-server.json`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ServerRecord {
    #[serde(default = "default_schema")]
    pub schema: u32,
    /// The Minecraft version id the server runs.
    pub minecraft: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub loader: Option<InstalledLoader>,
    pub launch: Launch,
    /// The Java major version the version asks for.
    pub java_major: u32,
    /// The Mojang runtime component that holds that Java.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub java_component: Option<String>,
    /// Profile mods copied into the server's `mods` folder by the last
    /// sync, by file name. Only these are replaced or removed by a sync.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub synced: Vec<String>,
    /// Unix time (seconds) of the install.
    #[serde(default)]
    pub installed_at: u64,
    /// Fields written by a newer launcher, kept as they are.
    #[serde(flatten)]
    pub extra: BTreeMap<String, serde_json::Value>,
}

fn default_schema() -> u32 {
    SCHEMA_VERSION
}

impl ServerRecord {
    pub fn new(minecraft: impl Into<String>, launch: Launch, java_major: u32) -> Self {
        Self {
            schema: SCHEMA_VERSION,
            minecraft: minecraft.into(),
            loader: None,
            launch,
            java_major,
            java_component: None,
            synced: Vec::new(),
            installed_at: 0,
            extra: BTreeMap::new(),
        }
    }

    /// Short description, e.g. `1.21.1` or `1.21.1 with Fabric 0.16.10`.
    pub fn label(&self) -> String {
        match &self.loader {
            Some(l) => format!("{} with {} {}", self.minecraft, l.kind, l.version),
            None => self.minecraft.clone(),
        }
    }

    /// Whether this install still fits a profile that runs `minecraft`
    /// with `loader` (a pinned loader version must match; an unpinned one
    /// takes whatever was installed).
    pub fn fits(&self, minecraft: &str, loader: Option<(ModLoader, Option<&str>)>) -> bool {
        if self.minecraft != minecraft {
            return false;
        }
        match (&self.loader, loader) {
            (None, None) => true,
            (Some(have), Some((kind, pinned))) => {
                have.kind == kind && pinned.is_none_or(|v| v == have.version)
            }
            _ => false,
        }
    }
}

/// A server directory.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ServerDir {
    dir: PathBuf,
}

impl ServerDir {
    pub fn new(dir: impl Into<PathBuf>) -> Self {
        Self { dir: dir.into() }
    }

    pub fn path(&self) -> &Path {
        &self.dir
    }

    pub fn mods_dir(&self) -> PathBuf {
        self.dir.join("mods")
    }

    pub fn record_path(&self) -> PathBuf {
        self.dir.join(RECORD_FILE)
    }

    /// Create the directory (and refuse one that is a symbolic link).
    pub fn create(&self) -> Result<()> {
        refuse_symlink(&self.dir)?;
        fs::create_dir_all(&self.dir).map_err(io_err(&self.dir))
    }

    /// The record, or `None` when nothing is installed.
    pub fn record(&self) -> Result<Option<ServerRecord>> {
        let path = self.record_path();
        let bytes = match fs::read(&path) {
            Ok(b) => b,
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
            Err(e) => return Err(io_err(&path)(e)),
        };
        let record: ServerRecord =
            serde_json::from_slice(&bytes).map_err(|e| ServerError::BadRecord {
                path: path.clone(),
                message: e.to_string(),
            })?;
        if record.schema > SCHEMA_VERSION {
            return Err(ServerError::UnsupportedSchema(record.schema));
        }
        Ok(Some(record))
    }

    pub fn save_record(&self, record: &ServerRecord) -> Result<()> {
        self.create()?;
        let path = self.record_path();
        let mut bytes = serde_json::to_vec_pretty(record).expect("record serializes");
        bytes.push(b'\n');
        let tmp = path.with_extension("json.tmp");
        fs::write(&tmp, &bytes).map_err(io_err(&tmp))?;
        fs::rename(&tmp, &path).map_err(io_err(&path))
    }

    /// Delete the whole directory (world included). Missing is fine.
    pub fn delete(&self) -> Result<()> {
        refuse_symlink(&self.dir)?;
        match fs::remove_dir_all(&self.dir) {
            Err(e) if e.kind() != io::ErrorKind::NotFound => Err(io_err(&self.dir)(e)),
            _ => Ok(()),
        }
    }
}

pub(crate) fn refuse_symlink(path: &Path) -> Result<()> {
    match fs::symlink_metadata(path) {
        Ok(m) if m.file_type().is_symlink() => Err(ServerError::Symlink {
            path: path.to_owned(),
        }),
        _ => Ok(()),
    }
}

/// Settings of one start, taken from the profile's [`ServerSetting`].
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct StartOptions {
    pub max_memory_mb: Option<u32>,
    pub jvm_args: Vec<String>,
}

impl From<&ServerSetting> for StartOptions {
    fn from(s: &ServerSetting) -> Self {
        Self {
            max_memory_mb: s.max_memory_mb,
            jvm_args: s.jvm_args.clone(),
        }
    }
}

/// The command that starts the server in `dir` with `java`.
pub fn command(
    dir: &ServerDir,
    record: &ServerRecord,
    java: &Path,
    options: &StartOptions,
) -> ferrite_process::LaunchSpec {
    let mut args = Vec::new();
    if let Some(mb) = options.max_memory_mb {
        args.push(format!("-Xmx{mb}M"));
    }
    args.extend(options.jvm_args.iter().cloned());
    match &record.launch {
        Launch::Jar { jar } => {
            args.push("-jar".to_owned());
            args.push(jar.clone());
        }
        Launch::Classpath {
            main_class,
            classpath,
            jvm_args,
        } => {
            args.extend(jvm_args.iter().cloned());
            args.push("-cp".to_owned());
            args.push(join_classpath(classpath));
            args.push(main_class.clone());
        }
        Launch::ArgsFile { file } => {
            // NeoForge's run scripts read the user's own arguments from
            // this file first.
            if dir.path().join(install::USER_JVM_ARGS).is_file() {
                args.push(format!("@{}", install::USER_JVM_ARGS));
            }
            args.push(format!("@{file}"));
        }
    }
    args.push(NOGUI.to_owned());
    ferrite_process::LaunchSpec {
        program: java.to_owned(),
        args,
        working_dir: dir.path().to_owned(),
        env: Vec::new(),
        clear_env: false,
    }
}

fn join_classpath(paths: &[PathBuf]) -> String {
    let sep = if cfg!(windows) { ";" } else { ":" };
    paths
        .iter()
        .map(|p| p.display().to_string())
        .collect::<Vec<_>>()
        .join(sep)
}

pub(crate) fn now() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

#[cfg(test)]
mod tests;
