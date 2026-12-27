//! What can be done about each finding of the mods check: which fixes there
//! are, and planning those that need another version of a mod or a new one.
//!
//! [`fixes`] says what to offer without looking anything up. A version that
//! takes a finding away is found by reading the jars of the versions there
//! are, newest first, and running the check with each: the sources do not
//! say which versions of other mods one needs.

use ferrite_modpack::Runs;
use ferrite_mods::check::{Environment, Found, Issue, Problem, Report, check_with};
use ferrite_mods::model::{InstalledMod, ModLoader, ModSource, ModVersion, Project};
use ferrite_mods::scan::{
    ModIndex, RelationKind, ScanError, ScannedJar, VersionRange, builtin_ids, scan_dir,
};
use ferrite_mods::{InstallPlan, InstallRequest, MissingDependency, ModManager, Update};
use ferrite_profile::{DependencyOverride, Overrides, Profile};

use crate::mod_update::new_errors;
use crate::{Launcher, LauncherError, ModUpdate};

/// Versions of a mod whose jars are read to find one that fits, at most.
const MAX_READ: usize = 24;
/// How many of them are downloaded at a time.
const AT_ONCE: usize = 4;

/// Something that may take a finding of the mods check away.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CheckFix {
    /// Put another version of the mod in the jar `file` in its place.
    Version {
        file: String,
    },
    /// Add the mod with this id.
    Add {
        id: String,
    },
    /// Download the installed version of the mod in the jar `file` again.
    DownloadAgain {
        file: String,
    },
    SwitchOn {
        file: String,
    },
    SwitchOff {
        file: String,
    },
    /// Switch off `others`, which have the same mod as `file`.
    KeepOnly {
        file: String,
        others: Vec<String>,
    },
    /// Use another version of the mod loader.
    Loader,
    /// Run the game with this Java.
    Java {
        major: u32,
    },
    /// Install the game, for its versions to be known.
    InstallGame,
    /// Have the loader pass over what the mod says about the other one. The
    /// game starts, and may crash.
    Ignore(Vec<DependencyOverride>),
}

/// What to offer for a finding, the best first.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct CheckFixes {
    pub main: Vec<CheckFix>,
    /// What costs the player something: a mod less, or a warning less.
    pub more: Vec<CheckFix>,
}

/// The versions of Java that programs are made for.
const JAVAS: [u32; 5] = [8, 11, 17, 21, 25];

fn is_loader(id: &str) -> bool {
    matches!(id, "fabricloader" | "fabric-loader" | "neoforge")
}

/// What can be done about `problem`, found among mods for `loader`.
pub fn fixes(problem: &Problem, loader: ModLoader) -> CheckFixes {
    let own = &problem.file;
    let version = |file: &str| CheckFix::Version { file: file.into() };
    let off = |file: &str| CheckFix::SwitchOff { file: file.into() };
    let mut out = CheckFixes::default();
    let ignore = |id: &str| {
        let by = problem.mod_id.iter().chain(&problem.also);
        let overrides = by.filter_map(|by| DependencyOverride::new(by, id).ok());
        CheckFix::Ignore(overrides.collect())
    };
    match &problem.issue {
        Issue::Missing {
            id,
            unread,
            off: switched_off,
            ..
        } => {
            if let Some(file) = switched_off.first() {
                out.main.push(CheckFix::SwitchOn { file: file.clone() });
            } else {
                // Any of them may be it, so none of many is a good guess.
                if let [file] = unread.as_slice() {
                    out.main
                        .push(CheckFix::DownloadAgain { file: file.clone() });
                }
                out.main.push(CheckFix::Add { id: id.clone() });
            }
            out.main.push(version(own));
            out.more = vec![off(own), ignore(id)];
        }
        Issue::RecommendedMissing { id, .. } | Issue::OptionalMissing { id, .. } => {
            out.main.push(CheckFix::Add { id: id.clone() });
            out.more.push(ignore(id));
        }
        Issue::WrongVersion {
            relation,
            id,
            range,
            found,
        }
        | Issue::Unchecked {
            relation,
            id,
            range,
            found,
            ..
        } => {
            let refuses = matches!(relation, RelationKind::Breaks | RelationKind::Conflicts);
            if let Issue::Unchecked { unread, .. } = &problem.issue {
                for file in unread {
                    out.main
                        .push(CheckFix::DownloadAgain { file: file.clone() });
                    out.main.push(version(file));
                }
            }
            out.main
                .extend(of_the_other(id, range, refuses, found, loader));
            out.main.push(version(own));
            out.more = vec![off(own), ignore(id)];
        }
        Issue::Incompatible { id, range, found } | Issue::Discouraged { id, range, found } => {
            out.main = of_the_other(id, range, true, found, loader);
            out.main.push(version(own));
            // It is one or the other when neither has a version for both.
            let files = found.iter().filter_map(|f| f.file.as_deref());
            out.main.extend(files.map(off));
            out.main.push(off(own));
            out.more.push(ignore(id));
        }
        Issue::LibraryOnly { id, .. } => {
            // The library is there under another name.
            out.main = vec![version(own), ignore(id)];
            out.more.push(off(own));
        }
        Issue::GameVersionUnknown { .. } => out.main.push(CheckFix::InstallGame),
        Issue::LanguageLoader { name, found, .. } => {
            let there = found.as_ref().map(|f| &f.file);
            match there {
                None => out.main.push(CheckFix::Add { id: name.clone() }),
                Some(Some(file)) => out.main.push(version(file)),
                Some(None) => {}
            }
            out.main.push(version(own));
            out.more.push(off(own));
        }
        Issue::WrongLoader { .. } | Issue::ForgeMod | Issue::BadDependencies { .. } => {
            out.main = vec![version(own), off(own)];
        }
        Issue::NotAMod => out.main.push(off(own)),
        Issue::Unreadable { .. } => {
            let file = own.clone();
            out.main = vec![CheckFix::DownloadAgain { file }, version(own), off(own)];
        }
        Issue::Duplicate { files, .. } => out.main.push(CheckFix::KeepOnly {
            file: own.clone(),
            others: files.clone(),
        }),
    }
    let mut seen: Vec<CheckFix> = Vec::new();
    for list in [&mut out.main, &mut out.more] {
        list.retain(|fix| {
            let new = !seen.contains(fix) && *fix != CheckFix::Ignore(Vec::new());
            seen.push(fix.clone());
            new
        });
    }
    out
}

/// What can be done about the mod or the part of the game `id` that a mod
/// wants in the versions `range`, or `refuses` in those.
fn of_the_other(
    id: &str,
    range: &str,
    refuses: bool,
    found: &[Found],
    loader: ModLoader,
) -> Vec<CheckFix> {
    if id == "java" {
        let fits = |major: &u32| takes(loader, range, refuses, &major.to_string());
        let mut all = JAVAS.into_iter().chain(9..=40);
        let major = all.find(fits);
        return major
            .map(|major| CheckFix::Java { major })
            .into_iter()
            .collect();
    }
    // Fabric Loader brings MixinExtras along, as long as no mod has a newer.
    let brought = found.iter().all(|f| f.file.is_none()) && !found.is_empty();
    if is_loader(id) || (brought && id == ferrite_mods::scan::MIXIN_EXTRAS) {
        return vec![CheckFix::Loader];
    }
    if builtin_ids(loader).contains(&id) && brought {
        return Vec::new();
    }
    let files = found.iter().filter_map(|f| f.file.clone());
    let mut out: Vec<CheckFix> = files.map(|file| CheckFix::Version { file }).collect();
    // One of its own beside those inside of others is what counts.
    if !refuses && !found.is_empty() && found.iter().all(|f| f.bundled) {
        out.insert(0, CheckFix::Add { id: id.to_owned() });
    }
    out
}

/// Whether a mod that wants `range`, or `refuses` it, works with `version`.
fn takes(loader: ModLoader, range: &str, refuses: bool, version: &str) -> bool {
    VersionRange::shown(loader, range).matches(version) == Some(!refuses)
}

/// Whether `version` of the mod loader takes `problem` away, which is about
/// the loader. One about MixinExtras may go with any newer loader.
pub fn loader_version_fits(problem: &Problem, loader: ModLoader, version: &str) -> bool {
    match &problem.issue {
        Issue::WrongVersion { id, range, .. } if is_loader(id) => {
            takes(loader, range, false, version)
        }
        Issue::Incompatible { id, range, .. } | Issue::Discouraged { id, range, .. }
            if is_loader(id) =>
        {
            takes(loader, range, true, version)
        }
        Issue::Unchecked { .. } => false,
        _ => true,
    }
}

/// A fix that is ready to be carried out.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FixPlan {
    /// Whose mods folder it is for: the server gets most mods from the
    /// profile.
    pub runs: Runs,
    pub update: ModUpdate,
    /// The other version that settles the finding, for planning it anew when
    /// other mods are not to be updated along.
    pub chosen: Option<Update>,
    /// The version is less stable than the player wants to see.
    pub unstable: bool,
}

/// Why there is no fix.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum NoFix {
    /// No source knows the jar, so that nobody knows its other versions.
    UnknownFile {
        file: String,
    },
    /// With none of the versions that were read the finding goes away.
    NoVersion {
        title: String,
        all: bool,
    },
    NotFound(MissingDependency),
    /// The file is just as its author published it.
    Intact {
        title: String,
    },
}

impl NoFix {
    /// A sentence or two in English.
    pub fn message(&self) -> String {
        match self {
            NoFix::UnknownFile { file } => format!(
                "Neither Modrinth nor CurseForge knows {file}, so its other versions are not \
                 known."
            ),
            NoFix::NoVersion { title, all } => format!(
                "None of the {}versions of {title} settles this.",
                if *all { "" } else { "newest " }
            ),
            NoFix::NotFound(missing) => {
                let names: Vec<&str> = missing.searched.iter().map(|s| s.name()).collect();
                let mut text = match names.is_empty() {
                    true => format!("{} was not found.", missing.id),
                    false => format!("{} was not found on {}.", missing.id, names.join(" or ")),
                };
                for (source, why) in &missing.not_searched {
                    text.push_str(&format!(" {source} could not be searched ({why})."));
                }
                text
            }
            NoFix::Intact { title } => format!(
                "The file of {title} is just as its author published it, so downloading it again \
                 changes nothing."
            ),
        }
    }
}

type Fixed<T> = Result<Result<T, NoFix>, LauncherError>;

/// A mods folder as the check sees it.
struct Look {
    index: ModIndex,
    unreadable: Vec<(String, ScanError)>,
    env: Environment,
    overrides: Overrides,
}

impl Look {
    fn at(mods: &ModManager, env: Environment, profile: &Profile) -> Result<Self, LauncherError> {
        let dir = mods.mods_dir();
        let (index, unreadable) = scan_dir(&dir, env.loader)
            .map_err(|source| LauncherError::ModsFolder { path: dir, source })?;
        Ok(Self {
            index,
            unreadable,
            env,
            overrides: profile.overrides(),
        })
    }

    fn check(&self) -> Report {
        check_with(&self.index, &self.unreadable, &self.env, &self.overrides)
    }

    /// The check with `jar` as the file `name`, in place of the file `old`.
    fn check_with(&self, old: Option<&str>, name: &str, jar: ScannedJar) -> Report {
        let mut index = self.index.clone();
        if let Some(old) = old {
            index.remove(old);
        }
        index.insert(name, jar);
        let mut then = check_with(&index, &self.unreadable, &self.env, &self.overrides);
        then.problems.retain(|p| {
            let gone = old.is_some_and(|old| p.file.eq_ignore_ascii_case(old));
            !(gone && matches!(p.issue, Issue::Unreadable { .. }))
        });
        then
    }

    /// The range in which `problem` wants the other mod, if it is about one.
    fn wanted(&self, problem: &Problem) -> Option<(VersionRange, bool)> {
        let (id, range, refuses) = match &problem.issue {
            Issue::Missing { id, range, .. }
            | Issue::RecommendedMissing { id, range }
            | Issue::OptionalMissing { id, range }
            | Issue::WrongVersion { id, range, .. } => (id, range, false),
            Issue::Incompatible { id, range, .. } | Issue::Discouraged { id, range, .. } => {
                (id, range, true)
            }
            Issue::LanguageLoader { name, range, .. } => (name, range, false),
            _ => return None,
        };
        let known = !builtin_ids(self.env.loader).contains(&id.as_str());
        known.then(|| (VersionRange::shown(self.env.loader, range), refuses))
    }
}

/// What a finding is about, whatever version it names.
fn about(issue: &Issue) -> (&'static str, &str) {
    match issue {
        Issue::Missing { id, .. }
        | Issue::RecommendedMissing { id, .. }
        | Issue::OptionalMissing { id, .. }
        | Issue::LibraryOnly { id, .. }
        | Issue::WrongVersion { id, .. } => ("wants", id),
        Issue::Incompatible { id, .. } | Issue::Discouraged { id, .. } => ("refuses", id),
        Issue::Unchecked { relation, id, .. } => match relation {
            RelationKind::Breaks | RelationKind::Conflicts => ("refuses", id),
            _ => ("wants", id),
        },
        Issue::GameVersionUnknown { name, .. } => ("game", name),
        Issue::LanguageLoader { name, .. } => ("language", name),
        Issue::WrongLoader { .. } | Issue::ForgeMod | Issue::NotAMod => ("loader", ""),
        Issue::Unreadable { .. } => ("unreadable", ""),
        Issue::BadDependencies { .. } => ("dependencies", ""),
        Issue::Duplicate { id, .. } => ("duplicate", id),
    }
}

/// Whether `problem` is still in `then`, where `new` has taken the place of
/// `old`.
fn is_left(problem: &Problem, then: &Report, old: Option<&str>, new: &str) -> bool {
    let changed = old.is_some_and(|old| problem.file.eq_ignore_ascii_case(old));
    let file = if changed { new } else { &problem.file };
    let by = |p: &Problem| -> Vec<String> { p.mod_id.iter().chain(&p.also).cloned().collect() };
    let mine = by(problem);
    then.problems.iter().any(|p| {
        let theirs = by(p);
        let same_mod = mine == theirs || theirs.iter().any(|id| mine.contains(id));
        p.file.eq_ignore_ascii_case(file) && same_mod && about(&p.issue) == about(&problem.issue)
    })
}

/// Whether the number of `version` looks like one that is wanted. Only its
/// jar tells for certain.
fn looks_right(version: &ModVersion, wanted: Option<&(VersionRange, bool)>) -> bool {
    let Some((range, refuses)) = wanted else {
        return false;
    };
    let names = [&version.version_number, &version.file.file_name];
    let mut words = names.into_iter().flat_map(|name| {
        let name = name.strip_suffix(".jar").unwrap_or(name);
        name.split(['-', '_', ' '])
    });
    words.any(|word| {
        let word = word.trim_start_matches('v');
        let is_version = word.starts_with(|c: char| c.is_ascii_digit()) && word.contains('.');
        is_version
            && !version.game_versions.iter().any(|g| g == word)
            && range.matches(word) == Some(!refuses)
    })
}

impl Launcher {
    /// Whose mods folder holds the jar `file` that a check of `runs` found.
    /// The server has copies of the profile's.
    fn folder_of(&self, runs: Runs, profile: &Profile, file: &str) -> Result<Runs, LauncherError> {
        if runs == Runs::Server {
            let record = self.server_dir(profile).record()?;
            if record.is_some_and(|r| ferrite_server::mods::is_synced(&r, file)) {
                return Ok(Runs::Client);
            }
        }
        Ok(runs)
    }

    /// The mod in the jar `file` that a check of `runs` found, with the
    /// folder it is in. One that the user added as a file is known by what is
    /// in it.
    pub fn mod_of_jar(
        &self,
        runs: Runs,
        profile: &Profile,
        file: &str,
    ) -> Fixed<(Runs, InstalledMod)> {
        let runs = self.folder_of(runs, profile, file)?;
        let (mods, _) = self.mods_with_environment(runs, profile)?;
        let manifest = mods.manifest()?;
        let mut all = manifest.mods.iter();
        let recorded = all.find(|m| m.file_name.eq_ignore_ascii_case(file));
        let found = match recorded {
            Some(m) => Some(m.clone()),
            None => mods.recognised(file)?,
        };
        Ok(match found {
            Some(m) => Ok((runs, m)),
            None => Err(NoFix::UnknownFile { file: file.into() }),
        })
    }

    /// The project of the mod that `problem` misses.
    pub fn missing_mod(
        &self,
        runs: Runs,
        profile: &Profile,
        problem: &Problem,
        id: &str,
    ) -> Fixed<Project> {
        let (mods, _) = self.mods_with_environment(runs, profile)?;
        let wanted_by = problem.mod_id.as_deref().unwrap_or(&problem.file);
        let range = match &problem.issue {
            Issue::Missing { range, .. } | Issue::WrongVersion { range, .. } => range,
            _ => "*",
        };
        Ok(mods
            .find_mod(id, range, wanted_by)?
            .map_err(NoFix::NotFound))
    }

    /// Plan putting another version of the mod in the jar `file` in place,
    /// with which `problem` goes away: the newest that breaks nothing else,
    /// if there is one. `other` are the updates that were found for the mods
    /// of the profile and of its server, which are made too where one of
    /// them then has to be.
    pub fn plan_fitting_version(
        &self,
        runs: Runs,
        profile: &Profile,
        problem: &Problem,
        file: &str,
        other: &dyn Fn(Runs) -> Vec<Update>,
    ) -> Fixed<FixPlan> {
        let (folder, m) = match self.mod_of_jar(runs, profile, file)? {
            Ok(found) => found,
            Err(no) => return Ok(Err(no)),
        };
        let look = self.look_at_folder(runs, profile)?;
        let (mods, _) = self.mods_with_environment(folder, profile)?;
        let project = (m.source, m.project_id.as_str(), m.title.as_str());
        let latest = match find_version(&look, &mods, project, Some(&m), problem)? {
            Ok(version) => version,
            Err(no) => return Ok(Err(no)),
        };
        let unstable = latest.channel > mods.shown().channel.max(m.channel);
        let update = Update {
            installed: m,
            latest,
        };
        let chosen = std::slice::from_ref(&update);
        Ok(Ok(FixPlan {
            runs: folder,
            update: self.plan_mod_change(folder, profile, chosen, &other(folder), &[])?,
            chosen: Some(update),
            unstable,
        }))
    }

    /// Plan adding the mod with the id `id`, which `problem` misses, in the
    /// newest version that takes the problem away.
    pub fn plan_missing_mod(
        &self,
        runs: Runs,
        profile: &Profile,
        problem: &Problem,
        id: &str,
    ) -> Fixed<FixPlan> {
        let project = match self.missing_mod(runs, profile, problem, id)? {
            Ok(project) => project,
            Err(no) => return Ok(Err(no)),
        };
        let look = self.look_at_folder(runs, profile)?;
        let (mods, _) = self.mods_with_environment(runs, profile)?;
        let known = (project.source, project.id.as_str(), project.title.as_str());
        let version = match find_version(&look, &mods, known, None, problem)? {
            Ok(version) => version,
            Err(no) => return Ok(Err(no)),
        };
        Ok(Ok(FixPlan {
            runs,
            unstable: version.channel > mods.shown().channel,
            update: self.plan_mod_added(runs, profile, &version)?,
            chosen: None,
        }))
    }

    /// Plan adding this version of a mod, with what it needs.
    pub fn plan_mod_added(
        &self,
        runs: Runs,
        profile: &Profile,
        version: &ModVersion,
    ) -> Result<ModUpdate, LauncherError> {
        let (mods, env) = self.mods_with_environment(runs, profile)?;
        let request = InstallRequest {
            version: Some(version.id.clone()),
            unfit: !version.supports(mods.target()),
            channel: mods.shown().channel,
            ..InstallRequest::new(version.source, version.project_id.clone())
        };
        let plan = mods.plan_install(&request)?;
        match env {
            Some(env) => self.look_at_plan(&mods, &env, profile, plan),
            None => Ok(ModUpdate {
                plan,
                along: Vec::new(),
                problems: Vec::new(),
            }),
        }
    }

    /// Plan downloading the mod in the jar `file` again, in the version that
    /// is installed.
    pub fn plan_download_again(&self, runs: Runs, profile: &Profile, file: &str) -> Fixed<FixPlan> {
        let (runs, installed) = match self.mod_of_jar(runs, profile, file)? {
            Ok(found) => found,
            Err(no) => return Ok(Err(no)),
        };
        let (mods, _) = self.mods_with_environment(runs, profile)?;
        let title = installed.title.clone();
        let latest = mods.installed_version(&installed)?;
        let plan: InstallPlan = mods.plan_update(&[Update { installed, latest }])?;
        if plan.is_empty() {
            return Ok(Err(NoFix::Intact { title }));
        }
        Ok(Ok(FixPlan {
            runs,
            update: ModUpdate {
                plan,
                along: Vec::new(),
                problems: Vec::new(),
            },
            chosen: None,
            unstable: false,
        }))
    }

    fn look_at_folder(&self, runs: Runs, profile: &Profile) -> Result<Look, LauncherError> {
        let (mods, env) = self.mods_with_environment(runs, profile)?;
        let env = env.ok_or(ferrite_server::ServerError::NotInstalled)?;
        Look::at(&mods, env, profile)
    }
}

/// The version of a project to put in the place of `old`, or to add, for
/// `problem` to go away: the newest one with which nothing else breaks, or
/// else the newest one.
fn find_version(
    look: &Look,
    mods: &ModManager,
    (source, project, title): (ModSource, &str, &str),
    old: Option<&InstalledMod>,
    problem: &Problem,
) -> Fixed<ModVersion> {
    let mut versions = mods.versions_of(source, project, false)?;
    versions.retain(|v| {
        let is_old = old.is_some_and(|m| m.version_id == v.id);
        !is_old && v.file.url.is_some() && v.supports(mods.target())
    });
    // The range is about the other mod, not about the one that has it.
    let is_other = old.is_none_or(|m| !m.file_name.eq_ignore_ascii_case(&problem.file));
    let wanted = look.wanted(problem).filter(|_| is_other);
    let shown = mods.shown().channel;
    versions.sort_by_cached_key(|v| {
        let hidden = (v.channel > shown).then_some(v.channel);
        (!looks_right(v, wanted.as_ref()), hidden)
    });
    let all = versions.len() <= MAX_READ;
    versions.truncate(MAX_READ);
    let now = look.check();
    let old = old.map(|m| m.file_name.as_str());
    let mut second = None;
    for some in versions.chunks(AT_ONCE) {
        // One that cannot be had is passed over below.
        let _ = mods.fetch(some, &|_| {});
        for version in some {
            let Some(jar) = mods.read_version(version) else {
                continue;
            };
            if !jar.is_mod() && jar.bundled.is_empty() && jar.language_providers.is_empty() {
                continue;
            }
            let name = &version.file.file_name;
            let then = look.check_with(old, name, jar);
            if is_left(problem, &then, old, name) {
                continue;
            }
            // What it misses is added with it.
            let breaks = |p: &Problem| !matches!(p.issue, Issue::Missing { .. });
            if !new_errors(&now, &then).iter().any(breaks) {
                return Ok(Ok(version.clone()));
            }
            second.get_or_insert_with(|| version.clone());
        }
    }
    Ok(second.ok_or_else(|| NoFix::NoVersion {
        title: title.to_owned(),
        all,
    }))
}

#[cfg(test)]
mod tests;
