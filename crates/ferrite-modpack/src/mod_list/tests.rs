use std::fs;
use std::io::Read;
use std::sync::Arc;

use ferrite_mods::model::{ModManifest, ModSource};
use ferrite_net::Client;
use ferrite_net::memory::MemoryTransport;
use ferrite_sources::curseforge::CurseForge;
use ferrite_sources::modrinth::Modrinth;
use serde_json::json;

use crate::mod_list::export::{self, ExportRequest, LeftOutReason, Reference};
use crate::mod_list::{ListError, ListFormat, PackLoader, Sources};

const MR: &str = "https://mr.test/v2";
const CF: &str = "https://cf.test";

struct Env {
    dir: tempfile::TempDir,
    net: Arc<MemoryTransport>,
    modrinth: Modrinth,
    curseforge: CurseForge,
}

fn env(cf_key: Option<&str>) -> Env {
    let net = Arc::new(MemoryTransport::new());
    Env {
        dir: tempfile::tempdir().unwrap(),
        modrinth: Modrinth::with_url(Client::new(net.clone()), MR),
        curseforge: CurseForge::with_url(Client::new(net.clone()), CF, cf_key.map(str::to_owned)),
        net,
    }
}

impl Env {
    fn sources(&self) -> Sources<'_> {
        Sources {
            modrinth: &self.modrinth,
            curseforge: &self.curseforge,
        }
    }

    fn mods(&self) -> std::path::PathBuf {
        self.dir.path().join("mods")
    }

    fn jar(&self, name: &str, body: &str) -> String {
        fs::create_dir_all(self.mods()).unwrap();
        fs::write(self.mods().join(name), body).unwrap();
        ferrite_net::download::bytes_sha1(body.as_bytes())
    }

    fn request(&self, format: ListFormat, manifest: ModManifest) -> ExportRequest {
        ExportRequest {
            format,
            name: "My Mods".into(),
            version: "1".into(),
            author: None,
            minecraft: "1.21.1".into(),
            loader: PackLoader::Fabric("0.16.14".into()),
            mods_dir: self.mods(),
            manifest,
            extra_origins: Vec::new(),
        }
    }
}

fn mr_version(id: &str, project: &str, file: &str, sha1: &str) -> serde_json::Value {
    json!({
        "id": id, "project_id": project, "name": format!("Version {id}"),
        "version_number": format!("{id}.0"), "version_type": "release",
        "game_versions": ["1.21.1"], "loaders": ["fabric"], "date_published": "2024-01-01",
        "files": [{"url": format!("https://cdn.modrinth.com/data/{project}/versions/{id}/{file}"),
            "filename": file, "primary": true, "size": 3, "hashes": {"sha1": sha1}}],
        "dependencies": []
    })
}

fn manifest(entries: serde_json::Value) -> ModManifest {
    serde_json::from_value(json!({"schema": 1, "mods": entries})).unwrap()
}

fn entry(source: &str, project: &str, version: &str, file: &str, sha1: &str) -> serde_json::Value {
    json!({
        "source": source, "project_id": project, "title": format!("Mod {project}"),
        "version_id": version, "version_number": "1.0", "channel": "release",
        "file_name": file, "sha1": sha1,
        "target": {"game_version": "1.21.1", "loader": "fabric"}, "explicit": true
    })
}

/// The names of the entries in a zip, and the text of one.
fn zip_contents(path: &std::path::Path, name: &str) -> (Vec<String>, String) {
    let mut zip = zip::ZipArchive::new(fs::File::open(path).unwrap()).unwrap();
    let names = (0..zip.len())
        .map(|i| zip.by_index(i).unwrap().name().to_owned())
        .collect();
    let mut text = String::new();
    zip.by_name(name)
        .unwrap()
        .read_to_string(&mut text)
        .unwrap();
    (names, text)
}

#[test]
fn modrinth_list_names_every_mod_modrinth_knows() {
    let e = env(None);
    let a = e.jar("a-1.0.jar", "jar a");
    let b = e.jar("b-own.jar", "jar b");
    let c = e.jar("c-built.jar", "jar c");
    // A from CurseForge is on Modrinth too (same file); C is unknown.
    let m = manifest(json!([entry("curseforge", "100", "200", "a-1.0.jar", &a)]));
    e.net.route(
        &format!("{MR}/version_files"),
        200,
        json!({ &a: mr_version("va", "PA", "a-1.0.jar", &a),
                &b: mr_version("vb", "PB", "b-1.0.jar", &b) })
        .to_string(),
    );
    e.net.route(
        &ferrite_net::url::UrlBuilder::new(MR, &["projects"])
            .query("ids", r#"["PB"]"#)
            .build(),
        200,
        json!([{"id": "PB", "slug": "b", "title": "Bee", "project_type": "mod"}]).to_string(),
    );
    let plan = export::plan(e.request(ListFormat::Modrinth, m), &e.sources()).unwrap();
    let titles: Vec<&str> = plan.listed.iter().map(|l| l.title.as_str()).collect();
    assert_eq!(titles, ["Bee", "Mod 100"]);
    assert_eq!(plan.left_out.len(), 1);
    assert_eq!(plan.left_out[0].file_name, "c-built.jar");
    assert_eq!(plan.left_out[0].reason, LeftOutReason::Unknown);
    assert!(matches!(
        &plan.listed[1].reference,
        Reference::Modrinth { project_id, .. } if project_id == "PA"
    ));

    let dest = e.dir.path().join("out").join("My Mods.mrpack");
    export::write(&plan, &dest).unwrap();
    let (names, index) = zip_contents(&dest, "modrinth.index.json");
    assert_eq!(names, ["modrinth.index.json"], "no jar and no overrides");
    let pack = crate::mrpack::parse(index.as_bytes()).unwrap();
    assert_eq!(pack.info.name, "My Mods");
    assert_eq!(pack.info.minecraft, "1.21.1");
    assert_eq!(pack.info.loader, Some(PackLoader::Fabric("0.16.14".into())));
    assert_eq!(pack.files.len(), 2);
    let a_file = pack
        .files
        .iter()
        .find(|f| f.path.as_str() == "mods/a-1.0.jar")
        .unwrap();
    assert_eq!(a_file.sha1.as_deref(), Some(a.as_str()));
    assert_eq!(a_file.sha512.as_ref().map(String::len), Some(128));
    assert_eq!(a_file.size, Some(5));
    assert_eq!(
        a_file.downloads,
        ["https://cdn.modrinth.com/data/PA/versions/va/a-1.0.jar"]
    );
    let _ = c;
}

#[test]
fn a_recorded_mod_without_its_file_is_left_out() {
    let e = env(None);
    let a = e.jar("a.jar", "jar a");
    let m = manifest(json!([
        entry("modrinth", "PA", "va", "a.jar", &a),
        entry("modrinth", "PG", "vg", "gone.jar", "00")
    ]));
    e.net.route(
        &format!("{MR}/version_files"),
        200,
        json!({ &a: mr_version("va", "PA", "a.jar", &a) }).to_string(),
    );
    let plan = export::plan(e.request(ListFormat::Modrinth, m), &e.sources()).unwrap();
    assert_eq!(plan.listed.len(), 1);
    assert_eq!(plan.left_out[0].title, "Mod PG");
    assert_eq!(plan.left_out[0].reason, LeftOutReason::FileMissing);
}

#[test]
fn modrinth_lists_use_only_allowed_download_hosts() {
    let e = env(None);
    let a = e.jar("a.jar", "jar a");
    let mut v = mr_version("va", "PA", "a.jar", &a);
    v["files"][0]["url"] = json!("https://elsewhere.test/a.jar");
    e.net.route(
        &format!("{MR}/version_files"),
        200,
        json!({ &a: v }).to_string(),
    );
    e.net.route(
        &ferrite_net::url::UrlBuilder::new(MR, &["projects"])
            .query("ids", r#"["PA"]"#)
            .build(),
        200,
        "[]",
    );
    let plan = export::plan(
        e.request(ListFormat::Modrinth, ModManifest::default()),
        &e.sources(),
    )
    .unwrap();
    assert!(plan.listed.is_empty());
    assert!(matches!(
        plan.left_out[0].reason,
        LeftOutReason::DisallowedUrl(_)
    ));
    let err = export::write(&plan, &e.dir.path().join("x.mrpack")).unwrap_err();
    assert!(matches!(err, ListError::Empty), "{err}");
    assert!(!e.dir.path().join("x.mrpack").exists());
}

#[test]
fn curseforge_list_without_a_key_keeps_curseforge_mods() {
    let e = env(None);
    let a = e.jar("a.jar", "jar a");
    let b = e.jar("b.jar", "jar b");
    let m = manifest(json!([
        entry("curseforge", "100", "200", "a.jar", &a),
        entry("modrinth", "PB", "vb", "b.jar", &b)
    ]));
    let plan = export::plan(e.request(ListFormat::CurseForge, m), &e.sources()).unwrap();
    assert_eq!(plan.listed.len(), 1);
    assert_eq!(
        plan.listed[0].reference,
        Reference::CurseForge {
            project_id: 100,
            file_id: 200
        }
    );
    assert_eq!(plan.left_out[0].title, "Mod PB");
    assert_eq!(plan.left_out[0].source, Some(ModSource::Modrinth));
    assert_eq!(plan.left_out[0].reason, LeftOutReason::NoCurseForgeKey);
    assert!(e.net.requests().is_empty(), "nothing to ask without a key");

    let dest = e.dir.path().join("list.zip");
    export::write(&plan, &dest).unwrap();
    let (names, manifest) = zip_contents(&dest, "manifest.json");
    assert_eq!(names, ["manifest.json"]);
    let pack = crate::cfpack::parse(manifest.as_bytes()).unwrap();
    assert_eq!(pack.info.loader, Some(PackLoader::Fabric("0.16.14".into())));
    assert_eq!(pack.files.len(), 1);
    assert_eq!(
        (pack.files[0].project_id, pack.files[0].file_id),
        (100, 200)
    );
    assert!(pack.files[0].required);
}

#[test]
fn curseforge_list_finds_other_jars_by_fingerprint() {
    let e = env(Some("key"));
    e.jar("b.jar", "jar b");
    let fp = ferrite_sources::curseforge::fingerprint(b"jar b");
    e.net.route(
        &format!("{CF}/v1/fingerprints/432"),
        200,
        json!({"data": {"exactMatches": [{"id": 7, "file": {
            "id": 70, "modId": 7, "displayName": "B 1.0", "fileName": "b.jar",
            "fileFingerprint": fp, "gameVersions": ["1.21.1", "Fabric"]}}]}})
        .to_string(),
    );
    e.net.route(
        &format!("{CF}/v1/mods"),
        200,
        json!({"data": [{"id": 7, "classId": 6, "name": "Bee", "slug": "bee"}]}).to_string(),
    );
    let plan = export::plan(
        e.request(ListFormat::CurseForge, ModManifest::default()),
        &e.sources(),
    )
    .unwrap();
    assert_eq!(plan.listed.len(), 1);
    assert_eq!(plan.listed[0].title, "Bee");
    assert_eq!(
        plan.listed[0].reference,
        Reference::CurseForge {
            project_id: 7,
            file_id: 70
        }
    );
}

#[test]
fn file_names_and_formats() {
    assert_eq!(
        ListFormat::Modrinth.file_name("My: Mods"),
        "My_ Mods.mrpack"
    );
    assert_eq!(ListFormat::CurseForge.file_name(" .. "), "mods.zip");
    assert_eq!("mrpack".parse::<ListFormat>(), Ok(ListFormat::Modrinth));
    assert_eq!(
        "CurseForge".parse::<ListFormat>(),
        Ok(ListFormat::CurseForge)
    );
    assert!("packwiz".parse::<ListFormat>().is_err());
}
