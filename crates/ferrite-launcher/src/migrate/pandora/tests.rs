//! Made-up instances of Pandora Launcher with modpacks in them.

use std::io::Write as _;
use std::sync::Arc;

use ferrite_modpack::installed::{Modpack, PackState, modpacks};
use ferrite_net::Client;
use ferrite_net::download::bytes_sha1;
use ferrite_net::memory::MemoryTransport;
use serde_json::json;
use tempfile::TempDir;

use super::*;
use crate::{Launcher, LauncherConfig, MigrateChoice, MigrateEvent, MigratePlan, Migrated};

fn zip(files: &[(&str, &[u8])]) -> Vec<u8> {
    let mut z = zip::ZipWriter::new(io::Cursor::new(Vec::new()));
    let options = zip::write::SimpleFileOptions::default();
    for (name, bytes) in files {
        z.start_file(*name, options).unwrap();
        z.write_all(bytes).unwrap();
    }
    z.finish().unwrap().into_inner()
}

fn jar(id: &str) -> Vec<u8> {
    let text = json!({"schemaVersion": 1, "id": id, "version": "1", "name": format!("The {id}")});
    zip(&[("fabric.mod.json", text.to_string().as_bytes())])
}

struct Setup {
    dir: TempDir,
    transport: Arc<MemoryTransport>,
    launcher: Launcher,
}

impl Setup {
    fn new() -> Setup {
        let dir = TempDir::new().unwrap();
        let transport = Arc::new(MemoryTransport::new());
        let launcher = Launcher::with_client(
            LauncherConfig::new(dir.path().join("ferrite")),
            Client::new(transport.clone()),
        );
        let s = Setup {
            dir,
            transport,
            launcher,
        };
        let info = json!({"minecraft_version": "1.21.1", "loader": "fabric"});
        s.write("instances/One/info_v1.json", info.to_string().as_bytes());
        s.game("options.txt", b"mine");
        s.game("mods/own.jar", &jar("own"));
        s
    }

    fn root(&self) -> PathBuf {
        self.dir.path().join("PandoraLauncher")
    }

    fn write(&self, path: &str, bytes: &[u8]) {
        let path = self.root().join(path);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, bytes).unwrap();
    }

    fn game(&self, path: &str, bytes: &[u8]) {
        self.write(&format!("instances/One/.minecraft/{path}"), bytes);
    }

    /// Put a file into the store.
    fn downloaded(&self, bytes: &[u8], end: &str) {
        let sha1 = bytes_sha1(bytes);
        self.write(
            &format!("contentlibrary/{}/{sha1}.{end}", &sha1[..2]),
            bytes,
        );
    }

    /// A Modrinth pack with `files`, by their paths, and `inside` it.
    fn mrpack(&self, name: &str, files: &[(&str, &[u8])], inside: &[(&str, &[u8])]) -> Vec<u8> {
        let files: Vec<_> = files
            .iter()
            .map(|(path, bytes)| {
                json!({"path": path, "hashes": {"sha1": bytes_sha1(bytes), "sha512": "0".repeat(128)},
                    "downloads": ["https://cdn.modrinth.com/x"], "fileSize": bytes.len()})
            })
            .collect();
        let index = json!({"formatVersion": 1, "game": "minecraft", "versionId": "2.0", "name": name,
            "files": files, "dependencies": {"minecraft": "1.21.1", "fabric-loader": "0.16.9"}});
        let index = index.to_string();
        let mut all: Vec<(&str, &[u8])> = vec![("modrinth.index.json", index.as_bytes())];
        all.extend(inside);
        zip(&all)
    }

    fn plan(&self, edit: impl Fn(&mut MigrateChoice)) -> (MigratePlan, MigrateChoice) {
        let instance = self.launcher.look_for_instances(&self.root()).unwrap();
        let instance = &instance.instances[0];
        let mut choice = MigrateChoice::for_instance(instance);
        edit(&mut choice);
        let plan = self
            .launcher
            .plan_migration(instance, &choice, &CancelToken::new())
            .unwrap();
        (plan, choice)
    }

    fn migrate(&self, edit: impl Fn(&mut MigrateChoice)) -> (Migrated, PathBuf) {
        let (plan, choice) = self.plan(edit);
        let ignore = |_: MigrateEvent| {};
        let done = self
            .launcher
            .migrate(&plan.instance, &choice, &CancelToken::new(), &ignore)
            .unwrap();
        let game = done.profile.game_dir_path(self.launcher.layout());
        (done, game)
    }

    fn packs(&self, done: &Migrated) -> Vec<Modpack> {
        modpacks(&self.launcher.mods(&done.profile).unwrap()).unwrap()
    }
}

fn left(plan: &MigratePlan) -> Vec<(String, Reason)> {
    let text = |p: &Path| p.to_string_lossy().replace('\\', "/");
    plan.left_out()
        .map(|l| (text(&l.path), l.reason.clone()))
        .collect()
}

fn names_in(dir: &Path) -> Vec<String> {
    let mut out: Vec<String> = fs::read_dir(dir)
        .unwrap()
        .map(|e| e.unwrap().file_name().into_string().unwrap())
        .collect();
    out.sort();
    out
}

#[test]
fn a_modpack_becomes_its_mods() {
    let s = Setup::new();
    let (a, b, c, d) = (jar("a"), jar("b"), jar("c"), jar("d"));
    let look = zip(&[("pack.mcmeta", b"{}")]);
    for bytes in [&a, &b, &c] {
        s.downloaded(bytes, "jar");
    }
    s.downloaded(&look, "zip");
    let pack = s.mrpack(
        "My pack",
        &[
            ("mods/a.jar", &a),
            ("mods/b.jar", &b),
            ("mods/c.jar.disabled", &c),
            ("mods/gone.jar", b"never downloaded"),
            ("resourcepacks/look.zip", &look),
        ],
        &[
            ("overrides/mods/d.jar", &d),
            ("overrides/config/a.txt", b"of the pack"),
            ("overrides/config/b.txt", b"of the pack"),
            ("overrides/options.txt", b"of the pack"),
        ],
    );
    s.game("mods/pack.mrpack", &pack);
    // The game was started, and somebody changed a setting.
    s.game("config/a.txt", b"changed");
    let aux = json!({"applied_overrides": {"filename_to_hash": {}}, "disabled_children": {
        "disabled_ids": ["b"], "disabled_names": [], "disabled_filenames": [],
        "enabled_ids": [], "enabled_names": [], "enabled_filenames": []}});
    s.game("mods/.My pack.aux.json", aux.to_string().as_bytes());

    let (plan, _) = s.plan(|_| {});
    assert_eq!(plan.packs.len(), 1);
    assert_eq!(plan.packs[0].title(), "My pack 2.0");
    assert_eq!(plan.packs[0].missing, 1);
    assert!(plan.packs[0].bytes > 0);
    assert_eq!(
        left(&plan),
        [
            ("mods/.My pack.aux.json".to_owned(), Reason::Launchers),
            ("mods/gone.jar".to_owned(), Reason::NotDownloaded),
        ]
    );

    let (done, game) = s.migrate(|_| {});
    assert_eq!(
        names_in(&game.join("mods")),
        [
            "a.jar",
            "b.jar.disabled",
            "c.jar.disabled",
            "d.jar",
            "own.jar"
        ]
    );
    let text = |path: &str| fs::read_to_string(game.join(path)).unwrap();
    assert_eq!(text("config/a.txt"), "changed");
    assert_eq!(text("config/b.txt"), "of the pack");
    assert_eq!(text("options.txt"), "mine");
    assert!(game.join("resourcepacks/look.zip").is_file());
    // Nothing is left of taking it apart.
    let instances = s.launcher.layout().instances_dir();
    assert_eq!(names_in(&instances), [done.profile.id.as_str()]);

    let packs = s.packs(&done);
    assert_eq!(packs.len(), 1);
    assert!(!packs[0].origin);
    assert_eq!(packs[0].state(), PackState::Partly);
    let members: Vec<(&str, bool)> = packs[0]
        .members
        .iter()
        .map(|m| (m.file.as_str(), m.off))
        .collect();
    assert_eq!(
        members,
        [
            ("a.jar", false),
            ("b.jar", true),
            ("c.jar", true),
            ("d.jar", false)
        ]
    );
    // It goes as one, and leaves what is the user's.
    let mods = s.launcher.mods(&done.profile).unwrap();
    let plan = ferrite_modpack::installed::plan_remove(&mods, &packs[0].key).unwrap();
    ferrite_modpack::installed::remove(&mods, &plan).unwrap();
    assert_eq!(names_in(&game.join("mods")), ["own.jar"]);
    assert_eq!(text("config/a.txt"), "changed");
    assert_eq!(text("options.txt"), "mine");
    assert!(!game.join("config/b.txt").exists());
}

#[test]
fn a_modpack_that_is_off() {
    let s = Setup::new();
    let (a, b) = (jar("a"), jar("b"));
    s.downloaded(&a, "jar");
    s.downloaded(&b, "jar");
    let pack = s.mrpack("Off", &[("mods/a.jar", &a), ("mods/b.jar", &b)], &[]);
    s.game("mods/pack.mrpack.disabled", &pack);
    let aux = json!({"disabled_children": {"disabled_filenames": ["mods/b.jar"]}});
    s.game("mods/.Off.aux.json", aux.to_string().as_bytes());
    let (done, game) = s.migrate(|_| {});
    assert_eq!(
        names_in(&game.join("mods")),
        ["a.jar.disabled", "b.jar.disabled", "own.jar"]
    );
    let packs = s.packs(&done);
    assert!(packs[0].is_off());
    assert_eq!(packs[0].record.off.as_ref().unwrap().alone, ["file:b.jar"]);

    // Once it is known where the mod is from, it still stays off.
    let sha1 = bytes_sha1(&b);
    let version = json!({"id": "v", "project_id": "BBB", "name": "b", "version_number": "1",
        "version_type": "release", "date_published": "2025-01-01T00:00:00Z", "loaders": ["fabric"],
        "game_versions": ["1.21.1"], "dependencies": [], "files": [{"filename": "b.jar", "primary": true,
        "url": "https://cdn.modrinth.com/b.jar", "size": 1, "hashes": {"sha1": sha1, "sha512": "0"}}]});
    let api = "https://api.modrinth.com/v2";
    s.transport.route(
        &format!("{api}/version_files"),
        200,
        json!({sha1: version}).to_string(),
    );
    s.transport.route(
        &format!("{api}/projects?ids=%5B%22BBB%22%5D"),
        200,
        json!([{"id": "BBB", "slug": "b", "title": "B", "project_type": "mod"}]).to_string(),
    );
    let known = s.launcher.recognise(&done.profile).unwrap();
    assert_eq!(known.known, 1, "{known:?}");
    let packs = s.packs(&done);
    assert_eq!(
        packs[0].record.off.as_ref().unwrap().alone,
        ["modrinth:BBB"]
    );
    assert_eq!(packs[0].members.len(), 2);
    let mods = s.launcher.mods(&done.profile).unwrap();
    let on = ferrite_modpack::installed::plan_switch(&mods, &packs[0].key, true).unwrap();
    assert_eq!(on.files, ["a.jar"]);
}

#[test]
fn a_modpack_of_curseforge() {
    let s = Setup::new();
    let (a, look, light) = (
        jar("a"),
        zip(&[("pack.mcmeta", b"{}")]),
        zip(&[("shaders/x.fsh", b"")]),
    );
    let odd = zip(&[("x", b"")]);
    let mut names = Vec::new();
    for (id, name, bytes) in [
        (1u32, "a.jar", &a),
        (2, "look.zip", &look),
        (3, "light.zip", &light),
        (4, "odd.zip", &odd),
        (5, "manual.jar", &vec![1]),
    ] {
        let sha1 = bytes_sha1(bytes);
        if id != 5 {
            s.downloaded(bytes, name.rsplit('.').next().unwrap());
        }
        let hex = |i: usize| u8::from_str_radix(&sha1[2 * i..2 * i + 2], 16).unwrap();
        names.extend([0; 4]);
        names.extend((27 + name.len() as u32).to_le_bytes());
        names.extend(id.to_le_bytes());
        names.extend((0..20).map(hex));
        names.push(0);
        names.extend((name.len() as u16).to_le_bytes());
        names.extend(name.as_bytes());
    }
    s.write("contentmeta/cached_curseforge_info.dat", &names);
    let files: Vec<_> = (1..=6)
        .map(|id| json!({"projectID": 10 + id, "fileID": id, "required": true}))
        .collect();
    let manifest = json!({"manifestType": "minecraftModpack", "manifestVersion": 1, "name": "CF",
        "version": "1", "minecraft": {"version": "1.21.1", "modLoaders": [{"id": "fabric-0.16.9", "primary": true}]},
        "files": files, "overrides": "overrides"});
    let pack = zip(&[("manifest.json", manifest.to_string().as_bytes())]);
    s.game("mods/cf.zip", &pack);
    s.game("mods/data.zip", &odd);

    let (plan, _) = s.plan(|_| {});
    let unknown = Reason::Unreadable("it is not known what kind of file it is".into());
    assert_eq!(
        left(&plan),
        [
            ("odd.zip".to_owned(), unknown),
            ("CurseForge file 6".to_owned(), Reason::NotDownloaded),
            ("mods/manual.jar".to_owned(), Reason::NotDownloaded),
        ]
    );
    assert_eq!(plan.packs[0].missing, 2);
    let (done, game) = s.migrate(|_| {});
    // A zip that is no modpack stays what it is.
    assert_eq!(
        names_in(&game.join("mods")),
        ["a.jar", "data.zip", "own.jar"]
    );
    assert_eq!(names_in(&game.join("resourcepacks")), ["look.zip"]);
    assert_eq!(names_in(&game.join("shaderpacks")), ["light.zip"]);
    assert_eq!(s.packs(&done)[0].members.len(), 1);
}

#[test]
fn mods_that_are_there_twice() {
    let s = Setup::new();
    let (own, a, b) = (jar("own"), jar("a"), jar("b"));
    for bytes in [&own, &a, &b] {
        s.downloaded(bytes, "jar");
    }
    let named: [(&str, &[u8]); 3] = [
        ("mods/own.jar", &own),
        ("mods/A.jar", &a),
        ("mods/b.jar", &b),
    ];
    s.game("mods/1.mrpack", &s.mrpack("One", &named, &[]));
    s.game("mods/2.mrpack", &s.mrpack("Two", &named[2..], &[]));
    s.game("mods/a.jar.disabled", b"off");
    let (done, game) = s.migrate(|_| {});
    assert_eq!(names_in(&game.join("mods")), ["A.jar", "b.jar", "own.jar"]);
    let packs = s.packs(&done);
    let counts: Vec<usize> = packs.iter().map(|p| p.members.len()).collect();
    assert_eq!(counts, [2, 0]);
    // The mod that both have stays when the first pack goes.
    let mods = s.launcher.mods(&done.profile).unwrap();
    let plan = ferrite_modpack::installed::plan_remove(&mods, &packs[0].key).unwrap();
    ferrite_modpack::installed::remove(&mods, &plan).unwrap();
    assert_eq!(names_in(&game.join("mods")), ["b.jar", "own.jar"]);
    assert_eq!(s.packs(&done)[0].members[0].file, "b.jar");
}

#[test]
fn only_what_was_chosen() {
    let s = Setup::new();
    let a = jar("a");
    s.downloaded(&a, "jar");
    let inside: [(&str, &[u8]); 2] = [
        ("overrides/config/a.txt", b"x"),
        ("overrides/servers.dat", b"x"),
    ];
    s.game(
        "mods/1.mrpack",
        &s.mrpack("One", &[("mods/a.jar", &a)], &inside),
    );
    let (plan, _) = s.plan(|c| {
        c.parts.remove(&Part::Mods);
    });
    assert_eq!(plan.modpacks().count(), 0);
    let (_, game) = s.migrate(|c| {
        c.parts.remove(&Part::Mods);
    });
    let is_there = |path: &str| game.join(path).exists();
    assert!(is_there("servers.dat"));
    assert!(!is_there("mods") && !is_there("config"));
    assert!(PackRecords::read(&game).unwrap().is_empty());
}

#[test]
fn a_pack_with_a_bad_path_stays_behind() {
    let s = Setup::new();
    let pack = s.mrpack("Bad", &[], &[("overrides/../../x", b"x")]);
    s.game("mods/1.mrpack", &pack);
    let (plan, _) = s.plan(|_| {});
    assert!(plan.packs.is_empty());
    assert!(matches!(
        &left(&plan)[..],
        [(path, Reason::Unreadable(_))] if path == "mods/1.mrpack"
    ));
    let (_, game) = s.migrate(|_| {});
    assert_eq!(names_in(&game.join("mods")), ["own.jar"]);
}
