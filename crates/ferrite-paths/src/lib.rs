//! On-disk directory layout used by the launcher.
//!
//! The layout mirrors the one used by the official launcher so that
//! shared files (libraries, assets) can be reused between versions:
//!
//! ```text
//! <root>/
//!   versions/<id>/<id>.json
//!   versions/<id>/<id>.jar
//!   versions/<id>/natives/
//!   libraries/<maven path>
//!   assets/indexes/<index>.json
//!   assets/objects/<hh>/<hash>
//!   assets/virtual/<index>/...
//!   assets/log_configs/<file>
//!   runtimes/<component>/<platform>/
//!   profiles/<id>.json         (launch profiles)
//!   profiles/_state.json       (selected profile)
//!   profiles/_folders.json     (where each profile's game directory is)
//!   profiles/_order.json       (the user's own order of the profiles)
//!   instances/<id>/            (per-profile game directories; the user
//!                              may give them other names)
//!   instances/.importing-*/    (what is being copied from another launcher)
//!   repos/<id>.git/            (git history of a profile, when enabled)
//!   culprit/<id>/              (search for the mods behind a problem)
//!   mod-updates/<id>/          (what the last update of mods replaced)
//!   mod-projects/<id>/         (projects of the user's that mods are built from)
//!   play-time/<id>/            (how long a profile was played)
//!   tmp/                       (installer scratch space)
//! ```
//!
//! This crate performs no I/O; it only computes paths.

use std::path::{Path, PathBuf};

/// Name of the directory used under the platform data directory.
pub const DEFAULT_DIR_NAME: &str = "ferrite";

/// Folder in a game directory for what Ferrite itself notes about it.
pub const NOTES_DIR: &str = ".ferrite";
/// File in a game directory with the ids of the profiles it belongs to,
/// one on each line, and nothing else. It is in [`NOTES_DIR`].
pub const PROFILE_ID_FILE: &str = ".ferrite/profile_id";

/// How the names of folders in `instances` begin in which a game directory
/// is still being put together. None of them is a profile's.
pub const IMPORT_DIR_PREFIX: &str = ".importing-";

/// Shared directory layout rooted at a single directory.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Layout {
    root: PathBuf,
}

impl Layout {
    pub fn new(root: impl Into<PathBuf>) -> Self {
        Self { root: root.into() }
    }

    /// The default root for the current platform, if it can be determined.
    ///
    /// * Linux: `$XDG_DATA_HOME/ferrite` or `~/.local/share/ferrite`
    /// * macOS: `~/Library/Application Support/ferrite`
    /// * Windows: `%APPDATA%\ferrite`
    pub fn default_root() -> Option<PathBuf> {
        data_dir().map(|d| d.join(DEFAULT_DIR_NAME))
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    pub fn versions_dir(&self) -> PathBuf {
        self.root.join("versions")
    }

    pub fn version_dir(&self, id: &str) -> PathBuf {
        self.versions_dir().join(id)
    }

    pub fn version_json(&self, id: &str) -> PathBuf {
        self.version_dir(id).join(format!("{id}.json"))
    }

    pub fn version_jar(&self, id: &str) -> PathBuf {
        self.version_dir(id).join(format!("{id}.jar"))
    }

    pub fn natives_dir(&self, id: &str) -> PathBuf {
        self.version_dir(id).join("natives")
    }

    pub fn libraries_dir(&self) -> PathBuf {
        self.root.join("libraries")
    }

    /// Path of a library given its repository-relative path
    /// (for example `org/lwjgl/lwjgl/3.3.3/lwjgl-3.3.3.jar`).
    pub fn library(&self, relative: &str) -> PathBuf {
        join_relative(&self.libraries_dir(), relative)
    }

    pub fn assets_dir(&self) -> PathBuf {
        self.root.join("assets")
    }

    pub fn asset_index(&self, index_id: &str) -> PathBuf {
        self.assets_dir()
            .join("indexes")
            .join(format!("{index_id}.json"))
    }

    pub fn asset_objects_dir(&self) -> PathBuf {
        self.assets_dir().join("objects")
    }

    /// Location of a content-addressed asset object.
    pub fn asset_object(&self, hash: &str) -> PathBuf {
        let prefix = hash.get(..2).unwrap_or(hash);
        self.asset_objects_dir().join(prefix).join(hash)
    }

    /// Directory for "virtual" (legacy, name-addressed) asset indexes.
    pub fn virtual_assets_dir(&self, index_id: &str) -> PathBuf {
        self.assets_dir().join("virtual").join(index_id)
    }

    pub fn log_configs_dir(&self) -> PathBuf {
        self.assets_dir().join("log_configs")
    }

    pub fn log_config(&self, file_id: &str) -> PathBuf {
        self.log_configs_dir().join(file_id)
    }

    pub fn runtimes_dir(&self) -> PathBuf {
        self.root.join("runtimes")
    }

    pub fn runtime_dir(&self, component: &str, platform: &str) -> PathBuf {
        self.runtimes_dir().join(component).join(platform)
    }

    /// Cache file for the remote version manifest.
    pub fn manifest_cache(&self) -> PathBuf {
        self.versions_dir().join("version_manifest_v2.json")
    }

    /// Default game directory (saves, options, resource packs, logs).
    pub fn default_game_dir(&self) -> PathBuf {
        self.root.join("game")
    }

    /// Scratch space for installers, removed after each run.
    pub fn temp_dir(&self) -> PathBuf {
        self.root.join("tmp")
    }

    /// Mod files downloaded while planning an install, to read which mods
    /// they need. Kept outside game directories, which a sandboxed game
    /// may write to.
    pub fn mod_cache_dir(&self) -> PathBuf {
        self.root.join("cache").join("mods")
    }

    /// Icons of mods and packs, shrunk for lists by the desktop app.
    pub fn icon_cache_dir(&self) -> PathBuf {
        self.root.join("cache").join("icons")
    }

    /// The older lines of the logs that the desktop app shows, while it
    /// runs. The files have no names, so the directory looks empty.
    pub fn log_overflow_dir(&self) -> PathBuf {
        self.root.join("cache").join("logs")
    }

    /// What the Javas on this computer said about themselves. Kept
    /// outside game directories, like the mod cache.
    pub fn java_memory_file(&self) -> PathBuf {
        self.root.join("cache").join("java.json")
    }

    /// File used to persist signed-in accounts.
    pub fn accounts_file(&self) -> PathBuf {
        self.root.join("accounts.json")
    }

    /// Skins and capes Ferrite keeps for Microsoft accounts, to put
    /// back at every launch.
    pub fn kept_looks_dir(&self) -> PathBuf {
        self.root.join("kept-looks")
    }

    /// What account `id` keeps: the arm model, the cape and where the
    /// skin came from.
    pub fn kept_look(&self, id: &str) -> PathBuf {
        self.kept_looks_dir().join(format!("{id}.json"))
    }

    /// The skin picture account `id` keeps.
    pub fn kept_skin(&self, id: &str) -> PathBuf {
        self.kept_looks_dir().join(format!("{id}.png"))
    }

    /// Skins kept to choose from later: those added by the user and those
    /// Minecraft services showed on an account. Shared by all accounts.
    pub fn skin_library_dir(&self) -> PathBuf {
        self.root.join("skin-library")
    }

    /// The list of skins in the library, with their names and arm models.
    pub fn skin_library_file(&self) -> PathBuf {
        self.skin_library_dir().join("library.json")
    }

    /// The picture of library skin `id`.
    pub fn library_skin(&self, id: &str) -> PathBuf {
        self.skin_library_dir().join(format!("{id}.png"))
    }

    /// Directory holding one JSON file per launch profile.
    pub fn profiles_dir(&self) -> PathBuf {
        self.root.join("profiles")
    }

    /// File of the launch profile `id`.
    pub fn profile_file(&self, id: &str) -> PathBuf {
        self.profiles_dir().join(format!("{id}.json"))
    }

    /// Profile state shared by all profiles (which one is selected).
    pub fn profiles_state_file(&self) -> PathBuf {
        self.profiles_dir().join("_state.json")
    }

    /// Settings for the profiles that have none of their own.
    pub fn profile_defaults_file(&self) -> PathBuf {
        self.profiles_dir().join("_defaults.json")
    }

    /// Where the game directory of each profile was seen the last time.
    pub fn folders_file(&self) -> PathBuf {
        self.profiles_dir().join("_folders.json")
    }

    /// The order the user gave the profiles.
    pub fn order_file(&self) -> PathBuf {
        self.profiles_dir().join("_order.json")
    }

    /// Directory of the pictures that profiles have as their icon.
    pub fn profile_icons_dir(&self) -> PathBuf {
        self.root.join("profile-icons")
    }

    /// Directory holding one JSON file per profile template.
    pub fn templates_dir(&self) -> PathBuf {
        self.root.join("templates")
    }

    /// File of the profile template `id`.
    pub fn template_file(&self, id: &str) -> PathBuf {
        self.templates_dir().join(format!("{id}.json"))
    }

    /// Directory holding the game directories of profiles that have
    /// their own one.
    pub fn instances_dir(&self) -> PathBuf {
        self.root.join("instances")
    }

    /// Game directory of profile `id` when it does not share one, unless
    /// its folder was given another name.
    pub fn instance_dir(&self, id: &str) -> PathBuf {
        self.instances_dir().join(id)
    }

    /// Directory of the search for the mods behind a problem of profile
    /// `id`: its state and a copy of the game directory to start.
    pub fn culprit_dir(&self, id: &str) -> PathBuf {
        self.root.join("culprit").join(id)
    }

    /// What is known of that search so far.
    pub fn culprit_file(&self, id: &str) -> PathBuf {
        self.culprit_dir(id).join("search.json")
    }

    /// The game directory of that search.
    pub fn culprit_game_dir(&self, id: &str) -> PathBuf {
        self.culprit_dir(id).join("game")
    }

    /// Directory of the jars that the last update of the mods of profile
    /// `id` replaced. Kept outside its game directory, which a sandboxed
    /// game may write to and the git history holds.
    pub fn mod_update_dir(&self, id: &str) -> PathBuf {
        self.root.join("mod-updates").join(id)
    }

    /// Directory of the projects that mods of profile `id` are built from:
    /// which ones, with the command for each, and what the last builds wrote.
    /// The commands run as the user. This is outside of its game directory,
    /// which a sandboxed game may write to and a git history or a modpack
    /// can change.
    pub fn mod_projects_dir(&self, id: &str) -> PathBuf {
        self.root.join("mod-projects").join(id)
    }

    /// Copies of the mods of sandboxed games, one for each content, and
    /// what was in each profile's `mods` when its game started. Kept outside
    /// game directories, which a sandboxed game may write to.
    pub fn mod_guard_dir(&self) -> PathBuf {
        self.root.join("mod-guard")
    }

    /// The copies of [`Self::mod_guard_dir`], named by their SHA-256.
    pub fn mod_guard_copies(&self) -> PathBuf {
        self.mod_guard_dir().join("copies")
    }

    /// What was in the `mods` of profile `id` when its sandboxed game last
    /// started.
    pub fn mod_guard_record(&self, id: &str) -> PathBuf {
        self.mod_guard_dir()
            .join("profiles")
            .join(format!("{id}.json"))
    }

    /// Where files that a sandboxed game of profile `id` added to its `mods`
    /// go when the mods are put back.
    pub fn mod_guard_taken_out(&self, id: &str) -> PathBuf {
        self.mod_guard_dir().join("taken-out").join(id)
    }

    /// What the sandboxed games of profile `id` tried to reach outside their
    /// own files. Not in the game directory, which they may write to.
    pub fn sandbox_log(&self, id: &str) -> PathBuf {
        self.root.join("sandbox-log").join(format!("{id}.json"))
    }

    /// Directory of the games of profile `id` and how long each took.
    pub fn play_time_dir(&self, id: &str) -> PathBuf {
        self.root.join("play-time").join(id)
    }

    /// The games of profile `id` that ended, one on each line.
    pub fn play_time_file(&self, id: &str) -> PathBuf {
        self.play_time_dir(id).join("games.jsonl")
    }

    /// How long profile `id` was played in the launcher it was copied from.
    pub fn play_time_before_file(&self, id: &str) -> PathBuf {
        self.play_time_dir(id).join("before.json")
    }

    /// Directory holding the dedicated servers of profiles.
    pub fn servers_dir(&self) -> PathBuf {
        self.root.join("servers")
    }

    /// Directory the server of profile `id` runs in (its world,
    /// `server.properties`, `mods`).
    pub fn server_dir(&self, id: &str) -> PathBuf {
        self.servers_dir().join(id)
    }

    /// Directory holding the git repositories of profiles.
    pub fn repos_dir(&self) -> PathBuf {
        self.root.join("repos")
    }

    /// Git directory of profile `id`. It is kept outside the game
    /// directory, so a sandboxed game, which may write to its game
    /// directory, cannot change the repository's hooks or settings.
    pub fn profile_repo(&self, id: &str) -> PathBuf {
        self.repos_dir().join(format!("{id}.git"))
    }

    /// Git directory of the server of profile `id`: a repository of its
    /// own, apart from the profile's, and outside the server directory.
    /// (`servers` has no `.git` ending, so no profile repository can be
    /// named like it.)
    pub fn server_repo(&self, id: &str) -> PathBuf {
        self.repos_dir().join("servers").join(format!("{id}.git"))
    }
}

/// Whether `id` can be used as a version directory name.
///
/// Version ids from remote metadata (mod loader profiles in particular)
/// become directory and file names, so they must not contain path
/// separators or be `.` / `..`.
pub fn is_valid_version_id(id: &str) -> bool {
    !id.is_empty()
        && id != "."
        && id != ".."
        && id.len() <= 128
        && !id.chars().any(|c| {
            matches!(c, '/' | '\\' | ':' | '*' | '?' | '"' | '<' | '>' | '|') || c.is_control()
        })
}

/// Join a `/`-separated relative path onto `base`, ignoring empty,
/// `.` and `..` segments so that remote data cannot escape `base`.
pub fn join_relative(base: &Path, relative: &str) -> PathBuf {
    let mut out = base.to_path_buf();
    for part in relative.split(['/', '\\']) {
        if part.is_empty() || part == "." || part == ".." {
            continue;
        }
        out.push(part);
    }
    out
}

fn data_dir() -> Option<PathBuf> {
    let env = |k: &str| {
        std::env::var_os(k)
            .filter(|v| !v.is_empty())
            .map(PathBuf::from)
    };
    if cfg!(target_os = "windows") {
        env("APPDATA")
    } else if cfg!(target_os = "macos") {
        env("HOME").map(|h| h.join("Library").join("Application Support"))
    } else {
        env("XDG_DATA_HOME").or_else(|| env("HOME").map(|h| h.join(".local").join("share")))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn object_path_uses_hash_prefix() {
        let l = Layout::new("/r");
        assert_eq!(
            l.asset_object("abcdef"),
            PathBuf::from("/r/assets/objects/ab/abcdef")
        );
    }

    #[test]
    fn relative_join_cannot_escape() {
        let p = join_relative(Path::new("/base"), "../../etc/./passwd");
        assert_eq!(p, PathBuf::from("/base/etc/passwd"));
    }

    #[test]
    fn version_id_validation() {
        assert!(is_valid_version_id("fabric-loader-0.16.9-1.21.1"));
        assert!(is_valid_version_id("1.14 Pre-Release 1"));
        for bad in ["", ".", "..", "a/b", "a\\b", "c:x", "a\nb"] {
            assert!(!is_valid_version_id(bad), "{bad:?}");
        }
    }

    #[test]
    fn profile_paths() {
        let l = Layout::new("/r");
        assert_eq!(l.profile_file("pvp"), PathBuf::from("/r/profiles/pvp.json"));
        assert_eq!(
            l.profiles_state_file(),
            PathBuf::from("/r/profiles/_state.json")
        );
        assert_eq!(l.instance_dir("pvp"), PathBuf::from("/r/instances/pvp"));
        assert_eq!(l.profile_repo("pvp"), PathBuf::from("/r/repos/pvp.git"));
        assert_eq!(
            l.server_repo("pvp"),
            PathBuf::from("/r/repos/servers/pvp.git")
        );
        assert_eq!(
            l.template_file("fabric-qol"),
            PathBuf::from("/r/templates/fabric-qol.json")
        );
    }

    #[test]
    fn version_paths() {
        let l = Layout::new("/r");
        assert_eq!(
            l.version_json("1.21"),
            PathBuf::from("/r/versions/1.21/1.21.json")
        );
        assert_eq!(
            l.version_jar("1.21"),
            PathBuf::from("/r/versions/1.21/1.21.jar")
        );
    }
}
