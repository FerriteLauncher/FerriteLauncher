//! Importing modpacks (Modrinth `.mrpack` files and CurseForge modpack
//! zips) as new profiles.
//!
//! [`Launcher::open_modpack`] gets the pack (a local file, or the newest
//! or a chosen version from Modrinth or CurseForge), [`Launcher::plan_modpack`]
//! looks up what it needs, and [`Launcher::import_modpack`] creates a
//! profile with the pack's Minecraft and loader version and installs the
//! pack into the profile's own, empty game directory. The game itself is
//! installed at the first launch (or with `prepare_profile`), as for any
//! profile.

use std::fs;
use std::path::PathBuf;

use ferrite_modpack::import::{
    Downloads, FillReport, Filling, ImportEvent, ImportOptions, ImportPlan, Limits, PackArchive,
    PackRecord, Sources,
};
use ferrite_mods::model::{Channel, ModVersion, Project, ProviderError};
use ferrite_net::download::{CancelToken, DownloadTask, Downloader};
use ferrite_profile::{GameDir, Profile, ProfileEdit};
use ferrite_sources::curseforge::CurseForge;
use ferrite_sources::modrinth::Modrinth;

use crate::{Launcher, LauncherError};

pub use ferrite_modpack::import::{
    BlockedFile, ImportError as ModpackError, LeftOut, LeftOutReason, PackFile, PackFormat,
    PackInfo, PackLoader, RECORD_FILE as MODPACK_RECORD_FILE, Side as PackSide,
};

/// Where a pack comes from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PackSource {
    /// A `.mrpack` or CurseForge modpack zip on disk.
    File(PathBuf),
    /// A Modrinth modpack by project id or slug; `version` is a version
    /// id or version number (the newest release when `None`).
    Modrinth {
        project: String,
        version: Option<String>,
    },
    /// A CurseForge modpack by project id or slug; `file` is a file id
    /// (the newest release when `None`).
    CurseForge {
        project: String,
        file: Option<String>,
    },
}

/// A pack ready to be planned and imported. A pack downloaded from a
/// source is deleted again when this is dropped.
pub struct OpenedPack {
    pub archive: PackArchive,
    /// The project at the source, for packs fetched from one.
    pub project: Option<Project>,
    /// The version (Modrinth) or file (CurseForge) that was fetched.
    pub version: Option<ModVersion>,
    temp: Option<PathBuf>,
}

impl Drop for OpenedPack {
    fn drop(&mut self) {
        if let Some(path) = &self.temp {
            let _ = fs::remove_file(path);
        }
    }
}

/// The newest version at least as stable as a release, or the newest of
/// any channel when there is no release.
fn newest(versions: &[ModVersion]) -> Option<&ModVersion> {
    let pick = |max: Channel| {
        versions
            .iter()
            .filter(|v| v.channel <= max)
            .max_by(|a, b| a.published.cmp(&b.published))
    };
    pick(Channel::Release).or_else(|| pick(Channel::Alpha))
}

fn not_found(what: String) -> LauncherError {
    LauncherError::Modpack(ModpackError::Provider(ProviderError::NotFound(what)))
}

impl Launcher {
    pub(crate) fn modrinth(&self) -> Modrinth {
        Modrinth::with_url(self.client.clone(), &self.config.mod_endpoints.modrinth_url)
    }

    pub(crate) fn curseforge(&self) -> CurseForge {
        let e = &self.config.mod_endpoints;
        CurseForge::with_url(
            self.client.clone(),
            &e.curseforge_url,
            e.curseforge_api_key.clone(),
        )
    }

    /// Get the pack and read its index. A pack from a source is
    /// downloaded (checked against the published SHA-1) into the
    /// launcher's temporary directory first.
    pub fn open_modpack(
        &self,
        source: &PackSource,
        cancel: &CancelToken,
        on_progress: &(dyn Fn(&ferrite_net::download::Progress) + Sync),
    ) -> Result<OpenedPack, LauncherError> {
        let (project, version) = match source {
            PackSource::File(path) => {
                return Ok(OpenedPack {
                    archive: PackArchive::open(path)?,
                    project: None,
                    version: None,
                    temp: None,
                });
            }
            PackSource::Modrinth { project, version } => {
                let modrinth = self.modrinth();
                let project = modrinth.modpack(project).map_err(ModpackError::from)?;
                let versions = modrinth
                    .modpack_versions(&project.id)
                    .map_err(ModpackError::from)?;
                let chosen = match version {
                    Some(v) => versions
                        .iter()
                        .find(|x| &x.id == v || &x.version_number == v)
                        .ok_or_else(|| {
                            not_found(format!("version {v:?} of the modpack {}", project.title))
                        })?,
                    None => newest(&versions).ok_or_else(|| {
                        not_found(format!("a version of the modpack {}", project.title))
                    })?,
                };
                let chosen = chosen.clone();
                (project, chosen)
            }
            PackSource::CurseForge { project, file } => {
                let curseforge = self.curseforge();
                let project = curseforge.modpack(project).map_err(ModpackError::from)?;
                let chosen = match file {
                    Some(id) => {
                        use ferrite_mods::model::ModProvider;
                        curseforge
                            .version(&project.id, id)
                            .map_err(ModpackError::from)?
                    }
                    None => {
                        let files = curseforge
                            .modpack_files(&project.id)
                            .map_err(ModpackError::from)?;
                        newest(&files)
                            .ok_or_else(|| {
                                not_found(format!("a file of the modpack {}", project.title))
                            })?
                            .clone()
                    }
                };
                if chosen.file.url.is_none() {
                    return Err(LauncherError::PackNotDownloadable {
                        title: project.title.clone(),
                        page_url: project.page_url.clone(),
                    });
                }
                (project, chosen)
            }
        };
        let url = version
            .file
            .url
            .clone()
            .ok_or_else(|| not_found(format!("a download of the modpack {}", project.title)))?;
        let dir = self.layout.temp_dir().join("modpacks");
        let name: String = format!("{}-{}", project.id, version.id)
            .chars()
            .filter(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_'))
            .take(100)
            .collect();
        let path = dir.join(format!("{name}.zip"));
        Downloader::new(self.client.clone())
            .run(
                vec![
                    DownloadTask::new(url, &path)
                        .sha1(version.file.sha1.clone())
                        .size(version.file.size),
                ],
                cancel,
                on_progress,
            )
            .map_err(|e| LauncherError::Modpack(e.into()))?;
        let archive = match PackArchive::open(&path) {
            Ok(a) => a,
            Err(e) => {
                let _ = fs::remove_file(&path);
                return Err(e.into());
            }
        };
        Ok(OpenedPack {
            archive,
            project: Some(project),
            version: Some(version),
            temp: Some(path),
        })
    }

    /// Look up what the pack needs and decide what to install.
    pub fn plan_modpack(
        &self,
        pack: &mut OpenedPack,
        skip_optional: bool,
    ) -> Result<ImportPlan, LauncherError> {
        let e = &self.config.mod_endpoints;
        let mut options = ImportOptions {
            skip_optional,
            extra_origins: Vec::new(),
        };
        // A Modrinth mirror may serve the files of the packs it serves.
        if e.modrinth_url != ferrite_sources::modrinth::API_URL {
            options
                .extra_origins
                .extend(ferrite_modpack::import::url_origin(&e.modrinth_url));
        }
        let (modrinth, curseforge) = (self.modrinth(), self.curseforge());
        let sources = Sources {
            modrinth: &modrinth,
            curseforge: &curseforge,
        };
        let mut plan = ferrite_modpack::import::plan(
            &mut pack.archive,
            &sources,
            &options,
            &Limits::default(),
        )?;
        plan.project_id = pack.project.as_ref().map(|p| p.id.clone());
        plan.version_id = pack.version.as_ref().map(|v| v.id.clone());
        Ok(plan)
    }

    /// The profile a pack would be imported as (not saved): named after
    /// the pack (or `name`), with a name no other profile has, the pack's
    /// Minecraft version and pinned loader, its own game directory, and
    /// the memory the pack's author recommends.
    pub fn modpack_profile(
        &self,
        plan: &ImportPlan,
        name: Option<&str>,
    ) -> Result<(Profile, ProfileEdit), LauncherError> {
        let base = name.unwrap_or(&plan.info.name).trim().to_owned();
        let taken: Vec<String> = self
            .profiles()
            .list()?
            .profiles
            .into_iter()
            .map(|p| p.name.to_lowercase())
            .collect();
        let name = if name.is_some() {
            base
        } else {
            (1..)
                .map(|n| {
                    if n == 1 {
                        base.clone()
                    } else {
                        format!("{base} ({n})")
                    }
                })
                .find(|n| !taken.contains(&n.to_lowercase()))
                .expect("some name is free")
        };
        let edit = ProfileEdit {
            loader: Some(plan.loader.as_ref().map(|l| l.kind)),
            loader_version: Some(plan.loader.as_ref().and_then(|l| l.version.clone())),
            game_dir: Some(GameDir::Instance),
            max_memory_mb: plan.recommended_ram_mb.map(Some),
            ..ProfileEdit::default()
        };
        let mut profile = Profile::new("new", &name, &plan.info.minecraft);
        edit.apply(&mut profile)
            .map_err(|e| LauncherError::Profiles(e.into()))?;
        Ok((profile, edit))
    }

    /// Create the profile from [`Self::modpack_profile`] and install the
    /// pack into its game directory. When the install fails, the profile
    /// is deleted again and nothing is left behind.
    pub fn import_modpack(
        &self,
        pack: &mut OpenedPack,
        plan: &ImportPlan,
        name: Option<&str>,
        cancel: &CancelToken,
        on_event: &(dyn Fn(ImportEvent) + Sync),
    ) -> Result<(Profile, PackRecord), LauncherError> {
        let (candidate, edit) = self.modpack_profile(plan, name)?;
        let store = self.profiles();
        let profile = store.create(&candidate.name, &candidate.version, &edit)?;
        let game_dir = profile.game_dir_path(&self.layout);
        let downloader = Downloader::new(self.client.clone()).concurrency(self.config.concurrency);
        match ferrite_modpack::import::apply(
            &mut pack.archive,
            plan,
            &game_dir,
            &downloader,
            &Limits::default(),
            cancel,
            on_event,
        ) {
            Ok(record) => Ok((profile, record)),
            Err(e) => {
                // An empty game directory goes with it.
                let _ = store.delete(&profile.id, false);
                Err(e.into())
            }
        }
    }

    /// The pack record of a profile's game directory, if a pack was
    /// imported there.
    pub fn modpack_record(&self, profile: &Profile) -> Result<Option<PackRecord>, LauncherError> {
        Ok(ferrite_modpack::import::read_record(
            &self.game_dir_of(profile)?,
        )?)
    }

    /// Those of `profiles` (as the store read them) whose pack still
    /// misses files that have to be downloaded by hand.
    pub fn missing_pack_files(&self, profiles: &[Profile]) -> Vec<Profile> {
        let misses = |p: &&Profile| {
            ferrite_modpack::import::read_record(&p.game_dir_path(&self.layout))
                .is_ok_and(|r| r.is_some_and(|r| !r.blocked.is_empty()))
        };
        profiles.iter().filter(misses).cloned().collect()
    }

    /// Put files of the profile's pack that had to be downloaded by hand
    /// in place, from what `downloads` saw at its last look.
    pub fn fill_modpack_from(
        &self,
        profile: &Profile,
        downloads: &mut Downloads,
        filling: Filling,
    ) -> Result<FillReport, LauncherError> {
        Ok(downloads.fill(&self.game_dir_of(profile)?, filling)?)
    }

    /// Put files of the profile's pack that had to be downloaded by hand
    /// in place, from `dirs`.
    pub fn fill_modpack(
        &self,
        profile: &Profile,
        dirs: &[PathBuf],
    ) -> Result<FillReport, LauncherError> {
        Ok(ferrite_modpack::import::fill_blocked(
            &self.game_dir_of(profile)?,
            dirs,
        )?)
    }
}

#[cfg(test)]
mod tests {
    use std::io::Write;
    use std::path::Path;
    use std::sync::Arc;

    use ferrite_net::Client;
    use ferrite_net::memory::MemoryTransport;
    use serde_json::json;

    use super::*;
    use crate::{LauncherConfig, ModLoader};

    fn mrpack(dir: &Path, body: &[u8]) -> PathBuf {
        let index = json!({
            "formatVersion": 1, "game": "minecraft", "versionId": "1", "name": "My Pack",
            "files": [{"path": "mods/a.jar",
                "hashes": {"sha1": ferrite_net::download::bytes_sha1(b"mod a"), "sha512": "0".repeat(128)},
                "downloads": ["https://cdn.modrinth.com/a.jar"], "fileSize": 5}],
            "dependencies": {"minecraft": "1.21.1", "neoforge": "21.1.77"}
        });
        let path = dir.join("pack.mrpack");
        let mut z = zip::ZipWriter::new(fs::File::create(&path).unwrap());
        let opts = zip::write::SimpleFileOptions::default();
        z.start_file("modrinth.index.json", opts).unwrap();
        z.write_all(index.to_string().as_bytes()).unwrap();
        z.start_file("overrides/options.txt", opts).unwrap();
        z.write_all(body).unwrap();
        z.finish().unwrap();
        path
    }

    fn launcher(root: &Path) -> (Arc<MemoryTransport>, Launcher) {
        let t = Arc::new(MemoryTransport::new());
        let l = Launcher::with_client(LauncherConfig::new(root), Client::new(t.clone()));
        (t, l)
    }

    #[test]
    fn imports_a_pack_as_a_new_profile() {
        let dir = tempfile::tempdir().unwrap();
        let (t, launcher) = launcher(&dir.path().join("root"));
        t.route("https://cdn.modrinth.com/a.jar", 200, "mod a");
        let path = mrpack(dir.path(), b"gamma:1");
        let mut pack = launcher
            .open_modpack(
                &PackSource::File(path.clone()),
                &CancelToken::new(),
                &|_| {},
            )
            .unwrap();
        let plan = launcher.plan_modpack(&mut pack, false).unwrap();
        let (profile, record) = launcher
            .import_modpack(&mut pack, &plan, None, &CancelToken::new(), &|_| {})
            .unwrap();
        assert_eq!(profile.name, "My Pack");
        assert_eq!(profile.version, "1.21.1");
        let loader = profile.loader.clone().unwrap();
        assert_eq!(loader.kind, ModLoader::NeoForge);
        assert_eq!(loader.version.as_deref(), Some("21.1.77"));
        let game = profile.game_dir_path(launcher.layout());
        assert!(game.join("mods/a.jar").is_file());
        assert!(game.join("options.txt").is_file());
        assert_eq!(launcher.modpack_record(&profile).unwrap(), Some(record));

        // A second import gets a name of its own.
        let mut pack = launcher
            .open_modpack(&PackSource::File(path), &CancelToken::new(), &|_| {})
            .unwrap();
        let plan = launcher.plan_modpack(&mut pack, false).unwrap();
        let (second, _) = launcher
            .import_modpack(&mut pack, &plan, None, &CancelToken::new(), &|_| {})
            .unwrap();
        assert_eq!(second.name, "My Pack (2)");
    }

    #[test]
    fn a_failed_import_leaves_no_profile() {
        let dir = tempfile::tempdir().unwrap();
        let (t, launcher) = launcher(&dir.path().join("root"));
        t.route("https://cdn.modrinth.com/a.jar", 200, "other");
        let path = mrpack(dir.path(), b"gamma:1");
        let mut pack = launcher
            .open_modpack(&PackSource::File(path), &CancelToken::new(), &|_| {})
            .unwrap();
        let plan = launcher.plan_modpack(&mut pack, false).unwrap();
        assert!(
            launcher
                .import_modpack(&mut pack, &plan, None, &CancelToken::new(), &|_| {})
                .is_err()
        );
        assert!(launcher.profiles().list().unwrap().profiles.is_empty());
        let instances = launcher.layout().instances_dir();
        assert!(fs::read_dir(&instances).map_or(true, |mut e| e.next().is_none()));
    }
}
