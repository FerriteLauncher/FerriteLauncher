//! Mods of a profile: the installed list with what both front ends show
//! about each mod, and the plan-then-apply steps of adding and updating.
//!
//! Planning only talks to the mod sites and reads jar metadata; nothing in
//! the mods folder changes until [`ModManager::apply`] runs the plan, so a
//! front end can always show the plan first.

use std::collections::HashMap;

use ferrite_launcher::modpacks::PackRecords;
use ferrite_launcher::switch::{Place, disk_name, place};
use ferrite_launcher::{
    InstalledMod, Latest, Launcher, LauncherError, ModManager, ModManifest, ModProject, ModSource,
    ModUpdate, ModVersion, Modpack, ModpackError, ModpackUpdate, ModsError, PlannedMod, Profile,
    ProjectSource, ProjectState, Target, Update, is_update, modpacks,
};

use crate::Problem;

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

/// Whether the source of a mod project changed since its last build.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ProjectChange {
    Same,
    Changed,
    /// Not under version control, so nobody knows.
    NotManaged,
    /// Git could not say, for this reason.
    Unknown(String),
}

/// A project of the user's that a mod is built from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProjectRow {
    pub project: ModProject,
    /// Where its jar is. `None` until it was built.
    pub place: Option<Place>,
    pub change: ProjectChange,
}

impl ProjectRow {
    /// The name of its jar while it is on, if it is in the folder.
    pub fn file(&self) -> Option<&str> {
        let there = matches!(self.place, Some(Place::On | Place::Off));
        self.project.file.as_deref().filter(|_| there)
    }

    pub fn is_off(&self) -> bool {
        self.place == Some(Place::Off)
    }

    /// The last build failed, and the jar is not what the source makes: who
    /// took back what broke it has nothing left to do.
    pub fn has_failed(&self) -> bool {
        let up_to_date = self.project.built.is_some() && self.change == ProjectChange::Same;
        self.project.failed_at.is_some() && !up_to_date
    }
}

impl From<ProjectState> for ProjectRow {
    fn from(state: ProjectState) -> Self {
        Self {
            change: match state.source {
                ProjectSource::Same => ProjectChange::Same,
                ProjectSource::Changed => ProjectChange::Changed,
                ProjectSource::NotManaged => ProjectChange::NotManaged,
                ProjectSource::Unknown(e) => {
                    ProjectChange::Unknown(Problem::from_error(&e).full_text())
                }
            },
            project: state.project,
            place: state.place,
        }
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
    /// The projects that mods are built from, also those whose jar is not in
    /// the folder. The jars of the others are in `untracked` too. Empty until
    /// [`InstalledMods::read_projects`] looked.
    pub projects: Vec<ProjectRow>,
}

impl InstalledMods {
    /// The pack that the jar `file` came with.
    pub fn pack_of(&self, file: &str) -> Option<&Modpack> {
        let with = |p: &&Modpack| p.members.iter().any(|m| m.file == file);
        self.packs.iter().find(with)
    }

    /// Add the mod projects of `profile`, whose mods these are. That asks git
    /// whether each of them changed.
    pub fn read_projects(
        &mut self,
        launcher: &Launcher,
        profile: &Profile,
    ) -> Result<(), LauncherError> {
        let states = launcher.look_at_mod_projects(profile)?;
        self.projects = states.into_iter().map(ProjectRow::from).collect();
        Ok(())
    }

    /// The project that the jar `file` was built from.
    pub fn project_of(&self, file: &str) -> Option<&ProjectRow> {
        self.projects.iter().find(|p| p.file() == Some(file))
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
        projects: Vec::new(),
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
    #[error("{0} came with a modpack and is updated together with it")]
    InModpack(String),
    #[error(transparent)]
    Mods(#[from] ModsError),
    #[error(transparent)]
    Launcher(#[from] LauncherError),
}

/// What updating mods does, for a front end without a list of what was found.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Updating {
    pub update: ModUpdate,
    /// The ones that are left out: their authors want them to be downloaded
    /// from their pages.
    pub by_hand: Vec<Update>,
}

/// What updating the mods that `names` mean does to `profile`, or updating
/// all when there are none. `None` when they are up to date.
///
/// The other mods stay as they are, except those that have to be updated
/// too for the new versions to fit ([`ModUpdate::along`]). Mods that came with
/// a modpack are updated with the pack.
pub fn updates(
    launcher: &Launcher,
    profile: &Profile,
    names: &[String],
) -> Result<Option<Updating>, UpdateError> {
    let mods = launcher.mods(profile)?;
    let manifest = mods.manifest()?;
    for name in names {
        match manifest.find(name, None)[..] {
            [] => return Err(UpdateError::NotInstalled(name.clone())),
            [m] if m.pack.is_some() => return Err(UpdateError::InModpack(m.title.clone())),
            [_] => {}
            _ => return Err(UpdateError::Ambiguous(name.clone())),
        }
    }
    let found = mods.check_updates()?;
    let is_meant = |u: &Update| names.is_empty() || names.iter().any(|n| u.installed.matches(n));
    let (chosen, others): (Vec<_>, Vec<_>) = found.into_iter().partition(is_meant);
    if chosen.is_empty() {
        return Ok(None);
    }
    let (chosen, by_hand): (Vec<_>, Vec<_>) = match names {
        // One that is named says itself what is wrong with it.
        [_, ..] => (chosen, Vec::new()),
        [] => chosen.into_iter().partition(is_downloadable),
    };
    Ok(Some(Updating {
        update: launcher.plan_mod_update(profile, &chosen, &others)?,
        by_hand,
    }))
}

/// What a check found for a mods folder, for a front end that lets the user
/// choose what to do about each. It holds what the sources have for the other
/// mods too, so that it stays right when versions are changed.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct FoundUpdates {
    pub mods: Vec<Update>,
    pub packs: Vec<ModpackUpdate>,
    /// Why some of them could not be looked up.
    pub failed: Vec<Problem>,
    /// What there is for each mod, with the version it had then.
    latest: HashMap<(ModSource, String), (String, Latest)>,
    /// The keys of the modpacks, with the versions that were there.
    asked_packs: Vec<(String, Option<String>)>,
    /// The versions that were chosen in place of the newest.
    chosen: HashMap<(ModSource, String), ModVersion>,
}

fn project(m: &InstalledMod) -> (ModSource, String) {
    (m.source, m.project_id.clone())
}

impl FoundUpdates {
    /// Look for newer versions of the mods and the modpacks.
    pub fn find(launcher: &Launcher, mods: &ModManager) -> Result<Self, LauncherError> {
        let check = mods.look_for_updates()?;
        let asked_packs = PackRecords::read(mods.game_dir())
            .map_err(LauncherError::from)?
            .iter()
            .map(|r| (r.key(), r.version_id.clone()))
            .collect();
        let (packs, failed) = launcher.check_modpacks(mods)?;
        let failed_mods = check.failed.iter().map(|e| Problem::from_error(e));
        let failed_packs = failed.iter().map(|e| Problem::from_error(e));
        Ok(Self {
            mods: check.updates(mods.target()),
            packs,
            failed: failed_mods.chain(failed_packs).collect(),
            latest: check
                .latest
                .into_iter()
                .map(|(m, latest)| (project(&m), (m.version_id, latest)))
                .collect(),
            asked_packs,
            chosen: HashMap::new(),
        })
    }

    pub fn is_empty(&self) -> bool {
        self.mods.is_empty() && self.packs.is_empty()
    }

    /// What of it holds for the mods folder as it is in `list`, without
    /// asking the sources again.
    pub fn look_at(&mut self, list: &InstalledMods) {
        let own = list.rows.iter().map(|r| &r.installed);
        let update = |m: &InstalledMod| {
            let (version, latest) = self.latest.get(&project(m))?;
            let since = latest.installed.as_deref();
            let since = since.filter(|_| *version == m.version_id);
            let newest = latest.newest.as_ref()?;
            is_update(m, since, newest, &list.target).then(|| Update {
                installed: m.clone(),
                latest: newest.clone(),
            })
        };
        self.mods = own
            .filter(|m| m.pack.is_none())
            .filter_map(update)
            .map(|mut u| {
                let chosen = self.chosen.get(&project(&u.installed));
                if let Some(v) = chosen.filter(|v| v.id != u.installed.version_id) {
                    u.latest = v.clone();
                }
                u
            })
            .collect();
        self.packs.retain(|u| {
            let there = list.packs.iter().find(|p| p.key == u.key);
            there.is_some_and(|p| p.record.version == u.from)
        });
    }

    /// Whether every mod of `list` that updates are looked for was looked up,
    /// and every modpack in the version it has.
    pub fn covers(&self, list: &InstalledMods) -> bool {
        let mut own = list.rows.iter().map(|r| &r.installed);
        let mut packs = list.packs.iter().map(|p| (&p.key, &p.record.version_id));
        own.all(|m| m.pack.is_some() || self.latest.contains_key(&project(m)))
            && packs.all(|(key, v)| self.asked_packs.iter().any(|(k, w)| k == key && w == v))
    }

    /// The update of the mod in the jar `file`.
    pub fn of_file(&self, file: &str) -> Option<&Update> {
        self.mods.iter().find(|u| u.installed.file_name == file)
    }

    /// The update of the modpack `key`.
    pub fn of_pack(&self, key: &str) -> Option<&ModpackUpdate> {
        self.packs.iter().find(|p| p.key == key)
    }

    /// Have the update of a mod lead to `version` and not to the newest.
    pub fn choose(&mut self, installed: &InstalledMod, version: ModVersion) {
        let same = |u: &&mut Update| u.installed == *installed;
        if let Some(u) = self.mods.iter_mut().find(same) {
            u.latest = version.clone();
            self.chosen.insert(project(installed), version);
        }
    }
}

/// Whether `update` can be made here. The author of the mod may want it to be
/// downloaded from its page.
pub fn is_downloadable(update: &Update) -> bool {
    update.latest.file.url.is_some()
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::sync::Arc;

    use ferrite_launcher::{
        Channel, LauncherConfig, LoaderSetting, ModFile, ModLoader, ModVersion,
    };
    use ferrite_net::Client;
    use ferrite_net::download::CancelToken;
    use ferrite_net::memory::MemoryTransport;

    use super::*;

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

    #[test]
    fn updates_that_were_not_made_stay_on_offer() {
        let dir = tempfile::tempdir().unwrap();
        let net = Arc::new(MemoryTransport::new());
        let config = LauncherConfig::new(dir.path());
        let launcher = Launcher::with_client(config, Client::new(net.clone()));
        let mut profile = Profile::new("p", "P", "1.21.1");
        profile.loader = Some(LoaderSetting {
            kind: ModLoader::Fabric,
            version: None,
        });
        let mods = launcher.mods(&profile).unwrap();
        fs::create_dir_all(mods.mods_dir()).unwrap();
        let ids = ["app", "lib", "page"];
        let manifest = serde_json::json!({
            "schema": 1,
            "mods": ids.map(|id| entry(id, &format!("{id}.jar"), true, &[], "1.21.1")),
        });
        let manifest: ModManifest = serde_json::from_value(manifest).unwrap();
        mods.save_manifest(&manifest).unwrap();
        for id in ids {
            fs::write(mods.mods_dir().join(format!("{id}.jar")), b"").unwrap();
            net.route(&format!("https://cdn/{id}-2.jar"), 200, "new");
        }
        let update = |m: &InstalledMod| Update {
            installed: m.clone(),
            latest: ModVersion {
                source: m.source,
                project_id: m.project_id.clone(),
                id: format!("{}-v2", m.project_id),
                name: "2.0".into(),
                version_number: "2.0".into(),
                channel: Channel::Release,
                game_versions: vec!["1.21.1".into()],
                loaders: vec!["fabric".into()],
                published: "2025".into(),
                file: ModFile {
                    file_name: format!("{}-2.jar", m.project_id),
                    // The author of one wants it to be downloaded by hand.
                    url: (m.project_id != "page")
                        .then(|| format!("https://cdn/{}-2.jar", m.project_id)),
                    sha1: None,
                    size: None,
                },
                dependencies: Vec::new(),
            },
        };
        let list = || super::installed(&mods).unwrap();
        let mut found = FoundUpdates::default();
        for m in mods.manifest().unwrap().mods {
            let latest = Latest {
                newest: Some(update(&m).latest),
                installed: Some("2024".into()),
            };
            found
                .latest
                .insert(project(&m), (m.version_id.clone(), latest));
        }
        assert!(found.covers(&list()) && !FoundUpdates::default().covers(&list()));
        found.look_at(&list());
        assert!(!is_downloadable(found.of_file("page.jar").unwrap()));
        let app = found.of_file("app.jar").unwrap().clone();
        assert!(is_downloadable(&app));

        let old_app = app.installed.clone();
        let plan = launcher.plan_mod_update(&profile, &[app], &found.mods);
        let plan = plan.unwrap().plan;
        mods.apply(&plan, &CancelToken::new(), &|_| {}).unwrap();
        mods.switch(&["lib.jar".to_owned()], false).unwrap();
        found.look_at(&list());
        let titles = |f: &FoundUpdates| -> Vec<String> {
            let updates = f.mods.iter();
            updates.map(|u| u.installed.title.clone()).collect()
        };
        assert_eq!(titles(&found), ["LIB", "PAGE"]);
        // It is off now, and so will the new one be.
        let lib = found.of_file("lib.jar").unwrap().clone();
        assert!(lib.installed.off);
        let plan = launcher
            .plan_mod_update(&profile, std::slice::from_ref(&lib), &[])
            .unwrap();
        assert!(plan.plan.mods[0].off);

        mods.remove("page", None, false, false).unwrap();
        found.look_at(&list());
        assert_eq!(titles(&found), ["LIB"]);
        // Another version than the newest, which stays chosen.
        let mut older = lib.latest.clone();
        (older.id, older.version_number) = ("lib-v1.5".into(), "1.5".into());
        found.choose(&lib.installed, older);
        found.look_at(&list());
        let update = found.of_file("lib.jar").unwrap();
        assert_eq!(update.latest.version_number, "1.5");
        // One that goes back to an old version can be updated again.
        let mut manifest = mods.manifest().unwrap();
        manifest.upsert(old_app);
        mods.save_manifest(&manifest).unwrap();
        found.look_at(&list());
        assert_eq!(titles(&found), ["APP", "LIB"]);
    }
}
