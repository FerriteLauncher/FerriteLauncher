//! Moving profiles from other launchers: find them, show what can be taken
//! over and what cannot, and copy several in one go.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use ferrite_launcher::{
    CopyError, Install, Instance, Launcher, LauncherError, LauncherKind, MigrateChoice,
    MigrateError, MigrateEvent, MigratePlan, Migrated, MovedPack, NotCopied, NotCopiedReason,
    NotTaken, PlayTime, Profile, Recognised, lacks_play_time,
};
use ferrite_net::download::CancelToken;

use crate::progress::JobProgress;

/// Names listed one by one, before "and 5 more".
const MAX_LISTED: usize = 5;

/// A launcher that was found, with what it has.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Source {
    pub kind: LauncherKind,
    pub root: PathBuf,
    pub offers: Vec<Offer>,
    /// Instances that could not be read, by name, and why.
    pub unreadable: Vec<(String, String)>,
}

/// An instance that can be moved.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Offer {
    pub instance: Instance,
    /// The profile it was moved to before.
    pub already: Option<String>,
    /// Whether it was played for longer than that profile counts of it.
    pub lacks_time: bool,
    pub obstacle: Option<Obstacle>,
    /// How many others of its launcher use the same game directory. Each
    /// profile gets a copy of its own.
    pub shared_with: usize,
    /// Whether most people would want it.
    pub suggested: bool,
}

impl Offer {
    /// Whether choosing everything chooses it too: not when it was moved
    /// before, or when the user has something to decide about it.
    pub fn is_plain(&self) -> bool {
        self.already.is_none() && self.obstacle.is_none()
    }
}

/// Why an instance cannot be taken over just as it is.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Obstacle {
    /// The user has to say which Minecraft version it is.
    NoVersion,
    /// Ferrite does not have its loader. It can be moved without mods, or,
    /// when it is Quilt, with Fabric.
    Loader { name: String, is_quilt: bool },
}

fn obstacle(instance: &Instance) -> Option<Obstacle> {
    match &instance.loader {
        Some(l) if l.kind.is_none() => Some(Obstacle::Loader {
            name: l.to_string(),
            is_quilt: l.is_quilt(),
        }),
        _ if instance.minecraft.is_none() => Some(Obstacle::NoVersion),
        _ => None,
    }
}

/// The launchers on this computer in their usual places.
pub fn find(launcher: &Launcher) -> Result<Vec<Source>, LauncherError> {
    launcher
        .find_launchers()
        .into_iter()
        .map(|i| source(launcher, i))
        .collect()
}

/// What there is to move in the folder `path`.
pub fn look_in(launcher: &Launcher, path: &Path) -> Result<Source, LauncherError> {
    source(launcher, launcher.look_for_instances(path)?)
}

fn source(launcher: &Launcher, install: Install) -> Result<Source, LauncherError> {
    let already = launcher.moved_already(&install.instances)?;
    // The one played last stands for all that use a folder together.
    let is_first = |i: &Instance| {
        let mut same = install
            .instances
            .iter()
            .filter(|o| o.game_dir == i.game_dir);
        let last = same.by_ref().map(|o| o.last_played).max().flatten();
        let first = install
            .instances
            .iter()
            .find(|o| o.game_dir == i.game_dir && o.last_played == last);
        first.is_some_and(|f| f.key == i.key)
    };
    let offers = install
        .instances
        .iter()
        .zip(already)
        .map(|(i, already)| {
            let obstacle = obstacle(i);
            let same = |o: &&Instance| o.game_dir == i.game_dir && o.key != i.key;
            Offer {
                suggested: already.is_empty()
                    && obstacle.is_none()
                    && i.game_dir.is_dir()
                    && is_first(i),
                shared_with: install.instances.iter().filter(same).count(),
                instance: i.clone(),
                lacks_time: already.iter().any(|p| lacks_play_time(i, p)),
                already: already.into_iter().next().map(|p| p.name),
                obstacle,
            }
        })
        .collect();
    Ok(Source {
        kind: install.kind,
        root: install.root,
        offers,
        unreadable: install.unreadable,
    })
}

/// `Minecraft 1.21.1, Fabric 0.16.9`
pub fn versions_text(instance: &Instance) -> String {
    let minecraft = match instance.minecraft.as_deref() {
        Some("latest-release") => "Latest release of Minecraft".to_owned(),
        Some("latest-snapshot") => "Latest snapshot of Minecraft".to_owned(),
        Some(v) => format!("Minecraft {v}"),
        None => "Unknown version of Minecraft".to_owned(),
    };
    match &instance.loader {
        Some(l) => format!("{minecraft}, {l}"),
        None => minecraft,
    }
}

/// How long it was played in its launcher: `12 h 5 min`.
pub fn played_text(instance: &Instance) -> Option<String> {
    let seconds = instance.played?;
    Some(PlayTime::of_seconds(seconds).to_string())
}

/// Let the profiles that `offers` were copied to before count the time they
/// were played in their launcher. Gives the profiles that count more now.
pub fn take_over_play_time<'a>(
    launcher: &Launcher,
    offers: impl IntoIterator<Item = &'a Offer>,
) -> Result<Vec<Profile>, LauncherError> {
    let mut out = Vec::new();
    for o in offers.into_iter().filter(|o| o.lacks_time) {
        out.extend(launcher.take_over_play_time(&o.instance)?);
    }
    Ok(out)
}

/// A setting that a profile does not get, for people.
pub fn not_taken_text(what: &NotTaken) -> String {
    match what {
        NotTaken::Java(path) => {
            format!("The Java it uses ({path}): Ferrite picks a fitting one itself")
        }
        NotTaken::Arguments(args) => {
            format!(
                "Java arguments: {}",
                listed(args.iter().map(String::as_str))
            )
        }
        NotTaken::Commands => "Commands to run before or after the game".to_owned(),
        NotTaken::Environment => "Environment variables".to_owned(),
        NotTaken::Components(names) => format!(
            "Changes to the game's own files: {}",
            listed(names.iter().map(String::as_str))
        ),
        NotTaken::Sandbox => {
            "The sandbox it runs in: Ferrite has its own, in the profile's settings".to_owned()
        }
    }
}

fn listed<'a>(names: impl Iterator<Item = &'a str>) -> String {
    let names: Vec<&str> = names.collect();
    let shown = names[..names.len().min(MAX_LISTED)].join(", ");
    match names.len().saturating_sub(MAX_LISTED) {
        0 => shown,
        more => format!("{shown} and {more} more"),
    }
}

/// The files that are not copied, one line for each reason, worst first.
pub fn not_copied_text(plan: &MigratePlan) -> Vec<String> {
    let mut groups: BTreeMap<(u8, &str), Vec<String>> = BTreeMap::new();
    for NotCopied { path, reason, .. } in plan.left_out() {
        let group = match reason {
            NotCopiedReason::Unreadable(_) => (0, "Cannot be read"),
            NotCopiedReason::NotDownloaded => (1, "Named by a modpack, but never downloaded"),
            NotCopiedReason::Link(_) => (2, "Links to other places"),
            NotCopiedReason::BrokenLink => (3, "Links to nowhere"),
            NotCopiedReason::Special => (4, "Neither files nor folders"),
            NotCopiedReason::Twice => (5, "There twice"),
            NotCopiedReason::AnotherInstance => (6, "Other profiles"),
            NotCopiedReason::Accounts => (7, "Sign-ins, which you do again in Ferrite"),
            NotCopiedReason::MadeAnew | NotCopiedReason::Launchers => {
                (8, "Logs, caches and the launcher's own files")
            }
        };
        let path = path.display().to_string();
        groups.entry(group).or_default().push(path);
    }
    groups
        .iter()
        .map(|((_, why), paths)| {
            let paths = listed(paths.iter().map(String::as_str));
            format!("{why}: {paths}")
        })
        .collect()
}

/// The modpacks that the profile will have, unless there are none.
pub fn modpacks_text(plan: &MigratePlan) -> Option<String> {
    let titles: Vec<String> = plan.modpacks().map(MovedPack::title).collect();
    let word = match titles.len() {
        0 => return None,
        1 => "Modpack",
        _ => "Modpacks",
    };
    Some(format!(
        "{word}: {}",
        listed(titles.iter().map(String::as_str))
    ))
}

/// What the user should know before the move.
pub fn warnings(plan: &MigratePlan) -> Vec<String> {
    let mut out = Vec::new();
    if let Some(world) = plan.open_world() {
        out.push(format!(
            "The world {world:?} is open in a game. Close the game first."
        ));
    }
    if plan.leaves_mods() {
        out.push(match &plan.instance.loader {
            Some(l) => format!(
                "Without {}, the mods and their settings stay behind. Worlds in which they \
                 were used lose the blocks and items of those mods when they are opened.",
                l.name
            ),
            None => "It has no mod loader, so the folder of mods and their settings, which \
                     it does not use, stays behind."
                .to_owned(),
        });
    }
    for pack in plan.modpacks().filter(|p| p.missing > 0) {
        out.push(format!(
            "{} has not downloaded {} file(s) of the modpack {}, so they would be missing. \
             Start the game there once first.",
            plan.instance.kind,
            pack.missing,
            pack.title()
        ));
    }
    out
}

/// What [`run`] is doing.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Event {
    /// The instance's name, with its number when there are several.
    pub title: String,
    pub step: Step,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Step {
    Migrate(MigrateEvent),
    /// It is copied; its mods are looked up.
    Recognising,
}

/// What happened to one instance.
#[derive(Debug)]
pub struct Outcome {
    /// Its name at the other launcher.
    pub name: String,
    pub result: Result<Done, LauncherError>,
}

#[derive(Debug)]
pub struct Done {
    pub migrated: Migrated,
    /// `None` when the mods could not be looked up at all.
    pub recognised: Option<Recognised>,
}

pub fn is_cancelled(e: &LauncherError) -> bool {
    matches!(
        e,
        LauncherError::Cancelled | LauncherError::Migrate(MigrateError::Copy(CopyError::Cancelled))
    )
}

/// Move `items`, one after the other. Each is moved as a whole or not at
/// all. One that fails does not hold up the others, but a full disk and a
/// cancel end it; what was moved before stays, and there is no outcome for
/// those after it.
pub fn run(
    launcher: &Launcher,
    items: &[(Instance, MigrateChoice)],
    cancel: &CancelToken,
    on_event: &(dyn Fn(Event) + Sync),
) -> Vec<Outcome> {
    let mut out = Vec::new();
    for (index, (instance, choice)) in items.iter().enumerate() {
        let title = match items.len() {
            1 => instance.name.clone(),
            n => format!("{} ({} of {n})", instance.name, index + 1),
        };
        let emit = |step| {
            on_event(Event {
                title: title.clone(),
                step,
            })
        };
        let result = launcher.migrate(instance, choice, cancel, &|e| emit(Step::Migrate(e)));
        let is_end = result.as_ref().is_err_and(|e| {
            let no_space = matches!(
                e,
                LauncherError::Migrate(MigrateError::Copy(CopyError::Space { .. }))
            );
            is_cancelled(e) || no_space
        });
        let result = result.map(|migrated| {
            emit(Step::Recognising);
            // Only for updates later on.
            let recognised = launcher.recognise(&migrated.profile).ok();
            Done {
                migrated,
                recognised,
            }
        });
        out.push(Outcome {
            name: instance.name.clone(),
            result,
        });
        if is_end {
            break;
        }
    }
    out
}

/// Fold one event of [`run`] into the progress of a job.
pub fn apply(progress: &mut JobProgress, Event { title, step }: &Event) {
    match step {
        Step::Migrate(MigrateEvent::Looking) => progress.stage(format!("Reading {title}")),
        Step::Migrate(MigrateEvent::Copying(p)) => {
            progress.copying(format!("Copying {title}"), p);
        }
        Step::Recognising => progress.stage(format!("Looking up the mods of {title}")),
    }
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::sync::Arc;

    use ferrite_launcher::{LauncherConfig, ModsChoice, Part};
    use ferrite_net::Client;
    use ferrite_net::memory::MemoryTransport;
    use tempfile::TempDir;

    use super::*;

    fn write(root: &Path, path: &str, text: &str) {
        let path = root.join(path);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, text).unwrap();
    }

    fn official() -> (TempDir, Launcher, PathBuf) {
        let dir = TempDir::new().unwrap();
        let root = dir.path().join(".minecraft");
        write(
            &root,
            "launcher_profiles.json",
            r#"{"profiles": {
                "a": {"name": "Plain", "type": "custom", "lastVersionId": "1.21.1", "lastUsed": "2024-01-01T00:00:00Z"},
                "b": {"name": "Fabulous", "type": "custom", "lastVersionId": "fabric-loader-0.16.9-1.21.1", "lastUsed": "2025-01-01T00:00:00Z"},
                "c": {"name": "Forged", "type": "custom", "lastVersionId": "1.20.1-forge-47.2.0", "lastUsed": "2025-02-01T00:00:00Z", "gameDir": "forged"},
                "d": {"name": "Unknown", "type": "custom", "lastVersionId": "mystery", "gameDir": "mystery"}}}"#,
        );
        write(&root, "options.txt", "x");
        write(&root, "mods/a.jar", "a");
        write(&root, "forged/mods/f.jar", "f");
        write(&root, "forged/saves/w/level.dat", "w");
        let launcher = Launcher::with_client(
            LauncherConfig::new(dir.path().join("ferrite")),
            Client::new(Arc::new(MemoryTransport::new())),
        );
        (dir, launcher, root)
    }

    #[test]
    fn what_is_offered() {
        let (_dir, launcher, root) = official();
        let source = look_in(&launcher, &root).unwrap();
        let shown: Vec<(&str, bool, usize)> = source
            .offers
            .iter()
            .map(|o| (o.instance.name.as_str(), o.suggested, o.shared_with))
            .collect();
        assert_eq!(
            shown,
            [
                ("Forged", false, 0),
                ("Fabulous", true, 1),
                ("Plain", false, 1),
                ("Unknown", false, 0),
            ]
        );
        assert_eq!(
            source.offers[0].obstacle,
            Some(Obstacle::Loader {
                name: "Forge 47.2.0".into(),
                is_quilt: false
            })
        );
        assert_eq!(source.offers[3].obstacle, Some(Obstacle::NoVersion));
        let plain: Vec<bool> = source.offers.iter().map(Offer::is_plain).collect();
        assert_eq!(plain, [false, true, true, false]);
        assert_eq!(
            versions_text(&source.offers[1].instance),
            "Minecraft 1.21.1, Fabric 0.16.9"
        );
    }

    #[test]
    fn what_is_said_before() {
        let (_dir, launcher, root) = official();
        let source = look_in(&launcher, &root).unwrap();
        let plan = |i: usize| {
            let instance = &source.offers[i].instance;
            let choice = MigrateChoice::for_instance(instance);
            launcher
                .plan_migration(instance, &choice, &CancelToken::new())
                .unwrap()
        };
        let forged = plan(0);
        assert!(warnings(&forged)[0].starts_with("Without Forge, the mods"));
        let fabulous = plan(1);
        assert!(warnings(&fabulous).is_empty());
        assert_eq!(
            not_copied_text(&fabulous),
            [
                "Other profiles: forged",
                "Logs, caches and the launcher's own files: launcher_profiles.json",
            ]
        );
        assert!(warnings(&plan(2))[0].starts_with("It has no mod loader"));
    }

    #[test]
    fn several_in_one_go() {
        let (_dir, launcher, root) = official();
        let source = look_in(&launcher, &root).unwrap();
        let item = |i: usize| {
            let instance = source.offers[i].instance.clone();
            let choice = MigrateChoice::for_instance(&instance);
            (instance, choice)
        };
        let mut wrong = item(0);
        wrong.1.mods = ModsChoice::Keep;
        let mut worlds = item(0);
        worlds.1.parts = [Part::Worlds].into();
        let events = std::sync::Mutex::new(Vec::new());
        let all = run(&launcher, &[wrong, worlds], &CancelToken::new(), &|e| {
            events.lock().unwrap().push(e)
        });
        assert_eq!(all.len(), 2);
        assert!(all[0].result.is_err());
        let done = all[1].result.as_ref().unwrap();
        assert_eq!(done.migrated.files, 1);
        let mut progress = JobProgress::default();
        for e in events.lock().unwrap().iter() {
            apply(&mut progress, e);
        }
        assert_eq!(progress.stage, "Looking up the mods of Forged (2 of 2)");
        let source = look_in(&launcher, &root).unwrap();
        assert_eq!(source.offers[0].already.as_deref(), Some("Forged"));

        let cancel = CancelToken::new();
        cancel.cancel();
        let all = run(&launcher, &[item(0), item(1)], &cancel, &|_| {});
        assert_eq!(all.len(), 1);
        assert!(is_cancelled(all[0].result.as_ref().unwrap_err()));
    }
}
