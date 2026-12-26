use std::collections::HashMap;
use std::sync::Mutex;

use ferrite_net::Client;
use ferrite_net::download::bytes_sha1;
use ferrite_net::memory::MemoryTransport;

use super::*;

mod jars;
mod switch;
mod undo;
mod versions;

/// In-memory mod source.
struct FakeProvider {
    source: ModSource,
    projects: Mutex<HashMap<String, Project>>,
    versions: Mutex<Vec<ModVersion>>,
}

impl Default for FakeProvider {
    fn default() -> Self {
        Self::new(ModSource::Modrinth)
    }
}

impl FakeProvider {
    fn new(source: ModSource) -> Self {
        Self {
            source,
            projects: Mutex::default(),
            versions: Mutex::default(),
        }
    }

    fn project(&self, id: &str, title: &str) {
        self.project_with_slug(id, title, &title.to_lowercase());
    }

    fn project_with_slug(&self, id: &str, title: &str, slug: &str) {
        self.projects.lock().unwrap().insert(
            id.to_owned(),
            Project {
                source: self.source,
                id: id.into(),
                slug: Some(slug.into()),
                title: title.into(),
                summary: String::new(),
                author: None,
                downloads: 0,
                page_url: Some(format!("https://site/{id}")),
                icon_url: Some(format!("https://site/{id}/icon.png")),
                server: None,
            },
        );
    }

    fn version(&self, v: ModVersion) {
        self.versions.lock().unwrap().push(v);
    }
}

impl ModProvider for FakeProvider {
    fn source(&self) -> ModSource {
        self.source
    }

    fn search(&self, query: &SearchQuery) -> Result<SearchPage, ProviderError> {
        let text = query.text.to_lowercase();
        let mut hits: Vec<Project> = self
            .projects
            .lock()
            .unwrap()
            .values()
            .filter(|p| {
                p.title.to_lowercase().contains(&text)
                    || p.slug
                        .as_deref()
                        .is_some_and(|s| s.contains(&text.replace('_', "-")))
            })
            .cloned()
            .collect();
        hits.sort_by(|a, b| a.id.cmp(&b.id));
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

    fn all_versions(&self, project_id: &str) -> Result<Vec<ModVersion>, ProviderError> {
        let versions = self.versions.lock().unwrap();
        let of = versions.iter().filter(|v| v.project_id == project_id);
        Ok(of.cloned().collect())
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

    fn published(
        &self,
        files: &[&Path],
    ) -> Result<Vec<Option<(Project, ModVersion)>>, ProviderError> {
        let versions = self.versions.lock().unwrap();
        let of = |file: &&Path| {
            let sha1 = bytes_sha1(&fs::read(file).unwrap());
            let mut versions = versions.iter();
            let version = versions.find(|v| v.file.sha1.as_ref() == Some(&sha1))?;
            let project = self.projects.lock().unwrap()[&version.project_id].clone();
            Some((project, version.clone()))
        };
        Ok(files.iter().map(of).collect())
    }
}

struct Env {
    _dir: tempfile::TempDir,
    game: PathBuf,
    net: Arc<MemoryTransport>,
    fake: Arc<FakeProvider>,
    /// A CurseForge stand-in; only used by [`env_two`] managers.
    cf: Arc<FakeProvider>,
    manager: ModManager,
}

fn env() -> Env {
    env_with(false)
}

/// A manager with a Modrinth and a CurseForge stand-in.
fn env_two() -> Env {
    env_with(true)
}

fn env_with(two_sources: bool) -> Env {
    let dir = tempfile::tempdir().unwrap();
    let game = dir.path().join("game");
    let net = Arc::new(MemoryTransport::new());
    let fake = Arc::new(FakeProvider::default());
    let cf = Arc::new(FakeProvider::new(ModSource::CurseForge));
    let downloader = Downloader::new(Client::new(net.clone()))
        .retries(0)
        .retry_delay(std::time::Duration::ZERO);
    let mut providers = vec![fake.clone() as Arc<dyn ModProvider>];
    if two_sources {
        providers.push(cf.clone());
    }
    let manager = ModManager::new(
        &game,
        Target::new("1.21.1", ModLoader::Fabric),
        providers,
        downloader,
    )
    .with_cache_dir(dir.path().join("cache"))
    .with_update_dir(dir.path().join("updates"));
    Env {
        _dir: dir,
        game,
        net,
        fake,
        cf,
        manager,
    }
}

/// A Fabric mod jar: `fabric.mod.json` with `depends`, plus nested jars.
fn fabric_jar(id: &str, version: &str, depends: &[(&str, &str)], nested: &[Vec<u8>]) -> Vec<u8> {
    use std::io::Write;
    let depends: serde_json::Map<String, serde_json::Value> = depends
        .iter()
        .map(|(k, v)| ((*k).to_owned(), serde_json::Value::from(*v)))
        .collect();
    let jars: Vec<serde_json::Value> = (0..nested.len())
        .map(|i| serde_json::json!({"file": format!("META-INF/jars/n{i}.jar")}))
        .collect();
    let meta = serde_json::json!({
        "schemaVersion": 1, "id": id, "version": version, "depends": depends, "jars": jars,
    });
    let mut zip = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
    let opts = zip::write::SimpleFileOptions::default();
    zip.start_file("fabric.mod.json", opts).unwrap();
    zip.write_all(meta.to_string().as_bytes()).unwrap();
    for (i, n) in nested.iter().enumerate() {
        zip.start_file(format!("META-INF/jars/n{i}.jar"), opts)
            .unwrap();
        zip.write_all(n).unwrap();
    }
    zip.finish().unwrap().into_inner()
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

    /// Add a version of a project at `fake`'s source whose file is the
    /// given jar.
    fn jar_version(
        &self,
        fake: &FakeProvider,
        project: &str,
        id: &str,
        deps: &[(&str, DependencyKind)],
        jar: Vec<u8>,
    ) {
        let url = format!("https://cdn/{}/{project}/{id}.jar", fake.source.key());
        self.net.route(&url, 200, jar.clone());
        fake.version(ModVersion {
            source: fake.source,
            project_id: project.into(),
            id: id.into(),
            name: id.into(),
            version_number: id.into(),
            channel: Channel::Release,
            game_versions: vec!["1.21.1".into()],
            loaders: vec!["fabric".into()],
            published: "2024-01".into(),
            file: ModFile {
                file_name: format!("{project}-{id}.jar"),
                url: Some(url),
                sha1: Some(bytes_sha1(&jar)),
                size: Some(jar.len() as u64),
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
    assert_eq!(
        lib.icon_url.as_deref(),
        Some("https://site/LIB/icon.png"),
        "the icon address is kept for the list"
    );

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
    assert_eq!(
        manifest
            .get(ModSource::Modrinth, "A")
            .unwrap()
            .icon_url
            .as_deref(),
        Some("https://site/A/icon.png"),
        "an update keeps the icon address"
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
fn remove_keeps_what_it_pulled_in_unless_asked() {
    // Iris pulls in Sodium, but Sodium is one players use on its own.
    let e = env();
    e.fake.project("IRIS", "Iris");
    e.fake.project("SODIUM", "Sodium");
    e.version("IRIS", "i1", "1", &[("SODIUM", DependencyKind::Required)]);
    e.version("SODIUM", "s1", "1", &[]);
    e.install("IRIS").unwrap();

    let removed = e.manager.remove("iris", None, false, false).unwrap();
    let names: Vec<_> = removed.mods.iter().map(|m| m.title.as_str()).collect();
    assert_eq!(names, ["Iris"]);
    assert_eq!(removed.kept_unused.len(), 1);
    assert_eq!(removed.kept_unused[0].title, "Sodium");
    assert!(e.mod_file("SODIUM-s1.jar").exists());
    assert_eq!(e.manager.manifest().unwrap().mods.len(), 1);

    // Nor does a later remove of another mod with its unused libraries.
    e.fake.project("OTHER", "Other");
    e.version("OTHER", "o1", "1", &[]);
    e.install("OTHER").unwrap();
    let removed = e.manager.remove("other", None, false, true).unwrap();
    assert_eq!(removed.mods.len(), 1);
    assert!(e.mod_file("SODIUM-s1.jar").exists());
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
            icon_url: None,
            server: None,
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
    fs::create_dir_all(e.manager.manifest_path().parent().unwrap()).unwrap();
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

#[test]
fn installs_dependencies_declared_only_in_the_jar() {
    let e = env();
    e.fake.project("A", "Alpha");
    e.fake
        .project_with_slug("CC", "Cloth Config", "cloth-config");
    let alpha = fabric_jar(
        "alpha",
        "1.0",
        &[
            ("fabricloader", ">=0.15"),
            ("minecraft", "1.21.1"),
            ("cloth_config", ">=15"),
        ],
        &[],
    );
    e.jar_version(&e.fake, "A", "a1", &[], alpha);
    e.jar_version(
        &e.fake,
        "CC",
        "c1",
        &[],
        fabric_jar("cloth_config", "15.0.140", &[], &[]),
    );

    let plan = e.install("A").unwrap();
    assert_eq!(titles(&plan), ["Alpha", "Cloth Config"]);
    assert_eq!(plan.mods[1].required_by.as_deref(), Some("Alpha"));
    assert!(plan.missing.is_empty(), "{:?}", plan.missing);
    assert!(e.mod_file("CC-c1.jar").is_file());

    // The jar link keeps the dependency from being removed as unused.
    let manifest = e.manager.manifest().unwrap();
    let a = manifest.get(ModSource::Modrinth, "A").unwrap();
    assert_eq!(a.needs, [ModRef::new(ModSource::Modrinth, "CC")]);
    let err = e
        .manager
        .remove("cloth config", None, false, false)
        .unwrap_err();
    assert!(matches!(err, ModsError::RequiredBy { .. }), "{err}");

    // Files read during planning were taken from the cache, not fetched
    // twice, and the cache was emptied.
    assert_eq!(e.net.request_count("https://cdn/modrinth/A/a1.jar"), 1);
    assert_eq!(e.net.request_count("https://cdn/modrinth/CC/c1.jar"), 1);
    assert_eq!(fs::read_dir(e.manager.cache_dir()).unwrap().count(), 0);
}

#[test]
fn hand_added_jars_count_as_installed() {
    let e = env();
    e.fake.project("A", "Alpha");
    e.fake.project("FAPI", "Fabric API");
    let alpha = fabric_jar("alpha", "1.0", &[("fabric-api", "*")], &[]);
    e.jar_version(
        &e.fake,
        "A",
        "a1",
        &[("FAPI", DependencyKind::Required)],
        alpha,
    );
    e.jar_version(
        &e.fake,
        "FAPI",
        "f1",
        &[],
        fabric_jar("fabric-api", "0.116.7", &[], &[]),
    );
    fs::create_dir_all(e.game.join("mods")).unwrap();
    fs::write(
        e.mod_file("fabric-api-own-build.jar"),
        fabric_jar("fabric-api", "0.116.0", &[], &[]),
    )
    .unwrap();

    let plan = e.install("A").unwrap();
    assert_eq!(titles(&plan), ["Alpha"]);
    assert!(
        plan.notes.iter().any(
            |n| n.contains("Fabric API (needed by Alpha) is not installed")
                && n.contains("fabric-api-own-build.jar")
        ),
        "{:?}",
        plan.notes
    );
    assert!(!e.mod_file("FAPI-f1.jar").exists());
    // The unused candidate was removed from the cache.
    assert_eq!(fs::read_dir(e.manager.cache_dir()).unwrap().count(), 0);
}

#[test]
fn a_jar_that_cannot_be_read_is_not_installed_again() {
    let e = env();
    e.fake.project("A", "Alpha");
    e.fake.project("L", "Library");
    let alpha = fabric_jar("alpha", "1.0", &[("library", "*")], &[]);
    let library = fabric_jar("library", "2.0", &[], &[]);
    e.jar_version(&e.fake, "A", "a1", &[], alpha.clone());
    e.jar_version(&e.fake, "L", "l1", &[], library);
    fs::create_dir_all(e.game.join("mods")).unwrap();
    fs::write(e.mod_file("library-1.0.jar"), b"not a jar").unwrap();
    let note = "library-1.0.jar seems to have it, but could not be read";

    // Only the jar says that it needs the library.
    let plan = e.install("A").unwrap();
    assert_eq!(titles(&plan), ["Alpha"]);
    assert!(plan.missing.is_empty());
    let noted = |plan: &InstallPlan| plan.notes.iter().any(|n| n.contains(note));
    assert!(noted(&plan), "{:?}", plan.notes);

    // The source says it too.
    e.jar_version(
        &e.fake,
        "A",
        "a2",
        &[("L", DependencyKind::Required)],
        alpha,
    );
    let mut request = InstallRequest::new(ModSource::Modrinth, "A");
    request.version = Some("a2".into());
    let plan = e.manager.plan_install(&request).unwrap();
    assert_eq!(titles(&plan), ["Alpha"]);
    assert!(noted(&plan), "{:?}", plan.notes);
}

#[test]
fn bundled_mods_satisfy_requirements() {
    let e = env();
    e.fake.project("A", "Alpha");
    let lib = fabric_jar("tiny-lib", "2.0", &[], &[]);
    let alpha = fabric_jar("alpha", "1.0", &[("tiny-lib", ">=2")], &[lib]);
    e.jar_version(&e.fake, "A", "a1", &[], alpha);
    let plan = e.install("A").unwrap();
    assert_eq!(titles(&plan), ["Alpha"]);
    assert!(plan.missing.is_empty());
    assert!(plan.notes.is_empty(), "{:?}", plan.notes);
}

#[test]
fn looks_up_jar_dependencies_on_other_sources() {
    let e = env_two();
    e.fake.project("A", "Alpha");
    // Modrinth has a project with the slug, but it is another mod.
    e.fake.project_with_slug("WRONG", "Unrelated", "lib-x");
    e.jar_version(
        &e.fake,
        "WRONG",
        "w1",
        &[],
        fabric_jar("unrelated", "1", &[], &[]),
    );
    e.cf.project_with_slug("777", "Lib X", "lib-x-fabric");
    e.jar_version(
        &e.cf,
        "777",
        "9001",
        &[],
        fabric_jar("lib_x", "3.1.0", &[], &[]),
    );
    let alpha = fabric_jar("alpha", "1.0", &[("lib_x", ">=3"), ("ghost", "*")], &[]);
    e.jar_version(&e.fake, "A", "a1", &[], alpha);

    let plan = e.install("A").unwrap();
    assert_eq!(titles(&plan), ["Alpha", "Lib X"]);
    assert_eq!(plan.mods[1].project.source, ModSource::CurseForge);
    assert_eq!(plan.missing.len(), 1);
    let ghost = &plan.missing[0];
    assert_eq!(ghost.id, "ghost");
    assert_eq!(ghost.needed_by, ["Alpha"]);
    assert_eq!(ghost.searched, [ModSource::Modrinth, ModSource::CurseForge]);
    let text = ghost.to_string();
    assert!(
        text.contains("Alpha needs the mod `ghost`")
            && text.contains("not found on Modrinth or CurseForge"),
        "{text}"
    );
    assert!(!e.mod_file("WRONG-w1.jar").exists());

    let manifest = e.manager.manifest().unwrap();
    assert_eq!(
        manifest.get(ModSource::Modrinth, "A").unwrap().needs,
        [ModRef::new(ModSource::CurseForge, "777")]
    );
    // Removing Alpha also removes the CurseForge library it pulled in.
    let removed = e.manager.remove("alpha", None, false, true).unwrap();
    assert_eq!(removed.mods.len(), 2);
}

#[test]
fn the_same_mod_from_two_sources_is_installed_once() {
    let e = env_two();
    e.fake.project("A", "Alpha");
    e.fake.project("LIB", "Lib");
    e.cf.project("100", "Beta");
    e.cf.project("200", "Lib on CurseForge");
    e.jar_version(
        &e.fake,
        "A",
        "a1",
        &[("LIB", DependencyKind::Required)],
        fabric_jar("alpha", "1", &[], &[]),
    );
    e.jar_version(
        &e.fake,
        "LIB",
        "l1",
        &[],
        fabric_jar("lib", "1.0", &[], &[]),
    );
    e.jar_version(
        &e.cf,
        "100",
        "1",
        &[("200", DependencyKind::Required)],
        fabric_jar("beta", "1", &[("lib", "*")], &[]),
    );
    e.jar_version(&e.cf, "200", "2", &[], fabric_jar("lib", "1.0", &[], &[]));
    e.install("A").unwrap();

    let plan = e
        .manager
        .plan_install(&InstallRequest::new(ModSource::CurseForge, "100"))
        .unwrap();
    assert_eq!(titles(&plan), ["Beta"]);
    assert_eq!(
        plan.mods[0].needs,
        [ModRef::new(ModSource::Modrinth, "LIB")]
    );
    e.manager
        .apply(&plan, &CancelToken::new(), &|_| {})
        .unwrap();
    assert!(!e.mod_file("200-2.jar").exists());
}

#[test]
fn reports_versions_outside_the_declared_range() {
    let e = env();
    e.fake.project("A", "Alpha");
    e.jar_version(
        &e.fake,
        "A",
        "a1",
        &[],
        fabric_jar("alpha", "1", &[("lib", ">=2.0")], &[]),
    );
    fs::create_dir_all(e.game.join("mods")).unwrap();
    fs::write(
        e.mod_file("lib-1.5.jar"),
        fabric_jar("lib", "1.5", &[], &[]),
    )
    .unwrap();
    let plan = e.install("A").unwrap();
    assert_eq!(titles(&plan), ["Alpha"]);
    assert!(
        plan.notes
            .iter()
            .any(|n| n == "Alpha needs `lib` >=2.0, but lib-1.5.jar has version 1.5"),
        "{:?}",
        plan.notes
    );
}

#[test]
fn warns_about_a_second_copy_of_a_mod() {
    let e = env();
    e.fake.project("A", "Alpha");
    e.jar_version(&e.fake, "A", "a1", &[], fabric_jar("alpha", "1", &[], &[]));
    fs::create_dir_all(e.game.join("mods")).unwrap();
    fs::write(
        e.mod_file("alpha-own.jar"),
        fabric_jar("alpha", "0.9", &[], &[]),
    )
    .unwrap();
    let plan = e.install("A").unwrap();
    assert!(
        plan.notes
            .iter()
            .any(|n| n.contains("which alpha-own.jar already provides")),
        "{:?}",
        plan.notes
    );
}

#[test]
fn no_deps_reads_no_jars() {
    let e = env();
    e.fake.project("A", "Alpha");
    e.jar_version(
        &e.fake,
        "A",
        "a1",
        &[],
        fabric_jar("alpha", "1", &[("ghost", "*")], &[]),
    );
    let mut request = InstallRequest::new(ModSource::Modrinth, "A");
    request.dependencies = false;
    let plan = e.manager.plan_install(&request).unwrap();
    assert!(plan.missing.is_empty());
    assert_eq!(e.net.request_count("https://cdn/modrinth/A/a1.jar"), 0);
}

fn requests(specs: &[(ModSource, &str)]) -> Vec<InstallRequest> {
    specs
        .iter()
        .map(|(source, id)| InstallRequest::new(*source, *id))
        .collect()
}

#[test]
fn installs_several_mods_as_one_plan() {
    let e = env();
    e.fake.project("A", "Alpha");
    e.fake.project("B", "Beta");
    e.fake.project("LIB", "Lib");
    e.version("A", "a1", "1", &[("LIB", DependencyKind::Required)]);
    e.version("B", "b1", "1", &[("LIB", DependencyKind::Required)]);
    e.version("LIB", "l1", "1", &[]);
    e.install("A").unwrap();

    let plan = e
        .manager
        .plan_install_many(&requests(&[
            (ModSource::Modrinth, "B"),
            (ModSource::Modrinth, "A"),
            (ModSource::Modrinth, "B"),
        ]))
        .unwrap();
    // Beta is new, Alpha and the shared Lib are there already, and Beta
    // asked for twice is planned once.
    assert_eq!(titles(&plan), ["Beta"]);
    assert_eq!(plan.unchanged.len(), 1);
    assert_eq!(plan.unchanged[0].title, "Alpha");
}

#[test]
fn several_mods_share_their_dependencies() {
    let e = env();
    e.fake.project("A", "Alpha");
    e.fake.project("B", "Beta");
    e.fake.project("LIB", "Lib");
    e.version("A", "a1", "1", &[("LIB", DependencyKind::Required)]);
    e.version("B", "b1", "1", &[("LIB", DependencyKind::Required)]);
    e.version("LIB", "l1", "1", &[]);

    let plan = e
        .manager
        .plan_install_many(&requests(&[
            (ModSource::Modrinth, "A"),
            (ModSource::Modrinth, "B"),
        ]))
        .unwrap();
    assert_eq!(titles(&plan), ["Alpha", "Beta", "Lib"]);
    assert_eq!(plan.mods[2].required_by.as_deref(), Some("Alpha"));
    e.manager
        .apply(&plan, &CancelToken::new(), &|_| {})
        .unwrap();
    let manifest = e.manager.manifest().unwrap();
    assert!(manifest.get(ModSource::Modrinth, "A").unwrap().explicit);
    assert!(manifest.get(ModSource::Modrinth, "B").unwrap().explicit);
    assert!(!manifest.get(ModSource::Modrinth, "LIB").unwrap().explicit);
}

#[test]
fn a_dependency_asked_for_with_its_dependent_counts_as_asked_for() {
    let e = env();
    e.fake.project("A", "Alpha");
    e.fake.project("LIB", "Lib");
    e.version("A", "a1", "1", &[("LIB", DependencyKind::Required)]);
    e.version("LIB", "l1", "1", &[]);
    let plan = e
        .manager
        .plan_install_many(&requests(&[
            (ModSource::Modrinth, "A"),
            (ModSource::Modrinth, "LIB"),
        ]))
        .unwrap();
    assert_eq!(titles(&plan), ["Alpha", "Lib"]);
    assert!(
        plan.mods
            .iter()
            .all(|m| m.explicit && m.required_by.is_none())
    );
}

#[test]
fn a_mod_asked_for_from_another_source_stands_in_for_a_dependency() {
    let e = env_two();
    e.fake.project("A", "Alpha");
    e.fake.project("LIB", "Lib");
    e.cf.project("200", "Lib on CurseForge");
    e.jar_version(
        &e.fake,
        "A",
        "a1",
        &[("LIB", DependencyKind::Required)],
        fabric_jar("alpha", "1", &[("lib", "*")], &[]),
    );
    e.jar_version(
        &e.fake,
        "LIB",
        "l1",
        &[],
        fabric_jar("lib", "1.0", &[], &[]),
    );
    e.jar_version(&e.cf, "200", "2", &[], fabric_jar("lib", "1.0", &[], &[]));

    let plan = e
        .manager
        .plan_install_many(&requests(&[
            (ModSource::Modrinth, "A"),
            (ModSource::CurseForge, "200"),
        ]))
        .unwrap();
    assert_eq!(titles(&plan), ["Alpha", "Lib on CurseForge"]);
    assert!(
        !plan.notes.iter().any(|n| n.contains("two copies")),
        "{:?}",
        plan.notes
    );
}

#[test]
fn only_the_mods_asked_with_dependencies_get_them() {
    let e = env();
    e.fake.project("A", "Alpha");
    e.fake.project("B", "Beta");
    e.fake.project("LIB", "Lib");
    e.fake.project("LIB2", "Lib Two");
    e.version("A", "a1", "1", &[("LIB", DependencyKind::Required)]);
    e.version("B", "b1", "1", &[("LIB2", DependencyKind::Required)]);
    e.version("LIB", "l1", "1", &[]);
    e.version("LIB2", "m1", "1", &[]);
    let mut list = requests(&[(ModSource::Modrinth, "A"), (ModSource::Modrinth, "B")]);
    list[0].dependencies = false;
    let plan = e.manager.plan_install_many(&list).unwrap();
    assert_eq!(titles(&plan), ["Alpha", "Beta", "Lib Two"]);
}

#[test]
fn one_mod_without_a_fitting_version_names_it() {
    let e = env();
    e.fake.project("A", "Alpha");
    e.fake.project("B", "Beta");
    e.version("A", "a1", "1", &[]);
    let err = e
        .manager
        .plan_install_many(&requests(&[
            (ModSource::Modrinth, "A"),
            (ModSource::Modrinth, "B"),
        ]))
        .unwrap_err();
    assert!(
        matches!(&err, ModsError::NoCompatibleVersion { title, .. } if title == "Beta"),
        "{err}"
    );
}

#[test]
fn jars_put_in_beside_the_plan_count_as_installed() {
    let e = env();
    e.fake.project("A", "Alpha");
    e.fake.project("FAPI", "Fabric API");
    let alpha = fabric_jar("alpha", "1.0", &[("fabric-api", "*")], &[]);
    e.jar_version(
        &e.fake,
        "A",
        "a1",
        &[("FAPI", DependencyKind::Required)],
        alpha,
    );
    e.jar_version(
        &e.fake,
        "FAPI",
        "f1",
        &[],
        fabric_jar("fabric-api", "0.116.7", &[], &[]),
    );
    // The jar is staged elsewhere; the mods folder does not exist yet.
    let staged = e.game.with_file_name("staged");
    fs::create_dir_all(&staged).unwrap();
    let own = staged.join("fabric-api-own-build.jar");
    fs::write(&own, fabric_jar("fabric-api", "0.116.0", &[], &[])).unwrap();

    let plan = e
        .manager
        .plan_install_with_jars(&requests(&[(ModSource::Modrinth, "A")]), &[own])
        .unwrap();
    assert_eq!(titles(&plan), ["Alpha"]);
    assert!(
        plan.notes
            .iter()
            .any(|n| n.contains("fabric-api-own-build.jar")),
        "{:?}",
        plan.notes
    );
}

#[test]
fn a_long_list_may_be_planned_at_once() {
    let e = env();
    let mut specs = Vec::new();
    for i in 0..(MAX_PLAN + 10) {
        let id = format!("P{i}");
        e.fake.project(&id, &id);
        e.version(&id, "v1", "2024-01", &[]);
        specs.push(id);
    }
    let reqs: Vec<InstallRequest> = specs
        .iter()
        .map(|s| InstallRequest {
            dependencies: false,
            ..InstallRequest::new(ModSource::Modrinth, s.as_str())
        })
        .collect();
    let plan = e.manager.plan_install_many(&reqs).unwrap();
    assert_eq!(plan.mods.len(), MAX_PLAN + 10);
}

#[test]
fn records_what_the_source_says_about_servers() {
    let e = env();
    e.fake.project("A", "Alpha");
    e.version("A", "a1", "2024-01", &[]);
    e.install("alpha").unwrap();
    assert_eq!(e.manager.manifest().unwrap().mods[0].server, None);
    let found = [
        (
            ModSource::Modrinth,
            "A".to_owned(),
            ServerSupport::Unsupported,
        ),
        (
            ModSource::Modrinth,
            "GONE".to_owned(),
            ServerSupport::Required,
        ),
    ];
    assert_eq!(e.manager.record_server_support(&found).unwrap(), 1);
    assert_eq!(
        e.manager.manifest().unwrap().mods[0].server,
        Some(ServerSupport::Unsupported)
    );
    assert_eq!(e.manager.record_server_support(&found).unwrap(), 0);
}
