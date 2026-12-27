//! The commits of a profile's histories, and going back to one.
//!
//! [`Launcher::history_log`] lists commits with what each changed, and
//! [`Launcher::plan_going_back`] says what going back to one would do.
//! [`Launcher::go_back`] does it, for the [`HistoryPart`]s that were
//! chosen: a world, for example, can go back while the mods stay, and the
//! other way round.
//!
//! Nothing is lost by it. How things are is committed first, and the
//! result is one more commit, so going back to the commit before takes it
//! back, and commits that were pushed are never rewritten. Worlds made
//! since then stay, and so does every file that the history leaves out.
//!
//! Some files are about the profile or the history itself and always stay
//! as they are ([`stays`]). The Minecraft version and the mod loader, which
//! are in the profile and not in its game directory, go back together with
//! the mods, which would not run without them.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::fs;
use std::path::Path;

use ferrite_git::{Change, CommitInfo, LogEntry, Repo, Way};
use ferrite_mods::model::ModManifest;
use ferrite_mods::switch::off_name;
use ferrite_packs::model::{PackKind, PackManifest};
use ferrite_profile::{LoaderSetting, Profile, play_time};
use ferrite_worlds::{LevelData, SAVES_DIR};

use crate::history::{HistoryKind, PROFILE_SNAPSHOT_FILE, SETTING_SNAPSHOT_FILE, chain};
use crate::{Launcher, LauncherError};

/// Directories that hold settings of mods, in a game or server directory.
const SETTINGS_DIRS: [&str; 4] = ["config", "defaultconfigs", "kubejs", "scripts"];
const LEVEL_FILE: &str = "level.dat";

/// A part of a history that can go back by itself.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum HistoryPart {
    /// The mods with their record, and with the Minecraft version and the
    /// loader they ran in.
    Mods,
    /// Resource packs and shader packs with their record.
    Packs,
    /// The game's options and the settings of mods.
    Settings,
    /// The world in this folder.
    World(String),
    /// Everything else: screenshots, maps, the server list and so on.
    Other,
    /// The profile's own settings, of which the history has a copy. They
    /// never go back, except the version together with the mods.
    Profile,
}

impl HistoryPart {
    /// Whether it goes back unless somebody says otherwise. What was played
    /// since then is worth more than a complete way back.
    pub fn goes_by_default(&self) -> bool {
        matches!(self, Self::Mods | Self::Packs | Self::Settings)
    }
}

/// A commit in a list.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HistoryCommit {
    pub commit: CommitInfo,
    /// The parts it changed, and how many files of each.
    pub parts: Vec<(HistoryPart, usize)>,
    changes: Vec<Change>,
}

/// One mod, pack or file. A side is `None` where it does not exist, and
/// empty when it exists and no version is known. A mod that was only
/// switched is `on` on one side and `off` on the other.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ItemChange {
    pub name: String,
    /// Address of the icon of its project, if it is recorded.
    pub icon_url: Option<String>,
    pub from: Option<String>,
    pub to: Option<String>,
}

/// What changes in one part.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PartChange {
    pub part: HistoryPart,
    pub files: usize,
    /// The mods, packs or files; none for a world.
    pub items: Vec<ItemChange>,
    /// For a world, before and after.
    pub world: Option<WorldChange>,
    /// Files that stay as they are because the history leaves them out now.
    /// A world with such files cannot go back at all.
    pub left_out: Vec<String>,
}

impl PartChange {
    pub fn can_go(&self) -> bool {
        !matches!(self.part, HistoryPart::World(_)) || self.left_out.is_empty()
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WorldChange {
    /// Its name in the game, or its folder.
    pub name: String,
    pub existed: bool,
    pub exists: bool,
    /// When it was played last, before and after, in unix seconds.
    pub played_before: Option<u64>,
    pub played_after: Option<u64>,
}

/// The Minecraft version and loader that go back with the mods.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VersionChange {
    /// `1.21.1, Fabric 0.16.10`
    pub from: String,
    pub to: String,
    version: String,
    loader: Option<LoaderSetting>,
}

/// What going back to a commit does.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GoingBack {
    pub commit: CommitInfo,
    /// The parts that differ from then.
    pub parts: Vec<PartChange>,
    /// Goes with [`HistoryPart::Mods`].
    pub version: Option<VersionChange>,
    /// Names of the worlds that did not exist then. They stay.
    pub worlds_since: Vec<String>,
    /// Worlds played since then, folder and name. Older mods or an older
    /// Minecraft may not know everything in them.
    pub played_since: Vec<(String, String)>,
}

/// What [`Launcher::go_back`] did.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WentBack {
    /// The commit that holds how it was before.
    pub before: CommitInfo,
    /// The commit that holds how it is now.
    pub after: Option<CommitInfo>,
    /// How many files changed.
    pub files: usize,
    /// Files that stayed because the history leaves them out.
    pub left_out: Vec<String>,
    /// It is done, but could not be committed.
    pub not_committed: Option<String>,
}

/// Whether everything in `top`, a file or folder at the top of the
/// directory, stays whatever goes back: Ferrite's own files besides those of
/// [`own_file`], and what says how the history is kept.
fn stays(kind: HistoryKind, top: &str) -> bool {
    let always = [ferrite_paths::NOTES_DIR, ".gitignore", ".gitattributes"];
    always.contains(&top)
        || kind == HistoryKind::Server
            // The install puts these in, for the mods the profile has.
            && (["mods", "eula.txt"].contains(&top) || top.ends_with(".jar"))
}

/// The part that a file of Ferrite's own belongs to: a record goes back
/// together with what it is about.
fn own_file(kind: HistoryKind, path: &str) -> Option<HistoryPart> {
    match (kind, path) {
        (_, PROFILE_SNAPSHOT_FILE | SETTING_SNAPSHOT_FILE) => Some(HistoryPart::Profile),
        (
            HistoryKind::Game,
            ferrite_mods::MANIFEST_FILE | crate::MODPACK_RECORD_FILE | crate::ADDED_MODPACKS_FILE,
        ) => Some(HistoryPart::Mods),
        (HistoryKind::Game, ferrite_packs::MANIFEST_FILE) => Some(HistoryPart::Packs),
        (HistoryKind::Game, ferrite_mods::overrides::STATE_FILE) => Some(HistoryPart::Settings),
        _ => None,
    }
}

/// The part that `path` belongs to; `None` when it always stays. `worlds`
/// are the worlds of a server directory.
fn part_of(kind: HistoryKind, path: &str, worlds: &BTreeSet<String>) -> Option<HistoryPart> {
    if let Some(part) = own_file(kind, path) {
        return Some(part);
    }
    let (top, rest) = match path.split_once('/') {
        Some((top, rest)) => (top, Some(rest)),
        None => (path, None),
    };
    if stays(kind, top) {
        return None;
    }
    let is_file = rest.is_none();
    let settings = if is_file {
        match kind {
            HistoryKind::Game => top.starts_with("options") && top.ends_with(".txt"),
            HistoryKind::Server => [".properties", ".json", ".yml"]
                .iter()
                .any(|e| top.ends_with(e)),
        }
    } else {
        SETTINGS_DIRS.contains(&top)
    };
    Some(match kind {
        _ if settings => HistoryPart::Settings,
        HistoryKind::Server => match worlds.contains(top) {
            true => HistoryPart::World(top.to_owned()),
            false => HistoryPart::Other,
        },
        HistoryKind::Game => match (top, rest) {
            ("mods", Some(_)) => HistoryPart::Mods,
            (dir, Some(_)) if PackKind::ALL.iter().any(|k| k.folder() == dir) => HistoryPart::Packs,
            (SAVES_DIR, Some(rest)) => match rest.split_once('/') {
                // A name that is not Unicode cannot be named to go back.
                Some((world, _)) if !world.contains('\u{fffd}') => {
                    HistoryPart::World(world.to_owned())
                }
                _ => HistoryPart::Other,
            },
            _ => HistoryPart::Other,
        },
    })
}

/// The worlds of a server that `paths` are about.
fn worlds_in<'a>(paths: impl Iterator<Item = &'a Change>) -> impl Iterator<Item = String> {
    paths.filter_map(|c| {
        let path = c.path.text();
        let (dir, file) = path.split_once('/')?;
        (file == LEVEL_FILE).then(|| dir.to_owned())
    })
}

/// One side of a comparison.
#[derive(Clone, Copy)]
enum State<'a> {
    /// The files as they are.
    Now,
    Commit(&'a str),
    /// Before the first commit.
    Nothing,
}

impl State<'_> {
    /// What a file holds. Records are small; nobody asks for others.
    fn read(self, repo: &Repo, path: &str) -> Option<Vec<u8>> {
        match self {
            State::Now => {
                let place = repo.work_tree().join(path);
                let is_file = fs::symlink_metadata(&place).is_ok_and(|m| m.is_file());
                is_file.then(|| fs::read(place).ok()).flatten()
            }
            State::Commit(id) => repo.file_at(id, path).ok().flatten(),
            State::Nothing => None,
        }
    }

    fn json<T: serde::de::DeserializeOwned + Default>(self, repo: &Repo, path: &str) -> T {
        self.read(repo, path)
            .and_then(|b| serde_json::from_slice(&b).ok())
            .unwrap_or_default()
    }
}

/// Something with a version in a record: its key, title, version id and
/// number, and the path of its file.
struct Recorded {
    key: (String, String),
    title: String,
    icon_url: Option<String>,
    version: (String, String),
    path: String,
}

fn recorded(repo: &Repo, state: State, part: &HistoryPart) -> Vec<Recorded> {
    if *part == HistoryPart::Mods {
        let manifest: ModManifest = state.json(repo, ferrite_mods::MANIFEST_FILE);
        let mods = manifest.mods.into_iter();
        mods.map(|m| Recorded {
            key: (m.source.to_string(), m.project_id),
            title: m.title,
            icon_url: m.icon_url,
            version: (m.version_id, m.version_number),
            path: format!("mods/{}", m.file_name),
        })
        .collect()
    } else {
        let manifest: PackManifest = state.json(repo, ferrite_packs::MANIFEST_FILE);
        let packs = manifest.packs.into_iter();
        packs
            .map(|p| Recorded {
                key: (p.source.to_string(), p.project_id),
                title: p.title,
                icon_url: p.icon_url,
                version: (p.version_id, p.version_number),
                path: format!("{}/{}", p.kind.folder(), p.file_name),
            })
            .collect()
    }
}

/// The mods or packs that `changes` are about. Those that no record names
/// are called like their files.
fn items(
    repo: &Repo,
    part: &HistoryPart,
    changes: &[Change],
    old: State,
    new: State,
) -> Vec<ItemChange> {
    let mut covered: HashSet<String> = HashSet::new();
    let mut out: Vec<ItemChange> = Vec::new();
    if matches!(part, HistoryPart::Mods | HistoryPart::Packs) {
        let records = [ferrite_mods::MANIFEST_FILE, ferrite_packs::MANIFEST_FILE];
        covered.extend(records.map(str::to_owned));
        let packs = [crate::MODPACK_RECORD_FILE, crate::ADDED_MODPACKS_FILE];
        covered.extend(packs.map(str::to_owned));
        type Sides = (Option<Recorded>, Option<Recorded>);
        let mut both: BTreeMap<(String, String), Sides> = BTreeMap::new();
        for r in recorded(repo, old, part) {
            let key = r.key.clone();
            both.entry(key).or_default().0 = Some(r);
        }
        for r in recorded(repo, new, part) {
            let key = r.key.clone();
            both.entry(key).or_default().1 = Some(r);
        }
        for (before, after) in both.into_values() {
            let id = |r: &Option<Recorded>| r.as_ref().map(|r| r.version.0.clone());
            if id(&before) == id(&after) {
                continue;
            }
            let number = |r: &Option<Recorded>| r.as_ref().map(|r| r.version.1.clone());
            let (from, to) = (number(&before), number(&after));
            let sides = [after, before];
            for r in sides.iter().flatten() {
                covered.insert(off_name(&r.path));
                covered.insert(r.path.clone());
            }
            let icon_url = sides.iter().flatten().find_map(|r| r.icon_url.clone());
            let title = sides.into_iter().flatten().next().map(|r| r.title);
            out.push(ItemChange {
                name: title.unwrap_or_default(),
                icon_url,
                from,
                to,
            });
        }
    }
    if *part == HistoryPart::Mods {
        out.extend(switched(repo, changes, new, &mut covered));
    }
    for c in changes {
        let path = c.path.text();
        if covered.contains(path.as_ref()) {
            continue;
        }
        let name = match part {
            HistoryPart::Mods => path.strip_prefix("mods/").unwrap_or(&path),
            _ => &path,
        };
        out.push(ItemChange {
            name: name.to_owned(),
            icon_url: None,
            from: c.old.is_some().then(String::new),
            to: c.new.is_some().then(String::new),
        });
    }
    out.sort_by_cached_key(|i| i.name.to_lowercase());
    out
}

/// The mods that were only switched off or on: the jar has the other name
/// then. Their files are added to `covered`.
fn switched(
    repo: &Repo,
    changes: &[Change],
    state: State,
    covered: &mut HashSet<String>,
) -> Vec<ItemChange> {
    let paths = |side: fn(&Change) -> bool| -> HashSet<String> {
        let some = changes.iter().filter(|c| side(c));
        some.map(|c| c.path.text().into_owned()).collect()
    };
    let gone = paths(|c| c.old.is_some() && c.new.is_none());
    let came = paths(|c| c.old.is_none() && c.new.is_some());
    let known: HashMap<String, Recorded> = recorded(repo, state, &HistoryPart::Mods)
        .into_iter()
        .map(|r| (r.path.clone(), r))
        .collect();
    let mut out = Vec::new();
    for (jars, others, from, to) in [(&gone, &came, "on", "off"), (&came, &gone, "off", "on")] {
        for jar in jars {
            let off = off_name(jar);
            if covered.contains(jar) || !others.contains(&off) {
                continue;
            }
            let file = jar.strip_prefix("mods/").unwrap_or(jar);
            let known = known.get(jar);
            out.push(ItemChange {
                name: known.map_or(file, |r| r.title.as_str()).to_owned(),
                icon_url: known.and_then(|r| r.icon_url.clone()),
                from: Some(from.to_owned()),
                to: Some(to.to_owned()),
            });
            covered.extend([jar.clone(), off]);
        }
    }
    out
}

fn world_dir(kind: HistoryKind, folder: &str) -> String {
    match kind {
        HistoryKind::Game => format!("{SAVES_DIR}/{folder}"),
        HistoryKind::Server => folder.to_owned(),
    }
}

/// The files of a world that the history leaves out although they belong to
/// the state of the world: then it is not known how it was, and how it is
/// would not be kept. Mods keep other things there that are often left out
/// for their size.
fn left_out_of_world(
    repo: &Repo,
    kind: HistoryKind,
    folder: &str,
) -> Result<Vec<String>, LauncherError> {
    let files = repo.left_out(&world_dir(kind, folder))?.into_iter();
    Ok(files
        .map(|p| p.text().into_owned())
        .filter(|p| {
            [".dat", ".mca", ".mcc", ".mcr"]
                .iter()
                .any(|e| p.ends_with(e))
        })
        .collect())
}

fn world_change(
    repo: &Repo,
    kind: HistoryKind,
    folder: &str,
    changes: &[Change],
    old: State,
    new: State,
) -> WorldChange {
    let path = format!("{}/{LEVEL_FILE}", world_dir(kind, folder));
    let level = |s: State| s.read(repo, &path);
    let (before, after) = (level(old), level(new));
    let data = |b: &Option<Vec<u8>>| -> Option<LevelData> {
        b.as_deref().and_then(ferrite_worlds::read_level_data)
    };
    let (told, tells) = (data(&before), data(&after));
    let name = [&told, &tells]
        .into_iter()
        .flatten()
        .find_map(|l| l.name.clone())
        // All servers' worlds have the same name in them.
        .filter(|_| kind == HistoryKind::Game);
    WorldChange {
        name: name.unwrap_or_else(|| folder.to_owned()),
        existed: before.is_some() || changes.iter().any(|c| c.old.is_some()),
        exists: after.is_some() || changes.iter().any(|c| c.new.is_some()),
        played_before: told.and_then(|l| l.last_played),
        played_after: tells.and_then(|l| l.last_played),
    }
}

/// Sort `changes` into parts and tell what each is about.
fn describe(
    repo: &Repo,
    kind: HistoryKind,
    parts: BTreeMap<HistoryPart, Vec<Change>>,
    old: State,
    new: State,
) -> Vec<PartChange> {
    parts
        .into_iter()
        .map(|(part, changes)| {
            let world = match &part {
                HistoryPart::World(folder) => {
                    Some(world_change(repo, kind, folder, &changes, old, new))
                }
                _ => None,
            };
            let items = match &part {
                HistoryPart::World(_) | HistoryPart::Profile => Vec::new(),
                part => items(repo, part, &changes, old, new),
            };
            PartChange {
                part,
                files: changes.len(),
                items,
                world,
                left_out: Vec::new(),
            }
        })
        .collect()
}

fn into_parts(
    kind: HistoryKind,
    worlds: &BTreeSet<String>,
    changes: Vec<Change>,
) -> BTreeMap<HistoryPart, Vec<Change>> {
    let mut parts: BTreeMap<HistoryPart, Vec<Change>> = BTreeMap::new();
    for c in changes {
        if let Some(part) = part_of(kind, &c.path.text(), worlds) {
            parts.entry(part).or_default().push(c);
        }
    }
    parts
}

/// A commit for a list. `on_disk` are the worlds of a server.
fn listed(kind: HistoryKind, on_disk: &BTreeSet<String>, entry: LogEntry) -> HistoryCommit {
    let LogEntry { commit, changes } = entry;
    let mut worlds = on_disk.clone();
    worlds.extend(worlds_in(changes.iter()));
    let parts = into_parts(kind, &worlds, changes.clone());
    HistoryCommit {
        commit,
        parts: parts.into_iter().map(|(p, c)| (p, c.len())).collect(),
        changes,
    }
}

/// The folders in `dir` that hold a world.
fn worlds_on_disk(dir: &Path) -> BTreeSet<String> {
    let entries = fs::read_dir(dir).into_iter().flatten().flatten();
    entries
        .filter(|e| e.path().join(LEVEL_FILE).is_file())
        .filter_map(|e| e.file_name().into_string().ok())
        .collect()
}

impl Launcher {
    /// Up to `count` commits of the history `kind`, the newest first,
    /// after leaving out the newest `skip`.
    pub fn history_log(
        &self,
        profile: &Profile,
        kind: HistoryKind,
        skip: usize,
        count: usize,
    ) -> Result<Vec<HistoryCommit>, LauncherError> {
        let repo = self.history_repo(profile, kind);
        let on_disk = self.server_worlds(&repo, kind);
        let entries = repo.log("HEAD", skip, count)?.into_iter();
        Ok(entries.map(|e| listed(kind, &on_disk, e)).collect())
    }

    /// The commit `key` (a hash, or the start of one) of the history
    /// `kind`, as [`Launcher::history_log`] lists it.
    pub fn find_in_history(
        &self,
        profile: &Profile,
        kind: HistoryKind,
        key: &str,
    ) -> Result<HistoryCommit, LauncherError> {
        let repo = self.history_repo(profile, kind);
        let commit = find_commit(&repo, key)?;
        let entry = repo.log(&commit.hash, 0, 1)?.into_iter().next();
        entry
            .map(|e| listed(kind, &self.server_worlds(&repo, kind), e))
            .ok_or_else(|| LauncherError::NoCommit(key.to_owned()))
    }

    /// What `commit` changed, by name.
    pub fn commit_changes(
        &self,
        profile: &Profile,
        kind: HistoryKind,
        commit: &HistoryCommit,
    ) -> Result<Vec<PartChange>, LauncherError> {
        let repo = self.history_repo(profile, kind);
        let before = repo.find_commit(&format!("{}^", commit.commit.hash))?;
        let old = match &before {
            Some(c) => State::Commit(&c.hash),
            None => State::Nothing,
        };
        let mut worlds = self.server_worlds(&repo, kind);
        worlds.extend(worlds_in(commit.changes.iter()));
        let parts = into_parts(kind, &worlds, commit.changes.clone());
        let new = State::Commit(&commit.commit.hash);
        Ok(describe(&repo, kind, parts, old, new))
    }

    /// What going back to the commit `key` (a hash, or the start of one)
    /// would do to the directory of the history `kind`. Changes nothing.
    pub fn plan_going_back(
        &self,
        profile: &Profile,
        kind: HistoryKind,
        key: &str,
    ) -> Result<GoingBack, LauncherError> {
        let repo = self.history_repo(profile, kind);
        let commit = find_commit(&repo, key)?;
        let Way { changes, blocked } = repo.way_back(&commit.hash)?;
        let worlds = self.known_worlds(&repo, kind, &changes, &commit);
        let mut by_part = into_parts(kind, &worlds, changes);
        by_part.remove(&HistoryPart::Profile);
        let version = match kind {
            HistoryKind::Game => version_change(&repo, profile, &commit),
            HistoryKind::Server => None,
        };
        if version.is_some() {
            by_part.entry(HistoryPart::Mods).or_default();
        }
        for path in &blocked {
            if let Some(part) = part_of(kind, &path.text(), &worlds) {
                by_part.entry(part).or_default();
            }
        }
        let then = State::Commit(&commit.hash);
        let mut parts = describe(&repo, kind, by_part, State::Now, then);
        for p in &mut parts {
            if let HistoryPart::World(folder) = &p.part {
                p.left_out = left_out_of_world(&repo, kind, folder)?;
            } else {
                let paths = blocked.iter().map(|b| b.text().into_owned());
                p.left_out = paths
                    .filter(|path| part_of(kind, path, &worlds).as_ref() == Some(&p.part))
                    .collect();
            }
        }
        let made_since = |p: &PartChange| p.world.as_ref().is_some_and(|w| !w.exists);
        let (since, parts): (Vec<_>, Vec<_>) = parts.into_iter().partition(made_since);
        let played_since = match kind {
            HistoryKind::Game => ferrite_worlds::list(repo.work_tree())
                .unwrap_or_default()
                .into_iter()
                .filter(|w| w.last_played.is_some_and(|t| t >= commit.time))
                .map(|w| (w.folder, w.name))
                .collect(),
            HistoryKind::Server => Vec::new(),
        };
        Ok(GoingBack {
            commit,
            parts,
            version,
            worlds_since: since
                .into_iter()
                .filter_map(|p| p.world.map(|w| w.name))
                .collect(),
            played_since,
        })
    }

    /// Put the chosen `parts` of the history `kind` back as they were in
    /// the commit `key`. How everything is now is committed before, and
    /// the result after. Fails before it changes anything while the game or
    /// the server runs.
    pub fn go_back(
        &self,
        profile: &Profile,
        kind: HistoryKind,
        key: &str,
        parts: &[HistoryPart],
    ) -> Result<WentBack, LauncherError> {
        // It may have been changed since it was shown.
        let profile = &self.profiles().get(&profile.id)?;
        let repo = self.history_repo(profile, kind);
        let commit = find_commit(&repo, key)?;
        self.check_not_running(profile, &repo, kind)?;

        let short = commit.short_hash();
        let message = format!("Before going back to {short} ({})", commit.date);
        let before = match self.commit_history_of(profile, kind, &message)? {
            Some(c) => c,
            None => repo
                .head()?
                .ok_or_else(|| LauncherError::NoCommit(key.to_owned()))?,
        };

        let Way { changes, blocked } = repo.changes_to(&commit.hash)?;
        let worlds = self.known_worlds(&repo, kind, &changes, &commit);
        for part in parts {
            if let HistoryPart::World(folder) = part {
                if !left_out_of_world(&repo, kind, folder)?.is_empty() {
                    return Err(LauncherError::WorldLeftOut(folder.clone()));
                }
            }
        }
        let paths = blocked.iter().map(|b| b.text().into_owned());
        let left_out: Vec<String> = paths
            .filter(|path| part_of(kind, path, &worlds).is_some_and(|p| parts.contains(&p)))
            .collect();
        let mut chosen = into_parts(kind, &worlds, changes);
        chosen.retain(|part, changes| {
            let made_since = matches!(part, HistoryPart::World(folder)
                if !world_change(&repo, kind, folder, changes, State::Now, State::Commit(&commit.hash)).exists);
            *part != HistoryPart::Profile && parts.contains(part) && !made_since
        });
        let version = match kind {
            HistoryKind::Game if parts.contains(&HistoryPart::Mods) => {
                version_change(&repo, profile, &commit)
            }
            _ => None,
        };
        let names: Vec<String> = part_names(&chosen, version.is_some());
        let changes: Vec<Change> = chosen.into_values().flatten().collect();
        if changes.is_empty() && version.is_none() {
            return Err(LauncherError::NothingToGoBack);
        }

        // The profile first: when the files fail, it is easily put back.
        let mut now = profile.clone();
        if let Some(v) = &version {
            now.version = v.version.clone();
            now.loader = v.loader.clone();
            self.profiles().save(&now)?;
        }
        if let Err(e) = repo.put_back(&changes) {
            if version.is_some() {
                self.profiles().save(profile)?;
            }
            return Err(e.into());
        }
        if kind == HistoryKind::Game && parts.contains(&HistoryPart::Mods) {
            if let Ok(mods) = self.mods(&now) {
                // At worst it offers to undo an update that is no more.
                let _ = mods.mods_put_back();
            }
        }
        let message = format!("Go back to {short} ({}): {}", commit.date, names.join(", "));
        let (after, not_committed) = match self.commit_history_of(&now, kind, &message) {
            Ok(c) => (c, None),
            Err(e) => (None, Some(chain(&e))),
        };
        Ok(WentBack {
            before,
            after,
            files: changes.len(),
            left_out,
            not_committed,
        })
    }

    /// The worlds in a server directory; the game's are known by their
    /// place.
    fn server_worlds(&self, repo: &Repo, kind: HistoryKind) -> BTreeSet<String> {
        match kind {
            HistoryKind::Game => BTreeSet::new(),
            HistoryKind::Server => worlds_on_disk(repo.work_tree()),
        }
    }

    /// The same with those that `changes` are about, and those of `commit`.
    fn known_worlds(
        &self,
        repo: &Repo,
        kind: HistoryKind,
        changes: &[Change],
        commit: &CommitInfo,
    ) -> BTreeSet<String> {
        let mut worlds = self.server_worlds(repo, kind);
        if kind == HistoryKind::Server {
            worlds.extend(worlds_in(changes.iter()));
            // Its level.dat may be in both, or be left out now.
            let tops: BTreeSet<String> = changes
                .iter()
                .filter_map(|c| Some(c.path.text().split_once('/')?.0.to_owned()))
                .collect();
            worlds.extend(tops.into_iter().filter(|top| {
                let path = format!("{top}/{LEVEL_FILE}");
                matches!(repo.file_at(&commit.hash, &path), Ok(Some(_)))
            }));
        }
        worlds
    }

    fn check_not_running(
        &self,
        profile: &Profile,
        repo: &Repo,
        kind: HistoryKind,
    ) -> Result<(), LauncherError> {
        let worlds = match kind {
            HistoryKind::Game => repo.work_tree().join(SAVES_DIR),
            HistoryKind::Server => repo.work_tree().to_path_buf(),
        };
        let open = worlds_on_disk(&worlds)
            .iter()
            .any(|w| ferrite_worlds::is_open(&worlds.join(w)));
        match kind {
            HistoryKind::Game if open || play_time::is_running(&self.layout, &profile.id) => {
                Err(LauncherError::GameRunning(profile.name.clone()))
            }
            HistoryKind::Server if open => Err(LauncherError::ServerRunning(profile.name.clone())),
            _ => Ok(()),
        }
    }
}

fn find_commit(repo: &Repo, key: &str) -> Result<CommitInfo, LauncherError> {
    repo.find_commit(key)?
        .ok_or_else(|| LauncherError::NoCommit(key.to_owned()))
}

/// The version and loader of `commit`, when the profile has others now.
/// They are in the copy of its settings, which a history that began
/// otherwise may not have.
fn version_change(repo: &Repo, profile: &Profile, commit: &CommitInfo) -> Option<VersionChange> {
    let bytes = State::Commit(&commit.hash).read(repo, PROFILE_SNAPSHOT_FILE)?;
    let then: Profile = serde_json::from_slice(&bytes).ok()?;
    then.validate().ok()?;
    if (&then.version, &then.loader) == (&profile.version, &profile.loader) {
        return None;
    }
    let label = |p: &Profile| format!("{}, {}", p.version, p.loader_label());
    Some(VersionChange {
        from: label(profile),
        to: label(&then),
        version: then.version,
        loader: then.loader,
    })
}

/// The parts for a commit message.
fn part_names(parts: &BTreeMap<HistoryPart, Vec<Change>>, version: bool) -> Vec<String> {
    let mut names: Vec<String> = parts
        .keys()
        .map(|p| match p {
            HistoryPart::Mods => "mods".to_owned(),
            HistoryPart::Packs => "packs".to_owned(),
            HistoryPart::Settings => "settings".to_owned(),
            HistoryPart::World(folder) => format!("world {folder}"),
            HistoryPart::Other | HistoryPart::Profile => "other files".to_owned(),
        })
        .collect();
    if version {
        names.insert(0, "version".to_owned());
    }
    names
}

#[cfg(test)]
mod tests;
