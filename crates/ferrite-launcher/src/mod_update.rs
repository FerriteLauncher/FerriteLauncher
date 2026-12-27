//! Putting other versions of some mods of a profile, or of its server, in
//! place while the others stay as they are: which of the others have to be
//! updated too, and what would not fit any more.

use std::mem::discriminant;

use ferrite_modpack::Runs;
use ferrite_mods::check::{Environment, Found, Issue, Problem, Report, Severity, check_with};
use ferrite_mods::model::{InstalledMod, ModVersion};
use ferrite_mods::scan::{ModIndex, ScanError, read_jar, scan_dir};
use ferrite_mods::{InstallPlan, ModManager, Update};
use ferrite_net::download::Progress;
use ferrite_profile::Profile;

use crate::{Launcher, LauncherError};

/// What putting the chosen versions in place does.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ModUpdate {
    /// For [`ModManager::apply`].
    pub plan: InstallPlan,
    /// The updates that were not chosen and belong to it, because the old
    /// versions of those mods and the new ones of the others do not fit.
    pub along: Vec<Along>,
    /// Errors that the mods check would find then and does not find now, and
    /// that no other update takes away.
    pub problems: Vec<Problem>,
}

/// An update that others made necessary.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Along {
    pub update: Update,
    /// The title of the updated mod that requires it. `None` when it is the
    /// other way round, and it does not work with the new version of another
    /// mod.
    pub by: Option<String>,
    /// The user wants the mod to keep the version it has, so the update is
    /// not in the plan.
    pub left_out: bool,
}

impl ModUpdate {
    /// Titles of the mods that are updated though they were not chosen.
    pub fn along_titles(&self) -> Vec<String> {
        let made = self.along.iter().filter(|a| !a.left_out);
        made.map(|a| a.update.installed.title.clone()).collect()
    }

    /// Whether it does nothing but what was chosen, for one mod or several,
    /// and nothing has to be told first.
    pub fn is_plain(&self) -> bool {
        let plan = &self.plan;
        // A jar without a record leaves for another version of its mod.
        let is_changed = |file: &str| {
            let mut old = plan.mods.iter().filter_map(|m| m.replaces.as_ref());
            old.any(|m| m.file_name == file)
        };
        plan.mods
            .iter()
            .all(|m| m.required_by.is_none() && !m.unfit)
            && plan.switch_on.is_empty()
            && plan.leaving.iter().all(|l| is_changed(&l.file))
            && plan.missing.is_empty()
            && self.along.is_empty()
            && self.problems.is_empty()
    }
}

impl Launcher {
    /// Plan the updates `chosen` for `profile` and leave its other mods as
    /// they are, except where the new versions and one of those do not fit
    /// together: when one of the `other` updates that were found settles
    /// that, it is made too.
    pub fn plan_mod_update(
        &self,
        profile: &Profile,
        chosen: &[Update],
        other: &[Update],
    ) -> Result<ModUpdate, LauncherError> {
        self.plan_mod_change(Runs::Client, profile, chosen, other, &[])
    }

    /// Download the versions that `chosen` leads to, before
    /// [`Self::plan_mod_change`] reads them.
    pub fn fetch_mod_changes(
        &self,
        runs: Runs,
        profile: &Profile,
        chosen: &[Update],
        on_progress: &(dyn Fn(&Progress) + Sync),
    ) -> Result<(), LauncherError> {
        let mods = match runs {
            Runs::Client => self.mods(profile)?,
            Runs::Server => self.server_mods(profile)?,
        };
        let versions: Vec<ModVersion> = chosen.iter().map(|u| u.latest.clone()).collect();
        Ok(mods.fetch(&versions, on_progress)?)
    }

    /// The same for the mods of `profile` or for those of its server alone.
    ///
    /// The mods in `keep` are not updated along. Where that would have
    /// settled something, [`ModUpdate::along`] has the update as left out,
    /// and what does not fit without it is among the problems.
    pub fn plan_mod_change(
        &self,
        runs: Runs,
        profile: &Profile,
        chosen: &[Update],
        other: &[Update],
        keep: &[InstalledMod],
    ) -> Result<ModUpdate, LauncherError> {
        let (mods, env) = self.mods_with_environment(runs, profile)?;
        // What a server will run is known once it is installed.
        let Some(env) = env else {
            return Ok(ModUpdate {
                plan: mods.plan_update(chosen)?,
                along: Vec::new(),
                problems: Vec::new(),
            });
        };
        self.plan_checked(&mods, &env, profile, chosen, other, keep)
    }

    /// The mods of `profile` or of its server, with the game they run in as
    /// far as that is known.
    pub(crate) fn mods_with_environment(
        &self,
        runs: Runs,
        profile: &Profile,
    ) -> Result<(ModManager, Option<Environment>), LauncherError> {
        Ok(match runs {
            Runs::Client => {
                let env = self.expected_mod_environment(profile)?;
                (self.mods(profile)?, Some(env))
            }
            Runs::Server => {
                let record = self.server_dir(profile).record()?;
                let env = record.and_then(|r| self.server_mod_environment(profile, &r, None));
                (self.server_mods(profile)?, env)
            }
        })
    }

    /// `plan` with what would not fit any more once it is carried out.
    pub(crate) fn look_at_plan(
        &self,
        mods: &ModManager,
        env: &Environment,
        profile: &Profile,
        mut plan: InstallPlan,
    ) -> Result<ModUpdate, LauncherError> {
        let overrides = profile.overrides();
        let dir = mods.mods_dir();
        let (index, unreadable) = scan_dir(&dir, env.loader)
            .map_err(|source| LauncherError::ModsFolder { path: dir, source })?;
        let check = |index: &ModIndex| check_with(index, &unreadable, env, &overrides);
        let new = new_errors(&check(&index), &check(&after(&index, &plan, mods)));
        Ok(ModUpdate {
            problems: untold(new, &mut plan),
            along: Vec::new(),
            plan,
        })
    }

    fn plan_checked(
        &self,
        mods: &ModManager,
        env: &Environment,
        profile: &Profile,
        chosen: &[Update],
        other: &[Update],
        keep: &[InstalledMod],
    ) -> Result<ModUpdate, LauncherError> {
        let overrides = profile.overrides();
        let dir = mods.mods_dir();
        let (index, unreadable): (ModIndex, Vec<(String, ScanError)>) = scan_dir(&dir, env.loader)
            .map_err(|source| LauncherError::ModsFolder { path: dir, source })?;
        let check = |index: &ModIndex| check_with(index, &unreadable, env, &overrides);
        let now = check(&index);

        let mut chosen = chosen.to_vec();
        let mut along: Vec<Along> = Vec::new();
        loop {
            let mut plan = mods.plan_update(&chosen)?;
            let mut then = after(&index, &plan, mods);
            let new = new_errors(&now, &check(&then));
            let before = chosen.len();
            for problem in &new {
                // An update taken for one before may have settled it.
                if !errors(&check(&then)).any(|p| same(p, problem)) {
                    continue;
                }
                let left = |u: &&Update| {
                    !u.installed.off
                        && u.latest.supports(mods.target())
                        && !chosen.iter().any(|c| c.installed == u.installed)
                };
                for update in other.iter().filter(left) {
                    if !is_about(problem, &update.installed.file_name) {
                        continue;
                    }
                    let Some(jar) = mods.read_version(&update.latest) else {
                        continue;
                    };
                    let mut tried = then.clone();
                    tried.remove(&update.installed.file_name);
                    tried.insert(update.latest.file.file_name.clone(), jar);
                    if errors(&check(&tried)).any(|p| same(p, problem)) {
                        continue;
                    }
                    let left_out = keep.contains(&update.installed);
                    if !along.iter().any(|a| a.update == *update) {
                        along.push(Along {
                            update: update.clone(),
                            by: title_of(&plan, &problem.file),
                            left_out,
                        });
                    }
                    if left_out {
                        // Maybe the update of another mod settles it too.
                        continue;
                    }
                    then = tried;
                    chosen.push(update.clone());
                    break;
                }
            }
            if chosen.len() > before {
                continue;
            }
            for a in &along {
                let project = &a.update.installed.project_id;
                let planned = plan.mods.iter_mut();
                for m in planned.filter(|m| m.project.id == *project) {
                    m.required_by = a.by.clone();
                }
            }
            return Ok(ModUpdate {
                problems: untold(new, &mut plan),
                along,
                plan,
            });
        }
    }
}

/// The title of the planned mod whose jar is `file`.
fn title_of(plan: &InstallPlan, file: &str) -> Option<String> {
    let mut mods = plan.mods.iter();
    let mut jars = plan.jars.iter();
    mods.find(|m| m.version.file.file_name.eq_ignore_ascii_case(file))
        .map(|m| m.project.title.clone())
        .or_else(|| {
            let jar = jars.find(|j| j.file_name.eq_ignore_ascii_case(file))?;
            Some(jar.title.clone())
        })
}

/// The mods in `index` once `plan` is carried out.
fn after(index: &ModIndex, plan: &InstallPlan, mods: &ModManager) -> ModIndex {
    let mut index = index.clone();
    for old in plan.mods.iter().filter_map(|m| m.replaces.as_ref()) {
        index.remove(&old.file_name);
    }
    for old in &plan.leaving {
        index.remove(&old.file);
    }
    // One that is off comes switched off, and does nothing.
    for m in plan.mods.iter().filter(|m| !m.off) {
        let jar = match &m.from {
            Some(from) => read_jar(from, mods.target().loader).ok(),
            None => mods.read_version(&m.version),
        };
        if let Some(jar) = jar {
            index.insert(m.version.file.file_name.clone(), jar);
        }
    }
    for j in &plan.jars {
        if let Ok(jar) = read_jar(&j.path, mods.target().loader) {
            index.insert(j.file_name.clone(), jar);
        }
    }
    for s in &plan.switch_on {
        let mut off = index.off_jars().iter();
        let jar = off.find(|j| j.file.eq_ignore_ascii_case(&s.file)).cloned();
        if let Some(j) = jar {
            index.insert(j.file, j.jar);
        }
    }
    index
}

fn errors(report: &Report) -> impl Iterator<Item = &Problem> {
    report.at_least(Severity::Error)
}

/// The errors in `then` that are not in `now`. One that only names another
/// version of the same mod is an old one.
pub(crate) fn new_errors(now: &Report, then: &Report) -> Vec<Problem> {
    errors(then)
        .filter(|p| !errors(now).any(|n| same(n, p)))
        .cloned()
        .collect()
}

/// The mod that `issue` is about, and the copies of it that were found.
fn subject(issue: &Issue) -> Option<(&str, &[Found])> {
    match issue {
        Issue::Missing { id, .. } => Some((id, &[])),
        Issue::WrongVersion { id, found, .. } | Issue::Incompatible { id, found, .. } => {
            Some((id, found))
        }
        _ => None,
    }
}

/// Whether two problems are the same mod's trouble with the same other mod.
fn same(a: &Problem, b: &Problem) -> bool {
    match (subject(&a.issue), subject(&b.issue)) {
        (Some((x, _)), Some((y, _))) => {
            x == y && a.mod_id == b.mod_id && discriminant(&a.issue) == discriminant(&b.issue)
        }
        _ => a == b,
    }
}

/// Whether another version of the jar `file` may take `problem` away: it is
/// the one that has it, or the one it is about.
fn is_about(problem: &Problem, file: &str) -> bool {
    let found = subject(&problem.issue).map_or(&[][..], |(_, found)| found);
    let mut files = found.iter().filter_map(|f| f.file.as_deref());
    problem.file.eq_ignore_ascii_case(file) || files.any(|f| f.eq_ignore_ascii_case(file))
}

/// The `problems` that `plan` does not tell itself. Of those that both know,
/// a plan has a missing mod as such, and only a note about a version that
/// does not fit, which goes.
fn untold(problems: Vec<Problem>, plan: &mut InstallPlan) -> Vec<Problem> {
    let mut out = Vec::new();
    for p in problems {
        let id = subject(&p.issue).map(|(id, _)| id.to_owned());
        if let Issue::Missing { .. } = p.issue {
            if plan.missing.iter().any(|m| Some(&m.id) == id.as_ref()) {
                continue;
            }
        }
        if let (Some(id), Some(title)) = (id, title_of(plan, &p.file)) {
            let note = format!("{title} needs `{id}` ");
            plan.notes.retain(|n| !n.starts_with(&note));
        }
        out.push(p);
    }
    out
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::io::Write as _;
    use std::sync::Arc;

    use ferrite_mods::model::{Channel, InstalledMod, ModFile, ModSource, ModVersion, Target};
    use ferrite_net::Client;
    use ferrite_net::download::CancelToken;
    use ferrite_net::memory::MemoryTransport;
    use ferrite_profile::{LoaderSetting, ModLoader};
    use serde_json::{Value, json};

    use super::*;
    use crate::LauncherConfig;

    fn jar(id: &str, version: &str, relations: Value) -> Vec<u8> {
        let mut zip = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
        zip.start_file::<_, ()>("fabric.mod.json", Default::default())
            .unwrap();
        let mut meta = json!({"schemaVersion": 1, "id": id, "version": version});
        let all = meta.as_object_mut().unwrap();
        all.extend(relations.as_object().unwrap().clone());
        zip.write_all(meta.to_string().as_bytes()).unwrap();
        zip.finish().unwrap().into_inner()
    }

    struct Env {
        dir: tempfile::TempDir,
        net: Arc<MemoryTransport>,
        launcher: Launcher,
        profile: Profile,
        installed: Vec<InstalledMod>,
        updates: Vec<Update>,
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
            Self {
                dir,
                net,
                launcher,
                profile,
                installed: Vec::new(),
                updates: Vec::new(),
            }
        }

        /// Install the mod `id` in version 1.0.0, as it says with `old`, and
        /// with `new` find version 2.0.0 of it.
        fn add(&mut self, id: &str, old: Value, new: Option<Value>) {
            let mods = self.launcher.mods(&self.profile).unwrap();
            let entry: InstalledMod = serde_json::from_value(json!({
                "source": ModSource::Modrinth, "project_id": id, "title": id.to_uppercase(),
                "version_id": format!("{id}1"), "version_number": "1.0.0",
                "channel": Channel::Release, "file_name": format!("{id}-1.jar"),
                "target": Target::new("1.21.1", ModLoader::Fabric), "explicit": true,
            }))
            .unwrap();
            fs::create_dir_all(mods.mods_dir()).unwrap();
            let path = mods.mods_dir().join(&entry.file_name);
            fs::write(path, jar(id, "1.0.0", old)).unwrap();
            self.installed.push(entry.clone());
            let mut manifest = mods.manifest().unwrap();
            manifest.mods = self.installed.clone();
            mods.save_manifest(&manifest).unwrap();
            let Some(new) = new else { return };
            let url = format!("https://cdn/{id}-2.jar");
            let body = jar(id, "2.0.0", new);
            let sha1 = ferrite_net::download::bytes_sha1(&body);
            self.net.route(&url, 200, body);
            let latest = ModVersion {
                source: ModSource::Modrinth,
                project_id: id.into(),
                id: format!("{id}2"),
                name: "2.0.0".into(),
                version_number: "2.0.0".into(),
                channel: Channel::Release,
                game_versions: vec!["1.21.1".into()],
                loaders: vec!["fabric".into()],
                published: "2025".into(),
                file: ModFile {
                    file_name: format!("{id}-2.jar"),
                    url: Some(url),
                    sha1: Some(sha1),
                    size: None,
                },
                dependencies: Vec::new(),
            };
            self.updates.push(Update {
                installed: entry,
                latest,
            });
        }

        fn plan(&self, id: &str) -> ModUpdate {
            self.plan_keeping(id, &[])
        }

        /// The mods `keep` are not to be updated along.
        fn plan_keeping(&self, id: &str, keep: &[&str]) -> ModUpdate {
            let is = |u: &&Update| u.installed.project_id == id;
            let chosen: Vec<Update> = self.updates.iter().filter(is).cloned().collect();
            assert_eq!(chosen.len(), 1);
            let mut keeps = self.installed.clone();
            keeps.retain(|m| keep.contains(&m.project_id.as_str()));
            let (profile, others) = (&self.profile, &self.updates);
            let plan =
                self.launcher
                    .plan_mod_change(Runs::Client, profile, &chosen, others, &keeps);
            plan.unwrap()
        }

        fn jars(&self) -> Vec<String> {
            let dir = self.dir.path().join("instances/p/mods");
            let mut names: Vec<String> = fs::read_dir(dir)
                .unwrap()
                .map(|e| e.unwrap().file_name().into_string().unwrap())
                .collect();
            names.sort();
            names
        }
    }

    fn planned(update: &ModUpdate) -> Vec<(&str, Option<&str>)> {
        let mods = update.plan.mods.iter();
        mods.map(|m| (m.project.title.as_str(), m.required_by.as_deref()))
            .collect()
    }

    #[test]
    fn one_mod_is_updated_and_the_others_stay() {
        let mut e = Env::new();
        e.add("app", json!({}), Some(json!({"depends": {"lib": ">=1"}})));
        e.add("lib", json!({}), Some(json!({})));
        e.add("other", json!({}), Some(json!({})));
        let update = e.plan("app");
        assert!(update.is_plain(), "{update:?}");
        assert_eq!(planned(&update), [("APP", None)]);
        let mods = e.launcher.mods(&e.profile).unwrap();
        mods.apply(&update.plan, &CancelToken::new(), &|_| {})
            .unwrap();
        assert_eq!(e.jars(), ["app-2.jar", "lib-1.jar", "other-1.jar"]);
    }

    #[test]
    fn a_library_that_is_too_old_is_updated_along() {
        let mut e = Env::new();
        e.add("app", json!({}), Some(json!({"depends": {"lib": ">=2"}})));
        // The new library needs a new one of its own, which is found next.
        e.add("lib", json!({}), Some(json!({"depends": {"base": ">=2"}})));
        e.add("base", json!({}), Some(json!({})));
        e.add("other", json!({}), Some(json!({})));
        let update = e.plan("app");
        assert!(!update.is_plain());
        assert_eq!(update.along_titles(), ["LIB", "BASE"]);
        assert_eq!(
            planned(&update),
            [("APP", None), ("LIB", Some("APP")), ("BASE", Some("LIB"))]
        );
        assert!(update.problems.is_empty(), "{:?}", update.problems);
        assert!(update.plan.notes.is_empty(), "{:?}", update.plan.notes);
    }

    #[test]
    fn so_is_a_mod_that_the_new_library_breaks() {
        let mut e = Env::new();
        e.add("lib", json!({}), Some(json!({})));
        let old = json!({"depends": {"lib": "<2"}});
        e.add("app", old.clone(), Some(json!({"depends": {"lib": ">=1"}})));
        e.add("off", old, Some(json!({})));
        e.updates.last_mut().unwrap().installed.off = true;
        e.add("foe", json!({"breaks": {"lib": ">=2"}}), Some(json!({})));
        let mods = e.launcher.mods(&e.profile).unwrap();
        mods.switch(&["off-1.jar".to_owned()], false).unwrap();
        let update = e.plan("lib");
        assert_eq!(update.along_titles(), ["APP", "FOE"]);
        assert_eq!(
            planned(&update),
            [("LIB", None), ("APP", None), ("FOE", None)]
        );
        assert!(update.problems.is_empty(), "{:?}", update.problems);
    }

    #[test]
    fn one_that_is_kept_stays_and_the_problem_is_told() {
        let mut e = Env::new();
        e.add("app", json!({}), Some(json!({"depends": {"lib": ">=2"}})));
        e.add("lib", json!({}), Some(json!({"depends": {"base": ">=2"}})));
        e.add("base", json!({}), Some(json!({})));
        // The new library would break this one, which has no update.
        e.add("foe", json!({"breaks": {"lib": ">=2"}}), None);
        let told = |u: &ModUpdate| -> Vec<String> {
            let problems = u.problems.iter();
            problems.map(|p| format!("{}: {p}", p.file)).collect()
        };
        let about = |u: &ModUpdate| -> Vec<(String, Option<String>, bool)> {
            let along = u.along.iter();
            along
                .map(|a| (a.update.installed.title.clone(), a.by.clone(), a.left_out))
                .collect()
        };
        let update = e.plan("app");
        assert_eq!(update.along_titles(), ["LIB", "BASE"]);
        assert_eq!(told(&update).len(), 1);
        assert!(told(&update)[0].starts_with("foe-1.jar"), "{update:?}");

        // Without the library its own library has no reason to change.
        let update = e.plan_keeping("app", &["lib"]);
        assert_eq!(planned(&update), [("APP", None)]);
        assert_eq!(about(&update), [("LIB".into(), Some("APP".into()), true)]);
        assert!(!update.is_plain() && update.along_titles().is_empty());
        assert_eq!(told(&update).len(), 1);
        assert!(told(&update)[0].starts_with("app-2.jar"), "{update:?}");
        let mods = e.launcher.mods(&e.profile).unwrap();
        mods.apply(&update.plan, &CancelToken::new(), &|_| {})
            .unwrap();
        let jars = ["app-2.jar", "base-1.jar", "foe-1.jar", "lib-1.jar"];
        assert_eq!(e.jars(), jars, "all of them on");
    }

    #[test]
    fn the_others_are_updated_along_when_one_is_kept() {
        let mut e = Env::new();
        e.add("lib", json!({}), Some(json!({})));
        let old = json!({"depends": {"lib": "<2"}});
        for id in ["app", "bee", "cat"] {
            e.add(id, old.clone(), Some(json!({})));
        }
        let left_out = |u: &ModUpdate| -> Vec<bool> {
            let along = u.along.iter();
            along.map(|a| a.left_out).collect()
        };
        assert_eq!(e.plan("lib").along_titles(), ["APP", "BEE", "CAT"]);
        let update = e.plan_keeping("lib", &["bee"]);
        assert_eq!(update.along_titles(), ["APP", "CAT"]);
        assert_eq!(left_out(&update), [false, true, false], "in their places");
        assert_eq!(
            planned(&update),
            [("LIB", None), ("APP", None), ("CAT", None)]
        );
        assert_eq!(update.problems.len(), 1);
        assert_eq!(update.problems[0].file, "bee-1.jar");
        // One that nothing asks for is not brought up.
        assert!(e.plan_keeping("bee", &["cat"]).is_plain());
    }

    #[test]
    fn what_no_update_settles_is_told() {
        let mut e = Env::new();
        e.add("lib", json!({}), Some(json!({"depends": {"base": ">=3"}})));
        // Its update does not help, so it stays.
        let old = json!({"depends": {"lib": "<2", "gone": "*"}});
        e.add("app", old.clone(), Some(old));
        e.add("base", json!({}), Some(json!({})));
        let update = e.plan("lib");
        assert_eq!(planned(&update), [("LIB", None)]);
        assert!(update.along.is_empty() && !update.is_plain());
        let told: Vec<String> = update.problems.iter().map(Problem::to_string).collect();
        assert_eq!(
            told,
            [
                "error: app-1.jar [app] requires lib <2, but lib 2.0.0 (lib-2.jar) is installed",
                "error: lib-2.jar [lib] requires base >=3, but base 1.0.0 (base-1.jar) is installed",
            ],
            "and not that `gone` is missing, which is so now"
        );
        assert!(update.plan.notes.is_empty(), "{:?}", update.plan.notes);
    }
}
