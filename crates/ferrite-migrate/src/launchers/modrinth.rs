//! The Modrinth App.
//!
//! Its instances are game directories in `profiles`; everything about them
//! is in the SQLite database `app.db`. The database and the instances can be
//! in different places, when the user moved the latter.
//!
//! Checked against the source at commit `40db6f5` (December 2026). Since June
//! 2026 the tables are called `instances` and `instance_…`; before, there was
//! one table `profiles`. Both are read.

use std::collections::{BTreeMap, HashMap};
use std::io;
use std::path::{Path, PathBuf};

use ferrite_mods::model::{Channel, ModSource};

use super::{Hash, Install, Instance, Kind, NotTaken, Origin, set_java};
use crate::places::{MODRINTH_VARIABLE, Places};
use crate::sqlite::{Database, Row};
use crate::version::{Loader, is_folder_name};

const DATABASE: &str = "app.db";
/// The app writes at any time, so a reading is made again when the file
/// changed meanwhile.
const TRIES: usize = 5;

pub fn usual_folders(places: &Places) -> Vec<PathBuf> {
    let mut out: Vec<PathBuf> = places.told(MODRINTH_VARIABLE).into_iter().collect();
    out.extend([
        places.data.join("ModrinthApp"),
        places
            .home
            .join(".var/app/com.modrinth.ModrinthApp/data/ModrinthApp"),
        // Before 2024.
        places.data.join("com.modrinth.theseus"),
        places.home.join(".config/com.modrinth.theseus"),
    ]);
    out
}

pub fn read(root: &Path) -> Option<Install> {
    let path = root.join(DATABASE);
    if !path.is_file() {
        return None;
    }
    let mut install = Install {
        kind: Kind::Modrinth,
        root: root.to_owned(),
        instances: Vec::new(),
        unreadable: Vec::new(),
    };
    let mut result = Err(io::ErrorKind::ResourceBusy.into());
    for _ in 0..TRIES {
        result = Database::open(&path).and_then(|mut db| {
            let read = read_database(&mut db, root)?;
            match db.is_unchanged() {
                true => Ok(read),
                false => Err(io::Error::new(
                    io::ErrorKind::ResourceBusy,
                    "the app keeps changing it; close the app",
                )),
            }
        });
        if result.is_ok() {
            break;
        }
    }
    match result {
        Ok(instances) => install.instances = instances,
        Err(e) => install
            .unreadable
            .push((DATABASE.to_owned(), e.to_string())),
    }
    Some(install)
}

fn read_database(db: &mut Database, root: &Path) -> io::Result<Vec<Instance>> {
    let settings = db.table("settings")?.unwrap_or_default();
    let settings = settings.rows().next();
    // Where the instances are, unless they were moved.
    let base = settings
        .and_then(|s| s.text("custom_dir"))
        .filter(|d| !d.is_empty())
        .map_or_else(|| root.to_owned(), PathBuf::from);
    let global_memory = settings
        .and_then(|s| s.int("mc_memory_max"))
        .and_then(|m| u64::try_from(m).ok());
    let global_args = settings.and_then(|s| s.get("extra_launch_args").json());

    let mut out = Vec::new();
    let start =
        |row: Row, version: Option<&str>, loader: Option<&str>, loader_version: Option<&str>| {
            let path = row.text("path").filter(|p| is_folder_name(p))?;
            let name = row.text("name").unwrap_or(path);
            let mut instance =
                Instance::new(Kind::Modrinth, path, name, base.join("profiles").join(path));
            instance.own = vec![root.to_owned(), base.clone()];
            instance.minecraft = version.map(str::to_owned);
            instance.loader = loader
                .filter(|l| !l.is_empty() && *l != "vanilla")
                .map(|l| Loader::new(l, loader_version, version));
            // In seconds since 1970.
            instance.last_played = row
                .int("last_played")
                .and_then(|s| u64::try_from(s).ok())
                .filter(|s| *s > 0);
            // In seconds. What was told to Modrinth, for the statistics of
            // its projects, moves from the one to the other.
            let played = ["submitted_time_played", "recent_time_played"]
                .iter()
                .filter_map(|column| u64::try_from(row.int(column)?).ok())
                .fold(0u64, u64::saturating_add);
            instance.played = Some(played).filter(|s| *s > 0);
            Some(instance)
        };
    let set = |instance: &mut Instance, o: &serde_json::Value| {
        let filled =
            |v: &serde_json::Value| v.as_str().filter(|s| !s.is_empty()).map(str::to_owned);
        if let Some(java) = filled(&o["java_path"]) {
            instance.not_taken.push(NotTaken::Java(java));
        }
        let own = [&o["extra_launch_args"]]
            .into_iter()
            .find(|a| a.is_array())
            .or(global_args.as_ref());
        let args = own
            .and_then(|a| a.as_array())
            .into_iter()
            .flatten()
            .filter_map(filled)
            .collect();
        let memory = o["memory"]["maximum"].as_u64().or(global_memory);
        set_java(instance, args, None, memory);
        let side = |i: usize| o["game_resolution"][i].as_u64()?.try_into().ok();
        instance.resolution = side(0).zip(side(1));
        let hooks = o["hooks"].as_object();
        if hooks.is_some_and(|h| h.values().any(|v| filled(v).is_some())) {
            instance.not_taken.push(NotTaken::Commands);
        }
        if o["custom_env_vars"]
            .as_array()
            .is_some_and(|a| !a.is_empty())
        {
            instance.not_taken.push(NotTaken::Environment);
        }
    };

    if let Some(instances) = db.table("instances")? {
        let sets = db.table("instance_content_sets")?.unwrap_or_default();
        let sets: HashMap<&str, Row> = sets
            .rows()
            .filter_map(|r| Some((r.text("id")?, r)))
            .collect();
        let overrides = db.table("instance_launch_overrides")?.unwrap_or_default();
        let overrides: HashMap<&str, serde_json::Value> = overrides
            .rows()
            .filter_map(|r| Some((r.text("instance_id")?, r.get("overrides").json()?)))
            .collect();
        let groups = read_groups(db)?;
        let mut origins = read_origins(db)?;
        for row in instances.rows() {
            let id = row.text("id").unwrap_or_default();
            let set_of = row
                .text("applied_content_set_id")
                .and_then(|s| sets.get(s))
                .copied();
            let get = |column| set_of.and_then(|s| s.text(column));
            let Some(mut instance) = start(
                row,
                get("game_version"),
                get("loader"),
                get("loader_version"),
            ) else {
                continue;
            };
            let nothing = serde_json::Value::Null;
            set(&mut instance, overrides.get(id).unwrap_or(&nothing));
            instance.group = groups.get(id).cloned();
            instance.origins = origins.remove(id).unwrap_or_default();
            out.push(instance);
        }
    } else if let Some(profiles) = db.table("profiles")? {
        for row in profiles.rows() {
            let Some(mut instance) = start(
                row,
                row.text("game_version"),
                row.text("mod_loader"),
                row.text("mod_loader_version"),
            ) else {
                continue;
            };
            let json = |column: &str| row.get(column).json().unwrap_or_default();
            let number = |column: &str| row.int(column).map_or_else(Default::default, Into::into);
            let text = |column: &str| row.text(column).map_or_else(Default::default, Into::into);
            let size: [serde_json::Value; 2] = [
                number("override_mc_game_resolution_x"),
                number("override_mc_game_resolution_y"),
            ];
            let hooks: [serde_json::Value; 3] = [
                text("override_hook_pre_launch"),
                text("override_hook_wrapper"),
                text("override_hook_post_exit"),
            ];
            let memory: serde_json::Value = number("override_mc_memory_max");
            let java: serde_json::Value = text("override_java_path");
            let o = serde_json::json!({
                "java_path": java,
                "extra_launch_args": json("override_extra_launch_args"),
                "custom_env_vars": json("override_custom_env_vars"),
                "memory": {"maximum": memory},
                "game_resolution": size,
                "hooks": {"a": hooks[0], "b": hooks[1], "c": hooks[2]},
            });
            set(&mut instance, &o);
            instance.group = json("groups")[0].as_str().map(str::to_owned);
            out.push(instance);
        }
    }
    out.sort_by_key(|i| i.name.to_lowercase());
    Ok(out)
}

/// The group of each instance. The app allows several; the first one that is
/// not the one for favorites counts.
fn read_groups(db: &mut Database) -> io::Result<HashMap<String, String>> {
    let groups = db.table("instance_groups")?.unwrap_or_default();
    let mut all: Vec<(String, String)> = Vec::new();
    if let Some(members) = db.table("instance_group_memberships")? {
        let names: BTreeMap<&str, &str> = groups
            .rows()
            .filter_map(|r| Some((r.text("id")?, r.text("name")?)))
            .collect();
        for r in members.rows() {
            if let (Some(instance), Some(group)) = (r.text("instance_id"), r.text("group_id")) {
                if let Some(name) = names.get(group).filter(|_| group != "group:favorites") {
                    all.push((instance.to_owned(), (*name).to_owned()));
                }
            }
        }
    } else {
        all.extend(groups.rows().filter_map(|r| {
            Some((
                r.text("instance_id")?.to_owned(),
                r.text("group_name")?.to_owned(),
            ))
        }));
    }
    let mut out = HashMap::new();
    for (instance, name) in all {
        out.entry(instance).or_insert(name);
    }
    Ok(out)
}

/// The Modrinth projects of each instance's files.
fn read_origins(db: &mut Database) -> io::Result<HashMap<String, Vec<Origin>>> {
    let mut out: HashMap<String, Vec<Origin>> = HashMap::new();
    let files = db.table("instance_files")?.unwrap_or_default();
    let files: HashMap<&str, Row> = files
        .rows()
        .filter_map(|r| Some((r.text("id")?, r)))
        .collect();
    let entries = db.table("instance_content_entries")?.unwrap_or_default();
    for entry in entries.rows() {
        let file = entry.text("file_id").and_then(|f| files.get(f));
        let (Some(file), Some(project), Some(version)) =
            (file, entry.text("project_id"), entry.text("version_id"))
        else {
            continue;
        };
        let Some((name, instance)) = file.text("file_name").zip(file.text("instance_id")) else {
            continue;
        };
        out.entry(instance.to_owned()).or_default().push(Origin {
            file_name: name.trim_end_matches(".disabled").to_owned(),
            source: ModSource::Modrinth,
            project_id: project.to_owned(),
            version_id: version.to_owned(),
            title: None,
            version: None,
            channel: Channel::Release,
            hash: file.text("sha1").and_then(Hash::of_length),
        });
    }
    Ok(out)
}
