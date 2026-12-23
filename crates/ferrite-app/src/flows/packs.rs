//! Resource packs and shader packs of a profile: the list with which ones
//! are on, plan-then-apply for adding and updating, the order of the
//! resource packs, and removing.

use ferrite_launcher::{
    InstalledPack, Launcher, LauncherError, ModSource, PackKind, PackManager, PackPlan,
    PackUpdateCheck, PacksError, Profile, RemovedPack, ShaderSupport,
};
use ferrite_net::download::{CancelToken, Progress};

/// One pack in a pack folder.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PackRow {
    /// File (or folder) name in the pack folder.
    pub name: String,
    /// The record, for packs the launcher installed.
    pub installed: Option<InstalledPack>,
    /// A folder rather than a `.zip` (always added by hand).
    pub is_dir: bool,
    /// The game uses it: a resource pack that is on, or the shader pack
    /// picked while shaders are on.
    pub on: bool,
    /// It was picked for this other Minecraft version.
    pub other_version: Option<String>,
    /// It was picked without looking at the Minecraft version.
    pub any_version: bool,
    /// Its file is not in the folder.
    pub file_missing: bool,
}

impl PackRow {
    pub fn title(&self) -> &str {
        self.installed.as_ref().map_or(&self.name, |p| &p.title)
    }
}

/// The packs of one kind in a profile's game directory.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PackList {
    pub kind: PackKind,
    /// The Minecraft version packs are picked for.
    pub game_version: String,
    /// Recorded packs first, then the ones added by hand.
    pub rows: Vec<PackRow>,
    /// Resource packs that are on, highest priority first.
    pub enabled: Vec<String>,
    /// Shader packs: whether the profile can load them.
    pub shader: Option<ShaderSupport>,
}

pub fn list(
    launcher: &Launcher,
    profile: &Profile,
    kind: PackKind,
) -> Result<PackList, LauncherError> {
    let packs = launcher.packs(profile)?;
    let manifest = packs.manifest()?;
    let (enabled, shader, picked) = match kind {
        PackKind::ResourcePack => (launcher.enabled_resource_packs(profile)?, None, None),
        PackKind::Shader => {
            let selection = launcher.shader_selection(profile)?;
            let picked = selection.pack.filter(|_| selection.enabled);
            (Vec::new(), Some(launcher.shader_support(profile)?), picked)
        }
    };
    let is_on = |name: &str| enabled.iter().any(|e| e == name) || picked.as_deref() == Some(name);
    let dir = packs.dir(kind);
    let mut rows: Vec<PackRow> = manifest
        .of_kind(kind)
        .map(|p| PackRow {
            name: p.file_name.clone(),
            on: is_on(&p.file_name),
            other_version: p.game_version.clone().filter(|g| g != packs.game_version()),
            any_version: p.game_version.is_none(),
            file_missing: !dir.join(&p.file_name).is_file(),
            is_dir: false,
            installed: Some(p.clone()),
        })
        .collect();
    rows.extend(packs.local_packs(kind)?.into_iter().map(|l| PackRow {
        on: is_on(&l.name),
        name: l.name,
        installed: None,
        is_dir: l.is_dir,
        other_version: None,
        any_version: false,
        file_missing: false,
    }));
    Ok(PackList {
        kind,
        game_version: packs.game_version().to_owned(),
        rows,
        enabled,
        shader,
    })
}

/// Download `plan` and keep packs that were on switched on under their
/// new file names. Returns the file names installed.
pub fn apply(
    launcher: &Launcher,
    profile: &Profile,
    plan: &PackPlan,
    cancel: &CancelToken,
    on_progress: &(dyn Fn(&Progress) + Sync),
) -> Result<Vec<String>, LauncherError> {
    let packs = launcher.packs(profile)?;
    let installed = packs.apply(plan, cancel, on_progress)?;
    launcher.carry_pack_settings(profile, plan)?;
    Ok(installed.into_iter().map(|p| p.file_name).collect())
}

#[derive(Debug, thiserror::Error)]
pub enum UpdateError {
    #[error("no installed {kind} matches {name:?}")]
    NotInstalled { kind: PackKind, name: String },
    #[error("{name:?} matches several installed {kind}s; use the project id")]
    Ambiguous { kind: PackKind, name: String },
    #[error(transparent)]
    Packs(#[from] PacksError),
}

/// Newer versions of the installed packs of `kind` (only those `names`
/// match, when any are given), and the plan that installs them when
/// there are any. The check also lists packs that have no version for
/// the profile's Minecraft version yet.
pub fn updates(
    packs: &PackManager,
    kind: PackKind,
    names: &[String],
) -> Result<(PackUpdateCheck, Option<PackPlan>), UpdateError> {
    let manifest = packs.manifest()?;
    for name in names {
        match manifest.find(kind, name, None).len() {
            0 => {
                return Err(UpdateError::NotInstalled {
                    kind,
                    name: name.clone(),
                });
            }
            1 => {}
            _ => {
                return Err(UpdateError::Ambiguous {
                    kind,
                    name: name.clone(),
                });
            }
        }
    }
    let mut check = packs.check_updates(Some(kind))?;
    if !names.is_empty() {
        check
            .updates
            .retain(|u| names.iter().any(|n| u.installed.matches(n)));
        check.no_fit.retain(|p| names.iter().any(|n| p.matches(n)));
    }
    if check.updates.is_empty() {
        return Ok((check, None));
    }
    let plan = packs.plan_update(&check.updates)?;
    Ok((check, Some(plan)))
}

/// Switch on exactly the resource packs in `files`, highest priority
/// first, in that order. Packs not named keep their state.
pub fn set_order(
    launcher: &Launcher,
    profile: &Profile,
    files: &[String],
) -> Result<(), LauncherError> {
    // Each switch-on puts a pack on top, so the last one switched on ends
    // up highest.
    for file in files.iter().rev() {
        launcher.enable_pack(profile, PackKind::ResourcePack, file)?;
    }
    Ok(())
}

/// Remove a pack (recorded, or a `.zip` added by hand) and take it out of
/// the game's settings.
pub fn remove(
    launcher: &Launcher,
    profile: &Profile,
    kind: PackKind,
    key: &str,
    source: Option<ModSource>,
) -> Result<RemovedPack, LauncherError> {
    let removed = launcher.packs(profile)?.remove(kind, key, source)?;
    let file = match &removed {
        RemovedPack::Recorded(p) => &p.file_name,
        RemovedPack::Local(l) => &l.name,
    };
    launcher.forget_pack(profile, kind, file)?;
    Ok(removed)
}

#[cfg(test)]
mod tests {
    use super::*;
    use ferrite_launcher::LauncherConfig;

    #[test]
    fn order_and_list_of_resource_packs() {
        let dir = tempfile::tempdir().unwrap();
        let launcher = Launcher::new(LauncherConfig::new(dir.path()));
        // A plain version id, so no manifest is needed to name it.
        let profile = Profile::new("p", "P", "1.21.1");
        let packs = launcher.packs(&profile).unwrap();
        let folder = packs.dir(PackKind::ResourcePack);
        std::fs::create_dir_all(folder.join("Folder Pack")).unwrap();
        for f in ["a.zip", "b.zip"] {
            std::fs::write(folder.join(f), b"zip").unwrap();
        }
        set_order(&launcher, &profile, &["b.zip".into(), "a.zip".into()]).unwrap();
        let l = list(&launcher, &profile, PackKind::ResourcePack).unwrap();
        assert_eq!(l.enabled, ["b.zip", "a.zip"]);
        set_order(&launcher, &profile, &["a.zip".into(), "b.zip".into()]).unwrap();
        let l = list(&launcher, &profile, PackKind::ResourcePack).unwrap();
        assert_eq!(l.enabled, ["a.zip", "b.zip"]);
        let names: Vec<_> = l
            .rows
            .iter()
            .map(|r| (r.name.as_str(), r.on, r.is_dir))
            .collect();
        assert!(names.contains(&("a.zip", true, false)));
        assert!(names.contains(&("Folder Pack", false, true)));

        remove(&launcher, &profile, PackKind::ResourcePack, "a.zip", None).unwrap();
        let l = list(&launcher, &profile, PackKind::ResourcePack).unwrap();
        assert_eq!(l.enabled, ["b.zip"]);
        assert!(!folder.join("a.zip").exists());
    }
}
