use std::path::PathBuf;

use ferrite_git::Git;
use ferrite_mods::model::ModSource;
use ferrite_profile::{GitSetting, ModLoader, ProfileEdit, ServerSetting};

use super::HistoryPart::{Mods, Other, Packs, Settings, World};
use super::*;
use crate::LauncherConfig;

struct Fixture {
    _dir: tempfile::TempDir,
    launcher: Launcher,
    game: PathBuf,
}

/// A Fabric profile `p` with a history, whose first commit holds `files`;
/// `None` when git is not installed.
fn fixture(files: &[(&str, &str)]) -> Option<Fixture> {
    let dir = tempfile::tempdir().unwrap();
    let empty = dir.path().join("empty-gitconfig");
    fs::write(&empty, "").unwrap();
    let git = Git::default()
        .with_env("GIT_CONFIG_GLOBAL", &empty)
        .with_env("GIT_CONFIG_NOSYSTEM", "1");
    if git.version().is_err() {
        eprintln!("git is not installed; skipping");
        return None;
    }
    let mut config = LauncherConfig::new(dir.path());
    config.git = git;
    let launcher = Launcher::new(config);
    let edit = ProfileEdit {
        loader: Some(Some(ModLoader::Fabric)),
        loader_version: Some(Some("0.16.10".into())),
        ..Default::default()
    };
    let profile = launcher.profiles().create("P", "1.21.1", &edit).unwrap();
    let f = Fixture {
        game: profile.game_dir_path(launcher.layout()),
        launcher,
        _dir: dir,
    };
    for (path, text) in files {
        f.write(path, text);
    }
    let setting = GitSetting::default();
    f.launcher.enable_history("p", setting, None).unwrap();
    Some(f)
}

impl Fixture {
    fn profile(&self) -> Profile {
        self.launcher.profiles().get("p").unwrap()
    }

    fn write(&self, path: &str, text: &str) {
        let path = self.game.join(path);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, text).unwrap();
    }

    fn read(&self, path: &str) -> Option<String> {
        fs::read_to_string(self.game.join(path)).ok()
    }

    fn remove(&self, path: &str) {
        let path = self.game.join(path);
        match path.is_dir() {
            true => fs::remove_dir_all(path).unwrap(),
            false => fs::remove_file(path).unwrap(),
        }
    }

    /// Install these versions: `Sodium 0.5` is `sodium-0.5.jar`.
    fn mods(&self, mods: &[&str]) {
        let _ = fs::remove_dir_all(self.game.join("mods"));
        let entries: Vec<_> = mods
            .iter()
            .map(|m| {
                let (title, version) = m.split_once(' ').unwrap();
                let id = title.to_lowercase();
                let file_name = format!("{id}-{version}.jar");
                self.write(&format!("mods/{file_name}"), m);
                serde_json::json!({
                    "source": ModSource::Modrinth, "project_id": id, "title": title,
                    "version_id": version, "version_number": version, "channel": "release",
                    "file_name": file_name, "explicit": true,
                    "target": crate::Target::new("1.21.1", ModLoader::Fabric),
                })
            })
            .collect();
        let record = serde_json::json!({"schema": 1, "mods": entries});
        self.write(ferrite_mods::MANIFEST_FILE, &record.to_string());
    }

    fn commit(&self, message: &str) -> String {
        let made = self.launcher.commit_history(&self.profile(), message);
        made.unwrap().expect("a commit").hash
    }

    fn head(&self) -> String {
        let repo = self.launcher.profile_repo(&self.profile());
        repo.head().unwrap().unwrap().hash
    }

    fn log(&self) -> Vec<HistoryCommit> {
        let l = &self.launcher;
        l.history_log(&self.profile(), HistoryKind::Game, 0, 50)
            .unwrap()
    }

    fn plan(&self, commit: &str) -> GoingBack {
        let l = &self.launcher;
        l.plan_going_back(&self.profile(), HistoryKind::Game, commit)
            .unwrap()
    }

    fn go(&self, commit: &str, parts: &[HistoryPart]) -> Result<WentBack, LauncherError> {
        let l = &self.launcher;
        l.go_back(&self.profile(), HistoryKind::Game, commit, parts)
    }
}

fn names(parts: &[PartChange]) -> Vec<&HistoryPart> {
    parts.iter().map(|p| &p.part).collect()
}

/// `Sodium 0.5>0.6`, `Iris >1.7` for one that comes, `a.toml ~` for a file.
fn told(items: &[ItemChange]) -> Vec<String> {
    let side = |s: &Option<String>| s.clone().unwrap_or_default();
    items
        .iter()
        .map(|i| match (i.from.as_deref(), i.to.as_deref()) {
            (Some(""), Some("")) => format!("{} ~", i.name),
            (Some(""), None) => format!("{} -", i.name),
            (None, Some("")) => format!("{} +", i.name),
            _ => format!("{} {}>{}", i.name, side(&i.from), side(&i.to)),
        })
        .collect()
}

#[test]
fn a_mod_that_was_switched_off_is_one_line_and_goes_back_on() {
    let Some(f) = fixture(&[("options.txt", "fov:70")]) else {
        return;
    };
    f.mods(&["Sodium 0.5", "Iris 1.7"]);
    f.write("mods/own.jar", "own");
    let on = f.commit("on");
    let mods = f.launcher.mods(&f.profile()).unwrap();
    let files = ["sodium-0.5.jar".to_owned(), "own.jar".to_owned()];
    mods.switch(&files, false).unwrap();
    let off = f.commit("off");
    let plan = f.plan(&on);
    assert_eq!(names(&plan.parts), [&Mods]);
    assert_eq!(
        told(&plan.parts[0].items),
        ["own.jar off>on", "Sodium off>on"]
    );
    f.go(&on, &[Mods]).unwrap();
    assert!(f.read("mods/sodium-0.5.jar").is_some());
    assert!(f.read("mods/sodium-0.5.jar.disabled").is_none());
    assert_eq!(
        told(&f.plan(&off).parts[0].items),
        ["own.jar on>off", "Sodium on>off"]
    );
}

fn world(name: &str) -> HistoryPart {
    World(name.into())
}

#[test]
fn the_list_tells_what_each_commit_changed() {
    let Some(f) = fixture(&[("options.txt", "fov:70")]) else {
        return;
    };
    f.mods(&["Sodium 0.5", "Iris 1.7"]);
    f.write("mods/by-hand.jar", "1");
    f.write("saves/New World/level.dat", "1");
    f.write("saves/New World/region/r.0.0.mca", "1");
    f.commit("play");
    f.mods(&["Sodium 0.6", "Lithium 0.1"]);
    f.write("mods/by-hand.jar", "2");
    f.write("config/sodium.toml", "1");
    f.write("resourcepacks/plain.zip", "1");
    f.write("screenshots/1.png", "1");
    f.commit("change");

    let log = f.log();
    let subjects: Vec<&str> = log.iter().map(|c| c.commit.subject.as_str()).collect();
    assert_eq!(subjects, ["change", "play", "Start history of P"]);
    assert_eq!(
        log[0].parts,
        [(Mods, 6), (Packs, 1), (Settings, 1), (Other, 1)]
    );
    assert_eq!(log[1].parts, [(Mods, 4), (world("New World"), 2)]);
    assert_eq!(log[2].parts, [(Settings, 1), (HistoryPart::Profile, 1)]);

    let changes = |i: usize| {
        let l = &f.launcher;
        l.commit_changes(&f.profile(), HistoryKind::Game, &log[i])
            .unwrap()
    };
    let change = changes(0);
    assert_eq!(
        told(&change[0].items),
        [
            "by-hand.jar ~",
            "Iris 1.7>",
            "Lithium >0.1",
            "Sodium 0.5>0.6"
        ]
    );
    assert_eq!(told(&change[1].items), ["resourcepacks/plain.zip +"]);
    assert_eq!(told(&change[2].items), ["config/sodium.toml +"]);
    let play = changes(1);
    let w = play[1].world.as_ref().unwrap();
    assert_eq!(
        (w.name.as_str(), w.existed, w.exists),
        ("New World", false, true)
    );
    // The first commit has none before it.
    assert_eq!(told(&changes(2)[0].items), ["options.txt +"]);
}

#[test]
fn mods_and_settings_go_back_while_worlds_stay_and_all_can_be_taken_back() {
    let Some(f) = fixture(&[
        ("options.txt", "fov:70"),
        ("saves/Old/level.dat", "1"),
        ("saves/Gone/level.dat", "1"),
        ("screenshots/1.png", "1"),
    ]) else {
        return;
    };
    f.mods(&["Sodium 0.5", "Iris 1.7"]);
    let then = f.commit("then");
    f.mods(&["Sodium 0.6"]);
    f.write("options.txt", "fov:90");
    f.write("saves/Old/level.dat", "2");
    f.remove("saves/Gone");
    f.write("saves/Since/level.dat", "1");
    f.write("screenshots/2.png", "1");
    f.commit("now");
    // Not committed yet, and must not be lost.
    f.write("options.txt", "fov:110");
    f.write("logs/latest.log", "left out");
    let commits = f.log().len();

    let plan = f.plan(&then[..8]);
    assert_eq!(plan.commit.hash, then);
    assert_eq!(
        names(&plan.parts),
        [&Mods, &Settings, &world("Gone"), &world("Old"), &Other]
    );
    assert_eq!(told(&plan.parts[0].items), ["Iris >1.7", "Sodium 0.6>0.5"]);
    assert_eq!(told(&plan.parts[1].items), ["options.txt ~"]);
    assert_eq!(told(&plan.parts[4].items), ["screenshots/2.png -"]);
    assert_eq!(plan.worlds_since, ["Since"]);
    assert_eq!(plan.version, None);
    assert_eq!(f.log().len(), commits, "looking changes nothing");
    let on: Vec<bool> = plan
        .parts
        .iter()
        .map(|p| p.part.goes_by_default())
        .collect();
    assert_eq!(on, [true, true, false, false, false]);

    let went = f.go(&then, &[Mods, Settings]).unwrap();
    assert_eq!(f.read("mods/sodium-0.5.jar").as_deref(), Some("Sodium 0.5"));
    assert_eq!(f.read("mods/iris-1.7.jar").as_deref(), Some("Iris 1.7"));
    assert_eq!(f.read("mods/sodium-0.6.jar"), None);
    assert_eq!(f.read("options.txt").as_deref(), Some("fov:70"));
    assert_eq!(f.read("saves/Old/level.dat").as_deref(), Some("2"));
    assert_eq!(f.read("saves/Gone/level.dat"), None);
    assert_eq!(f.read("saves/Since/level.dat").as_deref(), Some("1"));
    assert_eq!(f.read("screenshots/2.png").as_deref(), Some("1"));
    assert_eq!(f.read("logs/latest.log").as_deref(), Some("left out"));
    let after = went.after.clone().unwrap();
    let named = format!("{} ({})", &then[..10], plan.commit.date);
    assert_eq!(went.before.subject, format!("Before going back to {named}"));
    assert_eq!(after.subject, format!("Go back to {named}: mods, settings"));
    assert_eq!(f.head(), after.hash);
    assert_eq!(f.log().len(), commits + 2, "no commit is taken away");
    assert_eq!((went.not_committed, went.left_out.len()), (None, 0));

    // Again there is nothing to do.
    let again = f.go(&then, &[Mods, Settings]);
    assert!(
        matches!(again, Err(LauncherError::NothingToGoBack)),
        "{again:?}"
    );
    assert_eq!(f.head(), after.hash);

    // Take it back.
    let back = f.go(&went.before.hash, &[Mods, Settings]).unwrap();
    assert_eq!(back.before.hash, after.hash, "nothing changed in between");
    assert_eq!(f.read("options.txt").as_deref(), Some("fov:110"));
    assert_eq!(f.read("mods/sodium-0.6.jar").as_deref(), Some("Sodium 0.6"));
    assert_eq!(f.read("mods/iris-1.7.jar"), None);
}

#[test]
fn a_world_goes_back_alone_and_one_made_since_never_goes() {
    let Some(f) = fixture(&[
        ("saves/a [1]/level.dat", "1"),
        ("saves/a [1]/region/r.0.0.mca", "1"),
        ("saves/b/level.dat", "1"),
    ]) else {
        return;
    };
    let then = f.head();
    f.write("saves/a [1]/level.dat", "2");
    f.write("saves/a [1]/region/r.0.0.mca", "2");
    f.write("saves/a [1]/region/r.0.1.mca", "2");
    f.write("saves/a [1]/session.lock", "x");
    f.write("saves/b/level.dat", "2");
    f.write("saves/c/level.dat", "2");
    f.write("options.txt", "2");

    let went = f.go(&then, &[world("a [1]"), world("c")]).unwrap();
    assert_eq!(went.files, 3);
    assert_eq!(f.read("saves/a [1]/level.dat").as_deref(), Some("1"));
    assert_eq!(f.read("saves/a [1]/region/r.0.0.mca").as_deref(), Some("1"));
    assert_eq!(f.read("saves/a [1]/region/r.0.1.mca"), None);
    assert_eq!(f.read("saves/b/level.dat").as_deref(), Some("2"));
    assert_eq!(f.read("saves/c/level.dat").as_deref(), Some("2"));
    assert_eq!(f.read("options.txt").as_deref(), Some("2"));
    let made = went.after.unwrap().subject;
    assert!(made.ends_with(": world a [1]"), "{made}");
}

#[test]
fn a_world_that_the_history_keeps_only_in_part_cannot_go_back() {
    let Some(f) = fixture(&[
        ("saves/w/level.dat", "1"),
        ("saves/w/region/r.0.0.mca", "1"),
    ]) else {
        return;
    };
    let then = f.head();
    f.write("saves/w/level.dat", "2");
    // What git keeps already it goes on keeping, but nothing new.
    f.write(".gitignore", "saves/\n");
    f.write("saves/w/DistantHorizons.sqlite", "big");
    assert!(f.plan(&then).parts[0].can_go());
    f.write("saves/w/region/r.0.1.mca", "2");

    let plan = f.plan(&then);
    assert_eq!(names(&plan.parts), [&world("w")]);
    assert!(!plan.parts[0].can_go());
    assert_eq!(plan.parts[0].left_out, ["saves/w/region/r.0.1.mca"]);
    let head = f.head();
    let went = f.go(&then, &[world("w")]);
    assert!(
        matches!(went, Err(LauncherError::WorldLeftOut(_))),
        "{went:?}"
    );
    assert_eq!(f.read("saves/w/level.dat").as_deref(), Some("2"));
    assert_ne!(f.head(), head, "how it was is kept anyway");
}

#[test]
fn files_about_the_profile_and_the_history_stay() {
    let Some(f) = fixture(&[("options.txt", "1"), (".gitattributes", "a")]) else {
        return;
    };
    // A history from before the id of the profile was in it.
    let id = f.read(".ferrite/profile_id").unwrap();
    let repo = f.launcher.profile_repo(&f.profile());
    f.remove(".ferrite");
    let then = repo.commit_all("without the id").unwrap().unwrap().hash;
    f.write(".ferrite/profile_id", &id);
    f.write(".gitignore", "/private.txt\n");
    f.write(".gitattributes", "b");
    f.write("private.txt", "now");
    f.write("options.txt", "2");
    let all = [Mods, Packs, Settings, Other, HistoryPart::Profile];
    let plan = f.plan(&then);
    assert_eq!(names(&plan.parts), [&Settings]);
    f.go(&then, &all).unwrap();
    assert_eq!(f.read("options.txt").as_deref(), Some("1"));
    assert_eq!(f.read(".ferrite/profile_id"), Some(id));
    assert_eq!(f.read(".gitignore").as_deref(), Some("/private.txt\n"));
    assert_eq!(f.read(".gitattributes").as_deref(), Some("b"));
    assert_eq!(f.read("private.txt").as_deref(), Some("now"));
}

#[test]
fn a_file_that_is_left_out_now_is_told_and_stays() {
    let Some(f) = fixture(&[("config/a.toml", "1"), ("config/token.toml", "1")]) else {
        return;
    };
    let then = f.head();
    f.remove("config/token.toml");
    f.write(".gitignore", "token.toml\n");
    f.commit("left out");
    f.write("config/token.toml", "secret");
    f.write("config/a.toml", "2");
    let plan = f.plan(&then);
    assert_eq!(plan.parts[0].left_out, ["config/token.toml"]);
    let went = f.go(&then, &[Settings]).unwrap();
    assert_eq!(went.left_out, ["config/token.toml"]);
    assert_eq!(f.read("config/token.toml").as_deref(), Some("secret"));
    assert_eq!(f.read("config/a.toml").as_deref(), Some("1"));
    // Nor did it get into a commit on the way.
    let repo = f.launcher.profile_repo(&f.profile());
    assert_eq!(repo.file_at("HEAD", "config/token.toml").unwrap(), None);
    assert_eq!(repo.file_at("HEAD~1", "config/token.toml").unwrap(), None);
}

#[test]
fn the_version_goes_back_with_the_mods() {
    let Some(f) = fixture(&[("options.txt", "1")]) else {
        return;
    };
    f.mods(&["Sodium 0.5"]);
    let then = f.commit("then");
    let edit = ProfileEdit {
        version: Some("1.21.4".into()),
        loader: Some(Some(ModLoader::NeoForge)),
        loader_version: Some(Some("21.4.1".into())),
        max_memory_mb: Some(Some(4096)),
        ..Default::default()
    };
    f.launcher.profiles().update("p", &edit).unwrap();
    f.mods(&["Sodium 0.6"]);
    f.write("options.txt", "2");

    let version = f.plan(&then).version.expect("another version");
    assert_eq!(version.from, "1.21.4, NeoForge 21.4.1");
    assert_eq!(version.to, "1.21.1, Fabric 0.16.10");
    f.go(&then, &[Settings]).unwrap();
    assert_eq!(f.profile().version, "1.21.4");

    let went = f.go(&then, &[Mods]).unwrap();
    let p = f.profile();
    assert_eq!(p.version, "1.21.1");
    assert_eq!(p.loader_label(), "Fabric 0.16.10");
    assert_eq!(p.max_memory_mb, Some(4096), "other settings stay");
    let snapshot: Profile = serde_json::from_str(&f.read(PROFILE_SNAPSHOT_FILE).unwrap()).unwrap();
    assert_eq!(snapshot.version, "1.21.1");
    assert_eq!(f.plan(&then).version, None);

    // Also when no mod is different.
    let edit = ProfileEdit {
        version: Some("1.21.3".into()),
        ..Default::default()
    };
    f.launcher.profiles().update("p", &edit).unwrap();
    let plan = f.plan(&then);
    assert_eq!((names(&plan.parts), plan.parts[0].files), (vec![&Mods], 0));
    let again = f.go(&then, &[Mods]).unwrap();
    assert!(again.after.unwrap().subject.ends_with(": version"));
    assert_eq!(f.profile().version, "1.21.1");

    f.go(&went.before.hash, &[Mods]).unwrap();
    assert_eq!(f.profile().version, "1.21.4");
}

#[test]
fn nothing_goes_back_while_the_game_runs() {
    let Some(f) = fixture(&[("options.txt", "1")]) else {
        return;
    };
    let then = f.head();
    f.write("options.txt", "2");
    let games = f.launcher.layout().play_time_dir("p");
    fs::create_dir_all(&games).unwrap();
    fs::write(games.join("1.running"), "").unwrap();
    let went = f.go(&then, &[Settings]);
    assert!(
        matches!(went, Err(LauncherError::GameRunning(_))),
        "{went:?}"
    );
    assert_eq!(f.head(), then, "nothing was committed");
    fs::remove_file(games.join("1.running")).unwrap();
    f.go(&then, &[Settings]).unwrap();
}

#[test]
fn a_commit_that_does_not_exist_is_told() {
    let Some(f) = fixture(&[]) else { return };
    let went = f.go("0123456", &[Settings]);
    assert!(
        matches!(&went, Err(LauncherError::NoCommit(c)) if c == "0123456"),
        "{went:?}"
    );
}

#[test]
fn a_history_that_was_turned_off_still_leads_back() {
    let Some(f) = fixture(&[("options.txt", "1")]) else {
        return;
    };
    let then = f.head();
    f.launcher.disable_history("p").unwrap();
    f.write("options.txt", "2");
    f.go(&then, &[Settings]).unwrap();
    assert_eq!(f.read("options.txt").as_deref(), Some("1"));
    assert_eq!(f.profile().git, None);
}

#[test]
fn the_world_and_the_settings_of_a_server_go_back_and_its_mods_stay() {
    let Some(f) = fixture(&[]) else { return };
    let mut profile = f.profile();
    profile.server = Some(ServerSetting::default());
    f.launcher.profiles().save(&profile).unwrap();
    let server = f.launcher.layout().server_dir("p");
    let write = |path: &str, text: &str| {
        let path = server.join(path);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, text).unwrap();
    };
    let read = |path: &str| fs::read_to_string(server.join(path)).unwrap();
    let files = [
        "my world/level.dat",
        "my world/region/r.0.0.mca",
        "server.properties",
        "ops.json",
        "mods/a.jar",
        "eula.txt",
        ".ferrite/server.json",
        "notes.txt",
    ];
    for file in files {
        write(file, "1");
    }
    let kind = HistoryKind::Server;
    let l = &f.launcher;
    let start = l.enable_history_of("p", kind, GitSetting::default(), None);
    let then = start.unwrap().commit.unwrap().hash;
    for file in files {
        write(file, "2");
    }
    let plan = l.plan_going_back(&f.profile(), kind, &then).unwrap();
    assert_eq!(names(&plan.parts), [&Settings, &world("my world"), &Other]);
    assert_eq!(
        told(&plan.parts[0].items),
        ["ops.json ~", "server.properties ~"]
    );
    let parts = [Mods, Settings, world("my world")];
    let went = l.go_back(&f.profile(), kind, &then, &parts).unwrap();
    assert_eq!(went.files, 4);
    let now: Vec<String> = files.iter().map(|f| read(f)).collect();
    assert_eq!(now, ["1", "1", "1", "1", "2", "2", "2", "2"]);
    let log = l.history_log(&f.profile(), kind, 0, 1).unwrap();
    assert_eq!(log[0].parts, [(Settings, 2), (world("my world"), 2)]);
    // The game's history is another one.
    assert_eq!(f.log().len(), 1);
}
