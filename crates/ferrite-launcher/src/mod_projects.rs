//! Mods of a profile that are built from a project of the user's.
//!
//! [`Launcher::build_mod_project`] runs the build and puts the jar in the
//! mods folder, in the place of the one of the build before.
//! [`Launcher::mod_projects_to_build`] says which projects changed since
//! theirs, for a start of the game.
//!
//! In the mods folder such a jar is one of the user's own: it has no record
//! there, and no source is asked for newer versions.

use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use ferrite_mod_project::{Build, Built, ModProject, ModProjects, ProjectError, Source, look};
use ferrite_mods::ModsError;
use ferrite_mods::jars::{JarFile, JarPick};
use ferrite_mods::switch::{Place, place};
use ferrite_net::download::CancelToken;
use ferrite_profile::Profile;

use crate::{Launcher, LauncherError, ModManager, ModUpdate, PackRuns};

/// What a build did to the mods folder.
#[derive(Debug, Clone)]
pub struct ProjectBuild {
    /// The project as it is now.
    pub project: ModProject,
    /// The jar is the one that was there.
    pub unchanged: bool,
    /// What else changed in the folder, when it was not only the jar of the
    /// build before: mods that this one needs came along, or another copy of
    /// it made way.
    pub update: Option<ModUpdate>,
}

/// A project with what there is to know about it now.
#[derive(Debug)]
pub struct ProjectState {
    pub project: ModProject,
    /// Where its jar is in the mods folder. `None` until it was built.
    pub place: Option<Place>,
    pub source: Source,
}

impl ProjectState {
    /// Whether it is built before the game starts. One that is switched off,
    /// or whose jar was taken out of the mods folder, is left alone.
    pub fn is_due(&self) -> bool {
        self.project.settings.auto_build
            && matches!(self.place, None | Some(Place::On))
            && matches!(self.source, Source::Changed | Source::Unknown(_))
    }
}

impl Launcher {
    /// The mod projects of the profile `id`.
    pub fn mod_projects(&self, id: &str) -> ModProjects {
        ModProjects::new(self.layout.mod_projects_dir(id))
    }

    /// The projects of `profile`, each with whether it changed.
    pub fn look_at_mod_projects(
        &self,
        profile: &Profile,
    ) -> Result<Vec<ProjectState>, LauncherError> {
        let projects = self.mod_projects(&profile.id).list()?;
        if projects.is_empty() {
            return Ok(Vec::new());
        }
        let game_dir = self.game_dir_of(profile)?;
        let mods = game_dir.join("mods");
        let without = self.no_source(game_dir);
        let state = |project: ModProject| ProjectState {
            place: project.file.as_deref().map(|f| place(&mods, f)),
            source: look(&self.config.git, &project, &without),
            project,
        };
        Ok(projects.into_iter().map(state).collect())
    }

    /// The projects to build before the game or the server of `profile`
    /// starts.
    pub fn mod_projects_to_build(
        &self,
        profile: &Profile,
    ) -> Result<Vec<ProjectState>, LauncherError> {
        if profile.loader.is_none() {
            return Ok(Vec::new());
        }
        let mut projects = self.look_at_mod_projects(profile)?;
        projects.retain(ProjectState::is_due);
        Ok(projects)
    }

    /// Folders that can be in a project and are no source of it.
    fn no_source(&self, game_dir: PathBuf) -> [PathBuf; 2] {
        [game_dir, self.layout.root().to_owned()]
    }

    /// Whether the project in `folder` may be built. A game that can write to
    /// it could change what the build does, and the build runs outside of the
    /// game's sandbox.
    pub fn check_mod_project_folder(&self, folder: &Path) -> Result<(), LauncherError> {
        let real = |p: &Path| std::fs::canonicalize(p).unwrap_or_else(|_| p.to_owned());
        let inside = real(folder);
        let refuse = |by: &Path| LauncherError::ProjectInReach {
            folder: folder.to_owned(),
            by: by.to_owned(),
        };
        let root = self.layout.root();
        if inside.starts_with(real(root)) {
            return Err(refuse(root));
        }
        for p in self.profiles().list()?.profiles {
            if !p.sandbox.protection().files {
                continue;
            }
            let game_dir = p.game_dir_path(&self.layout);
            let shared = p.sandbox.folders.iter().filter(|f| f.write);
            let mut writable = shared.map(|f| f.path.clone()).chain([game_dir]);
            if let Some(by) = writable.find(|w| inside.starts_with(real(w))) {
                return Err(refuse(&by));
            }
        }
        Ok(())
    }

    /// Build the project `id` of `profile` and put the jar in the mods
    /// folder. What the command writes goes to `on_line`. With `cancel`, the
    /// build can be ended; without, it stays with the terminal.
    ///
    /// The first time, mods that it needs are added too, and another copy of
    /// the mod makes way, which [`ModManager::undo`] can bring back.
    pub fn build_mod_project(
        &self,
        profile: &Profile,
        id: &str,
        cancel: Option<&CancelToken>,
        on_line: &mut dyn FnMut(&str),
    ) -> Result<ProjectBuild, LauncherError> {
        let mods = self.mods(profile)?;
        let store = self.mod_projects(&profile.id);
        let project = store.find(id)?;
        self.check_mod_project_folder(&project.settings.folder)?;
        let build = Build {
            git: &self.config.git,
            project: &project,
            loader: mods.target().loader,
            without: &self.no_source(mods.game_dir().to_owned()),
            log: &store.log(&project.id),
        };
        let is_cancelled = || cancel.is_some_and(CancelToken::is_cancelled);
        let cancelled = cancel.map(|_| &is_cancelled as &dyn Fn() -> bool);
        let made = build.run(cancelled, on_line).inspect_err(|e| {
            if !matches!(e, ProjectError::Cancelled) {
                // The error itself is what matters.
                let _ = store.change(&project.id, |p| p.failed_at = Some(now()));
            }
        })?;
        let jar = mods.read_built(&made.jar.path)?;
        let dir = mods.mods_dir();
        let old = project.file.as_deref();
        let same = jar.there.iter().find(|s| s.same_file);
        let same = same.filter(|s| Some(s.file.as_str()) == old);
        let (file, update) = match (same, old) {
            (Some(same), _) => (same.file.clone(), None),
            (None, Some(old)) if place(&dir, old) != Place::Missing => {
                match mods.put_built(&jar, old)? {
                    Some(file) => (file, None),
                    None => self.add_built(profile, &mods, &jar, cancel)?,
                }
            }
            _ => self.add_built(profile, &mods, &jar, cancel)?,
        };
        let built = Built {
            at: now(),
            source: made.source,
            sha1: jar.sha1.clone(),
            title: Some(jar.title()),
            version: jar.version().map(str::to_owned),
        };
        let project = store.change(&project.id, |p| {
            p.file = Some(file);
            p.built = Some(built);
            p.failed_at = None;
        })?;
        Ok(ProjectBuild {
            project,
            unchanged: same.is_some(),
            update,
        })
    }

    /// Add `jar` like a file that the user adds by hand. Returns its name in
    /// the mods folder.
    fn add_built(
        &self,
        profile: &Profile,
        mods: &ModManager,
        jar: &JarFile,
        cancel: Option<&CancelToken>,
    ) -> Result<(String, Option<ModUpdate>), LauncherError> {
        let none = CancelToken::new();
        let cancel = cancel.unwrap_or(&none);
        let add = |dependencies| -> Result<(String, Option<ModUpdate>), LauncherError> {
            let (_, env) = self.mods_with_environment(PackRuns::Client, profile)?;
            let plan = mods.plan_jars(&[JarPick::File(jar)], dependencies)?;
            let same = jar.there.iter().find(|s| s.same_file);
            let planned = plan.jars.first().map(|j| &j.file_name);
            let file = planned.or(same.map(|s| &s.file)).cloned();
            let env = env.expect("the game of a profile with mods has one");
            let update = self.look_at_plan(mods, &env, profile, plan)?;
            mods.apply(&update.plan, cancel, &|_| {})?;
            let file = file.unwrap_or_else(|| jar.name());
            Ok((file, Some(update)))
        };
        match add(true) {
            // Without a network the mod itself can be tried all the same; the
            // mods check says what it misses.
            Err(LauncherError::Mods(ModsError::Provider { .. } | ModsError::Download(_)))
                if !cancel.is_cancelled() =>
            {
                add(false)
            }
            done => done,
        }
    }

    /// Take the project `id` out of `profile`, with its jar if `jar` says so.
    /// The folder of the project stays as it is.
    pub fn remove_mod_project(
        &self,
        profile: &Profile,
        id: &str,
        jar: bool,
    ) -> Result<ModProject, LauncherError> {
        let store = self.mod_projects(&profile.id);
        let project = store.find(id)?;
        if let Some(file) = project.file.as_deref().filter(|_| jar) {
            self.mods(profile)?.take_out(file)?;
        }
        Ok(store.remove(&project.id)?)
    }
}

fn now() -> u64 {
    let since = SystemTime::now().duration_since(UNIX_EPOCH);
    since.map_or(0, |d| d.as_secs())
}

#[cfg(test)]
mod tests;
