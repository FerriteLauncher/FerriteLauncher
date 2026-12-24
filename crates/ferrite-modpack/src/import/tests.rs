use std::io::Write;
use std::sync::Arc;
use std::time::Duration;

use ferrite_mods::model::ModSource;
use ferrite_net::Client;
use ferrite_net::memory::MemoryTransport;
use serde_json::json;

use super::*;

const MR: &str = "https://mr.test/v2";
const CF: &str = "https://cf.test";

struct Env {
    t: Arc<MemoryTransport>,
    modrinth: Modrinth,
    curseforge: CurseForge,
    downloader: Downloader,
    dir: tempfile::TempDir,
}

impl Env {
    fn new() -> Self {
        let t = Arc::new(MemoryTransport::new());
        let client = Client::new(t.clone());
        Self {
            modrinth: Modrinth::with_url(client.clone(), MR),
            curseforge: CurseForge::with_url(client.clone(), CF, Some("k".into())),
            downloader: Downloader::new(client)
                .retries(0)
                .retry_delay(Duration::ZERO),
            t,
            dir: tempfile::tempdir().unwrap(),
        }
    }

    fn sources(&self) -> Sources<'_> {
        Sources {
            modrinth: &self.modrinth,
            curseforge: &self.curseforge,
        }
    }

    fn serve(&self, url: &str, body: &[u8]) {
        self.t.route(url, 200, body.to_vec());
    }

    fn zip(&self, name: &str, entries: &[(&str, &[u8])]) -> PathBuf {
        let path = self.dir.path().join(name);
        let mut z = zip::ZipWriter::new(fs::File::create(&path).unwrap());
        let opts = zip::write::SimpleFileOptions::default();
        for (name, body) in entries {
            if name.ends_with('/') {
                z.add_directory(*name, opts).unwrap();
            } else {
                z.start_file(*name, opts).unwrap();
                z.write_all(body).unwrap();
            }
        }
        z.finish().unwrap();
        path
    }

    fn game(&self) -> PathBuf {
        self.dir.path().join("game")
    }

    fn plan(&self, pack: &Path, options: &ImportOptions) -> Result<ImportPlan, ImportError> {
        let mut a = PackArchive::open(pack)?;
        plan(&mut a, &self.sources(), options, &Limits::default())
    }

    fn import(&self, pack: &Path, plan: &ImportPlan) -> Result<PackRecord, ImportError> {
        let mut a = PackArchive::open(pack).unwrap();
        apply(
            &mut a,
            plan,
            &self.game(),
            &self.downloader,
            &Limits::default(),
            &CancelToken::new(),
            &|_| {},
        )
    }
}

fn sha1(b: &[u8]) -> String {
    ferrite_net::download::bytes_sha1(b)
}

fn mr_file(path: &str, body: &[u8], env: Option<&str>, urls: &[&str]) -> serde_json::Value {
    let mut f = json!({
        "path": path,
        "hashes": {"sha1": sha1(body), "sha512": "b".repeat(128)},
        "downloads": urls,
        "fileSize": body.len(),
    });
    if let Some(client) = env {
        f["env"] = json!({"client": client, "server": "required"});
    }
    f
}

fn mr_index(files: Vec<serde_json::Value>) -> Vec<u8> {
    json!({
        "formatVersion": 1, "game": "minecraft", "versionId": "2.0", "name": "Test Pack",
        "files": files,
        "dependencies": {"minecraft": "1.21.1", "fabric-loader": "0.16.14"}
    })
    .to_string()
    .into_bytes()
}

fn mr_version(id: &str, project: &str, file: &str, body: &[u8]) -> serde_json::Value {
    json!({
        "id": id, "project_id": project, "name": id, "version_number": format!("{id}.0"),
        "version_type": "release", "game_versions": ["1.21.1"], "loaders": ["fabric"],
        "date_published": "2024-01-01T00:00:00Z",
        "files": [{"url": format!("https://cdn.modrinth.com/{file}"), "filename": file,
                   "primary": true, "size": body.len(), "hashes": {"sha1": sha1(body)}}],
        "dependencies": []
    })
}

/// A Modrinth pack with a required mod, an optional mod, a server-only
/// mod, a resource pack and overrides, served by the fake Modrinth.
fn modrinth_pack(env: &Env) -> PathBuf {
    let a = b"mod a".as_slice();
    let opt = b"optional mod".as_slice();
    let rp = b"resource pack".as_slice();
    for (name, body) in [("a.jar", a), ("opt.jar", opt), ("rp.zip", rp)] {
        env.serve(&format!("https://cdn.modrinth.com/data/{name}"), body);
    }
    let index = mr_index(vec![
        mr_file(
            "mods/a.jar",
            a,
            None,
            &["https://cdn.modrinth.com/data/a.jar"],
        ),
        mr_file(
            "mods/opt.jar",
            opt,
            Some("optional"),
            &["https://cdn.modrinth.com/data/opt.jar"],
        ),
        mr_file(
            "mods/server.jar",
            b"server",
            Some("unsupported"),
            &["https://cdn.modrinth.com/data/server.jar"],
        ),
        mr_file(
            "resourcepacks/rp.zip",
            rp,
            None,
            &["https://cdn.modrinth.com/data/rp.zip"],
        ),
    ]);
    env.t.route(
        &format!("{MR}/version_files"),
        200,
        json!({
            sha1(a): mr_version("va", "PA", "a.jar", a),
            sha1(rp): mr_version("vr", "PR", "rp.zip", rp),
        })
        .to_string(),
    );
    env.t.route(
        &format!("{MR}/projects?ids={}", ferrite_url_encode(r#"["PA","PR"]"#)),
        200,
        json!([
            {"id": "PA", "slug": "mod-a", "title": "Mod A", "project_type": "mod"},
            {"id": "PR", "slug": "rp", "title": "Nice Pack", "project_type": "resourcepack"},
        ])
        .to_string(),
    );
    env.zip(
        "pack.mrpack",
        &[
            ("modrinth.index.json", &index),
            ("overrides/", b""),
            ("overrides/config/a.toml", b"from overrides"),
            ("overrides/options.txt", b"gamma:1"),
            ("client-overrides/config/a.toml", b"from client overrides"),
            ("server-overrides/server.properties", b"motd=x"),
        ],
    )
}

fn ferrite_url_encode(s: &str) -> String {
    s.bytes()
        .map(|b| {
            if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'.' | b'_' | b'~') {
                (b as char).to_string()
            } else {
                format!("%{b:02X}")
            }
        })
        .collect()
}

#[test]
fn opens_by_index_file() {
    let env = Env::new();
    let mr = modrinth_pack(&env);
    let a = PackArchive::open(&mr).unwrap();
    assert_eq!(a.info().format, PackFormat::Modrinth);
    assert_eq!(a.info().name, "Test Pack");
    let not = env.zip("other.zip", &[("readme.txt", b"hi")]);
    let err = PackArchive::open(&not).err().unwrap();
    assert!(matches!(err, ImportError::NotAPack { .. }), "{err}");
    fs::write(env.dir.path().join("broken.mrpack"), b"not a zip").unwrap();
    assert!(PackArchive::open(&env.dir.path().join("broken.mrpack")).is_err());
}

#[test]
fn imports_a_modrinth_pack() {
    let env = Env::new();
    let pack = modrinth_pack(&env);
    let plan = env.plan(&pack, &ImportOptions::default()).unwrap();
    assert_eq!(
        plan.loader,
        Some(LoaderSetting {
            kind: ferrite_mods::model::ModLoader::Fabric,
            version: Some("0.16.14".into())
        })
    );
    let paths: Vec<&str> = plan.files.iter().map(|f| f.path.as_str()).collect();
    assert_eq!(
        paths,
        ["mods/a.jar", "mods/opt.jar", "resourcepacks/rp.zip"]
    );
    assert_eq!(plan.left_out.len(), 1);
    assert_eq!(plan.left_out[0].reason, LeftOutReason::ServerOnly);
    assert_eq!(plan.override_files, 3);
    assert_eq!(plan.records.len(), 1);
    assert_eq!(plan.records[0].title, "Mod A");
    assert_eq!(plan.records[0].file_name, "a.jar");
    assert_eq!(plan.pack_records.len(), 1);
    assert_eq!(plan.pack_records[0].kind, PackKind::ResourcePack);
    assert_eq!(plan.pack_records[0].title, "Nice Pack");
    assert_eq!(plan.pack_records[0].game_version.as_deref(), Some("1.21.1"));

    let record = env.import(&pack, &plan).unwrap();
    let game = env.game();
    assert_eq!(fs::read(game.join("mods/a.jar")).unwrap(), b"mod a");
    assert_eq!(
        fs::read(game.join("mods/opt.jar")).unwrap(),
        b"optional mod"
    );
    assert!(!game.join("mods/server.jar").exists());
    assert_eq!(
        fs::read_to_string(game.join("config/a.toml")).unwrap(),
        "from client overrides"
    );
    assert!(game.join("options.txt").exists());
    assert!(!game.join("server.properties").exists());
    assert_eq!(record.files.len(), 3);
    assert_eq!(read_record(&game).unwrap().unwrap(), record);
    let manifest: ModManifest =
        serde_json::from_slice(&fs::read(game.join(".ferrite/mods.json")).unwrap()).unwrap();
    assert_eq!(manifest.mods.len(), 1);
    assert_eq!(manifest.mods[0].source, ModSource::Modrinth);
    assert!(manifest.mods[0].explicit);
    let packs = ferrite_packs::read_manifest(&game).unwrap();
    assert_eq!(packs.packs.len(), 1);
    assert_eq!(packs.packs[0].file_name, "rp.zip");

    // A second import into the same directory is refused.
    assert!(matches!(
        env.import(&pack, &plan),
        Err(ImportError::NotEmpty(_))
    ));
}

#[test]
fn optional_files_can_be_left_out() {
    let env = Env::new();
    let pack = modrinth_pack(&env);
    let options = ImportOptions {
        skip_optional: true,
        ..ImportOptions::default()
    };
    let plan = env.plan(&pack, &options).unwrap();
    assert_eq!(plan.files.len(), 2);
    let record = env.import(&pack, &plan).unwrap();
    assert_eq!(record.left_out[0].as_str(), "mods/opt.jar");
    assert!(!env.game().join("mods/opt.jar").exists());
}

#[test]
fn records_nothing_when_modrinth_cannot_be_asked() {
    let env = Env::new();
    let pack = modrinth_pack(&env);
    env.t.route(&format!("{MR}/version_files"), 500, "down");
    let plan = env.plan(&pack, &ImportOptions::default()).unwrap();
    assert!(plan.records.is_empty());
    assert!(
        plan.notes[0].contains("could not ask Modrinth"),
        "{:?}",
        plan.notes
    );
    env.import(&pack, &plan).unwrap();
    assert!(!env.game().join(".ferrite/mods.json").exists());
}

#[test]
fn only_allowed_hosts() {
    let env = Env::new();
    let index = mr_index(vec![
        mr_file("mods/a.jar", b"a", None, &["https://evil.example/a.jar"]),
        mr_file(
            "mods/b.jar",
            b"b",
            None,
            &["https://cdn.modrinth.com/b.jar"],
        ),
    ]);
    let pack = env.zip("pack.mrpack", &[("modrinth.index.json", &index)]);
    let err = env.plan(&pack, &ImportOptions::default()).unwrap_err();
    assert!(
        matches!(err, ImportError::DisallowedHost(ref f) if f.len() == 1),
        "{err}"
    );
    assert!(
        err.to_string()
            .contains("mods/a.jar from https://evil.example"),
        "{err}"
    );
    let mirror = ImportOptions {
        extra_origins: vec!["https://evil.example".into()],
        ..ImportOptions::default()
    };
    assert!(env.plan(&pack, &mirror).is_ok());
}

#[test]
fn tries_the_next_url_and_cleans_up_after_failures() {
    let env = Env::new();
    let body = b"mod b".as_slice();
    env.t.route("https://cdn.modrinth.com/1/b.jar", 404, "");
    env.serve("https://github.com/x/b.jar", body);
    let index = mr_index(vec![mr_file(
        "mods/b.jar",
        body,
        None,
        &[
            "https://cdn.modrinth.com/1/b.jar",
            "https://github.com/x/b.jar",
        ],
    )]);
    let pack = env.zip("pack.mrpack", &[("modrinth.index.json", &index)]);
    let plan = env.plan(&pack, &ImportOptions::default()).unwrap();
    env.import(&pack, &plan).unwrap();
    assert_eq!(fs::read(env.game().join("mods/b.jar")).unwrap(), body);

    // A wrong checksum fails the import and leaves no game directory.
    let env = Env::new();
    env.serve("https://cdn.modrinth.com/c.jar", b"fake");
    let index = mr_index(vec![mr_file(
        "mods/c.jar",
        b"real",
        None,
        &["https://cdn.modrinth.com/c.jar"],
    )]);
    let pack = env.zip(
        "pack.mrpack",
        &[
            ("modrinth.index.json", &index),
            ("overrides/options.txt", b"x"),
        ],
    );
    let plan = env.plan(&pack, &ImportOptions::default()).unwrap();
    let err = env.import(&pack, &plan).unwrap_err();
    assert!(err.to_string().contains("sha1 mismatch"), "{err}");
    assert!(!env.game().exists());
}

#[test]
fn overrides_must_be_plain_files() {
    let env = Env::new();
    let index = mr_index(vec![]);
    for name in [
        "overrides/../evil.txt",
        "overrides//etc/passwd",
        "overrides/.ferrite/mods.json",
        "client-overrides/C:/x",
    ] {
        let pack = env.zip(
            "bad.mrpack",
            &[("modrinth.index.json", &index), (name, b"x")],
        );
        let err = env.plan(&pack, &ImportOptions::default()).unwrap_err();
        assert!(
            matches!(err, ImportError::Pack(PackError::UnsafePath(_))),
            "{name}: {err}"
        );
    }

    let path = env.dir.path().join("link.mrpack");
    let mut z = zip::ZipWriter::new(fs::File::create(&path).unwrap());
    let opts = zip::write::SimpleFileOptions::default();
    z.start_file("modrinth.index.json", opts).unwrap();
    z.write_all(&index).unwrap();
    z.add_symlink("overrides/link", "/etc/passwd", opts)
        .unwrap();
    z.finish().unwrap();
    let err = env.plan(&path, &ImportOptions::default()).unwrap_err();
    assert!(matches!(err, ImportError::Symlink(_)), "{err}");
}

#[test]
fn overrides_are_size_limited() {
    let env = Env::new();
    let index = mr_index(vec![]);
    let big = vec![b'x'; 2048];
    let pack = env.zip(
        "big.mrpack",
        &[("modrinth.index.json", &index), ("overrides/big.bin", &big)],
    );
    let mut a = PackArchive::open(&pack).unwrap();
    let limits = Limits {
        max_file_bytes: 1024,
        ..Limits::default()
    };
    let plan = plan(&mut a, &env.sources(), &ImportOptions::default(), &limits).unwrap();
    let err = apply(
        &mut a,
        &plan,
        &env.game(),
        &env.downloader,
        &limits,
        &CancelToken::new(),
        &|_| {},
    )
    .unwrap_err();
    assert!(matches!(err, ImportError::TooLarge(_)), "{err}");
    assert!(!env.game().exists());
}

#[test]
fn unsupported_loaders_fail_clearly() {
    let env = Env::new();
    let index = json!({"formatVersion": 1, "game": "minecraft", "name": "Q",
        "files": [], "dependencies": {"minecraft": "1.20.1", "forge": "47.2.0"}})
    .to_string();
    let pack = env.zip("forge.mrpack", &[("modrinth.index.json", index.as_bytes())]);
    let err = env.plan(&pack, &ImportOptions::default()).unwrap_err();
    assert_eq!(
        err.to_string(),
        "the pack needs Forge 47.2.0, which Ferrite cannot run (it runs Fabric and NeoForge)"
    );
}

fn cf_file(id: u64, project: u64, name: &str, body: &[u8], url: bool) -> serde_json::Value {
    json!({"id": id, "modId": project, "displayName": name, "fileName": name,
        "releaseType": 1, "fileDate": "2024-01-01T00:00:00Z", "fileLength": body.len(),
        "downloadUrl": if url { json!(format!("https://edge.test/{name}")) } else { json!(null) },
        "hashes": [{"value": sha1(body), "algo": 1}], "gameVersions": ["1.21.1", "NeoForge"],
        "dependencies": []})
}

fn cf_project(id: u64, slug: &str, class: u32) -> serde_json::Value {
    json!({"id": id, "classId": class, "name": format!("Project {slug}"), "slug": slug,
        "links": {"websiteUrl": format!("https://www.curseforge.com/minecraft/x/{slug}/")}})
}

fn curseforge_pack(env: &Env) -> PathBuf {
    let jei = b"jei jar".as_slice();
    let locked = b"locked jar".as_slice();
    let shader = b"shader zip".as_slice();
    env.serve("https://edge.test/jei.jar", jei);
    env.serve("https://edge.test/shader.zip", shader);
    env.t.route(
        &format!("{CF}/v1/mods/files"),
        200,
        json!({"data": [
            cf_file(11, 1, "jei.jar", jei, true),
            cf_file(22, 2, "locked.jar", locked, false),
            cf_file(33, 3, "shader.zip", shader, true),
            cf_file(44, 4, "world.zip", b"w", true),
        ]})
        .to_string(),
    );
    env.t.route(
        &format!("{CF}/v1/mods"),
        200,
        json!({"data": [
            cf_project(1, "jei", 6), cf_project(2, "locked", 6),
            cf_project(3, "shader", 6552), cf_project(4, "world", 17),
        ]})
        .to_string(),
    );
    let manifest = json!({
        "minecraft": {"version": "1.21.1", "modLoaders": [{"id": "neoforge-21.1.77", "primary": true}]},
        "manifestType": "minecraftModpack", "manifestVersion": 1, "name": "CF Pack", "version": "1",
        "files": [
            {"projectID": 1, "fileID": 11, "required": true},
            {"projectID": 2, "fileID": 22, "required": true},
            {"projectID": 3, "fileID": 33, "required": true},
            {"projectID": 4, "fileID": 44, "required": true},
            {"projectID": 5, "fileID": 55, "required": true},
            {"projectID": 6, "fileID": 66, "required": false},
        ],
        "overrides": "overrides"
    })
    .to_string();
    env.zip(
        "cf.zip",
        &[
            ("manifest.json", manifest.as_bytes()),
            ("overrides/mods/extra.jar", b"extra"),
            ("overrides/config/jei.toml", b"x"),
        ],
    )
}

#[test]
fn imports_a_curseforge_pack() {
    let env = Env::new();
    let pack = curseforge_pack(&env);
    let plan = env.plan(&pack, &ImportOptions::default()).unwrap();
    assert_eq!(
        plan.loader.as_ref().map(|l| l.kind),
        Some(ferrite_mods::model::ModLoader::NeoForge)
    );
    let paths: Vec<&str> = plan.files.iter().map(|f| f.path.as_str()).collect();
    assert_eq!(paths, ["mods/jei.jar", "shaderpacks/shader.zip"]);
    assert_eq!(plan.blocked.len(), 1);
    let blocked = &plan.blocked[0];
    assert_eq!(blocked.path.as_str(), "mods/locked.jar");
    assert_eq!(blocked.title.as_deref(), Some("Project locked"));
    assert_eq!(
        blocked.page_url.as_deref(),
        Some("https://www.curseforge.com/minecraft/x/locked/files/22")
    );
    assert_eq!(plan.left_out.len(), 1);
    assert_eq!(plan.left_out[0].reason, LeftOutReason::Disabled);
    let notes = plan.notes.join("\n");
    assert!(notes.contains("Project world (world.zip)"), "{notes}");
    assert!(notes.contains("file 55 of project 5"), "{notes}");
    assert_eq!(plan.records.len(), 1);
    assert_eq!(plan.records[0].source, ModSource::CurseForge);
    assert_eq!(plan.records[0].version_id, "11");
    assert_eq!(plan.pack_records.len(), 1);
    assert_eq!(plan.pack_records[0].kind, PackKind::Shader);
    assert_eq!(plan.pack_records[0].source, ModSource::CurseForge);

    let record = env.import(&pack, &plan).unwrap();
    let game = env.game();
    assert!(game.join("mods/jei.jar").exists());
    assert!(game.join("mods/extra.jar").exists());
    assert!(game.join("shaderpacks/shader.zip").exists());
    let packs = ferrite_packs::read_manifest(&game).unwrap();
    assert_eq!(packs.of_kind(PackKind::Shader).count(), 1);
    assert!(!game.join("mods/locked.jar").exists());
    assert_eq!(record.blocked.len(), 1);
    assert_eq!(record.format, PackFormat::CurseForge);

    // The user downloads the blocked file by hand; the browser renamed it.
    let downloads = env.dir.path().join("Downloads");
    fs::create_dir_all(&downloads).unwrap();
    fs::write(downloads.join("locked.jar"), b"something else!").unwrap();
    let report = fill_blocked(&game, std::slice::from_ref(&downloads)).unwrap();
    assert!(report.placed.is_empty());
    assert_eq!(report.missing.len(), 1);
    assert_eq!(report.mismatched.len(), 1);
    fs::write(downloads.join("locked (1).jar"), b"locked jar").unwrap();
    let report = fill_blocked(&game, &[downloads]).unwrap();
    assert_eq!(report.placed.len(), 1);
    assert!(report.missing.is_empty());
    assert_eq!(
        fs::read(game.join("mods/locked.jar")).unwrap(),
        b"locked jar"
    );
    let record = read_record(&game).unwrap().unwrap();
    assert!(record.blocked.is_empty());
    assert!(record.files.iter().any(|p| p.as_str() == "mods/locked.jar"));
}

#[test]
fn curseforge_packs_need_a_key() {
    let mut env = Env::new();
    env.curseforge = CurseForge::with_url(Client::new(env.t.clone()), CF, None);
    let pack = curseforge_pack(&env);
    let err = env.plan(&pack, &ImportOptions::default()).unwrap_err();
    assert!(
        matches!(
            err,
            ImportError::Provider(ProviderError::NotConfigured { .. })
        ),
        "{err}"
    );
}
