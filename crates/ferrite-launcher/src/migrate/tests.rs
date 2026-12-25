use std::sync::Arc;

use ferrite_migrate::launchers::look_in;
use ferrite_mods::model::{Channel, ModSource};
use ferrite_net::Client;
use ferrite_net::memory::MemoryTransport;
use serde_json::json;
use tempfile::TempDir;

use super::*;
use crate::LauncherConfig;

const SODIUM_SHA1: &str = "b9742036ed8a6811f53b899e19fc630a395b7e4c";

fn write(root: &Path, path: &str, text: &str) {
    let path = root.join(path);
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, text).unwrap();
}

/// An instance of Prism with a loader, two mods, a world and a sign-in.
fn prism(root: &Path, loader: &str, version: &str) {
    write(root, "prismlauncher.cfg", "[General]\nMaxMemAlloc=5000\n");
    let one = root.join("instances/One");
    write(
        &one,
        "instance.cfg",
        "[General]\nname=My pack\nJavaPath=/x\nOverrideJavaLocation=true\nlastLaunchTime=1735689600000\ntotalTimePlayed=7200\n",
    );
    let pack = json!({"components": [
        {"uid": "net.minecraft", "version": "1.21.1"}, {"uid": loader, "version": version}]});
    write(&one, "mmc-pack.json", &pack.to_string());
    write(&one, "minecraft/mods/sodium.jar", "sodium jar");
    write(&one, "minecraft/mods/own.jar", "own jar");
    write(&one, "minecraft/mods/off.jar.disabled", "off");
    let noted = "filename = 'off.jar.disabled'\nname = 'Off'\n[update.modrinth]\nmod-id = 'OFF'\nversion = 'o1'\n";
    write(&one, "minecraft/mods/.index/off.pw.toml", noted);
    write(
        &one,
        "minecraft/mods/.index/sodium.pw.toml",
        &format!(
            "filename = 'sodium.jar'\nname = 'Sodium'\nx-prismlauncher-release-type = 'beta'\n\
             [download]\nhash = '{SODIUM_SHA1}'\n[update.modrinth]\nmod-id = 'AANobbMI'\nversion = 'old'\n"
        ),
    );
    write(&one, "minecraft/resourcepacks/faithful.zip", "pack");
    write(&one, "minecraft/saves/World/level.dat", "level");
    write(&one, "minecraft/options.txt", "fov:1");
    write(
        &one,
        "minecraft/config/essential/microsoft_accounts.json",
        "SECRET",
    );
    write(&one, "minecraft/logs/latest.log", "log");
}

struct Setup {
    _dir: TempDir,
    prism: PathBuf,
    transport: Arc<MemoryTransport>,
    launcher: Launcher,
    instance: Instance,
}

fn setup(loader: &str, version: &str) -> Setup {
    let dir = TempDir::new().unwrap();
    let root = dir.path().join("prism");
    prism(&root, loader, version);
    let transport = Arc::new(MemoryTransport::new());
    let launcher = Launcher::with_client(
        LauncherConfig::new(dir.path().join("ferrite")),
        Client::new(transport.clone()),
    );
    let instance = look_in(&root).unwrap().instances.remove(0);
    Setup {
        _dir: dir,
        prism: root,
        transport,
        launcher,
        instance,
    }
}

const FABRIC: &str = "net.fabricmc.fabric-loader";

fn everything_in(dir: &Path) -> Vec<(PathBuf, Option<Vec<u8>>)> {
    let mut out = Vec::new();
    for e in fs::read_dir(dir).into_iter().flatten().flatten() {
        let path = e.path();
        if path.is_dir() {
            out.extend(everything_in(&path));
            out.push((path, None));
        } else {
            out.push((path.clone(), fs::read(path).ok()));
        }
    }
    out.sort();
    out
}

#[test]
fn an_instance_becomes_a_profile_without_the_network() {
    let s = setup(FABRIC, "0.16.9");
    let before = everything_in(&s.prism);
    let choice = MigrateChoice::for_instance(&s.instance);
    let cancel = CancelToken::new();
    let plan = s
        .launcher
        .plan_migration(&s.instance, &choice, &cancel)
        .unwrap();
    assert!(plan.has_space());
    assert!(!plan.leaves_mods());
    let left: Vec<String> = plan
        .left_out()
        .map(|l| l.path.to_string_lossy().replace('\\', "/"))
        .collect();
    assert_eq!(
        left,
        [
            "config/essential/microsoft_accounts.json",
            "logs",
            "mods/.index"
        ]
    );
    assert!(!s.launcher.layout().instances_dir().exists());

    let events = std::sync::Mutex::new(Vec::new());
    let done = s
        .launcher
        .migrate(&s.instance, &choice, &cancel, &|e| {
            events.lock().unwrap().push(e)
        })
        .unwrap();
    assert_eq!(events.lock().unwrap()[0], MigrateEvent::Looking);
    let p = &done.profile;
    assert_eq!((&*p.name, &*p.id), ("My pack", "my-pack"));
    assert_eq!(p.version, "1.21.1");
    assert_eq!(p.loader_label(), "Fabric 0.16.9");
    assert_eq!(p.max_memory_mb, Some(5000));
    assert_eq!(p.last_played, Some(1_735_689_600));
    assert_eq!((p.play_time.before, p.play_time.games), (7200, 0));
    assert_eq!(done.play_time_lost, None);
    assert_eq!(done.files, 6);
    assert_eq!(done.recorded, 2);

    let game = s.launcher.game_dir_of(p).unwrap();
    assert_eq!(
        fs::read(game.join("saves/World/level.dat")).unwrap(),
        b"level"
    );
    assert!(game.join("mods/off.jar.disabled").is_file());
    assert!(!game.join("logs").exists());
    assert!(
        !game
            .join("config/essential/microsoft_accounts.json")
            .exists()
    );
    let mods = s.launcher.mods(p).unwrap();
    let manifest = mods.manifest().unwrap();
    assert_eq!(manifest.mods.len(), 2);
    let off = manifest.get(ModSource::Modrinth, "OFF").unwrap();
    assert!(off.off && off.file_name == "off.jar");
    let sodium = manifest.get(ModSource::Modrinth, "AANobbMI").unwrap();
    assert!(!sodium.off);
    assert_eq!(sodium.title, "Sodium");
    assert_eq!(sodium.source, ModSource::Modrinth);
    assert_eq!(sodium.version_id, "old");
    assert_eq!(sodium.channel, Channel::Beta);
    assert_eq!(mods.untracked_files().unwrap(), ["own.jar"]);

    // Nothing of Prism's is different, and nothing is left of the copying.
    assert_eq!(everything_in(&s.prism), before);
    let instances = fs::read_dir(s.launcher.layout().instances_dir()).unwrap();
    assert_eq!(instances.count(), 1);
    assert!(s.transport.requests().is_empty());

    // The same once more.
    let already = s
        .launcher
        .moved_already(std::slice::from_ref(&s.instance))
        .unwrap();
    assert_eq!(already.len(), 1);
    assert_eq!(already[0].len(), 1);
    assert_eq!(already[0][0].name, "My pack");
    let again = s
        .launcher
        .migrate(&s.instance, &choice, &cancel, &|_| {})
        .unwrap();
    assert_eq!(again.profile.name, "My pack (2)");
    let mut named = choice.clone();
    named.name = Some("my PACK".into());
    let taken = s.launcher.plan_migration(&s.instance, &named, &cancel);
    assert!(matches!(
        taken,
        Err(LauncherError::Profiles(ProfilesError::NameTaken(_)))
    ));
}

#[test]
fn play_time_for_profiles_that_were_copied_before() {
    let mut s = setup(FABRIC, "0.16.9");
    let choice = MigrateChoice::for_instance(&s.instance);
    // As a Ferrite left it that did not know of the time.
    let played = s.instance.played.take();
    let cancel = CancelToken::new();
    let done = s.launcher.migrate(&s.instance, &choice, &cancel, &|_| {});
    let profile = done.unwrap().profile;
    assert!(!profile.play_time.is_some());
    assert!(
        s.launcher
            .take_over_play_time(&s.instance)
            .unwrap()
            .is_empty()
    );

    s.instance.played = played;
    let times = |profiles: Vec<Profile>| -> Vec<(String, u64)> {
        let time = |p: &Profile| (p.id.clone(), p.play_time.seconds);
        profiles.iter().map(time).collect()
    };
    let take = |i: &Instance| times(s.launcher.take_over_play_time(i).unwrap());
    assert!(lacks_play_time(&s.instance, &profile));
    assert_eq!(take(&s.instance), [("my-pack".to_owned(), 7200)]);
    assert_eq!(take(&s.instance), []);
    // Played on in the other launcher.
    let mut later = s.instance.clone();
    later.played = Some(7300);
    assert_eq!(take(&later), [("my-pack".to_owned(), 7300)]);
    // An instance that is another one.
    later.key = "Two".into();
    later.played = Some(9000);
    assert_eq!(take(&later), []);
}

#[test]
fn a_loader_that_is_not_supported() {
    let s = setup("net.minecraftforge", "52.0.1");
    let cancel = CancelToken::new();
    let mut choice = MigrateChoice::for_instance(&s.instance);
    assert_eq!(choice.mods, ModsChoice::Without);
    let plan = s
        .launcher
        .plan_migration(&s.instance, &choice, &cancel)
        .unwrap();
    assert!(plan.leaves_mods());
    assert_eq!(plan.profile.loader, None);
    let done = s
        .launcher
        .migrate(&s.instance, &choice, &cancel, &|_| {})
        .unwrap();
    let game = s.launcher.game_dir_of(&done.profile).unwrap();
    assert!(game.join("saves/World/level.dat").is_file());
    assert!(!game.join("mods").exists());
    assert!(!game.join("config").exists());

    for mods in [ModsChoice::Keep, ModsChoice::WithFabric] {
        choice.mods = mods;
        let error = s
            .launcher
            .plan_migration(&s.instance, &choice, &cancel)
            .unwrap_err();
        assert_eq!(
            error.to_string(),
            "Ferrite does not support Forge 52.0.1, which \"My pack\" uses"
        );
    }
}

#[test]
fn fabric_in_the_place_of_quilt() {
    let s = setup("org.quiltmc.quilt-loader", "0.27.0");
    let choice = MigrateChoice::for_instance(&s.instance);
    assert_eq!(choice.mods, ModsChoice::WithFabric);
    let plan = s
        .launcher
        .plan_migration(&s.instance, &choice, &CancelToken::new())
        .unwrap();
    let loader = plan.profile.loader.clone().unwrap();
    assert_eq!((loader.kind, loader.version), (ModLoader::Fabric, None));
    assert!(plan.parts.contains(&Part::Mods));
}

#[test]
fn choices() {
    let mut s = setup(FABRIC, "0.16.9");
    let cancel = CancelToken::new();
    let mut choice = MigrateChoice::for_instance(&s.instance);
    choice.parts = [Part::Settings].into();
    choice.name = Some(" Only settings ".into());
    choice.minecraft = Some("1.21.4".into());
    let plan = s
        .launcher
        .plan_migration(&s.instance, &choice, &cancel)
        .unwrap();
    assert_eq!(plan.profile.name, "Only settings");
    assert_eq!(plan.profile.version, "1.21.4");
    assert_eq!(plan.entries().len(), 1);
    assert_eq!(plan.needed, 4096);
    let mut more = choice.clone();
    more.parts.insert(Part::Worlds);
    let plan = s.launcher.replan_migration(&plan, &more, &cancel).unwrap();
    assert_eq!(plan.needed, 4 * 4096, "with the two folders");

    // Which version it is has to be known.
    s.instance.minecraft = None;
    choice.minecraft = None;
    let error = s
        .launcher
        .plan_migration(&s.instance, &choice, &cancel)
        .unwrap_err();
    assert!(matches!(
        error,
        LauncherError::Migrate(MigrateError::NoVersion(_))
    ));
}

#[test]
fn settings_that_do_not_fit_are_no_reason_to_fail() {
    let mut s = setup(FABRIC, "0.16.9");
    s.instance.name = format!("a\u{7}{}", "é".repeat(80));
    s.instance.java.max_memory_mb = Some(64);
    s.instance.java.min_memory_mb = Some(9000);
    s.instance.resolution = Some((0, 5));
    s.instance.group = Some("x".repeat(500));
    let choice = MigrateChoice::for_instance(&s.instance);
    let done = s
        .launcher
        .migrate(&s.instance, &choice, &CancelToken::new(), &|_| {})
        .unwrap();
    assert_eq!(done.profile.name.chars().count(), MAX_NAME_LEN);
    assert_eq!(done.profile.max_memory_mb, Some(MEMORY_RANGE_MB.0));
    assert_eq!(done.profile.min_memory_mb, None);
    assert_eq!(done.profile.resolution, None);
    assert_eq!(done.profile.group, None);
}

#[test]
fn nothing_is_left_when_it_is_cancelled() {
    let s = setup(FABRIC, "0.16.9");
    let cancel = CancelToken::new();
    let choice = MigrateChoice::for_instance(&s.instance);
    let result = s.launcher.migrate(&s.instance, &choice, &cancel, &|e| {
        if matches!(e, MigrateEvent::Copying(p) if p.files == 2) {
            cancel.cancel();
        }
    });
    assert!(matches!(
        result,
        Err(LauncherError::Migrate(MigrateError::Copy(
            CopyError::Cancelled
        )))
    ));
    assert!(s.launcher.profiles().list().unwrap().profiles.is_empty());
    assert_eq!(everything_in(&s.launcher.layout().instances_dir()), []);
}

#[test]
fn asks_the_sources_afterwards() {
    let s = setup(FABRIC, "0.16.9");
    let choice = MigrateChoice::for_instance(&s.instance);
    let done = s
        .launcher
        .migrate(&s.instance, &choice, &CancelToken::new(), &|_| {})
        .unwrap();

    // Not reachable: what was there stays.
    let known = s.launcher.recognise(&done.profile).unwrap();
    assert_eq!(known.known, 2);
    assert!(known.unknown.is_empty());
    assert_eq!(known.notes.len(), 1);

    let version = |id: &str, project: &str, sha1: &str, file: &str| {
        json!({"id": id, "project_id": project, "name": id, "version_number": "9", "version_type": "release",
            "game_versions": ["1.21.1"], "loaders": ["fabric"], "date_published": "2025-01-01T00:00:00Z",
            "dependencies": [], "files": [{"url": "https://cdn.modrinth.com/x", "filename": file, "primary": true,
                "size": 1, "hashes": {"sha1": sha1, "sha512": "00"}}]})
    };
    let own = ferrite_net::download::bytes_sha1(b"own jar");
    let answer = json!({
        SODIUM_SHA1: version("old", "AANobbMI", SODIUM_SHA1, "sodium-real.jar"),
        &own: version("v2", "OWN", &own, "own-real.jar"),
    });
    s.transport.route(
        "https://api.modrinth.com/v2/version_files",
        200,
        answer.to_string(),
    );
    let project = |id: &str, slug: &str| json!({"id": id, "slug": slug, "title": slug, "project_type": "mod"});
    s.transport.route(
        "https://api.modrinth.com/v2/projects?ids=%5B%22AANobbMI%22%2C%22OWN%22%5D",
        200,
        json!([project("AANobbMI", "sodium"), project("OWN", "own")]).to_string(),
    );
    let known = s.launcher.recognise(&done.profile).unwrap();
    assert_eq!(known.notes, [] as [String; 0]);
    assert_eq!(known.known, 3);
    assert_eq!(known.unknown, ["faithful.zip"]);
    let manifest = s.launcher.mods(&done.profile).unwrap().manifest().unwrap();
    let own = manifest.get(ModSource::Modrinth, "OWN").unwrap();
    // The name it has here, not the one at the source.
    assert_eq!(own.file_name, "own.jar");
    let sodium = manifest.get(ModSource::Modrinth, "AANobbMI").unwrap();
    assert_eq!(sodium.slug.as_deref(), Some("sodium"));
}
