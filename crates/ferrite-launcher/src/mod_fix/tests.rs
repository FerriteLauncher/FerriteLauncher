use std::fs;
use std::sync::Arc;

use ferrite_mods::model::{Channel, Target};
use ferrite_mods::scan::FORGE_MODS_TOML;
use ferrite_net::Client;
use ferrite_net::download::{CancelToken, bytes_sha1};
use ferrite_net::memory::MemoryTransport;
use ferrite_profile::LoaderSetting;
use serde_json::{Value, json};

use super::*;
use crate::LauncherConfig;
use crate::jars::tests::jar;

const API: &str = "https://api.modrinth.com/v2";

/// Without the letters that an address cannot have.
fn version_id(id: &str, number: &str) -> String {
    format!("{id}-{}", number.replace('+', "_"))
}

fn named(version: &ModVersion) -> String {
    format!("{}@{}", version.project_id, version.version_number)
}

fn first(plan: &FixPlan) -> String {
    named(&plan.update.plan.mods[0].version)
}

struct Env {
    _dir: tempfile::TempDir,
    net: Arc<MemoryTransport>,
    launcher: Launcher,
    profile: Profile,
}

impl Env {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let net = Arc::new(MemoryTransport::new());
        let config = LauncherConfig::new(dir.path());
        let launcher = Launcher::with_client(config, Client::new(net.clone()));
        let mut profile = Profile::new("p", "P", "1.21.1");
        profile.loader = Some(LoaderSetting {
            kind: ModLoader::Fabric,
            version: Some("0.16.0".into()),
        });
        net.route(&format!("{API}/version_files"), 200, "{}");
        fs::create_dir_all(launcher.mods(&profile).unwrap().mods_dir()).unwrap();
        Self {
            _dir: dir,
            net,
            launcher,
            profile,
        }
    }

    /// Modrinth has the mod `id` in these versions, oldest first, each with
    /// its channel and what it says in its file.
    fn publish(&self, id: &str, versions: &[(&str, &str, Value)]) {
        let project = json!({"id": id, "slug": id, "title": id.to_uppercase(),
            "description": "", "downloads": 1, "project_type": "mod"});
        let url = format!("{API}/project/{id}");
        self.net.route(&url, 200, project.to_string());
        let mut all = Vec::new();
        for (i, (number, channel, says)) in versions.iter().enumerate() {
            let body = jar(id, number, says.clone());
            let file = format!("{id}-{number}.jar");
            let version = json!({"id": version_id(id, number), "project_id": id, "name": number,
                "version_number": number, "version_type": channel, "game_versions": ["1.21.1"],
                "loaders": ["fabric"], "date_published": format!("2026-01-{:02}", i + 1),
                "dependencies": [], "files": [{"primary": true, "filename": file,
                    "url": format!("https://cdn/{file}"), "size": body.len(),
                    "hashes": {"sha1": bytes_sha1(&body)}}]});
            let url = format!("{API}/version/{}", version_id(id, number));
            self.net.route(&url, 200, version.to_string());
            self.net.route(&format!("https://cdn/{file}"), 200, body);
            all.push(version);
        }
        let encode = ferrite_net::url::encode_component;
        let url = format!(
            "{API}/project/{id}/version?loaders={}&game_versions={}",
            encode(r#"["fabric"]"#),
            encode(r#"["1.21.1"]"#)
        );
        self.net.route(&url, 200, json!(all).to_string());
    }

    /// Have this version installed, as Ferrite does it.
    fn install(&self, id: &str, number: &str) {
        let mods = self.launcher.mods(&self.profile).unwrap();
        let request = InstallRequest {
            version: Some(version_id(id, number)),
            dependencies: false,
            ..InstallRequest::new(ModSource::Modrinth, id)
        };
        let plan = mods.plan_install(&request).unwrap();
        mods.apply(&plan, &CancelToken::new(), &|_| {}).unwrap();
    }

    fn check(&self) -> Report {
        self.launcher.check_mods(&self.profile).unwrap()
    }

    fn only_problem(&self) -> Problem {
        let report = self.check();
        assert_eq!(report.problems.len(), 1, "{:#?}", report.problems);
        report.problems[0].clone()
    }

    fn fixes(&self, problem: &Problem) -> CheckFixes {
        fixes(problem, ModLoader::Fabric)
    }

    /// Another version for the jar `file`.
    fn fit(&self, problem: &Problem, file: &str) -> Result<FixPlan, NoFix> {
        let (runs, none) = (Runs::Client, |_| Vec::new());
        let plan = self
            .launcher
            .plan_fitting_version(runs, &self.profile, problem, file, &none);
        plan.unwrap()
    }

    fn apply(&self, plan: &FixPlan) {
        let mods = self.launcher.mods(&self.profile).unwrap();
        mods.apply(&plan.update.plan, &CancelToken::new(), &|_| {})
            .unwrap();
    }

    fn jars(&self) -> Vec<String> {
        let dir = self.launcher.mods(&self.profile).unwrap().mods_dir();
        let names = fs::read_dir(dir).unwrap();
        let mut names: Vec<String> = names
            .map(|e| e.unwrap().file_name().into_string().unwrap())
            .collect();
        names.sort();
        names
    }
}

fn version(file: &str) -> CheckFix {
    CheckFix::Version { file: file.into() }
}

fn wants(range: &str) -> Value {
    json!({"depends": {"sodium": range}})
}

/// An extra that wants just one version of another mod.
fn sodium_and_extra() -> Env {
    let e = Env::new();
    e.publish(
        "sodium",
        &[
            ("0.9.2+mc26.2", "release", json!({})),
            ("0.9.3+mc26.2", "release", json!({})),
            ("0.9.4+mc26.2", "release", json!({})),
            ("0.9.5+mc26.2", "release", json!({})),
        ],
    );
    e.publish(
        "sodium-extra",
        &[
            ("1.0.0", "release", wants("0.9.1+mc26.2")),
            ("1.1.0", "release", wants("0.9.2+mc26.2")),
            ("1.2.0", "release", wants("0.9.4+mc26.2")),
            ("1.3.0", "release", wants("0.9.5+mc26.2")),
        ],
    );
    e.install("sodium", "0.9.2+mc26.2");
    e.install("sodium-extra", "1.2.0");
    e
}

#[test]
fn either_mod_can_be_changed_when_the_versions_do_not_fit() {
    let e = sodium_and_extra();
    let problem = e.only_problem();
    let (sodium, extra) = ("sodium-0.9.2+mc26.2.jar", "sodium-extra-1.2.0.jar");
    let offered = e.fixes(&problem);
    assert_eq!(offered.main, [version(sodium), version(extra)]);
    let ignore = DependencyOverride::new("sodium-extra", "sodium").unwrap();
    let off = CheckFix::SwitchOff { file: extra.into() };
    assert_eq!(offered.more, [off, CheckFix::Ignore(vec![ignore])]);

    // Not the newest there is, but the one that is wanted.
    let plan = e.fit(&problem, sodium).unwrap();
    assert!(plan.update.is_plain() && !plan.unstable, "{plan:?}");
    assert_eq!(first(&plan), "sodium@0.9.4+mc26.2");
    // And the other way round, one that wants what is installed.
    let plan = e.fit(&problem, extra).unwrap();
    assert!(plan.update.is_plain(), "{plan:?}");
    assert_eq!(first(&plan), "sodium-extra@1.1.0");
    e.apply(&plan);
    assert!(e.check().problems.is_empty());
    assert_eq!(e.jars(), [sodium, "sodium-extra-1.1.0.jar"]);
}

#[test]
fn a_version_that_breaks_nothing_else_comes_first() {
    let e = Env::new();
    let lib = |n| (n, "release", json!({}));
    e.publish("sodium", &[lib("1.0.0"), lib("2.0.0"), lib("2.1.0")]);
    e.publish("extra", &[("1.0.0", "release", wants(">=2"))]);
    let foe = json!({"breaks": {"sodium": ">=2.1"}});
    e.publish("foe", &[("1.0.0", "release", foe)]);
    e.install("sodium", "1.0.0");
    e.install("extra", "1.0.0");
    let problem = e.only_problem();
    let newest = e.fit(&problem, "sodium-1.0.0.jar").unwrap();
    assert_eq!(first(&newest), "sodium@2.1.0");
    e.install("foe", "1.0.0");
    let problem = e.only_problem();
    let other = e.fit(&problem, "sodium-1.0.0.jar").unwrap();
    assert_eq!(first(&other), "sodium@2.0.0");
    assert!(other.update.is_plain());

    // There is no such version when the extra wants the newest, and that is
    // told.
    let e2 = Env::new();
    e2.publish("sodium", &[lib("1.0.0"), lib("2.0.0"), lib("2.1.0")]);
    e2.publish("picky", &[("1.0.0", "release", wants(">=2.1"))]);
    let foe = json!({"breaks": {"sodium": ">=2.1"}});
    e2.publish("foe", &[("1.0.0", "release", foe)]);
    for id in ["sodium", "picky", "foe"] {
        e2.install(id, "1.0.0");
    }
    let problem = e2.only_problem();
    let plan = e2.fit(&problem, "sodium-1.0.0.jar").unwrap();
    assert_eq!(first(&plan), "sodium@2.1.0");
    let told: Vec<_> = plan.update.problems.iter().map(|p| &p.mod_id).collect();
    assert_eq!(told, [&Some("foe".to_owned())]);
}

#[test]
fn a_beta_is_taken_only_when_no_release_will_do_and_none_is_told() {
    let e = Env::new();
    let versions = [
        ("1.0.0", "release", json!({})),
        ("2.0.0", "beta", json!({})),
        ("1.5.0", "release", json!({})),
    ];
    e.publish("sodium", &versions);
    e.publish("extra", &[("1.0.0", "release", wants(">=1.2"))]);
    e.publish("late", &[("1.0.0", "release", wants(">=2"))]);
    e.publish("never", &[("1.0.0", "release", wants(">=3"))]);
    e.install("sodium", "1.0.0");
    let try_with = |id: &str| {
        e.install(id, "1.0.0");
        let problems = e.check().problems;
        let mut problems = problems.into_iter();
        let is_its = |p: &Problem| p.mod_id.as_deref() == Some(id);
        let problem = problems.find(is_its).unwrap();
        e.fit(&problem, "sodium-1.0.0.jar")
    };
    let extra = try_with("extra").unwrap();
    assert_eq!(extra.update.plan.mods[0].version.channel, Channel::Release);
    let late = try_with("late").unwrap();
    assert!(late.unstable);
    assert_eq!(late.update.plan.mods[0].version.channel, Channel::Beta);
    let never = try_with("never").unwrap_err();
    assert_eq!(
        never.message(),
        "None of the versions of SODIUM settles this."
    );
}

#[test]
fn a_missing_mod_is_added_in_a_version_that_is_wanted() {
    let e = Env::new();
    let lib = |n| (n, "release", json!({"depends": {"base": "*"}}));
    e.publish("lib", &[lib("1.0.0"), lib("2.0.0")]);
    e.publish("base", &[("1.0.0", "release", json!({}))]);
    let app = json!({"depends": {"lib": "<2"}});
    e.publish("app", &[("1.0.0", "release", app)]);
    e.install("app", "1.0.0");
    let problem = e.only_problem();
    let add = CheckFix::Add { id: "lib".into() };
    assert_eq!(e.fixes(&problem).main, [add, version("app-1.0.0.jar")]);
    let plan = e
        .launcher
        .plan_missing_mod(Runs::Client, &e.profile, &problem, "lib");
    let plan = plan.unwrap().unwrap();
    let ids: Vec<String> = plan
        .update
        .plan
        .mods
        .iter()
        .map(|m| named(&m.version))
        .collect();
    assert_eq!(ids, ["lib@1.0.0", "base@1.0.0"], "with what it needs");
    e.apply(&plan);
    assert!(e.check().problems.is_empty());

    // One that is off is only switched on.
    let mods = e.launcher.mods(&e.profile).unwrap();
    mods.switch(&["lib-1.0.0.jar".to_owned()], false).unwrap();
    let on = CheckFix::SwitchOn {
        file: "lib-1.0.0.jar".into(),
    };
    assert_eq!(e.fixes(&e.only_problem()).main[0], on);
}

#[test]
fn a_jar_that_the_user_added_is_changed_when_its_source_is_known() {
    let e = sodium_and_extra();
    // The record is gone, as for a jar that was copied by hand.
    let mods = e.launcher.mods(&e.profile).unwrap();
    let mut manifest = mods.manifest().unwrap();
    manifest.mods.retain(|m| m.project_id != "sodium");
    mods.save_manifest(&manifest).unwrap();
    let sodium = "sodium-0.9.2+mc26.2.jar";
    let problem = e.only_problem();
    let unknown = e.fit(&problem, sodium).unwrap_err();
    assert_eq!(
        unknown,
        NoFix::UnknownFile {
            file: sodium.into()
        }
    );

    let bytes = fs::read(mods.mods_dir().join(sodium)).unwrap();
    let known = json!({ bytes_sha1(&bytes): {"id": version_id("sodium", "0.9.2+mc26.2"), "project_id": "sodium",
        "name": "x", "version_number": "0.9.2+mc26.2", "version_type": "release",
        "game_versions": ["1.21.1"], "loaders": ["fabric"], "date_published": "2026-01-01",
        "dependencies": [], "files": [{"primary": true, "filename": sodium,
            "url": format!("https://cdn/{sodium}"), "size": bytes.len(),
            "hashes": {"sha1": bytes_sha1(&bytes)}}]} });
    let files = format!("{API}/version_files");
    e.net.route(&files, 200, known.to_string());
    let encode = ferrite_net::url::encode_component;
    let projects = json!([{"id": "sodium", "slug": "sodium", "title": "SODIUM",
        "project_type": "mod"}]);
    let url = format!("{API}/projects?ids={}", encode(r#"["sodium"]"#));
    e.net.route(&url, 200, projects.to_string());
    let plan = e.fit(&problem, sodium).unwrap();
    assert!(plan.update.is_plain(), "{plan:?}");
    e.apply(&plan);
    assert!(e.check().problems.is_empty());
    assert_eq!(
        e.jars(),
        ["sodium-0.9.4+mc26.2.jar", "sodium-extra-1.2.0.jar"]
    );
    let undo = e.launcher.mods(&e.profile).unwrap().plan_undo().unwrap();
    assert!(undo.is_some(), "the jar of the user's is kept");
}

#[test]
fn a_damaged_file_is_downloaded_again() {
    let e = Env::new();
    e.publish("lib", &[("1.0.0", "release", json!({}))]);
    e.install("lib", "1.0.0");
    let again = || {
        let (runs, file) = (Runs::Client, "lib-1.0.0.jar");
        let plan = e.launcher.plan_download_again(runs, &e.profile, file);
        plan.unwrap()
    };
    let title = "LIB".to_owned();
    assert_eq!(again().unwrap_err(), NoFix::Intact { title });
    let dir = e.launcher.mods(&e.profile).unwrap().mods_dir();
    fs::write(dir.join("lib-1.0.0.jar"), "half of it").unwrap();
    let problem = e.only_problem();
    let file = "lib-1.0.0.jar".to_owned();
    assert_eq!(
        e.fixes(&problem).main,
        [
            CheckFix::DownloadAgain { file: file.clone() },
            version(&file),
            CheckFix::SwitchOff { file }
        ]
    );
    e.apply(&again().unwrap());
    assert!(e.check().problems.is_empty());
}

fn problem(issue: Issue) -> Problem {
    Problem {
        severity: ferrite_mods::check::Severity::Error,
        file: "own.jar".into(),
        mod_id: Some("own".into()),
        also: Vec::new(),
        issue,
    }
}

fn part(name: &str, version: &str) -> Found {
    Found {
        file: None,
        name: name.into(),
        version: Some(version.into()),
        bundled: false,
    }
}

fn wrong(id: &str, range: &str, found: Vec<Found>) -> Problem {
    problem(Issue::WrongVersion {
        relation: RelationKind::Required,
        id: id.into(),
        range: range.into(),
        found,
    })
}

#[test]
fn what_the_game_provides_is_changed_in_the_profile() {
    let main = |p: &Problem, loader| fixes(p, loader).main;
    let own = || version("own.jar");
    let p = wrong("java", ">=21", vec![part("Java", "17")]);
    let java = CheckFix::Java { major: 21 };
    assert_eq!(main(&p, ModLoader::Fabric), [java, own()]);
    let p = wrong("java", "[22,)", vec![part("Java", "21")]);
    let java = CheckFix::Java { major: 25 };
    assert_eq!(main(&p, ModLoader::NeoForge), [java, own()]);

    let p = wrong(
        "fabricloader",
        ">=0.17",
        vec![part("Fabric Loader", "0.16")],
    );
    assert_eq!(main(&p, ModLoader::Fabric), [CheckFix::Loader, own()]);
    let fits = |v| loader_version_fits(&p, ModLoader::Fabric, v);
    assert!(fits("0.17.2") && !fits("0.16.14"));
    let p = wrong("mixinextras", ">=0.5", vec![part("MixinExtras", "0.4")]);
    assert_eq!(main(&p, ModLoader::Fabric), [CheckFix::Loader, own()]);

    // Another Minecraft version is another profile.
    let p = wrong("minecraft", ">=1.21.4", vec![part("Minecraft", "1.21.1")]);
    assert_eq!(main(&p, ModLoader::Fabric), [own()]);
    let p = problem(Issue::GameVersionUnknown {
        name: "Fabric Loader".into(),
        mods: vec!["own".into()],
    });
    assert_eq!(main(&p, ModLoader::Fabric), [CheckFix::InstallGame]);
}

#[test]
fn every_finding_that_shows_has_a_fix() {
    let there = |file: &str, bundled| Found {
        file: Some(file.into()),
        name: "other".into(),
        version: Some("1".into()),
        bundled,
    };
    let (id, range) = (|| "other".to_owned(), || ">=2".to_owned());
    let off = |file: &str| CheckFix::SwitchOff { file: file.into() };
    let (own, other) = (version("own.jar"), version("other.jar"));
    let add = CheckFix::Add { id: id() };
    let ignore = CheckFix::Ignore(vec![DependencyOverride::new("own", "other").unwrap()]);
    let again = |file: &str| CheckFix::DownloadAgain { file: file.into() };
    let found = || vec![there("other.jar", false)];
    let unchecked = |found, unread: &[&str]| Issue::Unchecked {
        relation: RelationKind::Required,
        id: id(),
        range: range(),
        found,
        reason: String::new(),
        unread: unread.iter().map(|f| (*f).to_owned()).collect(),
    };
    let language = |found| Issue::LanguageLoader {
        name: id(),
        range: range(),
        found,
    };
    let cases = [
        (
            Issue::RecommendedMissing {
                id: id(),
                range: range(),
            },
            vec![add.clone()],
        ),
        (
            Issue::Incompatible {
                id: id(),
                range: range(),
                found: found(),
            },
            vec![other.clone(), own.clone(), off("other.jar"), off("own.jar")],
        ),
        (
            Issue::Discouraged {
                id: id(),
                range: range(),
                found: found(),
            },
            vec![other.clone(), own.clone(), off("other.jar"), off("own.jar")],
        ),
        (
            wrong("other", ">=2", vec![there("big.jar", true)]).issue,
            vec![add.clone(), version("big.jar"), own.clone()],
        ),
        (unchecked(found(), &[]), vec![other.clone(), own.clone()]),
        (
            unchecked(Vec::new(), &["other.jar"]),
            vec![again("other.jar"), other.clone(), own.clone()],
        ),
        (
            Issue::LibraryOnly {
                id: id(),
                range: range(),
                version: None,
            },
            vec![own.clone(), ignore],
        ),
        (language(None), vec![add.clone(), own.clone()]),
        (
            language(Some(there("other.jar", false))),
            vec![other.clone(), own.clone()],
        ),
        (
            language(Some(part("FancyModLoader", "4"))),
            vec![own.clone()],
        ),
        (
            Issue::WrongLoader {
                loaders: vec!["Forge".into()],
            },
            vec![own.clone(), off("own.jar")],
        ),
        (Issue::ForgeMod, vec![own.clone(), off("own.jar")]),
        (
            Issue::BadDependencies {
                error: String::new(),
            },
            vec![own.clone(), off("own.jar")],
        ),
        (
            Issue::Duplicate {
                id: "own".into(),
                files: vec!["copy.jar".into()],
            },
            vec![CheckFix::KeepOnly {
                file: "own.jar".into(),
                others: vec!["copy.jar".into()],
            }],
        ),
    ];
    for (issue, main) in cases {
        let p = problem(issue);
        assert_eq!(fixes(&p, ModLoader::NeoForge).main, main, "{p:?}");
    }
}

#[test]
fn a_mod_for_another_loader_makes_way_for_the_right_file() {
    let e = Env::new();
    e.publish(
        "lib",
        &[
            ("1.0.0", "release", json!({})),
            ("2.0.0", "release", json!({})),
        ],
    );
    e.install("lib", "1.0.0");
    // The file is one for Forge, though its record says otherwise.
    let mut zip = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
    zip.start_file::<_, ()>(FORGE_MODS_TOML, Default::default())
        .unwrap();
    let dir = e.launcher.mods(&e.profile).unwrap().mods_dir();
    let bytes = zip.finish().unwrap().into_inner();
    fs::write(dir.join("lib-1.0.0.jar"), bytes).unwrap();
    let problem = e.only_problem();
    assert!(matches!(problem.issue, Issue::WrongLoader { .. }));
    let plan = e.fit(&problem, "lib-1.0.0.jar").unwrap();
    assert_eq!(first(&plan), "lib@2.0.0");
    assert!(
        plan.update.plan.mods[0]
            .version
            .supports(&Target::new("1.21.1", ModLoader::Fabric))
    );
}
