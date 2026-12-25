//! Moving instances of other launchers into profiles.
//!
//! [`ferrite_migrate`] finds and reads them. Here an instance becomes a
//! profile: [`Launcher::plan_migration`] says what it will be and what of it
//! is not taken over, and [`Launcher::migrate`] copies it. The network is
//! not needed for that. [`Launcher::recognise`] then asks the sources about
//! mods that the other launcher noted nothing about.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use ferrite_migrate::copy::{self, Copied, CopyError, Hashes, Progress, Staging};
use ferrite_migrate::launchers::{self, FindError, Hash, Install, Instance, Origin};
use ferrite_migrate::places::Places;
use ferrite_migrate::survey::{self, Entry, LeftOut, Part, Survey};
use ferrite_migrate::version::Loader;
use ferrite_modpack::installed::{PackRecords, mod_key};
use ferrite_mods::model::{InstalledMod, ModManifest, ModVersion, Project, is_safe_jar_name};
use ferrite_mods::switch::jar_of_off_name;
use ferrite_net::download::CancelToken;
use ferrite_packs::model::{InstalledPack, PackKind, PackManifest, is_safe_pack_name};
use ferrite_profile::play_time;
use ferrite_profile::store::now_unix;
use ferrite_profile::{
    GameDir, LoaderSetting, MAX_NAME_LEN, MAX_RESOLUTION, MEMORY_RANGE_MB, ModLoader, MovedFrom,
    Profile, Resolution, groups, shared_mod_key,
};
use ferrite_sources::curseforge::fingerprint;

use crate::{Launcher, LauncherError, ProfilesError};

mod pandora;

pub use pandora::TakenApart as MovedPack;

#[derive(Debug, thiserror::Error)]
pub enum MigrateError {
    #[error("it is not known which Minecraft version {0:?} runs")]
    NoVersion(String),
    #[error("Ferrite does not support {loader}, which {name:?} uses")]
    Unsupported { name: String, loader: String },
    #[error("the folder {path} cannot be read")]
    Survey {
        path: PathBuf,
        #[source]
        source: io::Error,
    },
    #[error(transparent)]
    Find(#[from] FindError),
    #[error(transparent)]
    Copy(#[from] CopyError),
    #[error("a folder for the copy cannot be made in {path}")]
    Staging {
        path: PathBuf,
        #[source]
        source: io::Error,
    },
    #[error("the records of the mods cannot be written to {path}")]
    Records {
        path: PathBuf,
        #[source]
        source: io::Error,
    },
}

/// What becomes of an instance's mods.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ModsChoice {
    /// They are taken over, with the loader the instance has.
    Keep,
    /// The profile has no loader, and no mods.
    Without,
    /// Fabric takes the place of Quilt.
    WithFabric,
}

/// How an instance is taken over.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MigrateChoice {
    /// The profile's name; the instance's when `None`.
    pub name: Option<String>,
    /// The Minecraft version, when the instance does not tell or it is to
    /// be another one.
    pub minecraft: Option<String>,
    pub mods: ModsChoice,
    pub parts: BTreeSet<Part>,
    /// Copy what links to other places lead to.
    pub follow_links: bool,
}

impl MigrateChoice {
    /// All there is, with the best that can be done when Ferrite does not
    /// have the loader.
    pub fn for_instance(instance: &Instance) -> Self {
        let known = instance.loader.as_ref().is_none_or(|l| l.kind.is_some());
        Self {
            name: None,
            minecraft: None,
            mods: match &instance.loader {
                _ if known => ModsChoice::Keep,
                Some(l) if l.is_quilt() => ModsChoice::WithFabric,
                _ => ModsChoice::Without,
            },
            parts: Part::ALL.into(),
            follow_links: false,
        }
    }

    fn minecraft(&self, instance: &Instance) -> Option<String> {
        let chosen = self.minecraft.as_deref().map(str::trim);
        chosen
            .filter(|v| !v.is_empty())
            .or(instance.minecraft.as_deref())
            .map(str::to_owned)
    }

    fn loader(&self, instance: &Instance) -> Result<Option<LoaderSetting>, MigrateError> {
        let Some(loader) = &instance.loader else {
            return Ok(None);
        };
        match self.mods {
            ModsChoice::Without => Ok(None),
            ModsChoice::WithFabric if loader.is_quilt() => Ok(Some(LoaderSetting {
                kind: ModLoader::Fabric,
                version: None,
            })),
            ModsChoice::Keep | ModsChoice::WithFabric => {
                let minecraft = self.minecraft(instance);
                let same = minecraft == instance.minecraft;
                // Which loader it is can depend on the Minecraft version.
                let for_version = Loader::new(
                    &loader.name,
                    loader.version.as_deref(),
                    minecraft.as_deref(),
                );
                let kind = for_version.kind.ok_or_else(|| MigrateError::Unsupported {
                    name: instance.name.clone(),
                    loader: loader.to_string(),
                })?;
                Ok(Some(LoaderSetting {
                    kind,
                    // Each NeoForge is for one version of Minecraft.
                    version: loader
                        .version
                        .clone()
                        .filter(|_| same || kind == ModLoader::Fabric),
                }))
            }
        }
    }
}

/// What a move will do.
#[derive(Debug, Clone, PartialEq)]
pub struct MigratePlan {
    pub instance: Instance,
    pub choice: MigrateChoice,
    /// The profile it becomes (not saved).
    pub profile: Profile,
    pub survey: Survey,
    /// The parts that are copied: those chosen, but no mods for a profile
    /// without a loader.
    pub parts: BTreeSet<Part>,
    /// The modpacks that are one file at the other launcher. Their mods are
    /// among the files that are copied.
    pub packs: Vec<MovedPack>,
    /// The space it takes on the disk, in bytes.
    pub needed: u64,
    /// The space there is, when the system tells.
    pub free: Option<u64>,
}

impl MigratePlan {
    fn entries(&self) -> Vec<&Entry> {
        self.survey
            .entries
            .iter()
            .filter(|e| self.parts.contains(&e.part))
            .collect()
    }

    /// Whether there are mods that stay behind because the profile has no
    /// loader.
    pub fn leaves_mods(&self) -> bool {
        self.choice.parts.contains(&Part::Mods)
            && !self.parts.contains(&Part::Mods)
            && self.survey.amounts().contains_key(&Part::Mods)
    }

    pub fn has_space(&self) -> bool {
        self.free
            .is_none_or(|free| free >= self.needed + copy::RESERVE_BYTES)
    }

    /// The modpacks that the profile will have.
    pub fn modpacks(&self) -> impl Iterator<Item = &MovedPack> {
        let has_mods = self.parts.contains(&Part::Mods);
        self.packs.iter().filter(move |_| has_mods)
    }

    /// Things in the chosen parts that stay behind.
    pub fn left_out(&self) -> impl Iterator<Item = &LeftOut> {
        self.survey
            .left_out
            .iter()
            .filter(|l| self.parts.contains(&l.part))
    }

    /// The folder of a chosen world that is open in a game now.
    pub fn open_world(&self) -> Option<&str> {
        let world = self.survey.open_worlds.first()?;
        self.parts.contains(&Part::Worlds).then_some(world)
    }
}

/// What [`Launcher::migrate`] is doing.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MigrateEvent {
    Looking,
    Copying(Progress),
}

/// What was made.
#[derive(Debug, Clone, PartialEq)]
pub struct Migrated {
    pub profile: Profile,
    pub files: u64,
    pub bytes: u64,
    /// Mods and packs whose source the other launcher had noted.
    pub recorded: usize,
    /// Files that could not be read, and why.
    pub unreadable: Vec<(PathBuf, String)>,
    /// Why the time it was played before could not be noted.
    pub play_time_lost: Option<String>,
}

/// What the sources knew about the mods and packs of a profile.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Recognised {
    /// Mods and packs with a source now, by which they can be updated.
    pub known: usize,
    /// Mods and packs that no source knows; empty when Modrinth could not
    /// be asked.
    pub unknown: Vec<String>,
    /// Why some could not be asked for.
    pub notes: Vec<String>,
}

impl Launcher {
    /// Delete what a Ferrite that was ended left of its copying. What
    /// another one is copying now stays.
    pub fn remove_half_copies(&self) {
        copy::remove_left_over(&self.layout.instances_dir());
    }

    /// The other launchers on this computer that have something to move.
    pub fn find_launchers(&self) -> Vec<Install> {
        Places::of_user()
            .map(|p| launchers::find(&p))
            .unwrap_or_default()
    }

    /// What is to move in the folder `path`: that of a launcher, of one of
    /// its instances, or any game directory.
    pub fn look_for_instances(&self, path: &Path) -> Result<Install, LauncherError> {
        Ok(launchers::look_in(path).map_err(MigrateError::from)?)
    }

    /// The profiles that `instances` were moved to already, in the same
    /// order.
    pub fn moved_already(
        &self,
        instances: &[Instance],
    ) -> Result<Vec<Vec<Profile>>, LauncherError> {
        let profiles = self.profiles().list()?.profiles;
        let find = |i: &Instance| {
            let origin = moved_from(i);
            let is_of = |p: &&Profile| p.moved_from.as_ref() == Some(&origin);
            profiles.iter().filter(is_of).cloned().collect()
        };
        Ok(instances.iter().map(find).collect())
    }

    /// Count the time that `instance` was played in the profiles it was
    /// moved to before, and return those that had less of it. The time takes
    /// the place of what they had of that launcher, so doing this again adds
    /// only what came since.
    pub fn take_over_play_time(&self, instance: &Instance) -> Result<Vec<Profile>, LauncherError> {
        let Some(seconds) = instance.played else {
            return Ok(Vec::new());
        };
        let of = self.moved_already(std::slice::from_ref(instance))?;
        let mut out = Vec::new();
        for profile in of.into_iter().flatten() {
            if lacks_play_time(instance, &profile) {
                play_time::set_before(&self.layout, &profile.id, seconds)?;
                out.push(self.profiles().get(&profile.id)?);
            }
        }
        Ok(out)
    }

    /// The profile that `instance` becomes (not saved).
    fn migrated_profile(
        &self,
        instance: &Instance,
        choice: &MigrateChoice,
    ) -> Result<Profile, LauncherError> {
        let minecraft = choice
            .minecraft(instance)
            .ok_or_else(|| MigrateError::NoVersion(instance.name.clone()))?;
        let name = match &choice.name {
            Some(name) => {
                let name = name.trim().to_owned();
                // Noticed before everything is copied.
                let taken = self.profile_names()?;
                if taken.iter().any(|t| t.eq_ignore_ascii_case(&name)) {
                    return Err(LauncherError::Profiles(ProfilesError::NameTaken(name)));
                }
                name
            }
            None => self.free_name(&instance.name)?,
        };
        let mut profile = Profile::new("new", name, minecraft);
        profile.game_dir = GameDir::Instance;
        profile.loader = choice.loader(instance)?;
        // What does not fit is not worth failing for.
        let (least, most) = MEMORY_RANGE_MB;
        let java = &instance.java;
        profile.max_memory_mb = java.max_memory_mb.map(|m| m.clamp(least, most));
        profile.min_memory_mb = java
            .min_memory_mb
            .map(|m| m.clamp(least, most))
            .filter(|min| profile.max_memory_mb.is_none_or(|max| *min <= max));
        profile.jvm_args = java.kept.clone();
        let fits = |side: u32| (1..=MAX_RESOLUTION).contains(&side);
        profile.resolution = instance
            .resolution
            .filter(|(w, h)| fits(*w) && fits(*h))
            .map(|(width, height)| Resolution { width, height });
        profile.group = instance
            .group
            .as_deref()
            .and_then(|g| groups::clean_group_name(g).ok());
        profile.last_played = instance.last_played;
        profile.moved_from = Some(moved_from(instance));
        profile
            .validate()
            .map_err(|e| LauncherError::Profiles(e.into()))?;
        Ok(profile)
    }

    fn profile_names(&self) -> Result<Vec<String>, LauncherError> {
        let profiles = self.profiles().list()?.profiles;
        Ok(profiles.into_iter().map(|p| p.name).collect())
    }

    /// `name` in a form that a profile can have, with a number when another
    /// one has it.
    fn free_name(&self, name: &str) -> Result<String, LauncherError> {
        let clean: String = name.chars().filter(|c| !c.is_control()).collect();
        let short = |room: usize| -> String {
            let cut: String = clean.trim().chars().take(room).collect();
            match cut.trim() {
                "" => "Imported".to_owned(),
                cut => cut.to_owned(),
            }
        };
        let taken = self.profile_names()?;
        let free = (1u32..)
            .map(|n| match n {
                1 => short(MAX_NAME_LEN),
                n => {
                    let end = format!(" ({n})");
                    short(MAX_NAME_LEN - end.len()) + &end
                }
            })
            .find(|n| !taken.iter().any(|t| t.eq_ignore_ascii_case(n)))
            .expect("some name is free");
        Ok(free)
    }

    /// What moving `instance` this way does, without doing it.
    pub fn plan_migration(
        &self,
        instance: &Instance,
        choice: &MigrateChoice,
        cancel: &CancelToken,
    ) -> Result<MigratePlan, LauncherError> {
        let profile = self.migrated_profile(instance, choice)?;
        let options = survey::Options {
            follow_links: choice.follow_links,
            never: vec![self.layout.root().to_owned()],
        };
        let mut survey = survey::survey(instance, &options, cancel).map_err(|source| {
            if source.kind() == io::ErrorKind::Interrupted {
                return CopyError::Cancelled.into();
            }
            MigrateError::Survey {
                path: instance.game_dir.clone(),
                source,
            }
        })?;
        let packs = pandora::take_apart(instance, &mut survey);
        Ok(self.with_survey(instance, choice, profile, survey, packs))
    }

    fn with_survey(
        &self,
        instance: &Instance,
        choice: &MigrateChoice,
        profile: Profile,
        survey: Survey,
        packs: Vec<MovedPack>,
    ) -> MigratePlan {
        let mut parts = choice.parts.clone();
        if profile.loader.is_none() {
            parts.remove(&Part::Mods);
        }
        let mut plan = MigratePlan {
            instance: instance.clone(),
            choice: choice.clone(),
            profile,
            survey,
            parts,
            packs,
            needed: 0,
            free: free_space(&self.layout.instances_dir()),
        };
        let in_packs: u64 = plan.packs.iter().map(|p| p.bytes).sum();
        plan.needed = copy::space_for(plan.entries()) + in_packs;
        plan
    }

    /// The plan with another choice. The folder is looked at again only
    /// when the choice is about links.
    pub fn replan_migration(
        &self,
        plan: &MigratePlan,
        choice: &MigrateChoice,
        cancel: &CancelToken,
    ) -> Result<MigratePlan, LauncherError> {
        if plan.choice.follow_links != choice.follow_links {
            return self.plan_migration(&plan.instance, choice, cancel);
        }
        let profile = self.migrated_profile(&plan.instance, choice)?;
        let (survey, packs) = (plan.survey.clone(), plan.packs.clone());
        Ok(self.with_survey(&plan.instance, choice, profile, survey, packs))
    }

    /// Copy `instance` and make a profile of it. When it fails or is
    /// cancelled, nothing is left behind.
    pub fn migrate(
        &self,
        instance: &Instance,
        choice: &MigrateChoice,
        cancel: &CancelToken,
        on_event: &(dyn Fn(MigrateEvent) + Sync),
    ) -> Result<Migrated, LauncherError> {
        on_event(MigrateEvent::Looking);
        // Things may have changed since the plan was shown.
        let plan = self.plan_migration(instance, choice, cancel)?;
        let not_open = |world: Option<&str>| match world {
            Some(w) => Err(MigrateError::from(CopyError::WorldOpen(w.to_owned()))),
            None => Ok(()),
        };
        not_open(plan.open_world())?;

        let instances = self.layout.instances_dir();
        let staging = Staging::new(&instances).map_err(|source| MigrateError::Staging {
            path: instances.clone(),
            source,
        })?;
        let game_dir = staging.game_dir();
        let copied = copy::copy(&plan.entries(), &game_dir, cancel, &|p| {
            on_event(MigrateEvent::Copying(p))
        })
        .map_err(MigrateError::from)?;
        // A game that was started meanwhile may have made new files.
        if plan.parts.contains(&Part::Worlds) {
            let open = survey::open_worlds(&instance.game_dir);
            not_open(open.first().map(String::as_str))?;
        }
        let loader = plan.profile.loader.as_ref().map(|l| l.kind);
        pandora::put_together(&plan.packs, &plan.parts, loader, &staging, cancel)?;
        let recorded = self.record_origins(&plan, &copied, &game_dir)?;
        let mut profile = self.profiles().create_with_files(plan.profile, &game_dir)?;
        // Everything else is there, so it is not worth failing for.
        let noted = instance
            .played
            .map(|seconds| play_time::set_before(&self.layout, &profile.id, seconds));
        profile.play_time = play_time::read(&self.layout, &profile.id);
        Ok(Migrated {
            play_time_lost: noted.and_then(Result::err).map(|e| e.to_string()),
            profile,
            files: copied.files,
            bytes: copied.bytes,
            recorded,
            unreadable: copied.unreadable,
        })
    }

    /// Write down where mods and packs come from, as far as the other
    /// launcher knew and the files are still those.
    fn record_origins(
        &self,
        plan: &MigratePlan,
        copied: &Copied,
        game_dir: &Path,
    ) -> Result<usize, LauncherError> {
        let mut mods = ModManifest::default();
        let mut packs = PackManifest::default();
        let target = self.mod_target(&plan.profile).ok();
        let now = now_unix();
        for (path, hashes) in &copied.hashes {
            let Some((folder, name)) = folder_and_name(path) else {
                continue;
            };
            // The record names a mod that is switched off like one that is on.
            let name = jar_of_off_name(name).unwrap_or(name);
            let origin = plan
                .instance
                .origins
                .iter()
                .find(|o| o.file_name.eq_ignore_ascii_case(name) && is_that_file(o, hashes));
            let Some(o) = origin else { continue };
            let title = o.title.clone().unwrap_or_else(|| {
                let end = name.rfind('.').unwrap_or(name.len());
                name[..end].to_owned()
            });
            let version = o.version.clone().unwrap_or_else(|| o.version_id.clone());
            match (PackKind::from_folder(folder), &target) {
                (Some(kind), _)
                    if is_safe_pack_name(name)
                        && packs.get(kind, o.source, &o.project_id).is_none() =>
                {
                    packs.upsert(InstalledPack {
                        kind,
                        source: o.source,
                        project_id: o.project_id.clone(),
                        slug: None,
                        title,
                        version_id: o.version_id.clone(),
                        version_number: version,
                        channel: o.channel,
                        file_name: name.to_owned(),
                        sha1: Some(hashes.sha1.clone()),
                        game_version: self.minecraft_version(&plan.profile).ok(),
                        icon_url: None,
                        installed_at: now,
                        extra: BTreeMap::new(),
                    });
                }
                (None, Some(target))
                    if folder == "mods"
                        && is_safe_jar_name(name)
                        && mods.get(o.source, &o.project_id).is_none() =>
                {
                    mods.upsert(InstalledMod {
                        source: o.source,
                        project_id: o.project_id.clone(),
                        slug: None,
                        title,
                        version_id: o.version_id.clone(),
                        version_number: version,
                        channel: o.channel,
                        file_name: name.to_owned(),
                        sha1: Some(hashes.sha1.clone()),
                        target: target.clone(),
                        explicit: true,
                        requires: Vec::new(),
                        needs: Vec::new(),
                        icon_url: None,
                        server: None,
                        installed_at: now,
                        published: None,
                        unfit: false,
                        pack: None,
                        off: false,
                        extra: BTreeMap::new(),
                    });
                }
                _ => {}
            }
        }
        save_records(game_dir, &mods, &packs)?;
        Ok(mods.mods.len() + packs.packs.len())
    }

    /// Ask Modrinth, and CurseForge when there is an API key, about the mods
    /// and packs of `profile` that have no source yet, and about the names
    /// of those that were only noted by their numbers. What cannot be asked
    /// for is said in the notes; the profile is usable all the same.
    pub fn recognise(&self, profile: &Profile) -> Result<Recognised, LauncherError> {
        let game_dir = self.game_dir_of(profile)?;
        let mut mods = match profile.loader {
            Some(_) => self.mods(profile)?.manifest()?,
            None => ModManifest::default(),
        };
        let mut packs = ferrite_packs::read_manifest(&game_dir)?;
        let target = self.mod_target(profile).ok();
        let game_version = self.minecraft_version(profile).ok();
        let mut out = Recognised::default();

        let mut files = Vec::new();
        let folders = PackKind::ALL.map(|k| (k.folder(), Some(k)));
        for (folder, kind) in std::iter::once(("mods", None)).chain(folders) {
            if kind.is_none() && target.is_none() {
                continue;
            }
            for (name, path) in files_in(&game_dir.join(folder)) {
                let name = jar_of_off_name(&name).map_or(name.clone(), str::to_owned);
                let is_fit = match kind {
                    None => is_safe_jar_name(&name),
                    Some(_) => is_safe_pack_name(&name),
                };
                if let Some(sha1) = is_fit
                    .then(|| ferrite_net::download::file_sha1(&path).ok())
                    .flatten()
                {
                    files.push(File {
                        kind,
                        name,
                        path,
                        sha1,
                    });
                }
            }
        }
        if files.is_empty() {
            return Ok(out);
        }

        // By the place in `files`.
        let mut found: BTreeMap<usize, (Project, ModVersion)> = BTreeMap::new();
        let asked = self.ask_modrinth(&files, &mut found);
        if let Err(e) = &asked {
            out.notes.push(format!("could not ask Modrinth: {e}"));
        }
        let is_recorded = |f: &File| match f.kind {
            None => mods.mods.iter().any(|m| m.file_name == f.name),
            Some(kind) => packs
                .packs
                .iter()
                .any(|p| p.kind == kind && p.file_name == f.name),
        };
        let rest: Vec<usize> = (0..files.len())
            .filter(|i| !found.contains_key(i) && !is_recorded(&files[*i]))
            .collect();
        if !rest.is_empty() && self.curseforge().has_api_key() {
            if let Err(e) = self.ask_curseforge(&files, &rest, &mut found) {
                out.notes.push(format!("could not ask CurseForge: {e}"));
            }
        }

        let now = now_unix();
        for (i, (project, version)) in found {
            let f = &files[i];
            match f.kind {
                None => {
                    let Some(target) = &target else { continue };
                    let mut entry = InstalledMod::new(&project, &version, target, true);
                    entry.file_name = f.name.clone();
                    entry.sha1 = Some(f.sha1.clone());
                    entry.installed_at = now;
                    let taken = mods.get(entry.source, &entry.project_id).is_some();
                    // What the other launcher noted stays its source.
                    match mods.mods.iter_mut().find(|m| m.file_name == f.name) {
                        Some(m) if m.is(entry.source, &entry.project_id) => *m = entry,
                        None if !taken => drop(mods.upsert(entry)),
                        _ => {}
                    }
                }
                Some(kind) => {
                    let mut entry =
                        InstalledPack::new(kind, &project, &version, game_version.clone());
                    entry.file_name = f.name.clone();
                    entry.sha1 = Some(f.sha1.clone());
                    entry.installed_at = now;
                    let (source, id) = (entry.source, entry.project_id.clone());
                    let taken = packs.get(kind, source, &id).is_some();
                    let mut all = packs.packs.iter_mut();
                    match all.find(|p| p.kind == kind && p.file_name == f.name) {
                        Some(p) if p.is(kind, source, &id) => *p = entry,
                        None if !taken => drop(packs.upsert(entry)),
                        _ => {}
                    }
                }
            }
        }
        save_records(&game_dir, &mods, &packs)?;
        // A mod with a source goes by another key.
        let mut modpacks = PackRecords::read(&game_dir)?;
        let before = modpacks.clone();
        for pack in modpacks.iter_mut() {
            let off = pack.off.iter_mut().flat_map(|o| &mut o.alone);
            for key in off.chain(pack.shared.iter_mut().map(|s| &mut s.key)) {
                let known = |m: &&InstalledMod| shared_mod_key(None, &m.file_name) == *key;
                if let Some(m) = mods.mods.iter().find(known) {
                    *key = mod_key(m);
                }
            }
        }
        modpacks.write(&game_dir, &before)?;
        out.known = mods.mods.len() + packs.packs.len();
        if asked.is_err() {
            // Nobody knows whether Modrinth knows them.
            return Ok(out);
        }
        out.unknown = files
            .iter()
            .filter(|f| match f.kind {
                None => !mods.mods.iter().any(|m| m.file_name == f.name),
                Some(kind) => !packs
                    .packs
                    .iter()
                    .any(|p| p.kind == kind && p.file_name == f.name),
            })
            .map(|f| f.name.clone())
            .collect();
        Ok(out)
    }

    fn ask_modrinth(
        &self,
        files: &[File],
        found: &mut BTreeMap<usize, (Project, ModVersion)>,
    ) -> Result<(), ferrite_mods::model::ProviderError> {
        let modrinth = self.modrinth();
        let hashes: Vec<String> = files.iter().map(|f| f.sha1.clone()).collect();
        let versions = modrinth.versions_by_sha1(&hashes)?;
        let ids: BTreeSet<String> = versions.values().map(|v| v.project_id.clone()).collect();
        let projects = by_id(modrinth.projects(&ids.into_iter().collect::<Vec<_>>())?);
        for (i, f) in files.iter().enumerate() {
            let version = versions.get(&f.sha1);
            let project = version.and_then(|v| projects.get(&v.project_id));
            if let Some((version, project)) = version.zip(project) {
                found.insert(i, (project.clone(), version.clone()));
            }
        }
        Ok(())
    }

    fn ask_curseforge(
        &self,
        files: &[File],
        rest: &[usize],
        found: &mut BTreeMap<usize, (Project, ModVersion)>,
    ) -> Result<(), ferrite_mods::model::ProviderError> {
        let curseforge = self.curseforge();
        let prints: Vec<(usize, u32)> = rest
            .iter()
            .filter_map(|&i| Some((i, fingerprint(&fs::read(&files[i].path).ok()?))))
            .collect();
        let numbers: Vec<u32> = prints.iter().map(|(_, p)| *p).collect();
        let versions = curseforge.files_by_fingerprint(&numbers)?;
        let ids: BTreeSet<u64> = versions
            .values()
            .filter_map(|v| v.project_id.parse().ok())
            .collect();
        let projects = curseforge.projects(&ids.into_iter().collect::<Vec<_>>())?;
        let projects = by_id(projects.into_iter().map(|p| p.project).collect());
        for (i, print) in prints {
            let version = versions.get(&print);
            let project = version.and_then(|v| projects.get(&v.project_id));
            if let Some((version, project)) = version.zip(project) {
                found.insert(i, (project.clone(), version.clone()));
            }
        }
        Ok(())
    }
}

/// A file that a source may know.
struct File {
    /// `None` for a mod.
    kind: Option<PackKind>,
    name: String,
    path: PathBuf,
    sha1: String,
}

fn by_id(projects: Vec<Project>) -> HashMap<String, Project> {
    projects.into_iter().map(|p| (p.id.clone(), p)).collect()
}

/// The files directly in `dir`, by name.
fn files_in(dir: &Path) -> Vec<(String, PathBuf)> {
    let mut out: Vec<(String, PathBuf)> = fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .filter(|e| e.path().is_file())
        .filter_map(|e| Some((e.file_name().into_string().ok()?, e.path())))
        .collect();
    out.sort();
    out
}

/// `mods/sodium.jar` as its two parts.
fn folder_and_name(path: &Path) -> Option<(&str, &str)> {
    let mut parts = path.iter().map(|p| p.to_str());
    let out = (parts.next()??, parts.next()??);
    parts.next().is_none().then_some(out)
}

fn is_that_file(origin: &Origin, hashes: &Hashes) -> bool {
    match &origin.hash {
        Some(Hash::Sha1(h)) => *h == hashes.sha1,
        Some(Hash::Sha512(h)) => *h == hashes.sha512,
        // Some launchers note only a checksum of another kind. The name has
        // the version in it as a rule.
        None => true,
    }
}

/// Whether `instance` was played for longer than `profile`, which it was moved
/// to, counts of it.
pub fn lacks_play_time(instance: &Instance, profile: &Profile) -> bool {
    instance
        .played
        .is_some_and(|played| played > profile.play_time.before)
}

/// By which an instance is known again.
fn moved_from(instance: &Instance) -> MovedFrom {
    let dir = fs::canonicalize(&instance.game_dir).unwrap_or_else(|_| instance.game_dir.clone());
    let text = format!("{}\0{}", instance.key, dir.display());
    MovedFrom {
        launcher: instance.kind.key().to_owned(),
        id: ferrite_net::download::bytes_sha1(text.as_bytes()),
    }
}

/// The free space where `dir` will be.
fn free_space(dir: &Path) -> Option<u64> {
    let there = dir.ancestors().find(|d| d.is_dir())?;
    ferrite_net::disk::free_space(there)
}

fn save_records(
    game_dir: &Path,
    mods: &ModManifest,
    packs: &PackManifest,
) -> Result<(), LauncherError> {
    if !mods.mods.is_empty() {
        let file = ferrite_mods::MANIFEST_FILE;
        let mut bytes = serde_json::to_vec_pretty(mods).expect("manifest serializes");
        bytes.push(b'\n');
        ferrite_notes::write(game_dir, file, &bytes).map_err(|source| MigrateError::Records {
            path: game_dir.join(file),
            source,
        })?;
    }
    if !packs.packs.is_empty() {
        ferrite_packs::write_manifest(game_dir, packs)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests;
