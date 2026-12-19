//! Checking that the versions a profile asks for exist and fit together
//! (Minecraft, mod loader, Java), before a change is saved.

use ferrite_fabric::FabricError;
use ferrite_install::ManifestSource;
use ferrite_neoforge::NeoForgeError;
use ferrite_net::NetError;
use ferrite_profile::{JavaSetting, ModLoader, Profile};

use crate::{Launcher, java_mismatch};

/// What [`Launcher::check_versions`] found.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct VersionCheck {
    /// The Minecraft version, with `latest-*` looked up.
    pub minecraft: Option<String>,
    /// The loader version a launch would install.
    pub loader_version: Option<String>,
    /// Combinations that cannot work (an unknown version, a loader that
    /// does not support the Minecraft version).
    pub errors: Vec<String>,
    /// Things that may not work, or that could not be checked.
    pub warnings: Vec<String>,
}

impl VersionCheck {
    pub fn is_ok(&self) -> bool {
        self.errors.is_empty()
    }
}

/// Whether the service answered that it does not know what was asked
/// for (as opposed to not being reachable).
fn is_not_found(e: &NetError) -> bool {
    matches!(e, NetError::Status { status, .. } if (400..500).contains(status))
}

impl Launcher {
    /// Check the Minecraft version, mod loader version and Java of
    /// `profile` against the version manifest and the loaders' version
    /// lists. Services that cannot be reached give warnings, not errors,
    /// so this works offline. Only version metadata is downloaded.
    pub fn check_versions(&self, profile: &Profile) -> VersionCheck {
        let mut out = VersionCheck::default();
        let installer = self.installer();
        let mut known = false;
        let minecraft = match installer.manifest() {
            Ok((manifest, source)) => {
                let id = manifest.resolve_alias(&profile.version).to_owned();
                if manifest.find(&id).is_some() {
                    known = true;
                } else if self.layout.version_json(&id).is_file() {
                    // A version installed by hand, not in the manifest.
                    known = true;
                } else if source == ManifestSource::Remote {
                    out.errors.push(format!(
                        "Minecraft {id} does not exist (see `ferrite versions --all`)"
                    ));
                } else {
                    out.warnings.push(format!(
                        "Minecraft {id} is not in the cached version list; it could not be checked online"
                    ));
                }
                if source == ManifestSource::Cache && known {
                    out.warnings
                        .push("checked against the cached version list (offline?)".to_owned());
                }
                id
            }
            Err(e) => {
                out.warnings
                    .push(format!("could not check the Minecraft version: {e}"));
                profile.version.clone()
            }
        };
        out.minecraft = Some(minecraft.clone());

        // A loader cannot support a version that does not exist; saying so
        // would only repeat the error.
        let loader = profile.loader.as_ref().filter(|_| out.errors.is_empty());
        if let Some(loader) = loader {
            let pinned = loader.version.as_deref();
            match loader.kind {
                ModLoader::Fabric => {
                    match self.loaders().fabric().pick_loader(&minecraft, pinned) {
                        Ok(v) => out.loader_version = Some(v),
                        Err(FabricError::Net(e)) if is_not_found(&e) => out
                            .errors
                            .push(format!("Fabric does not support Minecraft {minecraft}")),
                        Err(e @ (FabricError::NoLoader(_) | FabricError::UnknownLoader { .. })) => {
                            out.errors.push(e.to_string())
                        }
                        Err(e) => out
                            .warnings
                            .push(format!("could not check the Fabric Loader version: {e}")),
                    }
                }
                ModLoader::NeoForge => {
                    match self.loaders().neoforge().pick(Some(&minecraft), pinned) {
                        Ok(v) => {
                            match v.minecraft.as_deref() {
                                Some(for_mc) if for_mc != minecraft => out.errors.push(format!(
                                    "NeoForge {} is for Minecraft {for_mc}, not {minecraft}",
                                    v.version
                                )),
                                _ => {}
                            }
                            out.loader_version = Some(v.version);
                        }
                        Err(
                            e @ (NeoForgeError::NoVersion(_) | NeoForgeError::UnknownVersion(_)),
                        ) => out.errors.push(e.to_string()),
                        Err(e) => out
                            .warnings
                            .push(format!("could not check the NeoForge version: {e}")),
                    }
                }
            }
        }

        if known && profile.java != JavaSetting::Auto {
            match installer.version_json(&minecraft) {
                Ok(json) => {
                    let required = json.java_version.as_ref().map_or(8, |j| j.major_version);
                    let chosen = match &profile.java {
                        JavaSetting::Version { major } => Some(*major),
                        JavaSetting::Path { path } => match ferrite_java::probe(path) {
                            Ok(j) => Some(j.major),
                            Err(e) => {
                                out.warnings.push(format!("{e}"));
                                None
                            }
                        },
                        JavaSetting::Auto => None,
                    };
                    if let Some(chosen) = chosen.filter(|c| *c != required) {
                        out.warnings.push(java_mismatch(required, chosen));
                    }
                }
                Err(e) => out.warnings.push(format!(
                    "could not find out which Java Minecraft {minecraft} needs: {e}"
                )),
            }
        }
        out
    }

    /// How many mods of `profile` were picked for another Minecraft
    /// version or loader than the profile has now. `None` when that
    /// cannot be told (no loader, no mods record).
    pub fn mods_for_other_versions(&self, profile: &Profile) -> Option<usize> {
        let mods = self.mods(profile).ok()?;
        let manifest = mods.manifest().ok()?;
        let target = mods.target().clone();
        Some(manifest.mods.iter().filter(|m| m.target != target).count())
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use ferrite_net::Client;
    use ferrite_net::memory::MemoryTransport;
    use ferrite_profile::LoaderSetting;

    use super::*;
    use crate::LauncherConfig;

    fn launcher(dir: &std::path::Path, online: bool) -> Launcher {
        let t = Arc::new(MemoryTransport::new());
        if online {
            t.route(
                "http://m/manifest.json",
                200,
                r#"{"latest": {"release": "1.21.4", "snapshot": "1.21.4"}, "versions": [
                    {"id": "1.21.4", "type": "release", "url": "http://m/1.21.4.json"},
                    {"id": "1.21.1", "type": "release", "url": "http://m/1.21.1.json"}]}"#,
            );
            t.route(
                "http://m/1.21.1.json",
                200,
                r#"{"id": "1.21.1", "javaVersion": {"component": "java-runtime-delta", "majorVersion": 21}}"#,
            );
            t.route(
                "http://fabric/v2/versions/loader/1.21.1",
                200,
                r#"[{"loader": {"version": "0.16.9", "stable": true}}, {"loader": {"version": "0.16.5", "stable": true}}]"#,
            );
            t.route("http://fabric/v2/versions/loader/1.21.4", 400, "[]");
            t.route(
                "http://neo/net/neoforged/neoforge/maven-metadata.xml",
                200,
                "<metadata><versioning><versions><version>21.1.268</version><version>21.4.10</version></versions></versioning></metadata>",
            );
        }
        let mut config = LauncherConfig::new(dir);
        config.endpoints.manifest_url = "http://m/manifest.json".into();
        config.loader_endpoints.fabric_meta_url = "http://fabric/".into();
        config.loader_endpoints.neoforge_maven_url = "http://neo/".into();
        Launcher::with_client(config, Client::new(t))
    }

    fn profile(version: &str, kind: Option<ModLoader>, pin: Option<&str>) -> Profile {
        let mut p = Profile::new("p", "P", version);
        p.loader = kind.map(|kind| LoaderSetting {
            kind,
            version: pin.map(str::to_owned),
        });
        p
    }

    #[test]
    fn checks_minecraft_and_loader_versions() {
        let dir = tempfile::tempdir().unwrap();
        let l = launcher(dir.path(), true);

        let ok = l.check_versions(&profile("1.21.1", Some(ModLoader::Fabric), None));
        assert!(ok.is_ok(), "{ok:?}");
        assert!(ok.warnings.is_empty(), "{ok:?}");
        assert_eq!(ok.loader_version.as_deref(), Some("0.16.9"));

        let alias = l.check_versions(&profile("latest-release", None, None));
        assert_eq!(alias.minecraft.as_deref(), Some("1.21.4"));
        assert!(alias.is_ok());

        let unknown = l.check_versions(&profile("1.99", None, None));
        assert_eq!(
            unknown.errors,
            ["Minecraft 1.99 does not exist (see `ferrite versions --all`)"]
        );

        let no_fabric = l.check_versions(&profile("1.21.4", Some(ModLoader::Fabric), None));
        assert_eq!(
            no_fabric.errors,
            ["Fabric does not support Minecraft 1.21.4"]
        );

        let bad_pin = l.check_versions(&profile("1.21.1", Some(ModLoader::Fabric), Some("0.1.0")));
        assert_eq!(
            bad_pin.errors,
            ["Fabric loader 0.1.0 is not available for Minecraft 1.21.1"]
        );

        let neo = l.check_versions(&profile("1.21.4", Some(ModLoader::NeoForge), None));
        assert!(neo.is_ok(), "{neo:?}");
        assert_eq!(neo.loader_version.as_deref(), Some("21.4.10"));

        let wrong_mc = l.check_versions(&profile(
            "1.21.4",
            Some(ModLoader::NeoForge),
            Some("21.1.268"),
        ));
        assert_eq!(
            wrong_mc.errors,
            ["NeoForge 21.1.268 is for Minecraft 1.21.1, not 1.21.4"]
        );
        let missing = l.check_versions(&profile(
            "1.21.4",
            Some(ModLoader::NeoForge),
            Some("21.4.99"),
        ));
        assert_eq!(missing.errors, ["NeoForge 21.4.99 does not exist"]);
    }

    #[test]
    fn warns_about_a_java_version_the_game_does_not_ask_for() {
        let dir = tempfile::tempdir().unwrap();
        let l = launcher(dir.path(), true);
        let mut p = profile("1.21.1", None, None);
        p.java = JavaSetting::Version { major: 17 };
        let check = l.check_versions(&p);
        assert!(check.is_ok());
        assert_eq!(check.warnings, [java_mismatch(21, 17)]);
        p.java = JavaSetting::Version { major: 21 };
        assert!(l.check_versions(&p).warnings.is_empty());
    }

    #[test]
    fn offline_only_warns() {
        let dir = tempfile::tempdir().unwrap();
        let l = launcher(dir.path(), false);
        let check = l.check_versions(&profile("1.21.1", Some(ModLoader::NeoForge), None));
        assert!(check.is_ok(), "{check:?}");
        assert_eq!(check.warnings.len(), 2, "{check:?}");
        assert!(check.warnings[0].starts_with("could not check the Minecraft version"));
        assert!(check.warnings[1].starts_with("could not check the NeoForge version"));
    }
}
