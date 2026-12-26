use std::fs;
use std::io::Write as _;
use std::sync::Arc;

use ferrite_net::Client;
use ferrite_net::download::{CancelToken, bytes_sha1};
use ferrite_net::memory::MemoryTransport;
use ferrite_profile::{LoaderSetting, ModLoader, ServerSetting};
use serde_json::{Value, json};

use super::*;
use crate::LauncherConfig;

const API: &str = "https://api.modrinth.com/v2";

fn zip(name: &str, text: &str) -> Vec<u8> {
    let mut zip = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
    zip.start_file::<_, ()>(name, Default::default()).unwrap();
    zip.write_all(text.as_bytes()).unwrap();
    zip.finish().unwrap().into_inner()
}

pub fn jar(id: &str, version: &str, more: Value) -> Vec<u8> {
    let mut meta = json!({"schemaVersion": 1, "id": id, "version": version});
    let all = meta.as_object_mut().unwrap();
    all.extend(more.as_object().unwrap().clone());
    zip("fabric.mod.json", &meta.to_string())
}

pub struct Env {
    pub dir: tempfile::TempDir,
    net: Arc<MemoryTransport>,
    pub launcher: Launcher,
    pub profile: Profile,
}

impl Env {
    pub fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let net = Arc::new(MemoryTransport::new());
        let config = LauncherConfig::new(dir.path());
        let launcher = Launcher::with_client(config, Client::new(net.clone()));
        let mut profile = Profile::new("p", "P", "1.21.1");
        profile.loader = Some(LoaderSetting {
            kind: ModLoader::Fabric,
            version: Some("0.16.0".into()),
        });
        profile.server = Some(ServerSetting::default());
        net.route(&format!("{API}/version_files"), 200, "{}");
        Self {
            dir,
            net,
            launcher,
            profile,
        }
    }

    pub fn file(&self, name: &str, bytes: &[u8]) -> PathBuf {
        let dir = self.dir.path().join("downloads");
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join(name), bytes).unwrap();
        dir.join(name)
    }

    /// Modrinth knows `body` as version `id` of its project `P`, for `games`
    /// and `loader`, and has version `v9` that fits.
    fn publish(&self, id: &str, games: &[&str], loader: &str, body: &[u8]) {
        let version = |id: &str, games: &[&str], loader: &str, sha1: &str| {
            json!({"id": id, "project_id": "P", "name": id, "version_number": id,
                "version_type": "release", "game_versions": games, "loaders": [loader],
                "date_published": id, "dependencies": [], "files": [{"primary": true,
                    "filename": format!("p-{id}.jar"), "url": format!("https://cdn/{id}.jar"),
                    "size": body.len(), "hashes": {"sha1": sha1}}]})
        };
        let sha1 = bytes_sha1(body);
        let known = json!({ sha1.clone(): version(id, games, loader, &sha1) });
        let url = format!("{API}/version_files");
        self.net.route(&url, 200, known.to_string());
        let project = json!([{"id": "P", "slug": "p", "title": "Project", "project_type": "mod"}]);
        let encode = ferrite_net::url::encode_component;
        let url = format!("{API}/projects?ids={}", encode(r#"["P"]"#));
        self.net.route(&url, 200, project.to_string());
        let url = format!(
            "{API}/project/P/version?loaders={}&game_versions={}",
            encode(r#"["fabric"]"#),
            encode(r#"["1.21.1"]"#)
        );
        let fitting = json!([version("v9", &["1.21.1"], "fabric", "00")]);
        self.net.route(&url, 200, fitting.to_string());
    }

    fn offer(&self, runs: Runs, paths: &[PathBuf]) -> OfferedJars {
        let offer = self.launcher.offer_jars(runs, &self.profile, paths);
        offer.unwrap()
    }

    fn one(&self, bytes: &[u8]) -> OfferedJar {
        let path = self.file("x.jar", bytes);
        self.offer(Runs::Client, &[path]).jars.remove(0)
    }

    /// Do what is suggested.
    fn add(&self, path: PathBuf) -> ModUpdate {
        let offer = self.offer(Runs::Client, &[path]);
        let ways = offer.suggested();
        let chosen: Vec<_> = offer.jars.into_iter().zip(ways).collect();
        let plan = self
            .launcher
            .plan_jars(Runs::Client, &self.profile, &chosen, true);
        let update = plan.unwrap();
        let mods = self.launcher.mods(&self.profile).unwrap();
        mods.apply(&update.plan, &CancelToken::new(), &|_| {})
            .unwrap();
        update
    }
}

fn is_instead(way: &JarWay) -> bool {
    matches!(way, JarWay::Instead(v) if v.id == "v9")
}

#[test]
fn a_file_that_fits_is_added_without_a_word() {
    let e = Env::new();
    let body = jar("p", "1.0.0", json!({"depends": {"minecraft": "1.21.1"}}));
    e.publish("v1", &["1.21.1"], "fabric", &body);
    let offered = e.one(&body);
    assert!(offered.is_plain());
    assert_eq!(offered.ways[0], JarWay::Add);
    assert!(e.add(e.file("p.jar", &body)).is_plain());
    assert!(e.one(&body).is_there());

    // Another version of it takes its place, which is told.
    let offered = e.one(&jar("p", "1.1.0", json!({})));
    assert!(matches!(&offered.news[..], [JarNews::Installed(s)] if !s.same_file));
    assert_eq!(offered.ways, [JarWay::Add, JarWay::Leave]);
    let update = e.add(e.file("build.jar", &jar("p", "1.1.0", json!({}))));
    assert!(!update.is_plain());
    assert_eq!(update.plan.leaving[0].file, "p-v1.jar");
}

#[test]
fn a_file_for_another_game_is_told_with_the_version_that_fits() {
    let e = Env::new();
    let target = Target::new("1.21.1", ModLoader::Fabric);
    // Nobody knows it.
    let old = jar("own", "1.0.0", json!({"depends": {"minecraft": "~1.20"}}));
    let offered = e.one(&old);
    assert_eq!(offered.ways, [JarWay::Leave, JarWay::Add]);
    let text = offered.news[0].message(&target);
    assert_eq!(
        text,
        "It requires minecraft ~1.20, but Minecraft 1.21.1 is installed."
    );

    let old = jar("p", "1.0.0", json!({"depends": {"minecraft": "~1.20"}}));
    e.publish("v1", &["1.20.1"], "fabric", &old);
    let offered = e.one(&old);
    assert!(is_instead(&offered.ways[0]));
    assert_eq!(offered.ways[1..], [JarWay::Leave, JarWay::Add]);

    let other = zip("META-INF/neoforge.mods.toml", "");
    e.publish("v1", &["1.21.1"], "neoforge", &other);
    let offered = e.one(&other);
    assert!(is_instead(&offered.ways[0]));
    let text = offered.news[0].message(&target);
    assert_eq!(text, "Made for NeoForge, not for Fabric.");

    // It says itself that it runs here; its author only did not say so.
    let near = jar("p", "1.0.0", json!({"depends": {"minecraft": ">=1.21"}}));
    e.publish("v1", &["1.21"], "fabric", &near);
    let offered = e.one(&near);
    assert_eq!(offered.ways[0], JarWay::Add);
    assert!(is_instead(&offered.ways[1]));
    let text = offered.news[0].message(&target);
    assert_eq!(
        text,
        "Its author lists it for Minecraft 1.21, not for 1.21.1."
    );
}

#[test]
fn what_is_not_a_mod_is_left() {
    let e = Env::new();
    for bytes in [zip("a.txt", ""), b"no zip".to_vec()] {
        let offered = e.one(&bytes);
        assert_eq!(offered.ways, [JarWay::Leave]);
        assert!(!offered.is_plain() && !offered.is_there());
    }
}

#[test]
fn of_the_same_mod_twice_the_newer_one_that_fits_is_added() {
    let e = Env::new();
    let depends = |game: &str| json!({"depends": {"minecraft": game}});
    let paths = [
        e.file("old.jar", &jar("m", "1.9.0", depends("*"))),
        e.file("new.jar", &jar("m", "1.10.0", depends("*"))),
        e.file("next.jar", &jar("m", "2.0.0", depends("26.1"))),
        e.file("copy.jar", &jar("m", "1.10.0", depends("*"))),
    ];
    let offer = e.offer(Runs::Client, &paths);
    let ways: Vec<_> = offer.jars.iter().map(|j| &j.ways[0]).collect();
    use JarWay::{Add, Leave};
    assert_eq!(ways, [&Leave, &Add, &Leave, &Leave]);
    assert_eq!(offer.jars[0].news, [JarNews::Double("new.jar".into())]);
    assert!(matches!(offer.jars[2].news[..], [JarNews::OtherGame(_)]));
}

#[test]
fn a_source_that_does_not_answer_keeps_nothing_back() {
    let e = Env::new();
    e.net.route(&format!("{API}/version_files"), 500, "");
    let path = e.file("own.jar", &jar("own", "1.0.0", json!({})));
    let offer = e.offer(Runs::Client, std::slice::from_ref(&path));
    assert!(offer.jars[0].is_plain() && offer.maybe_known());
    assert_eq!(offer.not_asked[0].0, ModSource::Modrinth);
    assert_eq!(e.add(path).plan.jars[0].file_name, "own.jar");
}

#[test]
fn a_server_gets_files_of_its_own() {
    let e = Env::new();
    let shared = e.file("shared.jar", &jar("shared", "1.0.0", json!({})));
    e.add(shared.clone());
    let client = json!({"environment": "client"});
    let paths = [
        shared,
        e.file("hud.jar", &jar("hud", "1.0.0", client)),
        e.file("own.jar", &jar("own", "1.0.0", json!({}))),
    ];
    let offer = e.offer(Runs::Server, &paths);
    let news: Vec<_> = offer.jars.iter().map(|j| &j.news[..]).collect();
    assert_eq!(news, [&[JarNews::Shared][..], &[JarNews::ClientOnly], &[]]);
    assert_eq!(offer.jars[0].ways, [JarWay::Leave]);
    assert_eq!(offer.jars[1].ways, [JarWay::Leave, JarWay::Add]);
    let chosen: Vec<_> = offer
        .jars
        .clone()
        .into_iter()
        .zip(offer.suggested())
        .collect();
    let update = e
        .launcher
        .plan_jars(Runs::Server, &e.profile, &chosen, true)
        .unwrap();
    let mods = e.launcher.server_mods(&e.profile).unwrap();
    mods.apply(&update.plan, &CancelToken::new(), &|_| {})
        .unwrap();
    assert_eq!(mods.untracked_files().unwrap(), ["own.jar"]);
}
