//! Going back to the mods from before the last update of a profile: what
//! the player should know first. `ferrite_mods::undo` keeps the update and
//! takes it back.

use ferrite_mods::check::{Problem, Severity, check_with};
use ferrite_mods::scan::{read_jar, scan_dir};
use ferrite_mods::undo::UndoPlan;
use ferrite_profile::Profile;

use crate::{Launcher, LauncherError};

/// What going back changes, and what may go wrong with it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ModUndo {
    /// For [`ferrite_mods::ModManager::undo`].
    pub plan: UndoPlan,
    /// Names of the worlds that were opened since the update. The older
    /// mods may not know everything that the newer ones saved in them.
    pub worlds: Vec<String>,
    /// Errors that the mods check would find then and does not find now,
    /// for example in a mod added since that needs a newer library.
    pub problems: Vec<Problem>,
}

impl Launcher {
    /// What going back to the mods from before the last update of
    /// `profile` does. `None` when there is nothing to go back to.
    pub fn plan_mod_undo(&self, profile: &Profile) -> Result<Option<ModUndo>, LauncherError> {
        let Some(plan) = self.mods(profile)?.plan_undo()? else {
            return Ok(None);
        };
        let game_dir = self.game_dir_of(profile)?;
        let worlds = match ferrite_worlds::list(&game_dir) {
            // A newer mod knows what an older one saved.
            Ok(worlds) if !plan.again => worlds
                .into_iter()
                .filter(|w| w.last_played.is_some_and(|t| t >= plan.since))
                .map(|w| w.name)
                .collect(),
            _ => Vec::new(),
        };
        let problems = self.problems_after(profile, &plan)?;
        Ok(Some(ModUndo {
            plan,
            worlds,
            problems,
        }))
    }

    fn problems_after(
        &self,
        profile: &Profile,
        plan: &UndoPlan,
    ) -> Result<Vec<Problem>, LauncherError> {
        let env = self.expected_mod_environment(profile)?;
        let overrides = profile.overrides();
        let dir = self.game_dir_of(profile)?.join("mods");
        let (mut index, unreadable) = scan_dir(&dir, env.loader)
            .map_err(|source| LauncherError::ModsFolder { path: dir, source })?;
        let now = check_with(&index, &unreadable, &env, &overrides);
        for file in plan.steps.iter().filter_map(|s| s.takes_out.as_ref()) {
            index.remove(file);
        }
        // A mod that is off comes back switched off, and does nothing.
        let on = plan.steps.iter().filter(|s| !s.off);
        for (kept, name) in on.filter_map(|s| s.puts_in.as_ref()) {
            if let Ok(jar) = read_jar(kept, env.loader) {
                index.insert(name.clone(), jar);
            }
        }
        let then = check_with(&index, &unreadable, &env, &overrides);
        Ok(then
            .at_least(Severity::Error)
            .filter(|p| !now.at_least(Severity::Error).any(|n| n == *p))
            .cloned()
            .collect())
    }
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::io::Write as _;
    use std::path::Path;

    use ferrite_mods::model::{Channel, InstalledMod, ModSource, Target};
    use ferrite_mods::undo::UpdateRun;
    use ferrite_profile::{LoaderSetting, ModLoader};

    use super::*;
    use crate::LauncherConfig;

    fn write_mod(path: &Path, id: &str, version: &str, depends: serde_json::Value) {
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        let mut zip = zip::ZipWriter::new(fs::File::create(path).unwrap());
        zip.start_file::<_, ()>("fabric.mod.json", Default::default())
            .unwrap();
        let json = serde_json::json!({
            "schemaVersion": 1, "id": id, "version": version, "depends": depends,
        });
        zip.write_all(json.to_string().as_bytes()).unwrap();
        zip.finish().unwrap();
    }

    fn entry(version: &str) -> InstalledMod {
        serde_json::from_value(serde_json::json!({
            "source": ModSource::Modrinth, "project_id": "LIB", "title": "Lib",
            "version_id": version, "version_number": version, "channel": Channel::Release,
            "file_name": format!("lib-{version}.jar"),
            "target": Target::new("1.21.1", ModLoader::Fabric), "explicit": true,
        }))
        .unwrap()
    }

    #[test]
    fn a_mod_added_since_that_needs_the_update_is_named_and_so_are_worlds() {
        let dir = tempfile::tempdir().unwrap();
        let launcher = Launcher::new(LauncherConfig::new(dir.path()));
        let mut profile = Profile::new("p", "P", "1.21.1");
        profile.loader = Some(LoaderSetting {
            kind: ModLoader::Fabric,
            version: Some("0.16.10".into()),
        });
        let game = profile.game_dir_path(launcher.layout());
        assert_eq!(launcher.plan_mod_undo(&profile).unwrap(), None);

        // As after an update of the library from 1 to 2.
        write_mod(
            &game.join("mods/lib-2.jar"),
            "lib",
            "2",
            serde_json::json!({}),
        );
        write_mod(
            &game.join("mods/user.jar"),
            "user",
            "1",
            serde_json::json!({"lib": ">=2"}),
        );
        let manifest = serde_json::json!({"schema": 1, "mods": [entry("2")]});
        let record = game.join(ferrite_mods::MANIFEST_FILE);
        fs::create_dir_all(record.parent().unwrap()).unwrap();
        fs::write(record, manifest.to_string()).unwrap();
        let last = launcher.layout().mod_update_dir("p").join("last");
        write_mod(&last.join("0.jar"), "lib", "1", serde_json::json!({}));
        let kept = serde_json::json!({
            "schema": 1, "since": 1000, "others": [],
            "changes": [{"before": entry("1"), "after": entry("2"), "jar": "0.jar"}],
        });
        fs::write(last.join("update.json"), kept.to_string()).unwrap();

        let undo = launcher.plan_mod_undo(&profile).unwrap().unwrap();
        assert_eq!(undo.plan.since, 1000);
        assert!(undo.worlds.is_empty());
        let [problem] = undo.problems.as_slice() else {
            panic!("{:?}", undo.problems);
        };
        assert_eq!(problem.file, "user.jar");
        assert!(problem.message().contains("lib"), "{}", problem.message());

        launcher
            .mods(&profile)
            .unwrap()
            .update_ran(UpdateRun::Failed)
            .unwrap();
        let undo = launcher.plan_mod_undo(&profile).unwrap().unwrap();
        assert_eq!(undo.plan.run, Some(UpdateRun::Failed));
        launcher.mods(&profile).unwrap().undo(&undo.plan).unwrap();
        assert!(game.join("mods/lib-1.jar").is_file());
        assert!(!game.join("mods/lib-2.jar").exists());
        // The way forward again mends what going back broke.
        let again = launcher.plan_mod_undo(&profile).unwrap().unwrap();
        assert!(again.plan.again && again.problems.is_empty());
    }
}
