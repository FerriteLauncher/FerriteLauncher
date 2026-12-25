use std::collections::BTreeMap;
use std::io::Write;
use std::path::{Path, PathBuf};

use ferrite_meta::VersionJson;
use ferrite_mods::model::{Channel, InstalledMod, ModManifest, ModSource, ServerSupport, Target};
use ferrite_paths::Layout;

use super::eula;
use super::install;
use super::mods::{self, Basis};
use super::properties::{self, Properties};
use super::*;

fn jar(path: &Path, files: &[(&str, &str)]) {
    let file = fs::File::create(path).unwrap();
    let mut zip = zip::ZipWriter::new(file);
    for (name, body) in files {
        zip.start_file(*name, zip::write::SimpleFileOptions::default())
            .unwrap();
        zip.write_all(body.as_bytes()).unwrap();
    }
    zip.finish().unwrap();
}

fn fabric_jar(path: &Path, id: &str, env: Option<&str>) {
    let env = env
        .map(|e| format!(r#","environment":"{e}""#))
        .unwrap_or_default();
    jar(
        path,
        &[(
            "fabric.mod.json",
            &format!(r#"{{"schemaVersion":1,"id":"{id}","version":"1.0"{env}}}"#),
        )],
    );
}

fn recorded(id: &str, file: &str, server: Option<ServerSupport>) -> InstalledMod {
    InstalledMod {
        source: ModSource::Modrinth,
        project_id: id.into(),
        slug: None,
        title: format!("Mod {id}"),
        version_id: "v".into(),
        version_number: "1".into(),
        channel: Channel::Release,
        file_name: file.into(),
        sha1: None,
        target: Target::new("1.21.1", ModLoader::Fabric),
        explicit: true,
        requires: Vec::new(),
        needs: Vec::new(),
        icon_url: None,
        server,
        installed_at: 0,
        published: None,
        unfit: false,
        pack: None,
        off: false,
        extra: BTreeMap::new(),
    }
}

#[test]
fn record_round_trips_and_tells_whether_it_fits() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = ServerDir::new(tmp.path().join("srv"));
    assert_eq!(dir.record().unwrap(), None);
    let mut r = ServerRecord::new("1.21.1", install::vanilla_launch(), 21);
    r.loader = Some(InstalledLoader {
        kind: ModLoader::Fabric,
        version: "0.16.10".into(),
    });
    dir.save_record(&r).unwrap();
    assert_eq!(dir.record().unwrap(), Some(r.clone()));
    assert_eq!(r.label(), "1.21.1 with Fabric 0.16.10");
    assert!(r.fits("1.21.1", Some((ModLoader::Fabric, None))));
    assert!(r.fits("1.21.1", Some((ModLoader::Fabric, Some("0.16.10")))));
    assert!(!r.fits("1.21.1", Some((ModLoader::Fabric, Some("0.16.9")))));
    assert!(!r.fits("1.21.1", Some((ModLoader::NeoForge, None))));
    assert!(!r.fits("1.21.1", None));
    assert!(!r.fits("1.20.1", Some((ModLoader::Fabric, None))));
    fs::write(
        dir.record_path(),
        r#"{"schema":9,"minecraft":"x","launch":{"kind":"jar","jar":"a"},"java_major":8}"#,
    )
    .unwrap();
    assert!(matches!(
        dir.record(),
        Err(ServerError::UnsupportedSchema(9))
    ));
    dir.delete().unwrap();
    assert!(!dir.path().exists());
    dir.delete().unwrap();
}

#[test]
fn commands_for_each_kind_of_server() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = ServerDir::new(tmp.path());
    let java = Path::new("/usr/bin/java");
    let opts = StartOptions {
        max_memory_mb: Some(2048),
        jvm_args: vec!["-XX:+UseG1GC".into()],
    };
    let r = ServerRecord::new("1.21.1", install::vanilla_launch(), 21);
    let spec = command(&dir, &r, java, &opts);
    assert_eq!(spec.program, java);
    assert_eq!(spec.working_dir, tmp.path());
    assert_eq!(
        spec.args,
        ["-Xmx2048M", "-XX:+UseG1GC", "-jar", "server.jar", "nogui"]
    );

    let launch = Launch::Classpath {
        main_class: install::FABRIC_SERVER_MAIN.into(),
        classpath: vec![PathBuf::from("/l/a.jar"), PathBuf::from("/l/b.jar")],
        jvm_args: vec!["-Dfabric.gameJarPath=/s/server.jar".into()],
    };
    let r = ServerRecord::new("1.21.1", launch, 21);
    let spec = command(&dir, &r, java, &StartOptions::default());
    let sep = if cfg!(windows) { ";" } else { ":" };
    assert_eq!(
        spec.args,
        [
            "-Dfabric.gameJarPath=/s/server.jar".to_owned(),
            "-cp".into(),
            format!("/l/a.jar{sep}/l/b.jar"),
            install::FABRIC_SERVER_MAIN.into(),
            "nogui".into()
        ]
    );

    let file = install::neoforge_args_file("21.1.77");
    let r = ServerRecord::new("1.21.1", Launch::ArgsFile { file: file.clone() }, 21);
    let spec = command(&dir, &r, java, &StartOptions::default());
    assert_eq!(spec.args, [format!("@{file}"), "nogui".into()]);
    fs::write(tmp.path().join(install::USER_JVM_ARGS), "# -Xmx4G\n").unwrap();
    let spec = command(&dir, &r, java, &StartOptions::default());
    assert_eq!(
        spec.args,
        [
            "@user_jvm_args.txt".to_owned(),
            format!("@{file}"),
            "nogui".into()
        ]
    );
}

#[test]
fn eula_is_only_accepted_by_accept() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = ServerDir::new(tmp.path());
    assert!(!eula::accepted(&dir).unwrap());
    // What the server writes on its first start.
    fs::write(
        tmp.path().join(eula::EULA_FILE),
        "#By changing the setting below to TRUE you are indicating your agreement to our EULA (https://aka.ms/MinecraftEULA).\n#Sun Dec 21 14:00:00 JST 2026\neula=false\n",
    )
    .unwrap();
    assert!(!eula::accepted(&dir).unwrap());
    eula::accept(&dir).unwrap();
    assert!(eula::accepted(&dir).unwrap());
    let text = fs::read_to_string(tmp.path().join(eula::EULA_FILE)).unwrap();
    assert!(text.starts_with("#By changing"));
    assert!(text.ends_with("\neula=true\n"));
    assert_eq!(text.matches("eula=").count(), 1);

    let fresh = ServerDir::new(tmp.path().join("new"));
    eula::accept(&fresh).unwrap();
    assert!(eula::accepted(&fresh).unwrap());
}

#[test]
fn properties_keep_other_lines() {
    let mut p = Properties::parse(
        "#Minecraft server properties\nmotd=A Minecraft Server\nserver-port=25565\npvp=true\n",
    );
    assert_eq!(p.port(), 25565);
    assert_eq!(
        p.get(properties::MOTD).as_deref(),
        Some("A Minecraft Server")
    );
    p.set(properties::PORT, "25570");
    p.set(properties::MOTD, "ゆこの=サーバー");
    p.set(properties::MAX_PLAYERS, "5");
    assert_eq!(
        p.to_text(),
        "#Minecraft server properties\nmotd=ゆこの\\=サーバー\nserver-port=25570\npvp=true\nmax-players=5\n"
    );
    assert_eq!(p.port(), 25570);
    assert_eq!(p.get(properties::MOTD).as_deref(), Some("ゆこの=サーバー"));
    let p = Properties::parse("motd=\\u00e9t\\u00e9\n");
    assert_eq!(p.get("motd").as_deref(), Some("été"));
    assert_eq!(Properties::default().port(), properties::DEFAULT_PORT);

    let tmp = tempfile::tempdir().unwrap();
    let dir = ServerDir::new(tmp.path());
    let mut p = Properties::load(&dir).unwrap();
    p.set(properties::PORT, "25599");
    p.save(&dir).unwrap();
    assert_eq!(Properties::load(&dir).unwrap().port(), 25599);
}

/// A profile `mods` folder with every kind of mod.
fn profile_mods(dir: &Path) -> (ModManifest, Vec<String>) {
    fs::create_dir_all(dir).unwrap();
    fabric_jar(&dir.join("sodium.jar"), "sodium", Some("client"));
    jar(
        &dir.join("lithium.jar"),
        &[(
            "fabric.mod.json",
            r#"{"schemaVersion":1,"id":"lithium","version":"1","environment":"*","depends":{"fabric-api":"*","fabricloader":">=0.15"}}"#,
        )],
    );
    fabric_jar(&dir.join("zoomify.jar"), "zoomify", Some("client"));
    fabric_jar(&dir.join("api.jar"), "fabric-api", None);
    fabric_jar(&dir.join("hand.jar"), "hand", None);
    jar(
        &dir.join("neo.jar"),
        &[(
            "META-INF/neoforge.mods.toml",
            "modLoader=\"javafml\"\nloaderVersion=\"[4,)\"\n[[mods]]\nmodId=\"neo\"\nversion=\"1\"\n",
        )],
    );
    let lithium = recorded("L", "lithium.jar", None);
    let mut api = recorded("API", "api.jar", Some(ServerSupport::Required));
    api.explicit = false;
    let manifest = ModManifest {
        mods: vec![
            // The source says client only, and so does the jar.
            recorded("S", "sodium.jar", Some(ServerSupport::Unsupported)),
            lithium,
            // No word from the source: the jar decides.
            recorded("Z", "zoomify.jar", None),
            api,
        ],
        ..ModManifest::default()
    };
    (manifest, vec!["hand.jar".into(), "neo.jar".into()])
}

#[test]
fn shared_mods_follow_sources_jars_and_the_user() {
    let tmp = tempfile::tempdir().unwrap();
    let client = tmp.path().join("mods");
    let (manifest, untracked) = profile_mods(&client);
    let setting = ServerSetting::default();
    let shared = mods::shared_mods(&client, &manifest, &untracked, ModLoader::Fabric, &setting);
    let view: Vec<_> = shared
        .iter()
        .map(|m| (m.key.as_str(), m.runs_on_server, m.basis, m.included))
        .collect();
    assert_eq!(
        view,
        [
            ("modrinth:S", Some(false), Basis::Source, false),
            ("modrinth:L", Some(true), Basis::Jar, true),
            ("modrinth:Z", Some(false), Basis::Jar, false),
            ("modrinth:API", Some(true), Basis::Source, true),
            ("file:hand.jar", Some(true), Basis::Jar, true),
            // A NeoForge jar says nothing for a Fabric profile.
            ("file:neo.jar", None, Basis::Unknown, true),
        ]
    );
    assert!(shared.iter().all(|m| m.needs_left_out.is_empty()));

    let mut setting = ServerSetting::default();
    setting.set_included("modrinth:API", Some(true), false);
    setting.set_included("modrinth:Z", Some(false), true);
    let shared = mods::shared_mods(&client, &manifest, &untracked, ModLoader::Fabric, &setting);
    let lithium = &shared[1];
    assert_eq!(lithium.needs_left_out, ["Mod API"]);
    assert!(!shared[3].included);
    assert!(shared[2].included);
}

#[test]
fn sync_copies_shared_jars_and_only_removes_its_own() {
    let tmp = tempfile::tempdir().unwrap();
    let client = tmp.path().join("mods");
    let (manifest, untracked) = profile_mods(&client);
    let dir = ServerDir::new(tmp.path().join("srv"));
    let mut record = ServerRecord::new("1.21.1", install::vanilla_launch(), 21);
    // A server-only mod, and a jar put there by hand that has the name
    // of a profile mod.
    fs::create_dir_all(dir.mods_dir()).unwrap();
    fs::write(dir.mods_dir().join("server-only.jar"), "x").unwrap();
    fs::write(dir.mods_dir().join("hand.jar"), "someone else's").unwrap();

    let setting = ServerSetting::default();
    let shared = mods::shared_mods(&client, &manifest, &untracked, ModLoader::Fabric, &setting);
    let report = mods::sync(&dir, &client, &shared, &mut record).unwrap();
    assert_eq!(report.copied, ["lithium.jar", "api.jar", "neo.jar"]);
    assert_eq!(report.conflicts, ["hand.jar"]);
    assert!(report.removed.is_empty());
    assert_eq!(record.synced, ["api.jar", "lithium.jar", "neo.jar"]);
    assert!(!dir.mods_dir().join("sodium.jar").exists());
    assert_eq!(
        fs::read(dir.mods_dir().join("lithium.jar")).unwrap(),
        fs::read(client.join("lithium.jar")).unwrap()
    );

    // Nothing changed: nothing is copied.
    let report = mods::sync(&dir, &client, &shared, &mut record).unwrap();
    assert!(!report.changed());
    assert_eq!(report.unchanged, 3);

    // The user leaves Lithium out; the profile's copy of neo.jar changes.
    let mut setting = ServerSetting::default();
    setting.set_included("modrinth:L", Some(true), false);
    fs::write(client.join("neo.jar"), "new build").unwrap();
    let shared = mods::shared_mods(&client, &manifest, &untracked, ModLoader::Fabric, &setting);
    let report = mods::sync(&dir, &client, &shared, &mut record).unwrap();
    assert_eq!(report.copied, ["neo.jar"]);
    assert_eq!(report.removed, ["lithium.jar"]);
    assert!(!dir.mods_dir().join("lithium.jar").exists());
    assert_eq!(
        fs::read_to_string(dir.mods_dir().join("neo.jar")).unwrap(),
        "new build"
    );
    assert_eq!(
        fs::read_to_string(dir.mods_dir().join("server-only.jar")).unwrap(),
        "x"
    );
    assert_eq!(
        fs::read_to_string(dir.mods_dir().join("hand.jar")).unwrap(),
        "someone else's"
    );

    // A shared file gone from the profile keeps its server copy.
    fs::remove_file(client.join("api.jar")).unwrap();
    let report = mods::sync(&dir, &client, &shared, &mut record).unwrap();
    assert_eq!(report.missing, ["api.jar"]);
    assert!(dir.mods_dir().join("api.jar").exists());
    assert!(mods::is_synced(&record, "api.jar"));
}

const VERSION: &str = r#"{"id":"1.21.1","type":"release","mainClass":"net.minecraft.client.main.Main",
  "javaVersion":{"component":"java-runtime-delta","majorVersion":21},
  "downloads":{"client":{"sha1":"aa","size":1,"url":"https://x/client.jar"},
               "server":{"sha1":"59353fb40c36d304f2035d51e7d6e6baa98dc05c","size":51627615,"url":"https://piston-data.mojang.com/v1/objects/59353fb40c36d304f2035d51e7d6e6baa98dc05c/server.jar"}},
  "libraries":[]}"#;

const FABRIC_SERVER: &str = r#"{"id":"fabric-loader-0.16.10-1.21.1","inheritsFrom":"1.21.1",
  "type":"release","mainClass":"net.fabricmc.loader.impl.launch.knot.KnotServer",
  "arguments":{"game":[]},
  "libraries":[
    {"name":"org.ow2.asm:asm:9.7.1","url":"https://maven.fabricmc.net/","sha1":"f0ed132a49244b042cd0e15702ab9f2ce3cc8436","size":126093},
    {"name":"net.fabricmc:fabric-loader:0.16.10","url":"https://maven.fabricmc.net/"}
  ]}"#;

#[test]
fn plans_vanilla_and_fabric_servers() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = ServerDir::new(tmp.path().join("srv"));
    let version = VersionJson::from_slice(VERSION.as_bytes()).unwrap();
    let task = install::vanilla_task(&version, &dir).unwrap();
    assert_eq!(task.dest, dir.path().join("server.jar"));
    assert_eq!(task.size, Some(51627615));
    assert!(task.url.ends_with("/server.jar"));
    let mut old = version.clone();
    old.downloads.remove("server");
    assert!(matches!(
        install::vanilla_task(&old, &dir),
        Err(ServerError::NoServerDownload(_))
    ));

    let fabric = VersionJson::from_slice(FABRIC_SERVER.as_bytes()).unwrap();
    install::check_fabric_profile(&fabric, "1.21.1").unwrap();
    assert!(install::check_fabric_profile(&fabric, "1.20.1").is_err());
    let layout = Layout::new(tmp.path().join("root"));
    let env = ferrite_meta::rules::Environment::current();
    let (launch, tasks) = install::fabric_plan(&fabric, &layout, &env, &dir).unwrap();
    assert_eq!(tasks.len(), 2);
    assert_eq!(
        tasks[0].url,
        "https://maven.fabricmc.net/org/ow2/asm/asm/9.7.1/asm-9.7.1.jar"
    );
    assert_eq!(
        tasks[0].sha1.as_deref(),
        Some("f0ed132a49244b042cd0e15702ab9f2ce3cc8436")
    );
    let Launch::Classpath {
        main_class,
        classpath,
        jvm_args,
    } = &launch
    else {
        panic!("classpath launch expected")
    };
    assert_eq!(main_class, install::FABRIC_SERVER_MAIN);
    assert_eq!(
        classpath[0],
        layout.library("org/ow2/asm/asm/9.7.1/asm-9.7.1.jar")
    );
    assert_eq!(
        jvm_args,
        &[format!(
            "-Dfabric.gameJarPath={}",
            dir.path().join("server.jar").display()
        )]
    );
    assert_eq!(install::library_paths(&launch).len(), 2);
}

#[test]
fn neoforge_server_starts_from_its_args_file() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = ServerDir::new(tmp.path());
    assert!(matches!(
        install::neoforge_launch(&dir, "21.1.77"),
        Err(ServerError::NoArgsFile(_))
    ));
    let file = install::neoforge_args_file("21.1.77");
    let path = ferrite_paths::join_relative(tmp.path(), &file);
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(
        &path,
        "-p libs cpw.mods.bootstraplauncher.BootstrapLauncher",
    )
    .unwrap();
    assert_eq!(
        install::neoforge_launch(&dir, "21.1.77").unwrap(),
        Launch::ArgsFile { file }
    );
    let args = install::neoforge_installer_args(Path::new("/i/neoforge-installer.jar"), &dir);
    assert_eq!(args[0], "-jar");
    assert_eq!(args[2], "--installServer");
    assert_eq!(args[3], tmp.path().display().to_string());
}

#[cfg(unix)]
#[test]
fn a_symlinked_server_directory_is_refused() {
    let tmp = tempfile::tempdir().unwrap();
    std::os::unix::fs::symlink(tmp.path(), tmp.path().join("link")).unwrap();
    let dir = ServerDir::new(tmp.path().join("link"));
    assert!(matches!(dir.create(), Err(ServerError::Symlink { .. })));
    assert!(matches!(dir.delete(), Err(ServerError::Symlink { .. })));
}
