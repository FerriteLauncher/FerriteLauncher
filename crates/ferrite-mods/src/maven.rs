//! Versions and ranges as Maven orders them, which is how NeoForge and
//! Forge compare what a `mods.toml` asks for.
//!
//! Any text is a version here, and any two versions have an order. It
//! differs from semantic versioning: only a few words such as `alpha`,
//! `beta` and `rc` sort before the release, and any other sorts after it,
//! so `6.2-NEOFORGE-26.1.2` is newer than `6.2`.
//!
//! This follows Maven's `ComparableVersion` and `VersionRange` (3.9.9, the
//! ones NeoForge for Minecraft 26.1.2 has). It does no I/O.

use std::cmp::Ordering;

/// One part of a version.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Item {
    /// Digits without leading zeros, `0` as none.
    Number(String),
    /// The rank of the word among all words.
    Word(String),
    List(Vec<Item>),
}

/// The words with a place of their own; an empty one is the release.
const WORDS: [&str; 7] = ["alpha", "beta", "milestone", "rc", "snapshot", "", "sp"];
const RELEASE: &str = "5";

fn number(digits: &str) -> Item {
    Item::Number(digits.trim_start_matches('0').to_owned())
}

fn word(text: &str, digit_follows: bool) -> Item {
    let text = match text {
        "a" if digit_follows => "alpha",
        "b" if digit_follows => "beta",
        "m" if digit_follows => "milestone",
        "ga" | "final" | "release" => "",
        "cr" => "rc",
        other => other,
    };
    Item::Word(match WORDS.iter().position(|w| *w == text) {
        Some(i) => i.to_string(),
        None => format!("{}-{text}", WORDS.len()),
    })
}

fn item(text: &str, digits: bool) -> Item {
    if digits {
        number(text)
    } else {
        word(text, false)
    }
}

impl Item {
    /// Whether it adds nothing at the end of a version: `1.0` is `1`.
    fn is_null(&self) -> bool {
        match self {
            Item::Number(n) => n.is_empty(),
            Item::Word(w) => w == RELEASE,
            Item::List(l) => l.is_empty(),
        }
    }

    /// How it compares with nothing in its place.
    fn cmp_none(&self) -> Ordering {
        match self {
            Item::Number(n) if n.is_empty() => Ordering::Equal,
            Item::Number(_) => Ordering::Greater,
            Item::Word(w) => w.as_str().cmp(RELEASE),
            Item::List(l) => l
                .iter()
                .map(Item::cmp_none)
                .find(|o| o.is_ne())
                .unwrap_or(Ordering::Equal),
        }
    }

    fn cmp(&self, other: &Item) -> Ordering {
        use Item::{List, Number, Word};
        match (self, other) {
            (Number(a), Number(b)) => a.len().cmp(&b.len()).then_with(|| a.cmp(b)),
            (Word(a), Word(b)) => a.cmp(b),
            (List(a), List(b)) => (0..a.len().max(b.len()))
                .map(|i| match (a.get(i), b.get(i)) {
                    (Some(a), Some(b)) => a.cmp(b),
                    (Some(a), None) => a.cmp_none(),
                    (None, Some(b)) => b.cmp_none().reverse(),
                    (None, None) => Ordering::Equal,
                })
                .find(|o| o.is_ne())
                .unwrap_or(Ordering::Equal),
            // 1.1 > 1-1 > 1-sp
            (Number(_), _) | (List(_), Word(_)) => Ordering::Greater,
            (_, Number(_)) | (Word(_), List(_)) => Ordering::Less,
        }
    }
}

/// The parts of `version`. Each `-`, and each change between digits and
/// other text, begins a list inside the list before it.
fn parse(version: &str) -> Item {
    let version = version.to_lowercase();
    // The lists that are open, each one the last part of the one before.
    let mut open: Vec<Vec<Item>> = vec![Vec::new()];
    fn add(open: &mut [Vec<Item>], item: Item) {
        open.last_mut().expect("one list is always open").push(item);
    }
    let deeper = |open: &mut Vec<Vec<Item>>| open.push(Vec::new());
    let mut digits = false;
    let mut start = 0;
    for (i, c) in version.char_indices() {
        if c == '.' || c == '-' {
            add(
                &mut open,
                if i == start {
                    number("")
                } else {
                    item(&version[start..i], digits)
                },
            );
            start = i + 1;
            if c == '-' {
                deeper(&mut open);
            }
        } else if c.is_ascii_digit() {
            if !digits && i > start {
                if open.last().is_some_and(|l| !l.is_empty()) {
                    deeper(&mut open);
                }
                add(&mut open, word(&version[start..i], true));
                start = i;
                deeper(&mut open);
            }
            digits = true;
        } else {
            if digits && i > start {
                add(&mut open, number(&version[start..i]));
                start = i;
                deeper(&mut open);
            }
            digits = false;
        }
    }
    if start < version.len() {
        if !digits && open.last().is_some_and(|l| !l.is_empty()) {
            deeper(&mut open);
        }
        add(&mut open, item(&version[start..], digits));
    }
    let mut inner: Option<Vec<Item>> = None;
    while let Some(mut list) = open.pop() {
        list.extend(inner.take().map(Item::List));
        let mut i = list.len();
        while i > 0 {
            i -= 1;
            if list[i].is_null() {
                list.remove(i);
            } else if !matches!(list[i], Item::List(_)) {
                break;
            }
        }
        inner = Some(list);
    }
    Item::List(inner.unwrap_or_default())
}

/// Compare two versions.
pub fn compare(a: &str, b: &str) -> Ordering {
    parse(a).cmp(&parse(b))
}

/// Whether `version` is in `range` (`[1.0,2.0)`, `(,1.5]`, `[1.0]`, several
/// joined by commas). A bare version is a wish that any version meets.
/// `None` for a range that the loader refuses, and for a version with a
/// placeholder that was never filled in.
pub fn matches(range: &str, version: &str) -> Option<bool> {
    let mut rest = range;
    let version = (!version.contains("${")).then(|| parse(version.trim()));
    let mut any = false;
    let mut sets = 0;
    let mut upper_before: Option<Item> = None;
    while rest.starts_with(['[', '(']) {
        let end = rest.find([']', ')'])?;
        let (from, to) = (rest.starts_with('['), rest[end..].starts_with(']'));
        let inner = rest[1..end].trim();
        let bound = |b: &str| Some(b.trim()).filter(|b| !b.is_empty()).map(parse);
        let (lower, upper) = match inner.split_once(',') {
            None if !from || !to => return None,
            None => (Some(parse(inner)), Some(parse(inner))),
            Some((lower, upper)) => (bound(lower), bound(upper)),
        };
        if let (Some(l), Some(u)) = (&lower, &upper) {
            match u.cmp(l) {
                Ordering::Less => return None,
                Ordering::Equal if !from || !to => return None,
                _ => {}
            }
        }
        if let Some(before) = &upper_before {
            if lower.as_ref().is_none_or(|l| l.cmp(before).is_lt()) {
                return None;
            }
        }
        if let Some(v) = &version {
            let above = lower.is_none_or(|l| match v.cmp(&l) {
                Ordering::Equal => from,
                o => o.is_gt(),
            });
            let below = upper.as_ref().is_none_or(|u| match v.cmp(u) {
                Ordering::Equal => to,
                o => o.is_lt(),
            });
            any |= above && below;
        }
        sets += 1;
        upper_before = upper;
        rest = rest[end + 1..].trim();
        rest = rest.strip_prefix(',').unwrap_or(rest).trim();
    }
    match (sets, rest.is_empty()) {
        (0, _) => Some(true),
        (_, true) => version.is_some().then_some(any),
        (_, false) => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn orders_versions_like_maven() {
        use Ordering::{Equal, Greater, Less};
        for (a, b, o) in [
            ("1", "1.0.0", Equal),
            ("1.0", "1-final", Equal),
            ("1.2.10", "1.2.9", Greater),
            ("1.0-beta.2", "1.0", Less),
            ("1.0-beta2", "1.0-b2", Equal),
            ("1.0-rc1", "1.0-snapshot", Less),
            ("1.0-alpha", "1.0-beta", Less),
            ("26.1.2.7-beta", "26.1.2.7", Less),
            ("6.2-NEOFORGE-26.1.2", "6.2", Greater),
            ("6.2-NEOFORGE-26.1.2", "6.3", Less),
            ("1.0+mc1.21", "1.0", Greater),
            ("1.0a", "1.0", Greater),
            ("1.1", "1-1", Greater),
            ("20240808.144430", "3", Greater),
            ("99999999999999999999", "1", Greater),
            ("26.1.2", "${neo_version}", Greater),
            ("", "0", Equal),
        ] {
            assert_eq!(compare(a, b), o, "{a} vs {b}");
            assert_eq!(compare(b, a), o.reverse(), "{b} vs {a}");
        }
    }

    #[test]
    fn ranges() {
        let yes = |r: &str, v: &str| assert_eq!(matches(r, v), Some(true), "{r} {v}");
        let no = |r: &str, v: &str| assert_eq!(matches(r, v), Some(false), "{r} {v}");
        yes("[21.1,)", "21.1.268");
        no("[21.1,)", "21.0.167");
        yes("[1.0,2.0)", "1.9.9");
        no("[1.0,2.0)", "2.0");
        yes("(,1.5]", "1.5");
        no("(1.0,1.5]", "1.0");
        yes("[1.0]", "1.0.0");
        no("[1.0]", "1.0.1");
        yes("[1,2),[3,4)", "3.5");
        no("[1,2),[3,4)", "2.5");
        yes("[5.0.0, ),[1,)", "6.1.1-mc26.1.2-3.9.0");
        yes("1.0", "0.1");
        yes("", "1");
        yes("*", "1");
        yes("${range}", "1");
        // Real ones of Starcatcher and Nature's Compass.
        yes("[6.2,)", "6.2-NEOFORGE-26.1.2");
        yes("[${neo_version},)", "26.1.2.130");
        for refused in ["[1.0,", "(1.0)", "[2,1]", "[1,2),[1.5,3)", "[1,2) x"] {
            assert_eq!(matches(refused, "1.0"), None, "{refused}");
        }
        assert_eq!(matches("[1.0,)", "${file.jarVersion}"), None);
    }
}
