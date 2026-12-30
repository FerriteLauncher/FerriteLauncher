//! Launch profiles: a named set of launch settings (Minecraft version,
//! mod loader, game directory, Java, memory, window size, extra
//! arguments, account, sandbox level, mods check before launch, changes
//! to the version's libraries, git history of the game directory).
//!
//! The types here are the data model, its validation and the rules for
//! editing it. They are plain data, so a UI can bind form fields to them
//! directly, and do no I/O: [`store`] keeps profiles on disk, and turning
//! one into a launch is `ferrite-launcher`'s job. The two kinds of
//! overrides a profile can hold are in [`dep_override`] and
//! [`library_override`], the groups that sort the profile list in
//! [`groups`], the user's own order of it in [`order`], the icons in
//! [`icon`], and how much memory a profile's game gets in [`memory`].
//!
//! A profile is stored as JSON. Fields this version does not know are
//! kept in [`Profile::extra`] and written back unchanged, so a profile
//! saved by a newer launcher is not damaged by an older one.

use std::collections::BTreeMap;
use std::fmt;
use std::path::PathBuf;
use std::str::FromStr;

pub mod dep_override;
mod folder;
mod folders;
pub mod groups;
pub mod icon;
pub mod library_override;
pub mod memory;
pub mod order;
pub mod play_time;
pub mod store;

pub use dep_override::{DependencyOverride, OverrideError, Overrides};
use ferrite_paths::Layout;
pub use ferrite_sandbox::network::{Counts, NetworkRule, NetworkRules, Site};
pub use ferrite_sandbox::{SandboxLevel, SharedFolder};
pub use folder::{Folder, FolderCandidate, FolderProblem, FolderProblemKind};
pub use icon::{IconColor, ProfileIcon};
pub use library_override::{
    LibraryChange, LibraryKey, LibraryOverride, LibraryOverrides, LibrarySource,
    OverrideError as LibraryOverrideError,
};
pub use memory::{Heap, HeapSource, ProfileDefaults};
pub use play_time::PlayTime;
use serde::{Deserialize, Serialize};

/// Version of the profile file format written by this crate.
pub const SCHEMA_VERSION: u32 = 1;
/// Longest allowed profile name, in characters.
pub const MAX_NAME_LEN: usize = 64;
/// Longest allowed profile id, in bytes.
pub const MAX_ID_LEN: usize = 64;
/// Smallest and largest accepted heap sizes, in MiB.
pub const MEMORY_RANGE_MB: (u32, u32) = (128, 1024 * 1024);
/// Smallest and largest accepted Java major versions. Java 8 is the
/// oldest any Minecraft version runs on.
pub const JAVA_MAJOR_RANGE: (u32, u32) = (8, 99);
/// Largest accepted window width or height.
pub const MAX_RESOLUTION: u32 = 16384;
/// How many folders of the user's a sandboxed game may use.
pub const MAX_SANDBOX_FOLDERS: usize = 32;
/// How many rules there may be for the network of a sandboxed game.
pub const MAX_NETWORK_RULES: usize = 500;
/// Git remote a profile pushes to unless it names another one.
pub const DEFAULT_GIT_REMOTE: &str = "origin";

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum ProfileError {
    #[error("profile name must not be empty")]
    EmptyName,
    #[error("profile name is longer than {MAX_NAME_LEN} characters")]
    NameTooLong,
    #[error("profile name must not contain control characters")]
    NameControlChars,
    #[error("invalid profile id {0:?} (use 1-{MAX_ID_LEN} of a-z, 0-9 and -)")]
    InvalidId(String),
    #[error("invalid Minecraft version {0:?}")]
    InvalidVersion(String),
    #[error("invalid mod loader version {0:?}")]
    InvalidLoaderVersion(String),
    #[error("a loader version needs a mod loader")]
    LoaderVersionWithoutLoader,
    #[error("{what} must be between {} and {} MiB", MEMORY_RANGE_MB.0, MEMORY_RANGE_MB.1)]
    MemoryOutOfRange { what: &'static str },
    #[error("minimum memory ({min} MiB) is larger than maximum memory ({max} MiB)")]
    MemoryOrder { min: u32, max: u32 },
    #[error("window size must be between 1 and {MAX_RESOLUTION} in each direction")]
    InvalidResolution,
    #[error("custom game directory must be an absolute path: {0}")]
    RelativeGameDir(PathBuf),
    #[error("a folder for the sandbox must be a full path: {0}")]
    RelativeSandboxFolder(PathBuf),
    #[error("the folder {0} is in the sandbox's list more than once")]
    DuplicateSandboxFolder(PathBuf),
    #[error("the sandbox takes at most {MAX_SANDBOX_FOLDERS} folders")]
    TooManySandboxFolders,
    #[error("a profile can have at most {MAX_NETWORK_RULES} rules for the network")]
    TooManyNetworkRules,
    #[error(
        "the rule {0} is about a path of https, which nobody sees while https connections stay closed (write http:// for unencrypted ones only)"
    )]
    PathOfClosedHttps(Site),
    #[error("Java path must not be empty")]
    EmptyJavaPath,
    #[error("Java version must be between {min} and {max}, not {0}", min = JAVA_MAJOR_RANGE.0, max = JAVA_MAJOR_RANGE.1)]
    InvalidJavaVersion(u32),
    #[error("account must not be empty")]
    EmptyAccount,
    #[error("group name must have 1 to {MAX_NAME_LEN} characters and no control characters")]
    InvalidGroup,
    #[error("invalid icon")]
    InvalidIcon,
    #[error("profile file format {0} is newer than this launcher supports ({SCHEMA_VERSION})")]
    UnsupportedSchema(u32),
    #[error("dependency override: {0}")]
    DependencyOverride(#[from] OverrideError),
    #[error("library override: {0}")]
    LibraryOverride(#[from] LibraryOverrideError),
    #[error("library {0} has more than one override")]
    DuplicateLibraryOverride(LibraryKey),
    #[error("invalid git remote name {0:?} (use letters, digits, '.', '_' and '-')")]
    InvalidGitRemote(String),
    #[error(
        "git history needs a game directory of the profile's own; the shared one holds other profiles' files"
    )]
    GitOnSharedDir,
}

/// Mod loaders a profile can use.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ModLoader {
    Fabric,
    NeoForge,
}

impl ModLoader {
    pub const ALL: [ModLoader; 2] = [ModLoader::Fabric, ModLoader::NeoForge];

    pub fn name(self) -> &'static str {
        match self {
            ModLoader::Fabric => "Fabric",
            ModLoader::NeoForge => "NeoForge",
        }
    }

    /// The lowercase key used in files and on the command line.
    pub fn key(self) -> &'static str {
        match self {
            ModLoader::Fabric => "fabric",
            ModLoader::NeoForge => "neoforge",
        }
    }
}

impl fmt::Display for ModLoader {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.name())
    }
}

impl FromStr for ModLoader {
    type Err = String;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        ModLoader::ALL
            .into_iter()
            .find(|l| l.key().eq_ignore_ascii_case(s))
            .ok_or_else(|| format!("unknown mod loader {s:?} (expected fabric or neoforge)"))
    }
}

/// The mod loader of a profile.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LoaderSetting {
    pub kind: ModLoader,
    /// Pinned loader version; the newest stable one at launch time when
    /// `None`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub version: Option<String>,
}

/// Where the game keeps saves, options, mods and logs.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "mode", rename_all = "lowercase")]
pub enum GameDir {
    /// A directory of its own: `<root>/instances/<id>`, or what the user
    /// renamed that to.
    #[default]
    Instance,
    /// The launcher-wide default game directory: `<root>/game`.
    Shared,
    /// A directory chosen by the user (absolute path).
    Custom { path: PathBuf },
}

impl GameDir {
    /// The directory a profile with id `id` uses, unless its folder was
    /// given another name; see [`Profile::game_dir_path`].
    pub fn resolve(&self, layout: &Layout, id: &str) -> PathBuf {
        match self {
            GameDir::Instance => layout.instance_dir(id),
            GameDir::Shared => layout.default_game_dir(),
            GameDir::Custom { path } => path.clone(),
        }
    }

    /// Whether the directory belongs to the profile alone, so it may be
    /// deleted together with the profile.
    pub fn is_owned(&self) -> bool {
        matches!(self, GameDir::Instance)
    }
}

/// Which Java runs the game.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "mode", rename_all = "lowercase")]
pub enum JavaSetting {
    /// Pick a runtime automatically (and download one if allowed).
    #[default]
    Auto,
    /// Use this `java` executable.
    Path { path: PathBuf },
    /// Use a Java of this major version (for example 21), whatever the
    /// Minecraft version asks for: an installed Mojang runtime or system
    /// Java of exactly that version, or the Mojang runtime of that
    /// version downloaded (if allowed).
    Version { major: u32 },
}

impl JavaSetting {
    /// Short description, e.g. `auto`, `Java 21` or a path.
    pub fn label(&self) -> String {
        match self {
            JavaSetting::Auto => "auto".to_owned(),
            JavaSetting::Version { major } => format!("Java {major}"),
            JavaSetting::Path { path } => path.display().to_string(),
        }
    }
}

/// What happens to the mods check before a launch.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ModCheck {
    /// Check, and do not start the game when there are errors.
    #[default]
    Strict,
    /// Check and show the problems, but start the game anyway.
    Warn,
    /// Do not check.
    Off,
}

impl ModCheck {
    pub const ALL: [ModCheck; 3] = [ModCheck::Strict, ModCheck::Warn, ModCheck::Off];

    pub fn key(self) -> &'static str {
        match self {
            ModCheck::Strict => "strict",
            ModCheck::Warn => "warn",
            ModCheck::Off => "off",
        }
    }

    pub fn description(self) -> &'static str {
        match self {
            ModCheck::Strict => "check mods before launch, stop on errors",
            ModCheck::Warn => "check mods before launch, only warn",
            ModCheck::Off => "do not check mods before launch",
        }
    }
}

impl fmt::Display for ModCheck {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.key())
    }
}

impl FromStr for ModCheck {
    type Err = String;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        ModCheck::ALL
            .into_iter()
            .find(|m| m.key().eq_ignore_ascii_case(s))
            .ok_or_else(|| format!("unknown mod check {s:?} (expected strict, warn or off)"))
    }
}

fn is_strict(m: &ModCheck) -> bool {
    *m == ModCheck::Strict
}

/// The tabs of a profile's page in the desktop app, in their order.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum ProfileTab {
    /// Progress of a launch and the game's log.
    Log,
    Mods,
    ResourcePacks,
    Shaders,
    Worlds,
    Multiplayer,
    Versions,
    Sandbox,
    Advanced,
    History,
    Server,
}

impl ProfileTab {
    pub const ALL: [ProfileTab; 11] = [
        ProfileTab::Log,
        ProfileTab::Mods,
        ProfileTab::ResourcePacks,
        ProfileTab::Shaders,
        ProfileTab::Worlds,
        ProfileTab::Multiplayer,
        ProfileTab::Versions,
        ProfileTab::Sandbox,
        ProfileTab::Advanced,
        ProfileTab::History,
        ProfileTab::Server,
    ];

    /// The key used in files and on the command line.
    pub fn key(self) -> &'static str {
        match self {
            ProfileTab::Log => "log",
            ProfileTab::Mods => "mods",
            ProfileTab::ResourcePacks => "resource-packs",
            ProfileTab::Shaders => "shaders",
            ProfileTab::Worlds => "worlds",
            ProfileTab::Multiplayer => "multiplayer",
            ProfileTab::Versions => "versions",
            ProfileTab::Sandbox => "sandbox",
            ProfileTab::Advanced => "advanced",
            ProfileTab::History => "history",
            ProfileTab::Server => "server",
        }
    }
}

impl fmt::Display for ProfileTab {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.key())
    }
}

impl FromStr for ProfileTab {
    type Err = String;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        ProfileTab::ALL
            .into_iter()
            .find(|t| t.key().eq_ignore_ascii_case(s))
            .ok_or_else(|| {
                let keys = ProfileTab::ALL.map(ProfileTab::key).join(", ");
                format!("unknown tab {s:?} (expected one of {keys})")
            })
    }
}

/// A tab this version does not know (one of a newer launcher) counts as
/// none chosen, so that it does not make the whole profile unreadable.
fn known_tab<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Option<ProfileTab>, D::Error> {
    let value = Option::<serde_json::Value>::deserialize(d)?;
    Ok(value.and_then(|v| serde_json::from_value(v).ok()))
}

/// Game window size.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Resolution {
    pub width: u32,
    pub height: u32,
}

impl fmt::Display for Resolution {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}x{}", self.width, self.height)
    }
}

impl FromStr for Resolution {
    type Err = String;

    /// Parses `WIDTHxHEIGHT`, for example `1280x720`.
    fn from_str(s: &str) -> Result<Self, Self::Err> {
        let err = || format!("invalid window size {s:?} (expected WIDTHxHEIGHT, e.g. 1280x720)");
        let (w, h) = s.split_once(['x', 'X']).ok_or_else(err)?;
        Ok(Resolution {
            width: w.trim().parse().map_err(|_| err())?,
            height: h.trim().parse().map_err(|_| err())?,
        })
    }
}

/// The dedicated server of a profile. It runs the profile's Minecraft
/// version and mod loader in a directory of its own
/// (`<root>/servers/<id>`). Its mods are the profile's mods that work on
/// a server, without the ones listed in `left_out` and with the ones in
/// `kept`, plus mods added to the server alone (kept in the server
/// directory's own record).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ServerSetting {
    /// Which Java runs the server.
    #[serde(default)]
    pub java: JavaSetting,
    /// Maximum heap in MiB (`-Xmx`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_memory_mb: Option<u32>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub jvm_args: Vec<String>,
    /// Profile mods the server goes without although they work on a
    /// server, by [`shared mod key`](shared_mod_key).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub left_out: Vec<String>,
    /// Profile mods the server gets although their source or their jar
    /// says they are for the client only.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub kept: Vec<String>,
    /// Git history of the server directory, kept in a repository of its
    /// own (not the profile's); `None` for none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub git: Option<GitSetting>,
    /// Fields written by a newer launcher, kept as they are.
    #[serde(flatten)]
    pub extra: BTreeMap<String, serde_json::Value>,
}

impl ServerSetting {
    pub fn validate(&self) -> Result<(), ProfileError> {
        if let Some(mb) = self.max_memory_mb {
            if !(MEMORY_RANGE_MB.0..=MEMORY_RANGE_MB.1).contains(&mb) {
                return Err(ProfileError::MemoryOutOfRange {
                    what: "server memory",
                });
            }
        }
        if let Some(git) = &self.git {
            git.validate()?;
        }
        match &self.java {
            JavaSetting::Path { path } if path.as_os_str().is_empty() => {
                Err(ProfileError::EmptyJavaPath)
            }
            JavaSetting::Version { major }
                if !(JAVA_MAJOR_RANGE.0..=JAVA_MAJOR_RANGE.1).contains(major) =>
            {
                Err(ProfileError::InvalidJavaVersion(*major))
            }
            _ => Ok(()),
        }
    }

    /// Whether the profile mod `key` goes onto the server, given whether
    /// it works on one (`None` when nobody says).
    pub fn includes(&self, key: &str, runs_on_server: Option<bool>) -> bool {
        if runs_on_server == Some(false) {
            self.kept.iter().any(|k| k == key)
        } else {
            !self.left_out.iter().any(|k| k == key)
        }
    }

    /// Put the profile mod `key` on the server (`true`) or leave it off,
    /// recording only what differs from what `runs_on_server` suggests.
    pub fn set_included(&mut self, key: &str, runs_on_server: Option<bool>, on: bool) {
        self.left_out.retain(|k| k != key);
        self.kept.retain(|k| k != key);
        let default = runs_on_server != Some(false);
        if on != default {
            let list = if on {
                &mut self.kept
            } else {
                &mut self.left_out
            };
            list.push(key.to_owned());
            list.sort();
        }
    }
}

/// The key a profile mod has in [`ServerSetting::left_out`] and
/// [`ServerSetting::kept`]: `<source>:<project id>` for a recorded mod,
/// `file:<file name>` for a jar added by hand.
pub fn shared_mod_key(source: Option<(&str, &str)>, file_name: &str) -> String {
    match source {
        Some((source, project)) => format!("{source}:{project}"),
        None => format!("file:{file_name}"),
    }
}

/// Git history of a profile's game directory. Ferrite commits the
/// directory before each launch and after the game exits, when anything
/// changed, and can push those commits.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct GitSetting {
    /// Push after each automatic commit.
    #[serde(default, skip_serializing_if = "is_false")]
    pub push: bool,
    /// Remote to push to. Its URL is kept in the repository, not in the
    /// profile, so credentials in it never end up in a commit.
    #[serde(
        default = "default_git_remote",
        skip_serializing_if = "is_default_git_remote"
    )]
    pub remote: String,
}

impl Default for GitSetting {
    fn default() -> Self {
        Self {
            push: false,
            remote: DEFAULT_GIT_REMOTE.to_owned(),
        }
    }
}

impl GitSetting {
    pub fn validate(&self) -> Result<(), ProfileError> {
        if is_valid_git_remote(&self.remote) {
            Ok(())
        } else {
            Err(ProfileError::InvalidGitRemote(self.remote.clone()))
        }
    }
}

/// Whether `name` can be used as a git remote name. Stricter than git
/// itself, so that a name can never be read as an option or a path.
pub fn is_valid_git_remote(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 64
        && !name.starts_with(['-', '.'])
        && !name.ends_with(".lock")
        && !name.contains("..")
        && name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-'))
}

fn default_git_remote() -> String {
    DEFAULT_GIT_REMOTE.to_owned()
}

fn is_default_git_remote(r: &String) -> bool {
    r == DEFAULT_GIT_REMOTE
}

fn is_false(b: &bool) -> bool {
    !*b
}

fn default_schema() -> u32 {
    SCHEMA_VERSION
}

fn default_true() -> bool {
    true
}

fn is_true(b: &bool) -> bool {
    *b
}

fn is_default<T: Default + PartialEq>(value: &T) -> bool {
    *value == T::default()
}

/// The rules for the network, or the list of the only servers that was there
/// before them.
fn network_rules<'de, D: serde::Deserializer<'de>>(d: D) -> Result<NetworkRules, D::Error> {
    #[derive(Deserialize)]
    #[serde(untagged)]
    enum Written {
        Servers(Option<Vec<String>>),
        Rules(NetworkRules),
    }
    let servers = match Written::deserialize(d)? {
        Written::Rules(rules) => return Ok(rules),
        Written::Servers(None) => return Ok(NetworkRules::default()),
        Written::Servers(Some(servers)) => servers,
    };
    let mut rules = NetworkRules {
        block_others: true,
        ..NetworkRules::default()
    };
    for server in servers {
        let site = server.parse().map_err(serde::de::Error::custom)?;
        rules.set(NetworkRule { allow: true, site });
    }
    Ok(rules)
}

fn is_off(l: &SandboxLevel) -> bool {
    !l.is_enabled()
}

/// Where a profile was moved from, to notice when the same is about to be
/// moved again.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MovedFrom {
    /// The other launcher, by its key (`prism`, ...).
    pub launcher: String,
    /// Tells its instances apart. A checksum, as paths have names in them.
    pub id: String,
}

/// A named set of launch settings.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Profile {
    /// File format version.
    #[serde(default = "default_schema")]
    pub schema: u32,
    /// Stable identifier; also the file and instance directory name.
    pub id: String,
    /// Display name, unique among profiles (ignoring case).
    pub name: String,
    /// The group the profile is in, if any (see [`groups`]).
    #[serde(
        default,
        deserialize_with = "groups::known_group",
        skip_serializing_if = "Option::is_none"
    )]
    pub group: Option<String>,
    /// What lists show beside the name; the first letter of it when `None`.
    #[serde(
        default,
        deserialize_with = "icon::known_icon",
        skip_serializing_if = "Option::is_none"
    )]
    pub icon: Option<ProfileIcon>,
    /// Minecraft version id, or `latest-release` / `latest-snapshot`.
    pub version: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub loader: Option<LoaderSetting>,
    #[serde(default)]
    pub game_dir: GameDir,
    #[serde(default)]
    pub java: JavaSetting,
    /// Allow downloading Mojang's Java runtime when none fits.
    #[serde(default = "default_true", skip_serializing_if = "is_true")]
    pub download_java: bool,
    /// Maximum heap in MiB (`-Xmx`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_memory_mb: Option<u32>,
    /// Initial heap in MiB (`-Xms`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub min_memory_mb: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub resolution: Option<Resolution>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub jvm_args: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub game_args: Vec<String>,
    /// Stored account (id or name) to play as; the selected account when
    /// `None`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub account: Option<String>,
    /// How strongly the game is isolated from the rest of the system.
    #[serde(default, skip_serializing_if = "is_off")]
    pub sandbox: SandboxLevel,
    /// Folders of the user's that a sandboxed game may use besides its
    /// own, such as one with schematics. Nothing without the sandbox.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub sandbox_folders: Vec<SharedFolder>,
    /// What a game in the `filesystem` sandbox may connect to. Linux only
    /// for now. Files of the first versions have a list of the only servers.
    #[serde(
        default,
        alias = "sandbox_servers",
        deserialize_with = "network_rules",
        skip_serializing_if = "is_default"
    )]
    pub sandbox_network: NetworkRules,
    /// Whether a sandboxed game gets the account's Minecraft access token
    /// itself. Otherwise it gets a stand-in, and the launcher keeps the
    /// token.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub real_token: bool,
    /// Whether the mods are checked before a launch.
    #[serde(default, skip_serializing_if = "is_strict")]
    pub mod_check: ModCheck,
    /// The tab the profile's page in the desktop app shows each time it
    /// is opened; the one that was left last when `None`.
    #[serde(
        default,
        deserialize_with = "known_tab",
        skip_serializing_if = "Option::is_none"
    )]
    pub open_tab: Option<ProfileTab>,
    /// Whether the desktop app goes to the Log tab when the game is started
    /// from another tab.
    #[serde(default = "default_true", skip_serializing_if = "is_true")]
    pub log_on_play: bool,
    /// Relations of mods that the loader is told to ignore, written to
    /// the loader's own override file before each launch. The jars in
    /// `mods` are left as they are.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub dependency_overrides: Vec<DependencyOverride>,
    /// Changes to the libraries of the version (another version of a
    /// library, a local jar, a library left out or added), applied when
    /// the version is prepared for a launch. At most one per library.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub library_overrides: Vec<LibraryOverride>,
    /// Git history of the game directory; off when `None`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub git: Option<GitSetting>,
    /// The profile's dedicated server; `None` when it has none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub server: Option<ServerSetting>,
    /// The instance of another launcher that it was copied from.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub moved_from: Option<MovedFrom>,
    /// Unix time (seconds) the profile was created.
    #[serde(default)]
    pub created_at: u64,
    /// Unix time (seconds) the profile was last launched.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_played: Option<u64>,
    /// Where the store found the game directory. Not saved with the
    /// profile.
    #[serde(skip)]
    pub folder: Folder,
    /// How long it was played, as the store read it. Not saved with the
    /// profile.
    #[serde(skip)]
    pub play_time: PlayTime,
    /// Fields written by a newer launcher, kept as they are.
    #[serde(flatten)]
    pub extra: BTreeMap<String, serde_json::Value>,
}

impl Profile {
    /// A profile with default settings for `version`.
    pub fn new(id: impl Into<String>, name: impl Into<String>, version: impl Into<String>) -> Self {
        Self {
            schema: SCHEMA_VERSION,
            id: id.into(),
            name: name.into(),
            group: None,
            icon: None,
            version: version.into(),
            loader: None,
            game_dir: GameDir::default(),
            java: JavaSetting::default(),
            download_java: true,
            max_memory_mb: None,
            min_memory_mb: None,
            resolution: None,
            jvm_args: Vec::new(),
            game_args: Vec::new(),
            account: None,
            sandbox: SandboxLevel::Off,
            sandbox_folders: Vec::new(),
            sandbox_network: NetworkRules::default(),
            real_token: false,
            mod_check: ModCheck::Strict,
            open_tab: None,
            log_on_play: true,
            dependency_overrides: Vec::new(),
            library_overrides: Vec::new(),
            git: None,
            server: None,
            moved_from: None,
            created_at: 0,
            last_played: None,
            folder: Folder::default(),
            play_time: PlayTime::default(),
            extra: BTreeMap::new(),
        }
    }

    /// Check every field. Stores refuse to save a profile that fails.
    pub fn validate(&self) -> Result<(), ProfileError> {
        if self.schema > SCHEMA_VERSION {
            return Err(ProfileError::UnsupportedSchema(self.schema));
        }
        if !is_valid_profile_id(&self.id) {
            return Err(ProfileError::InvalidId(self.id.clone()));
        }
        validate_name(&self.name)?;
        if let Some(group) = &self.group {
            groups::clean_group_name(group)?;
        }
        if self.icon.as_ref().is_some_and(|i| !i.is_valid()) {
            return Err(ProfileError::InvalidIcon);
        }
        if !ferrite_paths::is_valid_version_id(&self.version) {
            return Err(ProfileError::InvalidVersion(self.version.clone()));
        }
        if let Some(LoaderSetting {
            version: Some(v), ..
        }) = &self.loader
        {
            if !ferrite_paths::is_valid_version_id(v) {
                return Err(ProfileError::InvalidLoaderVersion(v.clone()));
            }
        }
        let in_range = |mb: u32| (MEMORY_RANGE_MB.0..=MEMORY_RANGE_MB.1).contains(&mb);
        if self.max_memory_mb.is_some_and(|m| !in_range(m)) {
            return Err(ProfileError::MemoryOutOfRange {
                what: "maximum memory",
            });
        }
        if self.min_memory_mb.is_some_and(|m| !in_range(m)) {
            return Err(ProfileError::MemoryOutOfRange {
                what: "minimum memory",
            });
        }
        if let (Some(min), Some(max)) = (self.min_memory_mb, self.max_memory_mb) {
            if min > max {
                return Err(ProfileError::MemoryOrder { min, max });
            }
        }
        if let Some(r) = self.resolution {
            let ok = |v: u32| (1..=MAX_RESOLUTION).contains(&v);
            if !ok(r.width) || !ok(r.height) {
                return Err(ProfileError::InvalidResolution);
            }
        }
        if let GameDir::Custom { path } = &self.game_dir {
            if !path.is_absolute() {
                return Err(ProfileError::RelativeGameDir(path.clone()));
            }
        }
        if self.sandbox_folders.len() > MAX_SANDBOX_FOLDERS {
            return Err(ProfileError::TooManySandboxFolders);
        }
        if self.sandbox_network.rules.len() > MAX_NETWORK_RULES {
            return Err(ProfileError::TooManyNetworkRules);
        }
        for (i, folder) in self.sandbox_folders.iter().enumerate() {
            if !folder.path.is_absolute() {
                return Err(ProfileError::RelativeSandboxFolder(folder.path.clone()));
            }
            if self.sandbox_folders[..i]
                .iter()
                .any(|f| f.path == folder.path)
            {
                return Err(ProfileError::DuplicateSandboxFolder(folder.path.clone()));
            }
        }
        match &self.java {
            JavaSetting::Path { path } if path.as_os_str().is_empty() => {
                return Err(ProfileError::EmptyJavaPath);
            }
            JavaSetting::Version { major }
                if !(JAVA_MAJOR_RANGE.0..=JAVA_MAJOR_RANGE.1).contains(major) =>
            {
                return Err(ProfileError::InvalidJavaVersion(*major));
            }
            _ => {}
        }
        if self.account.as_deref().is_some_and(|a| a.trim().is_empty()) {
            return Err(ProfileError::EmptyAccount);
        }
        for o in &self.dependency_overrides {
            o.validate()?;
        }
        for (i, o) in self.library_overrides.iter().enumerate() {
            o.validate()?;
            if self.library_overrides[..i]
                .iter()
                .any(|x| x.library == o.library)
            {
                return Err(ProfileError::DuplicateLibraryOverride(o.library.clone()));
            }
        }
        if let Some(server) = &self.server {
            server.validate()?;
        }
        if let Some(git) = &self.git {
            git.validate()?;
            if self.game_dir == GameDir::Shared {
                return Err(ProfileError::GitOnSharedDir);
            }
        }
        Ok(())
    }

    /// The profile as it is written into its git history: without the
    /// time of the last launch and the play time, which change on every
    /// launch.
    pub fn history_snapshot(&self) -> Profile {
        Profile {
            last_played: None,
            play_time: PlayTime::default(),
            ..self.clone()
        }
    }

    /// The dependency overrides, as a set.
    pub fn overrides(&self) -> Overrides {
        self.dependency_overrides.iter().cloned().collect()
    }

    /// Add an override. Returns `false` when it was already there.
    pub fn add_override(&mut self, o: DependencyOverride) -> Result<bool, ProfileError> {
        o.validate()?;
        if self.dependency_overrides.contains(&o) {
            return Ok(false);
        }
        self.dependency_overrides.push(o);
        self.dependency_overrides.sort();
        Ok(true)
    }

    /// Remove an override. Returns `false` when it was not there.
    pub fn remove_override(&mut self, o: &DependencyOverride) -> bool {
        let before = self.dependency_overrides.len();
        self.dependency_overrides.retain(|x| x != o);
        self.dependency_overrides.len() != before
    }

    /// The library overrides, as a set.
    pub fn library_overrides(&self) -> LibraryOverrides {
        LibraryOverrides::new(self.library_overrides.iter().cloned())
    }

    /// Set the override of a library, replacing the one it had. Returns
    /// the replaced override.
    pub fn set_library_override(
        &mut self,
        o: LibraryOverride,
    ) -> Result<Option<LibraryOverride>, ProfileError> {
        o.validate()?;
        let mut set = self.library_overrides();
        let old = set.set(o);
        self.library_overrides = set.into_vec();
        Ok(old)
    }

    /// Remove the override of a library. Returns it, or `None` when the
    /// library had none.
    pub fn remove_library_override(&mut self, key: &LibraryKey) -> Option<LibraryOverride> {
        let mut set = self.library_overrides();
        let old = set.take(key);
        self.library_overrides = set.into_vec();
        old
    }

    /// The game directory this profile uses, where it was when the
    /// profile was read. [`store::ProfileStore::game_dir_of`] looks again,
    /// and fails when it is not known which folder it is.
    pub fn game_dir_path(&self, layout: &Layout) -> PathBuf {
        match &self.folder.moved_to {
            Some(path) => path.clone(),
            None => self.game_dir.resolve(layout, &self.id),
        }
    }

    /// Whether the version that starts can change between launches,
    /// because the Minecraft version is an alias or the loader version is
    /// not pinned.
    pub fn is_floating(&self) -> bool {
        self.version.starts_with("latest-")
            || self.loader.as_ref().is_some_and(|l| l.version.is_none())
    }

    /// A copy with a new id and name and no play history. The game
    /// directory setting is kept, so a profile with its own directory
    /// gets a new, empty one. Git history is off in the copy: its
    /// repository and remote belong to the original.
    pub fn duplicate(&self, id: impl Into<String>, name: impl Into<String>) -> Self {
        Self {
            id: id.into(),
            name: name.into(),
            git: None,
            // Each history belongs to one profile's repositories.
            server: self
                .server
                .clone()
                .map(|s| ServerSetting { git: None, ..s }),
            // The copy has none of the files.
            moved_from: None,
            created_at: 0,
            last_played: None,
            folder: Folder::default(),
            play_time: PlayTime::default(),
            ..self.clone()
        }
    }

    /// Short loader description, e.g. `Fabric 0.16.9` or `NeoForge (latest)`.
    pub fn loader_label(&self) -> String {
        match &self.loader {
            None => "Vanilla".to_owned(),
            Some(LoaderSetting {
                kind,
                version: Some(v),
            }) => format!("{kind} {v}"),
            Some(LoaderSetting {
                kind,
                version: None,
            }) => format!("{kind} (latest)"),
        }
    }
}

/// Check a display name.
pub fn validate_name(name: &str) -> Result<(), ProfileError> {
    if name.trim().is_empty() {
        return Err(ProfileError::EmptyName);
    }
    if name.chars().count() > MAX_NAME_LEN {
        return Err(ProfileError::NameTooLong);
    }
    if name.chars().any(char::is_control) {
        return Err(ProfileError::NameControlChars);
    }
    Ok(())
}

/// Whether `id` is usable as a profile id (and therefore as a file and
/// directory name on every platform): 1 to [`MAX_ID_LEN`] characters of
/// `a-z`, `0-9` and `-`, not starting or ending with `-`.
pub fn is_valid_profile_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= MAX_ID_LEN
        && !id.starts_with('-')
        && !id.ends_with('-')
        && id
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
}

/// Turn a display name into an id: ASCII letters and digits are kept
/// (lowercased), everything else becomes a single `-`. Names with no
/// ASCII letters or digits (for example non-Latin names) give
/// `profile`.
pub fn slugify(name: &str) -> String {
    let mut out = String::new();
    for c in name.chars() {
        if c.is_ascii_alphanumeric() {
            out.push(c.to_ascii_lowercase());
        } else if !out.is_empty() && !out.ends_with('-') {
            out.push('-');
        }
    }
    out.truncate(MAX_ID_LEN - 4);
    let trimmed = out.trim_end_matches('-');
    if trimmed.is_empty() {
        "profile".to_owned()
    } else {
        trimmed.to_owned()
    }
}

/// An id for `name` that `taken` reports as free: the slug, or the slug
/// followed by `-2`, `-3`, ...
pub fn unique_id(name: &str, taken: impl Fn(&str) -> bool) -> String {
    let base = slugify(name);
    if !taken(&base) {
        return base;
    }
    (2u32..)
        .map(|n| format!("{base}-{n}"))
        .find(|id| !taken(id))
        .expect("an unused suffix exists")
}

/// A change to some settings of a profile. `None` leaves a field as it
/// is; for optional settings `Some(None)` resets it to the default.
///
/// The edit is applied to a copy and validated before it replaces the
/// profile, so a failed edit changes nothing.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ProfileEdit {
    pub name: Option<String>,
    /// `Some(None)` takes the profile out of its group.
    pub group: Option<Option<String>>,
    /// `Some(None)` takes the icon away.
    pub icon: Option<Option<ProfileIcon>>,
    pub version: Option<String>,
    /// `Some(None)` removes the mod loader (vanilla).
    pub loader: Option<Option<ModLoader>>,
    /// `Some(None)` unpins the loader version (newest stable).
    pub loader_version: Option<Option<String>>,
    pub game_dir: Option<GameDir>,
    pub java: Option<JavaSetting>,
    pub download_java: Option<bool>,
    pub max_memory_mb: Option<Option<u32>>,
    pub min_memory_mb: Option<Option<u32>>,
    pub resolution: Option<Option<Resolution>>,
    pub jvm_args: Option<Vec<String>>,
    pub game_args: Option<Vec<String>>,
    pub account: Option<Option<String>>,
    pub sandbox: Option<SandboxLevel>,
    pub sandbox_folders: Option<Vec<SharedFolder>>,
    pub sandbox_network: Option<NetworkRules>,
    pub real_token: Option<bool>,
    pub mod_check: Option<ModCheck>,
    /// `Some(None)` opens the tab that was left last.
    pub open_tab: Option<Option<ProfileTab>>,
    pub log_on_play: Option<bool>,
}

impl ProfileEdit {
    pub fn is_empty(&self) -> bool {
        *self == ProfileEdit::default()
    }

    /// Apply the edit. Switching to another mod loader drops the pinned
    /// loader version unless the edit pins a new one. So does changing
    /// the Minecraft version of a NeoForge profile, because every
    /// NeoForge build is made for one Minecraft version. A pinned Fabric
    /// Loader is kept: it runs on many Minecraft versions.
    pub fn apply(&self, profile: &mut Profile) -> Result<(), ProfileError> {
        let mut p = profile.clone();
        if let Some(name) = &self.name {
            p.name = name.trim().to_owned();
        }
        if let Some(group) = &self.group {
            p.group = group.as_deref().map(groups::clean_group_name).transpose()?;
        }
        if let Some(icon) = &self.icon {
            p.icon = icon.clone();
        }
        if let Some(v) = &self.version {
            if *v != p.version {
                if let Some(loader) = &mut p.loader {
                    if loader.kind == ModLoader::NeoForge {
                        loader.version = None;
                    }
                }
            }
            p.version = v.clone();
        }
        if let Some(kind) = self.loader {
            p.loader = match (kind, p.loader.take()) {
                (None, _) => None,
                (Some(kind), Some(old)) if old.kind == kind => Some(old),
                (Some(kind), _) => Some(LoaderSetting {
                    kind,
                    version: None,
                }),
            };
        }
        if let Some(version) = &self.loader_version {
            match (&mut p.loader, version) {
                (Some(loader), v) => loader.version = v.clone(),
                (None, Some(_)) => return Err(ProfileError::LoaderVersionWithoutLoader),
                (None, None) => {}
            }
        }
        if let Some(d) = &self.game_dir {
            if *d != p.game_dir {
                p.folder = Folder::default();
            }
            p.game_dir = d.clone();
        }
        if let Some(j) = &self.java {
            p.java = j.clone();
        }
        if let Some(b) = self.download_java {
            p.download_java = b;
        }
        if let Some(m) = self.max_memory_mb {
            p.max_memory_mb = m;
        }
        if let Some(m) = self.min_memory_mb {
            p.min_memory_mb = m;
        }
        if let Some(r) = self.resolution {
            p.resolution = r;
        }
        if let Some(a) = &self.jvm_args {
            p.jvm_args = a.clone();
        }
        if let Some(a) = &self.game_args {
            p.game_args = a.clone();
        }
        if let Some(a) = &self.account {
            p.account = a.clone();
        }
        if let Some(level) = self.sandbox {
            p.sandbox = level;
        }
        if let Some(folders) = &self.sandbox_folders {
            p.sandbox_folders = folders.clone();
        }
        if let Some(rules) = &self.sandbox_network {
            // Those that were there are kept for when they count again.
            let new = |site: &Site| !p.sandbox_network.rules.iter().any(|r| r.site == *site);
            let without_use = (rules.rules.iter())
                .map(|r| &r.site)
                .find(|site| rules.counts(site) != Counts::Fully && new(site));
            if let Some(site) = without_use {
                return Err(ProfileError::PathOfClosedHttps(site.clone()));
            }
            p.sandbox_network = rules.clone();
        }
        if let Some(b) = self.real_token {
            p.real_token = b;
        }
        if let Some(m) = self.mod_check {
            p.mod_check = m;
        }
        if let Some(t) = self.open_tab {
            p.open_tab = t;
        }
        if let Some(b) = self.log_on_play {
            p.log_on_play = b;
        }
        p.validate()?;
        *profile = p;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample() -> Profile {
        let mut p = Profile::new("modded", "Modded", "1.21.1");
        p.loader = Some(LoaderSetting {
            kind: ModLoader::Fabric,
            version: Some("0.16.9".into()),
        });
        p.max_memory_mb = Some(4096);
        p.resolution = Some(Resolution {
            width: 1280,
            height: 720,
        });
        p
    }

    #[test]
    fn json_round_trip_keeps_unknown_fields() {
        let json = r#"{
            "schema": 1, "id": "a", "name": "A", "version": "1.20.4",
            "loader": {"kind": "neoforge"},
            "game_dir": {"mode": "custom", "path": "/games/a"},
            "java": {"mode": "path", "path": "/opt/java/bin/java"},
            "download_java": false,
            "badge": "grass", "future": {"x": 1}
        }"#;
        let p: Profile = serde_json::from_str(json).unwrap();
        assert_eq!(p.loader.as_ref().unwrap().kind, ModLoader::NeoForge);
        assert_eq!(
            p.game_dir,
            GameDir::Custom {
                path: "/games/a".into()
            }
        );
        assert!(!p.download_java);
        assert_eq!(p.extra["badge"], "grass");
        let back: Profile = serde_json::from_str(&serde_json::to_string(&p).unwrap()).unwrap();
        assert_eq!(back, p);
        assert_eq!(back.extra["future"]["x"], 1);
    }

    #[test]
    fn minimal_json_uses_defaults() {
        let p: Profile =
            serde_json::from_str(r#"{"id":"b","name":"B","version":"1.8.9"}"#).unwrap();
        assert_eq!(p.schema, SCHEMA_VERSION);
        assert_eq!(p.game_dir, GameDir::Instance);
        assert_eq!(p.java, JavaSetting::Auto);
        assert!(p.download_java);
        assert!(p.log_on_play);
        p.validate().unwrap();
        let text = serde_json::to_string(&p).unwrap();
        assert!(!text.contains("download_java"), "{text}");
        assert!(!text.contains("log_on_play"), "{text}");
    }

    #[test]
    fn open_tab_is_kept_and_unknown_ones_are_ignored() {
        let mut p = sample();
        assert_eq!(p.open_tab, None);
        assert!(!serde_json::to_string(&p).unwrap().contains("open_tab"));
        for tab in ProfileTab::ALL {
            let edit = ProfileEdit {
                open_tab: Some(Some(tab)),
                ..Default::default()
            };
            edit.apply(&mut p).unwrap();
            let json = serde_json::to_value(&p).unwrap();
            assert_eq!(json["open_tab"], tab.key());
            assert_eq!(serde_json::from_value::<Profile>(json).unwrap(), p);
            assert_eq!(tab.key().parse(), Ok(tab));
        }
        assert_eq!(p.duplicate("b", "B").open_tab, Some(ProfileTab::Server));
        ProfileEdit {
            open_tab: Some(None),
            ..Default::default()
        }
        .apply(&mut p)
        .unwrap();
        assert_eq!(p.open_tab, None);

        for value in [r#""screenshots""#, "3", "null"] {
            let json = format!(r#"{{"id":"b","name":"B","version":"1.8.9","open_tab":{value}}}"#);
            let p: Profile = serde_json::from_str(&json).unwrap();
            assert_eq!(p.open_tab, None, "{value}");
        }
        assert!("console".parse::<ProfileTab>().is_err());
    }

    #[test]
    fn log_on_play_can_be_turned_off_and_on() {
        let mut p = sample();
        for on in [false, true] {
            let edit = ProfileEdit {
                log_on_play: Some(on),
                ..Default::default()
            };
            assert!(!edit.is_empty());
            edit.apply(&mut p).unwrap();
            let back: Profile = serde_json::from_str(&serde_json::to_string(&p).unwrap()).unwrap();
            assert_eq!(back.log_on_play, on);
        }
    }

    #[test]
    fn validation_rejects_bad_fields() {
        type Case = (fn(&mut Profile), ProfileError);
        let bad: Vec<Case> = vec![
            (|p| p.name = " ".into(), ProfileError::EmptyName),
            (|p| p.name = "a\nb".into(), ProfileError::NameControlChars),
            (
                |p| p.id = "Bad".into(),
                ProfileError::InvalidId("Bad".into()),
            ),
            (
                |p| p.version = "../x".into(),
                ProfileError::InvalidVersion("../x".into()),
            ),
            (
                |p| p.max_memory_mb = Some(16),
                ProfileError::MemoryOutOfRange {
                    what: "maximum memory",
                },
            ),
            (
                |p| p.min_memory_mb = Some(8192),
                ProfileError::MemoryOrder {
                    min: 8192,
                    max: 4096,
                },
            ),
            (
                |p| {
                    p.resolution = Some(Resolution {
                        width: 0,
                        height: 1,
                    })
                },
                ProfileError::InvalidResolution,
            ),
            (
                |p| p.game_dir = GameDir::Custom { path: "rel".into() },
                ProfileError::RelativeGameDir("rel".into()),
            ),
            (|p| p.schema = 99, ProfileError::UnsupportedSchema(99)),
        ];
        for (change, expected) in bad {
            let mut p = sample();
            change(&mut p);
            assert_eq!(p.validate(), Err(expected));
        }
        sample().validate().unwrap();
    }

    #[test]
    fn ids() {
        assert_eq!(slugify("My Modded 1.21!"), "my-modded-1-21");
        assert_eq!(slugify("  --x--  "), "x");
        assert_eq!(slugify("\u{30de}\u{30a4}\u{30af}\u{30e9}"), "profile");
        assert!(slugify(&"a".repeat(200)).len() <= MAX_ID_LEN);
        assert!(is_valid_profile_id("pvp-2"));
        for bad in ["", "-a", "a-", "A", "a_b", "_state", "a.b"] {
            assert!(!is_valid_profile_id(bad), "{bad:?}");
        }
        let taken = ["pvp", "pvp-2"];
        assert_eq!(unique_id("PvP", |id| taken.contains(&id)), "pvp-3");
        assert_eq!(unique_id("Other", |id| taken.contains(&id)), "other");
    }

    #[test]
    fn edit_switching_loader_drops_pinned_version() {
        let mut p = sample();
        ProfileEdit {
            loader: Some(Some(ModLoader::NeoForge)),
            ..Default::default()
        }
        .apply(&mut p)
        .unwrap();
        assert_eq!(p.loader_label(), "NeoForge (latest)");
        assert!(p.is_floating());

        ProfileEdit {
            loader: Some(Some(ModLoader::NeoForge)),
            loader_version: Some(Some("21.1.77".into())),
            max_memory_mb: Some(None),
            ..Default::default()
        }
        .apply(&mut p)
        .unwrap();
        assert_eq!(p.loader_label(), "NeoForge 21.1.77");
        assert_eq!(p.max_memory_mb, None);

        ProfileEdit {
            loader: Some(None),
            ..Default::default()
        }
        .apply(&mut p)
        .unwrap();
        assert_eq!(p.loader_label(), "Vanilla");
    }

    #[test]
    fn failed_edit_changes_nothing() {
        let mut p = sample();
        let before = p.clone();
        let err = ProfileEdit {
            name: Some("Renamed".into()),
            min_memory_mb: Some(Some(1)),
            ..Default::default()
        }
        .apply(&mut p)
        .unwrap_err();
        assert!(matches!(err, ProfileError::MemoryOutOfRange { .. }));
        assert_eq!(p, before);

        let mut vanilla = Profile::new("v", "V", "1.21");
        assert_eq!(
            ProfileEdit {
                loader_version: Some(Some("1".into())),
                ..Default::default()
            }
            .apply(&mut vanilla),
            Err(ProfileError::LoaderVersionWithoutLoader)
        );
    }

    #[test]
    fn game_dir_resolution() {
        let layout = Layout::new("/r");
        let mut p = sample();
        assert_eq!(
            p.game_dir_path(&layout),
            PathBuf::from("/r/instances/modded")
        );
        assert!(p.game_dir.is_owned());
        p.game_dir = GameDir::Shared;
        assert_eq!(p.game_dir_path(&layout), PathBuf::from("/r/game"));
        assert!(!p.game_dir.is_owned());
    }

    #[test]
    fn duplicate_resets_history() {
        let mut p = sample();
        p.created_at = 5;
        p.last_played = Some(9);
        let d = p.duplicate("copy", "Copy");
        assert_eq!(
            (d.id.as_str(), d.created_at, d.last_played),
            ("copy", 0, None)
        );
        assert_eq!(d.loader, p.loader);
    }

    #[test]
    fn git_setting() {
        let mut p = sample();
        assert!(!serde_json::to_string(&p).unwrap().contains("git"));
        p.git = Some(GitSetting::default());
        let json = serde_json::to_string(&p).unwrap();
        assert!(json.contains(r#""git":{}"#), "{json}");
        let back: Profile = serde_json::from_str(&json).unwrap();
        assert_eq!(back.git, Some(GitSetting::default()));
        p.git = Some(GitSetting {
            push: true,
            remote: "backup".into(),
        });
        let json = serde_json::to_string(&p).unwrap();
        assert!(
            json.contains(r#""git":{"push":true,"remote":"backup"}"#),
            "{json}"
        );
        p.validate().unwrap();

        for bad in ["", "-x", ".x", "a b", "a/b", "a..b", "x.lock", "a\nb"] {
            p.git = Some(GitSetting {
                push: false,
                remote: bad.into(),
            });
            assert!(
                matches!(p.validate(), Err(ProfileError::InvalidGitRemote(_))),
                "{bad:?}"
            );
        }

        p.git = Some(GitSetting::default());
        p.game_dir = GameDir::Shared;
        assert_eq!(p.validate(), Err(ProfileError::GitOnSharedDir));
        p.game_dir = GameDir::Custom {
            path: PathBuf::from(if cfg!(windows) {
                r"C:\games\mine"
            } else {
                "/games/mine"
            }),
        };
        p.validate().unwrap();

        p.last_played = Some(7);
        let snap = p.history_snapshot();
        assert_eq!(snap.last_played, None);
        assert_eq!(snap.git, p.git);
        assert_eq!(p.duplicate("c", "C").git, None);
    }

    #[test]
    fn sandbox_setting() {
        let mut p = sample();
        let json = serde_json::to_string(&p).unwrap();
        assert!(!json.contains("sandbox"), "off is not written");
        ProfileEdit {
            sandbox: Some(SandboxLevel::Strict),
            ..Default::default()
        }
        .apply(&mut p)
        .unwrap();
        assert_eq!(p.sandbox, SandboxLevel::Strict);
        let json = serde_json::to_string(&p).unwrap();
        assert!(json.contains(r#""sandbox":"strict""#));
        let back: Profile = serde_json::from_str(&json).unwrap();
        assert_eq!(back.sandbox, SandboxLevel::Strict);
        assert!(serde_json::from_str::<Profile>(&json.replace("strict", "maximum")).is_err());
    }

    #[cfg(unix)]
    #[test]
    fn sandbox_folders_setting() {
        let mut p = sample();
        let folders = vec![
            SharedFolder::read_only("/home/u/schematics"),
            SharedFolder::writable("/home/u/screenshots"),
        ];
        ProfileEdit {
            sandbox_folders: Some(folders.clone()),
            ..Default::default()
        }
        .apply(&mut p)
        .unwrap();
        let json = serde_json::to_string(&p).unwrap();
        let back: Profile = serde_json::from_str(&json).unwrap();
        assert_eq!(back.sandbox_folders, folders);
        let mut twice = p.clone();
        twice
            .sandbox_folders
            .push(SharedFolder::writable("/home/u/schematics"));
        assert!(matches!(
            twice.validate(),
            Err(ProfileError::DuplicateSandboxFolder(_))
        ));
        let mut relative = p.clone();
        relative.sandbox_folders = vec![SharedFolder::read_only("schematics")];
        assert!(matches!(
            relative.validate(),
            Err(ProfileError::RelativeSandboxFolder(_))
        ));
        let mut many = p.clone();
        many.sandbox_folders = (0..=MAX_SANDBOX_FOLDERS)
            .map(|i| SharedFolder::read_only(format!("/f/{i}")))
            .collect();
        assert!(matches!(
            many.validate(),
            Err(ProfileError::TooManySandboxFolders)
        ));
        let plain = serde_json::to_string(&sample()).unwrap();
        assert!(!plain.contains("sandbox_folders"));
    }

    #[test]
    fn sandbox_network_setting() {
        let mut p = sample();
        assert!(!serde_json::to_string(&p).unwrap().contains("sandbox_net"));
        let mut rules = NetworkRules::default();
        rules.set(NetworkRule {
            allow: false,
            site: "https://example.com/x".parse().unwrap(),
        });
        ProfileEdit {
            sandbox_network: Some(rules.clone()),
            ..Default::default()
        }
        .apply(&mut p)
        .unwrap();
        let json = serde_json::to_string(&p).unwrap();
        assert!(
            json.contains(r#""sandbox_network":{"rules":[{"block":"https://example.com/x"}]}"#)
        );
        let back: Profile = serde_json::from_str(&json).unwrap();
        assert_eq!(back.sandbox_network, rules);

        // As the list of servers was written before.
        let old = json.replace(
            r#""sandbox_network":{"rules":[{"block":"https://example.com/x"}]}"#,
            r#""sandbox_servers":["mc.example.com","203.0.113.7:25566"]"#,
        );
        let old: Profile = serde_json::from_str(&old).unwrap();
        assert!(old.sandbox_network.block_others);
        let sites: Vec<_> = (old.sandbox_network.rules.iter())
            .map(|r| (r.allow, r.site.to_string()))
            .collect();
        assert_eq!(
            sites,
            [
                (true, "mc.example.com".to_owned()),
                (true, "203.0.113.7:25566".to_owned())
            ]
        );
        for i in 0..=MAX_NETWORK_RULES {
            rules.set(NetworkRule {
                allow: true,
                site: format!("s{i}.example.com").parse().unwrap(),
            });
        }
        p.sandbox_network = rules;
        assert!(matches!(
            p.validate(),
            Err(ProfileError::TooManyNetworkRules)
        ));
    }

    #[test]
    fn no_rule_about_a_path_of_closed_https_is_added() {
        let mut p = sample();
        let mut set = |closed: bool, sites: &[&str]| {
            let rule = |site: &&str| NetworkRule {
                allow: true,
                site: site.parse().unwrap(),
            };
            let rules = NetworkRules {
                keep_https_closed: closed,
                rules: sites.iter().map(rule).collect(),
                ..NetworkRules::default()
            };
            let edit = ProfileEdit {
                sandbox_network: Some(rules),
                ..Default::default()
            };
            edit.apply(&mut p).map(|()| p.sandbox_network.rules.len())
        };
        let (https, either) = ("https://example.com/x", "example.com/x");
        let no = |site: &str| Err(ProfileError::PathOfClosedHttps(site.parse().unwrap()));
        assert_eq!(set(true, &[https]), no(https));
        assert_eq!(set(true, &["https://example.com", either]), no(either));
        assert_eq!(set(true, &["http://example.com/x", "example.com"]), Ok(2));
        assert_eq!(set(false, &[https]), Ok(1));
        // It stays, beside others.
        assert_eq!(set(true, &[https, "a.example.com"]), Ok(2));
        assert_eq!(set(true, &[https, either]), no(either));
        assert_eq!(set(true, &["a.example.com"]), Ok(1));
        assert_eq!(set(true, &["a.example.com", https]), no(https));
    }

    #[test]
    fn dependency_overrides_setting() {
        let mut p = Profile::new("a", "A", "1.21.1");
        assert!(
            !serde_json::to_string(&p)
                .unwrap()
                .contains("dependency_overrides")
        );
        let o = DependencyOverride::new("sodium", "minecraft").unwrap();
        assert!(p.add_override(o.clone()).unwrap());
        assert!(!p.add_override(o.clone()).unwrap());
        assert!(
            p.add_override(DependencyOverride::new("a", "fabric-api").unwrap())
                .unwrap()
        );
        assert_eq!(p.dependency_overrides[0].mod_id, "a");
        let json = serde_json::to_string(&p).unwrap();
        assert!(json.contains(r#""dependency_overrides":[{"mod":"a","dependency":"fabric-api"}"#));
        let back: Profile = serde_json::from_str(&json).unwrap();
        assert_eq!(back, p);
        assert!(p.overrides().get("sodium", "minecraft").is_some());
        assert!(p.remove_override(&o));
        assert!(!p.remove_override(&o));

        // Profiles saved while overrides had a mode still load.
        let old = json.replace(
            r#""dependency":"fabric-api"}"#,
            r#""dependency":"fabric-api","mode":"any-version"}"#,
        );
        assert_ne!(old, json);
        let back: Profile = serde_json::from_str(&old).unwrap();
        assert_eq!(back.dependency_overrides[0].dependency, "fabric-api");
        assert!(back.extra.is_empty());

        p.dependency_overrides.push(DependencyOverride {
            mod_id: "Bad".into(),
            dependency: "x".into(),
        });
        assert!(matches!(
            p.validate(),
            Err(ProfileError::DependencyOverride(OverrideError::InvalidId(
                _
            )))
        ));
    }

    #[test]
    fn real_token_setting() {
        let mut p = Profile::new("a", "A", "1.21.1");
        assert!(!serde_json::to_string(&p).unwrap().contains("real_token"));
        let edit = ProfileEdit {
            real_token: Some(true),
            ..Default::default()
        };
        edit.apply(&mut p).unwrap();
        let json = serde_json::to_string(&p).unwrap();
        assert!(json.contains(r#""real_token":true"#));
        assert!(serde_json::from_str::<Profile>(&json).unwrap().real_token);
    }

    #[test]
    fn mod_check_setting() {
        let mut p = sample();
        assert_eq!(p.mod_check, ModCheck::Strict);
        assert!(!serde_json::to_string(&p).unwrap().contains("mod_check"));
        ProfileEdit {
            mod_check: Some(ModCheck::Warn),
            ..Default::default()
        }
        .apply(&mut p)
        .unwrap();
        let json = serde_json::to_string(&p).unwrap();
        assert!(json.contains(r#""mod_check":"warn""#));
        let back: Profile = serde_json::from_str(&json).unwrap();
        assert_eq!(back.mod_check, ModCheck::Warn);
        assert_eq!("OFF".parse::<ModCheck>(), Ok(ModCheck::Off));
        assert!("never".parse::<ModCheck>().is_err());
    }

    #[test]
    fn resolution_parsing() {
        assert_eq!(
            "1920x1080".parse::<Resolution>().unwrap(),
            Resolution {
                width: 1920,
                height: 1080
            }
        );
        assert!("1920".parse::<Resolution>().is_err());
        assert!("axb".parse::<Resolution>().is_err());
    }

    #[test]
    fn java_version_setting() {
        let mut p = sample();
        ProfileEdit {
            java: Some(JavaSetting::Version { major: 21 }),
            ..Default::default()
        }
        .apply(&mut p)
        .unwrap();
        assert_eq!(p.java, JavaSetting::Version { major: 21 });
        assert_eq!(p.java.label(), "Java 21");
        let text = serde_json::to_string(&p).unwrap();
        assert!(
            text.contains(r#""java":{"mode":"version","major":21}"#),
            "{text}"
        );
        let back: Profile = serde_json::from_str(&text).unwrap();
        assert_eq!(back.java, p.java);
        for bad in [0, 7, 100] {
            let err = ProfileEdit {
                java: Some(JavaSetting::Version { major: bad }),
                ..Default::default()
            }
            .apply(&mut p)
            .unwrap_err();
            assert_eq!(err, ProfileError::InvalidJavaVersion(bad));
        }
        assert_eq!(p.java, JavaSetting::Version { major: 21 });
    }

    #[test]
    fn changing_the_minecraft_version_unpins_neoforge_only() {
        let edit = |version: &str| ProfileEdit {
            version: Some(version.into()),
            ..Default::default()
        };
        // Fabric Loader runs on many Minecraft versions: the pin stays.
        let mut fabric = sample();
        edit("1.21.4").apply(&mut fabric).unwrap();
        assert_eq!(fabric.version, "1.21.4");
        assert_eq!(fabric.loader_label(), "Fabric 0.16.9");

        let mut neo = Profile::new("neo", "Neo", "1.21.1");
        neo.loader = Some(LoaderSetting {
            kind: ModLoader::NeoForge,
            version: Some("21.1.268".into()),
        });
        // The same version: nothing changes.
        edit("1.21.1").apply(&mut neo).unwrap();
        assert_eq!(neo.loader_label(), "NeoForge 21.1.268");
        edit("1.21.4").apply(&mut neo).unwrap();
        assert_eq!(neo.loader_label(), "NeoForge (latest)");
        // A new pin in the same edit wins.
        ProfileEdit {
            version: Some("1.21.1".into()),
            loader_version: Some(Some("21.1.200".into())),
            ..Default::default()
        }
        .apply(&mut neo)
        .unwrap();
        assert_eq!(neo.version, "1.21.1");
        assert_eq!(neo.loader_label(), "NeoForge 21.1.200");
    }

    #[test]
    fn library_overrides() {
        let mut p = sample();
        let lwjgl: LibraryKey = "org.lwjgl:lwjgl".parse().unwrap();
        assert!(
            p.set_library_override(LibraryOverride::replace(
                lwjgl.clone(),
                LibrarySource::maven("3.3.4", None)
            ))
            .unwrap()
            .is_none()
        );
        let old = p
            .set_library_override(LibraryOverride::remove(lwjgl.clone()))
            .unwrap();
        assert!(matches!(old.unwrap().change, LibraryChange::Replace { .. }));
        assert_eq!(p.library_overrides.len(), 1);
        p.validate().unwrap();
        let text = serde_json::to_string(&p).unwrap();
        assert!(
            text.contains(
                r#""library_overrides":[{"library":"org.lwjgl:lwjgl","action":"remove"}]"#
            ),
            "{text}"
        );
        assert!(p.duplicate("copy", "Copy").library_overrides.len() == 1);
        p.library_overrides
            .push(LibraryOverride::remove(lwjgl.clone()));
        assert_eq!(
            p.validate().unwrap_err(),
            ProfileError::DuplicateLibraryOverride(lwjgl.clone())
        );
        p.library_overrides.pop();
        assert!(p.remove_library_override(&lwjgl).is_some());
        assert!(p.remove_library_override(&lwjgl).is_none());
        assert!(
            !serde_json::to_string(&p)
                .unwrap()
                .contains("library_overrides")
        );
        assert!(
            p.set_library_override(LibraryOverride::replace(
                lwjgl,
                LibrarySource::maven("../x", None)
            ))
            .is_err()
        );
    }
}

#[cfg(test)]
mod server_tests {
    use super::*;

    #[test]
    fn server_mods_follow_what_works_on_a_server_unless_changed() {
        let mut s = ServerSetting::default();
        let (a, client_only, unknown) = ("modrinth:A", "modrinth:S", "file:x.jar");
        assert!(s.includes(a, Some(true)));
        assert!(!s.includes(client_only, Some(false)));
        assert!(s.includes(unknown, None));

        s.set_included(a, Some(true), false);
        s.set_included(client_only, Some(false), true);
        s.set_included(unknown, None, false);
        assert_eq!(s.left_out, ["file:x.jar", "modrinth:A"]);
        assert_eq!(s.kept, ["modrinth:S"]);
        assert!(!s.includes(a, Some(true)));
        assert!(s.includes(client_only, Some(false)));
        assert!(!s.includes(unknown, None));

        // Back to what the mod suggests: nothing is recorded.
        s.set_included(a, Some(true), true);
        s.set_included(client_only, Some(false), false);
        assert_eq!(s.left_out, ["file:x.jar"]);
        assert!(s.kept.is_empty());
        assert_eq!(shared_mod_key(Some(("modrinth", "A")), "a.jar"), a);
        assert_eq!(shared_mod_key(None, "x.jar"), unknown);
    }

    #[test]
    fn server_setting_round_trips_and_is_checked() {
        let mut p = Profile::new("p", "P", "1.21.1");
        p.server = Some(ServerSetting {
            max_memory_mb: Some(2048),
            left_out: vec!["modrinth:A".into()],
            ..ServerSetting::default()
        });
        let json = serde_json::to_string(&p).unwrap();
        assert!(json.contains(r#""server":{"java":{"mode":"auto"},"max_memory_mb":2048,"left_out":["modrinth:A"]}"#), "{json}");
        let back: Profile = serde_json::from_str(&json).unwrap();
        assert_eq!(back, p);
        p.validate().unwrap();
        p.server.as_mut().unwrap().max_memory_mb = Some(1);
        assert!(p.validate().is_err());
        let plain = serde_json::to_string(&Profile::new("p", "P", "1.21.1")).unwrap();
        assert!(!plain.contains("server"));
    }

    #[test]
    fn server_git_setting_is_its_own() {
        let mut p = Profile::new("p", "P", "1.21.1");
        p.git = Some(GitSetting::default());
        p.server = Some(ServerSetting {
            git: Some(GitSetting {
                push: true,
                remote: "server-backup".into(),
            }),
            ..ServerSetting::default()
        });
        let json = serde_json::to_string(&p).unwrap();
        assert!(
            json.contains(r#""git":{"push":true,"remote":"server-backup"}"#),
            "{json}"
        );
        let back: Profile = serde_json::from_str(&json).unwrap();
        assert_eq!(back, p);
        p.validate().unwrap();
        p.server.as_mut().unwrap().git.as_mut().unwrap().remote = "bad name".into();
        assert!(p.validate().is_err());

        let d = p.duplicate("copy", "Copy");
        assert_eq!(d.git, None);
        assert_eq!(d.server.as_ref().map(|s| s.git.clone()), Some(None));
    }
}
