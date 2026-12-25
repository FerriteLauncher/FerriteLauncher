//! Why the game crashed, as far as its crash report, its log and the jars
//! in the `mods` folder tell, and what the player can try.
//!
//! `ferrite_process::crash` reads the text: the mods it names, the kind
//! of error and whose code ran. Here the names and classes in it are
//! looked up in the jars, and the mods check says what does not go
//! together. Each cause says whether it stands in the record
//! ([`Basis::Record`]) or is a guess from it ([`Basis::Guess`]): a mod
//! whose code was running is often not the one at fault.

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};

use ferrite_mods::check::{Environment, Issue, Problem, Report, Severity, check_with};
use ferrite_mods::scan::{ModIndex, ScanError, jars_using, jars_with, scan_dir};
use ferrite_process::crash::{Failure, FailureKind, Frame, NamedMod, frames_of_java_crash};
use ferrite_profile::{Overrides, Profile};
use serde::Serialize;

use crate::{Launcher, LauncherError, Prepared};

/// Mods named because of what their code was doing, at most.
const MAX_GUESSES: usize = 3;

/// How sure a cause is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Basis {
    /// The crash report, the log or the mods' own files say so.
    Record,
    /// Likely from what they say, but they do not say it.
    Guess,
}

/// A mod as the player knows it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct CrashMod {
    /// Its name, or its id or file when it has none.
    pub name: String,
    pub id: Option<String>,
    pub version: Option<String>,
    /// Its jar in the `mods` folder. `None` when no jar has it.
    pub file: Option<String>,
}

/// What went wrong.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum CauseKind {
    /// The mods do not go together, as the mods check found.
    Mods {
        problem: Problem,
    },
    /// The loader refused the mods, in its own words.
    Refused {
        message: String,
    },
    /// The mod's own code failed while the game loaded it.
    FailedToLoad {
        error: String,
    },
    /// A change the mod makes to `target` could not be made.
    Change {
        target: Option<String>,
    },
    /// The mod uses `member` of `class`, which is not there. It belongs to
    /// `of`, or to the game when `game` is set.
    Missing {
        class: String,
        member: Option<String>,
        of: Option<CrashMod>,
        game: bool,
    },
    /// The mod was made for another version of `of` or of the game: it
    /// lacks something that `interface` asks for.
    Outdated {
        interface: String,
        of: Option<CrashMod>,
        game: bool,
    },
    NewerJava {
        needs: u32,
        has: u32,
    },
    /// The mod could not read a file, most likely its settings.
    DamagedFile {
        error: String,
    },
    /// The error came from the mod's code, or (not `threw`) from what its
    /// code had called.
    Running {
        threw: bool,
    },
    /// The game was working on something the mod adds.
    Handling {
        what: String,
    },
    /// The loader was told to pass over what the mod says about another.
    Overridden {
        rule: String,
        dependency: String,
    },
    OutOfMemory,
    NoMemoryForJava {
        message: String,
    },
    JavaOptions {
        message: String,
    },
    DiskFull,
    NoWindow {
        message: String,
    },
    /// Java itself crashed.
    Native {
        library: String,
        graphics: bool,
    },
    /// The system ended the game.
    Killed,
}

/// Something the player can try.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Fix {
    Update {
        name: String,
    },
    /// Get the version of the mod for this version of the game.
    VersionFor {
        name: String,
        game: String,
    },
    Install {
        id: String,
        range: String,
    },
    /// The mod is there, but switched off.
    SwitchOn {
        file: String,
    },
    /// Get a version of `name` in `range`.
    Change {
        name: String,
        range: String,
    },
    LeaveOut {
        name: String,
    },
    KeepOne {
        files: Vec<String>,
    },
    DownloadAgain {
        file: String,
    },
    /// Look on the mod's page for what it needs.
    LookUpNeeded {
        name: String,
    },
    ResetSettings {
        name: String,
    },
    RemoveOverride {
        rule: String,
    },
    UseJava {
        major: u32,
    },
    MoreMemory,
    LessMemory,
    CheckJavaOptions,
    FreeSpace,
    GraphicsDriver,
    CloseOthers,
}

/// Where in Ferrite a fix is made.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum FixPlace {
    Mods,
    /// The profile's Java version and memory.
    Versions,
    /// The profile's options for Java.
    JavaOptions,
}

/// One thing that went wrong, or may have.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct CrashCause {
    pub basis: Basis,
    /// The mod it is about, if any.
    #[serde(rename = "mod", skip_serializing_if = "Option::is_none")]
    pub who: Option<CrashMod>,
    /// Names of other mods with the same problem.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub also: Vec<String>,
    #[serde(flatten)]
    pub what: CauseKind,
    /// Best first.
    pub fixes: Vec<Fix>,
}

/// What is known about a crash.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct CrashExplanation {
    /// The error in one line, as the record has it.
    pub error: Option<String>,
    /// The crash report, if the game wrote one.
    pub report: Option<PathBuf>,
    /// Those in the record first. Empty when it does not tell.
    pub causes: Vec<CrashCause>,
}

impl CrashExplanation {
    /// Whether the record itself says what went wrong.
    pub fn is_certain(&self) -> bool {
        self.causes.iter().any(|c| c.basis == Basis::Record)
    }

    /// The error with where it is from: a log can end with one that has
    /// nothing to do with the crash.
    pub fn error_line(&self) -> Option<String> {
        let from = match self.report {
            Some(_) => "Error",
            None => "Last error in the log",
        };
        self.error.as_ref().map(|error| format!("{from}: {error}"))
    }
}

impl std::fmt::Display for CrashMod {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.name)?;
        match &self.version {
            Some(version) => write!(f, " {version}"),
            None => Ok(()),
        }
    }
}

impl CrashCause {
    /// One or two sentences in English.
    pub fn message(&self) -> String {
        let who = match &self.who {
            Some(m) => m.to_string(),
            None => "A mod".to_owned(),
        };
        let owner = |of: &Option<CrashMod>, game: bool| match of {
            Some(m) => Some(m.to_string()),
            None if game => Some("this version of the game or its mod loader".to_owned()),
            None => None,
        };
        match &self.what {
            CauseKind::Mods { problem } => {
                let too = match self.also.as_slice() {
                    [] => String::new(),
                    [one] => format!(" {one} needs it too."),
                    [one, two] => format!(" {one} and {two} need it too."),
                    [one, more @ ..] => {
                        format!(" {one} and {} other mods need it too.", more.len())
                    }
                };
                format!("{who} {}.{too}", problem.message())
            }
            CauseKind::Refused { message } => {
                format!("The mod loader refused the mods: {message}")
            }
            CauseKind::FailedToLoad { error } => {
                format!("{who} failed while the game was loading it: {error}")
            }
            CauseKind::Change { target } => format!(
                "A change that {who} makes to {} could not be made. It may be made for \
                 another version, or another mod changes the same place.",
                match target {
                    Some(class) => format!("the class {class}"),
                    None => "the game".to_owned(),
                }
            ),
            CauseKind::Missing {
                class,
                member,
                of,
                game,
            } => {
                let what = match member {
                    Some(member) if member == "<init>()" => format!("a constructor of {class}"),
                    Some(member) => format!("{member} of {class}"),
                    None => format!("the class {class}"),
                };
                match owner(of, *game) {
                    Some(owner) => format!("{who} uses {what}, which {owner} does not have."),
                    None => format!("{who} uses {what}, which no installed mod has."),
                }
            }
            CauseKind::Outdated {
                interface,
                of,
                game,
            } => format!(
                "{who} lacks something that {interface} of {} asks for.",
                owner(of, *game).unwrap_or_else(|| "another mod".to_owned())
            ),
            CauseKind::NewerJava { needs, has } => {
                format!("{who} needs Java {needs}, and the game ran with Java {has}.")
            }
            CauseKind::DamagedFile { error } => {
                format!("{who} could not read a file, which may be its settings: {error}")
            }
            CauseKind::Running { threw: true } => format!("The error came from {who}."),
            CauseKind::Running { threw: false } => {
                format!("{who} was at work when the game crashed.")
            }
            CauseKind::Handling { what } => {
                format!("The game was working on {what}, which {who} adds.")
            }
            CauseKind::Overridden { dependency, .. } => format!(
                "An override makes the loader pass over what {who} says about {dependency}."
            ),
            CauseKind::OutOfMemory => "The game ran out of its memory.".to_owned(),
            CauseKind::NoMemoryForJava { message } => {
                format!("The computer has less free memory than the game was to get: {message}")
            }
            CauseKind::JavaOptions { message } => {
                format!("Java did not accept its options: {message}")
            }
            CauseKind::DiskFull => "The disk is full.".to_owned(),
            CauseKind::NoWindow { message } => {
                format!("The game could not open its window: {message}")
            }
            CauseKind::Native { library, graphics } => format!(
                "Java itself crashed in {library}{}.",
                if *graphics {
                    ", a part of the graphics driver"
                } else {
                    ""
                }
            ),
            CauseKind::Killed => "The system ended the game, which happens when the computer \
                                  runs out of memory."
                .to_owned(),
        }
    }
}

impl Fix {
    /// A sentence in English that says what to do.
    pub fn message(&self) -> String {
        match self {
            Fix::Update { name } => format!("Update {name}."),
            Fix::VersionFor { name, game } => {
                format!("Get the version of {name} that is made for {game}.")
            }
            Fix::Install { id, range } => format!("Install {}.", with_range(id, range)),
            Fix::SwitchOn { file } => format!("Switch {file} on."),
            Fix::Change { name, range } => {
                format!("Get another version of {}.", with_range(name, range))
            }
            Fix::LeaveOut { name } => format!("Remove {name}, or try the game without it."),
            Fix::KeepOne { files } => format!("Keep only one of {}.", files.join(" and ")),
            Fix::DownloadAgain { file } => format!("Remove {file} and add the mod again."),
            Fix::LookUpNeeded { name } => {
                format!("Look on the page of {name} for other mods it needs.")
            }
            Fix::ResetSettings { name } => format!(
                "Move the settings of {name} out of the config folder; it then makes new ones."
            ),
            Fix::RemoveOverride { rule } => format!("Remove the dependency override {rule}."),
            Fix::UseJava { major } => format!("Let the profile use Java {major}."),
            Fix::MoreMemory => "Give the game more memory.".to_owned(),
            Fix::LessMemory => "Give the game less memory.".to_owned(),
            Fix::CheckJavaOptions => {
                "Check the profile's options for Java, and its least and most memory.".to_owned()
            }
            Fix::FreeSpace => "Free some space on the disk.".to_owned(),
            Fix::GraphicsDriver => "Update the graphics driver.".to_owned(),
            Fix::CloseOthers => "Close other programs.".to_owned(),
        }
    }

    pub fn place(&self) -> Option<FixPlace> {
        match self {
            Fix::UseJava { .. } | Fix::MoreMemory | Fix::LessMemory => Some(FixPlace::Versions),
            Fix::CheckJavaOptions => Some(FixPlace::JavaOptions),
            Fix::FreeSpace | Fix::GraphicsDriver | Fix::CloseOthers => None,
            _ => Some(FixPlace::Mods),
        }
    }
}

fn with_range(name: &str, range: &str) -> String {
    if range.is_empty() || range == "*" {
        name.to_owned()
    } else {
        format!("{name} ({range})")
    }
}

/// How the game ended.
#[derive(Debug, Clone, Default)]
pub struct CrashRecord {
    /// What the crash report, or else the log, says.
    pub failures: Vec<Failure>,
    /// The crash report, if the game wrote one.
    pub report: Option<PathBuf>,
    /// The mod loader refused the mods.
    pub refused: bool,
    /// The system ended the game.
    pub killed: bool,
    /// The game's process id, by which Java names the file it writes when
    /// it crashes itself.
    pub pid: Option<u32>,
}

/// The mods of the game that crashed.
struct Mods {
    dir: PathBuf,
    index: ModIndex,
    check: Report,
    /// Jars by the entries they hold.
    holders: BTreeMap<String, Vec<String>>,
}

impl Launcher {
    /// Explain the crash of the game that was started from `prepared`.
    pub fn explain_crash(&self, prepared: &Prepared, record: CrashRecord) -> CrashExplanation {
        let env = self.mod_environment(prepared);
        let overrides = &self.config.dependency_overrides;
        explain_in(&self.game_dir(), env.as_ref(), overrides, record)
    }

    /// Explain a crash of `profile` some time after it, with the mods it
    /// has now.
    pub fn explain_profile_crash(
        &self,
        profile: &Profile,
        record: CrashRecord,
    ) -> Result<CrashExplanation, LauncherError> {
        let env = match self.expected_mod_environment(profile) {
            Ok(env) => Some(env),
            Err(LauncherError::NoModLoader(_)) => None,
            Err(e) => return Err(e),
        };
        let dir = self.game_dir_of(profile)?;
        Ok(explain_in(&dir, env.as_ref(), &profile.overrides(), record))
    }
}

fn explain_in(
    game_dir: &Path,
    env: Option<&Environment>,
    overrides: &Overrides,
    mut record: CrashRecord,
) -> CrashExplanation {
    let java_file = record
        .pid
        .map(|pid| game_dir.join(format!("hs_err_pid{pid}.log")));
    for failure in &mut record.failures {
        if matches!(failure.kind, FailureKind::Native { .. }) {
            let text = java_file.as_ref().and_then(|p| fs::read(p).ok());
            if let Some(text) = text {
                failure.frames = frames_of_java_crash(&String::from_utf8_lossy(&text));
            }
        }
    }
    let mods = env.map(|env| {
        let dir = game_dir.join("mods");
        let (index, unreadable) = scan_dir(&dir, env.loader).unwrap_or_default();
        Mods::new(dir, index, &unreadable, env, overrides, &record.failures)
    });
    let causes = explain(&record, mods.as_ref());
    CrashExplanation {
        error: record.failures.first().map(|f| f.summary.clone()),
        report: record.report,
        causes,
    }
}

/// Where a class is in a jar.
fn entry_of(class: &str) -> String {
    format!("{}.class", class.replace('.', "/"))
}

/// The folders of a jar in which another version of the mod that has
/// `class` would keep it, the closest first. The upper ones, like
/// `com/author/`, tell nothing.
fn packages_of(class: &str) -> Vec<String> {
    let parts: Vec<&str> = class.split('.').collect();
    let Some((_, folders)) = parts.split_last() else {
        return Vec::new();
    };
    let least = folders.len().clamp(2, 3);
    (least..=folders.len())
        .rev()
        .map(|n| format!("{}/", folders[..n].join("/")))
        .collect()
}

/// Whether `class` belongs to the game, the loader or a library they
/// bring along, so that no mod is looked for.
fn is_of_game(class: &str) -> bool {
    const PACKAGES: [&str; 13] = [
        "net.minecraft.",
        "com.mojang.",
        "net.fabricmc.loader.",
        "net.neoforged.",
        "net.minecraftforge.",
        "cpw.mods.",
        "org.spongepowered.asm.",
        "com.llamalad7.mixinextras.",
        "org.lwjgl.",
        "org.slf4j.",
        "org.apache.logging.",
        "it.unimi.dsi.fastutil.",
        "io.netty.",
    ];
    PACKAGES.iter().any(|p| class.starts_with(p))
}

/// Mods whose code stands in nearly every stack trace because others go
/// through them.
fn is_go_between(id: &str) -> bool {
    matches!(
        id,
        "fabric-api"
            | "fabric"
            | "fabric-language-kotlin"
            | "kotlinforforge"
            | "forgified_fabric_api"
    )
}

/// Ids the game itself has.
fn is_builtin(id: &str) -> bool {
    matches!(
        id,
        "minecraft"
            | "neoforge"
            | "fabricloader"
            | "fabric-loader"
            | "java"
            | "mixinextras"
            | "fml"
    )
}

impl Mods {
    fn new(
        dir: PathBuf,
        index: ModIndex,
        unreadable: &[(String, ScanError)],
        env: &Environment,
        overrides: &Overrides,
        failures: &[Failure],
    ) -> Mods {
        let mut entries = BTreeSet::new();
        let mut class = |c: &str| {
            if !is_of_game(c) {
                entries.insert(entry_of(c));
            }
        };
        let mut others = Vec::new();
        for failure in failures {
            for frame in failure.frames.iter().filter(|f| f.mod_id.is_none()) {
                class(&frame.class);
            }
            match &failure.kind {
                FailureKind::NewerJava { class: c, .. }
                | FailureKind::MissingClass { class: c }
                | FailureKind::MissingMember { class: c, .. } => class(c),
                FailureKind::MissingOverride {
                    class: c,
                    interface,
                } => {
                    class(c);
                    class(interface);
                }
                FailureKind::Mixin { target: Some(c) } => class(c),
                _ => {}
            }
            if let FailureKind::MissingClass { class } = &failure.kind {
                others.extend(packages_of(class));
            }
            for named in &failure.named {
                if let NamedMod::Mixin { config, .. } = named {
                    others.push(config.clone());
                }
            }
        }
        entries.extend(others);
        Mods {
            holders: jars_with(&dir, env.loader, &entries),
            check: check_with(&index, unreadable, env, overrides),
            index,
            dir,
        }
    }

    /// The jar `file` as a mod: the one with `id` in it, or its own.
    fn of_file(&self, file: &str, id: Option<&str>) -> CrashMod {
        let jar = self.index.get(file);
        let with_id = |id: &str| {
            let jar = jar?;
            jar.mods.iter().find(|m| m.ids().any(|i| i == id))
        };
        // Of a jar inside the jar, the player knows only the outer one.
        let found = id.and_then(with_id).or_else(|| jar?.mods.first());
        CrashMod {
            name: found
                .map(|m| m.name.clone().unwrap_or_else(|| m.id.clone()))
                .unwrap_or_else(|| file.to_owned()),
            id: found.map(|m| m.id.clone()),
            version: found.and_then(|m| m.version.clone()),
            file: Some(file.to_owned()),
        }
    }

    /// The mod with this id: a jar's own, or one that a jar brings along.
    fn by_id(&self, id: &str) -> Option<CrashMod> {
        let jars = self.index.jars();
        // Mixin and NeoForge write some ids with `_` for `-`.
        let same = |other: &str| other == id || other.replace('-', "_") == id;
        let own = jars.iter().find(|j| j.jar.own_ids().any(same));
        let jar = own.or_else(|| jars.iter().find(|j| j.jar.ids().any(same)))?;
        Some(self.of_file(&jar.file, Some(id)))
    }

    /// The mod whose jar holds `class`.
    fn by_class(&self, class: &str) -> Option<CrashMod> {
        self.by_entry(&entry_of(class))
    }

    fn by_entry(&self, entry: &str) -> Option<CrashMod> {
        let files = self.holders.get(entry)?;
        Some(self.of_file(files.first()?, None))
    }

    fn by_name(&self, named: &NamedMod) -> Option<CrashMod> {
        match named {
            NamedMod::Id(id) => self.by_id(id),
            NamedMod::Mixin { config, id } => id
                .as_ref()
                .and_then(|id| self.by_id(id))
                .or_else(|| self.by_entry(config)),
        }
    }

    fn of_frame(&self, frame: &Frame) -> Option<CrashMod> {
        match &frame.mod_id {
            Some(id) if is_builtin(id) => None,
            Some(id) => self.by_id(id),
            None => self.by_class(&frame.class),
        }
    }

    /// The mods in a stack trace, the closest to the error first, and
    /// whether the first is where the error came from.
    fn in_frames(&self, failure: &Failure) -> (Vec<CrashMod>, bool) {
        let mut out: Vec<CrashMod> = Vec::new();
        let mut threw = false;
        // The loader's own code looks for a class that is missing.
        let frames = failure
            .frames
            .iter()
            .skip_while(|f| f.mod_id.is_none() && is_loader(&f.class));
        for (i, frame) in frames.enumerate() {
            let Some(found) = self.of_frame(frame) else {
                continue;
            };
            let go_between = found.id.as_deref().is_some_and(is_go_between);
            if (go_between && i > 0) || out.contains(&found) {
                continue;
            }
            threw |= i == 0;
            out.push(found);
        }
        (out, threw)
    }

    /// The mod whose code uses `class` (and `member` of it), which is not
    /// there. `caller` is where the error came from, if that is a mod's
    /// code. That can be another mod: the loader changes classes of the
    /// game to what the mods want, and those of another mod can be loaded
    /// first.
    fn user_of(
        &self,
        class: &str,
        member: Option<&str>,
        caller: Option<&CrashMod>,
    ) -> Option<CrashMod> {
        if member.is_some() && caller.is_some() {
            return caller.cloned();
        }
        let member = member.map(|m| m.trim_end_matches("()"));
        let files = jars_using(&self.dir, self.check.environment.loader, class, member);
        // The one that has the class mentions it too.
        let has = self.holders.get(&entry_of(class));
        let mut users = files
            .iter()
            .filter(|f| has.is_none_or(|has| !has.contains(f)))
            .map(|f| self.of_file(f, None));
        match caller {
            Some(caller) if users.clone().any(|u| u == *caller) => Some(caller.clone()),
            // Which of several it was is not known.
            _ => match (users.next(), users.next()) {
                (Some(user), None) => Some(user),
                _ => caller.cloned(),
            },
        }
    }

    fn game(&self) -> String {
        let env = &self.check.environment;
        match &env.minecraft {
            Some(version) => format!("Minecraft {version}"),
            None => "this version of Minecraft".to_owned(),
        }
    }
}

fn is_loader(class: &str) -> bool {
    ["net.fabricmc.loader.", "cpw.mods.", "net.neoforged.fml."]
        .iter()
        .any(|p| class.starts_with(p))
}

/// The causes of a crash, those in the record first.
fn explain(record: &CrashRecord, mods: Option<&Mods>) -> Vec<CrashCause> {
    let mut out: Vec<CrashCause> = Vec::new();
    if let Some(mods) = mods {
        if record.refused
            || record
                .failures
                .iter()
                .any(|f| f.kind == FailureKind::Refused)
        {
            out.extend(unfit(mods, Basis::Record));
        }
    }
    let known_refusal = !out.is_empty();
    for failure in &record.failures {
        let causes = match (failure.kind == FailureKind::Refused, known_refusal) {
            (true, true) => continue,
            _ => of_failure(failure, mods),
        };
        for cause in causes {
            // NeoForge can list one reason for several mods.
            if !out.contains(&cause) {
                out.push(cause);
            }
        }
    }
    if out.is_empty() && record.killed {
        out.push(CrashCause {
            basis: Basis::Guess,
            who: None,
            also: Vec::new(),
            what: CauseKind::Killed,
            fixes: vec![Fix::CloseOthers, Fix::LessMemory],
        });
    }
    if let Some(mods) = mods {
        // The loader took them, but the error may still come from it.
        if out.iter().all(|c| c.basis == Basis::Guess) {
            out.extend(unfit(mods, Basis::Guess));
        }
        let overridden = overridden(&out, mods);
        out.extend(overridden);
    }
    out.sort_by_key(|c| c.basis);
    out
}

/// The errors of the mods check, as causes. A mod that several others miss
/// is told once.
fn unfit(mods: &Mods, basis: Basis) -> Vec<CrashCause> {
    let mut out: Vec<CrashCause> = Vec::new();
    let errors = mods.check.problems.iter();
    for problem in errors.filter(|p| p.severity == Severity::Error) {
        let who = mods.of_file(&problem.file, problem.mod_id.as_deref());
        if let Issue::Missing { id, range, .. } = &problem.issue {
            let same = out.iter_mut().find_map(|c| match &c.what {
                CauseKind::Mods { problem } => match &problem.issue {
                    Issue::Missing {
                        id: i, range: r, ..
                    } if i == id => Some((r == range, c)),
                    _ => None,
                },
                _ => None,
            });
            if let Some((same_range, cause)) = same {
                let first = cause.who.as_ref().map(|w| &w.name);
                if first != Some(&who.name) && !cause.also.contains(&who.name) {
                    cause.also.push(who.name);
                }
                cause.fixes.retain_mut(|fix| match fix {
                    Fix::Install { range, .. } => {
                        if !same_range {
                            range.clear();
                        }
                        true
                    }
                    _ => cause.also.is_empty(),
                });
                continue;
            }
        }
        out.push(CrashCause {
            basis,
            fixes: fixes_of(problem, &who.name, mods),
            who: Some(who),
            also: Vec::new(),
            what: CauseKind::Mods {
                problem: problem.clone(),
            },
        });
    }
    out
}

fn fixes_of(problem: &Problem, name: &str, mods: &Mods) -> Vec<Fix> {
    let name = name.to_owned();
    let other = |id: &str| mods.by_id(id).map_or_else(|| id.to_owned(), |m| m.name);
    let leave_out = Fix::LeaveOut { name: name.clone() };
    match &problem.issue {
        Issue::Missing { off, .. } if !off.is_empty() => vec![
            Fix::SwitchOn {
                file: off[0].clone(),
            },
            leave_out,
        ],
        Issue::Missing { id, range, .. } => vec![
            Fix::Install {
                id: id.clone(),
                range: range.clone(),
            },
            leave_out,
        ],
        Issue::WrongVersion { id, range, .. } => match id.as_str() {
            id if is_builtin(id) => vec![
                Fix::VersionFor {
                    name,
                    game: mods.game(),
                },
                leave_out,
            ],
            id => vec![
                Fix::Change {
                    name: other(id),
                    range: range.clone(),
                },
                Fix::Update { name },
            ],
        },
        Issue::Incompatible { id, .. } => vec![
            Fix::Update { name: name.clone() },
            Fix::Update { name: other(id) },
            Fix::KeepOne {
                files: vec![name, other(id)],
            },
        ],
        Issue::LanguageLoader { name: loader, .. } if !is_builtin(loader) => {
            vec![Fix::LookUpNeeded { name }, leave_out]
        }
        Issue::Duplicate { files, .. } => {
            let mut all = vec![problem.file.clone()];
            all.extend(files.iter().cloned());
            vec![Fix::KeepOne { files: all }]
        }
        Issue::Unreadable { .. } => vec![Fix::DownloadAgain {
            file: problem.file.clone(),
        }],
        _ => vec![
            Fix::VersionFor {
                name,
                game: mods.game(),
            },
            leave_out,
        ],
    }
}

/// A mod that only the record knows.
fn unknown(named: &NamedMod) -> CrashMod {
    let name = match named {
        NamedMod::Id(id) | NamedMod::Mixin { id: Some(id), .. } => id,
        NamedMod::Mixin { config, id: None } => config,
    };
    CrashMod {
        name: name.clone(),
        id: None,
        version: None,
        file: None,
    }
}

fn of_failure(failure: &Failure, mods: Option<&Mods>) -> Vec<CrashCause> {
    let record = |who: Option<CrashMod>, what, fixes| CrashCause {
        basis: Basis::Record,
        who,
        also: Vec::new(),
        what,
        fixes,
    };
    // What is not about any one mod.
    let message = failure.summary.clone();
    let general = match &failure.kind {
        FailureKind::OutOfMemory => Some((CauseKind::OutOfMemory, vec![Fix::MoreMemory])),
        FailureKind::NoMemoryForJava => Some((
            CauseKind::NoMemoryForJava {
                message: message.clone(),
            },
            vec![Fix::LessMemory, Fix::CloseOthers],
        )),
        FailureKind::JavaOptions(message) => Some((
            CauseKind::JavaOptions {
                message: message.clone(),
            },
            vec![Fix::CheckJavaOptions],
        )),
        FailureKind::DiskFull => Some((CauseKind::DiskFull, vec![Fix::FreeSpace])),
        FailureKind::NoWindow => Some((
            CauseKind::NoWindow {
                message: message.clone(),
            },
            vec![Fix::GraphicsDriver],
        )),
        FailureKind::Native { library } => {
            let graphics = is_graphics_driver(library);
            let fixes = if graphics {
                vec![Fix::GraphicsDriver]
            } else {
                Vec::new()
            };
            let library = library.clone();
            Some((CauseKind::Native { library, graphics }, fixes))
        }
        _ => None,
    };
    if let Some((what, fixes)) = general {
        let mut out = vec![record(None, what, fixes)];
        if let (Some(mods), FailureKind::OutOfMemory | FailureKind::Native { .. }) =
            (mods, &failure.kind)
        {
            out.extend(running(failure, mods, &[]).into_iter().take(1));
        }
        return out;
    }
    let named: Vec<CrashMod> = failure
        .named
        .iter()
        // The game's own mixins and those of the loader.
        .filter(|n| !matches!(n, NamedMod::Id(id) if is_builtin(id)))
        .map(|n| {
            mods.and_then(|m| m.by_name(n))
                .unwrap_or_else(|| unknown(n))
        })
        .collect();
    if failure.kind == FailureKind::Refused {
        return vec![record(
            named.first().cloned(),
            CauseKind::Refused { message },
            Vec::new(),
        )];
    }
    let Some(mods) = mods else {
        return named
            .into_iter()
            .map(|who| {
                record(
                    Some(who),
                    CauseKind::FailedToLoad {
                        error: message.clone(),
                    },
                    vec![],
                )
            })
            .collect();
    };

    let (in_frames, threw) = mods.in_frames(failure);
    let caller = in_frames.first().filter(|_| threw);
    let mut out = Vec::new();
    if let Some((who, what, fixes)) = exact(failure, caller, mods) {
        out.push(record(who, what, fixes));
    } else {
        for who in &named {
            let (what, fixes) = load_failure(failure, who, mods);
            out.push(record(Some(who.clone()), what, fixes));
        }
    }
    let known: Vec<CrashMod> = out
        .iter()
        .filter_map(|c| c.who.clone())
        .chain(named)
        .collect();
    out.extend(running(failure, mods, &known));
    for what in &failure.handled {
        let id = what.split(':').next().unwrap_or(what);
        let Some(who) = mods.by_id(id) else { continue };
        if out.iter().all(|c| c.who.as_ref() != Some(&who)) {
            out.push(CrashCause {
                basis: Basis::Guess,
                fixes: tries(&who),
                who: Some(who),
                also: Vec::new(),
                what: CauseKind::Handling { what: what.clone() },
            });
        }
    }
    out
}

/// Fixes for a mod that is at fault in no known way.
fn tries(who: &CrashMod) -> Vec<Fix> {
    let name = who.name.clone();
    vec![Fix::Update { name: name.clone() }, Fix::LeaveOut { name }]
}

/// Errors that say exactly what does not fit, and the mod it is about.
fn exact(
    failure: &Failure,
    caller: Option<&CrashMod>,
    mods: &Mods,
) -> Option<(Option<CrashMod>, CauseKind, Vec<Fix>)> {
    let update = |m: &CrashMod| Fix::Update {
        name: m.name.clone(),
    };
    let version_for_game = |m: &CrashMod| Fix::VersionFor {
        name: m.name.clone(),
        game: mods.game(),
    };
    // Whose the class is: a mod's, or the game's.
    let owner = |class: &str| (mods.by_class(class), is_of_game(class));
    match &failure.kind {
        FailureKind::NewerJava { class, needs, has } => {
            let who = mods.by_class(class);
            let mut fixes = vec![Fix::UseJava { major: *needs }];
            fixes.extend(who.as_ref().map(version_for_game));
            let (needs, has) = (*needs, *has);
            Some((who, CauseKind::NewerJava { needs, has }, fixes))
        }
        FailureKind::MissingClass { class } | FailureKind::MissingMember { class, .. } => {
            let member = match &failure.kind {
                FailureKind::MissingMember { member, .. } => Some(member.clone()),
                _ => None,
            };
            let (mut of, game) = owner(class);
            // A class that is there and still not found says something
            // else, as does a mod that misses its own.
            if member.is_none() && of.is_some() {
                return None;
            }
            let who = mods.user_of(class, member.as_deref(), caller)?;
            if member.is_none() && !game {
                // Another version of an installed mod can have it.
                of = packages_of(class).iter().find_map(|p| mods.by_entry(p));
            }
            if of.as_ref() == Some(&who) {
                return None;
            }
            let mut fixes = match (&of, game) {
                (Some(of), _) => vec![update(&who), update(of)],
                (None, true) => vec![version_for_game(&who)],
                (None, false) => vec![
                    Fix::LookUpNeeded {
                        name: who.name.clone(),
                    },
                    update(&who),
                ],
            };
            fixes.push(Fix::LeaveOut {
                name: who.name.clone(),
            });
            let class = class.clone();
            let what = CauseKind::Missing {
                class,
                member,
                of,
                game,
            };
            Some((Some(who), what, fixes))
        }
        FailureKind::MissingOverride { class, interface } => {
            let who = mods.by_class(class)?;
            let (of, game) = owner(interface);
            if of.as_ref() == Some(&who) {
                return None;
            }
            let mut fixes = match &of {
                Some(of) => vec![update(&who), update(of)],
                None => vec![version_for_game(&who)],
            };
            fixes.push(Fix::LeaveOut {
                name: who.name.clone(),
            });
            let interface = interface.clone();
            Some((
                Some(who),
                CauseKind::Outdated {
                    interface,
                    of,
                    game,
                },
                fixes,
            ))
        }
        _ => None,
    }
}

/// What a mod that the record names did not manage.
fn load_failure(failure: &Failure, who: &CrashMod, mods: &Mods) -> (CauseKind, Vec<Fix>) {
    let error = failure.summary.clone();
    match &failure.kind {
        FailureKind::Mixin { target } => {
            let name = who.name.clone();
            let of = target.as_ref().and_then(|t| mods.by_class(t));
            let mut fixes = match of.filter(|of| of != who) {
                // It changes another mod.
                Some(of) => vec![
                    Fix::Update { name: name.clone() },
                    Fix::Update { name: of.name },
                ],
                None => vec![Fix::VersionFor {
                    name: name.clone(),
                    game: mods.game(),
                }],
            };
            fixes.push(Fix::LeaveOut { name });
            let target = target.clone();
            (CauseKind::Change { target }, fixes)
        }
        FailureKind::DamagedData => {
            let mut fixes = vec![Fix::ResetSettings {
                name: who.name.clone(),
            }];
            fixes.extend(tries(who));
            (CauseKind::DamagedFile { error }, fixes)
        }
        _ => (CauseKind::FailedToLoad { error }, tries(who)),
    }
}

/// Guesses: the mods whose code was running, without those in `known`.
fn running(failure: &Failure, mods: &Mods, known: &[CrashMod]) -> Vec<CrashCause> {
    let (found, threw) = mods.in_frames(failure);
    let guess = |(i, who): (usize, CrashMod)| {
        let threw = threw && i == 0;
        let (what, mut fixes) = match &failure.kind {
            FailureKind::DamagedData if threw => load_failure(failure, &who, mods),
            _ => (CauseKind::Running { threw }, tries(&who)),
        };
        if fixes.is_empty() {
            fixes = tries(&who);
        }
        CrashCause {
            basis: Basis::Guess,
            who: Some(who),
            also: Vec::new(),
            what,
            fixes,
        }
    };
    let guesses = found.into_iter().enumerate().take(MAX_GUESSES);
    guesses
        .filter(|(_, who)| !known.contains(who))
        .map(guess)
        .collect()
}

/// Overrides that make the loader accept what one of the mods in `causes`
/// says does not fit.
fn overridden(causes: &[CrashCause], mods: &Mods) -> Vec<CrashCause> {
    let mut out: Vec<CrashCause> = Vec::new();
    for used in mods
        .check
        .overrides
        .iter()
        .filter(|o| !o.dropped.is_empty())
    {
        let rule = used.what.to_string();
        let who = causes.iter().filter_map(|c| c.who.as_ref()).find(|who| {
            let file = who.file.as_deref();
            used.dropped.iter().any(|d| Some(d.file.as_str()) == file)
        });
        if let Some(who) = who {
            out.push(CrashCause {
                basis: Basis::Guess,
                who: Some(who.clone()),
                also: Vec::new(),
                what: CauseKind::Overridden {
                    rule: rule.clone(),
                    dependency: used.what.dependency.clone(),
                },
                fixes: vec![Fix::RemoveOverride { rule }],
            });
        }
    }
    out
}

/// Whether Java crashed in a part of a graphics driver: NVIDIA's, AMD's,
/// Intel's and Mesa's.
fn is_graphics_driver(library: &str) -> bool {
    const PARTS: [&str; 19] = [
        "nvoglv",
        "nvwgf",
        "nvd3d",
        "libnvidia",
        "libglx_nvidia",
        "libegl_nvidia",
        "atio",
        "atig",
        "amdvlk",
        "amdxx",
        "ig4",
        "ig7",
        "ig8",
        "ig9",
        "ig1",
        "igxe",
        "libgallium",
        "iris_dri",
        "radeonsi",
    ];
    let name = library.to_ascii_lowercase();
    PARTS.iter().any(|p| name.starts_with(p))
        || [
            "libgl.",
            "libegl.",
            "libglx",
            "opengl32",
            "applemetalopengl",
            "libgldriver",
        ]
        .iter()
        .any(|p| name.starts_with(p))
}

#[cfg(test)]
mod tests;
