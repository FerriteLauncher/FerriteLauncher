//! Stores launch profiles on disk.
//!
//! Each profile is one JSON file, `<root>/profiles/<id>.json`, so a
//! broken or hand-edited file only affects that profile. Which profile is
//! selected is kept in `<root>/profiles/_state.json`, and what profiles
//! without a setting of their own use in `<root>/profiles/_defaults.json`.
//! Files are written to a temporary file first and then renamed into place.
//!
//! Where the game directory of each profile was seen is kept in
//! `<root>/profiles/_folders.json`, so that a folder which got another
//! name is found again whenever a profile is read. When it is not certain
//! which folder it is, [`ProfileStore::get`] and the like fail rather than
//! let anything start in a wrong or empty one; [`ProfileStore::list`] and
//! [`ProfileStore::read`] return such a profile with the problem in
//! [`Profile::folder`], and [`ProfileStore::use_folder`] settles it.
//!
//! The order the user gave the profiles, if any, is in
//! `<root>/profiles/_order.json`; see [`crate::order`].
//!
//! The store has no cache and no lock: every call reads the files again,
//! and two programs saving the same profile at the same time keep the
//! last write.

use std::collections::BTreeMap;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use crate::folder::FolderProblem;
use crate::folders::Folders;
use crate::groups::group_key;
use crate::order::Order;
use crate::{
    GameDir, Profile, ProfileDefaults, ProfileEdit, ProfileError, SandboxSettings, play_time,
};
use ferrite_paths::Layout;
use serde::{Deserialize, Serialize};

#[derive(Debug, thiserror::Error)]
pub enum ProfilesError {
    #[error("I/O error on {path}")]
    Io {
        path: PathBuf,
        #[source]
        source: io::Error,
    },
    #[error("profile file {path} is corrupt")]
    Corrupt {
        path: PathBuf,
        #[source]
        source: serde_json::Error,
    },
    #[error("profile file {path} names a different id ({found:?})")]
    IdMismatch { path: PathBuf, found: String },
    #[error(transparent)]
    Invalid(#[from] ProfileError),
    #[error("no profile {0:?}")]
    NotFound(String),
    #[error("a profile named {0:?} already exists")]
    NameTaken(String),
    #[error("no group {0:?}")]
    NoGroup(String),
    #[error("a group named {0:?} already exists")]
    GroupTaken(String),
    #[error("no profile is selected")]
    NoneSelected,
    #[error("{}", problem.message(name))]
    UnknownFolder {
        name: String,
        problem: Box<FolderProblem>,
    },
    #[error(
        "{0} cannot be the profile's folder: it is not a folder in {1}, or another profile uses it"
    )]
    NotAFolder(PathBuf, PathBuf),
    #[error("not a PNG picture of at most 1 MiB")]
    NotAPicture,
    #[error("the profile uses the shared game directory; it has no folder of its own")]
    SharedFolder,
    #[error("the game directory of {id:?} was not deleted")]
    GameDir {
        id: String,
        path: PathBuf,
        #[source]
        source: io::Error,
    },
}

/// Which folder a profile is to use from now on; see
/// [`ProfileStore::use_folder`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FolderChoice {
    /// This one, as it is.
    Existing(PathBuf),
    /// A new, empty one.
    Empty,
}

type Result<T, E = ProfilesError> = std::result::Result<T, E>;

/// All readable profiles, plus the files that could not be read.
#[derive(Debug, Default)]
pub struct ProfileList {
    /// In the user's own order, or sorted by name (ignoring case).
    pub profiles: Vec<Profile>,
    /// The user's own order, if there is one.
    pub order: Option<Order>,
    /// Files that are unreadable, corrupt or invalid. They are left
    /// untouched so that nothing is lost.
    pub problems: Vec<(PathBuf, ProfilesError)>,
}

impl ProfileList {
    /// Profiles sorted by last launch, most recent first; never-played
    /// ones last, newest first.
    pub fn recent(&self) -> Vec<&Profile> {
        let mut v: Vec<&Profile> = self.profiles.iter().collect();
        v.sort_by_key(|p| std::cmp::Reverse((p.last_played, p.created_at)));
        v
    }
}

/// What [`ProfileStore::delete`] removed.
#[derive(Debug)]
pub struct Deleted {
    pub profile: Profile,
    /// The game directory, if it was deleted too.
    pub game_dir: Option<PathBuf>,
    /// The git history of the game directory, if it was deleted too.
    pub repo: Option<PathBuf>,
    /// The profile's server directory (world included), if it was
    /// deleted too.
    pub server: Option<PathBuf>,
    /// The git history of the server directory, if it was deleted too.
    pub server_repo: Option<PathBuf>,
}

#[derive(Debug, Default, Serialize, Deserialize)]
struct State {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    selected: Option<String>,
    #[serde(flatten)]
    extra: BTreeMap<String, serde_json::Value>,
}

/// Reads and writes profiles under one launcher root.
#[derive(Debug, Clone)]
pub struct ProfileStore {
    layout: Layout,
    /// What the games of profiles created here are kept from at first.
    new_sandbox: SandboxSettings,
}

impl ProfileStore {
    pub fn new(layout: Layout) -> Self {
        Self {
            layout,
            new_sandbox: SandboxSettings::default(),
        }
    }

    /// The same store, whose new profiles start with `sandbox` where their
    /// settings do not say otherwise. Profiles that are there keep their own.
    #[must_use]
    pub fn with_new_sandbox(mut self, sandbox: SandboxSettings) -> Self {
        self.new_sandbox = sandbox;
        self
    }

    pub fn layout(&self) -> &Layout {
        &self.layout
    }

    /// Read every profile and find its folder.
    pub fn list(&self) -> Result<ProfileList> {
        let mut list = self.read_all()?;
        let mut folders = Folders::open(&self.layout);
        folders.drop_deleted();
        for p in &mut list.profiles {
            p.folder = folders.find(p);
            p.play_time = play_time::read(&self.layout, &p.id);
        }
        folders.save();
        // The list matters more than its order.
        list.order = self.order().unwrap_or(None);
        if let Some(order) = &list.order {
            order.sort(&mut list.profiles);
        }
        Ok(list)
    }

    /// Every profile, by name.
    pub(crate) fn read_all(&self) -> Result<ProfileList> {
        let dir = self.layout.profiles_dir();
        let entries = match fs::read_dir(&dir) {
            Ok(e) => e,
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(ProfileList::default()),
            Err(source) => return Err(ProfilesError::Io { path: dir, source }),
        };
        let mut list = ProfileList::default();
        for entry in entries {
            let entry = entry.map_err(|source| ProfilesError::Io {
                path: dir.clone(),
                source,
            })?;
            let path = entry.path();
            let Some(id) = profile_id_of(&path) else {
                continue;
            };
            match read_profile(&path, &id) {
                Ok(p) => list.profiles.push(p),
                Err(e) => list.problems.push((path, e)),
            }
        }
        list.profiles.sort_by_key(|p| p.name.to_lowercase());
        Ok(list)
    }

    /// The profile with this exact id. Fails when it is not known which
    /// folder is its game directory.
    pub fn get(&self, id: &str) -> Result<Profile> {
        known(self.found(self.load(id)?))
    }

    /// What the network of the games of a profile goes by, for a game that
    /// follows it while it runs.
    pub fn sandbox_network(&self, id: &str) -> Result<crate::NetworkSettings> {
        Ok(self.load(id)?.sandbox.network)
    }

    /// `profile` with its folder looked for and its play time read.
    fn found(&self, mut profile: Profile) -> Profile {
        let mut folders = Folders::open(&self.layout);
        profile.folder = folders.find(&profile);
        folders.save();
        profile.play_time = play_time::read(&self.layout, &profile.id);
        profile
    }

    fn load(&self, id: &str) -> Result<Profile> {
        if !crate::is_valid_profile_id(id) {
            return Err(ProfilesError::NotFound(id.to_owned()));
        }
        let path = self.layout.profile_file(id);
        if !path.exists() {
            return Err(ProfilesError::NotFound(id.to_owned()));
        }
        read_profile(&path, id)
    }

    /// Find a profile by id, or else by name (ignoring case). Fails when it
    /// is not known which folder is its game directory.
    pub fn find(&self, key: &str) -> Result<Profile> {
        known(self.read(key)?)
    }

    /// Like [`ProfileStore::find`] for what does not touch the game
    /// directory: also returns a profile whose folder is not known.
    pub fn read(&self, key: &str) -> Result<Profile> {
        Ok(self.found(self.load_by(key)?))
    }

    fn load_by(&self, key: &str) -> Result<Profile> {
        match self.load(key) {
            Err(ProfilesError::NotFound(_)) => {}
            other => return other,
        }
        self.read_all()?
            .profiles
            .into_iter()
            .find(|p| p.name.eq_ignore_ascii_case(key.trim()))
            .ok_or_else(|| ProfilesError::NotFound(key.to_owned()))
    }

    /// `find(key)` when a key is given, otherwise the selected profile.
    pub fn resolve(&self, key: Option<&str>) -> Result<Profile> {
        known(self.resolve_read(key)?)
    }

    /// `read(key)` when a key is given, otherwise the selected profile.
    pub fn resolve_read(&self, key: Option<&str>) -> Result<Profile> {
        match key {
            Some(k) => self.read(k),
            None => {
                let id = self.selected()?.ok_or(ProfilesError::NoneSelected)?;
                self.read(&id)
            }
        }
    }

    /// The game directory of `profile` as it is now, also when `profile`
    /// was read a while ago. Fails when it is not known which folder it
    /// is, so that nothing is made in its place.
    pub fn game_dir_of(&self, profile: &Profile) -> Result<PathBuf> {
        if !self.layout.profile_file(&profile.id).exists() {
            return Ok(profile.game_dir_path(&self.layout));
        }
        // Not saved: an older `profile` may have other settings.
        let folder = Folders::open(&self.layout).find(profile);
        Ok(known(Profile {
            folder,
            ..profile.clone()
        })?
        .game_dir_path(&self.layout))
    }

    /// Settle which folder the profile `key` uses. The folders themselves
    /// stay as they are, but for the id file of the chosen one;
    /// [`FolderChoice::Empty`] makes a new one. A folder outside
    /// `instances` becomes the profile's custom game directory.
    pub fn use_folder(&self, key: &str, choice: &FolderChoice) -> Result<Profile> {
        let mut profile = self.load_by(key)?;
        let id = profile.id.clone();
        match (&profile.game_dir, choice) {
            (GameDir::Shared, _) => return Err(ProfilesError::SharedFolder),
            (GameDir::Instance, FolderChoice::Empty) => {
                let mut folders = Folders::open(&self.layout);
                folders
                    .make_empty(&id)
                    .map_err(|source| ProfilesError::Io {
                        path: self.layout.instance_dir(&id),
                        source,
                    })?;
                folders.save();
            }
            (GameDir::Instance, FolderChoice::Existing(path))
                if path.starts_with(self.layout.instances_dir()) =>
            {
                let mut folders = Folders::open(&self.layout);
                if !folders.can_take(&id, path) {
                    return Err(ProfilesError::NotAFolder(
                        path.clone(),
                        self.layout.instances_dir(),
                    ));
                }
                folders.take_own(&id, path);
                folders.save();
            }
            // One that was moved out of `instances` is a custom one now.
            (GameDir::Instance | GameDir::Custom { .. }, choice) => {
                let (path, ready) = match choice {
                    FolderChoice::Existing(path) => {
                        let ready = fs::metadata(path).and_then(|m| match m.is_dir() {
                            true => Ok(()),
                            false => Err(io::ErrorKind::NotADirectory.into()),
                        });
                        (path.clone(), ready)
                    }
                    FolderChoice::Empty => {
                        let path = self.found(profile.clone()).game_dir_path(&self.layout);
                        let ready = fs::create_dir_all(&path).and_then(|()| {
                            match ferrite_notes::only_id(&path) {
                                true => Ok(()),
                                false => Err(io::ErrorKind::DirectoryNotEmpty.into()),
                            }
                        });
                        (path, ready)
                    }
                };
                if let Err(source) = ready {
                    return Err(ProfilesError::Io { path, source });
                }
                let mut folders = Folders::open(&self.layout);
                folders.forget_chosen(&id);
                folders.save();
                profile.game_dir = GameDir::Custom { path };
                self.write(&profile)?;
            }
        }
        known(self.found(profile))
    }

    /// Create a profile for `version` named `name`, with `settings`
    /// applied on top of the defaults. The id is derived from the name.
    /// The first profile created is selected.
    pub fn create(&self, name: &str, version: &str, settings: &ProfileEdit) -> Result<Profile> {
        let name = name.trim();
        crate::validate_name(name)?;
        let mut profile = Profile::new(self.free_id(name), name, version);
        profile.sandbox = self.new_sandbox.clone();
        settings.apply(&mut profile)?;
        self.adopt_group_spelling(&mut profile)?;
        self.insert(profile)
    }

    /// Create `profile`, which has a folder of its own, with `files` as that
    /// folder: a folder in `instances` that nothing else uses. It gets a
    /// new name with that, and the profile an id. When this fails, `files`
    /// is still there. It starts with the sandbox of new profiles.
    pub fn create_with_files(&self, mut profile: Profile, files: &Path) -> Result<Profile> {
        profile.game_dir = GameDir::Instance;
        profile.sandbox = self.new_sandbox.clone();
        profile.id = self.free_id(&profile.name);
        self.adopt_group_spelling(&mut profile)?;
        // So that a name that is taken is noticed before.
        self.check(&profile)?;
        let dir = self.layout.instance_dir(&profile.id);
        let io = |source| ProfilesError::Io {
            path: dir.clone(),
            source,
        };
        rename(files, &dir).map_err(io)?;
        let file = self.layout.profile_file(&profile.id);
        self.insert(profile).inspect_err(|_| {
            let _ = fs::remove_file(file);
            let _ = rename(&dir, files);
        })
    }

    /// Store a copy of the profile `key` under a new name. The copy gets
    /// its own id, and its place after the original where the user has an
    /// order of their own; game files are not copied.
    pub fn duplicate(&self, key: &str, new_name: &str) -> Result<Profile> {
        let source = self.load_by(key)?;
        let new_name = new_name.trim();
        crate::validate_name(new_name)?;
        let copy = self.insert(source.duplicate(self.free_id(new_name), new_name))?;
        self.order_after(&copy.id, &source.id)?;
        Ok(copy)
    }

    fn insert(&self, mut profile: Profile) -> Result<Profile> {
        profile.created_at = now_unix();
        self.write(&profile)?;
        if self.selected()?.is_none() {
            self.select(&profile.id)?;
        }
        Ok(self.found(profile))
    }

    /// Apply `edit` to the profile `key` and save it. The id never
    /// changes, also when the name does.
    pub fn update(&self, key: &str, edit: &ProfileEdit) -> Result<Profile> {
        let mut profile = self.load_by(key)?;
        let before = profile.group.as_deref().map(group_key);
        edit.apply(&mut profile)?;
        if edit.group.is_some() {
            self.adopt_group_spelling(&mut profile)?;
        }
        self.write(&profile)?;
        if profile.group.as_deref().map(group_key) != before {
            self.order_last(&[&profile.id])?;
        }
        Ok(self.found(profile))
    }

    /// Save a profile that the caller changed directly (a UI form). The
    /// profile is validated and its name must stay unique.
    pub fn save(&self, profile: &Profile) -> Result<()> {
        self.write(profile)
    }

    /// The profiles there are, when `profile` can be saved beside them.
    fn check(&self, profile: &Profile) -> Result<ProfileList> {
        profile.validate()?;
        let others = self.read_all()?;
        if others
            .profiles
            .iter()
            .any(|p| p.id != profile.id && p.name.eq_ignore_ascii_case(&profile.name))
        {
            return Err(ProfilesError::NameTaken(profile.name.clone()));
        }
        Ok(others)
    }

    fn write(&self, profile: &Profile) -> Result<()> {
        let others = self.check(profile)?;
        let bytes = serde_json::to_vec_pretty(profile).expect("serializable");
        write_atomic(&self.layout.profile_file(&profile.id), &bytes)?;

        let before = others.profiles.iter().find(|p| p.id == profile.id);
        if before.is_none_or(|p| p.game_dir != profile.game_dir) {
            let mut folders = Folders::open(&self.layout);
            match &profile.game_dir {
                // When it cannot be made now, the first launch tells why.
                GameDir::Instance => {
                    let _ = folders.make_own(&profile.id);
                }
                GameDir::Custom { .. } => folders.forget_chosen(&profile.id),
                GameDir::Shared => {}
            }
            folders.save();
        }
        // One that cannot be read may have the picture.
        if let Some(before) = before.filter(|p| p.icon != profile.icon) {
            if others.problems.is_empty() {
                let now = others.profiles.iter().filter(|p| p.id != profile.id);
                self.drop_picture(before.icon.as_ref(), now);
            }
        }
        Ok(())
    }

    /// Delete the profile `key`. With `delete_game_dir`, its game
    /// directory is removed too, but only when the profile has a
    /// directory of its own (in `instances`) and it is certain which one
    /// that is; shared and custom directories are never deleted. Without
    /// `delete_game_dir`, a directory that holds nothing goes all the same. The git history of the game
    /// directory (`repos/<id>.git`) goes with it: it is deleted only
    /// when the game directory is. So does the profile's server directory
    /// (`servers/<id>`) and its history (`repos/servers/<id>.git`),
    /// whatever game directory the profile uses. A search for the mods
    /// behind a problem (`culprit/<id>`) holds only copies and always goes,
    /// and so do the jars kept to undo an update (`mod-updates/<id>`), the list
    /// of the projects that its mods are built from (`mod-projects/<id>`; the
    /// projects themselves stay), what was noted of its mods (`mod-guard/profiles/<id>.json`, `mod-guard/taken-out/<id>`),
    /// the play time (`play-time/<id>`), what its games tried to reach
    /// (`sandbox-log/<id>.json`) and the picture of its icon when no
    /// other profile has it.
    pub fn delete(&self, key: &str, delete_game_dir: bool) -> Result<Deleted> {
        let profile = self.read(key)?;
        // Which folder to delete is never guessed.
        let own_dir = (profile.game_dir.is_owned() && profile.folder.problem.is_none())
            .then(|| profile.game_dir_path(&self.layout));
        let was_selected = self.read_state()?.selected.as_deref() == Some(profile.id.as_str());
        let path = self.layout.profile_file(&profile.id);
        fs::remove_file(&path).map_err(|source| ProfilesError::Io { path, source })?;
        if was_selected {
            let next = self.read_all()?.recent().first().map(|p| p.id.clone());
            self.set_selected(next)?;
        }
        if let Ok(left) = self.read_all() {
            if left.problems.is_empty() {
                self.drop_picture(profile.icon.as_ref(), &left.profiles);
            }
        }
        // What cannot be deleted keeps its id from being used again.
        let _ = fs::remove_dir_all(self.layout.culprit_dir(&profile.id));
        let _ = fs::remove_dir_all(self.layout.mod_update_dir(&profile.id));
        let _ = fs::remove_dir_all(self.layout.mod_projects_dir(&profile.id));
        let _ = fs::remove_file(self.layout.mod_guard_record(&profile.id));
        let _ = fs::remove_dir_all(self.layout.mod_guard_taken_out(&profile.id));
        let _ = fs::remove_dir_all(self.layout.play_time_dir(&profile.id));
        let _ = fs::remove_file(self.layout.sandbox_log(&profile.id));
        let mut removed = None;
        if let Some(dir) = own_dir.clone().filter(|_| delete_game_dir) {
            match fs::remove_dir_all(&dir) {
                Ok(()) => removed = Some(dir),
                Err(e) if e.kind() == io::ErrorKind::NotFound => {}
                Err(source) => {
                    return Err(ProfilesError::GameDir {
                        id: profile.id,
                        path: dir,
                        source,
                    });
                }
            }
        }
        if let Some(dir) = own_dir.as_ref().filter(|_| !delete_game_dir) {
            crate::folders::remove_if_empty(dir);
        }
        // Failing to is no reason to keep the profile's files.
        let _ = self.order_without_deleted();
        let mut folders = Folders::open(&self.layout);
        folders.forget(&profile.id);
        folders.save();
        let mut repo = None;
        if delete_game_dir && own_dir.is_some() {
            let dir = self.layout.profile_repo(&profile.id);
            match fs::remove_dir_all(&dir) {
                Ok(()) => repo = Some(dir),
                Err(e) if e.kind() == io::ErrorKind::NotFound => {}
                Err(source) => {
                    return Err(ProfilesError::GameDir {
                        id: profile.id,
                        path: dir,
                        source,
                    });
                }
            }
        }
        // The server directory belongs to the profile alone, whatever
        // game directory it uses.
        let mut server = None;
        if delete_game_dir {
            let dir = self.layout.server_dir(&profile.id);
            let is_link = fs::symlink_metadata(&dir).is_ok_and(|m| m.file_type().is_symlink());
            let result = if is_link {
                fs::remove_file(&dir)
            } else {
                fs::remove_dir_all(&dir)
            };
            match result {
                Ok(()) => server = Some(dir),
                Err(e) if e.kind() == io::ErrorKind::NotFound => {}
                Err(source) => {
                    return Err(ProfilesError::GameDir {
                        id: profile.id,
                        path: dir,
                        source,
                    });
                }
            }
        }
        // So does the server's own history.
        let mut server_repo = None;
        if delete_game_dir {
            let dir = self.layout.server_repo(&profile.id);
            match fs::remove_dir_all(&dir) {
                Ok(()) => server_repo = Some(dir),
                Err(e) if e.kind() == io::ErrorKind::NotFound => {}
                Err(source) => {
                    return Err(ProfilesError::GameDir {
                        id: profile.id,
                        path: dir,
                        source,
                    });
                }
            }
        }
        Ok(Deleted {
            profile,
            game_dir: removed,
            repo,
            server,
            server_repo,
        })
    }

    /// Record that the profile `id` was launched at `when` (Unix seconds).
    pub fn mark_played(&self, id: &str, when: u64) -> Result<Profile> {
        let mut profile = self.load(id)?;
        profile.last_played = Some(when);
        self.write(&profile)?;
        Ok(self.found(profile))
    }

    /// Id of the selected profile, if it still exists.
    pub fn selected(&self) -> Result<Option<String>> {
        let state = self.read_state()?;
        Ok(state
            .selected
            .filter(|id| crate::is_valid_profile_id(id))
            .filter(|id| self.layout.profile_file(id).exists()))
    }

    /// Select the profile `key` and return it.
    pub fn select(&self, key: &str) -> Result<Profile> {
        let profile = self.read(key)?;
        self.set_selected(Some(profile.id.clone()))?;
        Ok(profile)
    }

    fn set_selected(&self, id: Option<String>) -> Result<()> {
        let mut state = self.read_state()?;
        state.selected = id;
        let bytes = serde_json::to_vec_pretty(&state).expect("serializable");
        write_atomic(&self.layout.profiles_state_file(), &bytes)
    }

    fn read_state(&self) -> Result<State> {
        read_or_default(self.layout.profiles_state_file())
    }

    /// The settings for profiles that have none of their own.
    pub fn defaults(&self) -> Result<ProfileDefaults> {
        let defaults: ProfileDefaults = read_or_default(self.layout.profile_defaults_file())?;
        defaults.validate()?;
        Ok(defaults)
    }

    /// Give the profiles without a memory setting of their own `mb` MiB, or
    /// let Java decide.
    pub fn set_default_memory(&self, mb: Option<u32>) -> Result<ProfileDefaults> {
        let path = self.layout.profile_defaults_file();
        let mut defaults: ProfileDefaults = read_or_default(path.clone())?;
        defaults.max_memory_mb = mb;
        defaults.validate()?;
        let bytes = serde_json::to_vec_pretty(&defaults).expect("serializable");
        write_atomic(&path, &bytes)?;
        Ok(defaults)
    }

    /// An id for `name` that no profile file and no leftover instance
    /// directory uses, by its name or in its id file, so a new profile
    /// never adopts old game files.
    pub fn free_id(&self, name: &str) -> String {
        let used = crate::folders::ids_in_use(&self.layout);
        crate::unique_id(name, |id| {
            used.iter().any(|u| u == id)
                || self.layout.profile_file(id).exists()
                || self.layout.instance_dir(id).exists()
                || self.layout.profile_repo(id).exists()
                || self.layout.server_dir(id).exists()
                || self.layout.server_repo(id).exists()
                || self.layout.culprit_dir(id).exists()
                || self.layout.mod_update_dir(id).exists()
                || self.layout.mod_projects_dir(id).exists()
                || self.layout.play_time_dir(id).exists()
        })
    }
}

/// Give the folder `from` the name `to`. On Windows a virus scanner or an
/// indexer can have a new file in it open for a moment.
fn rename(from: &Path, to: &Path) -> io::Result<()> {
    let mut wait = std::time::Duration::from_millis(50);
    loop {
        match fs::rename(from, to) {
            Err(e)
                if cfg!(windows)
                    && e.kind() == io::ErrorKind::PermissionDenied
                    && wait.as_secs() < 4 =>
            {
                std::thread::sleep(wait);
                wait *= 2;
            }
            result => return result,
        }
    }
}

/// The current time in Unix seconds.
pub fn now_unix() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

/// `profile`, unless it is not known which folder is its game directory.
fn known(profile: Profile) -> Result<Profile> {
    match profile.folder.problem {
        Some(problem) => Err(ProfilesError::UnknownFolder {
            name: profile.name,
            problem,
        }),
        None => Ok(profile),
    }
}

/// The ids of all profile files, readable or not.
pub(crate) fn profile_ids(layout: &Layout) -> Vec<String> {
    fs::read_dir(layout.profiles_dir())
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|e| profile_id_of(&e.path()))
        .collect()
}

/// The profile id a file in the profiles directory stands for, if it is
/// a profile file at all.
fn profile_id_of(path: &Path) -> Option<String> {
    if path.extension()? != "json" {
        return None;
    }
    let stem = path.file_stem()?.to_str()?;
    crate::is_valid_profile_id(stem).then(|| stem.to_owned())
}

fn read_profile(path: &Path, id: &str) -> Result<Profile> {
    let bytes = fs::read(path).map_err(|source| ProfilesError::Io {
        path: path.to_path_buf(),
        source,
    })?;
    let profile: Profile =
        serde_json::from_slice(&bytes).map_err(|source| ProfilesError::Corrupt {
            path: path.to_path_buf(),
            source,
        })?;
    if profile.id != id {
        return Err(ProfilesError::IdMismatch {
            path: path.to_path_buf(),
            found: profile.id,
        });
    }
    profile.validate()?;
    Ok(profile)
}

/// The JSON file `path`, or the default when there is none.
fn read_or_default<T: Default + serde::de::DeserializeOwned>(path: PathBuf) -> Result<T> {
    match fs::read(&path) {
        Ok(bytes) => {
            serde_json::from_slice(&bytes).map_err(|source| ProfilesError::Corrupt { path, source })
        }
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(T::default()),
        Err(source) => Err(ProfilesError::Io { path, source }),
    }
}

pub(crate) fn write_atomic(path: &Path, bytes: &[u8]) -> Result<()> {
    let io_err = |source| ProfilesError::Io {
        path: path.to_path_buf(),
        source,
    };
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).map_err(io_err)?;
    }
    let tmp = path.with_extension("json.ferrite-part");
    fs::write(&tmp, bytes).map_err(io_err)?;
    fs::rename(&tmp, path).map_err(io_err)
}

#[cfg(test)]
mod tests {
    use crate::{GameDir, ModLoader, NetworkAccess, SandboxChoice};

    use super::*;

    fn store() -> (tempfile::TempDir, ProfileStore) {
        let dir = tempfile::tempdir().unwrap();
        let store = ProfileStore::new(Layout::new(dir.path()));
        (dir, store)
    }

    fn fabric() -> ProfileEdit {
        ProfileEdit {
            loader: Some(Some(ModLoader::Fabric)),
            max_memory_mb: Some(Some(4096)),
            ..Default::default()
        }
    }

    #[test]
    fn create_with_files_that_are_there() {
        let (_d, s) = store();
        let files = s.layout().instances_dir().join(".importing-1/game");
        fs::create_dir_all(files.join("saves")).unwrap();
        fs::write(files.join("saves/x"), "world").unwrap();
        let mut profile = Profile::new("new", "My Pack", "1.21.1");
        profile.last_played = Some(5);
        profile.moved_from = Some(crate::MovedFrom {
            launcher: "prism".into(),
            id: "x".into(),
        });
        let made = s.create_with_files(profile.clone(), &files).unwrap();
        assert_eq!(made.id, "my-pack");
        let dir = made.game_dir_path(s.layout());
        assert_eq!(fs::read(dir.join("saves/x")).unwrap(), b"world");
        assert!(!files.exists());
        let read = s.get("my-pack").unwrap();
        assert_eq!(read.last_played, Some(5));
        assert_eq!(read.moved_from, profile.moved_from);
        assert!(read.folder.problem.is_none());
        assert_eq!(s.duplicate("my-pack", "Copy").unwrap().moved_from, None);

        // The files stay where they are when the name is taken.
        fs::create_dir_all(&files).unwrap();
        let taken = s.create_with_files(profile, &files);
        assert!(matches!(taken, Err(ProfilesError::NameTaken(_))));
        assert!(files.exists());
        assert_eq!(s.list().unwrap().profiles.len(), 2);
    }

    #[test]
    fn new_profiles_start_with_the_sandbox_of_the_store() {
        let (_d, s) = store();
        let plain = s
            .create("Plain", "1.21.1", &ProfileEdit::default())
            .unwrap();
        assert_eq!(plain.sandbox, SandboxSettings::default());
        let kept = SandboxSettings::recommended();
        let s = s.with_new_sandbox(kept.clone());
        let new = s.create("New", "1.21.1", &ProfileEdit::default()).unwrap();
        assert_eq!(new.sandbox, kept);
        // It is written, so that the profile keeps it.
        assert_eq!(s.get("new").unwrap().sandbox, kept);
        let no_network = ProfileEdit {
            sandbox: SandboxChoice {
                network: Some(NetworkAccess::Blocked),
                ..Default::default()
            },
            ..ProfileEdit::default()
        };
        let chosen = s.create("Chosen", "1.21.1", &no_network).unwrap();
        assert!(chosen.sandbox.files && chosen.sandbox.blocks_network());
        let open = ProfileEdit {
            sandbox: SandboxChoice {
                files: Some(false),
                ..Default::default()
            },
            ..ProfileEdit::default()
        };
        let open = s.create("Open", "1.21.1", &open).unwrap().sandbox;
        assert!(!open.files && !open.real_token, "the rest stays");
        // Those that are there keep theirs.
        let plain = SandboxSettings::default();
        assert_eq!(s.get("plain").unwrap().sandbox, plain);
        assert_eq!(s.duplicate("plain", "Copy").unwrap().sandbox, plain);
        let files = s.layout().instances_dir().join(".importing-1/game");
        fs::create_dir_all(&files).unwrap();
        let moved = s
            .create_with_files(Profile::new("new", "Moved", "1.21.1"), &files)
            .unwrap();
        assert_eq!(moved.sandbox, kept);
    }

    #[test]
    fn create_list_find_and_select() {
        let (_d, s) = store();
        assert!(s.list().unwrap().profiles.is_empty());
        assert!(matches!(s.resolve(None), Err(ProfilesError::NoneSelected)));

        let a = s.create("Modded 1.21", "1.21.1", &fabric()).unwrap();
        assert_eq!(a.id, "modded-1-21");
        assert!(a.created_at > 0);
        let b = s
            .create("Vanilla", "latest-release", &ProfileEdit::default())
            .unwrap();

        // The first profile is selected automatically.
        assert_eq!(s.selected().unwrap().as_deref(), Some("modded-1-21"));
        assert_eq!(s.resolve(None).unwrap(), a);
        assert_eq!(s.find("VANILLA").unwrap(), b);
        assert_eq!(s.find("modded-1-21").unwrap(), a);
        s.select("vanilla").unwrap();
        assert_eq!(s.resolve(None).unwrap().id, "vanilla");

        let names: Vec<_> = s
            .list()
            .unwrap()
            .profiles
            .into_iter()
            .map(|p| p.name)
            .collect();
        assert_eq!(names, ["Modded 1.21", "Vanilla"]);
        assert!(s.layout().profile_file("vanilla").is_file());
    }

    #[test]
    fn names_are_unique_and_ids_stay() {
        let (_d, s) = store();
        s.create("PvP", "1.8.9", &ProfileEdit::default()).unwrap();
        assert!(matches!(
            s.create("pvp", "1.8.9", &ProfileEdit::default()),
            Err(ProfilesError::NameTaken(_))
        ));
        let other = s
            .create("PvP Old", "1.7.10", &ProfileEdit::default())
            .unwrap();
        assert!(matches!(
            s.update(
                &other.id,
                &ProfileEdit {
                    name: Some("PVP".into()),
                    ..Default::default()
                }
            ),
            Err(ProfilesError::NameTaken(_))
        ));
        let renamed = s
            .update(
                "pvp",
                &ProfileEdit {
                    name: Some("Practice".into()),
                    version: Some("1.20.1".into()),
                    ..Default::default()
                },
            )
            .unwrap();
        assert_eq!(
            (renamed.id.as_str(), renamed.version.as_str()),
            ("pvp", "1.20.1")
        );
        assert_eq!(s.find("practice").unwrap().id, "pvp");
    }

    #[test]
    fn invalid_settings_are_not_saved() {
        let (_d, s) = store();
        let edit = ProfileEdit {
            max_memory_mb: Some(Some(1)),
            ..Default::default()
        };
        assert!(matches!(
            s.create("X", "1.21", &edit),
            Err(ProfilesError::Invalid(_))
        ));
        assert!(s.list().unwrap().profiles.is_empty());
    }

    #[test]
    fn the_default_memory_is_kept_beside_the_profiles() {
        let (_dir, s) = store();
        assert_eq!(s.defaults().unwrap(), ProfileDefaults::default());
        s.create("A", "1.21.1", &ProfileEdit::default()).unwrap();
        s.set_default_memory(Some(6144)).unwrap();
        assert_eq!(s.defaults().unwrap().max_memory_mb, Some(6144));
        // It is no profile, and no profile is changed by it.
        let list = s.list().unwrap();
        assert_eq!((list.profiles.len(), list.problems.len()), (1, 0));
        assert_eq!(list.profiles[0].max_memory_mb, None);

        assert!(s.set_default_memory(Some(16)).is_err());
        assert_eq!(s.defaults().unwrap().max_memory_mb, Some(6144));
        s.set_default_memory(None).unwrap();
        assert_eq!(s.defaults().unwrap().max_memory_mb, None);

        fs::write(s.layout().profile_defaults_file(), "{").unwrap();
        assert!(matches!(s.defaults(), Err(ProfilesError::Corrupt { .. })));
        assert!(s.set_default_memory(Some(4096)).is_err(), "left as it is");
    }

    #[test]
    fn delete_keeps_game_files_unless_asked() {
        let (_d, s) = store();
        let a = s.create("A", "1.21", &ProfileEdit::default()).unwrap();
        let b = s.create("B", "1.21", &ProfileEdit::default()).unwrap();
        let a_dir = a.game_dir_path(s.layout());
        fs::create_dir_all(a_dir.join("saves")).unwrap();
        let a_search = s.layout().culprit_game_dir(&a.id);
        fs::create_dir_all(&a_search).unwrap();
        let a_update = s.layout().mod_update_dir(&a.id);
        fs::create_dir_all(&a_update).unwrap();
        let a_projects = s.layout().mod_projects_dir(&a.id);
        fs::create_dir_all(&a_projects).unwrap();

        let gone = s.delete("A", false).unwrap();
        assert!(!a_search.exists() && !a_update.exists() && !a_projects.exists());
        assert_eq!(gone.game_dir, None);
        assert!(a_dir.exists());
        // The selection moves to a remaining profile.
        assert_eq!(s.selected().unwrap(), Some(b.id.clone()));
        // A new profile with the same name does not adopt the old files.
        let a2 = s.create("A", "1.21", &ProfileEdit::default()).unwrap();
        assert_eq!(a2.id, "a-2");

        let b_dir = b.game_dir_path(s.layout());
        fs::create_dir_all(&b_dir).unwrap();
        let b_repo = s.layout().profile_repo(&b.id);
        fs::create_dir_all(&b_repo).unwrap();
        let b_server = s.layout().server_dir(&b.id);
        fs::create_dir_all(b_server.join("world")).unwrap();
        let b_server_repo = s.layout().server_repo(&b.id);
        fs::create_dir_all(&b_server_repo).unwrap();
        let gone = s.delete(&b.id, true).unwrap();
        assert_eq!(gone.server_repo, Some(b_server_repo.clone()));
        assert!(!b_server_repo.exists());
        assert_eq!(gone.game_dir, Some(b_dir.clone()));
        assert_eq!(gone.repo, Some(b_repo.clone()));
        assert_eq!(gone.server, Some(b_server.clone()));
        assert!(!b_dir.exists());
        assert!(!b_repo.exists());
        assert!(!b_server.exists());

        // A kept server directory keeps its id from being reused.
        let d = s.create("D", "1.21", &ProfileEdit::default()).unwrap();
        fs::create_dir_all(s.layout().server_dir(&d.id)).unwrap();
        assert_eq!(s.delete("D", false).unwrap().server, None);
        assert_eq!(
            s.create("D", "1.21", &ProfileEdit::default()).unwrap().id,
            "d-2"
        );

        // So does a kept server history.
        let e = s.create("E", "1.21", &ProfileEdit::default()).unwrap();
        fs::create_dir_all(s.layout().server_repo(&e.id)).unwrap();
        assert_eq!(s.delete("E", false).unwrap().server_repo, None);
        assert_eq!(
            s.create("E", "1.21", &ProfileEdit::default()).unwrap().id,
            "e-2"
        );

        // A kept repository also keeps its id from being reused.
        let c = s.create("C", "1.21", &ProfileEdit::default()).unwrap();
        fs::create_dir_all(s.layout().profile_repo(&c.id)).unwrap();
        assert_eq!(s.delete("C", false).unwrap().repo, None);
        assert_eq!(
            s.create("C", "1.21", &ProfileEdit::default()).unwrap().id,
            "c-2"
        );
        assert!(matches!(s.get(&b.id), Err(ProfilesError::NotFound(_))));
    }

    #[test]
    fn delete_never_removes_shared_or_custom_dirs() {
        let (dir, s) = store();
        let custom = dir.path().join("my-game");
        fs::create_dir_all(&custom).unwrap();
        fs::create_dir_all(s.layout().default_game_dir()).unwrap();
        for (name, game_dir) in [
            (
                "Custom",
                GameDir::Custom {
                    path: custom.clone(),
                },
            ),
            ("Shared", GameDir::Shared),
        ] {
            let edit = ProfileEdit {
                game_dir: Some(game_dir),
                ..Default::default()
            };
            s.create(name, "1.21", &edit).unwrap();
            assert_eq!(s.delete(name, true).unwrap().game_dir, None);
        }
        assert!(custom.exists());
        assert!(s.layout().default_game_dir().exists());
    }

    #[test]
    fn duplicate_and_mark_played() {
        let (_d, s) = store();
        let a = s.create("Modded", "1.21.1", &fabric()).unwrap();
        let copy = s.duplicate("modded", "Modded Test").unwrap();
        assert_eq!(copy.id, "modded-test");
        assert_eq!(copy.loader, a.loader);
        assert_eq!(copy.max_memory_mb, Some(4096));
        assert_ne!(copy.game_dir_path(s.layout()), a.game_dir_path(s.layout()));

        s.mark_played(&copy.id, 100).unwrap();
        let list = s.list().unwrap();
        assert_eq!(list.recent()[0].id, copy.id);
        assert_eq!(s.get(&copy.id).unwrap().last_played, Some(100));
    }

    #[test]
    fn broken_files_are_reported_not_fatal() {
        let (_d, s) = store();
        s.create("Good", "1.21", &ProfileEdit::default()).unwrap();
        let dir = s.layout().profiles_dir();
        fs::write(dir.join("broken.json"), b"{not json").unwrap();
        fs::write(
            dir.join("moved.json"),
            br#"{"id":"other","name":"Moved","version":"1.21"}"#,
        )
        .unwrap();
        fs::write(dir.join("notes.txt"), b"ignored").unwrap();
        let list = s.list().unwrap();
        assert_eq!(list.profiles.len(), 1);
        assert_eq!(list.problems.len(), 2);
        assert!(matches!(
            s.get("broken"),
            Err(ProfilesError::Corrupt { .. })
        ));
        // Lookups do not escape the profiles directory.
        assert!(matches!(
            s.get("../accounts"),
            Err(ProfilesError::NotFound(_))
        ));
    }

    #[test]
    fn unknown_fields_survive_an_update() {
        let (_d, s) = store();
        let p = s.create("Keep", "1.21", &ProfileEdit::default()).unwrap();
        let path = s.layout().profile_file(&p.id);
        let mut json: serde_json::Value =
            serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
        json["badge"] = "diamond".into();
        fs::write(&path, serde_json::to_vec(&json).unwrap()).unwrap();
        s.update(
            "keep",
            &ProfileEdit {
                version: Some("1.20.4".into()),
                ..Default::default()
            },
        )
        .unwrap();
        let json: serde_json::Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
        assert_eq!(json["badge"], "diamond");
        assert_eq!(json["version"], "1.20.4");
    }
}
