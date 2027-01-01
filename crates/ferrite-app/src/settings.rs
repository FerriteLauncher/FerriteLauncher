//! Settings of the desktop app, kept in `<root>/settings.json`.
//!
//! The command line takes the same values as flags and `FERRITE_*`
//! environment variables, so it does not read this file. Secrets are not
//! stored here: the CurseForge API key lives in the system keychain
//! ([`crate::secrets`]).

use std::path::{Path, PathBuf};

use ferrite_launcher::{LauncherConfig, ShownVersions, group_key};
use serde::{Deserialize, Serialize};

/// File name of the settings under the data root.
pub const SETTINGS_FILE: &str = "settings.json";

/// Light, dark or black appearance of the UI.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(from = "ThemeOnDisk", into = "ThemeOnDisk")]
pub enum ThemeSetting {
    /// Follow the operating system.
    #[default]
    System,
    Light,
    Dark,
    /// Darker than `Dark`: pure black surfaces.
    Black,
}

impl ThemeSetting {
    pub const ALL: [ThemeSetting; 4] = [
        ThemeSetting::System,
        ThemeSetting::Light,
        ThemeSetting::Dark,
        ThemeSetting::Black,
    ];

    pub fn key(self) -> &'static str {
        match self {
            ThemeSetting::System => "system",
            ThemeSetting::Light => "light",
            ThemeSetting::Dark => "dark",
            ThemeSetting::Black => "black",
        }
    }
}

/// How [`ThemeSetting`] is written: `Black` is `"theme": "dark"` with
/// `"theme_black": true` beside it. Versions from before `Black` know only
/// the first three values of `theme` and reject the whole file, with every
/// other setting in it, on a fourth; this way they show their dark theme.
#[derive(Clone, Copy, Default, Serialize, Deserialize)]
#[serde(default)]
struct ThemeOnDisk {
    theme: ThemeName,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    theme_black: bool,
}

#[derive(Clone, Copy, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
enum ThemeName {
    #[default]
    System,
    Light,
    Dark,
}

impl From<ThemeOnDisk> for ThemeSetting {
    fn from(disk: ThemeOnDisk) -> Self {
        match disk.theme {
            ThemeName::System => ThemeSetting::System,
            ThemeName::Light => ThemeSetting::Light,
            ThemeName::Dark if disk.theme_black => ThemeSetting::Black,
            ThemeName::Dark => ThemeSetting::Dark,
        }
    }
}

impl From<ThemeSetting> for ThemeOnDisk {
    fn from(setting: ThemeSetting) -> Self {
        ThemeOnDisk {
            theme: match setting {
                ThemeSetting::System => ThemeName::System,
                ThemeSetting::Light => ThemeName::Light,
                ThemeSetting::Dark | ThemeSetting::Black => ThemeName::Dark,
            },
            theme_black: setting == ThemeSetting::Black,
        }
    }
}

/// What closing the window of the desktop app does.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum OnClose {
    /// Quit. A game that is played goes on, and its play time counts.
    #[default]
    Quit,
    /// Stay in the system tray while something of a profile runs: its game,
    /// its server or a search for problem mods. Quit otherwise.
    StayWhileRunning,
    /// Stay in the system tray until the user quits there.
    Stay,
}

impl OnClose {
    pub const ALL: [OnClose; 3] = [OnClose::Quit, OnClose::StayWhileRunning, OnClose::Stay];
}

/// What Discord shows on the player's profile while a game is played
/// (Ferrite's Rich Presence, see [`crate::presence`]).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DiscordPresence {
    /// Nothing; Ferrite does not talk to Discord.
    Off,
    /// That Minecraft is played, its version and mod loader.
    Game,
    /// The same, and the name of the profile.
    #[default]
    GameAndProfile,
}

impl DiscordPresence {
    pub const ALL: [DiscordPresence; 3] = [
        DiscordPresence::Off,
        DiscordPresence::Game,
        DiscordPresence::GameAndProfile,
    ];
}

/// Endpoint URLs that replace the official services (mirrors, proxies,
/// tests). `None` keeps the default.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Mirrors {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub manifest_url: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub assets_url: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub runtime_index_url: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub fabric_meta_url: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub neoforge_maven_url: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub modrinth_url: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub curseforge_url: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub services_url: Option<String>,
}

/// The environment variables the command line reads for each mirror, in
/// the order of [`Mirrors::fields_mut`].
pub const MIRROR_VARIABLES: [&str; 8] = [
    "FERRITE_MANIFEST_URL",
    "FERRITE_ASSETS_URL",
    "FERRITE_RUNTIME_INDEX_URL",
    "FERRITE_FABRIC_META_URL",
    "FERRITE_NEOFORGE_MAVEN_URL",
    "FERRITE_MODRINTH_URL",
    "FERRITE_CURSEFORGE_URL",
    "FERRITE_SERVICES_URL",
];

impl Mirrors {
    /// Each mirror with a short label, in a fixed order.
    pub fn fields_mut(&mut self) -> [(&'static str, &mut Option<String>); 8] {
        [
            ("Version manifest", &mut self.manifest_url),
            ("Assets", &mut self.assets_url),
            ("Java runtime index", &mut self.runtime_index_url),
            ("Fabric metadata", &mut self.fabric_meta_url),
            ("NeoForge maven", &mut self.neoforge_maven_url),
            ("Modrinth API", &mut self.modrinth_url),
            ("CurseForge API", &mut self.curseforge_url),
            ("Minecraft services", &mut self.services_url),
        ]
    }

    /// The mirrors given by `FERRITE_*` environment variables, as the
    /// command line reads them. Empty values count as unset.
    pub fn from_env() -> Self {
        Self::from_lookup(|name| std::env::var(name).ok())
    }

    fn from_lookup(lookup: impl Fn(&str) -> Option<String>) -> Self {
        let mut m = Mirrors::default();
        for ((_, field), var) in m.fields_mut().into_iter().zip(MIRROR_VARIABLES) {
            *field = lookup(var).filter(|v| !v.trim().is_empty());
        }
        m
    }

    /// `other`'s values where it has one, ours otherwise.
    pub fn overridden_by(&self, other: &Mirrors) -> Mirrors {
        let mut out = self.clone();
        let mut other = other.clone();
        for ((_, mine), (_, theirs)) in out.fields_mut().into_iter().zip(other.fields_mut()) {
            if let Some(v) = theirs.take() {
                *mine = Some(v);
            }
        }
        out
    }

    /// Write the set mirrors into `config`.
    pub fn apply(&self, config: &mut LauncherConfig) {
        if let Some(u) = &self.manifest_url {
            config.endpoints.manifest_url = u.clone();
        }
        if let Some(u) = &self.assets_url {
            config.endpoints.assets_base_url = u.clone();
        }
        if let Some(u) = &self.runtime_index_url {
            config.runtime_index_url = u.clone();
        }
        if let Some(u) = &self.fabric_meta_url {
            config.loader_endpoints.fabric_meta_url = u.clone();
        }
        if let Some(u) = &self.neoforge_maven_url {
            config.loader_endpoints.neoforge_maven_url = u.clone();
        }
        if let Some(u) = &self.modrinth_url {
            config.mod_endpoints.modrinth_url = u.clone();
        }
        if let Some(u) = &self.curseforge_url {
            config.mod_endpoints.curseforge_url = u.clone();
        }
        if let Some(u) = &self.services_url {
            config.services_url = u.clone();
        }
    }
}

/// Saved window size in logical pixels.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct WindowSize {
    pub width: u32,
    pub height: u32,
}

/// Ferrite's own Azure application (client) id, which Mojang has approved
/// for the Minecraft API. It is no secret: the device code flow uses it
/// without one, and Microsoft shows whose application it is at the sign-in.
pub const DEFAULT_CLIENT_ID: &str = "bba63a85-1b3e-4e7e-b401-6e5b65b279a3";

/// The client id to sign in with: `own` without surrounding blanks, or
/// [`DEFAULT_CLIENT_ID`] when there is none.
pub fn client_id_or_default(own: Option<&str>) -> &str {
    own.map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or(DEFAULT_CLIENT_ID)
}

/// Everything in `settings.json`. Unknown and missing fields are
/// tolerated, so older and newer versions can share the file.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct AppSettings {
    /// An Azure application (client) id to sign in with instead of
    /// [`DEFAULT_CLIENT_ID`].
    #[serde(skip_serializing_if = "Option::is_none")]
    pub microsoft_client_id: Option<String>,
    /// Parallel downloads; `None` for the default (16).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub concurrency: Option<usize>,
    #[serde(flatten)]
    pub theme: ThemeSetting,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub window: Option<WindowSize>,
    /// What closing the window does.
    pub on_close: OnClose,
    /// What Discord shows while a game is played.
    pub discord_presence: DiscordPresence,
    /// Whether Discord also says that Ferrite is open while no game is
    /// played. Nothing with [`DiscordPresence::Off`].
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub discord_while_open: bool,
    /// Whether the user was told where Ferrite is after its window closed
    /// for the first time.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub tray_explained: bool,
    /// Which versions of mods and modpacks there are to choose from,
    /// wherever one is added, updated or changed.
    pub shown_versions: ShownVersions,
    /// Profile groups that are folded in the sidebar, by their
    /// [`group_key`].
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub folded_groups: Vec<String>,
    pub mirrors: Mirrors,
    /// Whether the network helper of the Windows sandbox was turned on
    /// here, so that games can have rules for single addresses. Turning it
    /// on installs the helper, which Windows asks an administrator for.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub windows_network_rules: bool,
}

#[derive(Debug, thiserror::Error)]
pub enum SettingsError {
    #[error("could not read the settings file {path}")]
    Read {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },
    #[error("the settings file {path} is not valid")]
    Parse {
        path: PathBuf,
        #[source]
        source: serde_json::Error,
    },
    #[error("could not write the settings file {path}")]
    Write {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },
}

/// Path of the settings file under `root`.
pub fn settings_path(root: &Path) -> PathBuf {
    root.join(SETTINGS_FILE)
}

impl AppSettings {
    /// Read the settings under `root`; defaults when there is no file yet.
    pub fn load(root: &Path) -> Result<Self, SettingsError> {
        let path = settings_path(root);
        let bytes = match std::fs::read(&path) {
            Ok(b) => b,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Self::default()),
            Err(source) => return Err(SettingsError::Read { path, source }),
        };
        serde_json::from_slice(&bytes).map_err(|source| SettingsError::Parse { path, source })
    }

    /// Write the settings under `root`, replacing the file in one step so
    /// a crash never leaves half a file.
    pub fn save(&self, root: &Path) -> Result<(), SettingsError> {
        let path = settings_path(root);
        let write = |path: &Path| -> std::io::Result<()> {
            std::fs::create_dir_all(root)?;
            let tmp = path.with_extension("json.tmp");
            let mut bytes = serde_json::to_vec_pretty(self).expect("settings serialize");
            bytes.push(b'\n');
            std::fs::write(&tmp, bytes)?;
            std::fs::rename(&tmp, path)
        };
        write(&path).map_err(|source| SettingsError::Write { path, source })
    }

    pub fn is_group_folded(&self, name: &str) -> bool {
        self.folded_groups.contains(&group_key(name))
    }

    pub fn set_group_folded(&mut self, name: &str, folded: bool) {
        let key = group_key(name);
        self.folded_groups.retain(|k| *k != key);
        if folded {
            self.folded_groups.push(key);
            self.folded_groups.sort();
        }
    }

    /// Concurrency to use, with the default filled in.
    pub fn concurrency_or_default(&self) -> usize {
        self.concurrency.filter(|c| *c > 0).unwrap_or(16)
    }

    /// The client id to sign in with: the one set here, or Ferrite's own.
    pub fn client_id(&self) -> &str {
        client_id_or_default(self.microsoft_client_id.as_deref())
    }

    /// Apply the mirrors (with `env` taking precedence), the concurrency and
    /// which versions show to `config`.
    pub fn apply(&self, config: &mut LauncherConfig, env: &Mirrors) {
        self.mirrors.overridden_by(env).apply(config);
        config.concurrency = self.concurrency_or_default();
        config.shown_versions = self.shown_versions;
    }
}

#[cfg(test)]
mod tests {
    use ferrite_launcher::Channel;

    use super::*;

    #[test]
    fn missing_file_gives_defaults() {
        let dir = tempfile::tempdir().unwrap();
        assert_eq!(
            AppSettings::load(dir.path()).unwrap(),
            AppSettings::default()
        );
    }

    #[test]
    fn folding_groups() {
        let mut s = AppSettings::default();
        s.set_group_folded("Zoo", true);
        s.set_group_folded("Friends", true);
        s.set_group_folded("zoo", true);
        assert_eq!(s.folded_groups, ["friends", "zoo"]);
        assert!(s.is_group_folded("ZOO"));
        s.set_group_folded("ZOO", false);
        assert_eq!(s.folded_groups, ["friends"]);
    }

    #[test]
    fn round_trip() {
        let dir = tempfile::tempdir().unwrap();
        let s = AppSettings {
            microsoft_client_id: Some("abc".into()),
            concurrency: Some(4),
            theme: ThemeSetting::Dark,
            window: Some(WindowSize {
                width: 1100,
                height: 720,
            }),
            on_close: OnClose::StayWhileRunning,
            discord_presence: DiscordPresence::Off,
            discord_while_open: true,
            tray_explained: true,
            shown_versions: ShownVersions {
                channel: Channel::Alpha,
                unfit: true,
            },
            folded_groups: vec!["modded".into()],
            mirrors: Mirrors {
                modrinth_url: Some("http://127.0.0.1:1/".into()),
                ..Default::default()
            },
            windows_network_rules: true,
        };
        s.save(dir.path()).unwrap();
        assert_eq!(AppSettings::load(dir.path()).unwrap(), s);
        assert!(!dir.path().join("settings.json.tmp").exists());
    }

    /// Files from before the setting show the game and the profile.
    #[test]
    fn discord_shows_the_profile_unless_told_otherwise() {
        let old: AppSettings = serde_json::from_str(r#"{"on_close": "quit"}"#).unwrap();
        assert_eq!(old.discord_presence, DiscordPresence::GameAndProfile);
        assert!(!old.discord_while_open);
        for shows in DiscordPresence::ALL {
            let s = AppSettings {
                discord_presence: shows,
                ..Default::default()
            };
            let back: AppSettings =
                serde_json::from_value(serde_json::to_value(&s).unwrap()).unwrap();
            assert_eq!(back, s);
        }
    }

    #[test]
    fn every_theme_round_trips() {
        let dir = tempfile::tempdir().unwrap();
        for theme in ThemeSetting::ALL {
            let s = AppSettings {
                theme,
                concurrency: Some(4),
                ..Default::default()
            };
            s.save(dir.path()).unwrap();
            assert_eq!(AppSettings::load(dir.path()).unwrap(), s);
        }
    }

    /// Versions from before the black theme fail on a `theme` they do not
    /// know and then start with the default settings.
    #[test]
    fn black_is_dark_to_older_versions() {
        let file = |theme| {
            serde_json::to_value(AppSettings {
                theme,
                ..Default::default()
            })
            .unwrap()
        };
        let black = file(ThemeSetting::Black);
        assert_eq!(black["theme"], "dark");
        assert_eq!(black["theme_black"], true);
        // The other themes are written as they always were.
        for theme in [
            ThemeSetting::System,
            ThemeSetting::Light,
            ThemeSetting::Dark,
        ] {
            let v = file(theme);
            assert_eq!(v["theme"], theme.key());
            assert!(v.get("theme_black").is_none());
        }
    }

    #[test]
    fn unknown_fields_are_ignored() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(
            settings_path(dir.path()),
            r#"{"theme":"light","future":1,"mirrors":{"assets_url":"x"}}"#,
        )
        .unwrap();
        let s = AppSettings::load(dir.path()).unwrap();
        assert_eq!(s.theme, ThemeSetting::Light);
        assert_eq!(s.mirrors.assets_url.as_deref(), Some("x"));
    }

    #[test]
    fn broken_file_is_an_error() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(settings_path(dir.path()), "{").unwrap();
        assert!(matches!(
            AppSettings::load(dir.path()),
            Err(SettingsError::Parse { .. })
        ));
    }

    #[test]
    fn environment_wins_over_the_file() {
        let env = Mirrors::from_lookup(|name| match name {
            "FERRITE_MODRINTH_URL" => Some("http://env/".into()),
            "FERRITE_ASSETS_URL" => Some("  ".into()),
            _ => None,
        });
        let s = AppSettings {
            mirrors: Mirrors {
                modrinth_url: Some("http://file/".into()),
                assets_url: Some("http://file-assets/".into()),
                ..Default::default()
            },
            ..Default::default()
        };
        let mut c = LauncherConfig::new("/tmp/x");
        s.apply(&mut c, &env);
        assert_eq!(c.mod_endpoints.modrinth_url, "http://env/");
        assert_eq!(c.endpoints.assets_base_url, "http://file-assets/");
        assert_eq!(c.concurrency, 16);
    }

    #[test]
    fn the_client_id_is_the_one_set_or_ferrites_own() {
        let with = |id: Option<&str>| AppSettings {
            microsoft_client_id: id.map(str::to_owned),
            ..Default::default()
        };
        assert_eq!(with(None).client_id(), DEFAULT_CLIENT_ID);
        assert_eq!(with(Some("  ")).client_id(), DEFAULT_CLIENT_ID);
        assert_eq!(with(Some(" my-own ")).client_id(), "my-own");
        // Setting Ferrite's own by hand is the same as setting none.
        assert_eq!(with(Some(DEFAULT_CLIENT_ID)).client_id(), DEFAULT_CLIENT_ID);
    }
}
