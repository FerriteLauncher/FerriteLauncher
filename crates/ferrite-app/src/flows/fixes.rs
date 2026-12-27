//! Settling what the mods check finds, as far as it takes more than the mods
//! themselves: another mod loader or Java for the profile, and the check of
//! a server after a change. `ferrite_launcher::fixes` says what to offer.

use ferrite_launcher::{
    JavaSetting, Launcher, LauncherError, ModCheckReport, ModProblem, PackRuns, Profile,
    loader_version_fits,
};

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
