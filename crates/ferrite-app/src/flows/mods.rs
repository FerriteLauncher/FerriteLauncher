//! Mods of a profile: the installed list with what both front ends show
//! about each mod, and the plan-then-apply steps of adding and updating.
//!
//! Planning only talks to the mod sites and reads jar metadata; nothing in
//! the mods folder changes until [`ModManager::apply`] runs the plan, so a
//! front end can always show the plan first.

use ferrite_launcher::switch::{Place, disk_name, place};
use ferrite_launcher::{
    InstalledMod, Launcher, LauncherError, ModManager, ModManifest, ModUpdate, Modpack,
    ModpackError, ModsError, PlannedMod, Profile, Target, Update, modpacks,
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

/// A jar in the mods folder that the launcher did not install.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UntrackedJar {
    /// Its name while it is on.
    pub file: String,
    pub off: bool,
}

impl UntrackedJar {
    /// Its name in the folder as it is now.
    pub fn disk_name(&self) -> String {
        disk_name(&self.file, self.off)
    }
}

/// The mods folder of a profile as the front ends list it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InstalledMods {
    pub target: Target,
    pub rows: Vec<InstalledRow>,
    /// `.jar` files in the folder that the launcher did not install.
    pub untracked: Vec<UntrackedJar>,
    /// The modpacks in it. Their mods are in `rows` and `untracked` too.
    pub packs: Vec<Modpack>,
}

impl InstalledMods {
    /// The pack that the jar `file` came with.
    pub fn pack_of(&self, file: &str) -> Option<&Modpack> {
        let with = |p: &&Modpack| p.members.iter().any(|m| m.file == file);
        self.packs.iter().find(with)
    }
}

pub fn installed(mods: &ModManager) -> Result<InstalledMods, ModpackError> {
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
            file_missing: place(&dir, &m.file_name) == Place::Missing,
            installed: m.clone(),
        })
        .collect();
    Ok(InstalledMods {
        target: mods.target().clone(),
        rows,
        untracked: untracked(mods)?,
        packs: modpacks::modpacks(mods)?,
    })
}

fn untracked(mods: &ModManager) -> Result<Vec<UntrackedJar>, ModsError> {
    let jar = |off| move |file| UntrackedJar { file, off };
    let on = mods.untracked_files()?.into_iter().map(jar(false));
    let off = mods.untracked_off_files()?.into_iter().map(jar(true));
    let mut out: Vec<UntrackedJar> = on.chain(off).collect();
    out.sort_by(|a, b| a.file.cmp(&b.file));
    Ok(out)
}

/// The jars of the installed mods that `names` mean, each a project id, slug,
/// title or file name, tracked or not.
pub fn files_named(mods: &ModManager, names: &[String]) -> Result<Vec<String>, UpdateError> {
    let manifest = mods.manifest()?;
    let untracked = untracked(mods)?;
    let mut out = Vec::new();
    for name in names {
        let found = manifest.find(name, None);
        let by_hand = |u: &&UntrackedJar| {
            u.file.eq_ignore_ascii_case(name) || u.disk_name().eq_ignore_ascii_case(name)
        };
        match (found.as_slice(), untracked.iter().find(by_hand)) {
            ([one], _) => out.push(one.file_name.clone()),
            ([], Some(jar)) => out.push(jar.file.clone()),
            ([], None) => return Err(UpdateError::NotInstalled(name.clone())),
            _ => return Err(UpdateError::Ambiguous(name.clone())),
        }
    }
    Ok(out)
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
    #[error(transparent)]
    Launcher(#[from] LauncherError),
}

/// What updating the mods that `names` mean does to `profile`, or updating
/// all when there are none. `None` when they are up to date.
///
/// The other mods stay as they are, except those that have to be updated
/// too for the new versions to fit ([`ModUpdate::along`]).
pub fn updates(
    launcher: &Launcher,
    profile: &Profile,
    names: &[String],
) -> Result<Option<ModUpdate>, UpdateError> {
    let mods = launcher.mods(profile)?;
    let manifest = mods.manifest()?;
    for name in names {
        match manifest.find(name, None).len() {
            0 => return Err(UpdateError::NotInstalled(name.clone())),
            1 => {}
            _ => return Err(UpdateError::Ambiguous(name.clone())),
        }
    }
    let found = mods.check_updates()?;
    let is_meant = |u: &Update| names.is_empty() || names.iter().any(|n| u.installed.matches(n));
    let (chosen, others): (Vec<_>, Vec<_>) = found.into_iter().partition(is_meant);
    if chosen.is_empty() {
        return Ok(None);
    }
    if names.is_empty() {
        return Ok(Some(ModUpdate {
            plan: mods.plan_update(&chosen)?,
            along: Vec::new(),
            problems: Vec::new(),
        }));
    }
    Ok(Some(launcher.plan_mod_update(profile, &chosen, &others)?))
}

#[cfg(test)]
mod tests {
    use super::*;
    use ferrite_launcher::{LauncherConfig, LoaderSetting, ModLoader};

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
        let by_hand = |off| {
            let file = "handmade.jar".to_owned();
            [UntrackedJar { file, off }]
        };
        assert_eq!(list.untracked, by_hand(false));
        let app = &list.rows[0];
        assert!(!app.file_missing && !app.other_target);
        assert!(app.required_by.is_empty());
        let lib = &list.rows[1];
        assert!(lib.file_missing && lib.other_target);
        assert_eq!(lib.required_by, ["APP"]);
        assert_eq!(left_unused(&list, app), ["LIB"]);
        assert!(left_unused(&list, lib).is_empty());

        // Off, it is still there, and still named.
        let names = ["APP".to_owned(), "handmade.jar".to_owned()];
        let files = files_named(&mods, &names).unwrap();
        assert_eq!(files, ["app.jar", "handmade.jar"]);
        mods.switch(&files, false).unwrap();
        let list = installed(&mods).unwrap();
        assert!(list.rows[0].installed.off && !list.rows[0].file_missing);
        assert_eq!(list.untracked, by_hand(true));
        assert_eq!(files_named(&mods, &names).unwrap(), files);

        assert!(matches!(
            updates(&launcher, &profile, &["nothing".into()]),
            Err(UpdateError::NotInstalled(_))
        ));
    }
}
