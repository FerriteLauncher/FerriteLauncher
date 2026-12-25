//! Made-up folders of each launcher, with the names and formats that the
//! real ones have.

use std::fs;
use std::path::{Path, PathBuf};

use ferrite_mods::model::{Channel, ModSource};
use tempfile::TempDir;

use super::*;

const FIXTURES: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/fixtures");

fn write(root: &Path, path: &str, text: &str) {
    let path = root.join(path);
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, text).unwrap();
}

fn places(home: &Path) -> Places {
    Places {
        home: home.to_owned(),
        data: home.join("data"),
        local_data: home.join("local"),
        documents: vec![home.join("Documents")],
        told: Vec::new(),
    }
}

fn names(install: &Install) -> Vec<&str> {
    install.instances.iter().map(|i| i.name.as_str()).collect()
}

/// Every file below `root` with its content and time.
fn state(root: &Path) -> Vec<(PathBuf, Vec<u8>, std::time::SystemTime)> {
    let mut out = Vec::new();
    let mut open = vec![root.to_owned()];
    while let Some(dir) = open.pop() {
        for e in fs::read_dir(dir).unwrap().flatten() {
            if e.path().is_dir() {
                open.push(e.path());
            } else {
                let time = e.metadata().unwrap().modified().unwrap();
                out.push((e.path(), fs::read(e.path()).unwrap(), time));
            }
        }
    }
    out.sort();
    out
}

fn official(root: &Path) {
    write(
        root,
        "launcher_profiles.json",
        r#"{
          "authenticationDatabase": {"x": {"accessToken": "SECRET"}},
          "clientToken": "SECRET",
          "profiles": {
            "a": {"name": "", "type": "latest-release", "lastVersionId": "latest-release",
                  "lastUsed": "2024-03-04T05:06:07.123Z", "created": "1970-01-01T00:00:00.000Z"},
            "b": {"name": "With Fabric", "type": "custom", "gameDir": "/games/fabric",
                  "lastVersionId": "fabric-loader-0.16.9-1.21.1", "lastUsed": "2025-01-01T00:00:00.000Z",
                  "javaArgs": "-Xmx4G -XX:+UseZGC -javaagent:x.jar", "javaDir": "C:\\java\\javaw.exe",
                  "resolution": {"width": 1280, "height": 720}},
            "c": {"name": 5}
          },
          "settings": {}, "version": 3
        }"#,
    );
    write(
        root,
        "launcher_profiles_microsoft_store.json",
        r#"{"profiles": {
            "a": {"type": "latest-release", "lastVersionId": "latest-release", "lastUsed": "1970-01-01T00:00:00.000Z"},
            "d": {"type": "latest-snapshot", "lastVersionId": "latest-snapshot", "lastUsed": "1970-01-01T00:00:00.000Z"}
        }}"#,
    );
}

#[test]
fn official_installations() {
    let dir = TempDir::new().unwrap();
    let root = dir.path().join(".minecraft");
    official(&root);
    let install = read(Kind::Official, &root).unwrap();
    // The one used last comes first.
    assert_eq!(
        names(&install),
        ["With Fabric", "Latest release", "Latest snapshot"]
    );
    assert_eq!(install.unreadable.len(), 1);
    assert_eq!(install.unreadable[0].0, "c");

    let fabric = &install.instances[0];
    // On Windows such a folder is on the drive of the launcher.
    assert_eq!(fabric.game_dir, root.join(Path::new("/games/fabric")));
    assert_eq!(fabric.minecraft.as_deref(), Some("1.21.1"));
    assert_eq!(fabric.loader.as_ref().unwrap().to_string(), "Fabric 0.16.9");
    assert_eq!(fabric.java.max_memory_mb, Some(4096));
    assert_eq!(fabric.java.kept, ["-XX:+UseZGC"]);
    assert_eq!(fabric.resolution, Some((1280, 720)));
    assert_eq!(fabric.last_played, Some(1_735_689_600));
    assert_eq!(
        fabric.not_taken,
        [
            NotTaken::Java("C:\\java\\javaw.exe".into()),
            NotTaken::Arguments(vec!["-javaagent:x.jar".into()]),
        ]
    );

    let latest = &install.instances[1];
    assert_eq!(latest.minecraft.as_deref(), Some("latest-release"));
    assert_eq!(latest.game_dir, root);
    // From the file in which it was used last.
    assert_eq!(latest.last_played, Some(1_709_528_767));
    assert_eq!(install.instances[2].last_played, None);
}

const PACK: &str = r#"{"formatVersion": 1, "components": [
    {"uid": "org.lwjgl3", "version": "3.3.3", "dependencyOnly": true},
    {"uid": "net.minecraft", "version": "1.21.1", "important": true},
    {"uid": "net.fabricmc.intermediary", "version": "1.21.1", "dependencyOnly": true},
    {"uid": "net.fabricmc.fabric-loader", "version": "0.16.9"},
    {"uid": "custom.agent", "cachedName": "My patch"},
    {"uid": "net.minecraftforge", "version": "1", "disabled": true}
]}"#;

fn prism(root: &Path) {
    write(
        root,
        "prismlauncher.cfg",
        "[General]\nInstanceDir=instances\nMaxMemAlloc=5000\nMinMemAlloc=700\nJvmArgs=-XX:+UseZGC\nMSAClientIDOverride=SECRET\n",
    );
    write(root, "accounts.json", "SECRET");
    write(
        root,
        "instances/Fabulous/instance.cfg",
        "[General]\nConfigVersion=1.3\nInstanceType=OneSix\nname=\\x3086\\x3046\\x3053 pack\n\
         OverrideMemory=true\nMaxMemAlloc=8192\nMinMemAlloc=1024\nOverrideJavaLocation=true\n\
         JavaPath=/usr/bin/java\nOverrideCommands=true\nPreLaunchCommand=rm x\nlastLaunchTime=1735689600123\ntotalTimePlayed=5400\nlastTimePlayed=60\n\
         OverrideWindow=true\nMinecraftWinWidth=1000\nMinecraftWinHeight=600\n",
    );
    write(root, "instances/Fabulous/mmc-pack.json", PACK);
    write(root, "instances/Fabulous/minecraft/options.txt", "x");
    write(
        root,
        "instances/Fabulous/minecraft/mods/.index/sodium.pw.toml",
        "filename = 'sodium.jar.disabled'\nname = 'Sodium'\nside = 'client'\n\
         x-prismlauncher-release-type = 'beta'\nx-prismlauncher-version-number = 'mc1.21.1-0.6.0'\n\
         [download]\nhash = 'B9742036ED8A6811F53B899E19FC630A395B7E4C'\nhash-format = 'sha1'\nmode = 'url'\nurl = 'https://x'\n\
         [update.modrinth]\nmod-id = 'AANobbMI'\nversion = 'u1OEbNKx'\n",
    );
    write(
        root,
        "instances/Fabulous/minecraft/mods/.index/jei.pw.toml",
        "filename = 'jei.jar'\nname = 'JEI'\n[download]\nhash = 'ab'\n[update.curseforge]\nproject-id = 238222\nfile-id = 5846880\n",
    );
    write(root, "instances/Broken/instance.cfg", "name=x\n");
    write(root, "instances/.tmp/x", "");
    write(
        root,
        "instances/instgroups.json",
        r#"{"formatVersion": "1", "groups": {"Friends": {"hidden": false, "instances": ["Fabulous"]}}}"#,
    );
}

#[test]
fn prism_instances() {
    let dir = TempDir::new().unwrap();
    prism(dir.path());
    let install = read(Kind::Prism, dir.path()).unwrap();
    assert_eq!(install.kind, Kind::Prism);
    assert_eq!(names(&install), ["ゆうこ pack"]);
    assert_eq!(install.unreadable.len(), 1);
    assert_eq!(install.unreadable[0].0, "Broken");

    let i = &install.instances[0];
    assert_eq!(i.key, "Fabulous");
    assert_eq!(i.group.as_deref(), Some("Friends"));
    assert!(i.game_dir.ends_with("Fabulous/minecraft"));
    assert_eq!(i.minecraft.as_deref(), Some("1.21.1"));
    assert_eq!(i.loader.as_ref().unwrap().to_string(), "Fabric 0.16.9");
    assert_eq!(i.java.max_memory_mb, Some(8192));
    assert_eq!(i.java.min_memory_mb, Some(1024));
    // Not set for the instance, so the launcher's counts.
    assert_eq!(i.java.kept, ["-XX:+UseZGC"]);
    assert_eq!(i.resolution, Some((1000, 600)));
    assert_eq!(i.last_played, Some(1_735_689_600));
    assert_eq!(i.played, Some(5400));
    assert_eq!(
        i.not_taken,
        [
            NotTaken::Components(vec!["My patch".into()]),
            NotTaken::Java("/usr/bin/java".into()),
            NotTaken::Commands,
        ]
    );
    let jei = &i.origins[0];
    assert_eq!(jei.source, ModSource::CurseForge);
    assert_eq!((&*jei.project_id, &*jei.version_id), ("238222", "5846880"));
    assert_eq!(jei.hash, None);
    let sodium = &i.origins[1];
    assert_eq!(sodium.file_name, "sodium.jar");
    assert_eq!(sodium.source, ModSource::Modrinth);
    assert_eq!(sodium.channel, Channel::Beta);
    assert_eq!(sodium.version.as_deref(), Some("mc1.21.1-0.6.0"));
    assert_eq!(
        sodium.hash,
        Some(Hash::Sha1(
            "b9742036ed8a6811f53b899e19fc630a395b7e4c".into()
        ))
    );
}

#[test]
fn multimc_instances() {
    let dir = TempDir::new().unwrap();
    let root = dir.path();
    write(root, "multimc.cfg", "InstanceDir=my\nMaxMemAlloc=3000\n");
    write(
        root,
        "my/A/instance.cfg",
        "name=A=B\nJvmArgs=-Xss1M\ntotalTimePlayed=-30\n",
    );
    write(
        root,
        "my/A/mmc-pack.json",
        r#"{"components": [{"uid": "net.minecraft", "version": "1.12.2"}, {"uid": "net.minecraftforge", "version": "14.23.5.2859"}]}"#,
    );
    write(root, "my/A/minecraft/x", "");
    write(root, "my/A/.minecraft/x", "");
    let install = read(Kind::MultiMc, root).unwrap();
    assert_eq!(install.kind, Kind::MultiMc);
    let i = &install.instances[0];
    assert_eq!(i.name, "A=B");
    assert_eq!(i.played, None);
    assert!(i.game_dir.ends_with("A/.minecraft"));
    assert_eq!(i.java.max_memory_mb, Some(3000));
    // Its own arguments are switched off.
    assert!(i.java.kept.is_empty());
    let loader = i.loader.as_ref().unwrap();
    assert_eq!(loader.to_string(), "Forge 14.23.5.2859");
    assert_eq!(loader.kind, None);
}

fn curseforge(root: &Path, name: &str, loader: &str) {
    write(
        root,
        &format!("Instances/{name}/minecraftinstance.json"),
        &format!(
            r#"{{"baseModLoader": {{"name": "{loader}", "minecraftVersion": "1.21.1", "type": 6}},
              "isUnlocked": true, "javaArgsOverride": null, "lastPlayed": "2025-01-01T09:00:00+09:00",
              "playedCount": 3, "timePlayed": 5400999,
              "allocatedMemory": 6000, "isMemoryOverride": true, "gameVersion": "1.21.1", "name": "{name}",
              "installedAddons": [
                {{"addonID": 238222, "name": "JEI", "fileNameOnDisk": "jei.jar.disabled",
                  "installedFile": {{"id": 5846880, "displayName": "jei 19", "fileName": "jei.jar", "releaseType": 2,
                    "hashes": [{{"type": 2, "value": "0123456789abcdef0123456789abcdef"}},
                               {{"type": 1, "value": "b9742036ed8a6811f53b899e19fc630a395b7e4c"}}]}}}},
                {{"addonID": "strange"}}
              ]}}"#
        ),
    );
}

#[test]
fn curseforge_profiles() {
    let dir = TempDir::new().unwrap();
    let root = dir.path().join("curseforge/minecraft");
    curseforge(&root, "Neo", "neoforge-21.1.77");
    curseforge(&root, "Fab", "fabric-0.16.9-1.21.1");
    curseforge(&root, "Old", "forge-52.0.1");
    write(&root, "Instances/Bad/minecraftinstance.json", "{");
    let install = read(Kind::CurseForge, &root).unwrap();
    assert_eq!(names(&install), ["Fab", "Neo", "Old"]);
    assert_eq!(install.unreadable[0].0, "Bad");
    let loaders: Vec<_> = install
        .instances
        .iter()
        .map(|i| i.loader.as_ref().unwrap())
        .collect();
    assert_eq!(loaders[0].to_string(), "Fabric 0.16.9");
    assert_eq!(loaders[1].to_string(), "NeoForge 21.1.77");
    assert!(loaders[1].kind.is_some());
    assert_eq!(loaders[2].kind, None);
    let i = &install.instances[0];
    assert_eq!(i.java.max_memory_mb, Some(6000));
    assert_eq!(i.last_played, Some(1_735_689_600));
    assert_eq!(i.played, Some(5400));
    assert_eq!(i.origins.len(), 1);
    let jei = &i.origins[0];
    assert_eq!(jei.file_name, "jei.jar");
    assert_eq!(jei.channel, Channel::Beta);
    assert!(matches!(&jei.hash, Some(Hash::Sha1(h)) if h.starts_with("b974")));
}

#[test]
fn curseforge_on_another_disk() {
    let dir = TempDir::new().unwrap();
    let moved = dir.path().join("other/disk/minecraft");
    curseforge(&moved, "Fab", "fabric-0.16.9-1.21.1");
    let text = serde_json::json!({"minecraft": {"root": moved, "x": ["/nowhere"]}});
    write(
        dir.path(),
        "data/CurseForge/settings.json",
        &text.to_string(),
    );
    let found = find(&places(dir.path()));
    assert_eq!(found.len(), 1);
    assert_eq!(found[0].root, moved);
}

#[test]
fn modrinth_instances() {
    let dir = TempDir::new().unwrap();
    for name in ["app.db", "app.db-wal"] {
        let from = Path::new(FIXTURES).join("modrinth").join(name);
        fs::copy(from, dir.path().join(name)).unwrap();
    }
    let install = read(Kind::Modrinth, dir.path()).unwrap();
    assert_eq!(install.unreadable, []);
    assert_eq!(names(&install), ["Old forge", "Sodium and co"]);
    let i = &install.instances[1];
    assert_eq!(i.game_dir, dir.path().join("profiles/Sodium & co"));
    assert_eq!(i.minecraft.as_deref(), Some("1.21.1"));
    assert_eq!(i.loader.as_ref().unwrap().to_string(), "Fabric 0.16.9");
    assert_eq!(i.group.as_deref(), Some("Survival"));
    assert_eq!(i.java.max_memory_mb, Some(6144));
    assert_eq!(i.played, Some(7200));
    assert_eq!(install.instances[0].played, None);
    assert_eq!(i.origins.len(), 1);
    assert_eq!(i.origins[0].file_name, "sodium.jar");
    assert_eq!(i.origins[0].project_id, "AANobbMI");
    assert!(i.origins[0].hash.is_some());
    assert_eq!(install.instances[0].loader.as_ref().unwrap().kind, None);

    // SQLite itself would have made or changed files here.
    let mut files: Vec<_> = fs::read_dir(dir.path())
        .unwrap()
        .map(|e| e.unwrap().file_name())
        .collect();
    files.sort();
    assert_eq!(files, ["app.db", "app.db-wal"]);

    fs::write(dir.path().join("app.db"), "nonsense").unwrap();
    let install = read(Kind::Modrinth, dir.path()).unwrap();
    assert!(install.instances.is_empty());
    assert_eq!(install.unreadable.len(), 1);
}

#[test]
fn atlauncher_instances() {
    let dir = TempDir::new().unwrap();
    let root = dir.path();
    write(
        root,
        "configs/ATLauncher.json",
        r#"{"maximumMemory": 5120}"#,
    );
    write(
        root,
        "instances/MyPack/instance.json",
        r#"{"id": "1.21.1", "type": "release", "mainClass": "x", "launcher": {
            "name": "My Pack", "loaderVersion": {"version": "0.16.9", "rawVersion": "x", "type": "Fabric"},
            "javaArguments": "-XX:+UseZGC", "wrapperCommand": "", "enableCommands": true,
            "lastPlayed": "2025-01-01T00:00:00.000Z",
            "mods": [
              {"name": "Sodium", "version": "0.6", "file": "sodium.jar", "type": "mods", "disabled": true,
               "modrinthProject": {"id": "AANobbMI"},
               "modrinthVersion": {"id": "u1OEbNKx", "project_id": "AANobbMI", "version_number": "0.6.0",
                 "version_type": "beta",
                 "files": [{"filename": "sodium.jar", "hashes": {"sha1": "b9742036ed8a6811f53b899e19fc630a395b7e4c"}}]}},
              {"name": "JEI", "file": "jei.jar", "curseForgeProjectId": 238222, "curseForgeFileId": 5846880,
               "curseForgeFile": {"releaseType": 3, "hashes": [{"algo": 1, "value": "b9742036ed8a6811f53b899e19fc630a395b7e4c"}]}},
              {"name": "By hand", "file": "own.jar"}
            ]}}"#,
    );
    let install = read(Kind::AtLauncher, root).unwrap();
    assert_eq!(names(&install), ["My Pack"]);
    let i = &install.instances[0];
    assert_eq!(i.minecraft.as_deref(), Some("1.21.1"));
    assert_eq!(i.loader.as_ref().unwrap().to_string(), "Fabric 0.16.9");
    assert_eq!(i.java.max_memory_mb, Some(5120));
    assert_eq!(i.not_taken, []);
    assert_eq!(i.origins.len(), 2);
    assert_eq!(i.origins[0].version.as_deref(), Some("0.6.0"));
    assert_eq!(i.origins[0].channel, Channel::Beta);
    assert_eq!(i.origins[1].source, ModSource::CurseForge);
    assert_eq!(i.origins[1].channel, Channel::Alpha);
    assert!(i.origins.iter().all(|o| o.hash.is_some()));
    assert!(read(Kind::GdLauncher, root).is_none());
}

#[test]
fn gdlauncher_instances() {
    let dir = TempDir::new().unwrap();
    let root = dir.path();
    let text = r#"{"_version": "1", "name": "Neo", "seconds_played": 5, "last_played": "2025-01-01T00:00:00Z",
        "game_configuration": {
          "version": {"release": "1.21.1", "modloaders": [{"type": "Neoforge", "version": "21.1.77"}]},
          "global_java_args": true, "extra_java_args": "-Dx=y", "memory": {"min_mb": 1024, "max_mb": 7000},
          "game_resolution": "custom:1920x1080", "java_override": {"Path": "/j"}},
        "pre_launch_hook": "echo", "mods": []}"#;
    write(root, "data/instances/neo/instance.json", text);
    let install = read(Kind::GdLauncher, root).unwrap();
    let i = &install.instances[0];
    assert!(i.game_dir.ends_with("neo/instance"));
    assert_eq!(i.loader.as_ref().unwrap().to_string(), "NeoForge 21.1.77");
    assert_eq!(i.java.min_memory_mb, Some(1024));
    assert_eq!(i.java.max_memory_mb, Some(7000));
    assert_eq!(i.resolution, Some((1920, 1080)));
    assert_eq!(i.played, Some(5));
    assert!(i.not_taken.contains(&NotTaken::Java("/j".into())));
    assert!(i.not_taken.contains(&NotTaken::Commands));
    assert!(read(Kind::AtLauncher, &root.join("data")).is_none());

    // With its data moved elsewhere.
    let moved = dir.path().join("moved");
    write(&moved, "instances/neo/instance.json", text);
    write(root, "app/runtime_path_override", moved.to_str().unwrap());
    let install = read(Kind::GdLauncher, &root.join("app")).unwrap();
    assert!(install.instances[0].game_dir.starts_with(&moved));
}

#[test]
fn finds_all_and_changes_nothing() {
    let dir = TempDir::new().unwrap();
    let home = dir.path();
    official(&home.join("data/.minecraft"));
    prism(&home.join("data/PrismLauncher"));
    curseforge(
        &home.join("Documents/curseforge/minecraft"),
        "Fab",
        "fabric-0.16.9-1.21.1",
    );
    write(home, "data/ATLauncher/configs/ATLauncher.json", "{}");
    let before = state(home);
    let found = find(&places(home));
    let kinds: Vec<Kind> = found.iter().map(|i| i.kind).collect();
    assert_eq!(kinds, [Kind::Official, Kind::Prism, Kind::CurseForge]);
    let all = format!("{found:?}");
    assert!(!all.contains("SECRET"));
    assert_eq!(state(home), before);
}

#[test]
fn a_folder_chosen_by_hand() {
    let dir = TempDir::new().unwrap();
    let root = dir.path().join("PrismLauncher");
    prism(&root);
    write(&root, "instances/Other/instance.cfg", "name=Other\n");
    write(&root, "instances/Other/mmc-pack.json", PACK);
    write(&root, "instances/Other/minecraft/options.txt", "");
    let look = |path: &str| look_in(&root.join(path)).unwrap();
    // The launcher, its program's folder, and that of the instances.
    assert_eq!(names(&look("")).len(), 2);
    assert_eq!(names(&look("prismlauncher.cfg")).len(), 2);
    assert_eq!(names(&look("instances")).len(), 2);
    // One instance, or what is in it.
    for path in ["instances/Other", "instances/Other/minecraft"] {
        let install = look(path);
        assert_eq!(names(&install), ["Other"], "{path}");
        assert_eq!(install.kind, Kind::Prism);
    }

    // A launcher that is not known.
    write(dir.path(), "Old/pack/.minecraft/options.txt", "");
    write(dir.path(), "Old/pack/.minecraft/config/fml.toml", "");
    let install = look_in(&dir.path().join("Old/pack")).unwrap();
    assert_eq!(install.kind, Kind::Folder);
    assert_eq!(names(&install), ["pack"]);
    assert_eq!(install.instances[0].minecraft, None);
    assert_eq!(install.instances[0].loader.as_ref().unwrap().name, "Forge");

    assert!(matches!(
        look_in(&dir.path().join("Old")),
        Err(FindError::Unknown(_))
    ));
    assert!(matches!(
        look_in(&dir.path().join("none")),
        Err(FindError::Io { .. })
    ));
}

#[test]
fn times() {
    let count_of = |text| count(serde_json::from_str(text).ok().as_ref());
    for odd in ["-5", "0", "0.5", "\"60\"", "null"] {
        assert_eq!(count_of(odd), None, "{odd}");
    }
    assert_eq!(count_of("61.9"), Some(61));
    assert_eq!(seconds_of_text("1970-01-01T00:00:00.000Z"), None);
    assert_eq!(seconds_of_text("2024-02-29T12:00:00Z"), Some(1_709_208_000));
    assert_eq!(
        seconds_of_text("2024-02-29T12:00:00.5-0130"),
        Some(1_709_213_400)
    );
    assert_eq!(seconds_of_text("yesterday"), None);
    assert_eq!(seconds_of_text("２０２４-02-29T12:00:00Z"), None);
    assert_eq!(seconds(-5), None);
}

#[test]
fn pandora_instances() {
    let dir = TempDir::new().unwrap();
    let root = dir.path().join("data/PandoraLauncher");
    write(&root, "accounts.json", "SECRET");
    write(
        &root,
        "config.json",
        r#"{"proxy": {"username": "SECRET"}, "memory": {"enabled": true, "min": 512, "max": 5000},
            "jvm_flags": {"enabled": true, "flags": "-XX:+UseZGC"}}"#,
    );
    write(
        &root,
        "instances/Neo/info_v1.json",
        r#"{"minecraft_version": "1.21.1", "loader": "neoforge", "preferred_loader_version": "21.1.77",
            "preferred_account": "SECRET", "group": "Tech", "sandbox": true,
            "memory": {"enabled": true, "min": 1024, "max": 8192},
            "jvm_flags": {"enabled": true, "flags": "-Xss2M"},
            "jvm_binary": {"enabled": true, "path": "/j"},
            "wrapper_command": {"enabled": false, "flags": "x"},
            "linux_wrapper": {"use_gamemode": true},
            "system_libraries": {"override_glfw": true, "glfw": "Auto"}}"#,
    );
    write(
        &root,
        "instances/Neo/stats_v1.json",
        r#"{"total_playtime_secs": 7200, "session_count": 3, "last_played_unix_ms": 1735689600000}"#,
    );
    // As it is while a game runs.
    write(&root, "instances/Neo/.minecraft/mods/copy.jar", "");
    write(&root, "instances/Neo/original_mods/pack.mrpack", "");
    let plain = r#"{"minecraft_version": "1.21.4", "loader": "Vanilla",
        "memory": {"enabled": false, "min": 1, "max": 2}, "group": 5}"#;
    write(&root, "instances/Plain/info_v1.json", plain);
    write(&root, "instances/__QUICKPLAY__/info_v1.json", plain);
    write(&root, "instances/Broken/info_v1.json", "{");
    fs::create_dir_all(root.join("instances/not one")).unwrap();

    let before = state(dir.path());
    let install = find(&places(dir.path())).remove(0);
    assert_eq!(install.kind, Kind::Pandora);
    assert_eq!(names(&install), ["Neo", "Plain", "Quickplay"]);
    assert_eq!(install.unreadable.len(), 1);
    let i = &install.instances[0];
    assert!(i.game_dir.ends_with("Neo/.minecraft"));
    assert!(i.mods_dir.as_ref().unwrap().ends_with("original_mods"));
    assert_eq!(i.minecraft.as_deref(), Some("1.21.1"));
    assert_eq!(i.loader.as_ref().unwrap().to_string(), "NeoForge 21.1.77");
    assert_eq!(i.group.as_deref(), Some("Tech"));
    assert_eq!(i.java.min_memory_mb, Some(1024));
    assert_eq!(i.java.max_memory_mb, Some(8192));
    assert_eq!(i.java.kept, ["-XX:+UseZGC", "-Xss2M"]);
    assert_eq!(i.last_played, Some(1_735_689_600));
    assert_eq!(i.played, Some(7200));
    let left = [
        NotTaken::Java("/j".into()),
        NotTaken::Commands,
        NotTaken::Components(vec!["GLFW".into()]),
        NotTaken::Sandbox,
    ];
    assert_eq!(i.not_taken, left);
    let plain = &install.instances[1];
    assert_eq!((&plain.loader, &plain.mods_dir), (&None, &None));
    assert_eq!(plain.java.max_memory_mb, Some(5000));
    assert_eq!((plain.played, plain.last_played), (None, None));
    assert!(!format!("{install:?}").contains("SECRET"));

    // The folder beside the portable program, and one instance, which still
    // knows the folder of its launcher.
    assert_eq!(names(&look_in(&dir.path().join("data")).unwrap()).len(), 3);
    let one = look_in(&root.join("instances/Neo")).unwrap();
    assert_eq!(names(&one), ["Neo"]);
    assert!(one.instances[0].own.contains(&root));
    assert_eq!(one.instances[0].java.kept.len(), 2);
    assert_eq!(state(dir.path()), before);
}

#[test]
fn pandoras_store_of_files() {
    use super::pandora::{Store, Switched};
    let dir = TempDir::new().unwrap();
    let root = dir.path();
    let sha1 = "ab".repeat(20);
    let entry = |id: u32, name: &str| {
        let mut data = id.to_le_bytes().to_vec();
        data.extend([0xab; 20]);
        data.push(1);
        data.extend((name.len() as u16).to_le_bytes());
        data.extend(name.as_bytes());
        let mut out = vec![0; 4];
        out.extend((data.len() as u32).to_le_bytes());
        out.extend(data);
        out
    };
    let mut names = [entry(5, "a mod.jar"), entry(6, "b.zip")].concat();
    // It was ended while it wrote.
    names.extend(&entry(7, "c.jar")[..20]);
    fs::create_dir_all(root.join("contentmeta")).unwrap();
    fs::write(root.join("contentmeta/cached_curseforge_info.dat"), names).unwrap();
    write(root, &format!("contentlibrary/ab/{sha1}.jar"), "jar");

    let game_dir = root.join("instances/x/.minecraft");
    let store = Store::of(&Instance::new(Kind::Pandora, "x", "x", game_dir));
    let file = store.by_number(5).unwrap();
    assert_eq!((&*file.name, &file.sha1), ("a mod.jar", &sha1));
    assert_eq!(store.by_number(6).unwrap().name, "b.zip");
    assert_eq!(store.by_number(7), None);
    assert!(store.file(&sha1.to_uppercase(), "a mod.jar").is_some());
    assert_eq!(store.file(&sha1, "b.zip"), None);
    assert_eq!(store.file("../../x", "x"), None);
    let alone = Store::of(&Instance::new(Kind::Pandora, "x", "x", root.join("y")));
    assert_eq!(alone.by_number(5), None);

    write(
        root,
        ".My pack.aux.json",
        r#"{"applied_overrides": {"filename_to_hash": {}}, "disabled_children": {
            "disabled_ids": ["sodium"], "disabled_names": [], "disabled_filenames": ["mods/x.jar"],
            "enabled_ids": [], "enabled_names": ["Zoom"], "enabled_filenames": []}}"#,
    );
    let s = Switched::read(root, "My pack ", "pack.mrpack");
    assert!(!s.is_on(false, &["sodium"], &[], "mods/s.jar"));
    assert!(!s.is_on(false, &["x"], &[], "mods/x.jar"));
    assert!(s.is_on(false, &["y"], &["Zoom"], "mods/y.jar"));
    assert!(s.is_on(true, &["zoom"], &["Zoom"], "mods/z.jar"));
    assert!(!s.is_on(true, &["y"], &[], "mods/y.jar"));
    assert_eq!(Switched::read(root, "a/b", ""), Switched::default());
}
