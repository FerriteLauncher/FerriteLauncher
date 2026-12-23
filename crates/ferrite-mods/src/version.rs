//! Version numbers of mods and the ranges mods ask for.
//!
//! Mod loaders use two range syntaxes:
//!
//! - Fabric (`fabric.mod.json`): predicates such as `>=0.15.0`,
//!   `~1.2`, `^3.0.0`, `1.21.x` or `*`, several in one string separated by
//!   spaces (all must hold), and a list of strings where any may hold.
//! - NeoForge and Forge (`mods.toml`): Maven ranges such as `[1.0,2.0)`,
//!   `[21.1,)` or `[1.0]`, several separated by commas (any may hold). A
//!   bare version is a soft requirement that any version meets.
//!
//! Versions are compared in a lenient, semver-like way that also accepts
//! the four-part and `+build` versions mods use. When a version or range
//! cannot be understood (for example an unexpanded `${file.jarVersion}`),
//! [`VersionRange::matches`] answers `None` instead of guessing.
//!
//! This module does no I/O.

use std::cmp::Ordering;
use std::fmt;

/// Compare two version numbers.
///
/// Build metadata after `+` is ignored. The part before the first `-` is
/// split at `.`; parts are compared as numbers when both are numbers and as
/// text otherwise (a number sorts before text), and missing parts count as
/// zero, so `1.0` equals `1.0.0`. A version with a pre-release suffix
/// (`1.0.0-beta.2`) sorts before the same version without one.
pub fn compare(a: &str, b: &str) -> Ordering {
    let (a_rel, a_pre) = split(a);
    let (b_rel, b_pre) = split(b);
    compare_parts(&a_rel, &b_rel, true).then_with(|| match (a_pre, b_pre) {
        (None, None) => Ordering::Equal,
        (None, Some(_)) => Ordering::Greater,
        (Some(_), None) => Ordering::Less,
        (Some(a), Some(b)) => compare_parts(&parts(a), &parts(b), false),
    })
}

fn split(v: &str) -> (Vec<&str>, Option<&str>) {
    let v = v.trim();
    let v = v.split_once('+').map_or(v, |(core, _)| core);
    match v.split_once('-') {
        Some((rel, pre)) => (parts(rel), Some(pre)),
        None => (parts(v), None),
    }
}

fn parts(s: &str) -> Vec<&str> {
    s.split('.').collect()
}

fn compare_parts(a: &[&str], b: &[&str], pad_with_zero: bool) -> Ordering {
    let n = a.len().max(b.len());
    for i in 0..n {
        let (x, y) = match (a.get(i), b.get(i)) {
            (Some(x), Some(y)) => (*x, *y),
            (Some(x), None) if pad_with_zero => (*x, "0"),
            (None, Some(y)) if pad_with_zero => ("0", *y),
            // Pre-release: fewer identifiers sort first.
            (Some(_), None) => return Ordering::Greater,
            (None, Some(_)) => return Ordering::Less,
            (None, None) => unreachable!(),
        };
        let ord = match (x.parse::<u64>(), y.parse::<u64>()) {
            (Ok(x), Ok(y)) => x.cmp(&y),
            (Ok(_), Err(_)) => Ordering::Less,
            (Err(_), Ok(_)) => Ordering::Greater,
            (Err(_), Err(_)) => x.cmp(y),
        };
        if ord != Ordering::Equal {
            return ord;
        }
    }
    Ordering::Equal
}

/// Whether a version string is something [`compare`] can order: it has to
/// start with a digit and contain no build-tool placeholder.
pub fn is_comparable(v: &str) -> bool {
    let v = v.trim();
    v.starts_with(|c: char| c.is_ascii_digit()) && !v.contains("${")
}

/// A Minecraft version id written the way Fabric Loader compares it, or
/// `None` when it cannot be written that way without a table of
/// releases.
///
/// Fabric Loader turns Minecraft's ids into semantic versions before it
/// checks `"minecraft"` ranges: `1.21-pre1` becomes `1.21-beta.1` and
/// `1.21-rc1` becomes `1.21-rc.1`. Weekly snapshots (`24w14a`) become a
/// pre-release of the release they lead to, which only a table can tell,
/// so they give `None`. `26.1-snapshot-2` is taken as `26.1-alpha.2`.
pub fn fabric_minecraft_version(id: &str) -> Option<String> {
    let id = id.trim();
    let is_release = |s: &str| {
        !s.is_empty()
            && s.split('.')
                .all(|p| !p.is_empty() && p.bytes().all(|b| b.is_ascii_digit()))
    };
    if is_release(id) {
        return Some(id.to_owned());
    }
    let tagged = |release: &str, n: &str, tag: &str| {
        (is_release(release) && !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()))
            .then(|| format!("{release}-{tag}.{n}"))
    };
    if let Some((release, n)) = id.split_once("-pre") {
        return tagged(release, n, "beta");
    }
    if let Some((release, n)) = id.split_once("-rc") {
        return tagged(release, n, "rc");
    }
    if let Some((release, n)) = id.split_once(" Pre-Release ") {
        return tagged(release, n, "beta");
    }
    if let Some((release, n)) = id.split_once("-snapshot-") {
        return tagged(release, n, "alpha");
    }
    None
}

/// A version range as a mod declared it.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub enum VersionRange {
    /// Any version.
    #[default]
    Any,
    /// Fabric predicates; any one of the strings may hold.
    Fabric(Vec<String>),
    /// A Maven range (NeoForge, Forge).
    Maven(String),
}

impl VersionRange {
    /// Whether `version` is in the range: `None` when the version or the
    /// range cannot be understood.
    pub fn matches(&self, version: &str) -> Option<bool> {
        match self {
            VersionRange::Any => Some(true),
            VersionRange::Fabric(alternatives) => {
                if alternatives.is_empty() {
                    return Some(true);
                }
                let mut unknown = false;
                for a in alternatives {
                    match fabric_matches(a, version) {
                        Some(true) => return Some(true),
                        Some(false) => {}
                        None => unknown = true,
                    }
                }
                if unknown { None } else { Some(false) }
            }
            VersionRange::Maven(range) => maven_matches(range, version),
        }
    }

    pub fn is_any(&self) -> bool {
        match self {
            VersionRange::Any => true,
            VersionRange::Fabric(a) => a.is_empty() || a.iter().all(|p| p.trim() == "*"),
            // "*" and soft requirements ("4") accept any version.
            VersionRange::Maven(r) => !r.trim().starts_with(['[', '(']),
        }
    }
}

impl fmt::Display for VersionRange {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            VersionRange::Any => f.write_str("*"),
            VersionRange::Fabric(a) => f.write_str(&a.join(" || ")),
            VersionRange::Maven(r) => f.write_str(r),
        }
    }
}

/// Whether `version` meets one Fabric predicate string (space-separated
/// terms that must all hold).
pub fn fabric_matches(predicate: &str, version: &str) -> Option<bool> {
    let terms: Vec<&str> = predicate.split_whitespace().collect();
    if terms.is_empty() || terms == ["*"] {
        return Some(true);
    }
    if !is_comparable(version) {
        return None;
    }
    let mut all = true;
    for term in terms {
        all &= fabric_term(term, version)?;
    }
    Some(all)
}

fn fabric_term(term: &str, version: &str) -> Option<bool> {
    if term == "*" {
        return Some(true);
    }
    let (op, rest) = [">=", "<=", ">", "<", "=", "~", "^"]
        .iter()
        .find_map(|op| term.strip_prefix(op).map(|r| (*op, r)))
        .unwrap_or(("", term));
    let rest = rest.trim();
    if !is_comparable(rest) {
        return None;
    }
    let ord = compare(version, rest);
    Some(match op {
        ">=" => ord != Ordering::Less,
        "<=" => ord != Ordering::Greater,
        ">" => ord == Ordering::Greater,
        "<" => ord == Ordering::Less,
        "~" => ord != Ordering::Less && same_prefix(version, rest, 2),
        "^" => ord != Ordering::Less && same_prefix(version, rest, 1),
        _ if has_wildcard(rest) => wildcard_matches(rest, version),
        _ => ord == Ordering::Equal,
    })
}

fn has_wildcard(v: &str) -> bool {
    v.split('.').any(|p| matches!(p, "x" | "X" | "*"))
}

/// `1.21.x` matches `1.21`, `1.21.0`, `1.21.5`, but not `1.22`.
fn wildcard_matches(pattern: &str, version: &str) -> bool {
    let (v, _) = split(version);
    for (i, p) in pattern.split('.').enumerate() {
        if matches!(p, "x" | "X" | "*") {
            return true;
        }
        let part = v.get(i).copied().unwrap_or("0");
        if compare_parts(&[part], &[p], true) != Ordering::Equal {
            return false;
        }
    }
    true
}

/// The first `n` release parts of both versions are equal.
fn same_prefix(a: &str, b: &str, n: usize) -> bool {
    let (a, _) = split(a);
    let (b, _) = split(b);
    (0..n).all(|i| {
        let x = a.get(i).copied().unwrap_or("0");
        let y = b.get(i).copied().unwrap_or("0");
        compare_parts(&[x], &[y], true) == Ordering::Equal
    })
}

/// Whether `version` is in a Maven range (`[1.0,2.0)`, `(,1.5]`, `[1.0]`,
/// several joined by commas). A bare version is a soft requirement that
/// any version meets.
pub fn maven_matches(range: &str, version: &str) -> Option<bool> {
    let range = range.trim();
    if range.is_empty() || range == "*" {
        return Some(true);
    }
    if !range.starts_with(['[', '(']) {
        // A soft requirement ("1.0") accepts any version.
        return Some(true);
    }
    if !is_comparable(version) {
        return None;
    }
    let mut rest = range;
    let mut any = false;
    while !rest.is_empty() {
        let open = rest.chars().next()?;
        if !matches!(open, '[' | '(') {
            return None;
        }
        let end = rest.find([']', ')'])?;
        let close = rest[end..].chars().next()?;
        let inner = &rest[1..end];
        any |= maven_set(open, inner, close, version)?;
        rest = rest[end + 1..].trim_start();
        if let Some(r) = rest.strip_prefix(',') {
            rest = r.trim_start();
        } else if !rest.is_empty() {
            return None;
        }
    }
    Some(any)
}

fn maven_set(open: char, inner: &str, close: char, version: &str) -> Option<bool> {
    let bound_ok = |b: &str| b.is_empty() || is_comparable(b);
    match inner.split_once(',') {
        None => {
            let v = inner.trim();
            if open != '[' || close != ']' || !is_comparable(v) {
                return None;
            }
            Some(compare(version, v) == Ordering::Equal)
        }
        Some((lo, hi)) => {
            let (lo, hi) = (lo.trim(), hi.trim());
            if !bound_ok(lo) || !bound_ok(hi) || hi.contains(',') {
                return None;
            }
            let lower = lo.is_empty() || {
                let o = compare(version, lo);
                o == Ordering::Greater || (open == '[' && o == Ordering::Equal)
            };
            let upper = hi.is_empty() || {
                let o = compare(version, hi);
                o == Ordering::Less || (close == ']' && o == Ordering::Equal)
            };
            Some(lower && upper)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn compares_versions() {
        use Ordering::*;
        for (a, b, o) in [
            ("1.0", "1.0.0", Equal),
            ("1.2.10", "1.2.9", Greater),
            ("0.6.0+mc1.21.1", "0.6.0+mc1.20", Equal),
            ("1.0.0-beta.2", "1.0.0", Less),
            ("1.0.0-beta.2", "1.0.0-beta.10", Less),
            ("1.0.0-alpha", "1.0.0-beta", Less),
            ("19.21.0.247", "19.21", Greater),
            ("21.1.268", "21.1.70", Greater),
            ("1.0a", "1.0", Greater),
        ] {
            assert_eq!(compare(a, b), o, "{a} vs {b}");
        }
    }

    #[test]
    fn fabric_predicates() {
        let yes = |p: &str, v: &str| assert_eq!(fabric_matches(p, v), Some(true), "{p} {v}");
        let no = |p: &str, v: &str| assert_eq!(fabric_matches(p, v), Some(false), "{p} {v}");
        yes("*", "anything");
        yes(">=0.15.0", "0.16.10");
        no(">=0.15.0", "0.14.21");
        yes(">=1.21 <1.22", "1.21.1");
        no(">=1.21 <1.22", "1.22");
        yes("~1.2.3", "1.2.9");
        no("~1.2.3", "1.3.0");
        yes("^3.1", "3.9.0");
        no("^3.1", "4.0.0");
        yes("1.21.x", "1.21.4");
        no("1.21.x", "1.20.1");
        yes("0.5.8", "0.5.8");
        no("0.5.8", "0.5.9");
        yes("=1.0", "1.0.0");
        assert_eq!(fabric_matches(">=1.0", "${version}"), None);
        assert_eq!(fabric_matches(">=weird", "1.0"), None);
    }

    #[test]
    fn minecraft_versions_for_fabric() {
        let v = |id: &str| fabric_minecraft_version(id);
        assert_eq!(v("1.21.1").as_deref(), Some("1.21.1"));
        assert_eq!(v("26.1").as_deref(), Some("26.1"));
        assert_eq!(v("1.21-pre1").as_deref(), Some("1.21-beta.1"));
        assert_eq!(v("1.21.2-rc2").as_deref(), Some("1.21.2-rc.2"));
        assert_eq!(v("1.14 Pre-Release 3").as_deref(), Some("1.14-beta.3"));
        assert_eq!(v("26.1-snapshot-4").as_deref(), Some("26.1-alpha.4"));
        assert_eq!(v("24w14a"), None);
        assert_eq!(v("1.21-pre"), None);
        assert_eq!(
            fabric_matches(">=1.21", &v("1.21-rc1").unwrap()),
            Some(false)
        );
        assert_eq!(
            fabric_matches(">=1.21-", &v("1.21-rc1").unwrap()),
            Some(true)
        );
    }

    #[test]
    fn fabric_alternatives() {
        let r = VersionRange::Fabric(vec!["1.20.1".into(), ">=1.21".into()]);
        assert_eq!(r.matches("1.21.1"), Some(true));
        assert_eq!(r.matches("1.20.1"), Some(true));
        assert_eq!(r.matches("1.20.4"), Some(false));
        assert!(VersionRange::Fabric(vec!["*".into()]).is_any());
        assert!(VersionRange::Maven("*".into()).is_any());
        assert!(VersionRange::Maven("4".into()).is_any());
        assert!(!VersionRange::Maven("[4,)".into()).is_any());
    }

    #[test]
    fn maven_ranges() {
        let yes = |r: &str, v: &str| assert_eq!(maven_matches(r, v), Some(true), "{r} {v}");
        let no = |r: &str, v: &str| assert_eq!(maven_matches(r, v), Some(false), "{r} {v}");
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
        yes("1.0", "0.1");
        yes("", "1");
        assert_eq!(maven_matches("[1.0,", "1.0"), None);
        assert_eq!(maven_matches("[1.0,)", "${file.jarVersion}"), None);
        assert_eq!(
            VersionRange::Maven("[3.0,)".into()).matches("2.9"),
            Some(false)
        );
    }
}
