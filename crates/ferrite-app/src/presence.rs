//! Ferrite's Rich Presence on Discord: what the player's Discord profile
//! shows while a game is played ("Playing Minecraft"), as the setting
//! [`DiscordPresence`] says, and while only Ferrite is open, if that was
//! turned on too.
//!
//! Ferrite itself tells Discord, through [`Presence`]; the game and its
//! mods take no part, and a sandboxed game still cannot reach Discord.

use std::time::SystemTime;

pub use ferrite_discord::{Activity, FERRITE_APPLICATION_ID, Presence};
use ferrite_launcher::Profile;

use crate::settings::DiscordPresence;

/// A game that is played.
#[derive(Debug, Clone, Copy)]
pub struct Played<'a> {
    pub profile: &'a Profile,
    /// The Minecraft version that was started, when known.
    pub version: Option<&'a str>,
    /// When the game started.
    pub started: SystemTime,
}

/// Minecraft's own icon, as the game has it among its assets since 1.20
/// (`icons/icon_256x256.png`). Discord loads it from Mojang; the address is
/// made of the content, so it stays the same.
pub const MINECRAFT_ICON: &str =
    "https://resources.download.minecraft.net/80/8030dd9dc315c0381d52c4782ea36c6baf6e8135";

/// Ferrite's icon, which Discord loads from Ferrite's repository. Every
/// Ferrite in use names this address: keep the file where it is.
pub const FERRITE_ICON: &str = "https://raw.githubusercontent.com/FerriteLauncher/FerriteLauncher/main/assets/icons/png/ferrite-1024.png";

/// The presence for `played`, or `None` when Discord is to show nothing:
/// "Minecraft", the name of the profile if the setting says so, and the
/// version, beside Minecraft's icon with Ferrite's in its corner.
pub fn activity(played: Played<'_>, shows: DiscordPresence) -> Option<Activity> {
    let version = version_line(played);
    let (details, state) = match shows {
        DiscordPresence::Off => return None,
        DiscordPresence::Game => (version, None),
        DiscordPresence::GameAndProfile => (Some(played.profile.name.clone()), version),
    };
    Some(Activity {
        name: Some("Minecraft".into()),
        details,
        state,
        started: Some(played.started),
        large_image: Some(MINECRAFT_ICON.into()),
        small_image: Some(FERRITE_ICON.into()),
        small_text: Some("Ferrite".into()),
    })
}

/// The presence while Ferrite is open and no game is played, or `None` when
/// Discord is to show nothing. It goes by the name of Ferrite's application
/// and has no time: that is for games.
pub fn while_open(shows: DiscordPresence) -> Option<Activity> {
    (shows != DiscordPresence::Off).then(|| Activity {
        details: Some("In the launcher".into()),
        large_image: Some(FERRITE_ICON.into()),
        ..Activity::default()
    })
}

/// "1.21.1": the version that was started, or the profile's own unless that
/// is only "the newest".
fn version_line(played: Played<'_>) -> Option<String> {
    let p = played.profile;
    played
        .version
        .or_else(|| (!p.version.starts_with("latest-")).then_some(p.version.as_str()))
        .map(str::trim)
        .filter(|v| !v.is_empty())
        .map(str::to_owned)
}

/// The newest of the games that are played: the one Discord tells of when
/// more than one runs.
pub fn newest<'a>(played: impl IntoIterator<Item = Played<'a>>) -> Option<Played<'a>> {
    played.into_iter().max_by_key(|p| p.started)
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use ferrite_launcher::{LoaderSetting, ModLoader};

    use super::*;

    fn profile(name: &str, version: &str, loader: Option<ModLoader>) -> Profile {
        let mut p = Profile::new(name, name, version);
        p.loader = loader.map(|kind| LoaderSetting {
            kind,
            version: None,
        });
        p
    }

    fn at(secs: u64) -> SystemTime {
        SystemTime::UNIX_EPOCH + Duration::from_secs(secs)
    }

    #[test]
    fn what_each_setting_shows() {
        let p = profile("Create with friends", "1.21.1", Some(ModLoader::Fabric));
        let played = Played {
            profile: &p,
            version: None,
            started: at(100),
        };
        assert_eq!(activity(played, DiscordPresence::Off), None);
        let game = activity(played, DiscordPresence::Game).unwrap();
        assert_eq!(game.name.as_deref(), Some("Minecraft"));
        assert_eq!(game.details.as_deref(), Some("1.21.1"));
        assert_eq!(game.state, None);
        assert_eq!(game.started, Some(at(100)));
        let both = activity(played, DiscordPresence::GameAndProfile).unwrap();
        assert_eq!(both.details.as_deref(), Some("Create with friends"));
        assert_eq!(both.state.as_deref(), Some("1.21.1"));
        for shown in [game, both] {
            assert_eq!(shown.large_image.as_deref(), Some(MINECRAFT_ICON));
            assert_eq!(shown.small_image.as_deref(), Some(FERRITE_ICON));
        }
    }

    #[test]
    fn an_open_launcher_shows_no_game_and_no_time() {
        assert_eq!(while_open(DiscordPresence::Off), None);
        for shows in [DiscordPresence::Game, DiscordPresence::GameAndProfile] {
            let open = while_open(shows).unwrap();
            assert_eq!(open.details.as_deref(), Some("In the launcher"));
            assert_eq!((open.name, open.state, open.started), (None, None, None));
            assert_eq!(open.large_image.as_deref(), Some(FERRITE_ICON));
            assert_eq!(open.small_image, None);
        }
    }

    #[test]
    fn the_version_that_was_started_wins() {
        let p = profile("Snapshots", "latest-snapshot", None);
        let mut played = Played {
            profile: &p,
            version: None,
            started: at(0),
        };
        let line = |p| activity(p, DiscordPresence::Game).unwrap().details;
        assert_eq!(line(played), None);
        played.version = Some("26.1-snapshot-3");
        assert_eq!(line(played).as_deref(), Some("26.1-snapshot-3"));
    }

    /// The address names a file of this repository.
    #[test]
    fn the_icon_of_ferrite_is_where_discord_loads_it() {
        let path = FERRITE_ICON.split_once("/main/").unwrap().1;
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
        // Not in every source tree that is built from, such as Nix's.
        if root.join("assets/icons").is_dir() {
            assert!(root.join(path).is_file(), "{path}");
        }
    }

    #[test]
    fn the_newest_game_is_told_of() {
        let a = profile("A", "1.20.1", None);
        let b = profile("B", "1.21.1", None);
        let played = |profile, secs| Played {
            profile,
            version: None,
            started: at(secs),
        };
        let newest = newest([played(&a, 5), played(&b, 9)]).unwrap();
        assert_eq!(newest.profile.name, "B");
        assert!(super::newest([]).is_none());
    }
}
