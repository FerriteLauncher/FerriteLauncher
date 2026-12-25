//! Modpacks: one that becomes a new profile, and one that is added to a
//! profile or its server. Either way the pack is opened and read, what it
//! installs is shown, it is installed, and the files its authors keep on
//! CurseForge are put in place from the user's downloads.

use std::path::PathBuf;

use ferrite_launcher::modpacks::{self, AddPlan, Added, Take, UpdatePlan, Updated};
use ferrite_launcher::{
    FillReport, ImportEvent, ImportPlan, Launcher, LauncherError, ModManager, ModSource,
    OpenedPack, PackRecord, PackRuns, PackSource, Profile, VersionCheck,
};
use ferrite_net::download::{CancelToken, Progress};

/// The user's Downloads folder, where browsers put the files downloaded
/// by hand (none when there is no such folder).
pub fn default_downloads() -> Vec<PathBuf> {
    crate::downloads_folder().into_iter().collect()
}

/// A pack read and planned, with the profile it would become.
pub struct Prepared {
    pub pack: OpenedPack,
    pub plan: ImportPlan,
    /// The profile the import would create (not saved).
    pub profile: Profile,
    /// Whether its Minecraft and loader versions can be used.
    pub check: VersionCheck,
}

/// Open the pack (downloading it from its source first) and plan the
/// import. `name` replaces the pack's own name for the profile.
pub fn prepare(
    launcher: &Launcher,
    source: &PackSource,
    skip_optional: bool,
    name: Option<&str>,
    cancel: &CancelToken,
    on_progress: &(dyn Fn(&Progress) + Sync),
) -> Result<Prepared, LauncherError> {
    let mut pack = launcher.open_modpack(source, None, cancel, on_progress)?;
    let plan = launcher.plan_modpack(&mut pack, skip_optional)?;
    let (profile, _) = launcher.modpack_profile(&plan, name)?;
    let check = launcher.check_versions(&profile);
    Ok(Prepared {
        pack,
        plan,
        profile,
        check,
    })
}

/// Plan again, with or without the pack's optional files.
pub fn replan(
    launcher: &Launcher,
    prepared: &mut Prepared,
    skip_optional: bool,
) -> Result<(), LauncherError> {
    prepared.plan = launcher.plan_modpack(&mut prepared.pack, skip_optional)?;
    Ok(())
}

/// What an import made.
#[derive(Debug, Clone)]
pub struct Imported {
    pub profile: Profile,
    pub record: PackRecord,
    /// Files the authors keep on CurseForge, looked for in `fill_from`
    /// (none when the pack has no such files or no folder was given).
    pub filled: Option<FillReport>,
}

impl Imported {
    /// Files still to be downloaded by hand.
    pub fn missing(&self) -> &[ferrite_launcher::BlockedFile] {
        match &self.filled {
            Some(f) => &f.missing,
            None => &self.record.blocked,
        }
    }

    /// Look for the files that have to be downloaded by hand in `dirs`.
    /// The pack is imported, whether they can be looked for or not; they
    /// stay missing then, and the next look tells why.
    pub fn fill(&mut self, launcher: &Launcher, dirs: &[PathBuf]) {
        if !self.record.blocked.is_empty() && !dirs.is_empty() {
            self.filled = launcher.fill_modpack(&self.profile, dirs).ok();
        }
    }
}

/// Create the profile and install the pack into it; then look for the
/// files that have to be downloaded by hand in `fill_from`.
pub fn import(
    launcher: &Launcher,
    pack: &mut OpenedPack,
    plan: &ImportPlan,
    name: Option<&str>,
    fill_from: &[PathBuf],
    cancel: &CancelToken,
    on_event: &(dyn Fn(ImportEvent) + Sync),
) -> Result<Imported, LauncherError> {
    let (profile, record) = launcher.import_modpack(pack, plan, name, cancel, on_event)?;
    let mut imported = Imported {
        profile,
        record,
        filled: None,
    };
    imported.fill(launcher, fill_from);
    Ok(imported)
}

/// The mods of a profile, or those of its server.
pub fn mods_of(
    launcher: &Launcher,
    profile: &Profile,
    runs: PackRuns,
) -> Result<ModManager, LauncherError> {
    match runs {
        PackRuns::Client => launcher.mods(profile),
        PackRuns::Server => launcher.server_mods(profile),
    }
}

/// The projects that the packs there came from, where that is known.
pub fn projects_there(
    launcher: &Launcher,
    profile: &Profile,
    runs: PackRuns,
) -> Result<Vec<(ModSource, String)>, LauncherError> {
    let packs = modpacks::modpacks(&mods_of(launcher, profile, runs)?)?;
    let records = packs.into_iter().map(|p| p.record);
    let projects = records.filter_map(|r| Some((r.format.source(), r.project_id?)));
    Ok(projects.collect())
}

/// A pack read and planned for a profile or its server.
pub struct PreparedAdd {
    pub pack: OpenedPack,
    pub plan: AddPlan,
    pub runs: PackRuns,
}

/// Open the pack, in its newest version for the profile unless `source`
/// names one, and plan adding it.
pub fn prepare_add(
    launcher: &Launcher,
    source: &PackSource,
    profile: &Profile,
    runs: PackRuns,
    skip_optional: bool,
    cancel: &CancelToken,
    on_progress: &(dyn Fn(&Progress) + Sync),
) -> Result<PreparedAdd, LauncherError> {
    let mods = mods_of(launcher, profile, runs)?;
    let mut pack = launcher.open_modpack(source, Some(mods.target()), cancel, on_progress)?;
    let plan = launcher.plan_modpack_add(runs, &mut pack, &mods, skip_optional)?;
    Ok(PreparedAdd { pack, plan, runs })
}

/// Plan again, with or without the pack's optional files.
pub fn replan_add(
    launcher: &Launcher,
    prepared: &mut PreparedAdd,
    profile: &Profile,
    skip_optional: bool,
) -> Result<(), LauncherError> {
    let mods = mods_of(launcher, profile, prepared.runs)?;
    let pack = &mut prepared.pack;
    prepared.plan = launcher.plan_modpack_add(prepared.runs, pack, &mods, skip_optional)?;
    Ok(())
}

/// A version of a pack read, and what it changes about the one that is
/// there.
pub struct PreparedUpdate {
    pub pack: OpenedPack,
    pub plan: UpdatePlan,
    pub runs: PackRuns,
}

/// Get the version `version` of the pack `key` and plan putting it in the
/// place of the one that is there.
pub fn prepare_update(
    launcher: &Launcher,
    profile: &Profile,
    runs: PackRuns,
    key: &str,
    version: &str,
    cancel: &CancelToken,
    on_progress: &(dyn Fn(&Progress) + Sync),
) -> Result<PreparedUpdate, LauncherError> {
    let (pack, plan) =
        launcher.plan_modpack_update(runs, profile, key, version, cancel, on_progress)?;
    Ok(PreparedUpdate { pack, plan, runs })
}

/// Make the update; then look for the files that have to be downloaded by
/// hand in `fill_from`.
pub fn update(
    launcher: &Launcher,
    prepared: &mut PreparedUpdate,
    take: Take,
    profile: &Profile,
    fill_from: &[PathBuf],
    cancel: &CancelToken,
    on_event: &(dyn Fn(ImportEvent) + Sync),
) -> Result<(Updated, Option<FillReport>), LauncherError> {
    let (pack, plan) = (&mut prepared.pack, &prepared.plan);
    let updated =
        launcher.update_modpack(prepared.runs, profile, pack, plan, take, cancel, on_event)?;
    let look = !updated.record.blocked.is_empty() && !fill_from.is_empty();
    let filled = look.then(|| launcher.fill_modpack(profile, fill_from).ok());
    Ok((updated, filled.flatten()))
}

/// Add the pack; then look for the files that have to be downloaded by hand
/// in `fill_from`. Returns those that are still missing.
pub fn add(
    launcher: &Launcher,
    prepared: &mut PreparedAdd,
    profile: &Profile,
    fill_from: &[PathBuf],
    cancel: &CancelToken,
    on_event: &(dyn Fn(ImportEvent) + Sync),
) -> Result<(Added, Option<FillReport>), LauncherError> {
    let mods = mods_of(launcher, profile, prepared.runs)?;
    let (pack, plan) = (&mut prepared.pack, &prepared.plan);
    let added = launcher.add_modpack(pack, plan, &mods, cancel, on_event)?;
    let look = !added.record.blocked.is_empty() && !fill_from.is_empty();
    // The pack is added, whether they can be looked for or not.
    let filled = look.then(|| launcher.fill_modpack(profile, fill_from).ok());
    Ok((added, filled.flatten()))
}
