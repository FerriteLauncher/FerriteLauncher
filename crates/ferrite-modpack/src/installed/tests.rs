use std::io::Write;
use std::sync::Arc;
use std::time::Duration;

use ferrite_mods::model::Target;
use ferrite_net::Client;
use ferrite_net::download::{CancelToken, Downloader, bytes_sha1};
use ferrite_net::memory::MemoryTransport;
use ferrite_profile::ModLoader;
use ferrite_sources::curseforge::CurseForge;
use ferrite_sources::modrinth::Modrinth;
use serde_json::json;

use super::*;
use crate::Runs;
use crate::import::{self, ImportOptions, Limits, PackArchive, Sources, apply};

mod update;

const MR: &str = "https://mr.test/v2";

/// A jar of a Fabric mod that needs `needs`.
fn jar(id: &str, needs: &[&str], environment: &str) -> Vec<u8> {
    let depends: serde_json::Map<String, serde_json::Value> = needs
        .iter()
        .map(|n| ((*n).to_owned(), json!("*")))
        .collect();
    let meta = json!({"schemaVersion": 1, "id": id, "version": "1.0", "name": format!("{id} mod"),
        "environment": environment, "depends": depends});
    zip_of(&[("fabric.mod.json", meta.to_string().as_bytes())])
}

fn zip_of(entries: &[(&str, &[u8])]) -> Vec<u8> {
    let mut z = zip::ZipWriter::new(io::Cursor::new(Vec::new()));
    let opts = zip::write::SimpleFileOptions::default();
    for (name, body) in entries {
        z.start_file(*name, opts).unwrap();
        z.write_all(body).unwrap();
    }
    z.finish().unwrap().into_inner()
}

/// A file of a pack: where it goes, what it holds, and the project that
/// Modrinth knows it as.
type Listed<'a> = (&'a str, Vec<u8>, Option<&'a str>);

struct Env {
    dir: tempfile::TempDir,
    /// The version of the packs that are opened, and of their mods.
    version: std::cell::Cell<u32>,
}

impl Env {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        Self {
            dir,
            version: std::cell::Cell::new(1),
        }
    }

    fn game(&self) -> PathBuf {
        self.dir.path().join("game")
    }

    fn at(&self, path: &str) -> PathBuf {
        self.game().join(path)
    }

    fn has(&self, path: &str) -> bool {
        self.at(path).is_file()
    }

    fn put(&self, path: &str, body: &[u8]) {
        let file = self.at(path);
        fs::create_dir_all(file.parent().unwrap()).unwrap();
        fs::write(file, body).unwrap();
    }

    fn mods(&self) -> ModManager {
        let records = PackRecords::read(&self.game()).unwrap();
        let client = Client::new(Arc::new(MemoryTransport::new()));
        let target = Target::new("1.21.1", ModLoader::Fabric);
        ModManager::new(self.game(), target, Vec::new(), Downloader::new(client))
            .with_pack_files(records.jars())
    }

    fn pack(&self) -> Modpack {
        modpacks(&self.mods()).unwrap().remove(0)
    }

    /// Read and plan a pack, with `broken` a file that cannot be loaded.
    fn open(
        &self,
        name: &str,
        files: &[Listed<'_>],
        overrides: &[(&str, &[u8])],
        runs: Runs,
        broken: Option<&str>,
    ) -> (PackArchive, ImportPlan, Downloader) {
        let t = Arc::new(MemoryTransport::new());
        let mut listed = Vec::new();
        let mut versions = serde_json::Map::new();
        let mut projects = Vec::new();
        for (path, body, project) in files {
            let url = format!("https://cdn.modrinth.com/{path}");
            let sha1 = bytes_sha1(body);
            let served = if broken == Some(path) {
                b"no".to_vec()
            } else {
                body.clone()
            };
            t.route(&url, 200, served);
            listed.push(
                json!({"path": path, "downloads": [url], "fileSize": body.len(),
                "hashes": {"sha1": sha1, "sha512": "b".repeat(128)}}),
            );
            let Some(id) = project else { continue };
            projects.push(json!({"id": id, "slug": id, "title": format!("{id} title"),
                "project_type": "mod"}));
            versions.insert(
                sha1.clone(),
                json!({"id": format!("v{id}{}", self.version.get()), "project_id": id,
                "name": id, "version_number": self.version.get().to_string(), "version_type": "release", "game_versions": ["1.21.1"],
                "loaders": ["fabric"], "date_published": "2024-01-01T00:00:00Z",
                "files": [{"url": url, "filename": path.rsplit('/').next(), "primary": true,
                           "size": body.len(), "hashes": {"sha1": sha1}}],
                "dependencies": []}),
            );
        }
        let mut ids: Vec<&str> = files.iter().filter_map(|f| f.2).collect();
        ids.sort_unstable();
        let ids = format!("%5B%22{}%22%5D", ids.join("%22%2C%22"));
        t.route(
            &format!("{MR}/projects?ids={ids}"),
            200,
            json!(projects).to_string(),
        );
        t.route(
            &format!("{MR}/version_files"),
            200,
            serde_json::Value::from(versions).to_string(),
        );
        let version = self.version.get().to_string();
        let index =
            json!({"formatVersion": 1, "game": "minecraft", "versionId": version, "name": name,
            "files": listed, "dependencies": {"minecraft": "1.21.1", "fabric-loader": "0.16.14"}})
            .to_string();
        let mut entries: Vec<(&str, &[u8])> = vec![("modrinth.index.json", index.as_bytes())];
        entries.extend(overrides);
        let path = self.dir.path().join(format!("{name}-{version}.mrpack"));
        fs::write(&path, zip_of(&entries)).unwrap();
        let client = Client::new(t);
        let sources = Sources {
            modrinth: &Modrinth::with_url(client.clone(), MR),
            curseforge: &CurseForge::with_url(client.clone(), "https://cf.test", None),
        };
        let mut archive = PackArchive::open(&path).unwrap();
        let options = ImportOptions {
            runs,
            ..ImportOptions::default()
        };
        let mut plan = import::plan(&mut archive, &sources, &options, &Limits::default()).unwrap();
        plan.project_id = Some(name.to_lowercase());
        plan.version_id = Some(version);
        let downloader = Downloader::new(client)
            .retries(0)
            .retry_delay(Duration::ZERO);
        (archive, plan, downloader)
    }

    fn try_add(
        &self,
        (mut archive, plan, downloader): (PackArchive, ImportPlan, Downloader),
    ) -> Result<Added, ImportError> {
        let mods = self.mods();
        let plan = plan_add(plan, &mods)?;
        add(
            &mut archive,
            &plan,
            &mods,
            &self.dir.path().join("staging"),
            &downloader,
            &Limits::default(),
            &CancelToken::new(),
            &|_| {},
        )
    }

    fn add(&self, name: &str, files: &[Listed<'_>], overrides: &[(&str, &[u8])]) -> Added {
        self.try_add(self.open(name, files, overrides, Runs::Client, None))
            .unwrap()
    }
}

use std::path::PathBuf;

use crate::import::ImportPlan;

/// Two mods that Modrinth knows, one of which needs the other, one that
/// nobody knows, a resource pack and settings.
fn some_files() -> Vec<Listed<'static>> {
    vec![
        ("mods/a.jar", jar("a", &["b"], "*"), Some("A")),
        ("mods/b.jar", jar("b", &[], "*"), Some("B")),
        ("mods/c.jar", jar("c", &[], "*"), None),
        ("resourcepacks/r.zip", b"resources".to_vec(), Some("R")),
    ]
}

const SETTINGS: &[(&str, &[u8])] = &[
    ("overrides/config/sub/a.toml", b"from the pack"),
    ("overrides/options.txt", b"from the pack"),
];

fn titles(pack: &Modpack, of: impl Fn(&Member) -> bool) -> Vec<&str> {
    let wanted = pack.members.iter().filter(|m| of(m));
    wanted.map(|m| m.title.as_str()).collect()
}

#[test]
fn a_pack_is_added_beside_what_is_there() {
    let env = Env::new();
    env.put("mods/mine.jar", &jar("mine", &[], "*"));
    env.put("options.txt", b"mine");
    let added = env.add("Pack", &some_files(), SETTINGS);
    assert_eq!(added.kept, [PackPath::parse("options.txt").unwrap()]);
    assert!(added.already.is_empty());
    assert_eq!(fs::read(env.at("options.txt")).unwrap(), b"mine");
    assert_eq!(
        fs::read(env.at("config/sub/a.toml")).unwrap(),
        b"from the pack"
    );
    assert!(!env.dir.path().join("staging").exists());

    let pack = env.pack();
    assert_eq!(pack.key, "modrinth:pack");
    assert!(!pack.origin);
    assert_eq!(pack.state(), PackState::On);
    assert_eq!(titles(&pack, |_| true), ["A title", "B title", "c.jar"]);
    let written: Vec<&str> = pack
        .record
        .written
        .iter()
        .map(|w| w.path.as_str())
        .collect();
    assert_eq!(
        written,
        ["config/sub/a.toml", "mods/c.jar", "resourcepacks/r.zip"]
    );

    // Once is enough.
    let again = env.try_add(env.open("Pack", &some_files(), &[], Runs::Client, None));
    assert!(matches!(again, Err(ImportError::AlreadyAdded(_))));
}

#[test]
fn mods_that_are_there_stay_as_they_are() {
    let env = Env::new();
    // The same mod in another version, by hand and switched off.
    env.put("mods/b-old.jar.disabled", &jar("b", &["x"], "*"));
    // A file of that name with something else in it.
    env.put("mods/c.jar", &jar("other", &[], "*"));
    let added = env.add("Pack", &some_files(), &[]);
    let there = |title: &str, off| AlreadyThere {
        title: title.to_owned(),
        off,
    };
    assert_eq!(added.already, [there("b mod", true)]);
    assert_eq!(added.kept, [PackPath::parse("mods/c.jar").unwrap()]);
    assert!(!env.has("mods/b.jar") && env.has("mods/b-old.jar.disabled"));
    assert_eq!(titles(&env.pack(), |_| true), ["A title"]);

    // A second pack with a mod of the first: it stays with the first.
    let files = [
        ("mods/a2.jar", jar("a", &[], "*"), Some("A")),
        ("mods/d.jar", jar("d", &[], "*"), Some("D")),
    ];
    let added = env.add("Second", &files, &[]);
    assert_eq!(added.already, [there("A title", false)]);
    let packs = modpacks(&env.mods()).unwrap();
    assert_eq!(titles(&packs[1], |_| true), ["D title"]);

    // Without the first pack, the mod is the second one's.
    let plan = plan_remove(&env.mods(), "modrinth:pack").unwrap();
    let stays: Vec<&str> = plan.other_packs.iter().map(|m| m.title.as_str()).collect();
    assert_eq!(stays, ["A title"]);
    remove(&env.mods(), &plan).unwrap();
    assert!(env.has("mods/a.jar"));
    assert_eq!(titles(&env.pack(), |_| true), ["A title", "D title"]);
}

#[test]
fn a_pack_for_something_else_is_refused() {
    let env = Env::new();
    let (archive, mut plan, downloader) = env.open("Pack", &some_files(), &[], Runs::Client, None);
    plan.info.minecraft = "1.20.1".into();
    let e = env.try_add((archive, plan, downloader)).unwrap_err();
    assert_eq!(
        e.to_string(),
        "Pack is for Minecraft 1.20.1 with Fabric, and this is Minecraft 1.21.1 with Fabric"
    );
    assert!(!env.game().exists());
}

#[test]
fn a_failed_add_leaves_everything_as_it_was() {
    let env = Env::new();
    env.put("mods/mine.jar", &jar("mine", &[], "*"));
    let broken = Some("mods/b.jar");
    let opened = env.open("Pack", &some_files(), SETTINGS, Runs::Client, broken);
    assert!(env.try_add(opened).is_err());
    // A folder that cannot be made, after some files were moved.
    env.put("resourcepacks", b"a file");
    let opened = env.open("Pack", &some_files(), SETTINGS, Runs::Client, None);
    assert!(env.try_add(opened).is_err());

    let mut left: Vec<String> = fs::read_dir(env.game())
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    left.sort();
    assert_eq!(left, ["mods", "resourcepacks"]);
    assert_eq!(fs::read_dir(env.at("mods")).unwrap().count(), 1);
    assert!(!env.dir.path().join("staging").exists());
}

#[test]
fn a_pack_goes_off_and_on_as_a_whole() {
    let env = Env::new();
    env.add("Pack", &some_files(), &[]);
    let key = "modrinth:pack";

    // One is off by itself.
    switch_mods(&env.mods(), &["c.jar".to_owned()], false).unwrap();
    assert_eq!(env.pack().state(), PackState::Partly);

    let plan = plan_switch(&env.mods(), key, false).unwrap();
    assert!(plan.needed.is_empty() && plan.outside.is_empty());
    switch(&env.mods(), &plan, Outside::Leave).unwrap();
    assert_eq!(env.pack().state(), PackState::Off);
    assert!(env.has("mods/a.jar.disabled") && env.has("mods/b.jar.disabled"));
    assert!(env.has("resourcepacks/r.zip"));
    // Off twice changes nothing.
    let plan = plan_switch(&env.mods(), key, false).unwrap();
    assert!(plan.files.is_empty());
    switch(&env.mods(), &plan, Outside::Leave).unwrap();

    // It comes back without the one that was off before.
    let plan = plan_switch(&env.mods(), key, true).unwrap();
    assert_eq!(plan.stay_off, ["c.jar"]);
    switch(&env.mods(), &plan, Outside::Leave).unwrap();
    assert_eq!(env.pack().state(), PackState::Partly);
    assert_eq!(titles(&env.pack(), |m| m.off), ["c.jar"]);
    switch_mods(&env.mods(), &["c.jar".to_owned()], true).unwrap();
    assert_eq!(env.pack().state(), PackState::On);
}

#[test]
fn mods_of_a_pack_that_is_off_can_be_switched_too() {
    let env = Env::new();
    env.add("Pack", &some_files(), &[]);
    let key = "modrinth:pack";
    let one = |file: &str, on| switch_mods(&env.mods(), &[file.to_owned()], on).unwrap();
    let plan = plan_switch(&env.mods(), key, false).unwrap();
    switch(&env.mods(), &plan, Outside::Leave).unwrap();

    // One on alone does not bring the pack back; switched off again, it is
    // one that the user wants off.
    one("b.jar", true);
    assert_eq!(env.pack().state(), PackState::Off);
    assert_eq!(titles(&env.pack(), |m| !m.off), ["B title"]);
    one("b.jar", false);
    let plan = plan_switch(&env.mods(), key, true).unwrap();
    assert_eq!(plan.stay_off, ["B title"]);

    // All on, one after the other, is the pack on.
    for file in ["a.jar", "b.jar", "c.jar"] {
        one(file, true);
    }
    assert_eq!(env.pack().state(), PackState::On);
    // All off, one after the other, is the pack off, and on again brings all.
    for file in ["a.jar", "b.jar", "c.jar"] {
        one(file, false);
    }
    assert_eq!(env.pack().state(), PackState::Off);
    let plan = plan_switch(&env.mods(), key, true).unwrap();
    assert_eq!(plan.files.len(), 3);
}

#[test]
fn mods_outside_keep_what_they_need() {
    let env = Env::new();
    env.put("mods/mine.jar", &jar("mine", &["a"], "*"));
    env.add("Pack", &some_files(), &[]);
    let key = "modrinth:pack";
    let names =
        |list: &[Affected]| -> Vec<String> { list.iter().map(|a| a.file.clone()).collect() };

    let plan = plan_switch(&env.mods(), key, false).unwrap();
    assert_eq!(names(&plan.needed), ["a.jar", "b.jar"]);
    assert_eq!(names(&plan.outside), ["mine.jar"]);
    switch(&env.mods(), &plan, Outside::Leave).unwrap();
    assert_eq!(env.pack().state(), PackState::Off);
    assert_eq!(titles(&env.pack(), |m| m.off), ["c.jar"]);
    let on = plan_switch(&env.mods(), key, true).unwrap();
    assert!(on.stay_off.is_empty());
    switch(&env.mods(), &on, Outside::Leave).unwrap();

    switch(&env.mods(), &plan, Outside::Switch).unwrap();
    assert!(env.has("mods/mine.jar.disabled") && env.has("mods/a.jar.disabled"));
    let on = plan_switch(&env.mods(), key, true).unwrap();
    assert!(on.outside.is_empty(), "the pack does not need it");

    // Taking the pack out leaves them too, as mods of their own.
    switch(&env.mods(), &on, Outside::Leave).unwrap();
    switch_mods(&env.mods(), &["mine.jar".to_owned()], true).unwrap();
    let plan = plan_remove(&env.mods(), key).unwrap();
    assert_eq!(names(&plan.needed), ["a.jar", "b.jar"]);
    remove(&env.mods(), &plan).unwrap();
    assert!(env.has("mods/a.jar") && !env.has("mods/c.jar"));
    assert!(modpacks(&env.mods()).unwrap().is_empty());
    let left = env.mods().manifest().unwrap().mods;
    assert!(left.len() == 2 && left.iter().all(|m| m.pack.is_none()));
}

#[test]
fn a_pack_is_taken_out_without_what_was_changed() {
    let env = Env::new();
    env.put("options.txt", b"mine");
    let overrides: Vec<(&str, &[u8])> = [SETTINGS, &[("overrides/config/b.toml", b"b")]].concat();
    env.add("Pack", &some_files(), &overrides);
    env.put("config/b.toml", b"changed");
    let plan = plan_remove(&env.mods(), "modrinth:pack").unwrap();
    assert_eq!(plan.mods.len(), 3);
    assert_eq!(plan.packs, [(PackKind::ResourcePack, "r.zip".to_owned())]);
    assert_eq!(plan.changed, [PackPath::parse("config/b.toml").unwrap()]);
    assert!(!plan.settings_stay);
    remove(&env.mods(), &plan).unwrap();
    assert_eq!(fs::read_dir(env.at("mods")).unwrap().count(), 0);
    assert!(!env.at("config/sub").exists() && env.has("config/b.toml"));
    assert!(env.has("options.txt") && !env.has("resourcepacks/r.zip"));
    let packs = ferrite_packs::read_manifest(&env.game()).unwrap();
    assert!(packs.packs.is_empty());
    assert!(!env.at(ADDED_FILE).exists());
}

#[test]
fn a_profile_made_from_a_pack_shows_it() {
    let env = Env::new();
    let overrides = [("overrides/mods/d.jar", jar("d", &[], "*"))];
    let overrides: Vec<(&str, &[u8])> = overrides.iter().map(|(p, b)| (*p, b.as_slice())).collect();
    let (mut archive, plan, downloader) =
        env.open("Pack", &some_files(), &overrides, Runs::Client, None);
    apply(
        &mut archive,
        &plan,
        &env.game(),
        &downloader,
        &Limits::default(),
        &CancelToken::new(),
        &|_| {},
    )
    .unwrap();
    let pack = env.pack();
    assert!(pack.origin);
    assert_eq!(
        titles(&pack, |_| true),
        ["A title", "B title", "c.jar", "d.jar"]
    );
    // One that was imported before Ferrite kept the pack of a mod.
    let old = json!({"format": "modrinth", "name": "Pack", "minecraft": "1.21.1",
        "files": ["mods/a.jar", "mods/b.jar", "mods/c.jar"]});
    env.put(RECORD_FILE, old.to_string().as_bytes());
    let pack = env.pack();
    assert_eq!(pack.key, "file:pack");
    assert_eq!(titles(&pack, |_| true), ["A title", "B title", "c.jar"]);

    let plan = plan_remove(&env.mods(), "file:pack").unwrap();
    assert!(plan.settings_stay);
    remove(&env.mods(), &plan).unwrap();
    assert!(env.has("mods/d.jar") && !env.at(RECORD_FILE).exists());
}

#[test]
fn a_server_gets_no_mods_for_the_client() {
    let env = Env::new();
    let files = [
        ("mods/a.jar", jar("a", &[], "client"), Some("A")),
        ("mods/b.jar", jar("b", &[], "*"), Some("B")),
        ("resourcepacks/r.zip", b"resources".to_vec(), None),
    ];
    let overrides: &[(&str, &[u8])] = &[
        ("client-overrides/config/c.toml", b"client"),
        ("server-overrides/config/s.toml", b"server"),
    ];
    let added = env
        .try_add(env.open("Pack", &files, overrides, Runs::Server, None))
        .unwrap();
    assert_eq!(added.client_only, ["a mod"]);
    assert!(env.has("mods/b.jar") && !env.has("mods/a.jar"));
    assert!(env.has("config/s.toml") && !env.has("config/c.toml"));
    assert!(!env.at("resourcepacks").exists());
    assert_eq!(titles(&env.pack(), |_| true), ["B title"]);
}
