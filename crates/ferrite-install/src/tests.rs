use std::sync::{Arc, Mutex};

use ferrite_meta::rules::OsName;
use ferrite_net::download::bytes_sha1;
use ferrite_net::memory::MemoryTransport;
use serde_json::json;

use super::*;

struct World {
    transport: Arc<MemoryTransport>,
    endpoints: Endpoints,
}

fn world() -> World {
    let t = Arc::new(MemoryTransport::new());
    let client_jar = b"client-jar".to_vec();
    let lib = b"library".to_vec();
    let log = b"<xml/>".to_vec();
    let object = b"asset".to_vec();
    let object_hash = bytes_sha1(&object);
    let index = serde_json::to_vec(&json!({
        "objects": {"minecraft/lang/en_us.json": {"hash": object_hash, "size": object.len()}}
    }))
    .unwrap();
    let version = serde_json::to_vec(&json!({
        "id": "1.0",
        "type": "release",
        "mainClass": "net.minecraft.client.main.Main",
        "arguments": {"game": ["--username", "${auth_player_name}"], "jvm": ["-cp", "${classpath}"]},
        "assetIndex": {"id": "1", "sha1": bytes_sha1(&index), "size": index.len(), "url": "http://m/index.json"},
        "downloads": {"client": {"sha1": bytes_sha1(&client_jar), "size": client_jar.len(), "url": "http://m/client.jar"}},
        "javaVersion": {"component": "java-runtime-delta", "majorVersion": 21},
        "logging": {"client": {"argument": "-Dlog=${path}", "file": {"id": "log.xml", "sha1": bytes_sha1(&log), "size": log.len(), "url": "http://m/log.xml"}}},
        "libraries": [
            {"name": "a:b:1", "downloads": {"artifact": {"path": "a/b/1/b-1.jar", "sha1": bytes_sha1(&lib), "size": lib.len(), "url": "http://m/b.jar"}}},
            {"name": "a:mac-only:1", "rules": [{"action": "allow", "os": {"name": "osx"}}],
             "downloads": {"artifact": {"path": "a/m/1/m-1.jar", "url": "http://m/missing.jar"}}}
        ]
    }))
    .unwrap();
    let manifest = serde_json::to_vec(&json!({
        "latest": {"release": "1.0", "snapshot": "1.0"},
        "versions": [{"id": "1.0", "type": "release", "url": "http://m/1.0.json", "sha1": bytes_sha1(&version)}]
    }))
    .unwrap();
    t.route("http://m/manifest.json", 200, manifest);
    t.route("http://m/1.0.json", 200, version);
    t.route("http://m/client.jar", 200, client_jar);
    t.route("http://m/b.jar", 200, lib);
    t.route("http://m/log.xml", 200, log);
    t.route("http://m/index.json", 200, index);
    t.route(
        &format!("http://res/{}/{object_hash}", &object_hash[..2]),
        200,
        object,
    );
    World {
        transport: t,
        endpoints: Endpoints {
            manifest_url: "http://m/manifest.json".into(),
            assets_base_url: "http://res/".into(),
            libraries_base_url: "http://lib/".into(),
        },
    }
}

fn linux() -> Environment {
    Environment {
        os: OsName::Linux,
        arch: "x86_64".into(),
        os_version: String::new(),
        features: Default::default(),
    }
}

#[test]
fn installs_and_reinstalls_offline() {
    let w = world();
    let dir = tempfile::tempdir().unwrap();
    let layout = Layout::new(dir.path().join("root"));
    let game = dir.path().join("game");
    let installer = Installer::new(
        Client::new(w.transport.clone()),
        layout.clone(),
        w.endpoints.clone(),
        linux(),
    );

    let events = Mutex::new(Vec::new());
    let installed = installer
        .install("latest-release", &game, &CancelToken::new(), &|e| {
            events.lock().unwrap().push(e)
        })
        .unwrap();
    assert_eq!(installed.version.id, "1.0");
    assert_eq!(installed.java_major(), 21);
    assert_eq!(
        installed.classpath(),
        vec![layout.library("a/b/1/b-1.jar"), layout.version_jar("1.0")]
    );
    assert!(layout.version_jar("1.0").is_file());
    assert!(installed.logging_config.as_ref().unwrap().is_file());
    let events = events.into_inner().unwrap();
    assert!(events.contains(&InstallEvent::StageFinished(Stage::Natives)));
    assert!(!events.iter().any(|e| matches!(e, InstallEvent::Warning(_))));
    assert_eq!(w.transport.request_count("http://m/missing.jar"), 0);

    // Offline: a transport with no routes still reinstalls from disk.
    let offline = Installer::new(
        Client::new(Arc::new(MemoryTransport::new())),
        layout.clone(),
        w.endpoints.clone(),
        linux(),
    );
    let again = offline
        .install("1.0", &game, &CancelToken::new(), &|_| {})
        .unwrap();
    assert_eq!(again.classpath(), installed.classpath());
}

#[test]
fn unknown_version_fails() {
    let w = world();
    let dir = tempfile::tempdir().unwrap();
    let installer = Installer::new(
        Client::new(w.transport),
        Layout::new(dir.path()),
        w.endpoints,
        linux(),
    );
    let err = installer
        .install("9.9", dir.path(), &CancelToken::new(), &|_| {})
        .unwrap_err();
    assert!(matches!(
        err,
        InstallError::Versions(VersionsError::UnknownVersion(_))
    ));
}

#[test]
fn inheriting_version_gets_its_own_jar_copy() {
    let w = world();
    let dir = tempfile::tempdir().unwrap();
    let layout = Layout::new(dir.path().join("root"));
    let child = layout.version_json("loader-1.0");
    std::fs::create_dir_all(child.parent().unwrap()).unwrap();
    std::fs::write(
        &child,
        br#"{"id":"loader-1.0","inheritsFrom":"1.0","mainClass":"loader.Main"}"#,
    )
    .unwrap();
    let installer = Installer::new(
        Client::new(w.transport.clone()),
        layout.clone(),
        w.endpoints.clone(),
        linux(),
    );
    let installed = installer
        .install("loader-1.0", dir.path(), &CancelToken::new(), &|_| {})
        .unwrap();
    assert_eq!(installed.chain, ["loader-1.0", "1.0"]);
    assert_eq!(installed.client_jar, layout.version_jar("loader-1.0"));
    assert_eq!(
        std::fs::read(layout.version_jar("loader-1.0")).unwrap(),
        std::fs::read(layout.version_jar("1.0")).unwrap()
    );
    assert_eq!(
        installed.classpath().last(),
        Some(&layout.version_jar("loader-1.0"))
    );
}

#[test]
fn library_overrides_change_what_is_downloaded() {
    use ferrite_profile::library_override::{LibraryOverride, LibrarySource};
    let w = world();
    let new_lib = b"library 2".to_vec();
    w.transport
        .route("http://repo/a/b/2/b-2.jar", 200, new_lib.clone());
    w.transport.route(
        "http://repo/a/b/2/b-2.jar.sha1",
        200,
        format!("{}  b-2.jar\n", bytes_sha1(&new_lib)).into_bytes(),
    );
    let extra = b"extra".to_vec();
    w.transport
        .route("http://lib/x/extra/1/extra-1.jar", 200, extra);
    let dir = tempfile::tempdir().unwrap();
    let layout = Layout::new(dir.path().join("root"));
    // A local jar for a third override.
    let local = b"local jar".to_vec();
    let local_rel = "ferrite-local/aa/local.jar";
    std::fs::create_dir_all(layout.library("ferrite-local/aa")).unwrap();
    std::fs::write(layout.library(local_rel), &local).unwrap();

    let overrides = LibraryOverrides::new([
        LibraryOverride::replace(
            "a:b".parse().unwrap(),
            LibrarySource::maven("2", Some("http://repo/".into())),
        ),
        LibraryOverride::add("x:extra".parse().unwrap(), LibrarySource::maven("1", None)),
        LibraryOverride::add(
            "x:local".parse().unwrap(),
            LibrarySource::File {
                file: local_rel.into(),
                sha1: bytes_sha1(&local),
            },
        ),
        LibraryOverride::remove("a:not-there".parse().unwrap()),
    ]);
    let installer = Installer::new(
        Client::new(w.transport.clone()),
        layout.clone(),
        w.endpoints.clone(),
        linux(),
    )
    .library_overrides(overrides.clone());
    let events = Mutex::new(Vec::new());
    let installed = installer
        .install("1.0", &dir.path().join("game"), &CancelToken::new(), &|e| {
            events.lock().unwrap().push(e)
        })
        .unwrap();
    assert_eq!(
        installed.classpath(),
        vec![
            layout.library("a/b/2/b-2.jar"),
            layout.library("x/extra/1/extra-1.jar"),
            layout.library(local_rel),
            layout.version_jar("1.0"),
        ]
    );
    assert_eq!(
        std::fs::read(layout.library("a/b/2/b-2.jar")).unwrap(),
        new_lib
    );
    // The original library was not downloaded.
    assert_eq!(w.transport.request_count("http://m/b.jar"), 0);
    let events = events.into_inner().unwrap();
    assert!(events.contains(&InstallEvent::LibrariesChanged(vec![
        "a:b 1 -> 2 from http://repo/".into(),
        "x:extra added (1)".into(),
        "x:local added (local file local.jar)".into(),
    ])));
    let warnings: Vec<_> = events
        .iter()
        .filter_map(|e| match e {
            InstallEvent::Warning(w) => Some(w.as_str()),
            _ => None,
        })
        .collect();
    assert!(
        warnings.contains(
            &"library override \"a:not-there removed\" does nothing: 1.0 has no library a:not-there"
        ),
        "{warnings:?}"
    );
    // The repository publishes no checksum for the extra jar.
    assert!(
        warnings
            .iter()
            .any(|w| w.starts_with("no checksum for x/extra/1/extra-1.jar")),
        "{warnings:?}"
    );

    // A changed local jar stops the install.
    std::fs::write(layout.library(local_rel), b"changed").unwrap();
    let err = installer
        .install(
            "1.0",
            &dir.path().join("game"),
            &CancelToken::new(),
            &|_| {},
        )
        .unwrap_err();
    assert!(
        err.to_string().contains("has changed since it was added"),
        "{err}"
    );

    // Without verifying it is used as it is, as long as it is there.
    let installer = installer.verify_files(false);
    let install = || {
        installer.install(
            "1.0",
            &dir.path().join("game"),
            &CancelToken::new(),
            &|_| {},
        )
    };
    install().unwrap();
    std::fs::remove_file(layout.library(local_rel)).unwrap();
    assert!(install().is_err());
}

#[test]
fn files_are_taken_by_size_without_verifying() {
    let w = world();
    let dir = tempfile::tempdir().unwrap();
    let layout = Layout::new(dir.path().join("root"));
    let child = layout.version_json("loader-1.0");
    std::fs::create_dir_all(child.parent().unwrap()).unwrap();
    std::fs::write(
        &child,
        br#"{"id":"loader-1.0","inheritsFrom":"1.0","mainClass":"loader.Main"}"#,
    )
    .unwrap();
    let install = |verify: bool| {
        Installer::new(
            Client::new(w.transport.clone()),
            layout.clone(),
            w.endpoints.clone(),
            linux(),
        )
        .verify_files(verify)
        .install(
            "loader-1.0",
            &dir.path().join("game"),
            &CancelToken::new(),
            &|_| {},
        )
        .unwrap()
    };
    install(true);

    // The jar of the version, its copy for the loader, and a library.
    let files = [
        layout.version_jar("1.0"),
        layout.version_jar("loader-1.0"),
        layout.library("a/b/1/b-1.jar"),
    ];
    let good: Vec<_> = files.iter().map(|f| std::fs::read(f).unwrap()).collect();
    let damaged: Vec<_> = good.iter().map(|b| vec![b'#'; b.len()]).collect();
    let on_disk = || -> Vec<_> { files.iter().map(|f| std::fs::read(f).unwrap()).collect() };
    for (file, bytes) in files.iter().zip(&damaged) {
        std::fs::write(file, bytes).unwrap();
    }
    install(false);
    assert_eq!(on_disk(), damaged);
    install(true);
    assert_eq!(on_disk(), good);

    // A file of another size, or none, is replaced either way.
    std::fs::write(&files[0], b"#").unwrap();
    std::fs::write(&files[1], b"#").unwrap();
    std::fs::remove_file(&files[2]).unwrap();
    install(false);
    assert_eq!(on_disk(), good);
}

#[test]
fn sha1_files() {
    assert_eq!(
        parse_sha1(b"0123456789ABCDEF0123456789abcdef01234567  x.jar\n").as_deref(),
        Some("0123456789abcdef0123456789abcdef01234567")
    );
    assert_eq!(parse_sha1(b"<html>"), None);
}
