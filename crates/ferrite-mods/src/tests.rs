use std::collections::HashMap;
use std::sync::Mutex;

use ferrite_download::bytes_sha1;
use ferrite_net::Client;
use ferrite_net::memory::MemoryTransport;

use super::*;

/// In-memory mod source.
#[derive(Default)]
struct FakeProvider {
    projects: Mutex<HashMap<String, Project>>,
    versions: Mutex<Vec<ModVersion>>,
}

impl FakeProvider {
    fn project(&self, id: &str, title: &str) {
        self.projects.lock().unwrap().insert(
            id.to_owned(),
            Project {
                source: ModSource::Modrinth,
                id: id.into(),
                slug: Some(title.to_lowercase()),
                title: title.into(),
                summary: String::new(),
                author: None,
                downloads: 0,
                page_url: Some(format!("https://site/{id}")),
            },
        );
    }

    fn version(&self, v: ModVersion) {
        self.versions.lock().unwrap().push(v);
    }
}

impl ModProvider for FakeProvider {
    fn source(&self) -> ModSource {
        ModSource::Modrinth
    }

    fn search(&self, query: &SearchQuery) -> Result<SearchPage, ProviderError> {
        let hits: Vec<Project> = self
            .projects
            .lock()
            .unwrap()
            .values()
            .filter(|p| p.title.to_lowercase().contains(&query.text.to_lowercase()))
            .cloned()
            .collect();
        Ok(SearchPage {
            total: Some(hits.len() as u64),
            hits,
        })
    }

    fn project(&self, id_or_slug: &str) -> Result<Project, ProviderError> {
        self.projects
            .lock()
            .unwrap()
            .values()
            .find(|p| p.id == id_or_slug || p.slug.as_deref() == Some(id_or_slug))
            .cloned()
            .ok_or_else(|| ProviderError::NotFound(id_or_slug.into()))
    }

    fn versions(
        &self,
        project_id: &str,
        target: &Target,
    ) -> Result<Vec<ModVersion>, ProviderError> {
        Ok(self
            .versions
            .lock()
            .unwrap()
            .iter()
            .filter(|v| v.project_id == project_id && v.supports(target))
            .cloned()
            .collect())
    }

    fn version(&self, project_id: &str, version_id: &str) -> Result<ModVersion, ProviderError> {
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
    game: PathBuf,
    net: Arc<MemoryTransport>,
    fake: Arc<FakeProvider>,
    manager: ModManager,
}

fn env() -> Env {
    let dir = tempfile::tempdir().unwrap();
    let game = dir.path().join("game");
    let net = Arc::new(MemoryTransport::new());
    let fake = Arc::new(FakeProvider::default());
    let downloader = Downloader::new(Client::new(net.clone()))
        .retries(0)
        .retry_delay(std::time::Duration::ZERO);
    let manager = ModManager::new(
        &game,
        Target::new("1.21.1", ModLoader::Fabric),
        vec![fake.clone() as Arc<dyn ModProvider>],
        downloader,
    );
    Env {
        _dir: dir,
        game,
        net,
        fake,
        manager,
    }
}

impl Env {
    /// Add a version whose file is served by the fake network.
    fn version(&self, project: &str, id: &str, date: &str, deps: &[(&str, DependencyKind)]) {
        let body = format!("jar of {project} {id}");
        let url = format!("https://cdn/{project}/{id}.jar");
        self.net.route(&url, 200, body.clone());
        self.fake.version(ModVersion {
            source: ModSource::Modrinth,
            project_id: project.into(),
            id: id.into(),
            name: id.into(),
            version_number: id.into(),
            channel: Channel::Release,
            game_versions: vec!["1.21.1".into()],
            loaders: vec!["fabric".into()],
            published: date.into(),
            file: ModFile {
                file_name: format!("{project}-{id}.jar"),
                url: Some(url),
                sha1: Some(bytes_sha1(body.as_bytes())),
                size: Some(body.len() as u64),
            },
            dependencies: deps
                .iter()
                .map(|(p, kind)| Dependency {
                    project_id: (*p).into(),
                    version_id: None,
                    kind: *kind,
                })
                .collect(),
        });
    }

    fn install(&self, project: &str) -> Result<InstallPlan> {
        let plan = self
            .manager
            .plan_install(&InstallRequest::new(ModSource::Modrinth, project))?;
        self.manager.apply(&plan, &CancelToken::new(), &|_| {})?;
        Ok(plan)
    }

    fn mod_file(&self, name: &str) -> PathBuf {
        self.game.join("mods").join(name)
    }
}

fn titles(plan: &InstallPlan) -> Vec<String> {
    plan.mods.iter().map(|m| m.project.title.clone()).collect()
}

#[test]
fn installs_with_required_dependencies() {
    let e = env();
    e.fake.project("A", "Alpha");
    e.fake.project("LIB", "Lib");
    e.fake.project("OPT", "Extra");
    e.version(
        "A",
        "a1",
        "2024-01",
        &[
            ("LIB", DependencyKind::Required),
            ("OPT", DependencyKind::Optional),
        ],
    );
    e.version("LIB", "l1", "2024-01", &[]);
    e.version("OPT", "o1", "2024-01", &[]);

    let plan = e.install("alpha").unwrap();
    assert_eq!(titles(&plan), ["Alpha", "Lib"]);
    assert_eq!(
        plan.optional,
        [(ModSource::Modrinth, "OPT".to_owned(), "Alpha".to_owned())]
    );
    assert!(e.mod_file("A-a1.jar").is_file());
    assert!(e.mod_file("LIB-l1.jar").is_file());

    let manifest = e.manager.manifest().unwrap();
    assert_eq!(manifest.mods.len(), 2);
    assert!(manifest.get(ModSource::Modrinth, "A").unwrap().explicit);
    let lib = manifest.get(ModSource::Modrinth, "LIB").unwrap();
    assert!(!lib.explicit);
    assert_eq!(lib.target, Target::new("1.21.1", ModLoader::Fabric));

    // Installing again changes nothing.
    let again = e
        .manager
        .plan_install(&InstallRequest::new(ModSource::Modrinth, "A"))
        .unwrap();
    assert!(again.is_empty());
    assert_eq!(again.unchanged.len(), 1);
}

#[test]
fn asking_for_a_dependency_marks_it_explicit() {
    let e = env();
    e.fake.project("A", "Alpha");
    e.fake.project("LIB", "Lib");
    e.version("A", "a1", "1", &[("LIB", DependencyKind::Required)]);
    e.version("LIB", "l1", "1", &[]);
    e.install("A").unwrap();
    let plan = e.install("LIB").unwrap();
    assert_eq!(titles(&plan), ["Lib"]);
    assert!(
        e.manager
            .manifest()
            .unwrap()
            .get(ModSource::Modrinth, "LIB")
            .unwrap()
            .explicit
    );
}

#[test]
fn refuses_mods_without_a_fitting_version() {
    let e = env();
    e.fake.project("A", "Alpha");
    let err = e.install("A").unwrap_err();
    assert!(
        matches!(err, ModsError::NoCompatibleVersion { .. }),
        "{err}"
    );
}

#[test]
fn refuses_files_that_may_not_be_downloaded() {
    let e = env();
    e.fake.project("A", "Alpha");
    e.version("A", "a1", "1", &[]);
    e.fake.versions.lock().unwrap()[0].file.url = None;
    let err = e.install("A").unwrap_err();
    assert!(matches!(err, ModsError::NotDownloadable { .. }), "{err}");
    assert!(err.to_string().contains("https://site/A"), "{err}");
}

#[test]
fn refuses_unsafe_file_names() {
    let e = env();
    e.fake.project("A", "Alpha");
    e.version("A", "a1", "1", &[]);
    e.fake.versions.lock().unwrap()[0].file.file_name = "../../evil.jar".into();
    let err = e.install("A").unwrap_err();
    assert!(matches!(err, ModsError::UnsafeFileName { .. }), "{err}");
}

#[test]
fn refuses_incompatible_mods() {
    let e = env();
    e.fake.project("A", "Alpha");
    e.fake.project("B", "Beta");
    e.version("A", "a1", "1", &[]);
    e.version("B", "b1", "1", &[("A", DependencyKind::Incompatible)]);
    e.install("A").unwrap();
    let err = e.install("B").unwrap_err();
    assert!(matches!(err, ModsError::Incompatible { .. }), "{err}");
}

#[test]
fn keeps_files_the_user_placed() {
    let e = env();
    e.fake.project("A", "Alpha");
    e.version("A", "a1", "1", &[]);
    fs::create_dir_all(e.game.join("mods")).unwrap();
    fs::write(e.mod_file("A-a1.jar"), "my own build").unwrap();
    let err = e.install("A").unwrap_err();
    assert!(matches!(err, ModsError::FileConflict { .. }), "{err}");
    assert_eq!(
        fs::read_to_string(e.mod_file("A-a1.jar")).unwrap(),
        "my own build"
    );
    assert_eq!(e.manager.untracked_files().unwrap(), ["A-a1.jar"]);

    // The same file (matching checksum) is adopted instead.
    fs::write(e.mod_file("A-a1.jar"), "jar of A a1").unwrap();
    e.install("A").unwrap();
    assert!(e.manager.untracked_files().unwrap().is_empty());
}

#[test]
fn bad_checksum_leaves_nothing_behind() {
    let e = env();
    e.fake.project("A", "Alpha");
    e.fake.project("LIB", "Lib");
    e.version("A", "a1", "1", &[("LIB", DependencyKind::Required)]);
    e.version("LIB", "l1", "1", &[]);
    e.net.route("https://cdn/LIB/l1.jar", 200, "tampered");
    let err = e.install("A").unwrap_err();
    assert!(matches!(err, ModsError::Download(_)), "{err}");
    assert!(!e.mod_file("A-a1.jar").exists());
    assert!(!e.mod_file("LIB-l1.jar").exists());
    assert!(e.manager.manifest().unwrap().mods.is_empty());
}

#[test]
fn updates_replace_old_files() {
    let e = env();
    e.fake.project("A", "Alpha");
    e.version("A", "a1", "2024-01", &[]);
    e.install("A").unwrap();
    assert!(e.manager.check_updates().unwrap().is_empty());

    e.fake.project("LIB", "Lib");
    e.version("LIB", "l1", "2024-01", &[]);
    e.version("A", "a2", "2024-02", &[("LIB", DependencyKind::Required)]);
    let updates = e.manager.check_updates().unwrap();
    assert_eq!(updates.len(), 1);
    assert_eq!(updates[0].latest.id, "a2");
    let plan = e.manager.plan_update(&updates).unwrap();
    assert_eq!(titles(&plan), ["Alpha", "Lib"]);
    assert_eq!(plan.mods[0].replaces.as_ref().unwrap().version_id, "a1");
    e.manager
        .apply(&plan, &CancelToken::new(), &|_| {})
        .unwrap();
    assert!(!e.mod_file("A-a1.jar").exists());
    assert!(e.mod_file("A-a2.jar").is_file());
    let manifest = e.manager.manifest().unwrap();
    assert!(manifest.get(ModSource::Modrinth, "A").unwrap().explicit);
    assert_eq!(
        manifest.get(ModSource::Modrinth, "A").unwrap().requires,
        ["LIB"]
    );
}

#[test]
fn removes_with_dependency_checks() {
    let e = env();
    e.fake.project("A", "Alpha");
    e.fake.project("LIB", "Lib");
    e.version("A", "a1", "1", &[("LIB", DependencyKind::Required)]);
    e.version("LIB", "l1", "1", &[]);
    e.install("A").unwrap();

    let err = e.manager.remove("lib", None, false, false).unwrap_err();
    assert!(matches!(err, ModsError::RequiredBy { .. }), "{err}");
    assert!(matches!(
        e.manager.remove("nothing", None, false, false),
        Err(ModsError::NotInstalled(_))
    ));

    let removed = e.manager.remove("Alpha", None, false, true).unwrap();
    let names: Vec<_> = removed.mods.iter().map(|m| m.title.as_str()).collect();
    assert_eq!(names, ["Alpha", "Lib"]);
    assert!(!e.mod_file("A-a1.jar").exists());
    assert!(!e.mod_file("LIB-l1.jar").exists());
    assert!(e.manager.manifest().unwrap().mods.is_empty());
}

#[test]
fn rejects_a_tampered_manifest() {
    let e = env();
    fs::create_dir_all(&e.game).unwrap();
    let mut manifest = ModManifest::default();
    let mut entry = InstalledMod::new(
        &Project {
            source: ModSource::Modrinth,
            id: "A".into(),
            slug: None,
            title: "Alpha".into(),
            summary: String::new(),
            author: None,
            downloads: 0,
            page_url: None,
        },
        &ModVersion {
            source: ModSource::Modrinth,
            project_id: "A".into(),
            id: "a1".into(),
            name: String::new(),
            version_number: "1".into(),
            channel: Channel::Release,
            game_versions: vec![],
            loaders: vec![],
            published: String::new(),
            file: ModFile {
                file_name: "a.jar".into(),
                url: None,
                sha1: None,
                size: None,
            },
            dependencies: vec![],
        },
        e.manager.target(),
        true,
    );
    entry.file_name = "../../options.txt".into();
    manifest.mods.push(entry);
    fs::write(
        e.manager.manifest_path(),
        serde_json::to_vec(&manifest).unwrap(),
    )
    .unwrap();
    let err = e.manager.remove("Alpha", None, true, false).unwrap_err();
    assert!(matches!(err, ModsError::Manifest { .. }), "{err}");
}

#[test]
fn search_uses_the_target() {
    let e = env();
    e.fake.project("A", "Alpha");
    let page = e.manager.search(ModSource::Modrinth, "alp", 10, 0).unwrap();
    assert_eq!(page.hits.len(), 1);
    assert!(matches!(
        e.manager.search(ModSource::CurseForge, "x", 10, 0),
        Err(ModsError::NoProvider(ModSource::CurseForge))
    ));
}
