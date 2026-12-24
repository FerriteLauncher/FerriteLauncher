use std::fs;
use std::path::{Path, PathBuf};

use ferrite_paths::Layout;

use crate::store::{FolderChoice, ProfileStore, ProfilesError};
use crate::{FolderProblem, FolderProblemKind, GameDir, Profile, ProfileEdit};

struct Root {
    _dir: tempfile::TempDir,
    store: ProfileStore,
}

impl Root {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let store = ProfileStore::new(Layout::new(dir.path().join("root")));
        Self { _dir: dir, store }
    }

    fn create(&self, name: &str) -> Profile {
        self.store
            .create(name, "1.21.1", &ProfileEdit::default())
            .unwrap()
    }

    /// A profile that has been read since its folder got something in it.
    fn with_world(&self, name: &str) -> Profile {
        let p = self.create(name);
        world(&self.path(&p), name);
        self.store.list().unwrap();
        self.store.get(&p.id).unwrap()
    }

    fn path(&self, p: &Profile) -> PathBuf {
        p.game_dir_path(self.store.layout())
    }

    fn instance(&self, name: &str) -> PathBuf {
        self.store.layout().instance_dir(name)
    }

    fn rename(&self, from: &str, to: &str) {
        fs::rename(self.instance(from), self.instance(to)).unwrap();
    }

    fn problem(&self, id: &str) -> FolderProblem {
        let Err(ProfilesError::UnknownFolder { problem, .. }) = self.store.get(id) else {
            panic!("the folder of {id} is known");
        };
        *problem
    }

    /// As when an older Ferrite wrote the profiles.
    fn forget_folders(&self) {
        let _ = fs::remove_file(self.store.layout().folders_file());
    }
}

fn world(game_dir: &Path, name: &str) {
    let dir = game_dir.join("saves").join(name);
    fs::create_dir_all(&dir).unwrap();
    fs::write(dir.join("level.dat"), name).unwrap();
}

fn copy(from: &Path, to: &Path) {
    fs::create_dir_all(to).unwrap();
    for e in fs::read_dir(from).unwrap() {
        let e = e.unwrap();
        if e.file_type().unwrap().is_dir() {
            copy(&e.path(), &to.join(e.file_name()));
        } else {
            fs::copy(e.path(), to.join(e.file_name())).unwrap();
        }
    }
}

fn names(p: &FolderProblem) -> Vec<(String, bool)> {
    p.candidates
        .iter()
        .map(|c| (c.name(), c.used_before))
        .collect()
}

#[test]
fn a_renamed_folder_is_still_the_profiles() {
    let r = Root::new();
    let p = r.with_world("Modded");
    assert_eq!(p.folder, Default::default());

    r.rename("modded", "マイ パック");
    let found = r.store.get(&p.id).unwrap();
    assert_eq!(r.path(&found), r.instance("マイ パック"));
    assert_eq!(r.store.find("Modded").unwrap(), found);
    assert_eq!(
        r.store.list().unwrap().profiles,
        std::slice::from_ref(&found)
    );
    assert_eq!(
        (&*found.id, r.store.selected().unwrap().as_deref()),
        ("modded", Some("modded"))
    );
    assert!(
        !r.instance("modded").exists(),
        "nothing is made in its place"
    );

    // Again, and back to the first name.
    r.rename("マイ パック", "x");
    assert_eq!(r.path(&r.store.get(&p.id).unwrap()), r.instance("x"));
    r.rename("x", "modded");
    assert_eq!(r.store.get(&p.id).unwrap(), p);
}

#[test]
fn a_new_profiles_folder_can_be_renamed_right_away() {
    let r = Root::new();
    let p = r.create("New");
    assert!(r.path(&p).is_dir());
    r.rename("new", "other");
    assert_eq!(r.path(&r.store.get("new").unwrap()), r.instance("other"));
}

#[test]
fn a_profile_read_before_the_folder_was_renamed_leads_to_it() {
    let r = Root::new();
    let old = r.with_world("Modded");
    r.rename("modded", "renamed");
    assert_eq!(r.store.game_dir_of(&old).unwrap(), r.instance("renamed"));
    fs::remove_dir_all(r.instance("renamed")).unwrap();
    assert!(r.store.game_dir_of(&old).is_err());
    assert!(!r.instance("modded").exists());

    // One that is not saved yet is where its settings say.
    let planned = Profile::new("planned", "Planned", "1.21.1");
    assert_eq!(
        r.store.game_dir_of(&planned).unwrap(),
        r.instance("planned")
    );
}

#[test]
fn settings_saved_after_a_rename_keep_the_folder() {
    let r = Root::new();
    let old = r.with_world("Modded");
    r.rename("modded", "renamed");
    r.store.save(&old).unwrap();
    r.store.mark_played("modded", 5).unwrap();
    let edit = ProfileEdit {
        name: Some("Better name".into()),
        ..Default::default()
    };
    let p = r.store.update("modded", &edit).unwrap();
    assert_eq!(r.path(&p), r.instance("renamed"));
    let text = fs::read_to_string(r.store.layout().profile_file("modded")).unwrap();
    assert!(!text.contains("renamed"), "{text}");
}

#[test]
fn a_copy_is_not_taken_for_the_folder() {
    let r = Root::new();
    let p = r.with_world("Modded");
    copy(&r.instance("modded"), &r.instance("modded backup"));
    assert_eq!(r.store.get("modded").unwrap(), p);

    // The copy stays a copy when the folder itself is renamed ...
    r.rename("modded", "renamed");
    assert_eq!(
        r.path(&r.store.get("modded").unwrap()),
        r.instance("renamed")
    );

    // ... and when it is gone, only the user can say what the copy is.
    fs::remove_dir_all(r.instance("renamed")).unwrap();
    let problem = r.problem("modded");
    assert_eq!(problem.kind, FolderProblemKind::Missing);
    assert_eq!(problem.expected, r.instance("renamed"));
    assert_eq!(names(&problem), [("modded backup".to_owned(), false)]);
    assert_eq!(
        (problem.candidates[0].worlds, problem.candidates[0].mods),
        (1, 0)
    );

    let choice = FolderChoice::Existing(r.instance("modded backup"));
    let p = r.store.use_folder("modded", &choice).unwrap();
    assert_eq!(r.path(&p), r.instance("modded backup"));
    r.rename("modded backup", "again");
    assert_eq!(r.path(&r.store.get("modded").unwrap()), r.instance("again"));
}

#[test]
fn a_deleted_folder_is_asked_about_and_not_made_again() {
    let r = Root::new();
    r.with_world("Modded");
    fs::remove_dir_all(r.instance("modded")).unwrap();

    let problem = r.problem("modded");
    assert_eq!(problem.kind, FolderProblemKind::Missing);
    assert!(problem.candidates.is_empty());
    // The profile itself is still there and can be changed.
    let list = r.store.list().unwrap();
    assert!(list.problems.is_empty());
    assert_eq!(list.profiles[0].folder.problem.as_deref(), Some(&problem));
    r.store.select("modded").unwrap();
    r.store.save(&r.store.read("modded").unwrap()).unwrap();
    assert!(!r.instance("modded").exists());

    let p = r.store.use_folder("modded", &FolderChoice::Empty).unwrap();
    assert_eq!(r.path(&p), r.instance("modded"));
    assert!(r.instance("modded").is_dir());
    assert_eq!(r.store.get("modded").unwrap(), p);
}

#[test]
fn another_folder_in_its_place_is_asked_about() {
    let r = Root::new();
    r.with_world("Modded");
    r.rename("modded", "modded old");
    // Something made the folder again, but put nothing in it.
    fs::create_dir(r.instance("modded")).unwrap();
    assert_eq!(
        r.path(&r.store.get("modded").unwrap()),
        r.instance("modded old")
    );

    // A backup put in the place of the folder.
    r.rename("modded old", "tmp");
    r.store.get("modded").unwrap();
    r.rename("tmp", "modded old");
    r.store.get("modded").unwrap();
    fs::remove_dir(r.instance("modded")).unwrap();
    r.rename("modded old", "modded");
    r.store.get("modded").unwrap();
    r.rename("modded", "modded old");
    world(&r.instance("modded"), "Backup");
    let problem = r.problem("modded");
    assert_eq!(problem.kind, FolderProblemKind::Unsure);
    assert_eq!(
        names(&problem),
        [
            ("modded old".to_owned(), true),
            ("modded".to_owned(), false)
        ]
    );

    let choice = FolderChoice::Existing(r.instance("modded"));
    let p = r.store.use_folder("modded", &choice).unwrap();
    assert_eq!(r.path(&p), r.instance("modded"));
    assert_eq!(r.store.get("modded").unwrap(), p, "settled");
}

#[test]
fn a_folder_replaced_by_another_of_the_same_name_is_taken() {
    let r = Root::new();
    r.with_world("Modded");
    // As when the data directory was moved to another disk.
    fs::remove_dir_all(r.instance("modded")).unwrap();
    world(&r.instance("modded"), "Restored");
    r.store.get("modded").unwrap();
    r.rename("modded", "renamed");
    assert_eq!(
        r.path(&r.store.get("modded").unwrap()),
        r.instance("renamed")
    );
}

#[test]
fn folders_that_change_names_stay_with_their_profiles() {
    let r = Root::new();
    r.with_world("One");
    r.with_world("Two");
    r.rename("one", "tmp");
    r.rename("two", "one");
    r.rename("tmp", "two");
    for id in ["two", "one"] {
        assert!(r.store.get(id).is_ok());
    }
    let list = r.store.list().unwrap().profiles;
    let paths: Vec<_> = list.iter().map(|p| r.path(p)).collect();
    assert_eq!(paths, [r.instance("two"), r.instance("one")]);
    let taken = FolderChoice::Existing(r.instance("one"));
    assert!(matches!(
        r.store.use_folder("one", &taken),
        Err(ProfilesError::NotAFolder(..))
    ));
}

#[test]
fn folders_renamed_before_they_were_remembered_are_asked_about() {
    let r = Root::new();
    r.with_world("Modded");
    r.with_world("Other");
    r.store.mark_played("modded", 5).unwrap();
    r.forget_folders();
    r.rename("modded", "my pack");
    let problem = r.problem("modded");
    // The folder of a profile that was not read yet is not offered.
    assert_eq!(names(&problem), [("my pack".to_owned(), false)]);
    let others = FolderChoice::Existing(r.instance("other"));
    assert!(r.store.use_folder("modded", &others).is_err());

    // A profile that was never used has nothing to look for.
    r.forget_folders();
    r.rename("my pack", "modded");
    fs::remove_dir_all(r.instance("other")).unwrap();
    r.store.get("modded").unwrap();
    assert_eq!(r.store.get("other").unwrap().folder, Default::default());
}

#[test]
fn a_folder_named_like_another_profile_is_not_shared() {
    let r = Root::new();
    r.with_world("Modded");
    r.create("Plain");
    fs::remove_dir(r.instance("plain")).unwrap();
    // As an older Ferrite leaves a profile that was never started.
    let file = r.store.layout().folders_file();
    let mut seen: serde_json::Value = serde_json::from_slice(&fs::read(&file).unwrap()).unwrap();
    seen["own"].as_object_mut().unwrap().remove("plain");
    fs::write(&file, seen.to_string()).unwrap();

    r.rename("modded", "plain");
    let plain = r.store.get("plain").unwrap();
    assert_eq!(r.path(&plain), r.instance("plain-2"));
    assert_eq!(r.path(&r.store.get("modded").unwrap()), r.instance("plain"));
    // Nor does it share the one of a profile made meanwhile.
    let next = r.create("Plain 2");
    assert_eq!(r.path(&next), r.instance("plain-2"));
    assert_eq!(
        r.path(&r.store.get("plain").unwrap()),
        r.instance("plain-2-2")
    );
}

#[test]
fn deleting_goes_by_the_folder_that_was_found() {
    let r = Root::new();
    r.with_world("Modded");
    copy(&r.instance("modded"), &r.instance("copy"));
    r.rename("modded", "renamed");
    let gone = r.store.delete("modded", true).unwrap();
    assert_eq!(gone.game_dir, Some(r.instance("renamed")));
    assert!(!r.instance("renamed").exists());
    assert!(r.instance("copy").join("saves").is_dir());

    // Nothing is deleted when it is not certain which one it is.
    r.with_world("Unsure");
    fs::create_dir_all(r.store.layout().profile_repo("unsure")).unwrap();
    r.rename("unsure", "old");
    world(&r.instance("unsure"), "New");
    let gone = r.store.delete("unsure", true).unwrap();
    assert_eq!((gone.game_dir, gone.repo), (None, None));
    assert!(gone.profile.folder.problem.is_some());
    assert!(r.instance("old").is_dir() && r.instance("unsure").is_dir());

    // An empty folder does not stay behind.
    r.create("Unused");
    r.store.delete("unused", false).unwrap();
    assert!(!r.instance("unused").exists());
}

#[test]
fn a_chosen_folder_is_found_beside_its_old_name() {
    let r = Root::new();
    let games = r.store.layout().root().join("games");
    let set = games.join("Pack");
    world(&set, "World");
    let edit = ProfileEdit {
        game_dir: Some(GameDir::Custom { path: set.clone() }),
        ..Default::default()
    };
    let p = r.store.create("Custom", "1.21.1", &edit).unwrap();
    assert_eq!(r.path(&p), set);
    // Two profiles may use one folder.
    let q = r.store.duplicate("Custom", "Second").unwrap();
    assert_eq!(r.path(&q), set);
    assert!(!r.instance("custom").exists());

    fs::rename(&set, games.join("Better pack")).unwrap();
    for id in ["custom", "second"] {
        let p = r.store.get(id).unwrap();
        assert_eq!(r.path(&p), games.join("Better pack"));
    }

    // Out of reach, as when a disk is not connected.
    fs::rename(
        games.join("Better pack"),
        r.store.layout().root().join("away"),
    )
    .unwrap();
    assert_eq!(r.problem("custom").kind, FolderProblemKind::Missing);
    let p = r.store.use_folder("second", &FolderChoice::Empty).unwrap();
    assert_eq!(r.path(&p), games.join("Better pack"));
    assert!(games.join("Better pack").is_dir());
    let choice = FolderChoice::Existing(r.store.layout().root().join("away"));
    let p = r.store.use_folder("custom", &choice).unwrap();
    assert_eq!(p.game_dir.resolve(r.store.layout(), &p.id), r.path(&p));

    // A path typed in later is taken as it is.
    let edit = ProfileEdit {
        game_dir: Some(GameDir::Custom { path: set.clone() }),
        ..Default::default()
    };
    let p = r.store.update("custom", &edit).unwrap();
    assert_eq!(r.path(&p), set);
}

#[test]
fn a_profile_that_changes_to_its_own_folder_gets_one() {
    let r = Root::new();
    let shared = ProfileEdit {
        game_dir: Some(GameDir::Shared),
        ..Default::default()
    };
    r.store.create("P", "1.21.1", &shared).unwrap();
    assert!(!r.instance("p").exists());
    assert!(matches!(
        r.store.use_folder("p", &FolderChoice::Empty),
        Err(ProfilesError::SharedFolder)
    ));
    let own = ProfileEdit {
        game_dir: Some(GameDir::Instance),
        ..Default::default()
    };
    let p = r.store.update("p", &own).unwrap();
    assert!(r.path(&p).is_dir());

    // Its renamed folder is still its own after a time with another one.
    r.rename("p", "renamed");
    r.store.get("p").unwrap();
    r.store.update("p", &shared).unwrap();
    let p = r.store.update("p", &own).unwrap();
    assert_eq!(r.path(&p), r.instance("renamed"));
    assert!(!r.instance("p").exists());
}

#[test]
fn a_damaged_record_loses_no_files() {
    let r = Root::new();
    r.with_world("Modded");
    r.rename("modded", "renamed");
    r.store.get("modded").unwrap();
    fs::write(r.store.layout().folders_file(), "{").unwrap();
    let problem = r.problem("modded");
    assert_eq!(names(&problem), [("renamed".to_owned(), false)]);
    assert!(!r.instance("modded").exists());
}
