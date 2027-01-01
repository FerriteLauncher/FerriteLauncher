//! Ferrite's Rich Presence on Discord: what the player's Discord profile
//! shows while a game is played ("Playing Ferrite"), as the setting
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

/// The presence for `played`, or `None` when Discord is to show nothing.
pub fn activity(played: Played<'_>, shows: DiscordPresence) -> Option<Activity> {
    let game = game_line(played);
    let (details, state) = match shows {
        DiscordPresence::Off => return None,
        DiscordPresence::Game => (game, None),
        DiscordPresence::GameAndProfile => (played.profile.name.clone(), Some(game)),
    };
    Some(Activity {
        details: Some(details),
        state,
        started: Some(played.started),
    })
}

/// The presence while Ferrite is open and no game is played, or `None` when
/// Discord is to show nothing. It has no time: that is for games.
pub fn while_open(shows: DiscordPresence) -> Option<Activity> {
    (shows != DiscordPresence::Off).then(|| Activity {
        details: Some("In the launcher".into()),
        ..Activity::default()
    })
}

/// "Minecraft 1.21.1 · Fabric": the version that was started, or the
/// profile's own unless that is only "the newest", and the mod loader.
fn game_line(played: Played<'_>) -> String {
    let p = played.profile;
    let version = played
        .version
        .or_else(|| (!p.version.starts_with("latest-")).then_some(p.version.as_str()))
        .map(str::trim)
        .filter(|v| !v.is_empty());
    let mut line = String::from("Minecraft");
    if let Some(v) = version {
        line.push(' ');
        line.push_str(v);
    }
    if let Some(loader) = &p.loader {
        line.push_str(" \u{b7} ");
        line.push_str(loader.kind.name());
    }
    line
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
        assert_eq!(
            game.details.as_deref(),
            Some("Minecraft 1.21.1 \u{b7} Fabric")
        );
        assert_eq!(game.state, None);
        assert_eq!(game.started, Some(at(100)));
        let both = activity(played, DiscordPresence::GameAndProfile).unwrap();
        assert_eq!(both.details.as_deref(), Some("Create with friends"));
        assert_eq!(
            both.state.as_deref(),
            Some("Minecraft 1.21.1 \u{b7} Fabric")
        );
    }

    #[test]
    fn an_open_launcher_shows_no_game_and_no_time() {
        assert_eq!(while_open(DiscordPresence::Off), None);
        for shows in [DiscordPresence::Game, DiscordPresence::GameAndProfile] {
            let open = while_open(shows).unwrap();
            assert_eq!(open.details.as_deref(), Some("In the launcher"));
            assert_eq!((open.state, open.started), (None, None));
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
        let line = |p| activity(p, DiscordPresence::Game).unwrap().details.unwrap();
        assert_eq!(line(played), "Minecraft");
        played.version = Some("26.1-snapshot-3");
        assert_eq!(line(played), "Minecraft 26.1-snapshot-3");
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
