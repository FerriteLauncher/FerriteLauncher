//! Dependency overrides: written into the loader's own override file
//! right before the game starts ([`Launcher::apply_dependency_overrides`]).

use ferrite_loader_overrides::{Declared, Plan, SyncReport, reads_overrides};
use ferrite_profile::{ModLoader, OverrideMode};

use crate::{LaunchEvent, Launcher, LauncherError, Prepared, mod_check::mod_loader};

impl Launcher {
    /// Make the loader's override file in the game directory hold the
    /// configured dependency overrides, and remove the ones the launcher
    /// wrote earlier that no longer apply (also for a version without a
    /// mod loader). The jars in `mods` are not touched; they are read
    /// when an override keeps a relation with any version, because the
    /// files can only say that for relations the mod declares. Warns when
    /// the installed loader is too old to read the file.
    pub fn apply_dependency_overrides(
        &self,
        prepared: &Prepared,
        on_event: &(dyn Fn(LaunchEvent) + Sync),
    ) -> Result<SyncReport, LauncherError> {
        let loader = ferrite_loaders::installed_loader(&prepared.installed.version);
        let kind = loader.as_ref().map(|l| mod_loader(l.kind));
        let overrides = &self.config.dependency_overrides;
        let plan = match kind {
            Some(kind) if !overrides.is_empty() => {
                let declared = if overrides.any_with(OverrideMode::AnyVersion) {
                    let dir = self.game_dir().join("mods");
                    let (index, _) = ferrite_mod_scan::scan_dir(&dir, kind)
                        .map_err(|source| LauncherError::ModsFolder { path: dir, source })?;
                    Declared::from_index(&index)
                } else {
                    Declared::default()
                };
                ferrite_loader_overrides::plan(kind, overrides, &declared)
            }
            _ => Plan::default(),
        };
        let report = ferrite_loader_overrides::sync(&self.game_dir(), kind, &plan)?;
        let Some(loader) = loader else {
            if !overrides.is_empty() {
                on_event(LaunchEvent::Warning(
                    "dependency overrides need a mod loader; they were not applied".into(),
                ));
            }
            return Ok(report);
        };
        if overrides.is_empty() {
            return Ok(report);
        }
        on_event(LaunchEvent::DependencyOverrides(
            overrides.iter().map(ToString::to_string).collect(),
        ));
        let kind = mod_loader(loader.kind);
        if reads_overrides(kind, &loader.version, loader.fml_version.as_deref()) == Some(false) {
            let what = match kind {
                ModLoader::Fabric => format!(
                    "Fabric Loader {} reads dependency overrides only from version {}",
                    loader.version,
                    ferrite_loader_overrides::FABRIC_SINCE
                ),
                ModLoader::NeoForge => format!(
                    "NeoForge {} (FancyModLoader {}) does not read dependency overrides; \
                     NeoForge for Minecraft 1.21.1 and later does",
                    loader.version,
                    loader.fml_version.as_deref().unwrap_or("?")
                ),
            };
            on_event(LaunchEvent::Warning(format!(
                "{what}, so they have no effect"
            )));
        }
        Ok(report)
    }
}
