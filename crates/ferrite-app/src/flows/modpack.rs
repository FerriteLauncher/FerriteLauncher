//! Importing a modpack as a new profile: open and read the pack, show
//! what it installs and the profile it becomes, import it, and put the
//! files its authors keep on CurseForge in place from the user's
//! downloads.

use std::path::PathBuf;

use ferrite_launcher::{
    FillReport, ImportEvent, ImportPlan, Launcher, LauncherError, OpenedPack, PackRecord,
    PackSource, Profile, VersionCheck,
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
    let mut pack = launcher.open_modpack(source, cancel, on_progress)?;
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
