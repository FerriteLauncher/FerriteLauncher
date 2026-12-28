//! Saving profiles with the version check, and what a version change
//! means for the rest of the profile.

use std::path::PathBuf;

use ferrite_launcher::{
    FolderRefused, Launcher, ModLoader, Profile, ProfileEdit, ProfileError, VersionCheck,
};
use ferrite_profile::store::ProfilesError;

#[derive(Debug, thiserror::Error)]
pub enum SaveError {
    /// The versions cannot work together; nothing was saved. Save again
    /// with `force` to keep them anyway.
    #[error("the versions cannot be used as given")]
    VersionCheckFailed(VersionCheck),
    #[error(transparent)]
    Invalid(#[from] ProfileError),
    #[error(transparent)]
    Store(#[from] ProfilesError),
    /// A folder that the sandbox would open too much with.
    #[error("the sandbox cannot let the game use {path}: {why}")]
    SandboxFolder { path: PathBuf, why: FolderRefused },
}

/// Refuse folders for the sandbox that would open too much, such as the
/// home folder or Ferrite's own data. Only the folders that the edit adds
/// are looked at, so that a profile can still be saved when a folder of its
/// list moved.
fn check_sandbox_folders(
    launcher: &Launcher,
    before: Option<&Profile>,
    edit: &ProfileEdit,
) -> Result<(), SaveError> {
    let Some(folders) = &edit.sandbox_folders else {
        return Ok(());
    };
    let had =
        |path: &PathBuf| before.is_some_and(|b| b.sandbox_folders.iter().any(|f| &f.path == path));
    for folder in folders.iter().filter(|f| !had(&f.path)) {
        launcher
            .check_sandbox_folder(&folder.path)
            .map_err(|why| SaveError::SandboxFolder {
                path: folder.path.clone(),
                why,
            })?;
    }
    Ok(())
}

/// Something the user should know after a profile's Minecraft or loader
/// version changed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Note {
    /// A pinned NeoForge version was made for the old Minecraft version, so
    /// the profile now uses the newest NeoForge for the new one.
    NeoForgeUnpinned {
        old_version: String,
        old_minecraft: String,
        new_minecraft: String,
        /// The NeoForge version a launch would install, when known.
        newest: Option<String>,
    },
    /// Mods were added for another Minecraft version or loader.
    ModsForOtherVersions { count: usize },
    /// The profile has library overrides to check against the new version.
    LibraryOverrides { count: usize },
    /// The new version is installed at the next launch (or on request).
    InstallAtNextLaunch,
}

/// A saved profile, with the version check (when one ran) and notes.
#[derive(Debug, Clone)]
pub struct Saved {
    pub profile: Profile,
    pub check: Option<VersionCheck>,
    pub notes: Vec<Note>,
}

/// Check the versions of `p`. `Err` when they cannot work, unless `force`.
pub fn check_versions(
    launcher: &Launcher,
    p: &Profile,
    force: bool,
) -> Result<VersionCheck, SaveError> {
    let check = launcher.check_versions(p);
    if !check.is_ok() && !force {
        return Err(SaveError::VersionCheckFailed(check));
    }
    Ok(check)
}

/// Create a profile after checking its versions.
pub fn create(
    launcher: &Launcher,
    name: &str,
    version: &str,
    edit: &ProfileEdit,
    force: bool,
) -> Result<Saved, SaveError> {
    let mut candidate = Profile::new("new", name.trim(), version);
    edit.apply(&mut candidate)?;
    check_sandbox_folders(launcher, None, edit)?;
    let check = check_versions(launcher, &candidate, force)?;
    let profile = launcher.profiles().create(name, version, edit)?;
    Ok(Saved {
        profile,
        check: Some(check),
        notes: Vec::new(),
    })
}

/// Change a profile. The versions are checked when the Minecraft version,
/// the loader or Java changes.
pub fn update(
    launcher: &Launcher,
    key: &str,
    edit: &ProfileEdit,
    force: bool,
) -> Result<Saved, SaveError> {
    let store = launcher.profiles();
    let before = store.read(key)?;
    let mut after = before.clone();
    edit.apply(&mut after)?;
    check_sandbox_folders(launcher, Some(&before), edit)?;
    let versions_changed = before.version != after.version || before.loader != after.loader;
    let check = if versions_changed || before.java != after.java {
        Some(check_versions(launcher, &after, force)?)
    } else {
        None
    };
    let profile = store.update(key, edit)?;
    let notes = if versions_changed {
        version_change_notes(launcher, &before, &profile, edit, check.as_ref())
    } else {
        Vec::new()
    };
    Ok(Saved {
        profile,
        check,
        notes,
    })
}

/// What else changes for a profile whose Minecraft or loader version
/// changed.
pub fn version_change_notes(
    launcher: &Launcher,
    before: &Profile,
    after: &Profile,
    edit: &ProfileEdit,
    check: Option<&VersionCheck>,
) -> Vec<Note> {
    let mut notes = Vec::new();
    if let (Some(old), Some(new)) = (&before.loader, &after.loader) {
        if old.kind == ModLoader::NeoForge
            && new.kind == ModLoader::NeoForge
            && old.version.is_some()
            && new.version.is_none()
            && edit.loader_version.is_none()
        {
            notes.push(Note::NeoForgeUnpinned {
                old_version: old.version.clone().unwrap_or_default(),
                old_minecraft: before.version.clone(),
                new_minecraft: after.version.clone(),
                newest: check.and_then(|c| c.loader_version.clone()),
            });
        }
    }
    if let Some(count) = launcher.mods_for_other_versions(after).filter(|n| *n > 0) {
        notes.push(Note::ModsForOtherVersions { count });
    }
    if !after.library_overrides.is_empty() {
        notes.push(Note::LibraryOverrides {
            count: after.library_overrides.len(),
        });
    }
    notes.push(Note::InstallAtNextLaunch);
    notes
}

#[cfg(test)]
mod tests {
    use super::*;
    use ferrite_launcher::LauncherConfig;

    #[test]
    fn create_refuses_unknown_versions_unless_forced() {
        let dir = tempfile::tempdir().unwrap();
        let mut config = LauncherConfig::new(dir.path());
        // Nothing answers here, so the check cannot confirm the version;
        // it must not invent errors from that either.
        config.endpoints.manifest_url = "http://127.0.0.1:9/manifest.json".into();
        let launcher = Launcher::new(config);
        let edit = ProfileEdit::default();
        match create(&launcher, "Test", "1.21.1", &edit, false) {
            Ok(saved) => {
                assert_eq!(saved.profile.name, "Test");
                assert!(saved.check.is_some());
            }
            Err(SaveError::VersionCheckFailed(c)) => {
                assert!(!c.errors.is_empty());
                let saved = create(&launcher, "Test", "1.21.1", &edit, true).unwrap();
                assert_eq!(saved.profile.version, "1.21.1");
            }
            Err(e) => panic!("{e}"),
        }
    }

    #[test]
    fn notes_after_a_version_change() {
        let dir = tempfile::tempdir().unwrap();
        let launcher = Launcher::new(LauncherConfig::new(dir.path()));
        let mut before = Profile::new("p", "P", "1.21.1");
        before.loader = Some(ferrite_launcher::LoaderSetting {
            kind: ModLoader::NeoForge,
            version: Some("21.1.77".into()),
        });
        let mut after = before.clone();
        after.version = "1.21.4".into();
        after.loader.as_mut().unwrap().version = None;
        let notes = version_change_notes(&launcher, &before, &after, &ProfileEdit::default(), None);
        assert_eq!(
            notes,
            vec![
                Note::NeoForgeUnpinned {
                    old_version: "21.1.77".into(),
                    old_minecraft: "1.21.1".into(),
                    new_minecraft: "1.21.4".into(),
                    newest: None,
                },
                Note::InstallAtNextLaunch
            ]
        );
    }
}
