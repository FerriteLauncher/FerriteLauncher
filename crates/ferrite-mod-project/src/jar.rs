//! Finding the jar that a build made.

use std::cmp::Reverse;
use std::collections::HashMap;
use std::fmt;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

use ferrite_jar::Jar;
use ferrite_mods::ModLoader;
use ferrite_mods::scan::{ScannedJar, read_jar};

use crate::{ProjectError, Result};

/// The most jars that are opened to find the mod. The newest ones are.
const LOOKED_AT: usize = 30;
/// How the names of jars end that go with a mod and are not it.
const BESIDE: &[&str] = &["-sources", "-javadoc", "-dev", "-dev-shadow", "-dev-all"];

/// The jars that were there before a build.
#[derive(Debug, Default)]
pub(crate) struct Before(HashMap<PathBuf, Stamp>);

/// What tells that a file was written again.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Stamp {
    written: SystemTime,
    size: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum PatternError {
    #[error("say where the jar is after the build, for example build/libs/*.jar")]
    Empty,
    #[error("the jar has to be in the folder of the project: {0}")]
    Outside(String),
}

/// Where a build puts the jar: a path in the folder of the project, in which
/// `*` stands for any text within one name, such as `build/libs/*.jar`.
/// Without `.jar` at its end it is a folder, and any jar in it is meant.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct JarPattern {
    parts: Vec<String>,
}

impl fmt::Display for JarPattern {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.parts.join("/"))
    }
}

/// A jar that is a mod.
#[derive(Debug, Clone)]
pub struct BuiltJar {
    pub path: PathBuf,
    pub scanned: ScannedJar,
}

impl JarPattern {
    /// Read `text`, which is relative to the folder of the project. `/` and
    /// `\` both separate names, so that it means the same on every system.
    pub fn parse(text: &str) -> Result<Self, PatternError> {
        let text = text.trim().replace('\\', "/");
        let outside = || PatternError::Outside(text.clone());
        if text.starts_with('/') || text.as_bytes().get(1) == Some(&b':') {
            return Err(outside());
        }
        let names = text.split('/').filter(|n| !n.is_empty() && *n != ".");
        let mut parts: Vec<String> = names.map(str::to_owned).collect();
        if parts.iter().any(|p| p == ".." || p.contains('\0')) {
            return Err(outside());
        }
        let Some(last) = parts.last() else {
            return Err(PatternError::Empty);
        };
        if !is_jar(last) {
            parts.push("*.jar".to_owned());
        }
        Ok(Self { parts })
    }

    /// The same for a path that may be a whole one, as a file manager gives
    /// it.
    pub fn parse_in(folder: &Path, text: &str) -> Result<Self, PatternError> {
        let text = text.trim();
        match Path::new(text).strip_prefix(folder) {
            Ok(inside) if Path::new(text).is_absolute() => Self::parse(&inside.to_string_lossy()),
            _ => Self::parse(text),
        }
    }

    fn is_exact(&self) -> bool {
        !self.parts.iter().any(|p| p.contains('*'))
    }

    /// The files it means in `folder`, the newest first.
    fn files(&self, folder: &Path) -> Vec<(PathBuf, Stamp)> {
        let mut found = vec![folder.to_owned()];
        for part in &self.parts {
            found = match part.contains('*') {
                false => found.into_iter().map(|d| d.join(part)).collect(),
                true => found.iter().flat_map(|d| entries_like(d, part)).collect(),
            };
        }
        let with_stamp = |path: PathBuf| {
            let meta = fs::metadata(&path).ok().filter(fs::Metadata::is_file)?;
            let stamp = Stamp {
                written: meta.modified().unwrap_or(SystemTime::UNIX_EPOCH),
                size: meta.len(),
            };
            Some((path, stamp))
        };
        let mut files: Vec<_> = found.into_iter().filter_map(with_stamp).collect();
        let order = |(path, stamp): &(PathBuf, Stamp)| (Reverse(stamp.written), path.clone());
        files.sort_by_key(order);
        files
    }

    /// What is there now, for [`JarPattern::newest`] after a build.
    pub(crate) fn before(&self, folder: &Path) -> Before {
        Before(self.files(folder).into_iter().collect())
    }

    /// The mod for `loader` that a build made, where there were the jars
    /// `before`.
    ///
    /// Jars with the source or the documentation are passed over, and those
    /// that the build did not write, such as the ones of older versions. A
    /// build that had nothing to do writes none: then it is the newest one
    /// there is. When it still is not clear which one it is, that is an
    /// error: with the wrong one, a change of the source shows no effect.
    pub(crate) fn newest(
        &self,
        folder: &Path,
        loader: ModLoader,
        before: &Before,
    ) -> Result<BuiltJar> {
        let name = |path: &Path| {
            let inside = path.strip_prefix(folder).unwrap_or(path);
            inside.to_string_lossy().replace('\\', "/")
        };
        let mut files = self.files(folder);
        let all = files.len();
        let mut passed_over = None;
        if !self.is_exact() {
            files.retain(|(path, _)| match is_beside(path) {
                true => {
                    passed_over.get_or_insert_with(|| name(path));
                    false
                }
                false => true,
            });
        }
        files.truncate(LOOKED_AT);
        let mut mods = Vec::new();
        let mut problem = None;
        for (path, stamp) in files {
            let is_fresh = before.0.get(&path) != Some(&stamp);
            match read_mod(&path, &name(&path), loader) {
                Ok(scanned) => mods.push((BuiltJar { path, scanned }, is_fresh)),
                // The one of the newest jar counts.
                Err(e) => {
                    problem.get_or_insert(e);
                }
            }
        }
        let any_fresh = mods.iter().any(|(_, is_fresh)| *is_fresh);
        mods.retain(|(_, is_fresh)| *is_fresh == any_fresh);
        let mut mods = mods.into_iter().map(|(jar, _)| jar);
        let Some(newest) = mods.next() else {
            return Err(match (problem, passed_over) {
                (Some(problem), _) => problem,
                (None, Some(beside)) if all > 0 => ProjectError::OnlySources(beside),
                _ => ProjectError::NoJar {
                    pattern: self.to_string(),
                    folder: folder.to_owned(),
                },
            });
        };
        let others = mods.filter(|m| any_fresh || is_same_version(&m.scanned, &newest.scanned));
        let others: Vec<String> = others.map(|m| name(&m.path)).collect();
        if others.is_empty() {
            return Ok(newest);
        }
        let mut files = vec![name(&newest.path)];
        files.extend(others);
        files.sort();
        Err(ProjectError::SeveralJars {
            example: example_for(&files),
            files,
        })
    }
}

fn is_jar(name: &str) -> bool {
    name.to_ascii_lowercase().ends_with(".jar")
}

fn is_beside(path: &Path) -> bool {
    let stem = path.file_stem().unwrap_or_default().to_string_lossy();
    let stem = stem.to_ascii_lowercase();
    BESIDE.iter().any(|end| stem.ends_with(end))
}

/// What is in the folder `dir` with a name like `pattern`, without hidden
/// ones.
fn entries_like(dir: &Path, pattern: &str) -> Vec<PathBuf> {
    let entries = fs::read_dir(dir).into_iter().flatten().flatten();
    let named = entries.filter(|e| {
        let name = e.file_name();
        let name = name.to_string_lossy();
        !name.starts_with('.') && is_like(&name, pattern)
    });
    named.map(|e| e.path()).collect()
}

/// Whether `name` is like `pattern`, in which `*` stands for any text.
/// Windows and macOS do not tell capitals, so this does not either.
fn is_like(name: &str, pattern: &str) -> bool {
    let (name, pattern) = (name.to_lowercase(), pattern.to_lowercase());
    let mut parts = pattern.split('*');
    let first = parts.next().unwrap_or_default();
    let Some(mut rest) = name.strip_prefix(first) else {
        return false;
    };
    let mut parts: Vec<&str> = parts.collect();
    let Some(last) = parts.pop() else {
        return rest.is_empty();
    };
    for part in parts {
        match rest.find(part) {
            Some(at) => rest = &rest[at + part.len()..],
            None => return false,
        }
    }
    rest.ends_with(last)
}

fn read_mod(path: &Path, name: &str, loader: ModLoader) -> Result<ScannedJar> {
    let unreadable = |why: String| ProjectError::Unreadable {
        file: name.to_owned(),
        why,
    };
    let scanned = read_jar(path, loader).map_err(|e| unreadable(e.to_string()))?;
    let holds_mods =
        scanned.is_mod() || !scanned.bundled.is_empty() || !scanned.language_providers.is_empty();
    if !holds_mods {
        return Err(ProjectError::OtherLoader {
            file: name.to_owned(),
            loader: loader.name(),
            others: scanned.other_loaders,
        });
    }
    let jar = Jar::open(path).map_err(|e| unreadable(e.to_string()))?;
    let files = jar.files_under("");
    let has = |end: &str| files.iter().any(|f| f.ends_with(end));
    // It has the same `fabric.mod.json`.
    if !has(".class") && (has(".java") || has(".kt")) {
        return Err(ProjectError::OnlySources(name.to_owned()));
    }
    Ok(scanned)
}

fn is_same_version(a: &ScannedJar, b: &ScannedJar) -> bool {
    let of = |jar: &ScannedJar| -> Vec<(String, Option<String>)> {
        let mods = jar.mods.iter();
        mods.map(|m| (m.id.clone(), m.version.clone())).collect()
    };
    of(a) == of(b)
}

/// A pattern that means only one of `files`: the one with the longest name,
/// which has something at its end that the others have not.
fn example_for(files: &[String]) -> String {
    let stem = |f: &str| f[..f.len() - ".jar".len()].to_owned();
    let longest = files
        .iter()
        .max_by_key(|f| f.len())
        .expect("there are some");
    let (folder, name) = longest.rsplit_once('/').unwrap_or(("", longest));
    let end = files.iter().find_map(|f| {
        let other = stem(f.rsplit_once('/').map_or(f.as_str(), |(_, n)| n));
        let end = stem(name).strip_prefix(&other)?.to_owned();
        (!end.is_empty()).then_some(end)
    });
    let pattern = end.map_or_else(|| name.to_owned(), |end| format!("*{end}.jar"));
    match folder {
        "" => pattern,
        folder => format!("{folder}/{pattern}"),
    }
}
