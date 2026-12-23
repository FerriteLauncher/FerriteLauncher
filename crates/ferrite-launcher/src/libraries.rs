//! The libraries of a profile's version, with its library overrides
//! applied: listing them, checking that replaced or added jars can be
//! downloaded, and bringing local jars into the launcher's libraries
//! folder.

use std::fs;
use std::path::Path;

use ferrite_profile::Profile;
use ferrite_profile::library_override::{LOCAL_DIR, LibrarySource};

use crate::{Launcher, LauncherError, profile_loader};

/// One library of the classpath (as far as it applies to this machine).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LibraryLine {
    /// Maven coordinate, e.g. `org.lwjgl:lwjgl:3.3.4:natives-linux`.
    pub name: String,
    /// Whether an override put it there.
    pub changed: bool,
}

/// The libraries a launch of a profile would use.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProfileLibraries {
    /// The installed version they belong to, e.g. `fabric-loader-0.16.9-1.21.1`.
    pub version_id: String,
    pub libraries: Vec<LibraryLine>,
    /// What the overrides change, one line per library.
    pub changes: Vec<String>,
    /// Overrides that do nothing, and changes that will likely break the
    /// launch.
    pub warnings: Vec<String>,
}

/// Whether a jar an override brings in can be downloaded.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LibraryProbe {
    pub name: String,
    pub url: String,
    /// `Err` with the reason when the repository did not serve it.
    pub result: Result<(), String>,
}

impl Launcher {
    /// The Minecraft version of `profile`, with `latest-release` /
    /// `latest-snapshot` looked up in the version manifest (the cached
    /// one when offline).
    pub fn minecraft_version(&self, profile: &Profile) -> Result<String, LauncherError> {
        const ALIASES: &[&str] = &[
            "latest",
            "latest-release",
            "release",
            "latest-snapshot",
            "snapshot",
        ];
        if !ALIASES.contains(&profile.version.as_str()) {
            return Ok(profile.version.clone());
        }
        let (manifest, _) =
            self.installer()
                .manifest()
                .map_err(|e| LauncherError::VersionAlias {
                    alias: profile.version.clone(),
                    message: e.to_string(),
                })?;
        Ok(manifest.resolve_alias(&profile.version).to_owned())
    }

    /// The installed version a launch of `profile` would start, if it is
    /// installed: the vanilla version, or the installed mod loader
    /// version for it (the pinned one, or the newest installed one).
    pub fn installed_profile_version(&self, profile: &Profile) -> Option<String> {
        let minecraft = self.minecraft_version(profile).ok()?;
        match profile_loader(profile) {
            None => self
                .layout
                .version_json(&minecraft)
                .is_file()
                .then_some(minecraft),
            Some((kind, pinned)) => ferrite_loaders::installed_version_id(
                &self.layout,
                kind,
                &minecraft,
                pinned.as_deref(),
            ),
        }
    }

    /// The libraries of the installed version of `profile`, with the
    /// profile's library overrides applied. Nothing is downloaded; fails
    /// with [`LauncherError::NotInstalled`] when the version is not
    /// installed yet.
    pub fn profile_libraries(&self, profile: &Profile) -> Result<ProfileLibraries, LauncherError> {
        let id = self
            .installed_profile_version(profile)
            .ok_or_else(|| LauncherError::NotInstalled(profile.name.clone()))?;
        let installer = self
            .installer()
            .library_overrides(profile.library_overrides());
        let mut version = installer.installed_version(&id)?;
        let original: Vec<String> = version.libraries.iter().map(|l| l.name.clone()).collect();
        let patched = installer.patch_version(&mut version)?;
        let warnings = ferrite_install::patch_warnings(&patched, &version);
        let env = installer.environment();
        let libraries = version
            .libraries
            .iter()
            .filter(|l| ferrite_meta::rules::is_allowed(l.rules.as_deref().unwrap_or(&[]), env))
            .map(|l| LibraryLine {
                name: l.name.clone(),
                changed: !original.contains(&l.name),
            })
            .collect();
        Ok(ProfileLibraries {
            version_id: id,
            libraries,
            changes: patched.changes,
            warnings,
        })
    }

    /// Ask the repositories whether the jars that the overrides of
    /// `profile` bring in exist, for those not downloaded yet: first for
    /// the published checksum, then for the jar itself. Empty when the
    /// version is not installed (the repository of a replaced library is
    /// only known from the version).
    pub fn probe_library_downloads(&self, profile: &Profile) -> Vec<LibraryProbe> {
        let Some(id) = self.installed_profile_version(profile) else {
            return Vec::new();
        };
        let installer = self
            .installer()
            .library_overrides(profile.library_overrides());
        let Ok(mut version) = installer.installed_version(&id) else {
            return Vec::new();
        };
        let Ok(patched) = installer.patch_version(&mut version) else {
            return Vec::new();
        };
        let env = installer.environment();
        let mut out = Vec::new();
        for &i in &patched.unchecked {
            let lib = &version.libraries[i];
            if !ferrite_meta::rules::is_allowed(lib.rules.as_deref().unwrap_or(&[]), env) {
                continue;
            }
            let Some(a) = lib.downloads.as_ref().and_then(|d| d.artifact.as_ref()) else {
                continue;
            };
            if self
                .layout
                .library(a.path.as_deref().unwrap_or_default())
                .is_file()
            {
                continue;
            }
            let result = self
                .client
                .get_bytes(&format!("{}.sha1", a.url))
                .or_else(|_| self.client.get_bytes(&a.url))
                .map(|_| ())
                .map_err(|e| e.to_string());
            out.push(LibraryProbe {
                name: lib.name.clone(),
                url: a.url.clone(),
                result,
            });
        }
        out
    }

    /// Copy the jar at `source` into the launcher's libraries folder
    /// (`libraries/ferrite-local/<sha1>/<name>.jar`) and return the
    /// source an override uses for it. A jar with the same content is
    /// copied only once.
    pub fn import_library_file(&self, source: &Path) -> Result<LibrarySource, LauncherError> {
        let io_err = |path: &Path| {
            let path = path.to_path_buf();
            move |source| LauncherError::LocalLibrary { path, source }
        };
        let meta = fs::metadata(source).map_err(io_err(source))?;
        if !meta.is_file() {
            return Err(LauncherError::LocalLibrary {
                path: source.to_path_buf(),
                source: std::io::Error::new(std::io::ErrorKind::InvalidInput, "not a file"),
            });
        }
        let sha1 = ferrite_net::download::file_sha1(source).map_err(io_err(source))?;
        let name = local_file_name(source);
        let rel = format!("{LOCAL_DIR}/{sha1}/{name}");
        let dest = self.layout.library(&rel);
        let ready = ferrite_net::download::file_sha1(&dest).is_ok_and(|h| h == sha1);
        if !ready {
            let dir = dest.parent().expect("inside the libraries folder");
            fs::create_dir_all(dir).map_err(io_err(dir))?;
            let tmp = dest.with_extension("jar.ferrite-part");
            fs::copy(source, &tmp).map_err(io_err(&tmp))?;
            fs::rename(&tmp, &dest).map_err(io_err(&dest))?;
        }
        Ok(LibrarySource::File { file: rel, sha1 })
    }
}

/// A file name made of the characters a local library path accepts,
/// ending in `.jar`.
fn local_file_name(source: &Path) -> String {
    let stem = source
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("library.jar");
    let stem = stem.strip_suffix(".jar").unwrap_or(stem);
    let mut out: String = stem
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-' | '+') {
                c
            } else {
                '_'
            }
        })
        .collect();
    out = out.replace("..", "_").trim_matches('.').to_owned();
    out.truncate(100);
    if out.is_empty() {
        out.push_str("library");
    }
    format!("{out}.jar")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::LauncherConfig;

    #[test]
    fn local_jars_are_copied_once_by_content() {
        let dir = tempfile::tempdir().unwrap();
        let launcher = Launcher::new(LauncherConfig::new(dir.path().join("root")));
        let jar = dir.path().join("My Patched (1).jar");
        fs::write(&jar, b"jar bytes").unwrap();
        let source = launcher.import_library_file(&jar).unwrap();
        let LibrarySource::File { file, sha1 } = &source else {
            panic!("{source:?}");
        };
        assert_eq!(*sha1, ferrite_net::download::bytes_sha1(b"jar bytes"));
        assert_eq!(*file, format!("ferrite-local/{sha1}/My_Patched__1_.jar"));
        assert!(ferrite_profile::library_override::is_valid_local_path(file));
        assert_eq!(
            fs::read(launcher.layout().library(file)).unwrap(),
            b"jar bytes"
        );
        // The same content again: the same path.
        assert_eq!(launcher.import_library_file(&jar).unwrap(), source);
        assert!(launcher.import_library_file(dir.path()).is_err());
        assert_eq!(local_file_name(Path::new("..x..jar")), "_x.jar");
        assert_eq!(local_file_name(Path::new("")), "library.jar");
    }
}
