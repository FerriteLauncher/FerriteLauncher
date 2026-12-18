use std::fs::File;
use std::io::Write;
use std::sync::{Arc, Mutex};

use ferrite_download::bytes_sha1;
use ferrite_net::Client;
use ferrite_net::memory::MemoryTransport;
use serde_json::json;

use super::*;

fn zip_file(path: &Path, entries: &[(&str, Vec<u8>)]) {
    let mut zip = zip::ZipWriter::new(File::create(path).unwrap());
    let opts = zip::write::SimpleFileOptions::default();
    for (name, data) in entries {
        zip.start_file(*name, opts).unwrap();
        zip.write_all(data).unwrap();
    }
    zip.finish().unwrap();
}

fn tool_jar(dir: &Path) -> Vec<u8> {
    let p = dir.join("tool.jar");
    zip_file(
        &p,
        &[(
            "META-INF/MANIFEST.MF",
            b"Manifest-Version: 1.0\r\nMain-Class: test.Tool\r\n\r\n".to_vec(),
        )],
    );
    fs::read(p).unwrap()
}

/// A `java` that checks `--patch` exists and writes "patched" to `--out`,
/// and fails when asked to download mappings (as without network).
#[cfg(unix)]
fn fake_java(dir: &Path) -> PathBuf {
    use std::os::unix::fs::PermissionsExt;
    let path = dir.join("java");
    fs::write(
        &path,
        "#!/bin/sh\nwhile [ $# -gt 0 ]; do\n  case \"$1\" in\n    DOWNLOAD_MOJMAPS) echo no network; exit 7 ;;\n    --patch) cat \"$2\" >/dev/null || exit 9 ;;\n    --out) printf patched > \"$2\" ;;\n  esac\n  shift\ndone\necho processed\n",
    )
    .unwrap();
    fs::set_permissions(&path, fs::Permissions::from_mode(0o755)).unwrap();
    path
}

struct Fixture {
    _dir: tempfile::TempDir,
    installer: PathBuf,
    layout: Layout,
    vanilla: VanillaFiles,
    transport: Arc<MemoryTransport>,
}

const MAPPINGS: &[u8] = b"client mappings";
const MAPPINGS_URL: &str = "http://m/client.txt";
const MAPPINGS_PATH: &str = "test/mc/1.0/mc-1.0-mappings.txt";

fn fixture(version_id: &str) -> Fixture {
    let dir = tempfile::tempdir().unwrap();
    let dep = b"dependency".to_vec();
    let profile = json!({
        "spec": 1, "profile": "Test", "version": "loader-1.0", "minecraft": "1.0", "json": "/version.json",
        "data": {
            "PATCHED": {"client": "[test:loader:1.0:client]", "server": "[test:loader:1.0:server]"},
            "PATCHED_SHA": {"client": format!("'{}'", bytes_sha1(b"patched")), "server": "'x'"},
            "BINPATCH": {"client": "/data/client.lzma", "server": "/data/server.lzma"},
            "MOJMAPS": {"client": "[test:mc:1.0:mappings@txt]", "server": "[test:mc-server:1.0:mappings@txt]"}
        },
        "processors": [
            {"sides": ["server"], "jar": "test:server-only:1", "args": []},
            {"jar": "test:tool:1",
             "args": ["--task", "DOWNLOAD_MOJMAPS", "--version", "1.0", "--side", "{SIDE}", "--output", "{MOJMAPS}"]},
            {"jar": "test:tool:1", "classpath": ["test:dep:1"],
             "args": ["--in", "{MINECRAFT_JAR}", "--patch", "{BINPATCH}", "--out", "{PATCHED}", "--side", "{SIDE}"],
             "outputs": {"{PATCHED}": "{PATCHED_SHA}"}}
        ],
        "libraries": [
            {"name": "test:tool:1", "downloads": {"artifact": {"path": "test/tool/1/tool-1.jar", "url": ""}}},
            {"name": "test:dep:1", "downloads": {"artifact": {"path": "test/dep/1/dep-1.jar", "url": "http://m/dep.jar", "sha1": bytes_sha1(&dep), "size": dep.len()}}}
        ]
    });
    let version = json!({
        "id": version_id, "inheritsFrom": "1.0", "mainClass": "test.Boot",
        "libraries": [
            {"name": "test:loader:1.0:client", "downloads": {"artifact": {"path": "test/loader/1.0/loader-1.0-client.jar", "url": ""}}},
            {"name": "test:universal:1", "downloads": {"artifact": {"path": "test/universal/1/universal-1.jar", "url": "http://m/not-used.jar"}}}
        ]
    });
    let installer = dir.path().join("installer.jar");
    zip_file(
        &installer,
        &[
            (
                "install_profile.json",
                serde_json::to_vec(&profile).unwrap(),
            ),
            ("version.json", serde_json::to_vec(&version).unwrap()),
            ("data/client.lzma", b"patches".to_vec()),
            ("maven/test/tool/1/tool-1.jar", tool_jar(dir.path())),
            (
                "maven/test/universal/1/universal-1.jar",
                b"universal".to_vec(),
            ),
        ],
    );
    let layout = Layout::new(dir.path().join("root"));
    let minecraft_jar = layout.version_jar("1.0");
    fs::create_dir_all(minecraft_jar.parent().unwrap()).unwrap();
    fs::write(&minecraft_jar, b"vanilla").unwrap();
    let transport = Arc::new(MemoryTransport::new());
    transport.route("http://m/dep.jar", 200, dep);
    transport.route(MAPPINGS_URL, 200, MAPPINGS.to_vec());
    Fixture {
        _dir: dir,
        installer,
        layout,
        vanilla: VanillaFiles {
            client_jar: minecraft_jar,
            client_mappings: Some(Download {
                path: None,
                sha1: Some(bytes_sha1(MAPPINGS)),
                size: Some(MAPPINGS.len() as u64),
                url: MAPPINGS_URL.into(),
            }),
        },
        transport,
    }
}

#[cfg(unix)]
#[test]
fn installs_client_side() {
    let f = fixture("loader-1.0");
    let opened = LoaderInstaller::open(&f.installer).unwrap();
    assert_eq!(opened.id(), "loader-1.0");
    assert_eq!(opened.minecraft(), "1.0");
    let installer = LoaderInstaller::new(
        f.layout.clone(),
        Downloader::new(Client::new(f.transport.clone())),
    );
    let java = fake_java(f.layout.root().parent().unwrap());
    let events = Mutex::new(Vec::new());
    let id = installer
        .finish(&opened, &f.vanilla, &java, &CancelToken::new(), &|e| {
            events.lock().unwrap().push(e)
        })
        .unwrap();
    assert_eq!(id, "loader-1.0");
    assert!(f.layout.version_json("loader-1.0").is_file());
    assert_eq!(
        fs::read(f.layout.library("test/loader/1.0/loader-1.0-client.jar")).unwrap(),
        b"patched"
    );
    assert_eq!(
        fs::read(f.layout.library("test/universal/1/universal-1.jar")).unwrap(),
        b"universal"
    );
    assert!(f.layout.library("test/dep/1/dep-1.jar").is_file());
    assert!(!f.layout.temp_dir().join("loader-1.0").exists());
    let events = events.into_inner().unwrap();
    assert!(events.contains(&LoaderInstallEvent::Extracted(2)));
    assert!(
        events.contains(&LoaderInstallEvent::Processor(ProcessorEvent::Output(
            "processed".into()
        )))
    );
    // The game library with a URL is left to the normal install.
    assert_eq!(f.transport.request_count("http://m/not-used.jar"), 0);

    // Second run: already installed, nothing runs.
    let events = Mutex::new(Vec::new());
    installer
        .finish(&opened, &f.vanilla, &java, &CancelToken::new(), &|e| {
            events.lock().unwrap().push(e)
        })
        .unwrap();
    assert_eq!(
        events.into_inner().unwrap(),
        vec![LoaderInstallEvent::AlreadyInstalled]
    );
    assert_eq!(f.transport.request_count("http://m/dep.jar"), 1);
    // The mappings were downloaded by the launcher, once.
    assert_eq!(fs::read(f.layout.library(MAPPINGS_PATH)).unwrap(), MAPPINGS);
    assert_eq!(f.transport.request_count(MAPPINGS_URL), 1);

    // A produced file went missing: the install runs again, and the
    // mappings that are still valid are not downloaded again.
    let patched = f.layout.library("test/loader/1.0/loader-1.0-client.jar");
    fs::remove_file(&patched).unwrap();
    assert!(!installer.is_installed(&opened));
    let events = Mutex::new(Vec::new());
    installer
        .finish(&opened, &f.vanilla, &java, &CancelToken::new(), &|e| {
            events.lock().unwrap().push(e)
        })
        .unwrap();
    let events = events.into_inner().unwrap();
    assert!(events.iter().any(|e| matches!(
        e,
        LoaderInstallEvent::Processor(ProcessorEvent::Started { .. })
    )));
    assert_eq!(fs::read(&patched).unwrap(), b"patched");
    assert_eq!(f.transport.request_count(MAPPINGS_URL), 1);
}

#[cfg(unix)]
#[test]
fn runs_the_mappings_step_when_the_version_has_no_mappings_url() {
    let mut f = fixture("loader-1.0");
    f.vanilla.client_mappings = None;
    let opened = LoaderInstaller::open(&f.installer).unwrap();
    let installer = LoaderInstaller::new(
        f.layout.clone(),
        Downloader::new(Client::new(f.transport.clone())),
    );
    let java = fake_java(f.layout.root().parent().unwrap());
    let err = installer
        .finish(&opened, &f.vanilla, &java, &CancelToken::new(), &|_| {})
        .unwrap_err();
    assert!(matches!(err, LoaderInstallError::Processor(_)), "{err}");
    assert_eq!(f.transport.request_count(MAPPINGS_URL), 0);
    assert!(!f.layout.version_json("loader-1.0").exists());
}

#[cfg(unix)]
#[test]
fn reports_a_bad_mappings_download() {
    let mut f = fixture("loader-1.0");
    f.vanilla.client_mappings.as_mut().unwrap().sha1 = Some(bytes_sha1(b"other"));
    let opened = LoaderInstaller::open(&f.installer).unwrap();
    let installer = LoaderInstaller::new(
        f.layout.clone(),
        Downloader::new(Client::new(f.transport.clone())),
    );
    let java = fake_java(f.layout.root().parent().unwrap());
    let err = installer
        .finish(&opened, &f.vanilla, &java, &CancelToken::new(), &|_| {})
        .unwrap_err();
    assert!(matches!(err, LoaderInstallError::Mappings(_)), "{err}");
    assert!(!f.layout.version_json("loader-1.0").exists());
}

#[test]
fn rejects_inconsistent_installers() {
    let f = fixture("other-id");
    assert!(matches!(
        LoaderInstaller::open(&f.installer),
        Err(LoaderInstallError::Inconsistent(_))
    ));
}

#[cfg(unix)]
#[test]
fn a_failed_reinstall_leaves_no_launchable_version() {
    let mut f = fixture("loader-1.0");
    let opened = LoaderInstaller::open(&f.installer).unwrap();
    let installer = LoaderInstaller::new(
        f.layout.clone(),
        Downloader::new(Client::new(f.transport.clone())),
    );
    let java = fake_java(f.layout.root().parent().unwrap());
    installer
        .finish(&opened, &f.vanilla, &java, &CancelToken::new(), &|_| {})
        .unwrap();
    assert!(installer.is_installed(&opened));

    // A produced file is lost, and redoing the install fails part way.
    fs::remove_file(f.layout.library("test/loader/1.0/loader-1.0-client.jar")).unwrap();
    fs::remove_file(f.layout.library(MAPPINGS_PATH)).unwrap();
    f.vanilla.client_mappings = None;
    installer
        .finish(&opened, &f.vanilla, &java, &CancelToken::new(), &|_| {})
        .unwrap_err();
    assert!(!f.layout.version_json("loader-1.0").exists());
    assert!(!installer.is_installed(&opened));
}
