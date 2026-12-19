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
