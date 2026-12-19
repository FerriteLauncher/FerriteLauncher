//! Every text the UI shows, in one place, so a translation can replace
//! this module. Texts with values are functions.

#![allow(dead_code)] // Texts of the later steps are collected here already.

pub const APP_NAME: &str = "Ferrite";

pub const NEEDS_WAYLAND: &str =
    "Ferrite's window needs a Wayland session; the `ferrite` command works without one.";

// Sidebar
pub const PROFILES: &str = "Profiles";
pub const NEW_PROFILE: &str = "New profile";
pub const IMPORT_MODPACK: &str = "Import modpack";
pub const SETTINGS: &str = "Settings";
pub const ACCOUNTS: &str = "Accounts";
pub const NO_ACCOUNT: &str = "No account";
pub const LOADING: &str = "Loading…";

// Empty state
pub const EMPTY_TITLE: &str = "No profiles yet";
pub const EMPTY_TEXT: &str =
    "A profile is a Minecraft version with its own mods, settings and game folder.";

// Profile
pub const NEVER_PLAYED: &str = "Never played";
pub const VANILLA: &str = "Vanilla";
pub const PLAY: &str = "Play";
pub const STOP: &str = "Stop";
pub const CANCEL: &str = "Cancel";
pub const INSTALL: &str = "Install";
pub const TAB_PLAY: &str = "Play";
pub const TAB_MODS: &str = "Mods";
pub const TAB_RESOURCE_PACKS: &str = "Resource packs";
pub const TAB_SHADERS: &str = "Shaders";
pub const TAB_VERSIONS: &str = "Versions & Java";
pub const TAB_ADVANCED: &str = "Advanced";
pub const TAB_HISTORY: &str = "History";
pub const NOT_YET: &str =
    "This part of the profile is not in the window yet; the `ferrite` command covers it.";

pub fn last_played(when: &str) -> String {
    format!("Last played {when}")
}

pub fn skipped_profiles(n: usize) -> String {
    format!("{n} profile file(s) could not be read")
}

// Settings
pub const SETTINGS_TITLE: &str = "Settings";
pub const DATA_FOLDER: &str = "Data folder";
pub const OPEN: &str = "Open";
pub const CLIENT_ID: &str = "Microsoft client ID";
pub const CLIENT_ID_HELP: &str = "The Azure application ID used for Microsoft sign-in. Ferrite ships none; the application must be approved for the Minecraft API.";
pub const CURSEFORGE_KEY: &str = "CurseForge API key";
pub const CURSEFORGE_KEY_HELP: &str = "Stored in the system keychain, not in the settings file. CurseForge answers only requests with a key.";
pub const CURSEFORGE_KEY_FROM_ENV: &str =
    "FERRITE_CURSEFORGE_API_KEY is set, so that key is used instead.";
pub const CONCURRENCY: &str = "Parallel downloads";
pub const THEME: &str = "Appearance";
pub const THEME_SYSTEM: &str = "System";
pub const THEME_LIGHT: &str = "Light";
pub const THEME_DARK: &str = "Dark";
pub const MIRRORS: &str = "Mirrors";
pub const MIRRORS_HELP: &str = "Replace the official services, for example with a mirror. Leave empty for the default. FERRITE_* environment variables win over these.";
pub const SAVE: &str = "Save";
pub const SAVED: &str = "Settings saved";
pub const INVALID_CONCURRENCY: &str = "Enter a number from 1 to 64.";
pub const KEYCHAIN_FAILED: &str = "The CurseForge key could not be stored in the keychain";

// Status bar
pub const READY: &str = "Ready";

pub fn jobs_running(n: usize) -> String {
    if n == 1 {
        "1 job running".into()
    } else {
        format!("{n} jobs running")
    }
}

/// "3 hours ago" and the like, for a Unix time.
pub fn ago(unix: u64, now: u64) -> String {
    let secs = now.saturating_sub(unix);
    let (n, unit) = match secs {
        0..60 => return "just now".into(),
        60..3600 => (secs / 60, "minute"),
        3600..86400 => (secs / 3600, "hour"),
        _ => (secs / 86400, "day"),
    };
    format!("{n} {unit}{} ago", if n == 1 { "" } else { "s" })
}

// Jobs and play
pub const GAME_STOPPED: &str = "The game was stopped.";
pub const NO_ACCOUNT_TO_PLAY: &str = "There is no account to play with.";
pub const CONSOLE_EMPTY: &str = "The game's output shows here once it runs.";
pub const COPY: &str = "Copy";
pub const COPIED: &str = "Copied";
pub const OPEN_GAME_FOLDER: &str = "Game folder";
pub const START_ANYWAY: &str = "Start anyway";
pub const PREPARING: &str = "Preparing…";
pub const JOBS: &str = "Jobs";
pub const NO_JOBS: &str = "Nothing has run yet.";
pub const CLEAR_FINISHED: &str = "Clear finished";
pub const DETAILS: &str = "Details";
pub const SUCCEEDED: &str = "Done";
pub const FAILED: &str = "Failed";
pub const CANCELLED: &str = "Cancelled";
pub const RUNNING: &str = "Running";
pub const WARNINGS: &str = "Warnings";
pub const QUIT_WHILE_RUNNING_TITLE: &str = "Work is still running";
pub const QUIT_WHILE_RUNNING: &str =
    "Closing the window cancels downloads and installs. A game that is running keeps running.";
pub const CLOSE_ANYWAY: &str = "Close anyway";

pub fn job_play(profile: &str) -> String {
    format!("Play {profile}")
}

pub fn job_install(profile: &str) -> String {
    format!("Install {profile}")
}

pub fn installed(version: &str) -> String {
    format!("Installed {version}")
}

pub fn starting(version: &str) -> String {
    format!("Starting {version}")
}

pub fn running(version: &str, player: &str) -> String {
    format!("Playing {version} as {player}")
}

pub fn started(version: &str, player: &str, pid: u32) -> String {
    format!("Started {version} as {player} (pid {pid})")
}

pub fn game_exited_with(code: Option<i32>) -> String {
    match code {
        Some(0) => "The game exited normally.".into(),
        Some(c) => format!("The game exited with code {c}."),
        None => "The game was ended by a signal.".into(),
    }
}

pub fn mod_check_stopped(summary: &str) -> String {
    format!("The mods check found {summary}; the game was not started.")
}

pub fn mod_check_warnings(summary: &str) -> String {
    format!("Mods check: {summary}")
}

pub fn lines_dropped(n: u64) -> String {
    format!("{n} older line(s) are not kept")
}

// Problems and their fixes
pub const HINT_SIGN_IN: &str = "Sign in again";
pub const HINT_ADD_ACCOUNT: &str = "Add an account";
pub const HINT_INSTALL: &str = "Install";
pub const HINT_SETTINGS: &str = "Open settings";
pub const HINT_OPEN_PAGE: &str = "Open page";

pub fn hint_java(major: u32) -> String {
    format!(
        "Install Java {major}, choose another Java for the profile, or allow runtime downloads."
    )
}

pub fn hint_remote(remote: &str) -> String {
    format!("Give the git remote {remote:?} a URL in the History tab.")
}

pub const HINT_LOADER: &str = "Choose Fabric or NeoForge for the profile in Versions & Java.";
pub const HINT_FIX_MODS: &str = "Fix the mods, or start anyway for this launch.";
pub const INSTALL_TOOLTIP: &str = "Download everything the profile needs without starting it";

// Accounts
pub const NO_ACCOUNTS: &str =
    "No accounts yet. Sign in with Microsoft, or add an offline name for singleplayer and LAN.";
pub const OFFLINE: &str = "Offline";
pub const MICROSOFT: &str = "Microsoft";
pub const IN_USE: &str = "In use";
pub const USE: &str = "Use";
pub const REMOVE: &str = "Remove";
pub const ADD: &str = "Add";
pub const ADD_OFFLINE: &str = "Offline account";
pub const OFFLINE_NAME_PLACEHOLDER: &str = "Player name";
pub const OFFLINE_HELP: &str = "Offline accounts cannot join servers that check sign-ins.";
pub const MICROSOFT_ACCOUNT: &str = "Microsoft account";
pub const SIGN_IN_MICROSOFT: &str = "Sign in with Microsoft";
pub const NEEDS_CLIENT_ID: &str = "Microsoft sign-in needs a client ID in the settings.";
pub const SIGN_IN_STARTING: &str = "Checking the keychain and asking Microsoft for a code…";
pub const OPEN_SIGN_IN_PAGE: &str = "Open sign-in page";
pub const WAITING_FOR_SIGN_IN: &str = "Waiting for you to finish signing in…";
pub const CLOSE: &str = "Close";

pub fn sign_in_instructions(url: &str) -> String {
    format!("Open {url} and enter this code:")
}

pub fn signed_in(name: &str) -> String {
    format!("Signed in as {name}")
}

pub fn tokens_not_deleted(name: &str, why: &str) -> String {
    format!("{name} was removed, but its tokens could not be deleted from the keychain: {why}")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ago_words() {
        assert_eq!(ago(100, 110), "just now");
        assert_eq!(ago(0, 60), "1 minute ago");
        assert_eq!(ago(0, 7200), "2 hours ago");
        assert_eq!(ago(0, 86400 * 3), "3 days ago");
        assert_eq!(ago(10, 5), "just now");
    }
}
