//! Find the mods behind a problem by starting the game without some of
//! them.
//!
//! [`Suspects`] puts the jars of a `mods` folder in an order in which
//! every mod comes after the mods it requires. Any beginning of that order
//! then holds everything its mods require, so the game can start with it,
//! and a binary search over the length of the beginning finds the mod with
//! which the problem appears.
//!
//! That mod may only cause the problem together with an earlier one. So it
//! is tried alone (with what it requires); when the problem stays away,
//! the search runs again over the earlier mods with the found one kept in,
//! until the mods found cause the problem by themselves. Last, all mods
//! but one of those are tried. If the problem is still there, something
//! else causes it too, and the search goes on without the ones found.
//!
//! The search keeps no state besides the list of [`Trial`]s made:
//! [`Suspects::next`] works out from them what to try next. So a search
//! can stop and go on later, and taking back an answer is removing the
//! last trial.
//!
//! This module does no I/O.

use std::collections::{BTreeMap, BTreeSet, VecDeque};

use ferrite_profile::dep_override::Overrides;
use serde::{Deserialize, Serialize};

use crate::check::{Environment, Issue, Problem, Report, Severity, check_with};
use crate::scan::{ModIndex, RelationKind};

/// How many ways to split the mods left may tell nothing before the
/// search stops narrowing and names all of them.
const MAX_UNCLEAR: usize = 8;

/// What a start of the game with some of the mods showed.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Outcome {
    /// The problem was there.
    Happens,
    /// The problem was not there.
    Gone,
    /// Cannot be told, for example because the game stopped for another
    /// reason.
    Unclear,
}

/// One start of the game and what it showed.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Trial {
    /// The jars that were in the `mods` folder.
    pub mods: BTreeSet<String>,
    pub outcome: Outcome,
}

/// Why a set of mods is tried.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Purpose {
    /// With every mod: does the problem show up at all?
    Reproduce,
    /// Without any mod (but the ones to keep in): is it a mod at all?
    WithoutMods,
    /// Halving the mods that may cause it.
    Narrow,
    /// Only the mods found so far: are they enough?
    Alone,
    /// Everything but what was found: does that solve it?
    Confirm,
}

/// What to do next.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum Next {
    Try(Attempt),
    Done(Verdict),
}

/// A set of mods to start the game with.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Attempt {
    pub purpose: Purpose,
    pub mods: BTreeSet<String>,
    /// The jars that may still be the one looked for.
    pub suspects: BTreeSet<String>,
    /// About how many starts are left, this one included, when no answer
    /// is unclear and one mod is to blame.
    pub starts_left: usize,
}

/// How a search ended.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "verdict", rename_all = "snake_case")]
pub enum Verdict {
    /// The problem was not seen with all mods in.
    NotReproduced,
    /// The problem is there without any of the mods searched. Holds the
    /// jars that were in all the same ([`Rules::keep`], and what those
    /// require); one of them, or the game itself, is to blame.
    NotMods { kept: BTreeSet<String> },
    Found {
        /// Each causes the problem on its own.
        culprits: Vec<Culprit>,
        /// Jars whose leaving out makes the problem go away: one mod of
        /// each culprit, and the mods that require it.
        leave_out: BTreeSet<String>,
        /// The game was started without `leave_out` and the problem was
        /// gone.
        confirmed: bool,
    },
}

/// Mods that cause the problem when they are all present.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Culprit {
    /// More than one when the problem needs several mods together.
    pub parts: Vec<Part>,
}

/// One mod of a [`Culprit`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Part {
    /// Usually one jar. Several when they could not be told apart: they
    /// require each other, or no start without some of them was clear.
    pub files: BTreeSet<String>,
    /// Jars that leaving out one of `files` takes along, because they
    /// require it.
    pub required_by: BTreeSet<String>,
}

/// What the player knows about the mods and the jars do not say, by file
/// name.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Rules {
    /// Jars that stay in all the time, with what they require. For a
    /// problem that cannot be seen without them.
    pub keep: BTreeSet<String>,
    /// Requirements that the jars do not declare: the jar, and what it
    /// does not start without.
    pub needs: BTreeMap<String, BTreeSet<String>>,
}

/// Jars that only make sense together: one jar, or several that require
/// each other.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Unit {
    files: BTreeSet<String>,
    /// Units this one requires, directly or not. All come earlier.
    needs: BTreeSet<usize>,
    /// Whether it says what it requires. A jar that does not is taken to
    /// be required by every mod.
    named: bool,
}

/// The mods of a folder, ready to be searched.
#[derive(Debug, Clone)]
pub struct Suspects {
    units: Vec<Unit>,
    /// The units of [`Rules::keep`], with what they require.
    kept: BTreeSet<usize>,
    index: ModIndex,
    env: Environment,
    overrides: Overrides,
    /// Errors the mods have together; a part of them may have these too.
    known: BTreeSet<ErrorKey>,
}

/// What tells one error of the mods check from another: the jar and what
/// it is about. The jars found are left out, as they change with the set.
type ErrorKey = (String, String);

fn error_key(p: &Problem) -> ErrorKey {
    let about = match &p.issue {
        Issue::Missing { id, .. } => format!("needs {id}"),
        Issue::WrongVersion { id, .. } => format!("version {id}"),
        Issue::Incompatible { id, .. } => format!("breaks {id}"),
        Issue::LanguageLoader { name, .. } => format!("language {name}"),
        Issue::Duplicate { id, .. } => format!("duplicate {id}"),
        other => format!("{other:?}"),
    };
    (p.file.clone(), about)
}

fn errors(report: &Report) -> impl Iterator<Item = &Problem> {
    report
        .problems
        .iter()
        .filter(|p| p.severity == Severity::Error)
}

/// The id that a mod or a bundled one has to provide to settle `p`.
fn wanted(p: &Problem) -> Option<&str> {
    match &p.issue {
        Issue::Missing { id, .. } => Some(id),
        Issue::WrongVersion {
            relation: RelationKind::Required,
            id,
            ..
        } => Some(id),
        Issue::LanguageLoader { name, .. } => Some(name),
        _ => None,
    }
}

impl Suspects {
    /// The jars of `index`, and `unreadable` ones (file names), as the
    /// game described by `env` loads them.
    ///
    /// Jars that name no mod (libraries, jars for another loader or that
    /// could not be read) cannot say what they require nor what requires
    /// them, unless `rules` do. They come first and stay in whenever a mod
    /// is tried.
    pub fn new(
        index: &ModIndex,
        unreadable: &[String],
        env: &Environment,
        overrides: &Overrides,
        rules: &Rules,
    ) -> Self {
        let check = |index: &ModIndex| check_with(index, &[], env, overrides);
        let known = errors(&check(index)).map(error_key).collect();

        let mut files: BTreeSet<&str> = unreadable.iter().map(String::as_str).collect();
        files.extend(index.jars().iter().map(|j| j.file.as_str()));
        let (named, unnamed): (Vec<&str>, Vec<&str>) = files.iter().partition(|file| {
            rules.needs.contains_key(**file)
                || index
                    .get(file)
                    .is_some_and(|j| j.is_mod() || !j.bundled.is_empty())
        });

        let direct: BTreeMap<&str, BTreeSet<&str>> = named
            .iter()
            .map(|file| {
                let mut needs = required_jars(file, index, &check);
                let told = rules.needs.get(*file).into_iter().flatten();
                needs.extend(told.filter_map(|f| files.get(f.as_str()).copied()));
                (*file, needs)
            })
            .collect();
        let mut needs: Vec<(&str, BTreeSet<&str>)> = named
            .iter()
            .map(|file| (*file, reachable(file, &direct)))
            .collect();
        // What a mod requires has fewer requirements itself, except for
        // mods that require each other, which have the same ones.
        needs.sort_by(|a, b| a.1.len().cmp(&b.1.len()).then(a.0.cmp(b.0)));

        let mut units: Vec<Unit> = unnamed
            .iter()
            .map(|file| Unit {
                files: BTreeSet::from([(*file).to_owned()]),
                needs: BTreeSet::new(),
                named: false,
            })
            .collect();
        let first_named = units.len();
        let mut unit_of: BTreeMap<&str, usize> = BTreeMap::new();
        for (file, reach) in &needs {
            if unit_of.contains_key(file) {
                continue;
            }
            let together = needs
                .iter()
                .filter(|(other, theirs)| {
                    other == file || (reach.contains(other) && theirs.contains(file))
                })
                .map(|(other, _)| *other);
            let files: BTreeSet<&str> = together.collect();
            for f in &files {
                unit_of.insert(f, units.len());
            }
            let earlier = reach
                .iter()
                .filter(|f| !files.contains(*f))
                .filter_map(|f| unit_of.get(f).copied());
            units.push(Unit {
                needs: (0..first_named).chain(earlier).collect(),
                files: files.into_iter().map(str::to_owned).collect(),
                named: true,
            });
        }
        let mut kept = BTreeSet::new();
        for (i, unit) in units.iter().enumerate() {
            if !unit.files.is_disjoint(&rules.keep) {
                kept.insert(i);
                kept.extend(&unit.needs);
            }
        }
        Self {
            units,
            kept,
            index: index.clone(),
            env: env.clone(),
            overrides: overrides.clone(),
            known,
        }
    }

    /// Every jar, the ones that stay in included.
    pub fn files(&self) -> BTreeSet<String> {
        self.names(&(0..self.units.len()).collect())
    }

    /// What to do after `trials`. An answer about the same mods given
    /// later replaces an earlier one.
    pub fn next(&self, trials: &[Trial]) -> Next {
        let search = Search {
            suspects: self,
            trials,
        };
        match search.run() {
            Ok(verdict) => Next::Done(verdict),
            Err(attempt) => Next::Try(attempt),
        }
    }

    fn names(&self, units: &BTreeSet<usize>) -> BTreeSet<String> {
        units
            .iter()
            .flat_map(|u| self.units[*u].files.iter().cloned())
            .collect()
    }

    /// `units` with everything they require.
    fn with_needs(&self, units: &BTreeSet<usize>) -> BTreeSet<usize> {
        let mut out = units.clone();
        for u in units {
            out.extend(&self.units[*u].needs);
        }
        out
    }

    /// The units of `within` that require one of `units`.
    fn dependents(&self, units: &BTreeSet<usize>, within: &BTreeSet<usize>) -> BTreeSet<usize> {
        // The jars at the front count as required by every mod only so
        // that they stay in; leaving one out takes nothing along.
        let named: BTreeSet<usize> = units
            .iter()
            .copied()
            .filter(|u| self.units[*u].named)
            .collect();
        within
            .iter()
            .copied()
            .filter(|u| !units.contains(u) && !self.units[*u].needs.is_disjoint(&named))
            .collect()
    }

    /// Whether the loader should accept `units`, as far as the mods check
    /// can tell: a part can miss what the whole has, such as the newer
    /// copy of a library that a mod left out bundles.
    fn starts(&self, units: &BTreeSet<usize>) -> bool {
        let names = self.names(units);
        let mut part = ModIndex::default();
        for j in self.index.jars() {
            if names.contains(&j.file) {
                part.insert(j.file.clone(), j.jar.clone());
            }
        }
        let report = check_with(&part, &[], &self.env, &self.overrides);
        errors(&report).all(|p| self.known.contains(&error_key(p)))
    }
}

/// The jars that `file` needs beside it so that none of its requirements
/// is an error. A requirement that nothing in the folder meets is passed
/// over, as it is missing for the whole folder too.
fn required_jars<'a>(
    file: &str,
    index: &'a ModIndex,
    check: &dyn Fn(&ModIndex) -> Report,
) -> BTreeSet<&'a str> {
    let mut part = ModIndex::default();
    if let Some(jar) = index.get(file) {
        part.insert(file, jar.clone());
    }
    let own_errors = |part: &ModIndex| -> Vec<Problem> {
        errors(&check(part))
            .filter(|p| p.file == file && wanted(p).is_some())
            .cloned()
            .collect()
    };
    let mut out = BTreeSet::new();
    for p in own_errors(&part) {
        let Some(id) = wanted(&p) else { continue };
        let key = error_key(&p);
        // A jar that is the mod itself, before one that bundles it.
        let (own, bundling): (Vec<_>, Vec<_>) = index
            .jars()
            .iter()
            .filter(|j| j.file != file && j.jar.ids().any(|i| i == id))
            .partition(|j| j.jar.own_ids().any(|i| i == id));
        for j in own.into_iter().chain(bundling) {
            let mut with = part.clone();
            with.insert(j.file.clone(), j.jar.clone());
            if !own_errors(&with).iter().any(|p| {
                // Missing becomes a wrong version when the id is there.
                let k = error_key(p);
                k == key || wanted(p) == Some(id)
            }) {
                out.insert(j.file.as_str());
                part = with;
                break;
            }
        }
    }
    out
}

/// `file` and everything it needs, directly or not.
fn reachable<'a>(
    file: &'a str,
    direct: &BTreeMap<&'a str, BTreeSet<&'a str>>,
) -> BTreeSet<&'a str> {
    let mut out: BTreeSet<&str> = BTreeSet::new();
    let mut todo = vec![file];
    while let Some(f) = todo.pop() {
        if out.insert(f) {
            todo.extend(direct.get(f).into_iter().flatten());
        }
    }
    out
}

/// The search, run from its start each time: a question whose answer is
/// in `trials` is answered from there, and the first other one ends the
/// run as the next attempt (the `Err` of these functions).
struct Search<'a> {
    suspects: &'a Suspects,
    trials: &'a [Trial],
}

/// What one round of the search found: units that cannot be told apart.
type Group = BTreeSet<usize>;

impl Search<'_> {
    fn answer(&self, units: &BTreeSet<usize>) -> Option<Outcome> {
        let mods = self.suspects.names(units);
        self.trials
            .iter()
            .rev()
            .find(|t| t.mods == mods)
            .map(|t| t.outcome)
    }

    fn ask(
        &self,
        purpose: Purpose,
        units: &BTreeSet<usize>,
        suspects: &BTreeSet<usize>,
        starts_left: usize,
    ) -> Result<Outcome, Attempt> {
        self.answer(units).ok_or_else(|| Attempt {
            purpose,
            mods: self.suspects.names(units),
            suspects: self.suspects.names(suspects),
            starts_left,
        })
    }

    fn run(&self) -> Result<Verdict, Attempt> {
        let kept = &self.suspects.kept;
        let all: BTreeSet<usize> = (0..self.suspects.units.len()).collect();
        let mut left: BTreeSet<usize> = all.difference(kept).copied().collect();
        let halvings = halvings(left.len());
        if self.ask(Purpose::Reproduce, &all, &left, halvings + 4)? != Outcome::Happens {
            return Ok(Verdict::NotReproduced);
        }
        // An unclear answer is no reason to stop: a world made with mods
        // may not open without any.
        if self.ask(Purpose::WithoutMods, kept, &left, halvings + 3)? == Outcome::Happens {
            return Ok(Verdict::NotMods {
                kept: self.suspects.names(kept),
            });
        }
        let mut culprits = Vec::new();
        let mut leave_out = BTreeSet::new();
        loop {
            let groups = self.culprit(&left)?;
            leave_out.extend(self.easiest_to_leave_out(&groups, &left));
            culprits.push(Culprit {
                parts: groups
                    .iter()
                    .map(|g| Part {
                        files: self.suspects.names(g),
                        required_by: self.suspects.names(&self.suspects.dependents(g, &left)),
                    })
                    .collect(),
            });
            left.retain(|u| !leave_out.contains(u));
            let rest = kept.union(&left).copied().collect();
            let outcome = self.ask(Purpose::Confirm, &rest, &leave_out, 1)?;
            if outcome != Outcome::Happens {
                return Ok(Verdict::Found {
                    culprits,
                    leave_out: self.suspects.names(&leave_out),
                    confirmed: outcome == Outcome::Gone,
                });
            }
        }
    }

    /// The units to leave out so that `groups` are no longer all there:
    /// the group with the fewest mods that require it (the one found first
    /// on a tie, which comes latest in the order and so is least likely a
    /// library), with those.
    fn easiest_to_leave_out(&self, groups: &[Group], within: &BTreeSet<usize>) -> BTreeSet<usize> {
        groups
            .iter()
            .map(|g| {
                let mut out = self.suspects.dependents(g, within);
                out.extend(g);
                out
            })
            .min_by_key(BTreeSet::len)
            .unwrap_or_default()
    }

    /// The smallest groups of `within` that cause the problem together,
    /// knowing that `within` does (with the mods that stay in).
    fn culprit(&self, within: &BTreeSet<usize>) -> Result<Vec<Group>, Attempt> {
        let mut found: Vec<Group> = Vec::new();
        let mut core: BTreeSet<usize> = self.suspects.kept.clone();
        let mut rest = within.clone();
        loop {
            let (group, without) = self.narrow(&core, &rest)?;
            core.extend(self.suspects.with_needs(&group));
            // What was left out before takes its dependents along, so only
            // jars that every mod is taken to require can come back here.
            core.retain(|u| within.contains(u) || self.suspects.kept.contains(u));
            found.push(group);
            rest = without.difference(&core).copied().collect();
            if rest.is_empty() {
                return Ok(found);
            }
            let parts: BTreeSet<usize> = found.iter().flatten().copied().collect();
            // When the found ones do not start by themselves, they miss
            // something they do not declare; the search finds that too.
            if self.ask(Purpose::Alone, &core, &parts, 2)? == Outcome::Happens {
                return Ok(found);
            }
        }
    }

    /// `core` with `rest` has the problem, `core` alone has not (or does
    /// not tell). Finds a unit of `rest` and a set of others with which
    /// the problem is there, and without which it is not; returns both.
    fn narrow(
        &self,
        core: &BTreeSet<usize>,
        rest: &BTreeSet<usize>,
    ) -> Result<(Group, BTreeSet<usize>), Attempt> {
        // Gone with `base`, there with `base` and `left`. `base` always
        // holds what its units require, and so does it with any beginning
        // of `left`.
        let mut base = core.clone();
        let mut left: Vec<usize> = rest.iter().copied().collect();
        while left.len() > 1 {
            let Some(with) = self.cut(&base, &left) else {
                break;
            };
            let suspects = left.iter().copied().collect();
            let starts_left = halvings(left.len()) + 2;
            match self.ask(Purpose::Narrow, &with, &suspects, starts_left)? {
                Outcome::Happens => left = with.difference(&base).copied().collect(),
                Outcome::Gone => {
                    left.retain(|u| !with.contains(u));
                    base = with;
                }
                Outcome::Unclear => unreachable!("such a cut is not chosen"),
            }
        }
        Ok((left.into_iter().collect(), base))
    }

    /// `base` with about half of `left`: the first half, or when no start
    /// with that was clear, the second half with what it requires (a mod
    /// that misses something it does not declare is then left out, or gets
    /// it). After that come other places to cut. `None` when enough
    /// of them told nothing.
    fn cut(&self, base: &BTreeSet<usize>, left: &[usize]) -> Option<BTreeSet<usize>> {
        let with = |n: usize, second: bool| -> BTreeSet<usize> {
            let part: BTreeSet<usize> = if second {
                self.suspects
                    .with_needs(&left[n..].iter().copied().collect())
            } else {
                left[..n].iter().copied().collect()
            };
            let fits = |u: &usize| base.contains(u) || left.contains(u);
            base.union(&part).copied().filter(fits).collect()
        };
        let halves = |units: &BTreeSet<usize>| {
            units.len() > base.len() && units.len() < base.len() + left.len()
        };
        let mut unclear = 0;
        for only_startable in [true, false] {
            for (from, middle, to) in places(left.len()) {
                let mut lengths: Vec<usize> = (from + 1..to).collect();
                lengths.sort_by_key(|n| n.abs_diff(middle));
                for second in [false, true] {
                    let found = lengths.iter().map(|n| with(*n, second)).find(|units| {
                        halves(units)
                            && (!only_startable
                                || self.answer(units).is_some()
                                || self.suspects.starts(units))
                    });
                    let Some(units) = found else { continue };
                    if self.answer(&units) != Some(Outcome::Unclear) {
                        return Some(units);
                    }
                    unclear += 1;
                    if unclear >= MAX_UNCLEAR {
                        return None;
                    }
                }
            }
        }
        None
    }
}

/// Places to cut a list of `len`: its middle, then the middles of the two
/// halves, and so on, each with the stretch it is the middle of.
fn places(len: usize) -> Vec<(usize, usize, usize)> {
    let mut out: Vec<(usize, usize, usize)> = Vec::new();
    let mut stretches = VecDeque::from([(0, len)]);
    while let Some((from, to)) = stretches.pop_front() {
        if to - from < 2 {
            continue;
        }
        let middle = from + (to - from) / 2;
        out.push((from, middle, to));
        stretches.extend([(from, middle), (middle, to)]);
    }
    out
}

/// How often `n` can be halved until one is left.
fn halvings(n: usize) -> usize {
    n.max(1).next_power_of_two().trailing_zeros() as usize
}

#[cfg(test)]
mod tests;
