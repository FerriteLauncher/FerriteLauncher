//! Ferrite's Rich Presence on Discord, kept in line with the games that
//! are played and the setting of what Discord shows.
//!
//! Ferrite itself tells Discord (`ferrite_app::presence`); the games and
//! their mods take no part. Nothing talks to Discord before there is
//! something to show, and a Discord that is not running holds nothing up:
//! the talking is done on a thread of its own.

use ferrite_app::presence::{self, Activity, FERRITE_APPLICATION_ID, Played, Presence};
use gpui::{App, Global};

use crate::main_window;
use crate::state::AppState;

#[derive(Default)]
struct DiscordPresence {
    /// Started with the first thing to tell of.
    presence: Option<Presence>,
    /// What was last handed to it.
    shown: Option<Activity>,
}

impl Global for DiscordPresence {}

/// Follow the games, the profiles and the settings from now on. The main
/// window calls [`update`] when it opens and closes.
pub fn init(cx: &mut App) {
    cx.set_global(DiscordPresence::default());
    let (jobs, profiles) = {
        let state = AppState::get(cx);
        (state.jobs.clone(), state.profiles.clone())
    };
    cx.observe(&jobs, |_, cx| update(cx)).detach();
    // A profile that is renamed while it is played.
    cx.observe(&profiles, |_, cx| update(cx)).detach();
    // The setting.
    cx.observe_global::<AppState>(update).detach();
}

/// What Discord is to show now: the game started last, as the setting
/// says; without a game that Ferrite is open, if that was turned on and
/// its window is there (not only the icon in the tray); or nothing.
pub fn wanted(cx: &App) -> Option<Activity> {
    let state = AppState::get(cx);
    let shows = state.settings.discord_presence;
    let profiles = &state.profiles.read(cx).profiles;
    let playing = state.jobs.read(cx).playing(cx);
    let played = playing.iter().filter_map(|job| {
        let job = job.read(cx);
        let id = job.profile.as_deref()?;
        Some(Played {
            profile: profiles.iter().find(|p| p.id == id)?,
            version: job.played_version.as_deref(),
            started: job.playing_since.unwrap_or(job.began),
        })
    });
    match presence::newest(played) {
        Some(p) => presence::activity(p, shows),
        None if state.settings.discord_while_open && main_window::is_open(cx) => {
            presence::while_open(shows)
        }
        None => None,
    }
}

/// Bring Discord in line with what it is to show now.
pub fn update(cx: &mut App) {
    if !cx.has_global::<DiscordPresence>() {
        return;
    }
    let wanted = wanted(cx);
    let state = cx.global_mut::<DiscordPresence>();
    if state.shown == wanted {
        return;
    }
    if state.presence.is_none() && wanted.is_some() {
        state.presence = Some(Presence::start(FERRITE_APPLICATION_ID));
    }
    if let Some(p) = &state.presence {
        p.show(wanted.clone());
    }
    state.shown = wanted;
}

#[cfg(test)]
mod tests {
    use std::time::{Duration, SystemTime};

    use ferrite_app::DiscordPresence as Shows;
    use gpui::TestAppContext;

    use super::*;
    use crate::models::jobs::{JobKind, JobSpec, JobState, Reporter};
    use crate::state::testing::{app_with, wait_for};

    #[gpui::test]
    fn discord_tells_of_the_game_that_is_played(cx: &mut TestAppContext) {
        let _dir = app_with(&["Survival"], ferrite_app::services::default_client(), cx);
        let id = cx.read(|cx| AppState::get(cx).profiles.read(cx).profiles[0].id.clone());
        let jobs = cx.read(AppState::jobs);
        let job = jobs.update(cx, |m, cx| {
            let spec = JobSpec {
                kind: JobKind::Play,
                title: "play".into(),
                profile: Some(id),
                stop: None,
            };
            m.start(
                spec,
                |_: &Reporter<()>| (),
                |_, _| {},
                |_, _, _| JobState::Succeeded,
                cx,
            )
        });
        wait_for(cx, |cx| !job.read(cx).is_running());
        // Still downloading: nothing is played yet.
        job.update(cx, |j, _| j.state = JobState::Running);
        assert_eq!(cx.read(wanted), None);

        let since = SystemTime::UNIX_EPOCH + Duration::from_secs(1_800_000_000);
        job.update(cx, |j, _| {
            j.game_running = true;
            j.playing_since = Some(since);
            j.played_version = Some("1.21.1".into());
        });
        let shown = cx.read(wanted).unwrap();
        assert_eq!(shown.details.as_deref(), Some("Survival"));
        assert_eq!(shown.state.as_deref(), Some("Minecraft 1.21.1"));
        assert_eq!(shown.started, Some(since));

        let with = |shows, cx: &mut TestAppContext| {
            cx.update(|cx| {
                let state = AppState::get(cx);
                let mut settings = state.settings.clone();
                settings.discord_presence = shows;
                AppState::set_settings(settings, state.services.clone(), cx);
            });
            cx.read(wanted)
        };
        let game = with(Shows::Game, cx).unwrap();
        assert_eq!(game.details.as_deref(), Some("Minecraft 1.21.1"));
        assert_eq!(with(Shows::Off, cx), None);

        with(Shows::GameAndProfile, cx);
        job.update(cx, |j, _| j.game_running = false);
        assert_eq!(cx.read(wanted), None);
    }
}
