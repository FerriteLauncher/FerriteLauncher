//! Rule evaluation for version metadata.
//!
//! Libraries and arguments in a version JSON may carry a list of rules.
//! An item is used when the *last matching* rule has the `allow` action.
//! An empty rule list always allows the item.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

/// Operating system names as spelled in version metadata.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum OsName {
    Windows,
    Osx,
    Linux,
    #[serde(other)]
    Unknown,
}

impl OsName {
    pub fn current() -> Self {
        if cfg!(target_os = "windows") {
            OsName::Windows
        } else if cfg!(target_os = "macos") {
            OsName::Osx
        } else if cfg!(target_os = "linux") {
            OsName::Linux
        } else {
            OsName::Unknown
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            OsName::Windows => "windows",
            OsName::Osx => "osx",
            OsName::Linux => "linux",
            OsName::Unknown => "unknown",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Action {
    Allow,
    Disallow,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct OsRule {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<OsName>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub arch: Option<String>,
    /// A regular expression matched against the OS version.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub version: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Rule {
    pub action: Action,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub os: Option<OsRule>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub features: Option<BTreeMap<String, bool>>,
}

/// Feature flags that conditional game arguments may depend on.
pub mod features {
    pub const IS_DEMO_USER: &str = "is_demo_user";
    pub const HAS_CUSTOM_RESOLUTION: &str = "has_custom_resolution";
    pub const HAS_QUICK_PLAYS_SUPPORT: &str = "has_quick_plays_support";
    pub const IS_QUICK_PLAY_SINGLEPLAYER: &str = "is_quick_play_singleplayer";
    pub const IS_QUICK_PLAY_MULTIPLAYER: &str = "is_quick_play_multiplayer";
    pub const IS_QUICK_PLAY_REALMS: &str = "is_quick_play_realms";
}

/// The environment that rules are evaluated against.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Environment {
    pub os: OsName,
    /// Architecture in metadata spelling: `x86`, `x86_64`, `arm64`, `arm32`.
    pub arch: String,
    /// Operating system version string, if known.
    pub os_version: String,
    /// Enabled feature flags. Missing flags count as `false`.
    pub features: BTreeMap<String, bool>,
}

impl Environment {
    /// Environment of the running process with no features enabled.
    pub fn current() -> Self {
        Self {
            os: OsName::current(),
            arch: current_arch().to_owned(),
            os_version: String::new(),
            features: BTreeMap::new(),
        }
    }

    pub fn with_feature(mut self, name: &str, enabled: bool) -> Self {
        self.features.insert(name.to_owned(), enabled);
        self
    }

    /// `"64"` or `"32"`, used to substitute `${arch}` in native classifiers.
    pub fn arch_bits(&self) -> &'static str {
        match self.arch.as_str() {
            "x86" | "arm32" => "32",
            _ => "64",
        }
    }

    fn feature(&self, name: &str) -> bool {
        self.features.get(name).copied().unwrap_or(false)
    }
}

/// Architecture of the running process in metadata spelling.
pub fn current_arch() -> &'static str {
    match std::env::consts::ARCH {
        "x86" => "x86",
        "x86_64" => "x86_64",
        "aarch64" => "arm64",
        "arm" => "arm32",
        other => other,
    }
}

impl Rule {
    /// Whether this rule's conditions match the environment
    /// (regardless of its action).
    pub fn matches(&self, env: &Environment) -> bool {
        if let Some(os) = &self.os {
            if let Some(name) = os.name {
                if name != env.os {
                    return false;
                }
            }
            if let Some(arch) = &os.arch {
                if !arch_matches(arch, &env.arch) {
                    return false;
                }
            }
            if let Some(pattern) = &os.version {
                match regex::Regex::new(pattern) {
                    Ok(re) if re.is_match(&env.os_version) => {}
                    _ => return false,
                }
            }
        }
        if let Some(features) = &self.features {
            for (name, wanted) in features {
                if env.feature(name) != *wanted {
                    return false;
                }
            }
        }
        true
    }
}

fn arch_matches(rule_arch: &str, env_arch: &str) -> bool {
    if rule_arch == env_arch {
        return true;
    }
    // Older metadata uses "x86" for 32-bit x86 only; newer metadata may use
    // "x86_64"/"amd64" interchangeably and "aarch64" for arm64.
    matches!(
        (rule_arch, env_arch),
        ("amd64", "x86_64") | ("aarch64", "arm64")
    )
}

/// Evaluate a rule list. Empty lists allow; otherwise the last matching
/// rule decides, and no match means disallow.
pub fn is_allowed(rules: &[Rule], env: &Environment) -> bool {
    if rules.is_empty() {
        return true;
    }
    let mut allowed = false;
    for rule in rules {
        if rule.matches(env) {
            allowed = rule.action == Action::Allow;
        }
    }
    allowed
}

#[cfg(test)]
mod tests {
    use super::*;

    fn env(os: OsName, arch: &str) -> Environment {
        Environment {
            os,
            arch: arch.into(),
            os_version: "10.0".into(),
            features: BTreeMap::new(),
        }
    }

    fn rules(json: &str) -> Vec<Rule> {
        serde_json::from_str(json).unwrap()
    }

    #[test]
    fn empty_rules_allow() {
        assert!(is_allowed(&[], &env(OsName::Linux, "x86_64")));
    }

    #[test]
    fn allow_all_except_osx() {
        let r = rules(r#"[{"action":"allow"},{"action":"disallow","os":{"name":"osx"}}]"#);
        assert!(is_allowed(&r, &env(OsName::Linux, "x86_64")));
        assert!(!is_allowed(&r, &env(OsName::Osx, "arm64")));
    }

    #[test]
    fn only_on_osx() {
        let r = rules(r#"[{"action":"allow","os":{"name":"osx"}}]"#);
        assert!(!is_allowed(&r, &env(OsName::Windows, "x86_64")));
        assert!(is_allowed(&r, &env(OsName::Osx, "x86_64")));
    }

    #[test]
    fn arch_rule() {
        let r = rules(r#"[{"action":"allow","os":{"arch":"x86"}}]"#);
        assert!(!is_allowed(&r, &env(OsName::Windows, "x86_64")));
        assert!(is_allowed(&r, &env(OsName::Windows, "x86")));
    }

    #[test]
    fn version_regex() {
        let r = rules(r#"[{"action":"allow","os":{"name":"windows","version":"^10\\."}}]"#);
        assert!(is_allowed(&r, &env(OsName::Windows, "x86_64")));
        let mut e = env(OsName::Windows, "x86_64");
        e.os_version = "6.1".into();
        assert!(!is_allowed(&r, &e));
    }

    #[test]
    fn features() {
        let r = rules(r#"[{"action":"allow","features":{"has_custom_resolution":true}}]"#);
        let e = env(OsName::Linux, "x86_64");
        assert!(!is_allowed(&r, &e));
        let e = e.with_feature(features::HAS_CUSTOM_RESOLUTION, true);
        assert!(is_allowed(&r, &e));
    }

    #[test]
    fn unknown_os_name_parses() {
        let r = rules(r#"[{"action":"allow","os":{"name":"solaris"}}]"#);
        assert!(!is_allowed(&r, &env(OsName::Linux, "x86_64")));
    }
}
