//! Resource packs and shader packs of a profile, and which of them the
//! game uses.
//!
//! [`Launcher::packs`] gives the [`PackManager`] of a profile's game
//! directory. Shader packs only load through a shader mod (Iris, or
//! Oculus on older NeoForge); [`Launcher::shader_support`] says whether the
//! profile has one, and [`Launcher::plan_shader_mod`] plans adding Iris
//! (or Oculus where Iris has no build) through the profile's mods.

use std::path::Path;
use std::sync::Arc;

use ferrite_mods::{InstallPlan, InstallRequest, ModSource, ModsError};
use ferrite_net::download::Downloader;
use ferrite_packs::model::{PackKind, PackProvider};
use ferrite_packs::options::{GameOptions, ShaderMod, ShaderSelection};
use ferrite_packs::{PackManager, PackPlan};
use ferrite_profile::{ModLoader, Profile};

use crate::{Launcher, LauncherError};

/// Whether a profile can load shader packs.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ShaderSupport {
    /// The profile's mod loader; shader mods need one.
    pub loader: Option<ModLoader>,
    /// The shader mod found in the profile's `mods` folder.
    pub shader_mod: Option<ShaderMod>,
}

impl ShaderSupport {
    /// The mod whose settings pick the shader pack: the one installed,
    /// otherwise Iris (which a launch with a shader mod added would use).
    pub fn settings_mod(&self) -> ShaderMod {
        self.shader_mod.unwrap_or(ShaderMod::Iris)
    }
}

/// The plan to add a shader mod to a profile.
#[derive(Debug, Clone)]
pub struct ShaderModPlan {
    pub shader_mod: ShaderMod,
    pub plan: InstallPlan,
}

/// Modrinth projects of the shader mods, by slug.
fn modrinth_slug(m: ShaderMod) -> &'static str {
    match m {
        ShaderMod::Iris => "iris",
        ShaderMod::Oculus => "oculus",
    }
}

impl Launcher {
    /// Pack sources, configured like the mod sources from
    /// [`crate::LauncherConfig::mod_endpoints`].
    pub fn pack_providers(&self) -> Vec<Arc<dyn PackProvider>> {
        let e = &self.config.mod_endpoints;
        vec![
            Arc::new(ferrite_sources::modrinth::Modrinth::with_url(
                self.client.clone(),
                &e.modrinth_url,
            )),
            Arc::new(ferrite_sources::curseforge::CurseForge::with_url(
                self.client.clone(),
                &e.curseforge_url,
                e.curseforge_api_key.clone(),
            )),
        ]
    }

    /// Resource packs and shader packs of `profile`, picked for its
    /// Minecraft version. Works for profiles without a mod loader too.
    pub fn packs(&self, profile: &Profile) -> Result<PackManager, LauncherError> {
        let version = self.minecraft_version(profile)?;
        Ok(PackManager::new(
            self.game_dir_of(profile)?,
            version,
            self.pack_providers(),
            Downloader::new(self.client.clone()).concurrency(self.config.concurrency),
        ))
    }

    /// Whether `profile` can load shader packs: its loader and the shader
    /// mod found in its `mods` folder (by the mod ids in the jars).
    pub fn shader_support(&self, profile: &Profile) -> Result<ShaderSupport, LauncherError> {
        let loader = profile.loader.as_ref().map(|l| l.kind);
        let Some(kind) = loader else {
            return Ok(ShaderSupport {
                loader,
                shader_mod: None,
            });
        };
        let dir = self.game_dir_of(profile)?.join("mods");
        let (index, _) = ferrite_mods::scan::scan_dir(&dir, kind)
            .map_err(|source| LauncherError::ModsFolder { path: dir, source })?;
        let shader_mod = [ShaderMod::Iris, ShaderMod::Oculus]
            .into_iter()
            .find(|m| index.provider(m.mod_id()).is_some());
        Ok(ShaderSupport { loader, shader_mod })
    }

    /// Plan adding a shader mod (with its required mods) from Modrinth:
    /// Iris, or Oculus when Iris has no version for the profile (NeoForge
    /// before 1.21). Fails with [`LauncherError::NoModLoader`] for a
    /// profile without a loader and with [`LauncherError::NoShaderMod`]
    /// when neither has a version for the profile.
    pub fn plan_shader_mod(&self, profile: &Profile) -> Result<ShaderModPlan, LauncherError> {
        let mods = self.mods(profile)?;
        for shader_mod in [ShaderMod::Iris, ShaderMod::Oculus] {
            let request = InstallRequest::new(ModSource::Modrinth, modrinth_slug(shader_mod));
            match mods.plan_install(&request) {
                Ok(plan) => return Ok(ShaderModPlan { shader_mod, plan }),
                Err(ModsError::NoCompatibleVersion { .. }) => {}
                Err(e) => return Err(e.into()),
            }
        }
        Err(LauncherError::NoShaderMod(mods.target().to_string()))
    }

    /// After `plan` was applied: keep packs that were on switched on under
    /// their new file names.
    pub fn carry_pack_settings(
        &self,
        profile: &Profile,
        plan: &PackPlan,
    ) -> Result<(), LauncherError> {
        let game_dir = self.game_dir_of(profile)?;
        let mut options: Option<GameOptions> = None;
        for p in &plan.packs {
            let Some(old) = &p.replaces else { continue };
            let new = &p.version.file.file_name;
            if old.file_name.eq_ignore_ascii_case(new) {
                continue;
            }
            match p.kind {
                PackKind::ResourcePack => {
                    if options.is_none() {
                        options = Some(GameOptions::load(&game_dir)?);
                    }
                    let o = options.as_mut().expect("loaded above");
                    o.rename_resource_pack(&old.file_name, new)?;
                }
                PackKind::Shader => {
                    ferrite_packs::options::rename_shader(&game_dir, &old.file_name, new)?;
                }
            }
        }
        if let Some(o) = options {
            o.save()?;
        }
        Ok(())
    }

    /// After another way to give a pack a new file: the same for one pack.
    pub(crate) fn rename_pack(
        &self,
        profile: &Profile,
        kind: PackKind,
        old: &str,
        new: &str,
    ) -> Result<(), LauncherError> {
        let game_dir = self.game_dir_of(profile)?;
        match kind {
            PackKind::ResourcePack => {
                let mut options = GameOptions::load(&game_dir)?;
                options.rename_resource_pack(old, new)?;
                options.save()?;
            }
            PackKind::Shader => {
                ferrite_packs::options::rename_shader(&game_dir, old, new)?;
            }
        }
        Ok(())
    }

    /// Switch the pack `file_name` (in the folder of `kind`) on: a
    /// resource pack at the highest priority, a shader pack as the one the
    /// shader mod uses. Returns whether a settings file changed.
    pub fn enable_pack(
        &self,
        profile: &Profile,
        kind: PackKind,
        file_name: &str,
    ) -> Result<bool, LauncherError> {
        let game_dir = self.game_dir_of(profile)?;
        match kind {
            PackKind::ResourcePack => {
                let mut o = GameOptions::load(&game_dir)?;
                let changed = o.enable_resource_pack(file_name)?;
                if changed {
                    o.save()?;
                }
                Ok(changed)
            }
            PackKind::Shader => {
                let shader_mod = self.shader_support(profile)?.settings_mod();
                Ok(ferrite_packs::options::select_shader(
                    &game_dir,
                    shader_mod,
                    Some(file_name),
                )?)
            }
        }
    }

    /// Switch a resource pack off, or shaders off when `kind` is
    /// [`PackKind::Shader`] (`file_name` is then not needed).
    pub fn disable_pack(
        &self,
        profile: &Profile,
        kind: PackKind,
        file_name: Option<&str>,
    ) -> Result<bool, LauncherError> {
        let game_dir = self.game_dir_of(profile)?;
        match kind {
            PackKind::ResourcePack => {
                let Some(name) = file_name else {
                    return Ok(false);
                };
                let mut o = GameOptions::load(&game_dir)?;
                let changed = o.disable_resource_pack(name)?;
                if changed {
                    o.save()?;
                }
                Ok(changed)
            }
            PackKind::Shader => {
                let shader_mod = self.shader_support(profile)?.settings_mod();
                Ok(ferrite_packs::options::select_shader(
                    &game_dir, shader_mod, None,
                )?)
            }
        }
    }

    /// After a pack's file was removed: drop it from the settings so the
    /// game does not look for it.
    pub fn forget_pack(
        &self,
        profile: &Profile,
        kind: PackKind,
        file_name: &str,
    ) -> Result<(), LauncherError> {
        let game_dir = self.game_dir_of(profile)?;
        match kind {
            PackKind::ResourcePack => {
                let mut o = GameOptions::load(&game_dir)?;
                if o.disable_resource_pack(file_name)? {
                    o.save()?;
                }
            }
            PackKind::Shader => {
                ferrite_packs::options::forget_shader(&game_dir, file_name)?;
            }
        }
        Ok(())
    }

    /// File names of the resource packs that are on, highest priority
    /// first.
    pub fn enabled_resource_packs(&self, profile: &Profile) -> Result<Vec<String>, LauncherError> {
        let o = GameOptions::load(&self.game_dir_of(profile)?)?;
        Ok(o.enabled_files()?)
    }

    /// The shader setting of `profile`, for the shader mod it has (Iris
    /// when it has none).
    pub fn shader_selection(&self, profile: &Profile) -> Result<ShaderSelection, LauncherError> {
        let shader_mod = self.shader_support(profile)?.settings_mod();
        Ok(ferrite_packs::options::shader_selection(
            &self.game_dir_of(profile)?,
            shader_mod,
        )?)
    }
}

/// Whether `name` is a file or folder in the `kind` folder of `game_dir`.
pub fn pack_exists(game_dir: &Path, kind: PackKind, name: &str) -> bool {
    !name.is_empty()
        && !name.contains(['/', '\\'])
        && name != ".."
        && game_dir.join(kind.folder()).join(name).exists()
}
