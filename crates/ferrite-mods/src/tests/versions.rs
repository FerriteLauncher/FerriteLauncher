//! Which versions there are to choose from, and changing to one of them.

use super::*;

const BETAS: ShownVersions = ShownVersions {
    channel: Channel::Alpha,
    unfit: false,
};
const ALL: ShownVersions = ShownVersions {
    channel: Channel::Alpha,
    unfit: true,
};

impl Env {
    /// Add a version of the mod `A`, with the jar that `version` serves.
    fn a(&self, id: &str, date: &str, channel: Channel, game: &str) {
        self.version("A", id, date, &[]);
        let mut versions = self.fake.versions.lock().unwrap();
        let v = versions.last_mut().unwrap();
        v.channel = channel;
        v.game_versions = vec![game.into()];
    }

    fn with_shown(self, shown: ShownVersions) -> Self {
        let manager = self.manager.with_shown(shown);
        Self { manager, ..self }
    }

    fn found(&self) -> Vec<String> {
        let updates = self.manager.check_updates().unwrap();
        updates.into_iter().map(|u| u.latest.id).collect()
    }

    /// Put the version `id` of `A` in place of the installed one.
    fn change(&self, id: &str) -> InstallPlan {
        let installed = self.manager.manifest().unwrap().mods[0].clone();
        let provider = self.fake.as_ref() as &dyn ModProvider;
        let latest = provider.version("A", id).unwrap();
        let update = Update { installed, latest };
        let plan = self.manager.plan_update(&[update]).unwrap();
        self.manager
            .apply(&plan, &CancelToken::new(), &|_| {})
            .unwrap();
        plan
    }
}

fn env_a() -> Env {
    let e = env();
    e.fake.project("A", "Alpha");
    e.a("r1", "2024-01", Channel::Release, "1.21.1");
    e.a("r2", "2024-02", Channel::Release, "1.21.1");
    e.a("b3", "2024-03", Channel::Beta, "1.21.1");
    e.a("r4", "2024-04", Channel::Release, "1.21.4");
    e.install("A").unwrap();
    assert_eq!(e.manager.manifest().unwrap().mods[0].version_id, "r2");
    e
}

#[test]
fn an_update_is_the_newest_version_that_shows() {
    let e = env_a();
    assert!(e.found().is_empty());
    let e = e.with_shown(BETAS);
    assert_eq!(e.found(), ["b3"]);
    let e = e.with_shown(ALL);
    assert_eq!(e.found(), ["r4"]);
}

#[test]
fn an_older_version_is_no_update() {
    let e = env_a();
    e.change("b3");
    // The last release is older than the beta that was chosen.
    assert!(e.found().is_empty());
    e.change("r1");
    assert_eq!(e.found(), ["r2"]);
    assert!(e.mod_file("A-r1.jar").exists());
    assert!(!e.mod_file("A-b3.jar").exists());
    let undo = e.manager.plan_undo().unwrap().unwrap();
    assert_eq!(undo.steps[0].to.as_deref(), Some("r2"));
}

#[test]
fn a_version_for_another_game_is_only_taken_when_asked_for() {
    let e = env_a();
    let mut request = InstallRequest::new(ModSource::Modrinth, "A");
    request.version = Some("r4".into());
    let no = e.manager.plan_install(&request).unwrap_err();
    assert!(matches!(no, ModsError::WrongTarget { .. }), "{no}");
    request.unfit = true;
    let plan = e.manager.plan_install(&request).unwrap();
    assert!(plan.mods[0].unfit);
    request.version = None;
    let newest = e.manager.plan_install(&request).unwrap();
    assert_eq!(newest.mods[0].version.id, "r4");

    let plan = e.change("r4");
    assert!(plan.mods[0].unfit);
    let m = e.manager.manifest().unwrap().mods[0].clone();
    assert!(m.unfit && m.target == *e.manager.target());
    assert_eq!(m.published.as_deref(), Some("2024-04"));
    // It is newer than what fits, and that is known without asking for all.
    assert!(e.found().is_empty());
    e.a("r5", "2024-05", Channel::Release, "1.21.1");
    assert_eq!(e.found(), ["r5"]);
}

#[test]
fn what_such_a_version_needs_may_have_none_that_fits() {
    let e = env_a();
    e.fake.project("LIB", "Lib");
    e.version("A", "r6", "2024-06", &[("LIB", DependencyKind::Required)]);
    e.version("LIB", "l1", "2024-01", &[]);
    for v in e.fake.versions.lock().unwrap().iter_mut().skip(4) {
        v.game_versions = vec!["1.21.4".into()];
    }
    let plan = e.change("r6");
    assert_eq!(titles(&plan), ["Alpha"]);
    let note = "Alpha needs Lib, which has no version for Fabric 1.21.1";
    assert!(plan.notes.iter().any(|n| n == note), "{:?}", plan.notes);
}

#[test]
fn a_version_is_named_by_its_id_or_its_number() {
    let e = env_a();
    let m = e.manager.manifest().unwrap().mods[0].clone();
    let to = |version| {
        let change = e.manager.change_to(&m, version).unwrap();
        change.map(|u| u.latest.id)
    };
    assert_eq!(to(None), None, "the newest is installed");
    assert_eq!(to(Some("r1")).as_deref(), Some("r1"));
    e.fake.versions.lock().unwrap()[3].version_number = "r1".into();
    e.fake.versions.lock().unwrap()[2].version_number = "beta".into();
    assert_eq!(to(Some("r1")).as_deref(), Some("r1"));
    assert_eq!(to(Some("beta")).as_deref(), Some("b3"));
    let none = e.manager.change_to(&m, Some("9")).unwrap_err();
    assert_eq!(none.to_string(), "Alpha has no version \"9\"");
}

#[test]
fn mods_of_a_modpack_are_not_looked_up() {
    let e = env_a();
    e.change("r1");
    let pack = ("A-r1.jar".to_owned(), "modrinth:PK".to_owned());
    let manager = e.manager.with_pack_files([pack]);
    assert!(manager.check_updates().unwrap().is_empty());
}

#[test]
fn one_source_that_fails_does_not_hide_the_updates_of_another() {
    let e = env_two();
    e.fake.project("A", "Alpha");
    e.a("r1", "2024-01", Channel::Release, "1.21.1");
    e.install("A").unwrap();
    let mut manifest = e.manager.manifest().unwrap();
    let mut other = manifest.mods[0].clone();
    (other.source, other.file_name) = (ModSource::CurseForge, "other.jar".into());
    manifest.mods.push(other);
    e.manager.save_manifest(&manifest).unwrap();
    e.a("r2", "2024-02", Channel::Release, "1.21.1");
    let manager = ModManager::new(
        &e.game,
        e.manager.target().clone(),
        vec![e.fake.clone() as Arc<dyn ModProvider>],
        Downloader::new(Client::new(e.net.clone())),
    );
    let check = manager.look_for_updates().unwrap();
    assert_eq!(check.updates(manager.target()).len(), 1);
    assert!(matches!(check.failed[..], [ModsError::NoProvider(_)]));
    assert!(manager.check_updates().is_err());
}

#[test]
fn versions_that_were_fetched_are_not_downloaded_again() {
    let e = env_a();
    let provider = e.fake.as_ref() as &dyn ModProvider;
    let versions = ["r1", "r4"].map(|id| provider.version("A", id).unwrap());
    let last = std::sync::Mutex::new(Progress::default());
    e.manager
        .fetch(&versions, &|p| *last.lock().unwrap() = p.clone())
        .unwrap();
    let last = last.into_inner().unwrap();
    assert_eq!((last.finished_files, last.total_files), (2, 2));

    let before = e.net.requests().len();
    for v in &versions {
        assert!(e.manager.read_version(v).is_some());
    }
    assert_eq!(e.net.requests().len(), before);
}
