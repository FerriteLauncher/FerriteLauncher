//! High-level API: "install this version and start it for this player".
//!
//! Front ends (the CLI now, a gpui window later) only talk to
//! [`Launcher`]. It wires together installation, Java selection,
//! sessions, argument building and process spawning, and reports what it
//! is doing through [`LaunchEvent`]s so a UI can render progress.
//!
//! Launch profiles (`ferrite-profile`) plug in through
//! [`LauncherConfig::apply_profile`], [`Launcher::profiles`] and
//! [`Launcher::prepare_profile`].
//!
//! Mods for profiles with a mod loader come from Modrinth and CurseForge
//! through [`Launcher::mods`], which returns a `ferrite-mods`
//! [`ModManager`] for the profile's game directory and target.
//!
//! The mods of a game directory are checked against each other and the
//! game with [`Launcher::check_mods`] (on demand, installs nothing) and
//! [`Launcher::check_before_launch`] (after [`Launcher::prepare`], as
//! [`LauncherConfig::mod_check`] says), both returning a
//! `ferrite_mods::check` [`ModCheckReport`].
//!
//! With [`LauncherConfig::sandbox`] set, the game is started inside the
//! sandbox of `ferrite-sandbox` / `ferrite-confine`: [`Launcher::command`]
//! builds the policy from the files of the launch and fails when the OS
//! cannot enforce it, so a sandboxed profile never starts unprotected.
//!
//! Modpacks (Modrinth `.mrpack`, CurseForge zips) become new profiles
//! through [`Launcher::open_modpack`], [`Launcher::plan_modpack`] and
//! [`Launcher::import_modpack`] (see the `modpack` module).
//!
//! The mods behind a problem are searched by starting the game with parts
//! of them, in a copy of the game directory (see the `culprit` module and
//! [`Launcher::new_culprit_search`]).
//!
//! Playing is for owners of the game: [`Launcher::command`], which every
//! start goes through, refuses an offline session until a signed-in
//! Microsoft account is confirmed to own Minecraft
//! ([`Launcher::require_owner`]).
//!
//! A profile with a git setting has its game directory committed by
//! [`Launcher::launch`] right before the game starts and by
//! [`Launcher::after_exit`] once it has exited (see the `history` module
//! and [`Launcher::enable_history`]). [`Launcher::go_back`] puts it back as
//! it was in one of the commits (see the `going_back` module).

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use ferrite_accounts::auth::{
    AuthError, MicrosoftAuth, MicrosoftLogin, OfflineError, Session, UserType,
};
use ferrite_accounts::{
    Account, Accounts, AccountsError, Keychain, MicrosoftProfile, TokenStore, TokenStoreError,
    Tokens,
};
use ferrite_install::{Endpoints, InstallError, InstallEvent, InstalledVersion, Installer};
use ferrite_java::jre::{JreError, RuntimeProvisioner};
use ferrite_java::{JavaInstall, JavaMemory};
use ferrite_launch_args::{ArgsError, LaunchContext, Player};
use ferrite_loaders::{BoxError, LoaderError, LoaderEvent, Loaders};
use ferrite_meta::rules::Environment;
use ferrite_mods::model::ModProvider;
pub use ferrite_mods::model::Target;
use ferrite_net::Client;
use ferrite_net::download::{CancelToken, Downloader, Progress};
use ferrite_paths::Layout;
use ferrite_process::{GameProcess, LaunchSpec, LineHandler, ProcessError};
use ferrite_sandbox::{GameFiles, Host};
use ferrite_sources::curseforge::CurseForge;
use ferrite_sources::modrinth::Modrinth;

pub use ferrite_confine::{
    Sandbox, SandboxError, Support as SandboxSupport, run_if_asked as run_sandbox_helper_if_asked,
    support as sandbox_support,
};
pub use ferrite_git::{
    CommitInfo, DEFAULT_GITIGNORE, Git, GitError, Repo, is_managed as is_under_git, redact_url,
};
pub use ferrite_install::Stage;
pub use ferrite_launch_args::QuickPlay;
pub use ferrite_loaders::{LoaderEndpoints, LoaderKind, LoaderRequest};
pub use ferrite_mods::check::{
    CheckedJar, CheckedMod, Dropped, Effect as OverrideEffect, Environment as ModEnvironment,
    Found, Issue as ModIssue, OverrideUse, Problem as ModProblem, Report as ModCheckReport,
    Severity,
};
pub use ferrite_mods::culprit::{
    Attempt as CulpritAttempt, Culprit, Next as CulpritNext, Outcome as CulpritOutcome,
    Part as CulpritPart, Purpose as CulpritPurpose, Rules as CulpritRules,
    Suspects as CulpritSuspects, Trial as CulpritTrial, Verdict as CulpritVerdict,
};
pub use ferrite_mods::overrides::{
    STATE_FILE as OVERRIDES_STATE_FILE, SyncError as OverridesError, SyncReport as OverridesReport,
    file_for as overrides_file_for,
};
pub use ferrite_mods::switch;
pub use ferrite_mods::undo::{UndoPlan, UndoStep, UpdateRun};
pub use ferrite_mods::{
    Channel, DependencyKind, InstallPlan, InstallRequest, InstalledMod, Latest, ModFile,
    ModManager, ModManifest, ModSource, ModVersion, ModsError, PlannedMod, Project, ProviderError,
    Removed, SearchPage, ShownVersions, SwitchedOn, Update, UpdateCheck, is_update, pick_version,
};
pub use ferrite_profile::{
    DEFAULT_GIT_REMOTE, DependencyOverride, FolderCandidate, FolderProblem, FolderProblemKind,
    GameDir, GitSetting, Heap, HeapSource, IconColor, JavaSetting, LibraryChange, LibraryKey,
    LibraryOverride, LibraryOverrideError, LibraryOverrides, LibrarySource, LoaderSetting,
    MEMORY_RANGE_MB, ModCheck, ModLoader, OverrideError, Overrides, PlayTime, Profile,
    ProfileDefaults, ProfileEdit, ProfileError, ProfileIcon, ProfileTab, Resolution, ServerSetting,
    shared_mod_key,
};

mod crash_cause;
mod culprit;
mod files;
#[cfg(target_os = "linux")]
pub mod game_libraries;
mod going_back;
mod history;
mod jars;
mod libraries;
mod migrate;
mod mirror;
mod mod_check;
mod mod_fix;
mod mod_guard;
mod mod_list;
mod mod_projects;
mod mod_undo;
mod mod_update;
mod modpack;
mod overrides;
mod own_files;
mod packs;
mod server;
mod token;
mod trust;
mod versions;
pub use crash_cause::{
    Basis as CrashBasis, CauseKind, CrashCause, CrashExplanation, CrashMod, CrashRecord, Fix,
    FixPlace,
};
pub use culprit::{
    AnsweredBy, CulpritError, CulpritOptions, CulpritProblem, CulpritSearch, CulpritStart,
    ModsChange, SearchedJar,
};
pub use ferrite_confine::{
    NetworkChange, can_follow_network_rules, can_watch as can_watch_games, change_network,
    network_change, network_helper, tells_connections,
};
pub use ferrite_migrate::copy::{
    CopyError, Progress as CopyProgress, RESERVE_BYTES, size as size_text,
};
pub use ferrite_migrate::launchers::{Install, Instance, Kind as LauncherKind, NotTaken};
pub use ferrite_migrate::survey::{Amount, LeftOut as NotCopied, Part, Reason as NotCopiedReason};
pub use ferrite_mod_project::{
    JarPattern, ModProject, ModProjects, ProjectError as ModProjectError, ProjectSettings,
    Source as ProjectSource, suggest as suggest_mod_project,
};
pub use ferrite_modpack::Runs as PackRuns;
pub use ferrite_modpack::import::{
    Downloads, FillReport, Filling, ImportEvent, ImportPlan, PackRecord,
};
use ferrite_modpack::installed::PackRecords;
pub use ferrite_modpack::installed::{
    self as modpacks, ADDED_FILE as ADDED_MODPACKS_FILE, Modpack,
};
pub use ferrite_mods::jars::{JarFile, LeavingJar, PlannedJar, SameMod};
pub use ferrite_multiplayer::list::{Server as ListedServer, ServerList, ServerListError};
pub use ferrite_packs::model::{InstalledPack, PackKind, PackManifest};
pub use ferrite_packs::options::{OptionsError as PackOptionsError, ShaderMod, ShaderSelection};
pub use ferrite_packs::{
    AddRequest as PackAddRequest, LocalAdd, LocalPack, PackManager, PackPlan, PackUpdate,
    PacksError, PlannedPack, RemovedPack, UpdateCheck as PackUpdateCheck, pick_pack_version,
};
pub use ferrite_profile::groups::{Group, Grouped, group_key, grouped, grouped_in};
pub use ferrite_profile::icon::SYMBOLS as ICON_SYMBOLS;
pub use ferrite_profile::memory::{Fit, java_decides, most_that_fits};
pub use ferrite_profile::order::{Order, Spot};
pub use ferrite_profile::play_time::GameClock;
pub use ferrite_profile::store::{Deleted, FolderChoice, ProfileList, ProfileStore, ProfilesError};
use ferrite_sandbox::Watch;
pub use ferrite_sandbox::access;
pub use ferrite_sandbox::network::{
    Counts, GAME_SERVICES, NetworkAccess, NetworkRule, NetworkRules, NetworkSettings, Protocol,
    Site, Verdict,
};
pub use ferrite_sandbox::settings::{Level as OldSandboxLevel, SandboxChoice, SandboxSettings};
pub use ferrite_sandbox::{FolderRefused, Protection, SharedFolder};
pub use ferrite_sources::ModpackQuery;
pub use ferrite_sources::{PageOf, details, project_page};
pub use ferrite_templates::{
    Item as TemplateItem, ItemKind as TemplateItemKind, Settings as TemplateSettings, Template,
    TemplateError, TemplateList, TemplateStore, TemplatesError,
};
pub use ferrite_worlds::{World, WorldsError};
pub use files::{
    AddedFile, AddedFiles, FileKind, FileNews, FileWay, OfferedFile, OfferedFiles, is_cancelled,
    is_modpack_file,
};
pub use going_back::{
    GoingBack, HistoryCommit, HistoryPart, ItemChange, PartChange, VersionChange, WentBack,
    WorldChange,
};
pub use history::{
    HistoryEvent, HistoryKind, HistoryStart, PROFILE_SNAPSHOT_FILE, PendingPush, SERVER_GITIGNORE,
    SETTING_SNAPSHOT_FILE,
};
pub use jars::{JarNews, JarWay, OfferedJar, OfferedJars};
pub use libraries::{LibraryLine, LibraryProbe, ProfileLibraries};
pub use migrate::{
    MigrateChoice, MigrateError, MigrateEvent, MigratePlan, Migrated, ModsChoice, MovedPack,
    Recognised, lacks_play_time,
};
pub use mirror::Copied;
pub use mod_fix::{CheckFix, CheckFixes, FixPlan, NoFix, fixes, loader_version_fits};
pub use mod_guard::{ModChanges, ModGuardError, PutBack as ModsPutBack};
pub use mod_list::{
    ExportLeftOut, ExportLeftOutReason, ExportListed, ExportReference, ModListApplied,
    ModListError, ModListExport, ModListFormat, ModListImport, ModListKept, ModListManual,
    ModListOtherVersion,
};
pub use mod_projects::{ProjectBuild, ProjectState};
pub use mod_undo::ModUndo;
pub use mod_update::{Along, ModUpdate};
pub use modpack::{
    BlockedFile, LeftOut, LeftOutReason, MODPACK_RECORD_FILE, ModpackError, ModpackUpdate,
    OpenedPack, PackFile, PackFormat, PackInfo, PackLoader, PackMemory, PackPath, PackSide,
    PackSource, pack_reference,
};
pub use own_files::OwnFiles;
pub use packs::{ShaderModPlan, ShaderSupport, pack_exists};
pub use server::{ServerEvent, ServerState, ServerStep};
use token::AsksRelay;
pub use versions::VersionCheck;

pub const LAUNCHER_NAME: &str = "ferrite";
pub const LAUNCHER_VERSION: &str = env!("CARGO_PKG_VERSION");

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum JavaChoice {
    /// Use an installed Mojang runtime, then a suitable system Java, then
    /// download the Mojang runtime (if allowed).
    Auto,
    /// Use this `java` executable.
    Path(PathBuf),
    /// Use a Java of exactly this major version: an installed Mojang
    /// runtime or system Java, then the Mojang runtime of that version
    /// (downloaded if allowed).
    Version(u32),
}

impl From<&JavaSetting> for JavaChoice {
    fn from(setting: &JavaSetting) -> Self {
        match setting {
            JavaSetting::Auto => JavaChoice::Auto,
            JavaSetting::Path { path } => JavaChoice::Path(path.clone()),
            JavaSetting::Version { major } => JavaChoice::Version(*major),
        }
    }
}

/// Where mods come from, and the CurseForge API key.
#[derive(Clone, PartialEq, Eq)]
pub struct ModEndpoints {
    pub modrinth_url: String,
    pub curseforge_url: String,
    /// CurseForge only answers requests with an API key. The launcher
    /// ships none; without one, CurseForge calls fail with a clear error.
    pub curseforge_api_key: Option<String>,
}

impl Default for ModEndpoints {
    fn default() -> Self {
        Self {
            modrinth_url: ferrite_sources::modrinth::API_URL.to_owned(),
            curseforge_url: ferrite_sources::curseforge::API_URL.to_owned(),
            curseforge_api_key: None,
        }
    }
}

impl std::fmt::Debug for ModEndpoints {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ModEndpoints")
            .field("modrinth_url", &self.modrinth_url)
            .field("curseforge_url", &self.curseforge_url)
            .field(
                "curseforge_api_key",
                &self.curseforge_api_key.as_ref().map(|_| "<set>"),
            )
            .finish()
    }
}

#[derive(Debug, Clone)]
pub struct LauncherConfig {
    pub root: PathBuf,
    /// Defaults to `<root>/game`.
    pub game_dir: Option<PathBuf>,
    pub endpoints: Endpoints,
    pub loader_endpoints: LoaderEndpoints,
    pub mod_endpoints: ModEndpoints,
    pub runtime_index_url: String,
    /// Base address of Minecraft services (sign-in, skins, capes).
    pub services_url: String,
    pub java: JavaChoice,
    pub download_runtime: bool,
    /// Maximum heap in MiB (`-Xmx`).
    pub max_memory_mb: Option<u32>,
    /// Maximum heap of the profiles that have none of their own.
    pub default_memory_mb: Option<u32>,
    /// The memory of this computer in MiB, if known.
    pub computer_memory_mb: Option<u32>,
    pub resolution: Option<(u32, u32)>,
    pub demo: bool,
    /// Go straight into a world or server when the game starts.
    pub quick_play: Option<QuickPlay>,
    pub extra_jvm_args: Vec<String>,
    pub extra_game_args: Vec<String>,
    pub concurrency: usize,
    /// Which versions of mods and modpacks there are to choose from.
    pub shown_versions: ShownVersions,
    /// What the game is kept from. Without the account's token it gets a
    /// stand-in ([`Launcher::launch`]).
    pub sandbox: SandboxSettings,
    /// What [`Launcher::check_before_launch`] does.
    pub mod_check: ModCheck,
    /// Whether the checksums of game files that are already there are
    /// compared before a launch ([`Installer::verify_files`]).
    pub verify_files: bool,
    /// Mod relations the loader is told to ignore
    /// ([`Launcher::apply_dependency_overrides`]).
    pub dependency_overrides: Overrides,
    /// Changes to the libraries of the version that is launched
    /// ([`Launcher::prepare`]).
    pub library_overrides: LibraryOverrides,
    /// The git program used for profile histories.
    pub git: Git,
    /// The profile whose game directory is committed before the launch
    /// and after the game exits; `None` for no git history.
    pub history: Option<Profile>,
}

impl LauncherConfig {
    pub fn new(root: impl Into<PathBuf>) -> Self {
        Self {
            root: root.into(),
            game_dir: None,
            endpoints: Endpoints::default(),
            loader_endpoints: LoaderEndpoints::default(),
            mod_endpoints: ModEndpoints::default(),
            runtime_index_url: ferrite_java::jre::RUNTIME_INDEX_URL.to_owned(),
            services_url: ferrite_accounts::auth::microsoft::SERVICES_URL.to_owned(),
            java: JavaChoice::Auto,
            download_runtime: true,
            max_memory_mb: None,
            default_memory_mb: None,
            computer_memory_mb: ferrite_process::computer_memory_mb(),
            resolution: None,
            demo: false,
            quick_play: None,
            extra_jvm_args: Vec::new(),
            extra_game_args: Vec::new(),
            concurrency: 16,
            shown_versions: ShownVersions::default(),
            sandbox: SandboxSettings::default(),
            mod_check: ModCheck::Strict,
            verify_files: true,
            dependency_overrides: Overrides::default(),
            library_overrides: LibraryOverrides::default(),
            git: Git::default(),
            history: None,
        }
    }

    /// Read the settings that all profiles share, which
    /// [`LauncherConfig::apply_profile`] uses.
    pub fn read_profile_defaults(&mut self) -> Result<(), ProfilesError> {
        let store = ProfileStore::new(Layout::new(&self.root));
        self.default_memory_mb = store.defaults()?.max_memory_mb;
        Ok(())
    }

    /// Take over the launch settings of `profile`: game directory, Java,
    /// memory (its own or the default for all), window size, extra
    /// arguments, sandbox, mods check, checksums of the game files,
    /// dependency and library overrides and git history. Settings that are not part of a profile (endpoints,
    /// Quick Play, demo mode) stay as they are.
    pub fn apply_profile(&mut self, profile: &Profile) {
        self.game_dir = Some(profile.game_dir_path(&Layout::new(&self.root)));
        self.java = JavaChoice::from(&profile.java);
        self.download_runtime = profile.download_java;
        let heap = profile.heap(self.default_memory_mb);
        self.max_memory_mb = heap.max_mb;
        self.resolution = profile.resolution.map(|r| (r.width, r.height));
        self.extra_jvm_args = heap
            .min_mb
            .map(|mb| format!("-Xms{mb}M"))
            .into_iter()
            .chain(profile.jvm_args.iter().cloned())
            .collect();
        self.extra_game_args = profile.game_args.clone();
        self.sandbox = profile.sandbox.clone();
        self.mod_check = profile.mod_check;
        self.verify_files = profile.verify_files;
        self.dependency_overrides = profile.overrides();
        self.library_overrides = profile.library_overrides();
        self.history = profile.git.is_some().then(|| profile.clone());
    }
}

/// The loader install request for a profile, if it uses a mod loader.
pub fn profile_loader(profile: &Profile) -> Option<(LoaderKind, Option<String>)> {
    profile.loader.as_ref().map(|l| {
        let kind = match l.kind {
            ModLoader::Fabric => LoaderKind::Fabric,
            ModLoader::NeoForge => LoaderKind::NeoForge,
        };
        (kind, l.version.clone())
    })
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LaunchEvent {
    Install(InstallEvent),
    /// Mod loader installation.
    Loader(LoaderEvent),
    /// Looking for a Java that fits: each one not known yet is run once,
    /// which can take seconds.
    CheckingJava,
    /// Downloading a Java runtime component.
    RuntimeDownload(String, Progress),
    JavaSelected(JavaInstall),
    /// The game will run in a sandbox; one line describing it.
    Sandboxed(String),
    /// The command about to run, with the access token redacted.
    Launching(Vec<String>),
    /// Dependency overrides written for this launch (`mod:dependency`).
    DependencyOverrides(Vec<String>),
    /// Git history of the profile's game directory.
    History(HistoryEvent),
    Warning(String),
}

/// Errors of the launcher. The texts name no commands or buttons; front
/// ends add what to do (see `ferrite_app::problems::Hint`).
#[derive(Debug, thiserror::Error)]
pub enum LauncherError {
    #[error(transparent)]
    Install(#[from] InstallError),
    #[error("Java runtime")]
    Runtime(#[from] JreError),
    #[error("the Java at {path} could not be used")]
    Java {
        path: PathBuf,
        #[source]
        source: ferrite_java::JavaError,
    },
    #[error("no Java {0} runtime found")]
    NoJava(u32),
    #[error(
        "Java {version} ({path}) stops at once in the sandbox of Windows: Java 24 to 25.0.4 look into every folder above their own, which the sandbox keeps from the game. Use Java 25.0.5 or newer, such as the one Ferrite downloads, or turn the sandbox off for this profile"
    )]
    JavaNotForTheSandbox { version: String, path: PathBuf },
    #[error(transparent)]
    Loader(#[from] LoaderError),
    #[error(transparent)]
    Args(#[from] ArgsError),
    #[error(transparent)]
    Process(#[from] ProcessError),
    /// For a rule about the path of an encrypted connection.
    #[error(
        "the game cannot be made to trust the sandbox, which a rule about a path on an https address needs: {0}"
    )]
    Trust(String),
    #[error("the part of Ferrite that keeps the account's token from the game could not start")]
    Relay(#[source] std::io::Error),
    #[error(transparent)]
    Auth(#[from] AuthError),
    #[error(transparent)]
    Offline(#[from] OfflineError),
    #[error(
        "offline play needs a signed-in Microsoft account that is confirmed to own Minecraft: Java Edition"
    )]
    OfflineNeedsOwner,
    #[error("the sign-in of {0} did not confirm that it owns Minecraft: Java Edition")]
    OwnershipNotConfirmed(String),
    #[error(transparent)]
    Accounts(#[from] AccountsError),
    #[error(transparent)]
    Tokens(#[from] TokenStoreError),
    #[error("no stored sign-in for {0} in the keychain")]
    SignInAgain(String),
    #[error(transparent)]
    Profiles(#[from] ProfilesError),
    /// The next launch finds it.
    #[error("the game folder of {0:?} got another name meanwhile; start the game again")]
    FolderRenamed(String),
    #[error(transparent)]
    Templates(#[from] TemplatesError),
    #[error(transparent)]
    Sandbox(#[from] SandboxError),
    #[error(transparent)]
    Mods(#[from] ModsError),
    #[error(transparent)]
    Packs(#[from] PacksError),
    #[error("game settings")]
    PackOptions(#[from] PackOptionsError),
    #[error(
        "neither Iris nor Oculus has a release on Modrinth for {0}, so shader packs cannot load in this profile"
    )]
    NoShaderMod(String),
    #[error("profile {0:?} has no mod loader; set one (Fabric or NeoForge) to add mods")]
    NoModLoader(String),
    #[error("the version of profile {0:?} is not installed yet")]
    NotInstalled(String),
    #[error("could not read the library {path}")]
    LocalLibrary {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },
    #[error("could not find out which Minecraft version {alias:?} is: {message}")]
    VersionAlias { alias: String, message: String },
    #[error("could not read the mods folder {path}")]
    ModsFolder {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },
    #[error("dependency overrides")]
    Overrides(#[from] ferrite_mods::overrides::SyncError),
    #[error("the mods check found {}; the game was not started", .0.summary())]
    ModCheckFailed(Box<ModCheckReport>),
    #[error("git history")]
    Git(#[from] GitError),
    #[error("git remote {0:?} has no URL")]
    NoGitRemote(String),
    #[error("there is no commit {0:?} in the history")]
    NoCommit(String),
    #[error("nothing of what was chosen is different from then")]
    NothingToGoBack,
    #[error("the game of {0:?} is running; its files can go back once it has ended")]
    GameRunning(String),
    #[error("the server of {0:?} is running; its files can go back once it has stopped")]
    ServerRunning(String),
    #[error(
        "the world {0:?} cannot go back: files of it are left out of the history now, so how it is could not be kept"
    )]
    WorldLeftOut(String),
    #[error("could not write the profile's settings to {path}")]
    Snapshot {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },
    #[error("modpack")]
    Modpack(#[from] ModpackError),
    /// Moving from another launcher.
    #[error(transparent)]
    Migrate(#[from] MigrateError),
    #[error("mod list")]
    ModList(#[from] ModListError),
    #[error("could not find which {loader} version runs Minecraft {minecraft}: {message}")]
    ListLoader {
        loader: &'static str,
        minecraft: String,
        message: String,
    },
    #[error(
        "the author of the modpack {title} does not allow downloads outside CurseForge; \
         download its zip yourself{} and import the file",
        page_url.as_deref().map(|u| format!(" from {u}")).unwrap_or_default()
    )]
    PackNotDownloadable {
        title: String,
        page_url: Option<String>,
    },
    #[error(transparent)]
    Server(#[from] ferrite_server::ServerError),
    #[error("profile {0:?} has no server")]
    NoServer(String),
    /// The game's list of multiplayer servers.
    #[error(transparent)]
    ServerList(#[from] ServerListError),
    /// The singleplayer worlds of a game directory.
    #[error(transparent)]
    Worlds(#[from] WorldsError),
    #[error(
        "the sandbox of this profile blocks the network, so the game cannot join a server; change that in its sandbox settings"
    )]
    SandboxBlocksServer,
    /// Mods that are built from a project of the user's.
    #[error(transparent)]
    ModProject(#[from] ferrite_mod_project::ProjectError),
    #[error(
        "the project in {folder} cannot be built: a game may write to {by}, and could change what the build runs outside of its sandbox; move the project elsewhere"
    )]
    ProjectInReach { folder: PathBuf, by: PathBuf },
    /// Noting the mods of a sandboxed game, or putting them back.
    #[error(transparent)]
    ModGuard(mod_guard::ModGuardError),
    #[error("the sandbox cannot let the game use {path}: {why}")]
    SandboxFolder { path: PathBuf, why: FolderRefused },
    #[error(
        "the folder {0} that the sandbox lets the game use is not there; take it off the list or put it back"
    )]
    SandboxFolderMissing(PathBuf),
    /// The search for the mods behind a problem.
    #[error(transparent)]
    Culprit(#[from] CulpritError),
    #[error("downloading the server files failed")]
    ServerDownload(#[source] ferrite_net::download::DownloadError),
    #[error("cancelled")]
    Cancelled,
}

/// The warning for a profile whose Java version is not the one the
/// Minecraft version asks for.
pub fn java_mismatch(required: u32, chosen: u32) -> String {
    if chosen < required {
        format!(
            "this version needs Java {required}; the profile is set to Java {chosen}, which most likely cannot start it"
        )
    } else {
        format!("this version asks for Java {required}; the profile is set to Java {chosen}")
    }
}

/// Whether `java` can start in the sandbox of Windows, if the game is to
/// run in it (see [`ferrite_sandbox::java_lists_the_folders_above_itself`]).
fn java_for_sandbox(java: &JavaInstall, windows_sandbox: bool) -> Result<(), LauncherError> {
    if windows_sandbox && ferrite_sandbox::java_lists_the_folders_above_itself(&java.version) {
        return Err(LauncherError::JavaNotForTheSandbox {
            version: java.version.clone(),
            path: java.executable.clone(),
        });
    }
    Ok(())
}

/// What the games of profiles created from now on are kept from: the files and
/// the token on Linux, when this computer can enforce it, and nothing
/// elsewhere. On Windows and macOS the sandbox stays something to turn on
/// until 3D graphics and sound in it have been tried on real machines.
/// Profiles that are there keep their own settings.
pub fn new_profile_sandbox() -> SandboxSettings {
    let sandbox = SandboxSettings::recommended();
    if cfg!(target_os = "linux") && sandbox_support(sandbox.protection()).available {
        sandbox
    } else {
        SandboxSettings::default()
    }
}

/// Write `bytes` to a new file at `path`, in place of what is there. A link
/// there is replaced, not followed.
fn write_fresh(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    use std::io::Write as _;
    match std::fs::remove_file(path) {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => return Err(e),
        _ => {}
    }
    let mut file = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(path)?;
    file.write_all(bytes)
}

/// The game process to start: what to run, and the sandbox around it.
#[derive(Debug)]
pub struct GameCommand {
    pub spec: LaunchSpec,
    pub sandbox: Option<Sandbox>,
    /// What will not work in the game, for the launch log.
    pub warnings: Vec<String>,
}

impl GameCommand {
    /// How the process must be started, after telling what will not work in
    /// the game, what the sandbox does and what it cannot do.
    pub fn isolation(&self, on_event: &(dyn Fn(LaunchEvent) + Sync)) -> ferrite_process::Isolation {
        for w in &self.warnings {
            on_event(LaunchEvent::Warning(w.clone()));
        }
        let Some(sandbox) = &self.sandbox else {
            return ferrite_process::Isolation::None;
        };
        on_event(LaunchEvent::Sandboxed(sandbox.summary()));
        for w in sandbox.warnings() {
            on_event(LaunchEvent::Warning(format!("sandbox: {w}")));
        }
        sandbox.isolation()
    }
}

/// An installed version together with the Java that will run it.
#[derive(Debug, Clone)]
pub struct Prepared {
    pub installed: InstalledVersion,
    pub java: JavaInstall,
}

pub struct Launcher {
    config: LauncherConfig,
    client: Client,
    layout: Layout,
    env: Environment,
    /// The push started before the current game, if any.
    pending_push: Mutex<history::PendingPush>,
    /// Where Microsoft account tokens are kept.
    tokens: Arc<dyn TokenStore>,
}

impl Launcher {
    pub fn new(config: LauncherConfig) -> Self {
        let client =
            Client::default_with_user_agent(&format!("{LAUNCHER_NAME}/{LAUNCHER_VERSION}"));
        Self::with_client(config, client)
    }

    /// Use a custom HTTP client (tests, proxies, mirrors).
    pub fn with_client(config: LauncherConfig, client: Client) -> Self {
        let layout = Layout::new(&config.root);
        Self {
            config,
            client,
            layout,
            env: Environment::current(),
            pending_push: Mutex::new(history::PendingPush::default()),
            tokens: Arc::new(Keychain::default()),
        }
    }

    /// Keep account tokens in `store` instead of the system keychain
    /// (tests, or programs that must not touch the keychain).
    pub fn with_token_store(mut self, store: Arc<dyn TokenStore>) -> Self {
        self.tokens = store;
        self
    }

    pub fn config(&self) -> &LauncherConfig {
        &self.config
    }

    pub fn layout(&self) -> &Layout {
        &self.layout
    }

    pub fn client(&self) -> &Client {
        &self.client
    }

    pub fn game_dir(&self) -> PathBuf {
        self.config
            .game_dir
            .clone()
            .unwrap_or_else(|| self.layout.default_game_dir())
    }

    pub fn installer(&self) -> Installer {
        Installer::new(
            self.client.clone(),
            self.layout.clone(),
            self.config.endpoints.clone(),
            self.env.clone(),
        )
        .concurrency(self.config.concurrency)
        .verify_files(self.config.verify_files)
    }

    pub fn loaders(&self) -> Loaders {
        Loaders::new(
            self.client.clone(),
            self.layout.clone(),
            self.config.loader_endpoints.clone(),
        )
        .concurrency(self.config.concurrency)
        .verify_files(self.config.verify_files)
    }

    /// Install a mod loader and return the version id to launch.
    ///
    /// `latest-release` / `latest-snapshot` are accepted as the Minecraft
    /// version. For NeoForge, the vanilla version is installed and a Java
    /// runtime picked first, because the installer steps need both.
    pub fn install_loader(
        &self,
        request: &LoaderRequest,
        cancel: &CancelToken,
        on_event: &(dyn Fn(LaunchEvent) + Sync),
    ) -> Result<String, LauncherError> {
        let mut request = request.clone();
        if let Some(mc) = &request.minecraft {
            if let Ok((manifest, _)) = self.installer().manifest() {
                request.minecraft = Some(manifest.resolve_alias(mc).to_owned());
            }
        }
        let vanilla = |minecraft: &str| -> Result<(PathBuf, PathBuf), BoxError> {
            let installed =
                self.installer()
                    .install(minecraft, &self.game_dir(), cancel, &|e| {
                        on_event(LaunchEvent::Install(e))
                    })?;
            let java = self.resolve_java(&installed, cancel, on_event)?;
            on_event(LaunchEvent::JavaSelected(java.clone()));
            Ok((installed.client_jar, java.executable))
        };
        Ok(self.loaders().install(&request, &vanilla, cancel, &|e| {
            on_event(LaunchEvent::Loader(e))
        })?)
    }

    /// Like [`Launcher::prepare`], installing `loader` on top of the
    /// Minecraft version `version` first when one is given.
    pub fn prepare_with_loader(
        &self,
        version: &str,
        loader: Option<(LoaderKind, Option<String>)>,
        cancel: &CancelToken,
        on_event: &(dyn Fn(LaunchEvent) + Sync),
    ) -> Result<Prepared, LauncherError> {
        self.check_quick_play()?;
        let Some((kind, loader_version)) = loader else {
            return self.prepare(version, cancel, on_event);
        };
        let request = LoaderRequest {
            kind,
            minecraft: Some(version.to_owned()),
            version: loader_version,
        };
        let id = self.install_loader(&request, cancel, on_event)?;
        if cancel.is_cancelled() {
            return Err(LauncherError::Cancelled);
        }
        self.prepare(&id, cancel, on_event)
    }

    /// Reads the versions of Javas, running only those that are new or
    /// changed since the last time.
    fn java_memory(&self) -> JavaMemory {
        JavaMemory::new(self.layout.java_memory_file())
    }

    /// Read the versions of every Java a launch might look at, so that
    /// the launch finds them remembered. Meant for a thread of its own
    /// after start-up; a launch meanwhile waits only for the Java being
    /// run at that moment. Javas that do not start are passed over.
    pub fn remember_javas(&self) {
        let memory = self.java_memory();
        // The Mojang runtimes first: launches prefer them.
        for (_, exe) in self.provisioner().installed_all() {
            let _ = memory.probe(&exe);
        }
        memory.discover(&[]);
    }

    fn probe_java(&self, path: &Path) -> Result<JavaInstall, LauncherError> {
        self.java_memory()
            .probe(path)
            .map_err(|source| LauncherError::Java {
                path: path.to_path_buf(),
                source,
            })
    }

    fn provisioner(&self) -> RuntimeProvisioner {
        RuntimeProvisioner::new(
            self.client.clone(),
            self.layout.clone(),
            self.config.runtime_index_url.clone(),
        )
    }

    /// Install the version (with the configured library overrides
    /// applied) and pick a Java runtime for it.
    pub fn prepare(
        &self,
        version: &str,
        cancel: &CancelToken,
        on_event: &(dyn Fn(LaunchEvent) + Sync),
    ) -> Result<Prepared, LauncherError> {
        let installed = self
            .installer()
            .library_overrides(self.config.library_overrides.clone())
            .install(version, &self.game_dir(), cancel, &|e| {
                on_event(LaunchEvent::Install(e))
            })?;
        if cancel.is_cancelled() {
            return Err(LauncherError::Cancelled);
        }
        let java = self.resolve_java(&installed, cancel, on_event)?;
        on_event(LaunchEvent::JavaSelected(java.clone()));
        Ok(Prepared { installed, java })
    }

    fn resolve_java(
        &self,
        installed: &InstalledVersion,
        cancel: &CancelToken,
        on_event: &(dyn Fn(LaunchEvent) + Sync),
    ) -> Result<JavaInstall, LauncherError> {
        self.resolve_java_with(
            &self.config.java,
            installed.java_major(),
            installed.java_component(),
            cancel,
            on_event,
        )
    }

    /// The Java for a version that asks for Java `required` (in the Mojang
    /// runtime `component`), as `choice` says.
    fn resolve_java_with(
        &self,
        choice: &JavaChoice,
        required: u32,
        component: &str,
        cancel: &CancelToken,
        on_event: &(dyn Fn(LaunchEvent) + Sync),
    ) -> Result<JavaInstall, LauncherError> {
        on_event(LaunchEvent::CheckingJava);
        match choice {
            JavaChoice::Path(path) => {
                let java = self.probe_java(path)?;
                self.check_java_for_sandbox(&java)?;
                if java.major != required {
                    on_event(LaunchEvent::Warning(format!(
                        "version wants Java {required} but {} is Java {}",
                        path.display(),
                        java.major
                    )));
                }
                Ok(java)
            }
            JavaChoice::Auto => self.find_java(
                required,
                Some(component.to_owned()),
                false,
                cancel,
                on_event,
            ),
            JavaChoice::Version(major) => {
                let major = *major;
                if major != required {
                    on_event(LaunchEvent::Warning(java_mismatch(required, major)));
                }
                // The version's own runtime component holds the right
                // Java when the versions agree; otherwise the index is
                // asked which component holds `major`.
                let component = (major == required).then(|| component.to_owned());
                self.find_java(major, component, true, cancel, on_event)
            }
        }
    }

    /// Find a Java for `major`: the Mojang runtime `component` if it is
    /// installed, then (with `exact`) any installed Mojang runtime of that
    /// version, then a system Java, then a download of `component` (or,
    /// with no component, of the one the runtime index names for
    /// `major`). Without `exact`, a newer system Java may be picked (see
    /// [`ferrite_java::select`]) and the installed `component` is used
    /// whatever version it holds.
    fn find_java(
        &self,
        major: u32,
        component: Option<String>,
        exact: bool,
        cancel: &CancelToken,
        on_event: &(dyn Fn(LaunchEvent) + Sync),
    ) -> Result<JavaInstall, LauncherError> {
        // A Java that the sandbox stops is passed over; if no other is
        // found, the error says why.
        let refused = std::cell::RefCell::new(None);
        let allowed = |java: &JavaInstall| match self.check_java_for_sandbox(java) {
            Ok(()) => true,
            Err(e) => {
                refused.borrow_mut().get_or_insert(e);
                false
            }
        };
        let fits = |java: &JavaInstall| (!exact || java.major == major) && allowed(java);
        let none_found = || {
            refused
                .borrow_mut()
                .take()
                .unwrap_or(LauncherError::NoJava(major))
        };
        let provisioner = self.provisioner();
        if let Some(exe) = component.as_deref().and_then(|c| provisioner.installed(c)) {
            if let Ok(java) = self.probe_java(&exe) {
                if fits(&java) {
                    return Ok(java);
                }
            }
        }
        if exact {
            for (_, exe) in provisioner.installed_all() {
                if let Ok(java) = self.probe_java(&exe) {
                    if java.major == major && java.matches_host_arch() && allowed(&java) {
                        return Ok(java);
                    }
                }
            }
        }
        let mut system = self.java_memory().discover(&[]);
        system.retain(|java| allowed(java));
        let found = if exact {
            system
                .iter()
                .find(|j| j.major == major && j.matches_host_arch())
        } else {
            ferrite_java::select(&system, major)
        };
        if let Some(java) = found {
            return Ok(java.clone());
        }
        if !self.config.download_runtime {
            return Err(none_found());
        }
        let component = match component {
            Some(c) => c,
            None => provisioner.component_for_major(major)?,
        };
        let downloader = Downloader::new(self.client.clone()).concurrency(self.config.concurrency);
        let exe = provisioner.ensure(&component, &downloader, cancel, &|p| {
            on_event(LaunchEvent::RuntimeDownload(component.clone(), p.clone()))
        })?;
        // The new runtime is run for the first time here. A runtime that
        // was installed before is brought up to the build that the index
        // has now, which a Java that the sandbox stopped needs.
        on_event(LaunchEvent::CheckingJava);
        let java = self.probe_java(&exe)?;
        if !fits(&java) {
            // The index said this component holds `major`; it did not.
            return Err(none_found());
        }
        Ok(java)
    }

    /// Whether `java` can start in the sandbox of this launch.
    fn check_java_for_sandbox(&self, java: &JavaInstall) -> Result<(), LauncherError> {
        java_for_sandbox(java, cfg!(windows) && self.config.sandbox.files)
    }

    /// Build the process description without starting it. Fails when
    /// `session` may not play ([`Launcher::require_owner`]). When the game
    /// is to be kept from something, this also prepares the sandbox and fails
    /// if the OS cannot enforce it.
    pub fn command(
        &self,
        prepared: &Prepared,
        session: &Session,
    ) -> Result<GameCommand, LauncherError> {
        self.command_with(prepared, session, &AsksRelay::default())
    }

    fn command_with(
        &self,
        prepared: &Prepared,
        session: &Session,
        asks: &AsksRelay,
    ) -> Result<GameCommand, LauncherError> {
        // Every start and every printed command line comes through here.
        self.require_owner(session)?;
        self.check_quick_play()?;
        let installed = &prepared.installed;
        let mut extra_jvm = Vec::new();
        if let Some(mb) = self.config.max_memory_mb {
            extra_jvm.push(format!("-Xmx{mb}M"));
        }
        extra_jvm.extend(self.config.extra_jvm_args.iter().cloned());
        extra_jvm.extend(asks.jvm_args.iter().cloned());

        let ctx = LaunchContext {
            player: Player {
                name: session.name.clone(),
                uuid: session.uuid.clone(),
                access_token: session.access_token.clone(),
                user_type: session.user_type.as_str().to_owned(),
                xuid: session.xuid.clone().unwrap_or_else(|| "0".into()),
                client_id: String::new(),
            },
            game_dir: self.game_dir(),
            assets_root: installed.assets.assets_root.clone(),
            game_assets: installed.assets.game_assets.clone(),
            natives_dir: installed.natives_dir.clone(),
            libraries_dir: self.layout.libraries_dir(),
            classpath: installed.classpath(),
            launcher_name: LAUNCHER_NAME.to_owned(),
            launcher_version: LAUNCHER_VERSION.to_owned(),
            resolution: self.config.resolution,
            demo: self.config.demo,
            quick_play: self.config.quick_play.clone(),
            logging_config: installed.logging_config.clone(),
            extra_jvm_args: extra_jvm,
            extra_game_args: self.config.extra_game_args.clone(),
        };
        let mut args = ferrite_launch_args::build(&installed.version, &ctx, &self.env)?;
        let sandbox = self.sandbox(prepared, &asks.ports)?;
        if let Some(sandbox) = &sandbox {
            args.jvm.extend(sandbox.jvm_args().iter().cloned());
        }
        let mut spec = LaunchSpec {
            program: prepared.java.gui_executable(),
            args: args.to_vec(),
            working_dir: self.game_dir(),
            env: Vec::new(),
            clear_env: false,
        };
        #[cfg(target_os = "linux")]
        let warnings = {
            let libraries = game_libraries::for_java(&prepared.java.executable);
            if let Some(path) = libraries.library_path {
                spec.env.push(("LD_LIBRARY_PATH".into(), path));
            }
            libraries.warnings
        };
        #[cfg(not(target_os = "linux"))]
        let warnings = Vec::new();
        if let Some(sandbox) = &sandbox {
            sandbox.apply(&mut spec);
        }
        Ok(GameCommand {
            spec,
            sandbox,
            warnings,
        })
    }

    /// Refuse to join a server from a sandbox without network, and to open
    /// a world that is not there. Also asked before anything is installed
    /// ([`Launcher::prepare_with_loader`]).
    fn check_quick_play(&self) -> Result<(), LauncherError> {
        match &self.config.quick_play {
            Some(QuickPlay::Multiplayer(_)) if self.config.sandbox.blocks_network() => {
                Err(LauncherError::SandboxBlocksServer)
            }
            Some(QuickPlay::Singleplayer(folder)) => {
                Ok(ferrite_worlds::check_folder(&self.game_dir(), folder)?)
            }
            _ => Ok(()),
        }
    }

    /// The files a launch of `prepared` reads and writes. The accounts
    /// file, other profiles' game directories and the rest of the user's
    /// files are not part of it.
    pub fn game_files(&self, prepared: &Prepared) -> GameFiles {
        let installed = &prepared.installed;
        let exe = prepared.java.gui_executable();
        let shared = [
            self.layout.versions_dir(),
            self.layout.libraries_dir(),
            self.layout.assets_dir(),
        ];
        let mut read_only: Vec<PathBuf> = shared.to_vec();
        let extra = installed
            .classpath()
            .into_iter()
            .chain([
                installed.natives_dir.clone(),
                installed.assets.assets_root.clone(),
                installed.assets.game_assets.clone(),
            ])
            .chain(installed.logging_config.clone());
        for p in extra {
            if !shared.iter().any(|s| p.starts_with(s)) && !read_only.contains(&p) {
                read_only.push(p);
            }
        }
        GameFiles {
            java_executable: std::fs::canonicalize(&exe).unwrap_or(exe),
            game_dir: self.game_dir(),
            read_only,
            writable: vec![self.layout.assets_dir().join("skins")],
            chosen: self.config.sandbox.folders.clone(),
        }
    }

    /// Whether `folder` may be given to a sandboxed game of this launcher
    /// ([`ferrite_sandbox::check_folder`]), compared as it really is: links
    /// on the way are followed where the folder exists.
    pub fn check_sandbox_folder(&self, folder: &Path) -> Result<(), FolderRefused> {
        let real = |p: &Path| std::fs::canonicalize(p).unwrap_or_else(|_| p.to_owned());
        let home = ferrite_sandbox::Host::current().home.map(|h| real(&h));
        let folder = match folder.is_absolute() {
            true => real(folder),
            false => folder.to_owned(),
        };
        ferrite_sandbox::check_folder(&folder, home.as_deref(), &real(&self.config.root))
    }

    /// Prepare the sandbox that the settings need, if any.
    fn sandbox(
        &self,
        prepared: &Prepared,
        relay_ports: &[u16],
    ) -> Result<Option<Sandbox>, LauncherError> {
        let protects = self.config.sandbox.protection();
        if !protects.is_any() {
            return Ok(None);
        }
        let mut files = self.game_files(prepared);
        if !protects.files {
            // All of them are open.
            files.chosen.clear();
        }
        for folder in &files.chosen {
            self.check_sandbox_folder(&folder.path).map_err(|why| {
                LauncherError::SandboxFolder {
                    path: folder.path.clone(),
                    why,
                }
            })?;
            if !folder.path.is_dir() {
                return Err(LauncherError::SandboxFolderMissing(folder.path.clone()));
            }
        }
        // Directories the policy requires must exist; the game would
        // create them itself without a sandbox.
        for dir in files
            .writable
            .iter()
            .chain(std::iter::once(&prepared.installed.natives_dir))
        {
            std::fs::create_dir_all(dir).map_err(|source| SandboxError::PrivateDir {
                path: dir.clone(),
                source,
            })?;
        }
        let mut policy = ferrite_sandbox::policy(protects, &files, &Host::current())
            .expect("something to enforce has a policy");
        policy.watch = Some(Watch {
            network: self.config.sandbox.network.clone(),
            direct: (relay_ports.iter())
                .map(|port| (std::net::Ipv4Addr::LOCALHOST, *port).into())
                .collect(),
            folders: files.chosen.clone(),
            authority: None,
        });
        let trusts = trust::prepare(&mut policy, &files.java_executable)?;
        let sandbox = ferrite_confine::prepare(&policy)?;
        if let Some(trusts) = trusts {
            trusts.write()?;
        } else if self.config.sandbox.network.rules.keep_https_closed {
            trust::remove(&policy.game_dir)?;
        }
        Ok(Some(sandbox))
    }

    /// Start the game, after writing the dependency overrides and
    /// committing the profile's game directory (when it has git history).
    /// A sandboxed game gets a stand-in for the account's token where that
    /// works (see [`token`]).
    /// Call [`Launcher::after_exit`] once the game has exited.
    pub fn launch(
        &self,
        prepared: &Prepared,
        session: &Session,
        on_event: &(dyn Fn(LaunchEvent) + Sync),
        on_line: Arc<LineHandler>,
    ) -> Result<GameProcess, LauncherError> {
        let token = self.token_for_game(prepared, session, on_event, &on_line)?;
        let command = self.command_with(prepared, &token.session, &token.asks)?;
        self.apply_dependency_overrides(prepared, on_event)?;
        self.history_before_launch(on_event);
        let isolation = command.isolation(on_event);
        on_event(LaunchEvent::Launching(redact(
            &command.spec,
            &token.session.access_token,
        )));
        let mut game = ferrite_process::spawn_isolated(&command.spec, on_line, isolation)?;
        if let Some(relay) = token.relay {
            game.keep(relay);
        }
        Ok(game)
    }

    // ---- profiles ----------------------------------------------------

    /// The profile store under this launcher's root.
    pub fn profiles(&self) -> ProfileStore {
        ProfileStore::new(self.layout.clone()).with_new_sandbox(new_profile_sandbox())
    }

    /// The store of profile templates under this launcher's root.
    pub fn templates(&self) -> TemplateStore {
        TemplateStore::new(self.layout.clone())
    }

    /// Install the profile's version (and mod loader) and pick Java.
    ///
    /// The launcher should have been built from a config that had
    /// [`LauncherConfig::apply_profile`] applied, so that the game
    /// directory and Java settings match the profile.
    pub fn prepare_profile(
        &self,
        profile: &Profile,
        cancel: &CancelToken,
        on_event: &(dyn Fn(LaunchEvent) + Sync),
    ) -> Result<Prepared, LauncherError> {
        self.prepare_with_loader(&profile.version, profile_loader(profile), cancel, on_event)
    }

    /// Record that the profile `id` was just launched.
    pub fn record_played(&self, id: &str) -> Result<Profile, LauncherError> {
        Ok(self
            .profiles()
            .mark_played(id, ferrite_profile::store::now_unix())?)
    }

    /// The game directory of `profile` as it is now: its folder may have
    /// got another name since `profile` was read. Fails when it is not
    /// known which folder it is, so that no empty one is used instead.
    pub fn game_dir_of(&self, profile: &Profile) -> Result<PathBuf, LauncherError> {
        Ok(self.profiles().game_dir_of(profile)?)
    }

    /// Fail unless this launcher starts the game in the folder that the
    /// profile `id` has now.
    pub fn check_folder(&self, id: &str) -> Result<(), LauncherError> {
        let profile = self.profiles().get(id)?;
        if profile.game_dir_path(&self.layout) == self.game_dir() {
            Ok(())
        } else {
            Err(LauncherError::FolderRenamed(profile.name))
        }
    }

    /// The game's list of multiplayer servers in `profile`'s game
    /// directory. Profiles that share a game directory share the list.
    pub fn server_list(&self, profile: &Profile) -> Result<ServerList, LauncherError> {
        Ok(ServerList::load(&self.game_dir_of(profile)?)?)
    }

    // ---- worlds ------------------------------------------------------

    /// The singleplayer worlds in the configured game directory, the last
    /// played one first.
    pub fn worlds(&self) -> Result<Vec<World>, LauncherError> {
        Ok(ferrite_worlds::list(&self.game_dir())?)
    }

    /// The world that `text` means, by its folder or its name in the
    /// game. [`QuickPlay::Singleplayer`] takes its folder.
    pub fn find_world(&self, text: &str) -> Result<World, LauncherError> {
        Ok(ferrite_worlds::find(&self.game_dir(), text)?)
    }

    /// Whether the game can open a world when it starts, as Minecraft does
    /// from 1.20 on. `None` when only installing `version` will tell.
    pub fn opens_worlds(&self, version: &str) -> Option<bool> {
        if let Ok(installed) = self.installer().installed_version(version) {
            return Some(ferrite_launch_args::opens_worlds(&installed));
        }
        // Not installed. The names of the releases before 1.20 are known.
        let minor = version.strip_prefix("1.")?.split('.').next()?;
        minor.parse().ok().map(|n: u32| n >= 20)
    }

    // ---- mods --------------------------------------------------------

    /// Mod sources, configured from [`LauncherConfig::mod_endpoints`].
    pub fn mod_providers(&self) -> Vec<Arc<dyn ModProvider>> {
        let e = &self.config.mod_endpoints;
        vec![
            Arc::new(Modrinth::with_url(self.client.clone(), &e.modrinth_url)),
            Arc::new(CurseForge::with_url(
                self.client.clone(),
                &e.curseforge_url,
                e.curseforge_api_key.clone(),
            )),
        ]
    }

    /// The Minecraft version and loader mods must fit for `profile`.
    /// `latest-release` / `latest-snapshot` are looked up in the version
    /// manifest (the cached one when offline).
    pub fn mod_target(&self, profile: &Profile) -> Result<Target, LauncherError> {
        let loader = profile
            .loader
            .as_ref()
            .ok_or_else(|| LauncherError::NoModLoader(profile.name.clone()))?;
        let version = self.minecraft_version(profile)?;
        Ok(Target::new(version, loader.kind))
    }

    /// Mods of `profile`: its game directory's `mods` folder, for its
    /// Minecraft version and loader. The jars that an update replaces are
    /// kept, to undo it. Fails for profiles without a loader.
    pub fn mods(&self, profile: &Profile) -> Result<ModManager, LauncherError> {
        let target = self.mod_target(profile)?;
        let game_dir = self.game_dir_of(profile)?;
        let packs = PackRecords::read(&game_dir)?;
        Ok(ModManager::new(
            game_dir,
            target,
            self.mod_providers(),
            Downloader::new(self.client.clone()).concurrency(self.config.concurrency),
        )
        .with_pack_files(packs.jars())
        .with_shown(self.config.shown_versions)
        .with_cache_dir(self.layout.mod_cache_dir())
        .with_update_dir(self.layout.mod_update_dir(&profile.id)))
    }

    // ---- accounts ----------------------------------------------------

    /// The stored accounts. A file from an earlier version that still
    /// holds tokens is rewritten without them; those accounts then need
    /// `ferrite login` again.
    pub fn load_accounts(&self) -> Result<Accounts, LauncherError> {
        let accounts = Accounts::load(&self.layout.accounts_file())?;
        if accounts.plaintext_tokens {
            self.save_accounts(&accounts)?;
        }
        Ok(accounts)
    }

    pub fn save_accounts(&self, accounts: &Accounts) -> Result<(), LauncherError> {
        Ok(accounts.save(&self.layout.accounts_file())?)
    }

    pub fn microsoft_auth(&self, client_id: &str) -> MicrosoftAuth {
        MicrosoftAuth::new(self.client.clone(), client_id)
            .with_services_url(&self.config.services_url)
    }

    /// Fail if account tokens cannot be stored, before a sign-in starts.
    pub fn check_token_store(&self) -> Result<(), LauncherError> {
        Ok(self.tokens.check()?)
    }

    /// Store the tokens of a finished sign-in and add (or replace) its
    /// account in `accounts`, selected. Save `accounts` afterwards.
    pub fn add_microsoft_account(
        &self,
        accounts: &mut Accounts,
        login: MicrosoftLogin,
        client_id: &str,
    ) -> Result<(), LauncherError> {
        let account = Account::Microsoft {
            session: MicrosoftProfile::of(&login.session),
            client_id: client_id.to_owned(),
            ownership_service: Some(login.ownership_service),
        };
        self.tokens.save(
            &account.id(),
            &Tokens {
                access_token: login.session.access_token,
                refresh_token: login.refresh_token,
            },
        )?;
        accounts.upsert(account);
        Ok(())
    }

    /// Add (or select) the offline account `name` in `accounts`. Fails
    /// unless an account in `accounts` is a [`Launcher::confirmed_owner`].
    /// Save `accounts` afterwards.
    pub fn add_offline_account(
        &self,
        accounts: &mut Accounts,
        name: &str,
    ) -> Result<(), LauncherError> {
        ferrite_accounts::auth::offline(name)?;
        if self.confirmed_owner(accounts)?.is_none() {
            return Err(LauncherError::OfflineNeedsOwner);
        }
        accounts.upsert(Account::Offline {
            name: name.to_owned(),
        });
        Ok(())
    }

    /// The account in `accounts` that lets its user play offline: one that
    /// Minecraft services confirmed to own the game
    /// ([`Account::owns_minecraft`]) and that is still signed in, meaning
    /// its tokens are in the token store. Expired tokens count, and
    /// nothing is sent, so an owner can play without a network.
    pub fn confirmed_owner<'a>(
        &self,
        accounts: &'a Accounts,
    ) -> Result<Option<&'a Account>, LauncherError> {
        let mut unreadable = None;
        for account in accounts.accounts.iter().filter(|a| a.owns_minecraft()) {
            match self.tokens.load(&account.id()) {
                Ok(Some(_)) => return Ok(Some(account)),
                Ok(None) => {}
                Err(e) => unreadable = Some(e),
            }
        }
        match unreadable {
            Some(e) => Err(e.into()),
            None => Ok(None),
        }
    }

    /// Fail unless `session` may start the game: an offline session needs
    /// a [`Launcher::confirmed_owner`] among the stored accounts, a
    /// Microsoft session must belong to a stored account that owns the
    /// game (which a sign-in through a replaced services address does not
    /// show).
    pub fn require_owner(&self, session: &Session) -> Result<(), LauncherError> {
        let accounts = self.load_accounts()?;
        match session.user_type {
            UserType::Legacy => match self.confirmed_owner(&accounts)? {
                Some(_) => Ok(()),
                None => Err(LauncherError::OfflineNeedsOwner),
            },
            UserType::Msa => {
                let account = accounts.accounts.iter().find(|a| a.id() == session.uuid);
                if account.is_some_and(Account::owns_minecraft) {
                    Ok(())
                } else {
                    Err(LauncherError::OwnershipNotConfirmed(session.name.clone()))
                }
            }
        }
    }

    /// Record that the stored account `id` does not own the game (any
    /// more). A later sign-in or refresh can confirm it again.
    fn withdraw_ownership(&self, id: &str) -> Result<(), LauncherError> {
        let mut accounts = self.load_accounts()?;
        for account in accounts.accounts.iter_mut().filter(|a| a.id() == id) {
            if let Account::Microsoft {
                ownership_service, ..
            } = account
            {
                *ownership_service = None;
            }
        }
        self.save_accounts(&accounts)
    }

    /// Delete the stored tokens of an account that was removed.
    pub fn forget_tokens(&self, account: &Account) -> Result<(), LauncherError> {
        match account {
            Account::Offline { .. } => Ok(()),
            Account::Microsoft { .. } => Ok(self.tokens.delete(&account.id())?),
        }
    }

    /// A usable session for `account`, refreshing Microsoft tokens when
    /// they have expired. Returns the account to store if it changed.
    pub fn session_for(
        &self,
        account: &Account,
    ) -> Result<(Session, Option<Account>), LauncherError> {
        match account {
            Account::Offline { name } => Ok((ferrite_accounts::auth::offline(name)?, None)),
            Account::Microsoft {
                session, client_id, ..
            } => {
                let id = account.id();
                let Some(tokens) = self.tokens.load(&id)? else {
                    return Err(LauncherError::SignInAgain(session.name.clone()));
                };
                if !session.is_expired(ferrite_accounts::auth::now_unix()) {
                    return Ok((session.session(tokens.access_token), None));
                }
                let Some(refresh_token) = tokens.refresh_token else {
                    return Err(AuthError::Expired.into());
                };
                let login = match self
                    .microsoft_auth(client_id)
                    .login_with_refresh_token(&refresh_token)
                {
                    Ok(login) => login,
                    Err(AuthError::NotOwned) => {
                        self.withdraw_ownership(&id)?;
                        return Err(AuthError::NotOwned.into());
                    }
                    Err(e) => return Err(e.into()),
                };
                let updated = Account::Microsoft {
                    session: MicrosoftProfile::of(&login.session),
                    client_id: client_id.clone(),
                    ownership_service: Some(login.ownership_service),
                };
                self.tokens.save(
                    &updated.id(),
                    &Tokens {
                        access_token: login.session.access_token.clone(),
                        refresh_token: login.refresh_token,
                    },
                )?;
                Ok((login.session, Some(updated)))
            }
        }
    }
}

/// Program and arguments with the access token replaced, for display.
pub fn redact(spec: &LaunchSpec, secret: &str) -> Vec<String> {
    std::iter::once(spec.program.to_string_lossy().into_owned())
        .chain(spec.args.iter().cloned())
        .map(|a| {
            if secret.len() > 1 {
                a.replace(secret, "<redacted>")
            } else {
                a
            }
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use super::*;
    use ferrite_accounts::auth::microsoft::{
        MC_LOGIN_URL, MC_PROFILE_URL, SERVICES_URL, TOKEN_URL, XBL_URL, XSTS_URL,
    };
    #[cfg(unix)]
    use ferrite_process::testing::write_script;

    #[test]
    fn new_profiles_are_sandboxed_on_linux_only() {
        let sandbox = new_profile_sandbox();
        let is_there = cfg!(target_os = "linux") && sandbox_support(Protection::FILES).available;
        assert_eq!(sandbox.files, is_there);
        assert_eq!(sandbox.real_token, !is_there);
        assert_eq!(sandbox.network.access, NetworkAccess::Allowed);
        let dir = tempfile::tempdir().unwrap();
        let launcher = Launcher::new(LauncherConfig::new(dir.path()));
        let made = launcher
            .profiles()
            .create("New", "1.21.1", &ProfileEdit::default())
            .unwrap();
        assert_eq!(made.sandbox, sandbox);
    }

    #[test]
    fn folders_with_the_launchers_data_stay_out_of_the_sandbox() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("root");
        std::fs::create_dir_all(root.join("instances/p")).unwrap();
        std::fs::create_dir_all(dir.path().join("maps")).unwrap();
        let launcher = Launcher::new(LauncherConfig::new(&root));
        let check = |p: &Path| launcher.check_sandbox_folder(p);
        assert_eq!(check(&dir.path().join("maps")), Ok(()));
        assert_eq!(check(&dir.path().join("not-yet")), Ok(()));
        for broad in [
            dir.path().to_owned(),
            root.clone(),
            root.join("instances/p"),
        ] {
            assert_eq!(check(&broad), Err(FolderRefused::LauncherData), "{broad:?}");
        }
        #[cfg(unix)]
        {
            // A link to it is the same folder.
            let link = dir.path().join("maps/link");
            std::os::unix::fs::symlink(&root, &link).unwrap();
            assert_eq!(check(&link), Err(FolderRefused::LauncherData));
        }
        assert_eq!(check(Path::new("maps")), Err(FolderRefused::NotAbsolute));
    }

    #[test]
    fn a_sandbox_without_network_cannot_join_a_server() {
        let dir = tempfile::tempdir().unwrap();
        let mut config = LauncherConfig::new(dir.path());
        config.quick_play = Some(QuickPlay::Multiplayer("a.example".into()));
        config.sandbox.network.access = NetworkAccess::Blocked;
        // Refused before anything is asked for or downloaded.
        let result = Launcher::new(config.clone()).prepare_with_loader(
            "1.21.1",
            None,
            &CancelToken::new(),
            &|e| panic!("{e:?}"),
        );
        assert!(matches!(result, Err(LauncherError::SandboxBlocksServer)));
        put_world(&dir.path().join("game"), "World");
        config.game_dir = Some(dir.path().join("game"));
        let server = || QuickPlay::Multiplayer("a.example".into());
        for (access, target) in [
            (NetworkAccess::Allowed, server()),
            (NetworkAccess::Rules, server()),
            (
                NetworkAccess::Blocked,
                QuickPlay::Singleplayer("World".into()),
            ),
        ] {
            config.sandbox.network.access = access;
            config.quick_play = Some(target);
            assert!(Launcher::new(config.clone()).check_quick_play().is_ok());
        }
    }

    fn put_world(game_dir: &Path, folder: &str) {
        let world = game_dir.join("saves").join(folder);
        std::fs::create_dir_all(&world).unwrap();
        std::fs::write(world.join("level.dat"), "").unwrap();
    }

    #[test]
    fn a_world_that_is_not_there_is_not_opened() {
        let dir = tempfile::tempdir().unwrap();
        let mut config = LauncherConfig::new(dir.path());
        config.game_dir = Some(dir.path().join("game"));
        put_world(&dir.path().join("game"), "New World");
        assert_eq!(Launcher::new(config.clone()).worlds().unwrap().len(), 1);
        for (folder, there) in [("New World", true), ("Gone", false), ("../saves", false)] {
            config.quick_play = Some(QuickPlay::Singleplayer(folder.into()));
            let result = Launcher::new(config.clone()).check_quick_play();
            assert_eq!(result.is_ok(), there, "{folder}");
        }
        // Refused before anything is asked for or downloaded.
        let result =
            Launcher::new(config)
                .prepare_with_loader("1.21.1", None, &CancelToken::new(), &|e| panic!("{e:?}"));
        assert!(matches!(result, Err(LauncherError::Worlds(_))));
    }

    #[test]
    fn which_versions_open_worlds() {
        let dir = tempfile::tempdir().unwrap();
        let launcher = Launcher::new(LauncherConfig::new(dir.path()));
        for (version, opens) in [
            ("1.7.10", Some(false)),
            ("1.19.4", Some(false)),
            ("1.20", Some(true)),
            ("1.21.1", Some(true)),
            ("1.20-pre1", None),
            ("23w13a", None),
            ("latest-release", None),
            ("26.4.1", None),
        ] {
            assert_eq!(launcher.opens_worlds(version), opens, "{version}");
        }
        // The files of an installed version decide.
        let json = launcher.layout().version_json("23w13a");
        std::fs::create_dir_all(json.parent().unwrap()).unwrap();
        std::fs::write(json, r#"{"id":"23w13a","mainClass":"M"}"#).unwrap();
        assert_eq!(launcher.opens_worlds("23w13a"), Some(false));
    }

    #[test]
    fn profiles_that_share_a_game_directory_share_the_server_list() {
        let dir = tempfile::tempdir().unwrap();
        let launcher = Launcher::new(LauncherConfig::new(dir.path()));
        let own = Profile::new("own", "Own", "1.21.1");
        let mut a = Profile::new("a", "A", "1.21.1");
        a.game_dir = GameDir::Shared;
        let mut b = Profile::new("b", "B", "1.20.1");
        b.game_dir = GameDir::Shared;
        let mut list = launcher.server_list(&a).unwrap();
        list.add("Home", "home.example").unwrap();
        list.save().unwrap();
        assert_eq!(launcher.server_list(&b).unwrap().servers().len(), 1);
        assert_eq!(launcher.server_list(&own).unwrap().servers().len(), 0);
    }

    /// A Mojang runtime in `root` whose `java` reports `version`.
    #[cfg(unix)]
    fn fake_runtime(root: &Path, component: &str, version: &str) -> PathBuf {
        let platform = ferrite_java::jre::platform_key().unwrap();
        let home = Layout::new(root).runtime_dir(component, platform);
        std::fs::create_dir_all(home.join("bin")).unwrap();
        let exe = home.join("bin/java");
        write_script(
            &exe,
            &format!("#!/bin/sh\necho '    java.version = {version}' >&2\n"),
        );
        std::fs::write(home.join(".ferrite-runtime"), "fake").unwrap();
        exe
    }

    #[cfg(unix)]
    #[test]
    fn a_java_version_picks_an_installed_runtime_of_exactly_that_version() {
        if ferrite_java::jre::platform_key().is_none() {
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        fake_runtime(dir.path(), "java-runtime-delta", "21.0.3");
        let gamma = fake_runtime(dir.path(), "java-runtime-gamma", "17.0.8");
        let mut config = LauncherConfig::new(dir.path());
        config.download_runtime = false;
        let launcher = Launcher::new(config);
        let cancel = CancelToken::new();
        // Asked for Java 17 while the version's own runtime holds 21.
        let java = launcher
            .find_java(
                17,
                Some("java-runtime-delta".into()),
                true,
                &cancel,
                &|_| {},
            )
            .unwrap();
        assert_eq!(java.executable, gamma);
        assert_eq!(java.major, 17);
        // Without `exact`, the version's own runtime is used as it is.
        let java = launcher
            .find_java(
                17,
                Some("java-runtime-delta".into()),
                false,
                &cancel,
                &|_| {},
            )
            .unwrap();
        assert_eq!(java.major, 21);
        // No such Java and no downloads: a clear error.
        assert!(matches!(
            launcher.find_java(33, None, true, &cancel, &|_| {}),
            Err(LauncherError::NoJava(33))
        ));
    }

    #[test]
    fn javas_that_the_sandbox_of_windows_stops() {
        let java = |version: &str| JavaInstall {
            executable: PathBuf::from("java"),
            version: version.to_owned(),
            major: 25,
            arch: None,
            vendor: None,
        };
        let refused = java_for_sandbox(&java("25.0.1"), true).unwrap_err();
        assert!(matches!(
            refused,
            LauncherError::JavaNotForTheSandbox { .. }
        ));
        assert!(refused.to_string().contains("25.0.5 or newer"));
        assert!(java_for_sandbox(&java("25.0.1"), false).is_ok());
        assert!(java_for_sandbox(&java("25.0.5.1"), true).is_ok());
    }

    #[cfg(unix)]
    #[test]
    fn a_java_check_is_announced_before_a_java_is_run() {
        if ferrite_java::jre::platform_key().is_none() {
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        let exe = fake_runtime(dir.path(), "java-runtime-delta", "21.0.3");
        let ran = dir.path().join("ran");
        write_script(
            &exe,
            &format!(
                "#!/bin/sh\ntouch '{}'\necho '    java.version = 21.0.3' >&2\n",
                ran.display()
            ),
        );
        let launcher = Launcher::new(LauncherConfig::new(dir.path()));
        for choice in [
            JavaChoice::Auto,
            JavaChoice::Version(21),
            JavaChoice::Path(exe.clone()),
        ] {
            let _ = std::fs::remove_file(&ran);
            let _ = std::fs::remove_file(launcher.layout().java_memory_file());
            let events = Mutex::new(Vec::new());
            launcher
                .resolve_java_with(
                    &choice,
                    21,
                    "java-runtime-delta",
                    &CancelToken::new(),
                    &|e| events.lock().unwrap().push((e, ran.exists())),
                )
                .unwrap();
            assert!(ran.exists());
            assert_eq!(
                events.into_inner().unwrap(),
                [(LaunchEvent::CheckingJava, false)]
            );
        }
    }

    #[cfg(unix)]
    #[test]
    fn a_java_is_run_again_only_when_it_changed() {
        if ferrite_java::jre::platform_key().is_none() {
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        let exe = fake_runtime(dir.path(), "java-runtime-delta", "21.0.3");
        let home = exe.parent().unwrap().parent().unwrap().to_path_buf();
        let answer = |version: &str| {
            format!(
                "#!/bin/sh\necho x >>'{0}/runs'\n\
                 echo '    java.version = {version}' >&2\necho '    java.home = {0}' >&2\n",
                home.display()
            )
        };
        let runs = || {
            std::fs::read_to_string(home.join("runs"))
                .unwrap()
                .lines()
                .count()
        };
        write_script(&exe, &answer("21.0.3"));
        // Each launch of the command line is a new launcher.
        let version = || {
            Launcher::new(LauncherConfig::new(dir.path()))
                .find_java(
                    21,
                    Some("java-runtime-delta".into()),
                    false,
                    &CancelToken::new(),
                    &|_| {},
                )
                .unwrap()
                .version
        };
        assert_eq!((version(), runs()), ("21.0.3".into(), 1));
        assert_eq!((version(), runs()), ("21.0.3".into(), 1));
        write_script(&exe, &answer("21.0.10"));
        assert_eq!((version(), runs()), ("21.0.10".into(), 2));
        assert_eq!((version(), runs()), ("21.0.10".into(), 2));
        // Read ahead of the launch, as the desktop app does.
        write_script(&exe, &answer("21.0.11"));
        Launcher::new(LauncherConfig::new(dir.path())).remember_javas();
        assert_eq!(runs(), 3);
        assert_eq!((version(), runs()), ("21.0.11".into(), 3));
    }

    #[test]
    fn java_settings_become_choices() {
        assert_eq!(JavaChoice::from(&JavaSetting::Auto), JavaChoice::Auto);
        assert_eq!(
            JavaChoice::from(&JavaSetting::Version { major: 17 }),
            JavaChoice::Version(17)
        );
        assert!(java_mismatch(21, 17).contains("most likely cannot start it"));
        assert!(!java_mismatch(17, 21).contains("cannot"));
    }

    #[test]
    fn profile_settings_reach_the_config() {
        let mut profile = Profile::new("modded", "Modded", "1.21.1");
        profile.loader = Some(LoaderSetting {
            kind: ModLoader::NeoForge,
            version: Some("21.1.77".into()),
        });
        profile.java = JavaSetting::Path {
            path: "/opt/java/bin/java".into(),
        };
        profile.download_java = false;
        profile.max_memory_mb = Some(4096);
        profile.min_memory_mb = Some(1024);
        profile.resolution = Some(Resolution {
            width: 1280,
            height: 720,
        });
        profile.jvm_args = vec!["-XX:+UseZGC".into()];
        profile.game_args = vec!["--fullscreen".into()];
        profile.sandbox = SandboxSettings::recommended();
        profile
            .add_override(DependencyOverride::new("create", "flywheel").unwrap())
            .unwrap();

        let mut config = LauncherConfig::new("/root");
        config.apply_profile(&profile);
        assert_eq!(
            config.game_dir.as_deref(),
            Some(Path::new("/root/instances/modded"))
        );
        assert_eq!(config.java, JavaChoice::Path("/opt/java/bin/java".into()));
        assert!(!config.download_runtime);
        assert_eq!(config.max_memory_mb, Some(4096));
        assert_eq!(config.resolution, Some((1280, 720)));
        assert_eq!(config.extra_jvm_args, ["-Xms1024M", "-XX:+UseZGC"]);
        assert_eq!(config.sandbox, SandboxSettings::recommended());
        assert_eq!(config.mod_check, ModCheck::Strict);
        assert!(config.verify_files);
        assert_eq!(config.extra_game_args, ["--fullscreen"]);
        assert!(
            config
                .dependency_overrides
                .get("create", "flywheel")
                .is_some()
        );
        assert_eq!(
            profile_loader(&profile),
            Some((LoaderKind::NeoForge, Some("21.1.77".into())))
        );

        // The default for all profiles is for those without an amount.
        config.default_memory_mb = Some(6144);
        config.apply_profile(&profile);
        assert_eq!(config.max_memory_mb, Some(4096));
        profile.max_memory_mb = None;
        config.apply_profile(&profile);
        assert_eq!(config.max_memory_mb, Some(6144));

        profile.verify_files = false;
        config.apply_profile(&profile);
        assert!(!config.verify_files);

        profile.loader = None;
        profile.game_dir = GameDir::Shared;
        config.apply_profile(&profile);
        assert_eq!(config.game_dir.as_deref(), Some(Path::new("/root/game")));
        assert_eq!(profile_loader(&profile), None);
    }

    #[test]
    fn launcher_records_plays() {
        let dir = tempfile::tempdir().unwrap();
        let launcher = Launcher::new(LauncherConfig::new(dir.path()));
        let created = launcher
            .profiles()
            .create("Test", "1.21", &ProfileEdit::default())
            .unwrap();
        let played = launcher.record_played(&created.id).unwrap();
        assert!(played.last_played.is_some());
    }

    #[test]
    fn mods_need_a_loader_and_use_the_profile_game_dir() {
        let dir = tempfile::tempdir().unwrap();
        let net = Arc::new(ferrite_net::memory::MemoryTransport::new());
        let mut config = LauncherConfig::new(dir.path());
        config.endpoints.manifest_url = "https://meta.test/manifest.json".into();
        let launcher = Launcher::with_client(config, Client::new(net.clone()));

        let mut profile = Profile::new("modded", "Modded", "1.21.1");
        assert!(matches!(
            launcher.mods(&profile),
            Err(LauncherError::NoModLoader(_))
        ));
        profile.loader = Some(LoaderSetting {
            kind: ModLoader::Fabric,
            version: None,
        });
        let mods = launcher.mods(&profile).unwrap();
        assert_eq!(mods.target(), &Target::new("1.21.1", ModLoader::Fabric));
        assert_eq!(mods.mods_dir(), dir.path().join("instances/modded/mods"));

        // Aliases are resolved through the version manifest.
        net.route(
            "https://meta.test/manifest.json",
            200,
            r#"{"latest":{"release":"1.21.4","snapshot":"25w01a"},"versions":[]}"#,
        );
        profile.version = "latest-release".into();
        assert_eq!(
            launcher.mod_target(&profile).unwrap().game_version,
            "1.21.4"
        );

        // Without an API key CurseForge refuses before sending anything.
        let err = mods
            .search(ModSource::CurseForge, "jei", 10, 0)
            .unwrap_err()
            .to_string();
        assert!(err.contains("no API key"), "{err}");
        assert!(net.requests().iter().all(|r| !r.url.contains("curseforge")));
    }

    #[test]
    fn packs_and_shader_settings_of_a_profile() {
        use std::io::Write;

        let dir = tempfile::tempdir().unwrap();
        let launcher = Launcher::new(LauncherConfig::new(dir.path()));
        let mut profile = Profile::new("p", "P", "1.21.1");
        let game = profile.game_dir_path(launcher.layout());

        // Packs work without a mod loader; shaders need one.
        let packs = launcher.packs(&profile).unwrap();
        assert_eq!(packs.game_version(), "1.21.1");
        assert_eq!(packs.dir(PackKind::Shader), game.join("shaderpacks"));
        let support = launcher.shader_support(&profile).unwrap();
        assert_eq!(support.loader, None);
        assert!(matches!(
            launcher.plan_shader_mod(&profile),
            Err(LauncherError::NoModLoader(_))
        ));

        profile.loader = Some(LoaderSetting {
            kind: ModLoader::Fabric,
            version: None,
        });
        assert_eq!(launcher.shader_support(&profile).unwrap().shader_mod, None);
        let mods = game.join("mods");
        std::fs::create_dir_all(&mods).unwrap();
        let mut zip = zip::ZipWriter::new(std::fs::File::create(mods.join("iris.jar")).unwrap());
        zip.start_file("fabric.mod.json", zip::write::SimpleFileOptions::default())
            .unwrap();
        zip.write_all(br#"{"schemaVersion":1,"id":"iris","version":"1.8.12"}"#)
            .unwrap();
        zip.finish().unwrap();
        let support = launcher.shader_support(&profile).unwrap();
        assert_eq!(support.shader_mod, Some(ShaderMod::Iris));

        assert!(
            launcher
                .enable_pack(&profile, PackKind::Shader, "S.zip")
                .unwrap()
        );
        let sel = launcher.shader_selection(&profile).unwrap();
        assert_eq!(sel.pack.as_deref(), Some("S.zip"));
        assert!(sel.enabled);
        assert!(
            launcher
                .disable_pack(&profile, PackKind::Shader, None)
                .unwrap()
        );
        assert!(!launcher.shader_selection(&profile).unwrap().enabled);

        launcher
            .enable_pack(&profile, PackKind::ResourcePack, "A.zip")
            .unwrap();
        launcher
            .enable_pack(&profile, PackKind::ResourcePack, "B.zip")
            .unwrap();
        assert_eq!(
            launcher.enabled_resource_packs(&profile).unwrap(),
            ["B.zip", "A.zip"]
        );
        launcher
            .forget_pack(&profile, PackKind::ResourcePack, "B.zip")
            .unwrap();
        assert_eq!(
            launcher.enabled_resource_packs(&profile).unwrap(),
            ["A.zip"]
        );
        assert!(!pack_exists(&game, PackKind::ResourcePack, "A.zip"));
        assert!(!pack_exists(
            &game,
            PackKind::ResourcePack,
            "../options.txt"
        ));
    }

    #[test]
    fn checks_the_mods_of_a_profile_without_installing() {
        use std::io::Write;

        let dir = tempfile::tempdir().unwrap();
        let mut config = LauncherConfig::new(dir.path());
        config.java = JavaChoice::Path(dir.path().join("no-java"));
        let launcher = Launcher::new(config);
        let layout = launcher.layout().clone();
        let id = "fabric-loader-0.16.10-1.21.1";
        std::fs::create_dir_all(layout.version_dir(id)).unwrap();
        std::fs::write(
            layout.version_json(id),
            r#"{"id":"fabric-loader-0.16.10-1.21.1","inheritsFrom":"1.21.1",
                "libraries":[{"name":"net.fabricmc:fabric-loader:0.16.10"}]}"#,
        )
        .unwrap();

        let mut profile = Profile::new("modded", "Modded", "1.21.1");
        profile.loader = Some(LoaderSetting {
            kind: ModLoader::Fabric,
            version: None,
        });
        let mods = profile.game_dir_path(&layout).join("mods");
        std::fs::create_dir_all(&mods).unwrap();
        let mut zip = zip::ZipWriter::new(std::fs::File::create(mods.join("a.jar")).unwrap());
        zip.start_file("fabric.mod.json", zip::write::SimpleFileOptions::default())
            .unwrap();
        zip.write_all(
            br#"{"id":"a","version":"1","depends":{"fabricloader":">=0.17",
                 "minecraft":"1.21.x","java":">=21","b":"*"}}"#,
        )
        .unwrap();
        zip.finish().unwrap();

        let report = launcher.check_mods(&profile).unwrap();
        assert_eq!(
            report.environment.loader_version.as_deref(),
            Some("0.16.10")
        );
        assert_eq!(report.environment.java, None);
        let messages: Vec<String> = report.problems.iter().map(|p| p.message()).collect();
        assert_eq!(
            messages,
            [
                "the installed version is not known, so what a asks of it was not checked",
                "requires b, which is not installed",
                "requires fabricloader >=0.17, but Fabric Loader 0.16.10 is installed",
            ]
        );
        assert_eq!(report.summary(), "2 errors, 1 warning");
        let err = LauncherError::ModCheckFailed(Box::new(report)).to_string();
        assert_eq!(
            err,
            "the mods check found 2 errors, 1 warning; the game was not started"
        );

        for o in ["a:b", "a:fabricloader"] {
            profile
                .add_override(DependencyOverride::parse(o).unwrap())
                .unwrap();
        }
        let report = launcher.check_mods(&profile).unwrap();
        assert_eq!(report.summary(), "1 warning");
        assert_eq!(report.overrides.len(), 2);
        assert!(report.overrides.iter().all(|u| u.dropped.len() == 1));

        profile.loader = None;
        assert!(matches!(
            launcher.check_mods(&profile),
            Err(LauncherError::NoModLoader(_))
        ));
    }

    #[test]
    fn api_key_is_not_printed() {
        let endpoints = ModEndpoints {
            curseforge_api_key: Some("secret-key".into()),
            ..ModEndpoints::default()
        };
        assert!(!format!("{endpoints:?}").contains("secret-key"));
    }

    fn account_launcher(
        dir: &Path,
    ) -> (
        Launcher,
        Arc<ferrite_net::memory::MemoryTransport>,
        Arc<ferrite_accounts::MemoryStore>,
    ) {
        let net = Arc::new(ferrite_net::memory::MemoryTransport::new());
        let store = Arc::new(ferrite_accounts::MemoryStore::new());
        let launcher = Launcher::with_client(LauncherConfig::new(dir), Client::new(net.clone()))
            .with_token_store(store.clone());
        (launcher, net, store)
    }

    fn login(expires_at: u64) -> MicrosoftLogin {
        MicrosoftLogin {
            session: Session {
                name: "Notch".into(),
                uuid: "069a79f444e94726a5befca90e38aaf5".into(),
                access_token: "mc-access".into(),
                user_type: ferrite_accounts::auth::UserType::Msa,
                xuid: Some("2535".into()),
                expires_at: Some(expires_at),
            },
            refresh_token: Some("ms-refresh".into()),
            ownership_service: SERVICES_URL.into(),
        }
    }

    #[test]
    fn tokens_go_to_the_store_not_the_file() {
        let dir = tempfile::tempdir().unwrap();
        let (launcher, _net, store) = account_launcher(dir.path());
        let mut accounts = launcher.load_accounts().unwrap();
        let far = ferrite_accounts::auth::now_unix() + 3600;
        launcher
            .add_microsoft_account(&mut accounts, login(far), "client")
            .unwrap();
        launcher.save_accounts(&accounts).unwrap();

        let text = std::fs::read_to_string(launcher.layout.accounts_file()).unwrap();
        assert!(
            !text.contains("mc-access") && !text.contains("ms-refresh"),
            "{text}"
        );
        assert_eq!(store.ids(), ["069a79f444e94726a5befca90e38aaf5"]);

        let accounts = launcher.load_accounts().unwrap();
        let account = accounts.find(None).unwrap();
        let (session, updated) = launcher.session_for(account).unwrap();
        assert_eq!(session.access_token, "mc-access");
        assert_eq!(session.user_type, ferrite_accounts::auth::UserType::Msa);
        assert_eq!(session.xuid.as_deref(), Some("2535"));
        assert!(updated.is_none());

        launcher.forget_tokens(account).unwrap();
        assert!(store.ids().is_empty());
        assert!(matches!(
            launcher.session_for(account),
            Err(LauncherError::SignInAgain(name)) if name == "Notch"
        ));
    }

    /// Answers for a whole refresh of an account that owns the game.
    fn route_refresh(net: &ferrite_net::memory::MemoryTransport) {
        let routes = [
            (
                TOKEN_URL,
                r#"{"access_token":"msa","refresh_token":"ms-refresh-2","expires_in":3600}"#,
            ),
            (
                XBL_URL,
                r#"{"Token":"xbl","DisplayClaims":{"xui":[{"uhs":"u1"}]}}"#,
            ),
            (
                XSTS_URL,
                r#"{"Token":"xsts","DisplayClaims":{"xui":[{"uhs":"u1"}]}}"#,
            ),
            (
                MC_LOGIN_URL,
                r#"{"access_token":"mc-access-2","expires_in":86400}"#,
            ),
            (
                MC_PROFILE_URL,
                r#"{"id":"069a79f444e94726a5befca90e38aaf5","name":"Notch"}"#,
            ),
        ];
        for (url, body) in routes {
            net.route(url, 200, body.as_bytes().to_vec());
        }
    }

    #[test]
    fn expired_tokens_are_refreshed_into_the_store() {
        let dir = tempfile::tempdir().unwrap();
        let (launcher, net, store) = account_launcher(dir.path());
        let mut accounts = Accounts::default();
        launcher
            .add_microsoft_account(&mut accounts, login(1), "client")
            .unwrap();
        route_refresh(&net);

        let (session, updated) = launcher.session_for(accounts.find(None).unwrap()).unwrap();
        assert_eq!(session.access_token, "mc-access-2");
        let Some(Account::Microsoft {
            session: profile,
            client_id,
            ownership_service,
        }) = updated
        else {
            panic!("expected an updated Microsoft account");
        };
        assert_eq!(client_id, "client");
        assert_eq!(ownership_service.as_deref(), Some(SERVICES_URL));
        assert!(!profile.is_expired(ferrite_accounts::auth::now_unix()));
        let tokens = store
            .load("069a79f444e94726a5befca90e38aaf5")
            .unwrap()
            .unwrap();
        assert_eq!(tokens.access_token, "mc-access-2");
        assert_eq!(tokens.refresh_token.as_deref(), Some("ms-refresh-2"));
    }

    #[test]
    fn tokens_left_by_earlier_versions_are_removed_not_used() {
        let dir = tempfile::tempdir().unwrap();
        let (launcher, _net, store) = account_launcher(dir.path());
        let path = launcher.layout.accounts_file();
        std::fs::write(
            &path,
            r#"{"accounts":[{"kind":"microsoft","session":{"name":"Alex","uuid":"u1",
            "access_token":"old-access","user_type":"msa","expires_at":99999999999},
            "refresh_token":"old-refresh","client_id":"c"}],"selected":"u1"}"#,
        )
        .unwrap();
        let accounts = launcher.load_accounts().unwrap();
        let text = std::fs::read_to_string(&path).unwrap();
        assert!(!text.contains("old-"), "{text}");
        assert!(store.ids().is_empty());
        assert!(matches!(
            launcher.session_for(accounts.find(None).unwrap()),
            Err(LauncherError::SignInAgain(_))
        ));
    }

    /// A launcher with the owner of [`login`] signed in and saved.
    fn owner_launcher(
        dir: &Path,
        login: MicrosoftLogin,
    ) -> (
        Launcher,
        Arc<ferrite_net::memory::MemoryTransport>,
        Arc<ferrite_accounts::MemoryStore>,
    ) {
        let (launcher, net, store) = account_launcher(dir);
        let mut accounts = Accounts::default();
        launcher
            .add_microsoft_account(&mut accounts, login, "client")
            .unwrap();
        launcher.save_accounts(&accounts).unwrap();
        (launcher, net, store)
    }

    fn may_play_offline(launcher: &Launcher) -> bool {
        match launcher.require_owner(&ferrite_accounts::auth::offline("Steve").unwrap()) {
            Ok(()) => true,
            Err(LauncherError::OfflineNeedsOwner) => false,
            Err(e) => panic!("{e}"),
        }
    }

    #[test]
    fn offline_play_needs_a_signed_in_owner() {
        let dir = tempfile::tempdir().unwrap();
        let (launcher, _net, _store) = account_launcher(dir.path());
        let mut accounts = Accounts::default();
        assert!(matches!(
            launcher.add_offline_account(&mut accounts, "Steve"),
            Err(LauncherError::OfflineNeedsOwner)
        ));
        // As an earlier version stored it.
        accounts.upsert(Account::Offline {
            name: "Steve".into(),
        });
        launcher.save_accounts(&accounts).unwrap();
        assert!(!may_play_offline(&launcher));

        launcher
            .add_microsoft_account(&mut accounts, login(1), "client")
            .unwrap();
        launcher.save_accounts(&accounts).unwrap();
        // The token expired long ago; that does not matter offline.
        assert!(may_play_offline(&launcher));
        launcher.add_offline_account(&mut accounts, "Alex").unwrap();
        assert_eq!(accounts.find(None).unwrap().id(), "offline:Alex");
        assert!(matches!(
            launcher.add_offline_account(&mut accounts, "no spaces"),
            Err(LauncherError::Offline(_))
        ));

        let removed = accounts.remove("Notch").unwrap();
        launcher.save_accounts(&accounts).unwrap();
        launcher.forget_tokens(&removed).unwrap();
        assert!(!may_play_offline(&launcher));
    }

    #[test]
    fn no_command_line_without_an_owner() {
        let dir = tempfile::tempdir().unwrap();
        let (launcher, _net, _store) = owner_launcher(dir.path(), login(1));
        let prepared = Prepared {
            installed: InstalledVersion {
                version: serde_json::from_str(
                    r#"{"id":"1.21.1","type":"release","mainClass":"Main","minecraftArguments":""}"#,
                )
                .unwrap(),
                chain: vec!["1.21.1".into()],
                client_jar: dir.path().join("client.jar"),
                libraries: Default::default(),
                assets: ferrite_install::assets::AssetLocations {
                    assets_root: dir.path().join("assets"),
                    game_assets: dir.path().join("assets"),
                },
                logging_config: None,
                natives_dir: dir.path().join("natives"),
            },
            java: JavaInstall {
                executable: "java".into(),
                version: "21".into(),
                major: 21,
                arch: None,
                vendor: None,
            },
        };
        let steve = ferrite_accounts::auth::offline("Steve").unwrap();
        assert!(launcher.command(&prepared, &steve).is_ok());
        launcher.save_accounts(&Accounts::default()).unwrap();
        assert!(matches!(
            launcher.command(&prepared, &steve),
            Err(LauncherError::OfflineNeedsOwner)
        ));
    }

    #[test]
    fn an_owner_in_the_file_alone_is_not_enough() {
        let dir = tempfile::tempdir().unwrap();
        let (launcher, _net, store) = owner_launcher(dir.path(), login(1));
        assert!(may_play_offline(&launcher));
        store.delete("069a79f444e94726a5befca90e38aaf5").unwrap();
        assert!(!may_play_offline(&launcher));
    }

    #[test]
    fn a_replaced_services_address_confirms_nothing() {
        let dir = tempfile::tempdir().unwrap();
        let far = ferrite_accounts::auth::now_unix() + 3600;
        let login = MicrosoftLogin {
            ownership_service: "http://127.0.0.1:9".into(),
            ..login(far)
        };
        let (launcher, _net, _store) = owner_launcher(dir.path(), login);
        assert!(!may_play_offline(&launcher));
        // Nor does it let the account itself play.
        let accounts = launcher.load_accounts().unwrap();
        let (session, _) = launcher.session_for(accounts.find(None).unwrap()).unwrap();
        assert!(matches!(
            launcher.require_owner(&session),
            Err(LauncherError::OwnershipNotConfirmed(name)) if name == "Notch"
        ));
    }

    #[test]
    fn a_refresh_that_finds_no_game_ends_offline_play() {
        let dir = tempfile::tempdir().unwrap();
        let (launcher, net, _store) = owner_launcher(dir.path(), login(1));
        let refresh = || {
            let accounts = launcher.load_accounts().unwrap();
            launcher.session_for(accounts.find(None).unwrap())
        };
        // Services that cannot be reached or do not work change nothing.
        route_refresh(&net);
        net.route(MC_PROFILE_URL, 500, b"{}".to_vec());
        assert!(refresh().is_err());
        assert!(may_play_offline(&launcher));

        net.route(MC_PROFILE_URL, 404, b"{}".to_vec());
        assert!(matches!(
            refresh(),
            Err(LauncherError::Auth(AuthError::NotOwned))
        ));
        assert!(!may_play_offline(&launcher));

        // Bought again: the next refresh confirms it.
        route_refresh(&net);
        let updated = refresh().unwrap().1.unwrap();
        let mut accounts = launcher.load_accounts().unwrap();
        accounts.upsert(updated);
        launcher.save_accounts(&accounts).unwrap();
        assert!(may_play_offline(&launcher));
    }

    #[test]
    fn offline_accounts_need_no_store() {
        let dir = tempfile::tempdir().unwrap();
        let (launcher, _net, store) = account_launcher(dir.path());
        let account = Account::Offline {
            name: "Steve".into(),
        };
        let (session, _) = launcher.session_for(&account).unwrap();
        assert_eq!(session.user_type, ferrite_accounts::auth::UserType::Legacy);
        launcher.forget_tokens(&account).unwrap();
        assert!(store.ids().is_empty());
    }
}
