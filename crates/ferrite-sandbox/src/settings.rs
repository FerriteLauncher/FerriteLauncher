//! What the player chose for the games of a profile, in parts that do not
//! depend on each other, and how that is written down.
//!
//! Until there were parts, a profile had one of three levels: none, the
//! files, or the files and the network. An older Ferrite still reads them, so
//! the file has the level that protects at least as much, and the parts
//! beside it where they are not what the level says ([`Parts`]).

use std::str::FromStr;

use serde::{Deserialize, Serialize};

use crate::network::{NetworkAccess, NetworkRule, NetworkRules, NetworkSettings};
use crate::{Protection, SharedFolder};

/// What the games of a profile may do. The default keeps nothing from them.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(from = "Written", into = "Written")]
pub struct SandboxSettings {
    /// Whether the game is kept from the user's files and other programs.
    pub files: bool,
    /// Folders of the user's that the game may use all the same.
    pub folders: Vec<SharedFolder>,
    pub network: NetworkSettings,
    /// Whether the game gets the account's Minecraft access token itself.
    /// Otherwise it gets a stand-in, and the launcher keeps the token.
    pub real_token: bool,
}

impl Default for SandboxSettings {
    fn default() -> Self {
        SandboxSettings {
            files: false,
            folders: Vec::new(),
            network: NetworkSettings::default(),
            real_token: true,
        }
    }
}

impl SandboxSettings {
    /// The files and the token are kept from the game, and the network is
    /// allowed: what is worth having in every profile.
    pub fn recommended() -> Self {
        SandboxSettings {
            files: true,
            real_token: false,
            ..Self::default()
        }
    }

    /// What the operating system has to enforce for it.
    pub fn protection(&self) -> Protection {
        Protection {
            files: self.files,
            network: self.network.access,
        }
    }

    pub fn blocks_network(&self) -> bool {
        self.protection().blocks_network()
    }

    /// Whether something is kept from the game that it can still get at,
    /// because its files are open: a mod that is made for that can change the
    /// rules in Ferrite's own files, have another program connect for it, and
    /// read the token where the system keeps it.
    pub fn can_be_got_around(&self) -> bool {
        !self.files && (self.protection().is_any() || !self.real_token)
    }

    fn choice(&self) -> SandboxChoice {
        SandboxChoice {
            files: Some(self.files),
            network: Some(self.network.access),
            real_token: Some(self.real_token),
        }
    }
}

/// Some of the parts, for an edit or a template. `None` leaves one as it is.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(from = "WrittenChoice", into = "WrittenChoice")]
pub struct SandboxChoice {
    pub files: Option<bool>,
    pub network: Option<NetworkAccess>,
    pub real_token: Option<bool>,
}

impl SandboxChoice {
    pub fn is_empty(&self) -> bool {
        *self == SandboxChoice::default()
    }

    pub fn apply(&self, to: &mut SandboxSettings) {
        if let Some(files) = self.files {
            to.files = files;
        }
        if let Some(access) = self.network {
            to.network.access = access;
        }
        if let Some(real) = self.real_token {
            to.real_token = real;
        }
    }

    /// These, and those of `other` where there are none.
    #[must_use]
    pub fn or(self, other: SandboxChoice) -> Self {
        SandboxChoice {
            files: self.files.or(other.files),
            network: self.network.or(other.network),
            real_token: self.real_token.or(other.real_token),
        }
    }
}

/// How a profile was protected before there were parts. It is still read, in
/// files and on the command line.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Level {
    #[default]
    Off,
    Filesystem,
    Strict,
}

impl Level {
    /// The parts that a profile with this level and `rules` has.
    pub fn parts(self, rules: &NetworkRules, real_token: bool) -> SandboxChoice {
        let has_rules = rules.block_others || !rules.rules.is_empty();
        SandboxChoice {
            files: Some(self != Level::Off),
            network: Some(match self {
                Level::Strict => NetworkAccess::Blocked,
                Level::Filesystem if has_rules => NetworkAccess::Rules,
                Level::Off | Level::Filesystem => NetworkAccess::Allowed,
            }),
            // Without a level, every game got it.
            real_token: Some(real_token || self == Level::Off),
        }
    }

    /// The one that protects at least as much as `parts`, for an older
    /// Ferrite.
    fn at_least(parts: &SandboxChoice) -> Self {
        match (parts.files, parts.network, parts.real_token) {
            (_, Some(NetworkAccess::Blocked), _) => Level::Strict,
            (Some(true), _, _) | (_, Some(NetworkAccess::Rules), _) | (_, _, Some(false)) => {
                Level::Filesystem
            }
            _ => Level::Off,
        }
    }
}

impl FromStr for Level {
    type Err = String;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s.to_ascii_lowercase().as_str() {
            "off" => Ok(Level::Off),
            "filesystem" => Ok(Level::Filesystem),
            "strict" => Ok(Level::Strict),
            _ => Err(format!(
                "unknown sandbox level {s:?} (expected off, filesystem or strict)"
            )),
        }
    }
}

/// The parts where they are not what the level says.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
struct Parts {
    /// The level that was written with them. With another one they are out
    /// of date: an older Ferrite, which keeps what it does not know, has
    /// changed the level.
    level: Level,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    files: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    network: Option<NetworkAccess>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    real_token: Option<bool>,
}

impl Parts {
    fn new(level: Level, choice: SandboxChoice) -> Self {
        Parts {
            level,
            files: choice.files,
            network: choice.network,
            real_token: choice.real_token,
        }
    }

    /// What is written here, if it still counts.
    fn with(self, level: Level) -> Option<SandboxChoice> {
        (self.level == level).then_some(SandboxChoice {
            files: self.files,
            network: self.network,
            real_token: self.real_token,
        })
    }
}

fn is_default<T: Default + PartialEq>(value: &T) -> bool {
    *value == T::default()
}

/// [`SandboxSettings`] in the file of a profile, among its other settings.
#[derive(Serialize, Deserialize)]
struct Written {
    #[serde(default, skip_serializing_if = "is_default")]
    sandbox: Level,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    sandbox_parts: Option<Parts>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    sandbox_folders: Vec<SharedFolder>,
    /// Files of the first versions have a list of the only servers.
    #[serde(
        default,
        alias = "sandbox_servers",
        deserialize_with = "rules_or_servers",
        skip_serializing_if = "is_default"
    )]
    sandbox_network: NetworkRules,
    #[serde(default, skip_serializing_if = "is_default")]
    real_token: bool,
}

/// The rules for the network, or the list of the only servers that was there
/// before them.
fn rules_or_servers<'de, D: serde::Deserializer<'de>>(d: D) -> Result<NetworkRules, D::Error> {
    #[derive(Deserialize)]
    #[serde(untagged)]
    enum Written {
        Servers(Option<Vec<String>>),
        Rules(NetworkRules),
    }
    let servers = match Written::deserialize(d)? {
        Written::Rules(rules) => return Ok(rules),
        Written::Servers(None) => return Ok(NetworkRules::default()),
        Written::Servers(Some(servers)) => servers,
    };
    let mut rules = NetworkRules {
        block_others: true,
        ..NetworkRules::default()
    };
    for server in servers {
        let site = server.parse().map_err(serde::de::Error::custom)?;
        rules.set(NetworkRule { allow: true, site });
    }
    Ok(rules)
}

impl From<Written> for SandboxSettings {
    fn from(w: Written) -> Self {
        let implied = w.sandbox.parts(&w.sandbox_network, w.real_token);
        let parts = w.sandbox_parts.and_then(|p| p.with(w.sandbox));
        let mut settings = SandboxSettings {
            folders: w.sandbox_folders,
            network: NetworkSettings {
                access: NetworkAccess::Allowed,
                rules: w.sandbox_network,
            },
            ..SandboxSettings::default()
        };
        parts.unwrap_or_default().or(implied).apply(&mut settings);
        settings
    }
}

impl From<SandboxSettings> for Written {
    fn from(s: SandboxSettings) -> Self {
        let choice = s.choice();
        let level = Level::at_least(&choice);
        let real_token = s.real_token && level != Level::Off;
        let implied = level.parts(&s.network.rules, real_token);
        Written {
            sandbox: level,
            sandbox_parts: (choice != implied).then(|| Parts::new(level, choice)),
            sandbox_folders: s.folders,
            sandbox_network: s.network.rules,
            real_token,
        }
    }
}

/// [`SandboxChoice`] in the file of a template.
#[derive(Serialize, Deserialize)]
struct WrittenChoice {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    sandbox: Option<Level>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    sandbox_parts: Option<Parts>,
}

impl From<WrittenChoice> for SandboxChoice {
    fn from(w: WrittenChoice) -> Self {
        let level = w.sandbox.unwrap_or_default();
        let parts = w.sandbox_parts.and_then(|p| p.with(level));
        // The rules of a profile are not in a template.
        let implied = || w.sandbox.map(|l| l.parts(&NetworkRules::default(), false));
        parts.or_else(implied).unwrap_or_default()
    }
}

impl From<SandboxChoice> for WrittenChoice {
    fn from(choice: SandboxChoice) -> Self {
        if choice.is_empty() {
            return WrittenChoice {
                sandbox: None,
                sandbox_parts: None,
            };
        }
        let level = Level::at_least(&choice);
        let implied = level.parts(&NetworkRules::default(), false);
        // One that leaves the parts of a new profile to the default has no
        // level that says so.
        let has_level = level != Level::Off || choice == implied;
        WrittenChoice {
            sandbox: has_level.then_some(level),
            sandbox_parts: (choice != implied).then(|| Parts::new(level, choice)),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rules(block_others: bool, blocked: &[&str]) -> NetworkRules {
        let rule = |site: &&str| NetworkRule {
            allow: false,
            site: site.parse().unwrap(),
        };
        NetworkRules {
            block_others,
            rules: blocked.iter().map(rule).collect(),
            ..NetworkRules::default()
        }
    }

    fn read(json: &str) -> SandboxSettings {
        serde_json::from_str(json).unwrap()
    }

    #[test]
    fn older_files_keep_their_protection() {
        use NetworkAccess::{Allowed, Blocked, Rules};
        for (json, files, network, real_token) in [
            ("{}", false, Allowed, true),
            (r#"{"sandbox":"off"}"#, false, Allowed, true),
            // Rules did not count without a level.
            (
                r#"{"sandbox_network":{"block_others":true}}"#,
                false,
                Allowed,
                true,
            ),
            (r#"{"sandbox":"filesystem"}"#, true, Allowed, false),
            (
                r#"{"sandbox":"filesystem","real_token":true}"#,
                true,
                Allowed,
                true,
            ),
            (
                r#"{"sandbox":"filesystem","sandbox_network":{"block_others":true}}"#,
                true,
                Rules,
                false,
            ),
            (
                r#"{"sandbox":"filesystem","sandbox_network":{"rules":[{"block":"a.example"}]}}"#,
                true,
                Rules,
                false,
            ),
            (
                r#"{"sandbox":"filesystem","sandbox_network":{"keep_https_closed":true}}"#,
                true,
                Allowed,
                false,
            ),
            (
                r#"{"sandbox":"filesystem","sandbox_servers":["mc.example.com"]}"#,
                true,
                Rules,
                false,
            ),
            (r#"{"sandbox":"strict"}"#, true, Blocked, false),
            (
                r#"{"sandbox":"strict","sandbox_network":{"rules":[{"block":"a.example"}]}}"#,
                true,
                Blocked,
                false,
            ),
        ] {
            let s = read(json);
            assert_eq!(
                (s.files, s.network.access, s.real_token),
                (files, network, real_token),
                "{json}"
            );
            // And nothing else is in the file after it was saved again.
            let again = serde_json::to_value(&s).unwrap();
            assert!(again.get("sandbox_parts").is_none(), "{again}");
            assert_eq!(read(&again.to_string()), s);
        }
        assert!(serde_json::from_str::<SandboxSettings>(r#"{"sandbox":"maximum"}"#).is_err());
        let servers = read(r#"{"sandbox_servers":["mc.example.com","203.0.113.7:25566"]}"#);
        assert!(servers.network.rules.block_others);
        let sites: Vec<_> = (servers.network.rules.rules.iter())
            .map(|r| (r.allow, r.site.to_string()))
            .collect();
        assert_eq!(
            sites,
            [
                (true, "mc.example.com".to_owned()),
                (true, "203.0.113.7:25566".to_owned())
            ]
        );
    }

    /// Every combination is read as it was written, and an older Ferrite,
    /// which knows only the level, protects at least as much.
    #[test]
    fn every_combination_is_kept() {
        for files in [false, true] {
            for access in NetworkAccess::ALL {
                for real_token in [false, true] {
                    for rules in [
                        rules(false, &[]),
                        rules(true, &[]),
                        rules(false, &["a.example"]),
                    ] {
                        let s = SandboxSettings {
                            files,
                            folders: Vec::new(),
                            network: NetworkSettings {
                                access,
                                rules: rules.clone(),
                            },
                            real_token,
                        };
                        let json = serde_json::to_value(&s).unwrap();
                        assert_eq!(read(&json.to_string()), s, "{json}");
                        let w: Written = serde_json::from_value(json.clone()).unwrap();
                        let old = w.sandbox.parts(&w.sandbox_network, w.real_token);
                        assert!(old.files >= Some(files), "{json}");
                        assert!(old.real_token <= Some(real_token), "{json}");
                        let freer = match access {
                            NetworkAccess::Allowed => false,
                            NetworkAccess::Rules => {
                                old.network == Some(NetworkAccess::Allowed)
                                    && rules != NetworkRules::default()
                            }
                            NetworkAccess::Blocked => old.network != Some(access),
                        };
                        assert!(!freer, "{json}");
                    }
                }
            }
        }
    }

    #[test]
    fn a_level_that_an_older_ferrite_changed_counts() {
        let s = SandboxSettings {
            network: NetworkSettings::following(rules(true, &[])),
            ..SandboxSettings::default()
        };
        let json = serde_json::to_string(&s).unwrap();
        assert!(json.contains(r#""files":false"#), "{json}");
        let strict = read(&json.replace(r#"{"sandbox":"filesystem""#, r#"{"sandbox":"strict""#));
        assert!(strict.files && strict.blocks_network());
    }

    #[test]
    fn templates_say_only_some_parts() {
        let none = SandboxChoice::default();
        let read = |json: &str| serde_json::from_str::<SandboxChoice>(json).unwrap();
        let all = |files, network, real_token| SandboxChoice {
            files: Some(files),
            network: Some(network),
            real_token: Some(real_token),
        };
        assert_eq!(read("{}"), none);
        for (level, choice) in [
            ("off", all(false, NetworkAccess::Allowed, true)),
            ("filesystem", all(true, NetworkAccess::Allowed, false)),
            ("strict", all(true, NetworkAccess::Blocked, false)),
        ] {
            let json = format!(r#"{{"sandbox":"{level}"}}"#);
            assert_eq!(read(&json), choice);
            assert_eq!(serde_json::to_string(&choice).unwrap(), json);
        }
        let parts = [None, Some(false), Some(true)];
        for files in parts {
            for real_token in parts {
                for network in [None].into_iter().chain(NetworkAccess::ALL.map(Some)) {
                    let choice = SandboxChoice {
                        files,
                        network,
                        real_token,
                    };
                    let json = serde_json::to_string(&choice).unwrap();
                    assert_eq!(read(&json), choice, "{json}");
                }
            }
        }
    }
}
