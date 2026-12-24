//! Mods of a profile: the installed list with what both front ends show
//! about each mod, and the plan-then-apply steps of adding and updating.
//!
//! Planning only talks to the mod sites and reads jar metadata; nothing in
//! the mods folder changes until [`ModManager::apply`] runs the plan, so a
//! front end can always show the plan first.

use ferrite_launcher::{
    InstallPlan, InstalledMod, ModManager, ModManifest, ModsError, PlannedMod, Target, Update,
};

/// What a planned mod does to the mods folder.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PlanAction {
    Add,
    /// A newer (or other) version replaces the installed one.
    Update {
        from: String,
    },
    /// The same version is downloaded again (its file was missing).
    Reinstall,
}

pub fn action(m: &PlannedMod) -> PlanAction {
    match &m.replaces {
        Some(old) if old.version_id != m.version.id => PlanAction::Update {
            from: old.version_number.clone(),
        },
        Some(_) => PlanAction::Reinstall,
        None => PlanAction::Add,
    }
}

/// One installed mod with what a list shows about it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InstalledRow {
    pub installed: InstalledMod,
    /// Titles of the installed mods that require this one.
    pub required_by: Vec<String>,
    /// It was picked for another Minecraft version or loader; an update
    /// replaces it with a fitting version.
    pub other_target: bool,
    /// Its file is not in the mods folder.
    pub file_missing: bool,
}

/// The mods folder of a profile as the front ends list it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InstalledMods {
    pub target: Target,
    pub rows: Vec<InstalledRow>,
    /// `.jar` files in the folder that the launcher did not install.
    pub untracked: Vec<String>,
}

pub fn installed(mods: &ModManager) -> Result<InstalledMods, ModsError> {
    let manifest = mods.manifest()?;
    let dir = mods.mods_dir();
    let rows = manifest
        .mods
        .iter()
        .map(|m| InstalledRow {
            required_by: manifest
                .dependents(m.source, &m.project_id)
                .into_iter()
                .filter(|d| !d.is(m.source, &m.project_id))
                .map(|d| d.title.clone())
                .collect(),
            other_target: m.target != *mods.target(),
            file_missing: !dir.join(&m.file_name).is_file(),
            installed: m.clone(),
        })
        .collect();
    Ok(InstalledMods {
        target: mods.target().clone(),
        rows,
        untracked: mods.untracked_files()?,
    })
}

/// Titles of the mods that only `row` still needed, which removing it
/// leaves unused. A remove keeps them unless asked: a mod pulled in as a
/// dependency (Sodium with Iris) may be one the player uses on its own.
pub fn left_unused(list: &InstalledMods, row: &InstalledRow) -> Vec<String> {
    let manifest = ModManifest {
        mods: list.rows.iter().map(|r| r.installed.clone()).collect(),
        ..ModManifest::default()
    };
    manifest
        .left_unused(row.installed.source, &row.installed.project_id)
        .into_iter()
        .map(|m| m.title)
        .collect()
}

#[derive(Debug, thiserror::Error)]
pub enum UpdateError {
    #[error("no installed mod matches {0:?}")]
    NotInstalled(String),
    #[error("{0:?} matches several installed mods; use the project id")]
    Ambiguous(String),
    #[error(transparent)]
    Mods(#[from] ModsError),
}

/// Newer versions of the installed mods (only those `names` match, when
/// any are given) and the plan that installs them with any new
/// dependencies. `None` when everything is up to date.
pub fn updates(
    mods: &ModManager,
    names: &[String],
) -> Result<Option<(Vec<Update>, InstallPlan)>, UpdateError> {
    let manifest = mods.manifest()?;
    for name in names {
        match manifest.find(name, None).len() {
            0 => return Err(UpdateError::NotInstalled(name.clone())),
            1 => {}
            _ => return Err(UpdateError::Ambiguous(name.clone())),
        }
    }
    let mut updates = mods.check_updates()?;
    if !names.is_empty() {
        updates.retain(|u| names.iter().any(|n| u.installed.matches(n)));
    }
    if updates.is_empty() {
        return Ok(None);
    }
    let plan = mods.plan_update(&updates)?;
    Ok(Some((updates, plan)))
}

#[cfg(test)]
mod tests {
    use super::*;
    use ferrite_launcher::{Launcher, LauncherConfig, LoaderSetting, ModLoader, Profile};

    fn entry(
        id: &str,
        file: &str,
        explicit: bool,
        requires: &[&str],
        game: &str,
    ) -> serde_json::Value {
        serde_json::json!({
            "source": "modrinth",
            "project_id": id,
            "title": id.to_uppercase(),
            "version_id": format!("{id}-v1"),
            "version_number": "1.0",
            "channel": "release",
            "file_name": file,
            "target": {"game_version": game, "loader": "fabric"},
            "explicit": explicit,
            "requires": requires,
        })
    }

    #[test]
    fn installed_rows_say_who_needs_what() {
        let dir = tempfile::tempdir().unwrap();
        let launcher = Launcher::new(LauncherConfig::new(dir.path()));
        let mut profile = Profile::new("p", "P", "1.21.1");
        profile.loader = Some(LoaderSetting {
            kind: ModLoader::Fabric,
            version: None,
        });
        let mods = launcher.mods(&profile).unwrap();
        let manifest = serde_json::json!({
            "schema": 1,
            "mods": [
                entry("app", "app.jar", true, &["lib"], "1.21.1"),
                entry("lib", "lib.jar", false, &[], "1.20.1"),
            ],
        });
        std::fs::create_dir_all(mods.mods_dir()).unwrap();
        std::fs::create_dir_all(mods.manifest_path().parent().unwrap()).unwrap();
        std::fs::write(mods.manifest_path(), manifest.to_string()).unwrap();
        std::fs::write(mods.mods_dir().join("app.jar"), b"").unwrap();
        std::fs::write(mods.mods_dir().join("handmade.jar"), b"").unwrap();

        let list = installed(&mods).unwrap();
        assert_eq!(list.untracked, ["handmade.jar"]);
        let app = &list.rows[0];
        assert!(!app.file_missing && !app.other_target);
        assert!(app.required_by.is_empty());
        let lib = &list.rows[1];
        assert!(lib.file_missing && lib.other_target);
        assert_eq!(lib.required_by, ["APP"]);
        assert_eq!(left_unused(&list, app), ["LIB"]);
        assert!(left_unused(&list, lib).is_empty());

        assert!(matches!(
            updates(&mods, &["nothing".into()]),
            Err(UpdateError::NotInstalled(_))
        ));
    }
}
