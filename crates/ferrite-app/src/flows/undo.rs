//! Undoing the last update of a profile's mods. It is never done by
//! itself: when the game fails after an update, [`crate::flows::play`]
//! says that there is a way back, and the player decides.

use ferrite_launcher::modpacks::LastUpdate;
use ferrite_launcher::{Launcher, ModUndo, PackRuns, Profile, UndoPlan, UndoStep, UpdateRun};

pub use ferrite_launcher::{LauncherError, ModsError};

/// How many mods the update changed, for one line about it, without those
/// that only came with it.
pub fn updated(plan: &UndoPlan) -> usize {
    let had_it = |s: &&UndoStep| match plan.again {
        true => s.from.is_some(),
        false => s.to.is_some(),
    };
    plan.steps.iter().filter(had_it).count()
}

/// Remember how the game went with the mods of the profile `id`, for the
/// update that is kept. Problems with that stop nothing.
pub(crate) fn remember(launcher: &Launcher, id: Option<&str>, run: UpdateRun) -> Option<Profile> {
    let profile = launcher.profiles().get(id?).ok()?;
    profile.loader.as_ref()?;
    launcher.mods(&profile).ok()?.update_ran(run).ok()?;
    let _ = launcher.modpack_update_ran(&profile, run);
    Some(profile)
}

/// What to offer when the game failed last: going back to the mods with
/// which it still worked. `None` when no update came between, or when the
/// old mods are for another version of the game than the profile has now.
pub fn offer(launcher: &Launcher, profile: &Profile) -> Option<UndoPlan> {
    let plan = launcher.mods(profile).ok()?.plan_undo().ok()??;
    let fits = plan.other_target.is_none() && updated(&plan) > 0;
    (fits && !plan.again && plan.run == Some(UpdateRun::Failed)).then_some(plan)
}

/// The same for the update of a modpack.
pub fn offer_pack(launcher: &Launcher, profile: &Profile) -> Option<LastUpdate> {
    let plan = launcher
        .last_modpack_update(PackRuns::Client, profile)
        .ok()??;
    (!plan.again && plan.run == Some(UpdateRun::Failed)).then_some(plan)
}

/// Carry out what [`Launcher::plan_mod_undo`] said.
pub fn undo(launcher: &Launcher, profile: &Profile, undo: &ModUndo) -> Result<(), LauncherError> {
    Ok(launcher.mods(profile)?.undo(&undo.plan)?)
}
