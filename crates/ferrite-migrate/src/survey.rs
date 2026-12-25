//! What there is to copy of an instance, and what stays behind.
//!
//! Nothing is left out without a word: whatever is not copied is in
//! [`Survey::left_out`], with the reason.

use std::collections::{BTreeMap, HashSet};
use std::fs::{self, Metadata};
use std::io;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

use ferrite_net::download::CancelToken;
use ferrite_paths::NOTES_DIR;

use crate::launchers::{Instance, Kind};

/// Folders inside folders, at most. Deeper ones come from links that lead
/// round in a way that was not noticed.
const MAX_DEPTH: usize = 64;

/// What people decide on as one thing.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Part {
    /// Singleplayer worlds and their backups.
    Worlds,
    /// Mods and their settings.
    Mods,
    /// Resource packs, shaders and data packs.
    Packs,
    /// The game's options, and the list of servers.
    Settings,
    Screenshots,
    /// What else is in the folder, such as maps and schematics of mods.
    Other,
}

impl Part {
    pub const ALL: [Part; 6] = [
        Part::Worlds,
        Part::Mods,
        Part::Packs,
        Part::Settings,
        Part::Screenshots,
        Part::Other,
    ];

    /// The key used on the command line.
    pub fn key(self) -> &'static str {
        match self {
            Part::Worlds => "worlds",
            Part::Mods => "mods",
            Part::Packs => "packs",
            Part::Settings => "settings",
            Part::Screenshots => "screenshots",
            Part::Other => "other",
        }
    }

    /// The part that something at the top of a game directory belongs to.
    /// `name` is in lower case.
    pub fn of(name: &str) -> Part {
        match name {
            "saves" | "backups" => Part::Worlds,
            "mods" | "coremods" | "disabledmods" | "config" | "defaultconfigs" | "kubejs"
            | "scripts" => Part::Mods,
            "resourcepacks" | "texturepacks" | "shaderpacks" | "datapacks" => Part::Packs,
            "options.txt"
            | "optionsof.txt"
            | "optionsshaders.txt"
            | "servers.dat"
            | "servers.dat_old"
            | "hotbar.nbt"
            | "command_history.txt" => Part::Settings,
            "screenshots" => Part::Screenshots,
            _ => Part::Other,
        }
    }
}

impl std::str::FromStr for Part {
    type Err = String;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        Part::ALL
            .into_iter()
            .find(|p| p.key().eq_ignore_ascii_case(s))
            .ok_or_else(|| {
                let keys = Part::ALL.map(Part::key).join(", ");
                format!("unknown part {s:?} (expected some of {keys})")
            })
    }
}

/// Why something is not copied.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Reason {
    /// Logs, crash reports and what the game or a loader makes anew.
    MadeAnew,
    /// The other launcher's own files.
    Launchers,
    /// Accounts and sign-ins.
    Accounts,
    /// The game directory of another instance.
    AnotherInstance,
    /// A link to outside of the launcher's folders.
    Link(PathBuf),
    /// A link to nowhere, or to a folder around it.
    BrokenLink,
    /// Neither a file nor a folder.
    Special,
    /// Something else has its place, as when a mod is there both switched
    /// on and off.
    Twice,
    /// A modpack names it, and the other launcher has not downloaded it.
    NotDownloaded,
    /// It cannot be read.
    Unreadable(String),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LeftOut {
    /// In the game directory.
    pub path: PathBuf,
    pub part: Part,
    pub reason: Reason,
}

/// A file or a folder to copy.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Entry {
    pub part: Part,
    /// Where it is.
    pub from: PathBuf,
    /// Its place in the new game directory.
    pub to: PathBuf,
    pub is_dir: bool,
    pub size: u64,
    pub modified: Option<SystemTime>,
}

/// How much there is of a part.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Amount {
    pub files: u64,
    pub bytes: u64,
}

/// What is in an instance's game directory.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Survey {
    /// Folders come before what is in them.
    pub entries: Vec<Entry>,
    pub left_out: Vec<LeftOut>,
    /// Folders in `saves` whose world is open in a game now.
    pub open_worlds: Vec<String>,
}

impl Survey {
    pub fn amounts(&self) -> BTreeMap<Part, Amount> {
        let mut out: BTreeMap<Part, Amount> = BTreeMap::new();
        for e in self.entries.iter().filter(|e| !e.is_dir) {
            let amount = out.entry(e.part).or_default();
            amount.files += 1;
            amount.bytes += e.size;
        }
        out
    }

    /// Whether it leaves out something because a link leads elsewhere.
    pub fn has_links(&self) -> bool {
        self.left_out
            .iter()
            .any(|l| matches!(l.reason, Reason::Link(_)))
    }
}

#[derive(Debug, Default)]
pub struct Options {
    /// Copy what links to outside of the launcher's folders lead to.
    pub follow_links: bool,
    /// Folders that are never copied, such as Ferrite's own.
    pub never: Vec<PathBuf>,
}

/// Look through the game directory of `instance`. One that does not exist
/// has nothing in it.
pub fn survey(instance: &Instance, options: &Options, cancel: &CancelToken) -> io::Result<Survey> {
    let root = match fs::canonicalize(&instance.game_dir) {
        Ok(r) => r,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(Survey::default()),
        Err(e) => return Err(e),
    };
    let real = |paths: &[PathBuf]| -> Vec<PathBuf> {
        paths
            .iter()
            .filter_map(|p| fs::canonicalize(p).ok())
            .collect()
    };
    let mut walk = Walk {
        kind: instance.kind,
        // A home or a whole disk as "own" would make nothing outside.
        own: real(&instance.own)
            .into_iter()
            .filter(|p| p.components().count() > 2)
            .chain([root.clone()])
            .collect(),
        others: real(&instance.others),
        never: real(&options.never),
        follow_links: options.follow_links,
        cancel,
        around: vec![root.clone()],
        targets: HashSet::new(),
        mods_elsewhere: instance.mods_dir.is_some(),
        out: Survey::default(),
    };
    walk.folder(&root, Path::new(""), Part::Other, 0)?;
    if let Some(dir) = &instance.mods_dir {
        walk.entry(&fs::canonicalize(dir)?, Path::new("mods"), Part::Mods, 0)?;
    }
    walk.out.open_worlds = open_worlds(&root);
    Ok(walk.out)
}

/// The folders in `saves` of worlds that a game has open.
pub fn open_worlds(game_dir: &Path) -> Vec<String> {
    let mut out: Vec<String> = fs::read_dir(game_dir.join(ferrite_worlds::SAVES_DIR))
        .into_iter()
        .flatten()
        .flatten()
        .filter(|e| ferrite_worlds::is_open(&e.path()))
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .collect();
    out.sort();
    out
}

struct Walk<'a> {
    kind: Kind,
    own: Vec<PathBuf>,
    others: Vec<PathBuf>,
    never: Vec<PathBuf>,
    follow_links: bool,
    cancel: &'a CancelToken,
    /// The real paths of the folders that the current one is in, by way of
    /// links.
    around: Vec<PathBuf>,
    /// Places in the new directory that are taken.
    targets: HashSet<PathBuf>,
    /// `mods` in the game directory is not where the mods are.
    mods_elsewhere: bool,
    out: Survey,
}

impl Walk<'_> {
    /// `dir` has no links in it, `at` is its path in the game directory.
    fn folder(&mut self, dir: &Path, at: &Path, part: Part, depth: usize) -> io::Result<()> {
        let mut names: Vec<_> = fs::read_dir(dir)?
            .map(|e| e.map(|e| e.file_name()))
            .collect::<io::Result<_>>()?;
        names.sort();
        for name in names {
            if self.cancel.is_cancelled() {
                return Err(io::ErrorKind::Interrupted.into());
            }
            let path = at.join(&name);
            let lower = name.to_string_lossy().to_lowercase();
            let part = if depth == 0 { Part::of(&lower) } else { part };
            if depth == 0 && self.mods_elsewhere && lower == "mods" {
                continue;
            }
            match self.reason_by_name(at, &lower, depth) {
                Some(reason) => self.leave(path, part, reason),
                None => {
                    if let Err(e) = self.entry(&dir.join(&name), &path, part, depth) {
                        if e.kind() == io::ErrorKind::Interrupted {
                            return Err(e);
                        }
                        self.leave(path, part, Reason::Unreadable(e.to_string()));
                    }
                }
            }
        }
        Ok(())
    }

    fn leave(&mut self, path: PathBuf, part: Part, reason: Reason) {
        self.out.left_out.push(LeftOut { path, part, reason });
    }

    fn entry(&mut self, from: &Path, at: &Path, part: Part, depth: usize) -> io::Result<()> {
        let mut meta = fs::symlink_metadata(from)?;
        let mut real = from.to_owned();
        // Also a junction on Windows.
        let is_link = meta.file_type().is_symlink();
        if is_link {
            let Ok(target) = fs::canonicalize(from) else {
                self.leave(at.to_owned(), part, Reason::BrokenLink);
                return Ok(());
            };
            let name = target.file_name().unwrap_or_default().to_string_lossy();
            let name = name.to_lowercase();
            // Older ones of these have sign-ins in them too.
            if is_sign_in(&name) || name.starts_with("launcher_profiles") {
                self.leave(at.to_owned(), part, Reason::Accounts);
                return Ok(());
            }
            let is_own = self.own.iter().any(|own| target.starts_with(own));
            if !is_own && !self.follow_links {
                self.leave(at.to_owned(), part, Reason::Link(target));
                return Ok(());
            }
            meta = fs::metadata(&target)?;
            real = target;
        }
        if self.never.iter().any(|n| real.starts_with(n)) {
            self.leave(at.to_owned(), part, Reason::Launchers);
            return Ok(());
        }
        if meta.is_dir() {
            if self.others.contains(&real) {
                self.leave(at.to_owned(), part, Reason::AnotherInstance);
                return Ok(());
            }
            // What is in it is copied to its own place already, or would
            // go on without an end.
            let goes_round = is_link && self.around.iter().any(|a| a.starts_with(&real));
            if goes_round || depth >= MAX_DEPTH {
                self.leave(at.to_owned(), part, Reason::BrokenLink);
                return Ok(());
            }
            self.add(&real, at, part, &meta, true);
            if is_link {
                self.around.push(real.clone());
            }
            let done = self.folder(&real, at, part, depth + 1);
            if is_link {
                self.around.pop();
            }
            return done;
        }
        if meta.is_file() {
            self.add(&real, at, part, &meta, false);
        } else {
            self.leave(at.to_owned(), part, Reason::Special);
        }
        Ok(())
    }

    fn add(&mut self, from: &Path, at: &Path, part: Part, meta: &Metadata, is_dir: bool) {
        let to = self.target(at);
        if !self.targets.insert(to.clone()) {
            // Folders become one.
            if !is_dir {
                self.leave(at.to_owned(), part, Reason::Twice);
            }
            return;
        }
        self.out.entries.push(Entry {
            part,
            from: from.to_owned(),
            to,
            is_dir,
            size: if is_dir { 0 } else { meta.len() },
            modified: meta.modified().ok(),
        });
    }

    /// Where `at` goes. ATLauncher keeps mods that are switched off in a
    /// folder of their own; Ferrite and the loaders know them by their name.
    fn target(&self, at: &Path) -> PathBuf {
        let Some(rest) = (self.kind == Kind::AtLauncher)
            .then(|| at.strip_prefix(crate::launchers::ATLAUNCHER_DISABLED).ok())
            .flatten()
        else {
            return at.to_owned();
        };
        let mut to = Path::new("mods").join(rest);
        if rest
            .extension()
            .is_some_and(|e| e.eq_ignore_ascii_case("jar"))
        {
            to.as_mut_os_string().push(".disabled");
        }
        to
    }

    /// Whether something is known by its name to be of no use in a profile.
    /// `at` is the folder it is in.
    fn reason_by_name(&self, at: &Path, name: &str, depth: usize) -> Option<Reason> {
        if is_sign_in(name) {
            return Some(Reason::Accounts);
        }
        if depth > 0 {
            let folder = at.to_string_lossy().to_lowercase();
            let is_mods = matches!(folder.as_str(), "mods" | "resourcepacks" | "shaderpacks");
            let of_pandora = || {
                name.starts_with(".pandora.")
                    || (name.starts_with('.') && name.ends_with(".aux.json"))
            };
            return if is_mods
                && (name == ".index"
                    || name == ".connector"
                    || (self.kind == Kind::Pandora && of_pandora()))
            {
                Some(Reason::Launchers)
            } else if name == "session.lock" && depth == 2 && folder.starts_with("saves") {
                Some(Reason::MadeAnew)
            } else {
                None
            };
        }
        let made_anew = matches!(
            name,
            "logs"
                | "crash-reports"
                | "debug"
                | "downloads"
                | "server-resource-packs"
                | "usercache.json"
                | "usernamecache.json"
                | "realms_persistence.json"
                | ".fabric"
                | ".quilt"
                | ".mixin.out"
                | ".cache"
                | "natives"
        ) || name.ends_with(".log")
            || name.ends_with(".log.gz")
            || name.starts_with("hs_err_pid")
            || name.starts_with("replay_pid");
        if made_anew {
            return Some(Reason::MadeAnew);
        }
        let launchers = name == NOTES_DIR
            || name.starts_with("ferrite-")
            || name.starts_with(".ferrite")
            || matches!(name, ".git" | ".ds_store" | "thumbs.db" | "desktop.ini")
            || match self.kind {
                Kind::Official | Kind::Folder => {
                    matches!(
                        name,
                        "versions"
                            | "libraries"
                            | "assets"
                            | "runtime"
                            | "runtimes"
                            | "bin"
                            | "webcache"
                            | "webcache2"
                            | "quickplay"
                            | "clientid.txt"
                            | "treatment_tags.json"
                            | "updatelog.txt"
                            | "version_manifest_v2.json"
                    ) || name.starts_with("launcher_")
                        || name.starts_with("launcher.")
                }
                Kind::CurseForge => {
                    matches!(
                        name,
                        "minecraftinstance.json"
                            | "manifest.json"
                            | "modlist.html"
                            | ".curseclient"
                    ) || name.starts_with("profileimage")
                }
                Kind::AtLauncher => matches!(name, "instance.json" | "instance.png"),
                Kind::Modrinth => name == "profile.json" || name.starts_with(".modrinth-"),
                Kind::Prism | Kind::MultiMc | Kind::GdLauncher | Kind::Pandora => false,
            };
        launchers.then_some(Reason::Launchers)
    }
}

/// Files in which launchers, and mods with a sign-in of their own, keep
/// accounts. `name` is in lower case.
fn is_sign_in(name: &str) -> bool {
    matches!(
        name,
        "accounts.json"
            | "accounts.dat"
            | "accounts.db"
            | "authlib-injector.json"
            | "msa_credentials.bin"
            | "microsoft_accounts.json"
            | "app.db"
            | "app.db-wal"
            | "app.db-shm"
            | "gdl_conf.db"
            | "ias.json"
            | "ias_v3.json"
            | ".sl_password"
    ) || name.starts_with("launcher_accounts")
        || name.starts_with("launcher_msa_credentials")
        || name.starts_with(".ias")
}

#[cfg(test)]
mod tests;
