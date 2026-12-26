//! Adding mods from files on the user's computer: what is to be known about
//! each before it is copied, what can be done about it, and what putting the
//! chosen ones in place does.

use std::path::PathBuf;

use ferrite_modpack::Runs;
use ferrite_mods::ModManager;
use ferrite_mods::check::{Environment, Issue, Problem, Severity, check_with};
use ferrite_mods::jars::{JarFile, JarKind, JarPick, OtherFile, SameMod};
use ferrite_mods::model::{ModSource, ModVersion, Project, ServerSupport, Target};
use ferrite_mods::scan::{ModIndex, Side, scan_dir};
use ferrite_profile::Profile;

use crate::{Launcher, LauncherError, ModUpdate};

/// What keeps a file from simply being added.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum JarNews {
    NotAMod(OtherFile),
    Unreadable(String),
    /// It is for these loaders and not for the one of the profile.
    OtherLoader(Vec<&'static str>),
    /// By what it says itself, the game does not start with it.
    OtherGame(Problem),
    /// Its author lists it for these Minecraft versions only.
    ListedFor(Vec<String>),
    /// The same mod is there already.
    Installed(SameMod),
    /// Another one of the files has the same mod, and fits better or is newer.
    Double(String),
    /// It does nothing on a server.
    ClientOnly,
    /// The server gets this mod from the profile.
    Shared,
}

impl JarNews {
    /// One line in English about the file.
    pub fn message(&self, target: &Target) -> String {
        match self {
            JarNews::NotAMod(OtherFile::ResourcePack) => {
                "This is a resource pack. Add it in the Resource packs tab.".into()
            }
            JarNews::NotAMod(OtherFile::ShaderPack) => {
                "This is a shader pack. Add it in the Shaders tab.".into()
            }
            JarNews::NotAMod(OtherFile::Modpack) => {
                "This is a modpack. Import it as a new profile, or use Import list.".into()
            }
            JarNews::NotAMod(OtherFile::Plugin) => {
                "This is a plugin for servers such as Paper, not a mod.".into()
            }
            JarNews::NotAMod(OtherFile::Unknown) => "This is not a Minecraft mod.".into(),
            JarNews::Unreadable(why) => {
                format!("This file cannot be read. Try to download it again. ({why})")
            }
            JarNews::OtherLoader(loaders) => format!(
                "Made for {}, not for {}.",
                loaders.join(" / "),
                target.loader.name()
            ),
            JarNews::OtherGame(problem) => format!("It {}.", problem.message()),
            JarNews::ListedFor(games) => {
                let more = match games.len().saturating_sub(3) {
                    0 => String::new(),
                    n => format!(" and {n} more"),
                };
                format!(
                    "Its author lists it for Minecraft {}{more}, not for {}.",
                    games[..games.len().min(3)].join(", "),
                    target.game_version
                )
            }
            JarNews::Installed(there) => {
                let version = there.version.as_deref().unwrap_or(&there.file);
                match (there.same_file, there.off) {
                    (true, false) => "This very file is installed already.".into(),
                    (true, true) => "This very file is installed, but switched off.".into(),
                    (false, _) => format!("Replaces {version}, which is installed."),
                }
            }
            JarNews::Double(other) => format!("{other} is the same mod. Only that one is added."),
            JarNews::ClientOnly => "It works in the game only, not on a server.".into(),
            JarNews::Shared => {
                "The server gets this mod from the profile. Leave it out there to use this file."
                    .into()
            }
        }
    }
}

/// What can be done about a file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum JarWay {
    /// Copy it into the mods folder.
    Add,
    /// Download this version of the same mod, which fits.
    Instead(Box<ModVersion>),
    /// It is there: switch it on.
    SwitchOn,
    Leave,
}

/// A file that the user wants to add.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OfferedJar {
    pub file: JarFile,
    pub news: Vec<JarNews>,
    /// There is always one, and the first is the one to suggest.
    pub ways: Vec<JarWay>,
}

impl OfferedJar {
    /// Whether it can be added without a word.
    pub fn is_plain(&self) -> bool {
        self.news.is_empty()
    }

    /// What is to be said when `way` is taken. That a mod is replaced is no
    /// news when it is not.
    pub fn news_for<'a>(&'a self, way: &'a JarWay) -> impl Iterator<Item = &'a JarNews> {
        let counts = |news: &&JarNews| match news {
            JarNews::Installed(there) => there.same_file || *way != JarWay::Leave,
            _ => true,
        };
        self.news.iter().filter(counts)
    }

    /// Whether nothing is left to do about it.
    pub fn is_there(&self) -> bool {
        matches!(
            self.news[..],
            [JarNews::Installed(SameMod {
                same_file: true,
                off: false,
                ..
            })]
        )
    }
}

/// The files that the user wants to add, before anything changes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OfferedJars {
    pub target: Target,
    pub jars: Vec<OfferedJar>,
    /// The sources that could not be asked, with the reason.
    pub not_asked: Vec<(ModSource, String)>,
}

impl OfferedJars {
    /// The files that go in though a source that could not be asked may know
    /// them. Without knowing it, no newer versions are found for them.
    pub fn maybe_known(&self) -> bool {
        let unknown = |j: &OfferedJar| j.ways[0] == JarWay::Add && j.file.published.is_none();
        !self.not_asked.is_empty() && self.jars.iter().any(unknown)
    }

    /// What is suggested for each file.
    pub fn suggested(&self) -> Vec<JarWay> {
        self.jars.iter().map(|j| j.ways[0].clone()).collect()
    }
}

impl Launcher {
    /// Look at the files `paths`, which are to go among the mods of
    /// `profile`, or of its server.
    pub fn offer_jars(
        &self,
        runs: Runs,
        profile: &Profile,
        paths: &[PathBuf],
    ) -> Result<OfferedJars, LauncherError> {
        let (mods, env) = self.mods_with_environment(runs, profile)?;
        let read = mods.read_jars(paths)?;
        let env = env.unwrap_or_else(|| {
            let target = mods.target();
            Environment {
                minecraft: Some(target.game_version.clone()),
                side: Side::Server,
                ..Environment::new(target.loader)
            }
        });
        let shared = match runs {
            Runs::Client => Vec::new(),
            Runs::Server => self.shared_jars(profile, &env)?,
        };
        let mut jars = Vec::new();
        for file in read.files {
            jars.push(offer(file, &mods, &env, profile, &shared));
        }
        leave_doubles(&mut jars);
        let failed = read.failed.into_iter();
        Ok(OfferedJars {
            target: mods.target().clone(),
            jars,
            not_asked: failed.map(|(s, e)| (s, e.to_string())).collect(),
        })
    }

    /// The jars that the server of `profile` gets from the profile.
    fn shared_jars(
        &self,
        profile: &Profile,
        env: &Environment,
    ) -> Result<Vec<(String, ferrite_mods::scan::ScannedJar)>, LauncherError> {
        let shared = self.server_shared_mods(profile)?;
        let dir = self.mods(profile)?.mods_dir();
        let (index, _) = scan_dir(&dir, env.loader)
            .map_err(|source| LauncherError::ModsFolder { path: dir, source })?;
        let is_shared = |file: &str| {
            let mut shared = shared.iter().filter(|m| m.included);
            shared.any(|m| m.file_name == file)
        };
        let jars = index.jars().iter().filter(|j| is_shared(&j.file));
        Ok(jars.map(|j| (j.file.clone(), j.jar.clone())).collect())
    }

    /// Plan what was chosen for each of `jars`, with what the added mods need
    /// unless `dependencies` says not to.
    pub fn plan_jars(
        &self,
        runs: Runs,
        profile: &Profile,
        jars: &[(OfferedJar, JarWay)],
        dependencies: bool,
    ) -> Result<ModUpdate, LauncherError> {
        let (mods, env) = self.mods_with_environment(runs, profile)?;
        let mut picks = Vec::new();
        for (jar, way) in jars {
            match (way, &jar.file.published) {
                (JarWay::Add | JarWay::SwitchOn, _) => picks.push(JarPick::File(&jar.file)),
                (JarWay::Instead(version), Some(_)) => {
                    picks.push(JarPick::Instead(&jar.file, version));
                }
                _ => {}
            }
        }
        let plan = mods.plan_jars(&picks, dependencies)?;
        match env {
            Some(env) => self.look_at_plan(&mods, &env, profile, plan),
            None => Ok(ModUpdate {
                plan,
                along: Vec::new(),
                problems: Vec::new(),
            }),
        }
    }
}

fn offer(
    file: JarFile,
    mods: &ModManager,
    env: &Environment,
    profile: &Profile,
    shared: &[(String, ferrite_mods::scan::ScannedJar)],
) -> OfferedJar {
    let simple = |news, ways| (vec![news], ways);
    let target = mods.target();
    let there = file
        .there
        .iter()
        .find(|s| s.same_file)
        .or(file.there.first());
    let is_shared = |(name, jar): &(String, _)| {
        let is_there = |s: &SameMod| s.same_file && s.file == *name;
        file.jar.has_mod_of(jar) || file.there.iter().any(is_there)
    };
    let (news, ways) = match (&file.kind, there) {
        (JarKind::NotAMod(what), _) => simple(JarNews::NotAMod(*what), vec![JarWay::Leave]),
        (JarKind::Unreadable(why), _) => {
            simple(JarNews::Unreadable(why.clone()), vec![JarWay::Leave])
        }
        _ if shared.iter().any(is_shared) => simple(JarNews::Shared, vec![JarWay::Leave]),
        // A source knows it by now: it gets its record.
        (_, Some(s)) if s.same_file && !s.off && s.by_hand && file.published.is_some() => {
            (Vec::new(), vec![JarWay::Add])
        }
        (_, Some(s)) if s.same_file => {
            let ways = match s.off {
                true => vec![JarWay::SwitchOn, JarWay::Leave],
                false => vec![JarWay::Leave],
            };
            simple(JarNews::Installed(s.clone()), ways)
        }
        (kind, there) => {
            let mut news = Vec::new();
            let mut fits = true;
            if let JarKind::OtherLoader(loaders) = kind {
                news.push(JarNews::OtherLoader(loaders.clone()));
                fits = false;
            } else if let Some(problem) = game_problem(&file, env, profile) {
                news.push(JarNews::OtherGame(problem));
                fits = false;
            } else if let Some(version) = file.published.as_ref().map(|p| &p.1) {
                if !version.game_versions.contains(&target.game_version) {
                    news.push(JarNews::ListedFor(version.game_versions.clone()));
                }
            }
            let says_no = |p: &(Project, _)| p.0.server == Some(ServerSupport::Unsupported);
            let client_only = env.side == Side::Server
                && (file.jar.is_client_only() || file.published.as_deref().is_some_and(says_no));
            // Without an answer there is simply nothing better to offer.
            let instead = match news.is_empty() || client_only {
                true => None,
                false => mods.fitting_version(&file).ok().flatten(),
            };
            let mut ways = vec![JarWay::Add, JarWay::Leave];
            if client_only {
                news.push(JarNews::ClientOnly);
                fits = false;
            }
            if !fits {
                ways.rotate_left(1);
            }
            if let Some(version) = instead {
                let is_there = |s: &SameMod| s.version.as_ref() == Some(&version.version_number);
                if !file.there.iter().any(is_there) {
                    // One that fits by what it says itself is what was asked
                    // for.
                    ways.insert(usize::from(fits), JarWay::Instead(Box::new(version)));
                }
            }
            if let Some(there) = there {
                news.push(JarNews::Installed(there.clone()));
            }
            (news, ways)
        }
    };
    OfferedJar { file, news, ways }
}

/// What the loader has against `file` whatever other mods there are: another
/// Minecraft version, or something it does not read.
fn game_problem(file: &JarFile, env: &Environment, profile: &Profile) -> Option<Problem> {
    let mut index = ModIndex::default();
    index.insert(file.name(), file.jar.clone());
    let report = check_with(&index, &[], env, &profile.overrides());
    let is_about_game = |p: &&Problem| match &p.issue {
        Issue::WrongVersion { found, .. } | Issue::Incompatible { found, .. } => {
            !found.is_empty() && found.iter().all(|f| f.file.is_none())
        }
        Issue::ForgeMod => true,
        _ => false,
    };
    let mut errors = report.at_least(Severity::Error);
    errors.find(is_about_game).cloned()
}

/// Of files with the same mod, leave all but one: the one that fits or, when
/// several do, the newest.
fn leave_doubles(jars: &mut [OfferedJar]) {
    for i in 0..jars.len() {
        let rank = |j: &OfferedJar| (j.ways[0] == JarWay::Add, j.is_there());
        let is_newer = |a: &OfferedJar, b: &OfferedJar| {
            let published = |j: &OfferedJar| {
                let published = j.file.published.as_ref();
                published.map(|p| p.1.published.clone())
            };
            match (published(a), published(b)) {
                (Some(a), Some(b)) => a > b,
                _ => {
                    let (a, b) = (a.file.version(), b.file.version());
                    ferrite_mods::jars::is_newer(a.unwrap_or_default(), b.unwrap_or_default())
                }
            }
        };
        let this = &jars[i];
        if !matches!(
            this.ways[0],
            JarWay::Add | JarWay::Instead(_) | JarWay::SwitchOn
        ) {
            continue;
        }
        let better = jars.iter().enumerate().find(|(j, other)| {
            let is_same = *j != i
                && !matches!(other.ways[0], JarWay::Leave)
                && this.file.is_same_mod(&other.file);
            is_same
                && match rank(other).cmp(&rank(this)) {
                    std::cmp::Ordering::Equal => {
                        let (newer, older) = (is_newer(other, this), is_newer(this, other));
                        newer || (!older && *j < i)
                    }
                    order => order.is_gt(),
                }
        });
        if let Some((_, other)) = better {
            let name = other.file.name();
            jars[i].news = vec![JarNews::Double(name)];
            jars[i].ways = vec![JarWay::Leave];
        }
    }
}

#[cfg(test)]
pub mod tests;
