//! The profile mods a server shares.
//!
//! Every mod of the profile (recorded in its `.ferrite/mods.json`, or a
//! jar added to its `mods` folder by hand) is looked at once:
//!
//! 1. Whether it works on a server: what its source says (Modrinth's
//!    `server_side`, kept in the record), else what a Fabric jar says
//!    (`environment`), else unknown. NeoForge jars do not say.
//! 2. Whether the server gets it: a mod that works on a server, or of
//!    which nobody knows, is shared unless the user left it out; a
//!    client-only mod is not, unless the user kept it
//!    ([`ServerSetting::includes`]).
//!
//! [`sync`] then copies the shared jars into the server's `mods` folder
//! and removes the ones it copied before that are no longer shared. It
//! never touches other files there: mods added to the server alone, or
//! jars put there by hand.

use std::collections::BTreeSet;
use std::fs;
use std::io;
use std::path::Path;

use ferrite_mods::model::{ModManifest, ModSource};
use ferrite_mods::scan::{FABRIC_MOD_JSON, RelationKind, Side};
use ferrite_profile::{ModLoader, ServerSetting, shared_mod_key};
use serde::Serialize;

use crate::{Result, ServerDir, ServerRecord, io_err, refuse_symlink};

/// What says whether a mod works on a server.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Basis {
    /// The mod's source (Modrinth).
    Source,
    /// The mod's own jar (Fabric's `environment`).
    Jar,
    /// Nothing does.
    Unknown,
}

/// One profile mod, as the server sees it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct SharedMod {
    /// Key in [`ServerSetting::left_out`] / [`ServerSetting::kept`].
    pub key: String,
    /// File name in the profile's (and the server's) `mods` folder.
    pub file_name: String,
    pub title: String,
    /// Where it comes from; `None` for a jar added by hand.
    pub source: Option<ModSource>,
    pub project_id: Option<String>,
    /// The project's readable id at its source.
    pub slug: Option<String>,
    pub icon_url: Option<String>,
    /// Added by the user (rather than as another mod's dependency).
    pub explicit: bool,
    /// Whether it works on a server; `None` when nobody says.
    pub runs_on_server: Option<bool>,
    pub basis: Basis,
    /// Whether the server gets it.
    pub included: bool,
    /// Shared mods it needs that the server goes without (titles).
    pub needs_left_out: Vec<String>,
}

/// The profile's mods and whether the server gets each, in the order of
/// the record, then the hand-added jars by name.
pub fn shared_mods(
    client_mods_dir: &Path,
    manifest: &ModManifest,
    untracked: &[String],
    loader: ModLoader,
    setting: &ServerSetting,
) -> Vec<SharedMod> {
    let mut out = Vec::new();
    let mut jars = Vec::new();
    for m in &manifest.mods {
        let key = shared_mod_key(Some((m.source.key(), &m.project_id)), &m.file_name);
        let jar = ferrite_mods::scan::read_jar(&client_mods_dir.join(&m.file_name), loader).ok();
        let (runs, basis) = match m.server {
            Some(s) => (Some(s.runs_on_server()), Basis::Source),
            None => jar_verdict(jar.as_ref()),
        };
        out.push(SharedMod {
            included: setting.includes(&key, runs),
            key,
            file_name: m.file_name.clone(),
            title: m.title.clone(),
            source: Some(m.source),
            project_id: Some(m.project_id.clone()),
            slug: m.slug.clone(),
            icon_url: m.icon_url.clone(),
            explicit: m.explicit,
            runs_on_server: runs,
            basis,
            needs_left_out: Vec::new(),
        });
        jars.push(jar);
    }
    for file in untracked {
        let key = shared_mod_key(None, file);
        let jar = ferrite_mods::scan::read_jar(&client_mods_dir.join(file), loader).ok();
        let (runs, basis) = jar_verdict(jar.as_ref());
        out.push(SharedMod {
            included: setting.includes(&key, runs),
            key,
            file_name: file.clone(),
            title: file.clone(),
            source: None,
            project_id: None,
            slug: None,
            icon_url: None,
            explicit: true,
            runs_on_server: runs,
            basis,
            needs_left_out: Vec::new(),
        });
        jars.push(jar);
    }
    // What each shared mod requires on a server (its jar says, or its
    // source) that only a left-out mod provides. The record's other
    // links are not used: a jar's requirement may be met by a copy that
    // another mod bundles.
    let builtin = ferrite_mods::scan::builtin_ids(loader);
    let provides = |jar: &Option<ferrite_mods::scan::ScannedJar>, id: &str| {
        jar.as_ref().is_some_and(|j| j.ids().any(|i| i == id))
    };
    for i in 0..out.len() {
        if !out[i].included {
            continue;
        }
        let mut needs: Vec<String> = Vec::new();
        let relations = jars[i].iter().flat_map(|j| j.relations.iter());
        for r in
            relations.filter(|r| r.kind == RelationKind::Required && r.side.includes(Side::Server))
        {
            if builtin.contains(&r.id.as_str())
                || provides(&jars[i], &r.id)
                || (0..out.len()).any(|k| out[k].included && provides(&jars[k], &r.id))
            {
                continue;
            }
            if let Some(k) = (0..out.len()).find(|k| provides(&jars[*k], &r.id)) {
                if !needs.contains(&out[k].title) {
                    needs.push(out[k].title.clone());
                }
            }
        }
        // What the source says it requires.
        if let Some(m) = manifest.mods.get(i) {
            for p in &m.requires {
                if let Some(dep) = out.iter().find(|d| {
                    d.source == Some(m.source) && d.project_id.as_deref() == Some(p.as_str())
                }) {
                    if !dep.included && !needs.contains(&dep.title) {
                        needs.push(dep.title.clone());
                    }
                }
            }
        }
        out[i].needs_left_out = needs;
    }
    out
}

/// What a mod's jar says about servers: Fabric jars declare an
/// environment (none means both); NeoForge jars declare nothing.
fn jar_verdict(jar: Option<&ferrite_mods::scan::ScannedJar>) -> (Option<bool>, Basis) {
    let Some(jar) = jar else {
        return (None, Basis::Unknown);
    };
    if jar.metadata_file != Some(FABRIC_MOD_JSON) || jar.mods.is_empty() {
        return (None, Basis::Unknown);
    }
    let client_only = jar.mods.iter().all(|m| m.side == Side::Client);
    (Some(!client_only), Basis::Jar)
}

/// What [`sync`] did.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct SyncReport {
    /// Files copied in (new or changed).
    pub copied: Vec<String>,
    /// Files it had copied before that the server no longer shares.
    pub removed: Vec<String>,
    /// Shared files already in place.
    pub unchanged: usize,
    /// Shared files not copied because a file of that name in the
    /// server's `mods` folder is not one Ferrite copied (a server-only
    /// mod or a jar put there by hand).
    pub conflicts: Vec<String>,
    /// Shared files missing from the profile's `mods` folder.
    pub missing: Vec<String>,
}

impl SyncReport {
    pub fn changed(&self) -> bool {
        !self.copied.is_empty() || !self.removed.is_empty()
    }
}

/// Copy the included mods of `shared` from `client_mods_dir` into the
/// server's `mods` folder, remove the files the last sync copied that are
/// no longer included, and remember the copied files in `record` (which
/// the caller saves).
pub fn sync(
    dir: &ServerDir,
    client_mods_dir: &Path,
    shared: &[SharedMod],
    record: &mut ServerRecord,
) -> Result<SyncReport> {
    let mods_dir = dir.mods_dir();
    dir.create()?;
    refuse_symlink(&mods_dir)?;
    fs::create_dir_all(&mods_dir).map_err(io_err(&mods_dir))?;
    let before: BTreeSet<String> = record.synced.iter().cloned().collect();
    let mut now: BTreeSet<String> = BTreeSet::new();
    let mut report = SyncReport::default();

    for m in shared.iter().filter(|m| m.included) {
        if !ferrite_mods::model::is_safe_jar_name(&m.file_name) {
            continue;
        }
        let from = client_mods_dir.join(&m.file_name);
        let to = mods_dir.join(&m.file_name);
        let theirs = match fs::read(&from) {
            Ok(b) => b,
            Err(e) if e.kind() == io::ErrorKind::NotFound => {
                // The copy already in place stays until the profile has
                // the file again.
                if before.contains(&m.file_name) {
                    now.insert(m.file_name.clone());
                }
                report.missing.push(m.file_name.clone());
                continue;
            }
            Err(e) => return Err(io_err(&from)(e)),
        };
        refuse_symlink(&to)?;
        match fs::read(&to) {
            Ok(ours) if ours == theirs => {
                report.unchanged += 1;
                if before.contains(&m.file_name) {
                    now.insert(m.file_name.clone());
                }
                continue;
            }
            Ok(_) if !before.contains(&m.file_name) => {
                report.conflicts.push(m.file_name.clone());
                continue;
            }
            Ok(_) => {}
            Err(e) if e.kind() == io::ErrorKind::NotFound => {}
            Err(e) => return Err(io_err(&to)(e)),
        }
        let tmp = mods_dir.join(format!(".{}.ferrite-tmp", m.file_name));
        fs::write(&tmp, &theirs).map_err(io_err(&tmp))?;
        fs::rename(&tmp, &to).map_err(io_err(&to))?;
        report.copied.push(m.file_name.clone());
        now.insert(m.file_name.clone());
    }
    for old in before.difference(&now) {
        let path = mods_dir.join(old);
        refuse_symlink(&path)?;
        match fs::remove_file(&path) {
            Ok(()) => report.removed.push(old.clone()),
            Err(e) if e.kind() == io::ErrorKind::NotFound => {}
            Err(e) => return Err(io_err(&path)(e)),
        }
    }
    record.synced = now.into_iter().collect();
    Ok(report)
}

/// Files in the server's `mods` folder that Ferrite copied from the
/// profile, per the record.
pub fn is_synced(record: &ServerRecord, file_name: &str) -> bool {
    record.synced.iter().any(|f| f == file_name)
}
