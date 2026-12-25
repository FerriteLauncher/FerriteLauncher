//! Adding a pack to a directory that has mods already.
//!
//! The pack is installed into an empty folder first, as a profile of its
//! own would be, and moved over from there. Nothing that is there is
//! replaced: a mod that is there already stays the way it is, whichever
//! version it has, and so does a settings file. When something fails, what
//! was moved is taken away again.

use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};

use ferrite_mods::model::{InstalledMod, ModManifest, ModSource, Target};
use ferrite_mods::scan::{ScannedJar, scan_dir};
use ferrite_mods::switch::{Place, disk_name, place};
use ferrite_mods::{MANIFEST_FILE, ModManager};
use ferrite_net::download::{CancelToken, Downloader, file_sha1};
use ferrite_packs::model::PackManifest;
use ferrite_profile::shared_mod_key;

use super::{PackRecords, mod_key};
use crate::import::{
    ImportError, ImportEvent, ImportPlan, Limits, PackArchive, apply, io_err, pack_kind,
    written_file,
};
use crate::{FileOrigin, PackFile, PackPath, PackRecord, Runs, SharedMod};

/// A mod or resource pack of the pack that the directory has already.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AlreadyThere {
    pub title: String,
    /// It is switched off, and stays off.
    pub off: bool,
}

/// What [`add`] will do.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AddPlan {
    /// The pack without what is there already.
    pub import: ImportPlan,
    pub already: Vec<AlreadyThere>,
    shared: Vec<SharedMod>,
}

/// What [`add`] did.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Added {
    pub record: PackRecord,
    /// What was there already, also what only showed in the jars.
    pub already: Vec<AlreadyThere>,
    /// Files of the pack that were not written, because the directory has
    /// others with these names.
    pub kept: Vec<PackPath>,
    /// Mods left out of a server because they only run on the client.
    pub client_only: Vec<String>,
}

/// `Minecraft 1.21.1 with NeoForge`
pub fn target_text(minecraft: &str, loader: Option<&str>) -> String {
    match loader {
        Some(loader) => format!("Minecraft {minecraft} with {loader}"),
        None => format!("Minecraft {minecraft}"),
    }
}

/// Fit the pack of `import` to the directory of `mods`: say no to one for
/// another Minecraft version or loader and to one that is there, and leave
/// out what the directory has.
pub fn plan_add(import: ImportPlan, mods: &ModManager) -> Result<AddPlan, ImportError> {
    let Target {
        game_version,
        loader,
    } = mods.target();
    let wanted = import.loader.as_ref().map(|l| l.kind);
    if import.info.minecraft != *game_version || wanted.is_some_and(|l| l != *loader) {
        return Err(ImportError::OtherTarget {
            pack: import.info.name.clone(),
            wanted: target_text(&import.info.minecraft, wanted.map(|l| l.name())),
            present: target_text(game_version, Some(loader.name())),
        });
    }
    let mut record = PackRecord::new(&import.info, None);
    record.project_id = import.project_id.clone();
    let records = PackRecords::read(mods.game_dir())?;
    if records.get(&record.key()).is_some() {
        return Err(ImportError::AlreadyAdded(record.name));
    }

    let manifest = mods.manifest()?;
    let packs = ferrite_packs::read_manifest(mods.game_dir())?;
    let mut plan = AddPlan {
        import,
        already: Vec::new(),
        shared: Vec::new(),
    };
    let known: HashMap<String, (ModSource, String)> = {
        let mods = plan.import.records.iter();
        let mods = mods.map(|m| {
            (
                format!("mods/{}", m.file_name),
                (m.source, m.project_id.clone()),
            )
        });
        let packs = plan.import.pack_records.iter().map(|p| {
            let path = format!("{}/{}", p.kind.folder(), p.file_name);
            (path, (p.source, p.project_id.clone()))
        });
        mods.chain(packs)
            .map(|(path, project)| (path.to_ascii_lowercase(), project))
            .collect()
    };
    let project_of = |f: &PackFile| match (known.get(&f.path.key()), &f.origin) {
        (Some(p), _) => Some(p.clone()),
        (None, FileOrigin::CurseForge { project_id, .. }) => {
            Some((ModSource::CurseForge, project_id.to_string()))
        }
        (None, FileOrigin::Modrinth) => None,
    };
    let (already, shared) = (&mut plan.already, &mut plan.shared);
    let mut wanted = |f: &PackFile| {
        let project = project_of(f);
        if f.path.is_in("mods") {
            let same = |m: &&InstalledMod| {
                let known = project.as_ref();
                known.is_some_and(|(source, id)| m.is(*source, id))
                    || (f.sha1.is_some() && m.sha1 == f.sha1)
            };
            let Some(there) = manifest.mods.iter().find(same) else {
                return true;
            };
            if place(&mods.mods_dir(), &there.file_name) == Place::Missing {
                return true;
            }
            already.push(AlreadyThere {
                title: there.title.clone(),
                off: there.off,
            });
            shared.push(SharedMod {
                key: mod_key(there),
                title: there.title.clone(),
            });
            return false;
        }
        let Some(kind) = pack_kind(f) else {
            return true;
        };
        let there = packs.packs.iter().find(|p| {
            let known = project.as_ref();
            known.is_some_and(|(source, id)| p.is(kind, *source, id))
        });
        let Some(there) = there else { return true };
        already.push(AlreadyThere {
            title: there.title.clone(),
            off: false,
        });
        false
    };
    plan.import.files.retain(&mut wanted);
    plan.import.blocked.retain(&mut wanted);
    let left: HashSet<String> = plan.import.files.iter().map(|f| f.path.key()).collect();
    let listed =
        |folder: &str, file: &str| left.contains(&format!("{folder}/{file}").to_ascii_lowercase());
    plan.import.records.retain(|m| listed("mods", &m.file_name));
    plan.import
        .pack_records
        .retain(|p| listed(p.kind.folder(), &p.file_name));
    Ok(plan)
}

/// Install the pack into the directory of `mods` by way of `staging`, a
/// folder of its own that is removed again.
#[allow(clippy::too_many_arguments)]
pub fn add(
    archive: &mut PackArchive,
    plan: &AddPlan,
    mods: &ModManager,
    staging: &Path,
    downloader: &Downloader,
    limits: &Limits,
    cancel: &CancelToken,
    on_event: &(dyn Fn(ImportEvent) + Sync),
) -> Result<Added, ImportError> {
    let _ = fs::remove_dir_all(staging);
    let result = apply(
        archive,
        &plan.import,
        staging,
        downloader,
        limits,
        cancel,
        on_event,
    )
    .and_then(|record| {
        let mut moving = Moving::default();
        let moved = move_over(plan, record, staging, mods, &mut moving);
        if moved.is_err() {
            moving.undo();
        }
        moved
    });
    let _ = fs::remove_dir_all(staging);
    result
}

/// What was moved so far.
#[derive(Default)]
pub(super) struct Moving {
    files: Vec<PathBuf>,
    folders: Vec<PathBuf>,
}

impl Moving {
    pub fn undo(&self) {
        for f in &self.files {
            let _ = fs::remove_file(f);
        }
        // Inner folders came last; one that something else is in stays.
        for f in self.folders.iter().rev() {
            let _ = fs::remove_dir(f);
        }
    }

    pub fn make_folder(&mut self, folder: &Path) -> Result<(), ImportError> {
        if folder.is_dir() {
            return Ok(());
        }
        if let Some(parent) = folder.parent() {
            self.make_folder(parent)?;
        }
        fs::create_dir(folder).map_err(io_err(folder))?;
        self.folders.push(folder.to_owned());
        Ok(())
    }

    fn file(&mut self, from: &Path, to: &Path) -> Result<(), ImportError> {
        if let Some(parent) = to.parent() {
            self.make_folder(parent)?;
        }
        // On another drive it has to be copied.
        if fs::rename(from, to).is_err() {
            self.files.push(to.to_owned());
            fs::copy(from, to).map_err(io_err(to))?;
            return Ok(());
        }
        self.files.push(to.to_owned());
        Ok(())
    }
}

/// The files under `dir`, by their paths from there, without Ferrite's own.
fn files_in(dir: &Path) -> Result<Vec<PackPath>, ImportError> {
    fn walk(dir: &Path, prefix: &str, out: &mut Vec<PackPath>) -> Result<(), ImportError> {
        for entry in fs::read_dir(dir).map_err(io_err(dir))? {
            let entry = entry.map_err(io_err(dir))?;
            let name = entry.file_name().to_string_lossy().into_owned();
            if prefix.is_empty() && name == ferrite_paths::NOTES_DIR {
                continue;
            }
            let path = format!("{prefix}{name}");
            if entry.file_type().map_err(io_err(dir))?.is_dir() {
                walk(&entry.path(), &format!("{path}/"), out)?;
            } else {
                out.push(PackPath::parse(&path)?);
            }
        }
        Ok(())
    }
    let mut out = Vec::new();
    walk(dir, "", &mut out)?;
    out.sort();
    Ok(out)
}

pub(super) fn staged_mods(staging: &Path) -> Result<ModManifest, ImportError> {
    let path = staging.join(MANIFEST_FILE);
    let bytes = ferrite_notes::read(staging, MANIFEST_FILE).map_err(io_err(&path))?;
    Ok(bytes
        .and_then(|b| serde_json::from_slice(&b).ok())
        .unwrap_or_default())
}

fn same_file(a: &Path, b: &Path) -> bool {
    matches!((file_sha1(a), file_sha1(b)), (Ok(a), Ok(b)) if a == b)
}

fn move_over(
    plan: &AddPlan,
    mut record: PackRecord,
    staging: &Path,
    mods: &ModManager,
    moving: &mut Moving,
) -> Result<Added, ImportError> {
    let game_dir = mods.game_dir();
    let mods_dir = mods.mods_dir();
    let loader = mods.target().loader;
    let key = record.key();
    let scan = |dir: &Path| scan_dir(dir, loader).map_err(io_err(dir));
    let (present, _) = scan(&mods_dir)?;
    let (new, _) = scan(&staging.join("mods"))?;
    let mut manifest = mods.manifest()?;
    let mut added = Added {
        record: PackRecord::new(&plan.import.info, None),
        already: plan.already.clone(),
        kept: Vec::new(),
        client_only: Vec::new(),
    };
    record.shared = plan.shared.clone();

    // The jars that provide each mod id, and whether they are off.
    let mut owners: HashMap<String, (String, bool)> = HashMap::new();
    let on = present.jars().iter().map(|j| (j, false));
    for (j, off) in on.chain(present.off_jars().iter().map(|j| (j, true))) {
        for id in j.jar.own_ids() {
            owners.insert(id.to_owned(), (j.file.clone(), off));
        }
    }
    let mut dropped: HashSet<String> = HashSet::new();
    let name_of = |file: &str, jar: &ScannedJar| {
        let named = jar.mods.first().and_then(|m| m.name.clone());
        named.unwrap_or_else(|| file.to_owned())
    };
    for j in new.jars() {
        if plan.import.runs == Runs::Server && j.jar.is_client_only() {
            dropped.insert(j.file.to_ascii_lowercase());
            added.client_only.push(name_of(&j.file, &j.jar));
            continue;
        }
        let Some((file, off)) = j.jar.own_ids().find_map(|id| owners.get(id)) else {
            continue;
        };
        dropped.insert(j.file.to_ascii_lowercase());
        let recorded = manifest.mods.iter().find(|m| m.file_name == *file);
        let title = recorded.map_or_else(|| name_of(file, &j.jar), |m| m.title.clone());
        let shared = SharedMod {
            key: recorded.map_or_else(|| shared_mod_key(None, file), mod_key),
            title: title.clone(),
        };
        if !record.shared.contains(&shared) {
            record.shared.push(shared);
            added.already.push(AlreadyThere { title, off: *off });
        }
    }

    let recorded: HashSet<String> = staged_mods(staging)?
        .mods
        .iter()
        .map(|m| format!("mods/{}", m.file_name).to_ascii_lowercase())
        .collect();
    let mut placed: HashSet<String> = HashSet::new();
    let mut written = Vec::new();
    for path in files_in(staging)? {
        let from = path.under(staging);
        let mut to = path.under(game_dir);
        if path.is_in("mods") {
            let file = path.file_name();
            if dropped.contains(&file.to_ascii_lowercase()) {
                continue;
            }
            if place(&mods_dir, file) == Place::Off {
                to = mods_dir.join(disk_name(file, true));
            }
        }
        // A server has no use for them.
        let for_game = path.is_in("resourcepacks") || path.is_in("shaderpacks");
        if for_game && plan.import.runs == Runs::Server {
            continue;
        }
        if fs::symlink_metadata(&to).is_ok_and(|m| !m.is_dir()) {
            if !same_file(&from, &to) {
                added.kept.push(path);
            }
            continue;
        }
        if !recorded.contains(&path.key()) {
            written.push(written_file(&path, staging)?);
        }
        moving.file(&from, &to)?;
        placed.insert(path.key());
    }
    record.files.retain(|p| placed.contains(&p.key()));
    record.written = written;

    let before = PackRecords::read(game_dir)?;
    let mut records = before.clone();
    records.added.push(record.clone());
    let packs_before = ferrite_packs::read_manifest(game_dir)?;
    let mods_before = manifest.clone();
    for mut m in staged_mods(staging)?.mods {
        if placed.contains(&format!("mods/{}", m.file_name).to_ascii_lowercase()) {
            m.pack = Some(key.clone());
            // Its file was missing, and this is what takes its place.
            manifest.upsert(m);
        }
    }
    let mut packs: PackManifest = packs_before.clone();
    for p in ferrite_packs::read_manifest(staging)?.packs {
        let path = format!("{}/{}", p.kind.folder(), p.file_name);
        if placed.contains(&path.to_ascii_lowercase()) {
            packs.upsert(p);
        }
    }
    let result = (|| {
        mods.save_manifest(&manifest)?;
        if packs != packs_before {
            ferrite_packs::write_manifest(game_dir, &packs)?;
        }
        records.write(game_dir, &before)
    })();
    if let Err(e) = result {
        let _ = mods.save_manifest(&mods_before);
        let _ = ferrite_packs::write_manifest(game_dir, &packs_before);
        let _ = before.write(game_dir, &records);
        return Err(e);
    }
    added.record = record;
    Ok(added)
}
