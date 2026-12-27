//! Settling what the mods check finds, as far as it takes more than the mods
//! themselves: another mod loader or Java for the profile, and the check of
//! a server after a change. `ferrite_launcher::fixes` says what to offer.

use ferrite_launcher::switch::SwitchPlan;
use ferrite_launcher::{
    DependencyOverride, JavaSetting, Launcher, LauncherError, ModCheckReport, ModProblem, PackRuns,
    Profile, ProfilesError, loader_version_fits, modpacks,
};

use crate::flows::modpack::mods_of;
use crate::flows::server::set_shared;
use crate::{Problem, catalog};

/// The newest version of the profile's mod loader that takes `problem` away,
/// a stable one if there is one. `None` when none does.
pub fn fitting_loader(
    launcher: &Launcher,
    profile: &Profile,
    report: &ModCheckReport,
    problem: &ModProblem,
) -> Result<Option<String>, Problem> {
    let (kind, env) = (report.environment.loader, &report.environment);
    let minecraft = env.minecraft.as_deref().unwrap_or(&profile.version);
    let mut versions = catalog::loader_versions(launcher, kind, minecraft)?;
    versions.retain(|v| {
        let is_other = env.loader_version.as_ref() != Some(&v.version);
        is_other && loader_version_fits(problem, kind, &v.version)
    });
    let stable = versions.iter().position(|v| v.stable);
    let best = stable.or((!versions.is_empty()).then_some(0));
    Ok(best.map(|i| versions.swap_remove(i).version))
}

/// Have the profile `id` run with this version of its mod loader.
pub fn set_loader(launcher: &Launcher, id: &str, version: &str) -> Result<Profile, LauncherError> {
    change(launcher, id, |p| {
        if let Some(loader) = &mut p.loader {
            loader.version = Some(version.to_owned());
        }
    })
}

/// Have the game of the profile `id`, or its server, run with this Java.
pub fn set_java(
    launcher: &Launcher,
    id: &str,
    runs: PackRuns,
    major: u32,
) -> Result<Profile, LauncherError> {
    let java = JavaSetting::Version { major };
    change(launcher, id, |p| match (runs, &mut p.server) {
        (PackRuns::Client, _) => p.java = java,
        (PackRuns::Server, Some(server)) => server.java = java,
        (PackRuns::Server, None) => {}
    })
}

fn change(
    launcher: &Launcher,
    id: &str,
    change: impl FnOnce(&mut Profile),
) -> Result<Profile, LauncherError> {
    let store = launcher.profiles();
    let mut profile = store.get(id)?;
    change(&mut profile);
    store.save(&profile)?;
    Ok(profile)
}

/// Have the loader pass over what mods of the profile `id` say about others.
pub fn ignore(
    launcher: &Launcher,
    id: &str,
    overrides: Vec<DependencyOverride>,
) -> Result<Profile, LauncherError> {
    let store = launcher.profiles();
    let mut profile = store.get(id)?;
    for o in overrides {
        profile.add_override(o).map_err(ProfilesError::from)?;
    }
    store.save(&profile)?;
    Ok(profile)
}

/// What [`switch`] did.
#[derive(Debug, Clone, PartialEq)]
pub enum Switched {
    /// They are switched. The profile when that changed it.
    Done(Option<Box<Profile>>),
    /// Nothing changed: it matters to other mods.
    Ask(SwitchPlan),
}

/// Switch the jars `files` among the mods of `profile`, or of its server,
/// where one that the server has from the profile is left out or put back.
/// Unless `anyway`, only when no other mod needs them.
pub fn switch(
    launcher: &Launcher,
    profile: &Profile,
    runs: PackRuns,
    files: &[String],
    on: bool,
    anyway: bool,
) -> Result<Switched, LauncherError> {
    let mods = mods_of(launcher, profile, runs)?;
    let plan = mods.plan_switch(files, on)?;
    if !anyway && !plan.is_plain() {
        return Ok(Switched::Ask(plan));
    }
    let mut own = files.to_vec();
    let mut saved = None;
    if runs == PackRuns::Server && !on {
        for m in launcher.server_shared_mods(profile)? {
            if m.included && own.contains(&m.file_name) {
                own.retain(|f| *f != m.file_name);
                let runs = m.runs_on_server;
                let changed = set_shared(launcher, &profile.id, &m.key, runs, on)?;
                saved = Some(Box::new(changed));
            }
        }
    }
    modpacks::switch_mods(&mods, &own, on)?;
    Ok(Switched::Done(saved))
}

/// Check the mods of `profile`, or of its server, as they are now. `before`
/// is the report of the last check, which knows the Java of the server.
pub fn check_again(
    launcher: &Launcher,
    profile: &Profile,
    runs: PackRuns,
    before: Option<&ModCheckReport>,
) -> Result<Option<ModCheckReport>, LauncherError> {
    if runs == PackRuns::Client {
        return launcher.check_mods(profile).map(Some);
    }
    let Some(record) = launcher.server_dir(profile).record()? else {
        return Ok(None);
    };
    launcher.sync_server_mods(profile)?;
    let java = match profile.server.as_ref().map(|s| &s.java) {
        Some(JavaSetting::Version { major }) => Some(*major),
        _ => before.and_then(|r| r.environment.java),
    };
    launcher.check_server_mods(profile, &record, java)
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::sync::Arc;

    use ferrite_launcher::{LauncherConfig, LoaderSetting, ModLoader, ServerSetting};
    use ferrite_net::Client;
    use ferrite_net::memory::MemoryTransport;

    use super::*;

    const META: &str = "https://meta.fabricmc.net/v2/versions/loader";

    /// A jar with one Fabric mod that needs `depends`.
    fn jar(id: &str, depends: &str) -> Vec<u8> {
        use std::io::Write as _;
        let mut zip = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
        let options = zip::write::SimpleFileOptions::default();
        zip.start_file("fabric.mod.json", options).unwrap();
        let says = format!(
            r#"{{"schemaVersion": 1, "id": "{id}", "version": "1.0.0", "depends": {depends}}}"#
        );
        zip.write_all(says.as_bytes()).unwrap();
        zip.finish().unwrap().into_inner()
    }

    /// A profile with a server and these mods.
    fn env(net: MemoryTransport, jars: &[(&str, &str)]) -> (tempfile::TempDir, Launcher, Profile) {
        let dir = tempfile::tempdir().unwrap();
        let config = LauncherConfig::new(dir.path());
        let launcher = Launcher::with_client(config, Client::new(Arc::new(net)));
        let mut profile = Profile::new("p", "P", "1.21.1");
        profile.loader = Some(LoaderSetting {
            kind: ModLoader::Fabric,
            version: Some("0.15.0".into()),
        });
        profile.server = Some(ServerSetting::default());
        launcher.profiles().save(&profile).unwrap();
        let mods = launcher.mods(&profile).unwrap().mods_dir();
        fs::create_dir_all(&mods).unwrap();
        for (id, depends) in jars {
            fs::write(mods.join(format!("{id}.jar")), jar(id, depends)).unwrap();
        }
        (dir, launcher, profile)
    }

    #[test]
    fn the_newest_stable_loader_that_fits_is_chosen() {
        let net = MemoryTransport::new();
        let version = |v: &str, stable: bool| {
            format!(r#"{{"loader": {{"version": "{v}", "stable": {stable}}}}}"#)
        };
        let all = [
            version("0.18.0", false),
            version("0.17.0", true),
            version("0.16.0", true),
            version("0.15.0", true),
        ];
        net.route(
            &format!("{META}/1.21.1"),
            200,
            format!("[{}]", all.join(",")),
        );
        let wants = [
            (r#"{"fabricloader": ">=0.16"}"#, Some("0.17.0")),
            (r#"{"fabricloader": ">=0.17.1"}"#, Some("0.18.0")),
            (r#"{"fabricloader": ">=1"}"#, None),
        ];
        let (_dir, launcher, profile) = env(net, &[]);
        let mods = launcher.mods(&profile).unwrap().mods_dir();
        for (depends, best) in wants {
            fs::write(mods.join("a.jar"), jar("a", depends)).unwrap();
            let report = launcher.check_mods(&profile).unwrap();
            let problem = &report.problems[0];
            let found = fitting_loader(&launcher, &profile, &report, problem).unwrap();
            assert_eq!(found.as_deref(), best, "{depends}");
        }
        let saved = set_loader(&launcher, "p", "0.17.0").unwrap();
        assert_eq!(saved, launcher.profiles().get("p").unwrap());
        assert_eq!(saved.loader.unwrap().version.as_deref(), Some("0.17.0"));
    }

    #[test]
    fn java_is_set_for_what_was_checked() {
        let (_dir, launcher, _) = env(MemoryTransport::new(), &[]);
        let new = JavaSetting::Version { major: 25 };
        let server = set_java(&launcher, "p", PackRuns::Server, 25).unwrap();
        assert_eq!(server.java, JavaSetting::default());
        assert_eq!(server.server.unwrap().java, new);
        let game = set_java(&launcher, "p", PackRuns::Client, 25).unwrap();
        assert_eq!(game.java, new);
    }

    #[test]
    fn what_is_ignored_is_found_no_more() {
        let jars = [("a", r#"{"b": "*"}"#)];
        let (_dir, launcher, profile) = env(MemoryTransport::new(), &jars);
        let check = |p: &Profile| {
            let report = check_again(&launcher, p, PackRuns::Client, None).unwrap();
            report.unwrap().problems.len()
        };
        assert_eq!(check(&profile), 1);
        let ignored = vec![DependencyOverride::new("a", "b").unwrap()];
        assert_eq!(check(&ignore(&launcher, "p", ignored).unwrap()), 0);
    }

    #[test]
    fn one_that_others_need_is_switched_off_only_when_told_so() {
        let jars = [("a", r#"{"b": "*"}"#), ("b", "{}")];
        let (_dir, launcher, profile) = env(MemoryTransport::new(), &jars);
        let mods = launcher.mods(&profile).unwrap().mods_dir();
        let file = |name: &str| vec![name.to_owned()];
        let off = |name: &str, runs, anyway| {
            switch(&launcher, &profile, runs, &file(name), false, anyway).unwrap()
        };
        let Switched::Ask(plan) = off("b.jar", PackRuns::Client, false) else {
            panic!("a needs it");
        };
        assert_eq!(plan.also.len(), 1);
        assert!(mods.join("b.jar").exists());
        assert_eq!(off("b.jar", PackRuns::Client, true), Switched::Done(None));
        assert!(!mods.join("b.jar").exists());
        assert_eq!(off("a.jar", PackRuns::Client, false), Switched::Done(None));
    }

    #[test]
    fn a_mod_of_the_profile_is_only_left_out_of_the_server() {
        let (_dir, launcher, profile) = env(MemoryTransport::new(), &[("a", "{}")]);
        let files = ["a.jar".to_owned()];
        let done = switch(&launcher, &profile, PackRuns::Server, &files, false, true).unwrap();
        let Switched::Done(Some(profile)) = done else {
            panic!("the profile changed: {done:?}");
        };
        assert_eq!(profile.server.as_ref().unwrap().left_out.len(), 1);
        let mods = launcher.mods(&profile).unwrap().mods_dir();
        assert!(mods.join("a.jar").exists(), "the game still has it");
    }
}
