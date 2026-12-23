//! Mod lists of a profile: its mods written as a Modrinth or CurseForge
//! list that holds only where each mod comes from, and such a list added
//! to the profile's mods (see `ferrite_modpack::mod_list`).

use std::path::Path;

use ferrite_modpack::import::PackArchive;
use ferrite_modpack::mod_list::{ListFormat, PackLoader, Sources, export, import};
use ferrite_mods::model::ModLoader;
use ferrite_net::download::{CancelToken, Downloader, Progress};
use ferrite_profile::Profile;

use crate::{Launcher, LauncherError};

pub use ferrite_modpack::mod_list::ListError as ModListError;
pub use ferrite_modpack::mod_list::ListFormat as ModListFormat;
pub use ferrite_modpack::mod_list::export::{
    ExportPlan as ModListExport, LeftOut as ExportLeftOut, LeftOutReason as ExportLeftOutReason,
    Listed as ExportListed, Reference as ExportReference,
};
pub use ferrite_modpack::mod_list::import::{
    Applied as ModListApplied, ImportPlan as ModListImport, Kept as ModListKept,
    Manual as ModListManual, OtherVersion as ModListOtherVersion,
};

impl Launcher {
    /// Origins besides the format's own hosts that lists may download
    /// from: the configured Modrinth address when it is a mirror.
    fn list_origins(&self) -> Vec<String> {
        let url = &self.config.mod_endpoints.modrinth_url;
        if url == ferrite_sources::modrinth::API_URL {
            Vec::new()
        } else {
            ferrite_modpack::import::url_origin(url)
                .into_iter()
                .collect()
        }
    }

    /// The loader version a list names for `profile`: the pinned one, or
    /// the newest stable one for its Minecraft version, which is what the
    /// profile runs.
    fn list_loader(&self, profile: &Profile, minecraft: &str) -> Result<PackLoader, LauncherError> {
        let loader = profile
            .loader
            .as_ref()
            .ok_or_else(|| LauncherError::NoModLoader(profile.name.clone()))?;
        let version = match &loader.version {
            Some(v) => v.clone(),
            None => {
                let loaders = self.loaders();
                let newest = match loader.kind {
                    ModLoader::Fabric => loaders
                        .fabric()
                        .loaders_for(minecraft)
                        .map_err(|e| e.to_string())
                        .map(|l| {
                            l.iter()
                                .find(|v| v.stable)
                                .or(l.first())
                                .map(|v| v.version.clone())
                        }),
                    ModLoader::NeoForge => loaders
                        .neoforge()
                        .versions_for(minecraft)
                        .map_err(|e| e.to_string())
                        .map(|l| {
                            l.iter()
                                .find(|v| v.stable)
                                .or(l.first())
                                .map(|v| v.version.clone())
                        }),
                };
                match newest {
                    Ok(Some(v)) => v,
                    Ok(None) => {
                        return Err(LauncherError::ListLoader {
                            loader: loader.kind.name(),
                            minecraft: minecraft.to_owned(),
                            message: "there is no version for it".into(),
                        });
                    }
                    Err(message) => {
                        return Err(LauncherError::ListLoader {
                            loader: loader.kind.name(),
                            minecraft: minecraft.to_owned(),
                            message,
                        });
                    }
                }
            }
        };
        Ok(match loader.kind {
            ModLoader::Fabric => PackLoader::Fabric(version),
            ModLoader::NeoForge => PackLoader::NeoForge(version),
        })
    }

    /// Find each mod of `profile` at `format`'s source and decide what the
    /// list names. Nothing is written.
    pub fn plan_mod_list_export(
        &self,
        profile: &Profile,
        format: ListFormat,
    ) -> Result<ModListExport, LauncherError> {
        let mods = self.mods(profile)?;
        let target = mods.target().clone();
        let loader = self.list_loader(profile, &target.game_version)?;
        let request = export::ExportRequest {
            format,
            name: profile.name.clone(),
            version: "1".into(),
            author: None,
            minecraft: target.game_version.clone(),
            loader,
            mods_dir: mods.mods_dir(),
            manifest: mods.manifest()?,
            extra_origins: self.list_origins(),
        };
        let (modrinth, curseforge) = (self.modrinth(), self.curseforge());
        let sources = Sources {
            modrinth: &modrinth,
            curseforge: &curseforge,
        };
        Ok(export::plan(request, &sources)?)
    }

    /// Write a planned list to `dest`.
    pub fn write_mod_list(&self, plan: &ModListExport, dest: &Path) -> Result<(), LauncherError> {
        Ok(export::write(plan, dest)?)
    }

    /// Read the list at `path` and plan adding its mods to `profile`.
    pub fn plan_mod_list_import(
        &self,
        profile: &Profile,
        path: &Path,
        skip_optional: bool,
        cancel: &CancelToken,
    ) -> Result<ModListImport, LauncherError> {
        let mods = self.mods(profile)?;
        // A file that is no list is the mod list's problem, not a modpack's.
        let mut archive = PackArchive::open(path).map_err(ModListError::from)?;
        let (modrinth, curseforge) = (self.modrinth(), self.curseforge());
        let sources = Sources {
            modrinth: &modrinth,
            curseforge: &curseforge,
        };
        let options = import::ImportOptions {
            skip_optional,
            extra_origins: self.list_origins(),
        };
        let staging = self.layout.temp_dir().join("mod-list").join(&profile.id);
        Ok(import::plan(
            &mut archive,
            &mods,
            &sources,
            &self.list_downloader(),
            &options,
            &staging,
            cancel,
        )?)
    }

    /// Install a planned list into `profile`'s mods folder.
    pub fn import_mod_list(
        &self,
        profile: &Profile,
        plan: &ModListImport,
        cancel: &CancelToken,
        on_progress: &(dyn Fn(&Progress) + Sync),
    ) -> Result<ModListApplied, LauncherError> {
        let mods = self.mods(profile)?;
        Ok(import::apply(plan, &mods, cancel, on_progress)?)
    }

    fn list_downloader(&self) -> Downloader {
        Downloader::new(self.client.clone()).concurrency(self.config.concurrency)
    }
}
