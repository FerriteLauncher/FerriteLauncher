use std::fs;

use ferrite_git::Git;
use ferrite_mod_project::ProjectSettings;
use ferrite_profile::ProfileEdit;
use ferrite_sandbox::SharedFolder;
use serde_json::{Value, json};

use super::*;
use crate::jars::tests::{Env, jar};

/// A profile with a project whose "compiler" copies `made.jar`.
struct Project {
    env: Env,
    folder: PathBuf,
    id: String,
}

impl Project {
    fn new() -> Self {
        let env = Env::new();
        let folder = env.dir.path().with_file_name(format!(
            "{}-project",
            env.dir.path().file_name().unwrap().to_str().unwrap()
        ));
        fs::create_dir_all(folder.join("libs")).unwrap();
        let command = match cfg!(windows) {
            true => "copy /y *.jar libs",
            false => "cp *.jar libs/",
        };
        let settings = ProjectSettings {
            folder: folder.clone(),
            command: command.into(),
            jar: "libs/*.jar".into(),
            auto_build: true,
        };
        let id = env.launcher.mod_projects("p").add(settings).unwrap().id;
        Self { env, folder, id }
    }

    /// The source now makes version `version`.
    fn source(&self, version: &str, more: Value) {
        for dir in [self.folder.clone(), self.folder.join("libs")] {
            for e in fs::read_dir(dir).unwrap() {
                let path = e.unwrap().path();
                if path.extension().is_some_and(|e| e == "jar") {
                    fs::remove_file(path).unwrap();
                }
            }
        }
        let name = format!("mymod-{version}.jar");
        let mut all = json!({"name": "My Mod"});
        let fields = all.as_object_mut().unwrap();
        fields.extend(more.as_object().unwrap().clone());
        fs::write(self.folder.join(name), jar("mymod", version, all)).unwrap();
    }

    fn try_build(&self) -> Result<ProjectBuild, LauncherError> {
        let Env {
            launcher, profile, ..
        } = &self.env;
        launcher.build_mod_project(profile, &self.id, None, &mut |_| {})
    }

    fn build(&self) -> ProjectBuild {
        self.try_build().unwrap()
    }

    fn mods(&self) -> ModManager {
        self.env.launcher.mods(&self.env.profile).unwrap()
    }

    /// The names in the mods folder.
    fn folder(&self) -> Vec<String> {
        let files = fs::read_dir(self.mods().mods_dir()).unwrap();
        let mut names: Vec<String> = files
            .map(|f| f.unwrap().file_name().into_string().unwrap())
            .collect();
        names.sort();
        names
    }

    fn due(&self) -> usize {
        let due = self.env.launcher.mod_projects_to_build(&self.env.profile);
        due.unwrap().len()
    }
}

impl Drop for Project {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.folder);
    }
}

#[test]
fn each_build_takes_the_place_of_the_last() {
    let p = Project::new();
    p.source("1.0", json!({}));
    let first = p.build();
    assert!(!first.unchanged);
    assert_eq!(first.project.title(), "My Mod");
    assert_eq!(first.project.version(), Some("1.0"));
    assert_eq!(p.folder(), ["mymod-1.0.jar"]);
    assert!(p.build().unchanged);

    p.source("1.1", json!({}));
    let second = p.build();
    assert!(!second.unchanged && second.update.is_none());
    assert_eq!(second.project.file.as_deref(), Some("mymod-1.1.jar"));
    assert_eq!(p.folder(), ["mymod-1.1.jar"]);
    // It is a file of the user's, without a record.
    assert!(p.mods().manifest().unwrap().mods.is_empty());
    assert_eq!(p.mods().untracked_files().unwrap(), ["mymod-1.1.jar"]);

    // The same name with something else in it.
    p.source("1.1", json!({"description": "fixed"}));
    assert!(!p.build().unchanged);
    assert_eq!(p.folder(), ["mymod-1.1.jar"]);

    // One that is off stays off.
    p.mods().switch(&["mymod-1.1.jar".into()], false).unwrap();
    p.source("1.2", json!({}));
    p.build();
    assert_eq!(p.folder(), ["mymod-1.2.jar.disabled"]);
    let (launcher, profile) = (&p.env.launcher, &p.env.profile);
    let gone = launcher
        .remove_mod_project(profile, "My Mod", true)
        .unwrap();
    assert_eq!(gone.id, p.id);
    assert!(p.folder().is_empty() && p.folder.join("libs/mymod-1.2.jar").exists());
    assert!(launcher.mod_projects("p").list().unwrap().is_empty());
}

#[test]
fn another_copy_of_the_mod_makes_way_and_can_come_back() {
    let p = Project::new();
    let mods = p.mods().mods_dir();
    fs::create_dir_all(&mods).unwrap();
    fs::write(mods.join("old.jar"), jar("mymod", "0.9", json!({}))).unwrap();
    fs::write(mods.join("other.jar"), jar("other", "1", json!({}))).unwrap();
    p.source("1.0", json!({}));
    let update = p.build().update.unwrap();
    assert_eq!(update.plan.leaving[0].file, "old.jar");
    assert_eq!(p.folder(), ["mymod-1.0.jar", "other.jar"]);

    // Building again does not push out what can be undone.
    p.source("1.1", json!({}));
    p.build();
    assert!(p.mods().plan_undo().unwrap().is_some());

    // The user put a copy beside it by hand.
    fs::write(mods.join("copy.jar"), jar("mymod", "0.9", json!({}))).unwrap();
    p.source("1.2", json!({}));
    p.build();
    assert_eq!(p.folder(), ["mymod-1.2.jar", "other.jar"]);
}

#[test]
fn a_build_that_fails_leaves_the_mod_as_it_is() {
    let p = Project::new();
    p.source("1.0", json!({}));
    p.build();
    let store = p.env.launcher.mod_projects("p");
    let mut settings = store.find(&p.id).unwrap().settings;
    settings.command = "exit 7".into();
    store.set(&p.id, settings).unwrap();
    let error = p.try_build().unwrap_err();
    assert!(matches!(
        error,
        LauncherError::ModProject(ProjectError::Failed { code: Some(7), .. })
    ));
    let project = store.find(&p.id).unwrap();
    assert!(project.failed_at.is_some());
    assert_eq!(project.version(), Some("1.0"));
    assert_eq!(p.folder(), ["mymod-1.0.jar"]);
}

#[test]
fn a_changed_project_is_due_unless_it_is_out_of_use() {
    let p = Project::new();
    p.source("1.0", json!({}));
    // Without git nothing says that it changed.
    assert_eq!(p.due(), 0);
    let mut git = ferrite_process::command::command("git");
    git.args(["init", "--quiet"]).current_dir(&p.folder);
    if !git.status().is_ok_and(|s| s.success()) {
        return;
    }
    assert_eq!(p.due(), 1);
    p.build();
    assert_eq!(p.due(), 0);
    p.source("1.1", json!({}));
    assert_eq!(p.due(), 1);
    p.mods().switch(&["mymod-1.0.jar".into()], false).unwrap();
    assert_eq!(p.due(), 0);
    p.mods().switch(&["mymod-1.0.jar".into()], true).unwrap();
    let store = p.env.launcher.mod_projects("p");
    let auto = |on| {
        let mut settings = store.find(&p.id).unwrap().settings;
        settings.auto_build = on;
        store.set(&p.id, settings).unwrap();
    };
    auto(false);
    assert_eq!(p.due(), 0);
    auto(true);
    assert_eq!(p.due(), 1);
    // Whoever took the jar out does not want it back at the next start.
    fs::remove_file(p.mods().mods_dir().join("mymod-1.0.jar")).unwrap();
    assert_eq!(p.due(), 0);
    p.build();
    assert_eq!(p.folder(), ["mymod-1.1.jar"]);
    // Git that does not work cannot say that nothing changed.
    let mut config = p.env.launcher.config().clone();
    config.git = Git::new("no-such-git");
    let launcher = Launcher::new(config);
    let states = launcher.look_at_mod_projects(&p.env.profile).unwrap();
    assert!(matches!(states[0].source, Source::Unknown(_)) && states[0].is_due());
}

#[test]
fn a_game_cannot_change_what_is_built() {
    let p = Project::new();
    let launcher = &p.env.launcher;
    let refused = |folder: &Path| launcher.check_mod_project_folder(folder).is_err();
    assert!(!refused(&p.folder));
    let in_reach = launcher.layout().instance_dir("p").join("config/mod");
    fs::create_dir_all(&in_reach).unwrap();
    assert!(refused(&in_reach));

    // A folder that a sandboxed game may write to.
    let store = launcher.profiles();
    let mut other = store.create("Q", "1.21", &ProfileEdit::default()).unwrap();
    other.sandbox.files = true;
    other.sandbox.folders = vec![SharedFolder {
        path: p.folder.clone(),
        write: false,
    }];
    store.save(&other).unwrap();
    assert!(!refused(&p.folder));
    other.sandbox.folders[0].write = true;
    store.save(&other).unwrap();
    assert!(refused(&p.folder) && refused(&p.folder.join("libs")));
    p.source("1.0", json!({}));
    let error = p.try_build().unwrap_err();
    assert!(matches!(error, LauncherError::ProjectInReach { .. }));
    // Without the sandbox, the game can do as it likes anyway.
    other.sandbox.files = false;
    store.save(&other).unwrap();
    assert!(!refused(&p.folder));
}
