//! Watching the Downloads folder for the files of modpacks that have to be
//! downloaded by hand, and putting each in place when it has arrived.
//!
//! The watch looks at the folder every [`INTERVAL`] instead of asking the
//! system to be told about changes: it needs no library for each system,
//! works on network drives too, and a look only lists the folder (see
//! [`Downloads`]). A front end looks only while a profile misses files.

use std::path::PathBuf;
use std::time::Duration;

use ferrite_launcher::{Downloads, FillReport, Filling, Launcher, LauncherError, Profile};

/// The time between two looks. Also how long a file without a published
/// SHA-1 has to stay as it is to count as finished.
pub const INTERVAL: Duration = Duration::from_secs(2);

/// What one look found.
#[derive(Debug, Default)]
pub struct Look {
    /// Folders that could not be read, with the reason.
    pub unreadable: Vec<(PathBuf, String)>,
    /// The profiles that missed files before this look, and how it went.
    pub profiles: Vec<(Profile, Result<FillReport, LauncherError>)>,
}

/// Look once in `dirs` for what the packs of `profiles` miss, and put it
/// in place. When nothing is missing, `dirs` are not even listed.
pub fn look(
    launcher: &Launcher,
    downloads: &mut Downloads,
    profiles: &[Profile],
    dirs: &[PathBuf],
) -> Look {
    let waiting = launcher.missing_pack_files(profiles);
    if waiting.is_empty() {
        return Look::default();
    }
    let unreadable = downloads
        .look(dirs)
        .into_iter()
        .map(|(dir, e)| (dir, e.to_string()))
        .collect();
    let fill = |p: Profile| {
        let report = launcher.fill_modpack_from(&p, downloads, Filling::ByItself);
        (p, report)
    };
    Look {
        unreadable,
        profiles: waiting.into_iter().map(fill).collect(),
    }
}

#[cfg(test)]
mod tests {
    use std::fs;

    use ferrite_launcher::{LauncherConfig, MODPACK_RECORD_FILE};

    use super::*;

    /// A profile whose pack misses `mods/<name>` with the contents `body`.
    fn profile(launcher: &Launcher, name: &str, body: &[u8]) -> Profile {
        let p = launcher
            .profiles()
            .create(name, "1.21.1", &Default::default())
            .unwrap();
        let game = launcher.game_dir_of(&p).unwrap();
        fs::create_dir_all(game.join(".ferrite")).unwrap();
        let record = serde_json::json!({
            "format": "curseforge", "name": "Pack", "minecraft": "1.21.1",
            "blocked": [{
                "path": format!("mods/{name}.jar"),
                "sha1": ferrite_net::download::bytes_sha1(body),
                "size": body.len(),
                "origin": {"source": "curseforge", "project_id": 1, "file_id": 2},
            }],
        });
        fs::write(game.join(MODPACK_RECORD_FILE), record.to_string()).unwrap();
        p
    }

    #[test]
    fn a_download_reaches_every_profile_that_misses_it() {
        let dir = tempfile::tempdir().unwrap();
        let launcher = Launcher::new(LauncherConfig::new(dir.path().join("root")));
        let dl = dir.path().join("Downloads");
        fs::create_dir_all(&dl).unwrap();
        let profiles = [
            profile(&launcher, "a", b"same mod"),
            profile(&launcher, "b", b"same mod"),
            profile(&launcher, "c", b"another"),
        ];
        let mut downloads = Downloads::default();
        let mut look = |dirs: &[PathBuf]| super::look(&launcher, &mut downloads, &profiles, dirs);

        let first = look(std::slice::from_ref(&dl));
        assert_eq!(first.profiles.len(), 3);
        fs::write(dl.join("mod.jar"), b"same mod").unwrap();
        let placed: Vec<usize> = look(std::slice::from_ref(&dl))
            .profiles
            .iter()
            .map(|(_, r)| r.as_ref().unwrap().placed.len())
            .collect();
        assert_eq!(placed, [1, 1, 0]);

        let missing = dir.path().join("gone");
        let next = look(&[missing.clone(), dl.clone()]);
        assert_eq!(next.unreadable[0].0, missing);
        let names: Vec<&str> = next.profiles.iter().map(|(p, _)| p.name.as_str()).collect();
        assert_eq!(names, ["c"], "the others have everything now");

        fs::write(dl.join("c.jar"), b"another").unwrap();
        look(std::slice::from_ref(&dl));
        // Nothing is missing, so the folders are left alone.
        let last = look(&[missing]);
        assert!(last.unreadable.is_empty() && last.profiles.is_empty());
    }
}
