//! Checking the mods of a game directory: on demand for a profile
//! ([`Launcher::check_mods`]) and before a launch
//! ([`Launcher::check_before_launch`]).

use std::fs;
use std::path::Path;

use ferrite_loaders::{InstalledLoader, LoaderKind};
use ferrite_meta::VersionJson;
use ferrite_mods::check::{Environment, Report};
use ferrite_profile::{ModCheck, ModLoader, Overrides, Profile};

use crate::{JavaChoice, Launcher, LauncherError, Prepared, profile_loader};

pub(crate) fn mod_loader(kind: LoaderKind) -> ModLoader {
    match kind {
        LoaderKind::Fabric => ModLoader::Fabric,
        LoaderKind::NeoForge => ModLoader::NeoForge,
    }
}

/// Read and check the `mods` folder of `game_dir`, with the relations
/// `overrides` drop left out.
fn check_dir(
    game_dir: &Path,
    env: &Environment,
    overrides: &Overrides,
) -> Result<Report, LauncherError> {
    let dir = game_dir.join("mods");
    let (index, unreadable) = ferrite_mods::scan::scan_dir(&dir, env.loader)
        .map_err(|source| LauncherError::ModsFolder { path: dir, source })?;
    Ok(ferrite_mods::check::check_with(
        &index,
        &unreadable,
        env,
        overrides,
    ))
}

/// The version of MixinExtras that a loader brings along: Fabric Loader's jar
/// or, for NeoForge, the one with its own code, both in `libraries`.
pub(crate) fn mixin_extras(libraries: &Path, kind: ModLoader, version: &str) -> Option<String> {
    let jar = match kind {
        ModLoader::Fabric => {
            format!("net/fabricmc/fabric-loader/{version}/fabric-loader-{version}.jar")
        }
        ModLoader::NeoForge => {
            format!("net/neoforged/neoforge/{version}/neoforge-{version}-universal.jar")
        }
    };
    ferrite_mods::scan::mixin_extras_in(&ferrite_paths::join_relative(libraries, &jar), kind)
}

/// The version that `javafml` answers with when `loader` runs with the
/// libraries in `libraries`.
fn javafml_version(libraries: &Path, loader: &InstalledLoader) -> Option<String> {
    let fml = loader.fml_version.as_deref()?;
    Some(ferrite_loaders::javafml_version(libraries, fml))
}

impl Launcher {
    fn mixin_extras(&self, loader: &InstalledLoader) -> Option<String> {
        let kind = mod_loader(loader.kind);
        mixin_extras(&self.layout.libraries_dir(), kind, &loader.version)
    }

    /// The game a launch of `prepared` runs, as far as mods care. `None`
    /// for a version without a mod loader.
    pub fn mod_environment(&self, prepared: &Prepared) -> Option<Environment> {
        let installed = &prepared.installed;
        let loader = ferrite_loaders::installed_loader(&installed.version)?;
        Some(Environment {
            fml_version: javafml_version(&self.layout.libraries_dir(), &loader),
            mixin_extras: self.mixin_extras(&loader),
            loader: mod_loader(loader.kind),
            minecraft: loader.minecraft.or_else(|| installed.chain.last().cloned()),
            loader_version: Some(loader.version),
            java: Some(prepared.java.major),
            side: ferrite_mods::scan::Side::Client,
        })
    }

    /// Check the mods in the game directory for a launch of `prepared`
    /// (with the configured dependency overrides applied),
    /// as `mode` says: `Off` checks nothing, `Warn` returns the report,
    /// `Strict` fails with [`LauncherError::ModCheckFailed`] when the
    /// report has errors. Versions without a mod loader are not checked.
    pub fn check_before_launch(
        &self,
        prepared: &Prepared,
        mode: ModCheck,
    ) -> Result<Option<Report>, LauncherError> {
        if mode == ModCheck::Off {
            return Ok(None);
        }
        let Some(env) = self.mod_environment(prepared) else {
            return Ok(None);
        };
        let report = check_dir(&self.game_dir(), &env, &self.config.dependency_overrides)?;
        if mode == ModCheck::Strict && report.has_errors() {
            return Err(LauncherError::ModCheckFailed(Box::new(report)));
        }
        Ok(Some(report))
    }

    /// Check the mods of `profile` now, without installing or downloading
    /// anything: against the installed loader version (or the pinned one
    /// when it is not installed yet) and the Java a launch would use.
    /// Fails for profiles without a mod loader.
    pub fn check_mods(&self, profile: &Profile) -> Result<Report, LauncherError> {
        let env = self.expected_mod_environment(profile)?;
        check_dir(&self.game_dir_of(profile)?, &env, &profile.overrides())
    }

    /// The game a launch of `profile` would run now, as far as mods care,
    /// without installing or downloading anything.
    pub(crate) fn expected_mod_environment(
        &self,
        profile: &Profile,
    ) -> Result<Environment, LauncherError> {
        let target = self.mod_target(profile)?;
        let (kind, pinned) = profile_loader(profile)
            .ok_or_else(|| LauncherError::NoModLoader(profile.name.clone()))?;
        let minecraft = target.game_version;
        let installed = ferrite_loaders::installed_version_id(
            &self.layout,
            kind,
            &minecraft,
            pinned.as_deref(),
        )
        .and_then(|id| ferrite_loaders::read_installed_loader(&self.layout, &id));
        let fml_version = installed
            .as_ref()
            .and_then(|l| javafml_version(&self.layout.libraries_dir(), l));
        let mixin_extras = installed.as_ref().and_then(|l| self.mixin_extras(l));
        let loader_version = installed.map(|l| l.version).or(pinned);
        Ok(Environment {
            loader: mod_loader(kind),
            java: self.java_for_check(&minecraft),
            minecraft: Some(minecraft),
            loader_version,
            fml_version,
            mixin_extras,
            side: ferrite_mods::scan::Side::Client,
        })
    }

    /// The Java major version a launch of `minecraft` would use, without
    /// downloading: the configured executable, an installed Mojang
    /// runtime, a fitting system Java, or the version that would be
    /// downloaded. `None` when that cannot be told.
    fn java_for_check(&self, minecraft: &str) -> Option<u32> {
        match &self.config.java {
            JavaChoice::Path(path) => return self.java_memory().probe(path).ok().map(|j| j.major),
            // A launch uses exactly this version, or does not start.
            JavaChoice::Version(major) => return Some(*major),
            JavaChoice::Auto => {}
        }
        let json = fs::read(self.layout.version_json(minecraft)).ok()?;
        let json = VersionJson::from_slice(&json).ok()?;
        let (required, component) = json
            .java_version
            .as_ref()
            .map_or((8, "jre-legacy".to_owned()), |j| {
                (j.major_version, j.component.clone())
            });
        if let Some(exe) = self.provisioner().installed(&component) {
            if let Ok(java) = self.java_memory().probe(&exe) {
                return Some(java.major);
            }
        }
        let system = self.java_memory().discover(&[]);
        if let Some(java) = ferrite_java::select(&system, required) {
            return Some(java.major);
        }
        self.config.download_runtime.then_some(required)
    }
}
