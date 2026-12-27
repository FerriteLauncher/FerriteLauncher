//! Check the mods of a `mods` folder the way the loader will.
//!
//! [`check`] takes a [`ModIndex`] (what each jar declares, from
//! [`crate::scan`]) and the [`Environment`] the game runs in (Minecraft,
//! loader, FancyModLoader and Java versions) and reports, for every mod:
//!
//! - required mods that are missing, or present only at versions outside
//!   the declared range (Minecraft, the loader and Java included);
//! - mods declared incompatible (Fabric `breaks`, NeoForge
//!   `incompatible`) or discouraged (`conflicts`, `discouraged`) that are
//!   present in the declared range;
//! - recommended and optional mods that are missing (as warnings and
//!   information);
//! - jars for another loader, jars that are no mod at all, jars that
//!   cannot be read, and two jars with the same mod;
//! - NeoForge language loader (`modLoader` / `loaderVersion`) ranges.
//!
//! A requirement is met when any copy of the mod (its own jar, a jar
//! bundled in another mod, or a `provides` alias) fits the range. Of the
//! bundled copies of one mod, only the one the loader loads (a jar's own
//! copy, else the newest) has its own relations checked. The same finding
//! for several mods of one jar is reported once. When a version or range
//! cannot be compared, the result says so instead of guessing.
//!
//! Dependency overrides (see `ferrite_profile::dep_override`) are applied the way
//! the loaders apply them: a relation a mod declares on an overridden id
//! is not checked, and the report says which overrides took effect (and
//! where NeoForge keeps the declared load order).
//!
//! This module does no I/O.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt;

use crate::scan::{
    IndexedJar, MIXIN_EXTRAS, ModIndex, ModLoader, Ordering, Relation, RelationKind, ScanError,
    Side, VersionRange, builtin_ids,
};
use crate::version::{compare, fabric_minecraft_version};
use ferrite_profile::dep_override::{DependencyOverride, Overrides};
use serde::Serialize;

/// The game the mods are checked against. `None` means unknown, and
/// requirements on it are reported as not checked.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Environment {
    pub loader: ModLoader,
    /// Minecraft version id (`1.21.1`, `1.21-pre1`, `24w14a`).
    pub minecraft: Option<String>,
    /// Fabric Loader or NeoForge version.
    pub loader_version: Option<String>,
    /// The version `javafml` answers with (NeoForge only), which language
    /// loader ranges are checked against. FancyModLoader 11.0.15 says 11.0.
    pub fml_version: Option<String>,
    /// The version of MixinExtras that the loader brings along.
    pub mixin_extras: Option<String>,
    /// Java major version.
    pub java: Option<u32>,
    /// The kind of game: [`Side::Client`] or [`Side::Server`]. Relations
    /// declared for the other side are not checked.
    #[serde(serialize_with = "side_name")]
    pub side: Side,
}

fn side_name<S: serde::Serializer>(side: &Side, s: S) -> Result<S::Ok, S::Error> {
    s.serialize_str(side.name())
}

impl Environment {
    pub fn new(loader: ModLoader) -> Self {
        Self {
            loader,
            minecraft: None,
            loader_version: None,
            fml_version: None,
            mixin_extras: None,
            java: None,
            side: Side::Client,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Severity {
    /// The loader refuses to start, or the mod cannot work.
    Error,
    /// The loader warns, or the result could not be checked.
    Warning,
    /// Nothing is wrong; something optional is missing.
    Info,
}

impl Severity {
    pub fn name(self) -> &'static str {
        match self {
            Severity::Error => "error",
            Severity::Warning => "warning",
            Severity::Info => "info",
        }
    }
}

impl fmt::Display for Severity {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.name())
    }
}

/// One copy of a mod id that was found.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Found {
    /// The jar it is in; `None` for what the game itself provides
    /// (Minecraft, the loader, Java).
    pub file: Option<String>,
    /// Display name (`fabric-api`, `Minecraft`, `NeoForge`, ...).
    pub name: String,
    pub version: Option<String>,
    /// Bundled inside another mod's jar.
    pub bundled: bool,
}

impl fmt::Display for Found {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.name)?;
        match &self.version {
            Some(v) => write!(f, " {v}")?,
            None => f.write_str(" (version unknown)")?,
        }
        if let Some(file) = &self.file {
            if self.bundled {
                write!(f, " (bundled in {file})")?;
            } else {
                write!(f, " ({file})")?;
            }
        }
        Ok(())
    }
}

fn relation_name<S: serde::Serializer>(kind: &RelationKind, s: S) -> Result<S::Ok, S::Error> {
    s.serialize_str(kind.name())
}

/// What is wrong.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Issue {
    /// A required mod is not installed.
    Missing {
        id: String,
        range: String,
        /// Jars that could not be read and that say nothing about which
        /// mods they hold, so that one of them may be it.
        #[serde(skip_serializing_if = "Vec::is_empty")]
        unread: Vec<String>,
        /// Jars that have it and are switched off.
        #[serde(skip_serializing_if = "Vec::is_empty")]
        off: Vec<String>,
    },
    /// A recommended mod is not installed.
    RecommendedMissing { id: String, range: String },
    /// An optional mod is not installed.
    OptionalMissing { id: String, range: String },
    /// The mod is installed, but no copy fits the range.
    WrongVersion {
        #[serde(serialize_with = "relation_name")]
        relation: RelationKind,
        id: String,
        range: String,
        found: Vec<Found>,
    },
    /// A mod declared incompatible is installed in the range.
    Incompatible {
        id: String,
        range: String,
        found: Vec<Found>,
    },
    /// A mod declared discouraged is installed in the range.
    Discouraged {
        id: String,
        range: String,
        found: Vec<Found>,
    },
    /// The version or the range could not be compared.
    Unchecked {
        #[serde(serialize_with = "relation_name")]
        relation: RelationKind,
        id: String,
        range: String,
        found: Vec<Found>,
        reason: String,
        /// Jars that seem to have it and could not be read.
        #[serde(skip_serializing_if = "Vec::is_empty")]
        unread: Vec<String>,
    },
    /// The mod requires MixinExtras, which NeoForge brings along but not
    /// under a mod id, so that it refuses to start.
    LibraryOnly {
        id: String,
        range: String,
        /// The version it runs with, when that is known.
        version: Option<String>,
    },
    /// What mods ask of `name` could not be checked, as its installed
    /// version is not known. This is about the game and not about a jar:
    /// the finding's file is `name` as well, and there is one for all mods.
    GameVersionUnknown { name: String, mods: Vec<String> },
    /// The jar's mods file asks for a language loader that is missing or
    /// outside the range.
    LanguageLoader {
        name: String,
        range: String,
        found: Option<Found>,
    },
    /// A jar for other loaders, which this loader does not load.
    WrongLoader { loaders: Vec<String> },
    /// A Forge `mods.toml`-only jar on NeoForge for Minecraft 1.20.5 or
    /// later, which reads only `neoforge.mods.toml`.
    ForgeMod,
    /// A jar with no mod metadata for any known loader.
    NotAMod,
    /// The jar could not be read.
    Unreadable { error: String },
    /// The mod is read, but the loader does not accept what its mods file
    /// says about other mods.
    BadDependencies { error: String },
    /// The jar's mod is also the own mod of other jars.
    Duplicate { id: String, files: Vec<String> },
}

/// One finding, about one jar (and one of its mods, when it is about a
/// mod rather than the file).
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Problem {
    pub severity: Severity,
    /// The jar, or the part of the game in
    /// [`Issue::GameVersionUnknown`].
    pub file: String,
    /// The mod that declared the relation.
    pub mod_id: Option<String>,
    /// Other mods of the same jar (usually bundled ones) with the same
    /// finding, which is reported once.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub also: Vec<String>,
    #[serde(flatten)]
    pub issue: Issue,
}

fn with_range(id: &str, range: &str) -> String {
    if range == "*" || range.is_empty() {
        id.to_owned()
    } else {
        format!("{id} {range}")
    }
}

fn list(found: &[Found]) -> String {
    found
        .iter()
        .map(Found::to_string)
        .collect::<Vec<_>>()
        .join(", ")
}

impl Problem {
    fn unknown_game(severity: Severity, name: &str, by: String) -> Self {
        Problem {
            severity,
            file: name.to_owned(),
            mod_id: None,
            also: Vec::new(),
            issue: Issue::GameVersionUnknown {
                name: name.to_owned(),
                mods: vec![by],
            },
        }
    }

    /// One line in English, without the file and mod (callers group by
    /// those).
    pub fn message(&self) -> String {
        match &self.issue {
            Issue::Missing { id, range, off, .. } if !off.is_empty() => format!(
                "requires {}, which is switched off ({})",
                with_range(id, range),
                off.join(", ")
            ),
            Issue::Missing {
                id, range, unread, ..
            } if unread.is_empty() => {
                format!("requires {}, which is not installed", with_range(id, range))
            }
            Issue::Missing {
                id, range, unread, ..
            } => format!(
                "requires {}, which was not found; it may be in a file that could not be read: {}",
                with_range(id, range),
                unread.join(", ")
            ),
            Issue::RecommendedMissing { id, range } => {
                format!(
                    "recommends {}, which is not installed",
                    with_range(id, range)
                )
            }
            Issue::OptionalMissing { id, range } => {
                format!(
                    "can use {} (optional, not installed)",
                    with_range(id, range)
                )
            }
            Issue::WrongVersion {
                relation,
                id,
                range,
                found,
            } => {
                let verb = match relation {
                    RelationKind::Recommended => "recommends",
                    RelationKind::Optional => "works with",
                    _ => "requires",
                };
                format!(
                    "{verb} {}, but {} is installed",
                    with_range(id, range),
                    list(found)
                )
            }
            Issue::Incompatible { id, range, found } => format!(
                "is incompatible with {}, and {} is installed",
                with_range(id, range),
                list(found)
            ),
            Issue::Discouraged { id, range, found } => format!(
                "should not be used with {}, and {} is installed",
                with_range(id, range),
                list(found)
            ),
            Issue::Unchecked {
                relation,
                id,
                range,
                found,
                reason,
                ..
            } => {
                let what = match relation {
                    RelationKind::Required => "required",
                    RelationKind::Recommended => "recommended",
                    RelationKind::Optional => "optional",
                    RelationKind::Breaks => "incompatible",
                    RelationKind::Conflicts => "discouraged",
                };
                let found = if found.is_empty() {
                    String::new()
                } else {
                    format!(" (installed: {})", list(found))
                };
                format!(
                    "{what} {}{found} could not be checked: {reason}",
                    with_range(id, range)
                )
            }
            Issue::LibraryOnly { id, range, version } => format!(
                "requires the mod {}; NeoForge has MixinExtras{} only as a library, not as a \
                 mod, and refuses to start",
                with_range(id, range),
                version
                    .as_ref()
                    .map(|v| format!(" {v}"))
                    .unwrap_or_default()
            ),
            Issue::GameVersionUnknown { mods, .. } => format!(
                "the installed version is not known, so what {} of it was not checked",
                match mods.as_slice() {
                    [one] => format!("{one} asks"),
                    more => format!("{} mods ask", more.len()),
                }
            ),
            Issue::LanguageLoader { name, range, found } => match found {
                Some(f) => format!(
                    "needs language loader {}, but {f} is installed",
                    with_range(name, range)
                ),
                None => format!(
                    "needs language loader {}, which is not installed",
                    with_range(name, range)
                ),
            },
            Issue::WrongLoader { loaders } => format!(
                "is a mod for {}, not for this loader, and will not be loaded",
                loaders.join(" / ")
            ),
            Issue::ForgeMod => "has only META-INF/mods.toml (a Forge mod); NeoForge for \
                 Minecraft 1.20.5 and later does not load it"
                .to_owned(),
            Issue::NotAMod => "has no mod metadata for any known loader".to_owned(),
            Issue::Unreadable { error } => format!("could not be read: {error}"),
            Issue::BadDependencies { error } => {
                format!("declares dependencies that the loader cannot read: {error}")
            }
            Issue::Duplicate { id, files } => format!(
                "contains mod {id}, which {} also contain{}; the loader refuses two copies",
                files.join(", "),
                if files.len() == 1 { "s" } else { "" }
            ),
        }
    }
}

impl fmt::Display for Problem {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}: {}", self.severity, self.file)?;
        if let Some(id) = &self.mod_id {
            write!(f, " [{id}]")?;
        }
        write!(f, " {}", self.message())
    }
}

/// A mod found in a jar.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct CheckedMod {
    pub id: String,
    pub version: Option<String>,
    pub name: Option<String>,
    pub bundled: bool,
}

/// One jar of the folder and the mods in it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct CheckedJar {
    pub file: String,
    pub mods: Vec<CheckedMod>,
}

/// What an override did to one relation.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Effect {
    /// Not checked, and gone from the loader's view.
    Dropped,
    /// Not checked, but the load order it declared is kept (NeoForge,
    /// when the other mod is installed).
    OrderKept,
}

/// A relation that an override changed.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Dropped {
    pub file: String,
    #[serde(serialize_with = "relation_name")]
    pub relation: RelationKind,
    pub range: String,
    pub effect: Effect,
}

/// What one dependency override did.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct OverrideUse {
    #[serde(rename = "override")]
    pub what: DependencyOverride,
    /// The relations it changed, in file order.
    pub dropped: Vec<Dropped>,
    /// Whether the mod it is for is installed (and loaded).
    pub mod_installed: bool,
    /// Whether the mod it names is installed, or provided by the game.
    pub dependency_installed: bool,
}

impl OverrideUse {
    /// A sentence about an override that does nothing or that the loader
    /// complains about, or `None` when it works quietly.
    pub fn note(&self, loader: ModLoader) -> Option<String> {
        let o = &self.what;
        if !self.mod_installed {
            return Some(format!(
                "{} is not installed, so the override {o} does nothing{}",
                o.mod_id,
                if loader == ModLoader::NeoForge {
                    " (NeoForge warns about it at start)"
                } else {
                    ""
                }
            ));
        }
        if self.dropped.is_empty() {
            return Some(format!(
                "{} declares nothing about {}, so the override {o} does nothing",
                o.mod_id, o.dependency
            ));
        }
        if !self.dependency_installed && loader == ModLoader::NeoForge {
            return Some(format!(
                "{} is not installed; NeoForge warns at start that the override {o} names an \
                 unknown mod, but loads {} without it",
                o.dependency, o.mod_id
            ));
        }
        None
    }
}

/// The result of [`check`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Report {
    pub environment: Environment,
    /// Every jar, in file name order (unreadable ones with no mods).
    pub jars: Vec<CheckedJar>,
    /// Ordered by file, then severity.
    pub problems: Vec<Problem>,
    /// The dependency overrides and what each did, in override order.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub overrides: Vec<OverrideUse>,
}

impl Report {
    pub fn count(&self, severity: Severity) -> usize {
        self.problems
            .iter()
            .filter(|p| p.severity == severity)
            .count()
    }

    pub fn has_errors(&self) -> bool {
        self.count(Severity::Error) > 0
    }

    /// Problems of `severity` or worse.
    pub fn at_least(&self, severity: Severity) -> impl Iterator<Item = &Problem> {
        self.problems.iter().filter(move |p| p.severity <= severity)
    }

    /// Problems about `file`, in report order.
    pub fn for_file<'a>(&'a self, file: &'a str) -> impl Iterator<Item = &'a Problem> {
        self.problems.iter().filter(move |p| p.file == file)
    }

    /// `"2 errors, 1 warning"`, or `"no problems"`.
    pub fn summary(&self) -> String {
        let part = |n: usize, word: &str| match n {
            0 => None,
            1 => Some(format!("1 {word}")),
            n => Some(format!("{n} {word}s")),
        };
        let parts: Vec<String> = [
            part(self.count(Severity::Error), "error"),
            part(self.count(Severity::Warning), "warning"),
            part(self.count(Severity::Info), "note"),
        ]
        .into_iter()
        .flatten()
        .collect();
        if parts.is_empty() {
            "no problems".to_owned()
        } else {
            parts.join(", ")
        }
    }
}

/// Display name of an id the game itself provides.
fn builtin_name(id: &str) -> &'static str {
    match id {
        "minecraft" => "Minecraft",
        "java" => "Java",
        "fabricloader" | "fabric-loader" => "Fabric Loader",
        "neoforge" => "NeoForge",
        "fml" | "javafml" | "lowcodefml" => "FancyModLoader",
        "forge" => "Forge",
        _ => "MixinExtras",
    }
}

/// Whether a NeoForge profile for `minecraft` reads only
/// `neoforge.mods.toml` (Minecraft 1.20.5 and later).
fn neoforge_reads_only_new_file(minecraft: &str) -> bool {
    crate::version::is_comparable(minecraft)
        && compare(minecraft, "1.20.5-") != std::cmp::Ordering::Less
}

/// Versions NeoForge's FancyModLoader also accepts for `minecraft` and
/// `neoforge` requirements on some Minecraft versions (its
/// `VersionSupportMatrix`): on 1.21.1, a range that contains Minecraft
/// 1.21 or NeoForge 21.0.166 is met too, and on 1.21.8 one that contains
/// 1.21.7 or 21.7.26-beta.
fn neoforge_also_accepts(minecraft: &str, id: &str) -> Option<&'static str> {
    match (minecraft, id) {
        ("1.21.1", "minecraft") => Some("1.21"),
        ("1.21.1", "neoforge") => Some("21.0.166"),
        ("1.21.8", "minecraft") => Some("1.21.7"),
        ("1.21.8", "neoforge") => Some("21.7.26-beta"),
        _ => None,
    }
}

struct Checker<'a> {
    env: &'a Environment,
    index: &'a ModIndex,
    jars: Vec<&'a IndexedJar>,
    /// Files that could not be read and do not say which mods they hold.
    unnamed: Vec<String>,
}

/// How a version compares with a range, across copies.
enum Fit {
    Fits,
    Outside,
    Unknown(String),
    /// The version of this part of the game is not known.
    UnknownGame(&'static str),
}

/// How the best of `copies` fits `range`; `None` without any copy.
fn fit_of(copies: &[Found], range: &VersionRange) -> Option<Fit> {
    if copies.is_empty() {
        return None;
    }
    if range.is_any() {
        return Some(Fit::Fits);
    }
    let mut unknown = None;
    for c in copies {
        match c.version.as_deref().map(|v| range.matches(v)) {
            Some(Some(true)) => return Some(Fit::Fits),
            Some(Some(false)) => {}
            Some(None) => {
                unknown.get_or_insert_with(|| {
                    format!(
                        "version {} or the range cannot be compared",
                        c.version.as_deref().unwrap_or_default()
                    )
                });
            }
            None => {
                unknown.get_or_insert_with(|| format!("the version of {} is not known", c.name));
            }
        }
    }
    Some(match unknown {
        Some(reason) => Fit::Unknown(reason),
        None => Fit::Outside,
    })
}

impl Checker<'_> {
    /// The version of a builtin id, written for comparing with `range`,
    /// or what to say when it is unknown.
    fn builtin_version(&self, id: &str, range: &VersionRange) -> Result<String, Fit> {
        let env = self.env;
        let version = match id {
            "minecraft" => match (&env.minecraft, range) {
                (Some(mc), VersionRange::Fabric(_)) => {
                    return fabric_minecraft_version(mc).ok_or_else(|| {
                        Fit::Unknown(format!(
                            "Minecraft {mc} cannot be compared like Fabric Loader does"
                        ))
                    });
                }
                (mc, _) => mc.clone(),
            },
            "java" => env.java.map(|j| j.to_string()),
            "fabricloader" | "fabric-loader" | "neoforge" => env.loader_version.clone(),
            "fml" | "javafml" | "lowcodefml" => env.fml_version.clone(),
            _ => None,
        };
        version.ok_or(Fit::UnknownGame(builtin_name(id)))
    }

    /// Compare two versions the way the loader does.
    fn compare(&self, a: &str, b: &str) -> std::cmp::Ordering {
        match self.env.loader {
            ModLoader::Fabric => compare(a, b),
            ModLoader::NeoForge => crate::maven::compare(a, b),
        }
    }

    fn is_builtin(&self, id: &str) -> bool {
        builtin_ids(self.env.loader).contains(&id)
    }

    /// The copy of MixinExtras that the loader uses: the newest of its own
    /// and those nested in mods. `None` when its own is not known.
    fn mixin_extras(&self) -> Option<Found> {
        let own = Found {
            file: None,
            name: builtin_name(MIXIN_EXTRAS).to_owned(),
            version: Some(self.env.mixin_extras.clone()?),
            bundled: false,
        };
        let newest = |a: Found, b: Found| match (&a.version, &b.version) {
            (Some(x), Some(y)) if self.compare(y, x).is_gt() => b,
            _ => a,
        };
        let nested = self.jars.iter().filter_map(|j| {
            Some(Found {
                file: Some(j.file.clone()),
                version: Some(j.jar.mixin_extras.clone()?),
                bundled: true,
                ..own.clone()
            })
        });
        let copies = self.copies(MIXIN_EXTRAS).into_iter().chain(nested);
        Some(copies.fold(own.clone(), newest))
    }

    /// Every copy of `id` in the folder.
    fn copies(&self, id: &str) -> Vec<Found> {
        let mut out = Vec::new();
        for j in &self.jars {
            for (m, bundled) in j
                .jar
                .mods
                .iter()
                .map(|m| (m, false))
                .chain(j.jar.bundled.iter().map(|m| (m, true)))
            {
                if m.ids().any(|i| i == id) {
                    let found = Found {
                        file: Some(j.file.clone()),
                        name: m.id.clone(),
                        version: m.version.clone(),
                        bundled,
                    };
                    if !out.contains(&found) {
                        out.push(found);
                    }
                }
            }
        }
        out
    }

    /// The copies of `id` (or the game's own) and how they fit `range`.
    fn fit(&self, id: &str, range: &VersionRange) -> (Vec<Found>, Option<Fit>) {
        if id == MIXIN_EXTRAS && self.env.loader == ModLoader::Fabric {
            let found: Vec<Found> = self.mixin_extras().into_iter().collect();
            let unknown = match range.is_any() {
                true => Fit::Fits,
                false => Fit::UnknownGame(builtin_name(id)),
            };
            let fit = fit_of(&found, range).unwrap_or(unknown);
            return (found, Some(fit));
        }
        // On NeoForge this is a mod like any other, see `relation`.
        if self.is_builtin(id) && id != MIXIN_EXTRAS {
            let version = self.builtin_version(id, range);
            let shown = match id {
                "minecraft" => self.env.minecraft.clone(),
                _ => version.as_ref().ok().cloned(),
            };
            // What the game provides at an unknown version is not listed.
            let found: Vec<Found> = shown
                .map(|v| Found {
                    file: None,
                    name: builtin_name(id).to_owned(),
                    version: Some(v),
                    bundled: false,
                })
                .into_iter()
                .collect();
            if range.is_any() {
                return (found, Some(Fit::Fits));
            }
            let also = match (self.env.loader, &self.env.minecraft) {
                (ModLoader::NeoForge, Some(mc)) => neoforge_also_accepts(mc, id),
                _ => None,
            };
            if also.is_some_and(|v| range.matches(v) == Some(true)) {
                return (found, Some(Fit::Fits));
            }
            let fit = match version {
                Ok(v) => match range.matches(&v) {
                    Some(true) => Fit::Fits,
                    Some(false) => Fit::Outside,
                    None => Fit::Unknown(format!("{v} or the range cannot be compared")),
                },
                Err(unknown) => unknown,
            };
            return (found, Some(fit));
        }
        let copies = self.copies(id);
        let fit = fit_of(&copies, range);
        (copies, fit)
    }

    /// The language loaders in the folder that answer to `name`.
    fn language_loaders(&self, name: &str) -> Vec<Found> {
        self.jars
            .iter()
            .flat_map(|j| j.jar.language_providers.iter().map(|p| (&j.file, p)))
            .filter(|(_, p)| p.strings.iter().any(|s| s == name))
            .map(|(file, p)| Found {
                file: Some(file.clone()),
                name: name.to_owned(),
                version: p.version.clone(),
                bundled: p.bundled,
            })
            .collect()
    }

    /// Whether the copy of `id` in jar `j` is the one the loader loads.
    /// A jar's own mods always load. Of the bundled copies of a mod, the
    /// loader keeps one: none when the mod is also a jar's own mod, else
    /// the newest (the first jar's on a tie). The relations of the other
    /// copies do not count, so they are not checked.
    fn loads(&self, j: &IndexedJar, id: &str) -> bool {
        if j.jar.mods.iter().any(|m| m.id == id) {
            return true;
        }
        let Some(mine) = j.jar.bundled.iter().find(|m| m.id == id) else {
            return true;
        };
        for other in &self.jars {
            if other.jar.mods.iter().any(|m| m.id == id) {
                return false;
            }
            if other.file == j.file {
                continue;
            }
            for m in other.jar.bundled.iter().filter(|m| m.id == id) {
                let order = match (&m.version, &mine.version) {
                    (Some(a), Some(b)) => self.compare(a, b),
                    _ => std::cmp::Ordering::Equal,
                };
                let wins = order.is_gt() || (order.is_eq() && other.file < j.file);
                if wins {
                    return false;
                }
            }
        }
        true
    }

    fn relation(&self, file: &str, r: &Relation) -> Option<Problem> {
        let loader = self.env.loader;
        let range = r.range.to_string();
        // NeoForge knows no mod of that name, unless one is in the folder.
        if loader == ModLoader::NeoForge && r.id == MIXIN_EXTRAS && self.copies(&r.id).is_empty() {
            return (r.kind == RelationKind::Required).then(|| Problem {
                severity: Severity::Error,
                file: file.to_owned(),
                mod_id: Some(r.by.clone()),
                also: Vec::new(),
                issue: Issue::LibraryOnly {
                    id: r.id.clone(),
                    range: range.clone(),
                    version: self.mixin_extras().and_then(|m| m.version),
                },
            });
        }
        let (found, fit) = self.fit(&r.id, &r.range);
        let problem = |severity, issue| {
            Some(Problem {
                severity,
                file: file.to_owned(),
                mod_id: Some(r.by.clone()),
                also: Vec::new(),
                issue,
            })
        };
        // Not found, but a file that could not be read seems to be it.
        let unread = match fit {
            None => self.index.unread_with(&r.id),
            Some(_) => Vec::new(),
        };
        let unchecked = |severity, reason: String| {
            problem(
                severity,
                Issue::Unchecked {
                    relation: r.kind,
                    id: r.id.clone(),
                    range: range.clone(),
                    found: found.clone(),
                    reason,
                    unread: unread.clone(),
                },
            )
        };
        let wrong = |severity| {
            problem(
                severity,
                Issue::WrongVersion {
                    relation: r.kind,
                    id: r.id.clone(),
                    range: range.clone(),
                    found: found.clone(),
                },
            )
        };
        let hidden = |severity| {
            unchecked(
                severity,
                format!(
                    "{} seems to have it, and could not be read",
                    unread.join(", ")
                ),
            )
        };
        let unknown_game =
            |severity, name: &str| Some(Problem::unknown_game(severity, name, r.by.clone()));
        match (r.kind, fit) {
            (RelationKind::Required | RelationKind::Breaks, Some(Fit::UnknownGame(name))) => {
                unknown_game(Severity::Warning, name)
            }
            (RelationKind::Optional, Some(Fit::UnknownGame(_))) if loader == ModLoader::Fabric => {
                None
            }
            (_, Some(Fit::UnknownGame(name))) => unknown_game(Severity::Info, name),

            (RelationKind::Required, None) if !unread.is_empty() => hidden(Severity::Warning),
            (RelationKind::Recommended | RelationKind::Optional, None) if !unread.is_empty() => {
                hidden(Severity::Info)
            }
            (RelationKind::Required, None) => problem(
                Severity::Error,
                Issue::Missing {
                    id: r.id.clone(),
                    range: range.clone(),
                    unread: self.unnamed.clone(),
                    off: self.index.off_with(&r.id),
                },
            ),
            (RelationKind::Required, Some(Fit::Outside)) => wrong(Severity::Error),
            (RelationKind::Required, Some(Fit::Unknown(why))) => unchecked(Severity::Warning, why),

            (RelationKind::Recommended, None) => problem(
                Severity::Warning,
                Issue::RecommendedMissing {
                    id: r.id.clone(),
                    range: range.clone(),
                },
            ),
            (RelationKind::Recommended, Some(Fit::Outside)) => wrong(Severity::Warning),
            (RelationKind::Recommended, Some(Fit::Unknown(why))) => unchecked(Severity::Info, why),

            (RelationKind::Optional, None) => problem(
                Severity::Info,
                Issue::OptionalMissing {
                    id: r.id.clone(),
                    range: range.clone(),
                },
            ),
            // NeoForge refuses an optional mod that is present at the
            // wrong version; Fabric does not check `suggests`.
            (RelationKind::Optional, Some(Fit::Outside)) if loader == ModLoader::NeoForge => {
                wrong(Severity::Error)
            }
            (RelationKind::Optional, Some(Fit::Unknown(why))) if loader == ModLoader::NeoForge => {
                unchecked(Severity::Info, why)
            }

            (RelationKind::Breaks, Some(Fit::Fits)) => problem(
                Severity::Error,
                Issue::Incompatible {
                    id: r.id.clone(),
                    range: range.clone(),
                    found: found.clone(),
                },
            ),
            (RelationKind::Breaks, Some(Fit::Unknown(why))) => unchecked(Severity::Warning, why),
            (RelationKind::Conflicts, Some(Fit::Fits)) => problem(
                Severity::Warning,
                Issue::Discouraged {
                    id: r.id.clone(),
                    range: range.clone(),
                    found: found.clone(),
                },
            ),
            (RelationKind::Conflicts, Some(Fit::Unknown(why))) => unchecked(Severity::Info, why),
            _ => None,
        }
    }

    fn language(
        &self,
        file: &str,
        mod_id: Option<&str>,
        lang: &crate::scan::LanguageLoader,
    ) -> Option<Problem> {
        let name = lang.name.as_str();
        let range = lang.range.to_string();
        let problem = |severity, issue| {
            Some(Problem {
                severity,
                file: file.to_owned(),
                mod_id: mod_id.map(str::to_owned),
                also: Vec::new(),
                issue,
            })
        };
        let (found, fit) = if matches!(name, "javafml" | "lowcodefml") {
            // What the game provides at an unknown version is not listed.
            let found = self.env.fml_version.clone().map(|v| Found {
                file: None,
                name: builtin_name(name).to_owned(),
                version: Some(v),
                bundled: false,
            });
            let fit = match &self.env.fml_version {
                _ if lang.range.is_any() => Fit::Fits,
                // Since Minecraft 1.21.5 javafml stands in for it, and what
                // the file asks for is ignored.
                Some(v) if name == "lowcodefml" && compare(v, "7").is_ge() => Fit::Fits,
                Some(v) => match lang.range.matches(v) {
                    Some(true) => Fit::Fits,
                    Some(false) => Fit::Outside,
                    None => Fit::Unknown(format!("{v} or the range cannot be compared")),
                },
                None => Fit::UnknownGame(builtin_name(name)),
            };
            (found, fit)
        } else {
            // Other language loaders (Kotlin for Forge, ...) come with
            // mods. A mod of that name counts too, should the name not be
            // found in the code.
            let mut copies = self.language_loaders(name);
            if copies.is_empty() {
                copies = self.copies(name);
            }
            match fit_of(&copies, &lang.range) {
                None => (None, Fit::Outside),
                Some(fit) => (copies.into_iter().next(), fit),
            }
        };
        match fit {
            Fit::Fits => None,
            Fit::Outside => problem(
                Severity::Error,
                Issue::LanguageLoader {
                    name: name.to_owned(),
                    range,
                    found,
                },
            ),
            Fit::UnknownGame(name) => {
                let by = mod_id.unwrap_or(file).to_owned();
                Some(Problem::unknown_game(Severity::Warning, name, by))
            }
            Fit::Unknown(reason) => problem(
                Severity::Warning,
                Issue::Unchecked {
                    relation: RelationKind::Required,
                    id: name.to_owned(),
                    range,
                    found: found.into_iter().collect(),
                    reason,
                    unread: Vec::new(),
                },
            ),
        }
    }
}

/// Report one finding for all mods that ask for a part of the game whose
/// version is not known. Report a finding shared by several mods of one jar (a library's
/// bundled modules that all ask for the same loader version) once, under
/// the jar's own mod when it has the finding too.
fn merge(problems: Vec<Problem>, index: &ModIndex) -> Vec<Problem> {
    let own = |file: &str, id: &str| {
        index
            .jars()
            .iter()
            .any(|j| j.file == file && j.jar.mods.iter().any(|m| m.id == id))
    };
    let mut out: Vec<Problem> = Vec::new();
    for p in problems {
        // One for all mods that ask, as bad as the worst.
        if let Issue::GameVersionUnknown { name, mods } = &p.issue {
            let told = out.iter_mut().find_map(|q| match &mut q.issue {
                Issue::GameVersionUnknown { name: n, mods } if n == name => {
                    Some((&mut q.severity, mods))
                }
                _ => None,
            });
            if let Some((severity, all)) = told {
                *severity = p.severity.min(*severity);
                all.extend(
                    mods.iter()
                        .filter(|m| !all.contains(m))
                        .cloned()
                        .collect::<Vec<_>>(),
                );
                continue;
            }
        }
        let same = out.iter_mut().find(|q| {
            q.file == p.file && q.severity == p.severity && q.issue == p.issue && q.mod_id.is_some()
        });
        match (same, p.mod_id.clone()) {
            (Some(q), Some(id)) => {
                let kept = q.mod_id.clone().unwrap_or_default();
                if own(&p.file, &id) && !own(&q.file, &kept) {
                    q.mod_id = Some(id);
                    q.also.insert(0, kept);
                } else {
                    q.also.push(id);
                }
            }
            _ => out.push(p),
        }
    }
    out
}

/// Check the jars of `index` for `env`. `unreadable` are the jars that
/// could not be read (as [`crate::scan::scan_dir`] returns them).
pub fn check(index: &ModIndex, unreadable: &[(String, ScanError)], env: &Environment) -> Report {
    check_with(index, unreadable, env, &Overrides::default())
}

/// [`check`], with relations dropped by `overrides` left out.
pub fn check_with(
    index: &ModIndex,
    unreadable: &[(String, ScanError)],
    env: &Environment,
    overrides: &Overrides,
) -> Report {
    let mut dropped: BTreeMap<&DependencyOverride, Vec<Dropped>> = BTreeMap::new();
    let mut problems = Vec::new();
    let mut jars: Vec<CheckedJar> = Vec::new();

    // Jars the loader will not load at all.
    let mut ignored: BTreeSet<&str> = BTreeSet::new();
    let forge_only_ignored = env.loader == ModLoader::NeoForge
        && env
            .minecraft
            .as_deref()
            .is_some_and(neoforge_reads_only_new_file);
    for j in index.jars() {
        let jar = &j.jar;
        let problem = |severity, issue| Problem {
            severity,
            file: j.file.clone(),
            mod_id: None,
            also: Vec::new(),
            issue,
        };
        if forge_only_ignored && jar.metadata_file == Some(crate::scan::FORGE_MODS_TOML) {
            ignored.insert(&j.file);
            problems.push(problem(Severity::Warning, Issue::ForgeMod));
        } else if !jar.is_mod() && jar.bundled.is_empty() && jar.language_providers.is_empty() {
            ignored.insert(&j.file);
            if jar.other_loaders.is_empty() {
                problems.push(problem(Severity::Info, Issue::NotAMod));
            } else {
                problems.push(problem(
                    Severity::Warning,
                    Issue::WrongLoader {
                        loaders: jar.other_loaders.iter().map(|s| (*s).to_owned()).collect(),
                    },
                ));
            }
        }
        if !ignored.contains(j.file.as_str()) {
            problems.extend(jar.refused.iter().map(|error| Problem {
                mod_id: jar.mods.first().map(|m| m.id.clone()),
                ..problem(
                    Severity::Warning,
                    Issue::BadDependencies {
                        error: error.clone(),
                    },
                )
            }));
        }
        jars.push(CheckedJar {
            file: j.file.clone(),
            mods: jar
                .mods
                .iter()
                .map(|m| (m, false))
                .chain(jar.bundled.iter().map(|m| (m, true)))
                .map(|(m, bundled)| CheckedMod {
                    id: m.id.clone(),
                    version: m.version.clone(),
                    name: m.name.clone(),
                    bundled,
                })
                .collect(),
        });
    }
    for (file, error) in unreadable {
        let severity = match error {
            // Not a zip file: the loader fails on it as well.
            ScanError::Jar(_) => Severity::Error,
            // A mods file this launcher cannot parse may still load.
            ScanError::Metadata { .. } => Severity::Warning,
        };
        problems.push(Problem {
            severity,
            file: file.clone(),
            mod_id: None,
            also: Vec::new(),
            issue: Issue::Unreadable {
                error: error.to_string(),
            },
        });
        jars.push(CheckedJar {
            file: file.clone(),
            mods: Vec::new(),
        });
    }

    let checker = Checker {
        env,
        index,
        jars: index
            .jars()
            .iter()
            .filter(|j| !ignored.contains(j.file.as_str()))
            .collect(),
        unnamed: index
            .unread()
            .filter(|u| u.ids.is_empty())
            .map(|u| u.file)
            .collect(),
    };

    // The same mod as the own mod of two jars.
    let mut owners: BTreeMap<&str, Vec<&str>> = BTreeMap::new();
    for j in &checker.jars {
        for m in &j.jar.mods {
            let files = owners.entry(&m.id).or_default();
            if !files.contains(&j.file.as_str()) {
                files.push(&j.file);
            }
        }
    }
    for (id, files) in &owners {
        if files.len() < 2 {
            continue;
        }
        for file in files {
            problems.push(Problem {
                severity: Severity::Error,
                file: (*file).to_owned(),
                mod_id: Some((*id).to_owned()),
                also: Vec::new(),
                issue: Issue::Duplicate {
                    id: (*id).to_owned(),
                    files: files
                        .iter()
                        .filter(|f| *f != file)
                        .map(|f| (*f).to_owned())
                        .collect(),
                },
            });
        }
    }

    for j in &checker.jars {
        let mut seen: BTreeSet<(&str, &str, RelationKind)> = BTreeSet::new();
        for r in &j.jar.relations {
            // A mod naming one of its own ids (or a bundled copy naming
            // the outer mod) is no relation to check.
            if r.id == r.by || !r.side.includes(env.side) || !seen.insert((&r.by, &r.id, r.kind)) {
                continue;
            }
            if !checker.loads(j, &r.by) {
                continue;
            }
            if let Some(o) = overrides.get(&r.by, &r.id) {
                let order_kept = env.loader == ModLoader::NeoForge
                    && r.ordering != Ordering::None
                    && (checker.is_builtin(&r.id) || !checker.copies(&r.id).is_empty());
                dropped.entry(o).or_default().push(Dropped {
                    file: j.file.clone(),
                    relation: r.kind,
                    range: r.range.to_string(),
                    effect: if order_kept {
                        Effect::OrderKept
                    } else {
                        Effect::Dropped
                    },
                });
                continue;
            }
            if let Some(p) = checker.relation(&j.file, r) {
                problems.push(p);
            }
        }
        if env.loader == ModLoader::NeoForge {
            if let Some(lang) = &j.jar.language {
                let first = j.jar.mods.first().map(|m| m.id.as_str());
                if let Some(p) = checker.language(&j.file, first, lang) {
                    problems.push(p);
                }
            }
        }
    }

    jars.sort_by(|a, b| a.file.cmp(&b.file));
    problems.sort_by(|a, b| {
        a.file
            .cmp(&b.file)
            .then(a.severity.cmp(&b.severity))
            .then(a.mod_id.cmp(&b.mod_id))
    });
    let problems = merge(problems, index);
    let overrides = overrides
        .iter()
        .map(|o| OverrideUse {
            dropped: dropped.remove(o).unwrap_or_default(),
            mod_installed: checker.jars.iter().any(|j| {
                j.jar
                    .mods
                    .iter()
                    .chain(&j.jar.bundled)
                    .any(|m| m.id == o.mod_id)
                    && checker.loads(j, &o.mod_id)
            }),
            dependency_installed: checker.is_builtin(&o.dependency)
                || !checker.copies(&o.dependency).is_empty(),
            what: o.clone(),
        })
        .collect();
    Report {
        environment: env.clone(),
        jars,
        problems,
        overrides,
    }
}

#[cfg(test)]
mod tests;
