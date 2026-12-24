//! Stores launch profiles on disk.
//!
//! Each profile is one JSON file, `<root>/profiles/<id>.json`, so a
//! broken or hand-edited file only affects that profile. Which profile is
//! selected is kept in `<root>/profiles/_state.json`. Files are written to
//! a temporary file first and then renamed into place.
//!
//! The store has no cache and no lock: every call reads the files again,
//! and two programs saving the same profile at the same time keep the
//! last write.

use std::collections::BTreeMap;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use crate::{Profile, ProfileEdit, ProfileError};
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
    #[error("the game directory of {id:?} was not deleted")]
    GameDir {
        id: String,
        path: PathBuf,
        #[source]
        source: io::Error,
    },
}

type Result<T, E = ProfilesError> = std::result::Result<T, E>;

/// All readable profiles, plus the files that could not be read.
#[derive(Debug, Default)]
pub struct ProfileList {
    /// Sorted by name (ignoring case).
    pub profiles: Vec<Profile>,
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
}

impl ProfileStore {
    pub fn new(layout: Layout) -> Self {
        Self { layout }
    }

    pub fn layout(&self) -> &Layout {
        &self.layout
    }

    /// Read every profile.
    pub fn list(&self) -> Result<ProfileList> {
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

    /// The profile with this exact id.
    pub fn get(&self, id: &str) -> Result<Profile> {
        if !crate::is_valid_profile_id(id) {
            return Err(ProfilesError::NotFound(id.to_owned()));
        }
        let path = self.layout.profile_file(id);
        if !path.exists() {
            return Err(ProfilesError::NotFound(id.to_owned()));
        }
        read_profile(&path, id)
    }

    /// Find a profile by id, or else by name (ignoring case).
    pub fn find(&self, key: &str) -> Result<Profile> {
        match self.get(key) {
            Err(ProfilesError::NotFound(_)) => {}
            other => return other,
        }
        self.list()?
            .profiles
            .into_iter()
            .find(|p| p.name.eq_ignore_ascii_case(key.trim()))
            .ok_or_else(|| ProfilesError::NotFound(key.to_owned()))
    }

    /// `find(key)` when a key is given, otherwise the selected profile.
    pub fn resolve(&self, key: Option<&str>) -> Result<Profile> {
        match key {
            Some(k) => self.find(k),
            None => {
                let id = self.selected()?.ok_or(ProfilesError::NoneSelected)?;
                self.get(&id)
            }
        }
    }

    /// Create a profile for `version` named `name`, with `settings`
    /// applied on top of the defaults. The id is derived from the name.
    /// The first profile created is selected.
    pub fn create(&self, name: &str, version: &str, settings: &ProfileEdit) -> Result<Profile> {
        let name = name.trim();
        crate::validate_name(name)?;
        let mut profile = Profile::new(self.free_id(name), name, version);
        settings.apply(&mut profile)?;
        self.adopt_group_spelling(&mut profile)?;
        self.insert(profile)
    }

    /// Store a copy of the profile `key` under a new name. The copy gets
    /// its own id; game files are not copied.
    pub fn duplicate(&self, key: &str, new_name: &str) -> Result<Profile> {
        let source = self.find(key)?;
        let new_name = new_name.trim();
        crate::validate_name(new_name)?;
        self.insert(source.duplicate(self.free_id(new_name), new_name))
    }

    fn insert(&self, mut profile: Profile) -> Result<Profile> {
        profile.created_at = now_unix();
        self.write(&profile)?;
        if self.selected()?.is_none() {
            self.select(&profile.id)?;
        }
        Ok(profile)
    }

    /// Apply `edit` to the profile `key` and save it. The id never
    /// changes, also when the name does.
    pub fn update(&self, key: &str, edit: &ProfileEdit) -> Result<Profile> {
        let mut profile = self.find(key)?;
        edit.apply(&mut profile)?;
        if edit.group.is_some() {
            self.adopt_group_spelling(&mut profile)?;
        }
        self.write(&profile)?;
        Ok(profile)
    }

    /// Save a profile that the caller changed directly (a UI form). The
    /// profile is validated and its name must stay unique.
    pub fn save(&self, profile: &Profile) -> Result<()> {
        self.write(profile)
    }

    fn write(&self, profile: &Profile) -> Result<()> {
        profile.validate()?;
        let others = self.list()?;
        if others
            .profiles
            .iter()
            .any(|p| p.id != profile.id && p.name.eq_ignore_ascii_case(&profile.name))
        {
            return Err(ProfilesError::NameTaken(profile.name.clone()));
        }
        let bytes = serde_json::to_vec_pretty(profile).expect("serializable");
        write_atomic(&self.layout.profile_file(&profile.id), &bytes)
    }

    /// Delete the profile `key`. With `delete_game_dir`, its game
    /// directory is removed too, but only when the profile has a
    /// directory of its own (`instances/<id>`); shared and custom
    /// directories are never deleted. The git history of the game
    /// directory (`repos/<id>.git`) goes with it: it is deleted only
    /// when the game directory is. So does the profile's server directory
    /// (`servers/<id>`) and its history (`repos/servers/<id>.git`),
    /// whatever game directory the profile uses. A search for the mods
    /// behind a problem (`culprit/<id>`) holds only copies and always goes.
    pub fn delete(&self, key: &str, delete_game_dir: bool) -> Result<Deleted> {
        let profile = self.find(key)?;
        let was_selected = self.read_state()?.selected.as_deref() == Some(profile.id.as_str());
        let path = self.layout.profile_file(&profile.id);
        fs::remove_file(&path).map_err(|source| ProfilesError::Io { path, source })?;
        if was_selected {
            let next = self.list()?.recent().first().map(|p| p.id.clone());
            self.set_selected(next)?;
        }
        // What cannot be deleted keeps its id from being used again.
        let _ = fs::remove_dir_all(self.layout.culprit_dir(&profile.id));
        let mut removed = None;
        if delete_game_dir && profile.game_dir.is_owned() {
            let dir = self.layout.instance_dir(&profile.id);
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
        let mut repo = None;
        if delete_game_dir && profile.game_dir.is_owned() {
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
        let mut profile = self.get(id)?;
        profile.last_played = Some(when);
        self.write(&profile)?;
        Ok(profile)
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
        let profile = self.find(key)?;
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
        let path = self.layout.profiles_state_file();
        match fs::read(&path) {
            Ok(bytes) => serde_json::from_slice(&bytes)
                .map_err(|source| ProfilesError::Corrupt { path, source }),
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(State::default()),
            Err(source) => Err(ProfilesError::Io { path, source }),
        }
    }

    /// An id for `name` that no profile file and no leftover instance
    /// directory uses, so a new profile never adopts old game files.
    pub fn free_id(&self, name: &str) -> String {
        crate::unique_id(name, |id| {
            self.layout.profile_file(id).exists()
                || self.layout.instance_dir(id).exists()
                || self.layout.profile_repo(id).exists()
                || self.layout.server_dir(id).exists()
                || self.layout.server_repo(id).exists()
                || self.layout.culprit_dir(id).exists()
        })
    }
}

/// The current time in Unix seconds.
pub fn now_unix() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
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

fn write_atomic(path: &Path, bytes: &[u8]) -> Result<()> {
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
    use crate::{GameDir, ModLoader};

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
    fn delete_keeps_game_files_unless_asked() {
        let (_d, s) = store();
        let a = s.create("A", "1.21", &ProfileEdit::default()).unwrap();
        let b = s.create("B", "1.21", &ProfileEdit::default()).unwrap();
        let a_dir = a.game_dir_path(s.layout());
        fs::create_dir_all(a_dir.join("saves")).unwrap();
        let a_search = s.layout().culprit_game_dir(&a.id);
        fs::create_dir_all(&a_search).unwrap();

        let gone = s.delete("A", false).unwrap();
        assert!(!a_search.exists());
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
        json["icon"] = "diamond".into();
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
        assert_eq!(json["icon"], "diamond");
        assert_eq!(json["version"], "1.20.4");
    }
}
