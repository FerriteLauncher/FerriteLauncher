use std::collections::HashMap;
use std::io::Write;
use std::sync::Mutex;

use crate::model::ModFile;
use ferrite_net::Client;
use ferrite_net::download::bytes_sha1;
use ferrite_net::memory::MemoryTransport;

use super::*;

/// In-memory pack source.
#[derive(Default)]
struct FakeProvider {
    projects: Mutex<HashMap<String, (PackKind, Project)>>,
    versions: Mutex<Vec<ModVersion>>,
}

impl PackProvider for FakeProvider {
    fn source(&self) -> ModSource {
        ModSource::Modrinth
    }

    fn search_packs(&self, query: &PackQuery) -> Result<SearchPage, ProviderError> {
        let text = query.text.to_lowercase();
        let versions = self.versions.lock().unwrap();
        let mut hits: Vec<Project> = self
            .projects
            .lock()
            .unwrap()
            .values()
            .filter(|(k, p)| {
                *k == query.kind
                    && p.title.to_lowercase().contains(&text)
                    && versions.iter().any(|v| {
                        v.project_id == p.id && k.accepts(v, query.game_version.as_deref())
                    })
            })
            .map(|(_, p)| p.clone())
            .collect();
        hits.sort_by(|a, b| a.id.cmp(&b.id));
        Ok(SearchPage {
            total: Some(hits.len() as u64),
            hits,
        })
    }

    fn pack_project(&self, kind: PackKind, id_or_slug: &str) -> Result<Project, ProviderError> {
        self.projects
            .lock()
            .unwrap()
            .values()
            .find(|(k, p)| {
                *k == kind && (p.id == id_or_slug || p.slug.as_deref() == Some(id_or_slug))
            })
            .map(|(_, p)| p.clone())
            .ok_or_else(|| ProviderError::NotFound(id_or_slug.into()))
    }

    fn pack_versions(
        &self,
        kind: PackKind,
        project_id: &str,
        game_version: Option<&str>,
    ) -> Result<Vec<ModVersion>, ProviderError> {
        Ok(self
            .versions
            .lock()
            .unwrap()
            .iter()
            .filter(|v| v.project_id == project_id && kind.accepts(v, game_version))
            .cloned()
            .collect())
    }

    fn pack_version(
        &self,
        project_id: &str,
        version_id: &str,
    ) -> Result<ModVersion, ProviderError> {
        self.versions
            .lock()
            .unwrap()
            .iter()
            .find(|v| v.project_id == project_id && v.id == version_id)
            .cloned()
            .ok_or_else(|| ProviderError::NotFound(version_id.into()))
    }
}

struct Env {
    _dir: tempfile::TempDir,
    root: PathBuf,
    game: PathBuf,
    net: Arc<MemoryTransport>,
    fake: Arc<FakeProvider>,
    manager: PackManager,
}

fn env() -> Env {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().to_owned();
    let game = root.join("game");
    let net = Arc::new(MemoryTransport::new());
    let fake = Arc::new(FakeProvider::default());
    let downloader = Downloader::new(Client::new(net.clone()))
        .retries(0)
        .retry_delay(std::time::Duration::ZERO);
    let manager = PackManager::new(
        &game,
        "1.21.1",
        vec![fake.clone() as Arc<dyn PackProvider>],
        downloader,
    );
    Env {
        _dir: dir,
        root,
        game,
        net,
        fake,
        manager,
    }
}

impl Env {
    fn project(&self, kind: PackKind, id: &str, title: &str) {
        self.fake.projects.lock().unwrap().insert(
            id.to_owned(),
            (
                kind,
                Project {
                    source: ModSource::Modrinth,
                    id: id.into(),
                    slug: Some(title.to_lowercase()),
                    title: title.into(),
                    summary: String::new(),
                    author: None,
                    downloads: 0,
                    page_url: Some(format!("https://site/{id}")),
                    icon_url: Some(format!("https://site/{id}/icon.png")),
                    server: None,
                },
            ),
        );
    }

    /// Add a version whose file is served by the fake network.
    fn version(&self, project: &str, id: &str, date: &str, games: &[&str], loaders: &[&str]) {
        let body = format!("zip of {project} {id}");
        let url = format!("https://cdn/{project}/{id}.zip");
        self.net.route(&url, 200, body.clone());
        self.fake.versions.lock().unwrap().push(ModVersion {
            source: ModSource::Modrinth,
            project_id: project.into(),
            id: id.into(),
            name: id.into(),
            version_number: id.into(),
            channel: Channel::Release,
            game_versions: games.iter().map(|s| s.to_string()).collect(),
            loaders: loaders.iter().map(|s| s.to_string()).collect(),
            published: date.into(),
            file: ModFile {
                file_name: format!("{project}-{id}.zip"),
                url: Some(url),
                sha1: Some(bytes_sha1(body.as_bytes())),
                size: Some(body.len() as u64),
            },
            dependencies: vec![],
        });
    }

    fn add(&self, kind: PackKind, project: &str) -> Vec<InstalledPack> {
        let plan = self
            .manager
            .plan_add(&AddRequest::new(kind, ModSource::Modrinth, project))
            .unwrap();
        self.manager
            .apply(&plan, &CancelToken::new(), &|_| {})
            .unwrap()
    }
}

fn zip_with(names: &[&str]) -> Vec<u8> {
    let mut zip = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
    for n in names {
        zip.start_file(*n, zip::write::SimpleFileOptions::default())
            .unwrap();
        zip.write_all(b"x").unwrap();
    }
    zip.finish().unwrap().into_inner()
}

#[test]
fn adds_resource_pack_and_shader_into_their_folders() {
    let e = env();
    e.project(PackKind::ResourcePack, "RP", "Faithful");
    e.version("RP", "a", "2024-01", &["1.21.1"], &["minecraft"]);
    e.version("RP", "b", "2024-02", &["1.21.4"], &["minecraft"]);
    e.project(PackKind::Shader, "SH", "Complementary");
    e.version("SH", "s1", "2024-01", &["1.21.1"], &["iris", "optifine"]);
    e.version("SH", "s2", "2024-03", &["1.21.1"], &["canvas"]);

    let rp = e.add(PackKind::ResourcePack, "faithful");
    assert_eq!(rp[0].version_id, "a", "the 1.21.4 version does not fit");
    assert_eq!(rp[0].game_version.as_deref(), Some("1.21.1"));
    assert!(e.game.join("resourcepacks/RP-a.zip").is_file());
    let sh = e.add(PackKind::Shader, "SH");
    assert_eq!(sh[0].version_id, "s1", "the Canvas version is not for Iris");
    assert!(e.game.join("shaderpacks/SH-s1.zip").is_file());

    let manifest = e.manager.manifest().unwrap();
    assert_eq!(manifest.packs.len(), 2);
    assert_eq!(manifest.of_kind(PackKind::Shader).count(), 1);

    // Adding again changes nothing.
    let plan = e
        .manager
        .plan_add(&AddRequest::new(
            PackKind::Shader,
            ModSource::Modrinth,
            "SH",
        ))
        .unwrap();
    assert!(plan.is_empty());
    assert_eq!(plan.unchanged.len(), 1);
}

#[test]
fn any_version_and_wrong_kind() {
    let e = env();
    e.project(PackKind::ResourcePack, "RP", "Faithful");
    e.version("RP", "b", "2024-02", &["1.21.4"], &["minecraft"]);
    let err = e
        .manager
        .plan_add(&AddRequest::new(
            PackKind::ResourcePack,
            ModSource::Modrinth,
            "RP",
        ))
        .unwrap_err();
    assert!(err.to_string().contains("for Minecraft 1.21.1"), "{err}");
    let mut req = AddRequest::new(PackKind::ResourcePack, ModSource::Modrinth, "RP");
    req.any_version = true;
    let plan = e.manager.plan_add(&req).unwrap();
    assert_eq!(plan.packs[0].game_version, None);
    assert!(matches!(
        e.manager.plan_add(&AddRequest::new(
            PackKind::Shader,
            ModSource::Modrinth,
            "RP"
        )),
        Err(PacksError::Provider { .. })
    ));
    req.version = Some("b".into());
    req.any_version = false;
    assert!(matches!(
        e.manager.plan_add(&req),
        Err(PacksError::WrongVersion { .. })
    ));
}

#[test]
fn updates_replace_the_old_file() {
    let e = env();
    e.project(PackKind::Shader, "SH", "Shader");
    e.version("SH", "s1", "2024-01", &["1.21.1"], &["iris"]);
    e.add(PackKind::Shader, "SH");
    assert!(e.manager.check_updates(None).unwrap().updates.is_empty());

    e.version("SH", "s2", "2024-05", &["1.21.1"], &["iris"]);
    let check = e.manager.check_updates(Some(PackKind::Shader)).unwrap();
    assert_eq!(check.updates.len(), 1);
    assert!(
        e.manager
            .check_updates(Some(PackKind::ResourcePack))
            .unwrap()
            .updates
            .is_empty()
    );
    let plan = e.manager.plan_update(&check.updates).unwrap();
    assert_eq!(plan.packs[0].replaces.as_ref().unwrap().version_id, "s1");
    e.manager
        .apply(&plan, &CancelToken::new(), &|_| {})
        .unwrap();
    assert!(!e.game.join("shaderpacks/SH-s1.zip").exists());
    assert!(e.game.join("shaderpacks/SH-s2.zip").is_file());
    let m = e.manager.manifest().unwrap();
    assert_eq!(m.packs.len(), 1);
    assert_eq!(m.packs[0].version_id, "s2");
}

#[test]
fn updates_follow_a_new_minecraft_version() {
    let e = env();
    e.project(PackKind::ResourcePack, "RP", "Pack");
    e.version("RP", "a", "2024-01", &["1.21.1"], &["minecraft"]);
    e.add(PackKind::ResourcePack, "RP");
    let moved = PackManager::new(
        &e.game,
        "1.21.4",
        vec![e.fake.clone() as Arc<dyn PackProvider>],
        Downloader::new(Client::new(e.net.clone())),
    );
    let check = moved.check_updates(None).unwrap();
    assert!(check.updates.is_empty());
    assert_eq!(check.no_fit.len(), 1, "nothing for 1.21.4 yet");
    e.version("RP", "b", "2024-02", &["1.21.4"], &["minecraft"]);
    let check = moved.check_updates(None).unwrap();
    assert_eq!(check.updates[0].latest.id, "b");
    let plan = moved.plan_update(&check.updates).unwrap();
    assert_eq!(plan.packs[0].game_version.as_deref(), Some("1.21.4"));
}

#[test]
fn hand_added_files_are_listed_and_protected() {
    let e = env();
    let dir = e.game.join("shaderpacks");
    fs::create_dir_all(dir.join("Unzipped")).unwrap();
    fs::write(dir.join("Mine.zip"), b"x").unwrap();
    fs::write(dir.join("Mine.zip.txt"), b"settings").unwrap();
    fs::write(dir.join(".hidden.zip"), b"x").unwrap();
    e.project(PackKind::Shader, "SH", "Shader");
    e.version("SH", "s1", "2024-01", &["1.21.1"], &["iris"]);
    e.add(PackKind::Shader, "SH");

    let local = e.manager.local_packs(PackKind::Shader).unwrap();
    let names: Vec<_> = local.iter().map(|l| (l.name.as_str(), l.is_dir)).collect();
    assert_eq!(names, [("Mine.zip", false), ("Unzipped", true)]);

    // A download may not take the name of a hand-added file.
    e.project(PackKind::Shader, "MI", "Mine");
    let first = e.fake.versions.lock().unwrap()[0].clone();
    e.fake.versions.lock().unwrap().push(ModVersion {
        file: ModFile {
            file_name: "Mine.zip".into(),
            url: Some("https://cdn/x".into()),
            sha1: None,
            size: None,
        },
        project_id: "MI".into(),
        ..first
    });
    let err = e
        .manager
        .plan_add(&AddRequest::new(
            PackKind::Shader,
            ModSource::Modrinth,
            "MI",
        ))
        .unwrap_err();
    assert!(matches!(err, PacksError::FileConflict { .. }), "{err}");

    // Removing: by record, by exact local name, never a folder.
    assert!(matches!(
        e.manager.remove(PackKind::Shader, "Unzipped", None),
        Err(PacksError::LocalFolder { .. })
    ));
    assert!(matches!(
        e.manager.remove(PackKind::Shader, "mine.zip", None),
        Err(PacksError::NotInstalled { .. })
    ));
    assert!(matches!(
        e.manager
            .remove(PackKind::Shader, "Mine.zip", None)
            .unwrap(),
        RemovedPack::Local(_)
    ));
    assert!(!dir.join("Mine.zip").exists());
    assert!(matches!(
        e.manager.remove(PackKind::Shader, "shader", None).unwrap(),
        RemovedPack::Recorded(_)
    ));
    assert!(!dir.join("SH-s1.zip").exists());
    assert!(e.manager.manifest().unwrap().packs.is_empty());
}

#[test]
fn a_failed_download_leaves_nothing_behind() {
    let e = env();
    e.project(PackKind::ResourcePack, "RP", "Pack");
    e.version("RP", "a", "2024-01", &["1.21.1"], &["minecraft"]);
    e.fake.versions.lock().unwrap()[0].file.sha1 = Some("0".repeat(40));
    let plan = e
        .manager
        .plan_add(&AddRequest::new(
            PackKind::ResourcePack,
            ModSource::Modrinth,
            "RP",
        ))
        .unwrap();
    assert!(
        e.manager
            .apply(&plan, &CancelToken::new(), &|_| {})
            .is_err()
    );
    assert!(!e.game.join("resourcepacks/RP-a.zip").exists());
    assert!(!e.manager.manifest_path().exists());
}

#[test]
fn files_without_download_url_are_refused() {
    let e = env();
    e.project(PackKind::Shader, "SH", "Shader");
    e.version("SH", "s1", "2024-01", &["1.21.1"], &["iris"]);
    e.fake.versions.lock().unwrap()[0].file.url = None;
    let err = e
        .manager
        .plan_add(&AddRequest::new(
            PackKind::Shader,
            ModSource::Modrinth,
            "SH",
        ))
        .unwrap_err();
    assert!(err.to_string().contains("shaderpacks folder"), "{err}");
}

#[test]
fn adds_local_zip_files_with_a_content_check() {
    let e = env();
    let rp = e.root.join("My Pack.zip");
    fs::write(&rp, zip_with(&["pack.mcmeta", "assets/x.png"])).unwrap();
    let added = e.manager.add_local(PackKind::ResourcePack, &rp).unwrap();
    assert_eq!(added.file_name, "My Pack.zip");
    assert_eq!(added.warning, None);
    assert!(e.game.join("resourcepacks/My Pack.zip").is_file());
    assert!(matches!(
        e.manager.add_local(PackKind::ResourcePack, &rp),
        Err(PacksError::FileConflict { .. })
    ));
    assert_eq!(
        e.manager.local_packs(PackKind::ResourcePack).unwrap().len(),
        1
    );

    let nested = e.root.join("nested.zip");
    fs::write(&nested, zip_with(&["My Shader/shaders/final.fsh"])).unwrap();
    let added = e.manager.add_local(PackKind::Shader, &nested).unwrap();
    assert!(added.warning.unwrap().contains("inside another folder"));

    let shader = e.root.join("shader.zip");
    fs::write(&shader, zip_with(&["shaders/final.fsh"])).unwrap();
    let w = check_contents(&shader, PackKind::ResourcePack).unwrap();
    assert!(w.contains("shader pack"), "{w}");
    assert_eq!(check_contents(&shader, PackKind::Shader), None);

    let not_zip = e.root.join("pack.rar");
    fs::write(&not_zip, b"x").unwrap();
    assert!(matches!(
        e.manager.add_local(PackKind::ResourcePack, &not_zip),
        Err(PacksError::NotAZip(_))
    ));
    let broken = e.root.join("broken.zip");
    fs::write(&broken, b"not a zip").unwrap();
    assert!(
        check_contents(&broken, PackKind::Shader)
            .unwrap()
            .contains("could not be read")
    );
}

#[test]
fn a_pack_becomes_a_zip_whatever_it_was() {
    let e = env();
    let kind = PackKind::ResourcePack;
    let (zip, folder) = (e.root.join("Look.zip"), e.root.join("Look"));
    let bytes = zip_with(&["In/pack.mcmeta", "In/assets/a.png", "read me.txt"]);
    fs::write(&zip, &bytes).unwrap();
    fs::create_dir_all(folder.join("assets")).unwrap();
    fs::write(folder.join("pack.mcmeta"), "x").unwrap();
    let go_on = |_| true;
    let add = |tree: Tree, is_whole_zip| {
        let pack = FoundPack { tree, is_whole_zip };
        let is_own = e.manager.name_for(kind, &pack).unwrap().1;
        (e.manager.add_found(kind, &pack, &go_on).unwrap(), is_own)
    };
    // One folder down in a zip, where the game does not find it.
    let inner = Tree::read(&zip).unwrap().sub("In").unwrap();
    let added = add(inner, false);
    assert_eq!(added, ("Look.zip".to_owned(), true));
    let there = e.manager.dir(kind).join("Look.zip");
    assert_eq!(check_contents(&there, kind), None);
    let files = Tree::read(&there).unwrap();
    assert_eq!(files.files().count(), 2);
    // A folder. What has the name stays.
    let added = add(Tree::read(&folder).unwrap(), false);
    assert_eq!(added, ("Look (2).zip".to_owned(), false));

    assert_eq!(e.manager.same_file(kind, &zip).unwrap(), None);
    assert_eq!(add(Tree::read(&zip).unwrap(), true).0, "Look (3).zip");
    let copy = fs::read(e.manager.dir(kind).join("Look (3).zip")).unwrap();
    assert_eq!(copy, bytes);
    let same = e.manager.same_file(kind, &zip).unwrap();
    assert_eq!(same.as_deref(), Some("Look (3).zip"));
    let names = fs::read_dir(e.manager.dir(kind)).unwrap();
    assert_eq!(names.count(), 3);
}

#[test]
fn a_pack_gets_a_name_that_can_be_a_file() {
    let long = "日本語".repeat(50);
    for name in ["§aLook/1", "a:b", "..", "", "con", "Look v1.2", &long] {
        let safe = safe_stem(name);
        assert!(is_safe_pack_name(&format!("{safe}.zip")), "{name}: {safe}");
    }
    assert_eq!(safe_stem("Look v1.2"), "Look v1.2");
}

#[test]
fn search_uses_the_profile_version_unless_asked() {
    let e = env();
    e.project(PackKind::ResourcePack, "RP", "Faithful");
    e.version("RP", "b", "2024-02", &["1.21.4"], &["minecraft"]);
    let none = e
        .manager
        .search(
            PackKind::ResourcePack,
            ModSource::Modrinth,
            "faith",
            10,
            0,
            false,
        )
        .unwrap();
    assert!(none.hits.is_empty());
    let any = e
        .manager
        .search(
            PackKind::ResourcePack,
            ModSource::Modrinth,
            "faith",
            10,
            0,
            true,
        )
        .unwrap();
    assert_eq!(any.hits.len(), 1);
    assert!(matches!(
        e.manager.search(
            PackKind::ResourcePack,
            ModSource::CurseForge,
            "x",
            1,
            0,
            false
        ),
        Err(PacksError::NoProvider(_))
    ));
}

#[test]
fn adds_several_packs_as_one_plan() {
    let e = env();
    e.project(PackKind::ResourcePack, "RP", "Faithful");
    e.version("RP", "a", "2024-01", &["1.21.1"], &["minecraft"]);
    e.project(PackKind::ResourcePack, "R2", "Stay True");
    e.version("R2", "b", "2024-01", &["1.21.1"], &["minecraft"]);
    e.add(PackKind::ResourcePack, "RP");

    let req = |id: &str| AddRequest::new(PackKind::ResourcePack, ModSource::Modrinth, id);
    let plan = e
        .manager
        .plan_add_many(&[req("R2"), req("RP"), req("stay true")])
        .unwrap();
    let titles: Vec<_> = plan
        .packs
        .iter()
        .map(|p| p.project.title.as_str())
        .collect();
    assert_eq!(titles, ["Stay True"], "asked for twice, planned once");
    assert_eq!(plan.unchanged.len(), 1);
    assert_eq!(plan.unchanged[0].title, "Faithful");

    // A pack without a fitting version stops the whole plan, by name.
    e.project(PackKind::ResourcePack, "OLD", "Old Pack");
    e.version("OLD", "o", "2020-01", &["1.16.5"], &["minecraft"]);
    let err = e
        .manager
        .plan_add_many(&[req("R2"), req("OLD")])
        .unwrap_err();
    assert!(err.to_string().contains("Old Pack"), "{err}");
}
