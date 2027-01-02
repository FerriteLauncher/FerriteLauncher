//! Every text the UI shows, in one place, so a translation can replace
//! this module. Texts with values are functions.

use ferrite_app::flows::history::{HistoryKind, HistoryPart, ItemChange, PartChange};
use ferrite_launcher::{Found, ModIssue, ModProblem, PackMemory, Part};
use ferrite_mods::scan::RelationKind;

pub const APP_NAME: &str = "Ferrite";

#[cfg(target_os = "linux")]
pub const NEEDS_WAYLAND: &str =
    "Ferrite's window needs a Wayland session; the `ferrite` command works without one.";

// Sidebar
pub const PROFILES: &str = "Profiles";
pub const NEW_PROFILE: &str = "New profile";
pub const SETTINGS: &str = "Settings";
pub const ACCOUNTS: &str = "Accounts";
pub const NO_ACCOUNT: &str = "No account";
pub const LOADING: &str = "Loading…";
pub const GROUP: &str = "Group";
pub const NO_GROUP: &str = "No group";
pub const NEW_GROUP: &str = "New group";
pub const NEW_GROUP_MENU: &str = "New group…";
pub const RENAME: &str = "Rename";
pub const RENAME_GROUP: &str = "Rename group";
pub const RENAME_MENU: &str = "Rename…";
pub const CHANGE_ICON: &str = "Change icon";
pub const CHANGE_ICON_MENU: &str = "Change icon…";
pub const ICONS_OF_PROFILE: &str = "From this profile";
pub const ICONS_WORD: &str = "icons";
pub const ICON_SYMBOLS: &str = "Symbols";
pub const ICON_FROM_FILE: &str = "Choose a picture…";
pub const REMOVE_ICON: &str = "Remove icon";
pub const DISSOLVE_GROUP: &str = "Dissolve group";
pub const DISSOLVE_GROUP_MENU: &str = "Dissolve…";
pub const DISSOLVE: &str = "Dissolve";
pub const GROUP_NAME_PLACEHOLDER: &str = "Friends server";
pub const GROUP_NAME_REQUIRED: &str = "Give the group a name.";

pub fn new_group_help(profile: &str) -> String {
    format!("The group begins with {profile}. Drag other profiles onto it, or right-click them.")
}

pub fn dissolve_group_question(name: &str, profiles: usize) -> String {
    let kept = match profiles {
        1 => "Its profile is kept".to_owned(),
        n => format!("Its {n} profiles are kept"),
    };
    format!("Dissolve the group {name}? {kept}, in no group.")
}

pub const SORT_AGAIN: &str = "Sort the profiles automatically";
pub const SORT_AGAIN_TOOLTIP: &str = "In your own order. Click to sort automatically";
pub const SORT_AGAIN_QUESTION: &str = "The sidebar goes by what was played last again, and All profiles by name. Your own order is lost, the groups stay.";
pub const SORT_AGAIN_OK: &str = "Sort automatically";

// Right-click menus. Three dots say that a dialog comes first.
pub const OPEN_FOLDER_MENU: &str = "Open folder";
pub const COPY_MENU: &str = "Copy…";
pub const SAVE_AS_TEMPLATE_MENU: &str = "Save as template…";
pub const DELETE_MENU: &str = "Delete…";
pub const REMOVE_MENU: &str = "Remove…";
pub const SHOW_IN_FOLDER: &str = "Show in folder";
pub const CHANGE_VERSION_MENU: &str = "Change version…";
pub const COPY_TO_PROFILE: &str = "Copy to profile";
pub const EDIT_TEMPLATE_MENU: &str = "Edit";
pub const TAKE_OUT_MENU: &str = "Take out";
pub const SHOW_CHANGES: &str = "Show changes";
pub const HIDE_CHANGES: &str = "Hide changes";
pub const COPY_COMMIT: &str = "Copy commit id";
pub const CHOOSE: &str = "Choose";
pub const SHOW_DETAILS: &str = "Show details";
pub const INCLUDE: &str = "Include";
pub const EDIT_MENU: &str = "Edit…";
pub const COPY_NAME: &str = "Copy name";
pub const COPY_ADDRESS: &str = "Copy address";
pub const NEW_PROFILE_MENU: &str = "New profile…";
pub const SORT_AGAIN_MENU: &str = "Sort automatically…";

pub fn open_page_on(source: &str) -> String {
    format!("Open on {source}")
}

pub fn update_to(version: &str) -> String {
    format!("Update to {version}")
}

pub fn server_copied(server: &str, profile: &str) -> String {
    format!("Added {server} to {profile}.")
}

pub fn server_there_already(server: &str, profile: &str) -> String {
    format!("{server} is in {profile} already.")
}

// All profiles
pub const ALL_PROFILES: &str = "All profiles";
pub const FILTER_PROFILES: &str = "Filter";

/// How many profiles there are, and how many of them a filter shows.
pub fn shown_of(shown: usize, all: usize) -> String {
    if shown == all {
        all.to_string()
    } else {
        format!("{shown} of {all}")
    }
}

pub fn mods_count(n: usize) -> String {
    match n {
        0 => "no mods".into(),
        1 => "1 mod".into(),
        n => format!("{n} mods"),
    }
}

/// The newest launch of a profile failed; its Log tab says why.
pub const LAST_START_FAILED: &str = "The last start failed";

pub fn no_profile_matches(query: &str) -> String {
    format!("No profile matches \u{201c}{query}\u{201d}.")
}

// Empty state
pub const EMPTY_LAUNCHER: &str = "Bring profiles from another launcher";
pub const EMPTY_TITLE: &str = "No profiles yet";
pub const EMPTY_TEXT: &str =
    "A profile is a Minecraft version with its own mods, settings and game folder.";

// Profile
pub const NEVER_PLAYED: &str = "Never played";
pub const VANILLA: &str = "Vanilla";
pub const PLAY: &str = "Play";
pub const STOP: &str = "Stop";
pub const CANCEL: &str = "Cancel";
pub const TAB_LOG: &str = "Log";
pub const TAB_MODS: &str = "Mods";
pub const TAB_RESOURCE_PACKS: &str = "Resource packs";
pub const TAB_SHADERS: &str = "Shaders";
pub const TAB_WORLDS: &str = "Worlds";
pub const TAB_MULTIPLAYER: &str = "Multiplayer";
pub const TAB_VERSIONS: &str = "Versions & Java";
pub const TAB_SANDBOX: &str = "Sandbox";
pub const TAB_ADVANCED: &str = "Advanced";
pub const TAB_HISTORY: &str = "History";

pub fn last_played(when: &str) -> String {
    format!("Last played {when}")
}

/// How long a profile was played, "12 h 5 min" for example.
pub fn time_played(time: &str) -> String {
    format!("{time} played")
}

pub fn skipped_profiles(n: usize) -> String {
    format!("{n} profile file(s) could not be read")
}

// Settings
pub const SETTINGS_TITLE: &str = "Settings";
pub const DATA_FOLDER: &str = "Data folder";
pub const OPEN: &str = "Open";
pub const CLIENT_ID: &str = "Microsoft client ID";
pub const CLIENT_ID_HELP: &str =
    "An Azure application ID of your own must be approved for the Minecraft API.";
pub const CLIENT_ID_PLACEHOLDER: &str = "Ferrite's own";
pub const CURSEFORGE_KEY: &str = "CurseForge API key";
pub const CURSEFORGE_KEY_HELP: &str =
    "Stored in the system keychain. CurseForge answers only with a key.";
pub const CURSEFORGE_KEY_FROM_ENV: &str =
    "FERRITE_CURSEFORGE_API_KEY is set, so that key is used instead.";
pub const CONCURRENCY: &str = "Parallel downloads";
pub const THEME: &str = "Appearance";
pub const THEME_SYSTEM: &str = "System";
pub const THEME_LIGHT: &str = "Light";
pub const THEME_DARK: &str = "Dark";
pub const THEME_BLACK: &str = "Black";
pub const DISCORD_PRESENCE: &str = "On Discord";
pub const DISCORD_PRESENCE_OFF: &str = "Show nothing";
pub const DISCORD_PRESENCE_GAME: &str = "Show the game";
pub const DISCORD_PRESENCE_GAME_AND_PROFILE: &str = "Show the game and profile";
pub const DISCORD_WHILE_OPEN: &str = "Also while Ferrite is open without a game";
pub const DISCORD_PRESENCE_HELP: &str = "While you play, your Discord profile shows Minecraft, its version and how long you have played, if Discord runs on this computer. Ferrite tells Discord itself: mods get no way to reach it.";
pub const MIRRORS: &str = "Mirrors";
pub const MIRRORS_HELP: &str =
    "Replace the official services, for example with a mirror. Empty uses the default.";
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

/// A shorter [`ago`] for narrow tiles: "5 min ago", "3 h ago".
pub fn ago_short(unix: u64, now: u64) -> String {
    let secs = now.saturating_sub(unix);
    match secs {
        0..60 => "just now".into(),
        60..3600 => format!("{} min ago", secs / 60),
        3600..86400 => format!("{} h ago", secs / 3600),
        _ => {
            let days = secs / 86400;
            format!("{days} day{} ago", if days == 1 { "" } else { "s" })
        }
    }
}

// Jobs and play
pub const GAME_STOPPED: &str = "The game was stopped.";
pub const NO_ACCOUNT_TO_PLAY: &str = "There is no account to play with.";
pub const CONSOLE_EMPTY: &str = "The game's output shows here once it runs.";
pub const COPY: &str = "Copy";
pub const COPY_ALL: &str = "Copy all";
pub const COPY_SELECTION: &str = "Copy selection";
pub const SELECT_ALL: &str = "Select all";
pub const OPEN_GAME_FOLDER: &str = "Game folder";
pub const START_ANYWAY: &str = "Start anyway";
pub const PREPARING: &str = "Preparing…";
pub const JOBS: &str = "Jobs";
pub const NO_JOBS: &str = "Nothing has run yet.";
pub const CLEAR_FINISHED: &str = "Clear finished";
pub const SUCCEEDED: &str = "Done";
pub const FAILED: &str = "Failed";
pub const CANCELLED: &str = "Cancelled";
pub const RUNNING: &str = "Running";
pub const QUIT_WHILE_RUNNING_TITLE: &str = "Work is still running";
pub const QUIT_WHILE_RUNNING: &str = "Downloads and installs are cancelled, and servers stop. A game that is running keeps running, but one that the access token is kept from cannot join another server.";
pub const CLOSE_ANYWAY: &str = "Close anyway";

// The icon in the system tray, and closing the window
pub const TRAY_OPEN: &str = "Open Ferrite";
pub const TRAY_QUIT: &str = "Quit Ferrite";
pub const TRAY_EXPLAINED_TITLE: &str = if cfg!(target_os = "macos") {
    "Ferrite stays in the menu bar"
} else {
    "Ferrite stays in the system tray"
};
pub const CLOSE_WINDOW: &str = "Close the window";
pub const KEEP_OPEN: &str = "Keep it open";
pub const ON_CLOSE: &str = "When the window is closed";
pub const ON_CLOSE_QUIT: &str = if cfg!(target_os = "macos") {
    "Stay in the Dock"
} else {
    "Quit"
};
pub const ON_CLOSE_STAY_WHILE_RUNNING: &str = if cfg!(target_os = "macos") {
    "Stay in the menu bar while a profile runs"
} else {
    "Stay in the tray while a profile runs"
};
pub const ON_CLOSE_STAY: &str = if cfg!(target_os = "macos") {
    "Always stay in the menu bar"
} else {
    "Always stay in the tray"
};
pub const ON_CLOSE_HELP: &str = "A profile runs while its game or its server does. Downloads and installs go on while Ferrite stays.";
pub const WINDOWS_NETWORK_RULES: &str = "Network rules on Windows";
pub const WINDOWS_NETWORK_RULES_SWITCH: &str = "Let the network of a game follow rules";
pub const WINDOWS_NETWORK_RULES_HELP: &str = "This installs a small Windows service that puts each game's rules in place. Windows asks for an administrator's permission when you turn it on or off, and at no other time. The service uses the driver WinDivert, which some antivirus programs warn of.";
pub const WINDOWS_NETWORK_RULES_STOPPED: &str =
    "The service does not answer. Turn this off and on again to install it again.";
pub const WINDOWS_NETWORK_RULES_DONE: &str = "The network of a game can now follow rules.";
pub const WINDOWS_NETWORK_RULES_REMOVED: &str = "The service for network rules was removed.";
pub const NO_TRAY: &str = "This desktop shows no tray icons, so closing the window quits Ferrite. On GNOME, the extension \"AppIndicator and KStatusNotifierItem Support\" adds them.";

/// Said when the window is closed to the tray for the first time.
/// `until_done`: only until nothing runs any more.
pub fn tray_explained(until_done: bool) -> String {
    let use_it = if cfg!(target_os = "macos") {
        "Click its icon there to open the window again or to quit."
    } else {
        "Click its icon there to open the window again, or right-click it to quit."
    };
    let hidden = if cfg!(windows) {
        " Windows may keep the icon behind the arrow beside the clock."
    } else {
        ""
    };
    let until = if until_done {
        " Ferrite quits by itself when nothing runs any more."
    } else {
        ""
    };
    format!("It goes on without its window. {use_it}{hidden}{until}")
}

pub fn job_play(profile: &str) -> String {
    format!("Play {profile}")
}

pub fn job_join(profile: &str, server: &str) -> String {
    format!("Play {profile} on {server}")
}

pub fn joining(server: &str, address: &str) -> String {
    if server == address {
        format!("The game joins {address} when it starts")
    } else {
        format!("The game joins {server} ({address}) when it starts")
    }
}

pub fn job_open_world(profile: &str, world: &str) -> String {
    format!("Play {profile} in {world}")
}

pub fn opening_world(world: &str, folder: &str) -> String {
    if world == folder {
        format!("The game opens the world {world} when it starts")
    } else {
        format!("The game opens the world {world} (folder {folder}) when it starts")
    }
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

pub fn lines_lost(n: u64) -> String {
    format!(
        "{} line(s) could not be kept, because they could not be written to the disk",
        grouped(n)
    )
}

pub const LINE_LOST: &str = "(this line could not be kept)";

pub fn log_not_read(why: &std::io::Error) -> String {
    format!("The rest of this log could not be read: {why}")
}

pub fn log_not_written(why: &str) -> String {
    format!("Older lines cannot be moved to the disk: {why}. Ferrite tries again")
}

pub fn log_copied_in_part(megabytes: usize) -> String {
    format!("The log is too long for the clipboard. Its newest {megabytes} MB were copied.")
}

pub fn log_lines(n: u64) -> String {
    match n {
        1 => "1 line".to_owned(),
        n => format!("{} lines", grouped(n)),
    }
}

pub const SEARCH: &str = "Search";
pub const LATEST_LOG: &str = "Latest";
pub const CRASH_REPORT: &str = "Crash report";
pub const JAVA_CRASH: &str = "Java crash";
pub const LOG_END: &str = "End";
pub const SEARCH_LOG: &str = "Search all lines";
pub const SEARCHING: &str = "Searching…";
pub const NO_MATCHES: &str = "No matches";
pub const PREVIOUS_MATCH: &str = "Previous match (Shift+Enter)";
pub const NEXT_MATCH: &str = "Next match (Enter)";
pub const CLOSE_SEARCH: &str = "Close the search (Esc)";

/// What a symbol for a profile's icon is called: its name in Lucide in
/// words.
pub fn symbol_name(symbol: &str) -> String {
    let words = symbol.trim_end_matches(|c: char| c == '-' || c.is_ascii_digit());
    let mut words = words.replace('-', " ");
    words[..1].make_ascii_uppercase();
    words
}

/// Why a picture is not a profile's icon now.
pub fn icon_failed(why: &str) -> String {
    format!("Ferrite cannot use this picture: {why}")
}

/// Which match of how many a search is at. They are still counted unless
/// that is `complete`.
pub fn matches(place: Option<u64>, total: u64, complete: bool) -> String {
    let more = if complete { "" } else { "+" };
    let total = grouped(total);
    match place {
        Some(place) => format!("{} of {total}{more}", grouped(place)),
        None if total == "1" && complete => "1 match".to_owned(),
        None => format!("{total}{more} matches"),
    }
}

/// A number with its thousands apart.
fn grouped(n: u64) -> String {
    let digits = n.to_string();
    let mut text = String::new();
    for (i, digit) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i).is_multiple_of(3) {
            text.push(',');
        }
        text.push(digit);
    }
    text
}

/// The button back to the newest line, with the `n` lines that came since.
pub fn newest_lines(n: u64) -> String {
    match n {
        0 => "Newest line".to_owned(),
        1 => "1 new line".to_owned(),
        n => format!("{} new lines", grouped(n)),
    }
}

// Problems and their fixes
pub const HINT_SIGN_IN: &str = "Sign in again";
pub const HINT_CONFIRM_OWNERSHIP: &str = "Go to Accounts";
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
pub const HINT_FOLDER: &str = "The profile's page asks which folder it is.";
pub const HINT_FIX_MODS: &str = "Fix the mods, or start anyway for this launch.";
pub const INSTALL_TOOLTIP: &str = "Download everything the profile needs without starting it";

// Accounts
pub const NO_ACCOUNTS: &str =
    "No accounts yet. Sign in with a Microsoft account that owns Minecraft: Java Edition.";
pub const OFFLINE: &str = "Offline";
pub const OFFLINE_NO_OWNER: &str = "Offline, cannot play yet";
pub const MICROSOFT: &str = "Microsoft";
pub const IN_USE: &str = "In use";
pub const USE: &str = "Use";
pub const REMOVE: &str = "Remove";
pub const ADD: &str = "Add";
pub const ADD_OFFLINE: &str = "Offline account";
pub const OFFLINE_NAME_PLACEHOLDER: &str = "Player name";
pub const OFFLINE_HELP: &str = "Offline accounts cannot join servers that check sign-ins.";
pub const OFFLINE_NEEDS_OWNER: &str = "Offline play is for owners of Minecraft: Java Edition. Sign in once with a Microsoft account that owns it.";
pub const MICROSOFT_ACCOUNT: &str = "Microsoft account";
pub const SIGN_IN_MICROSOFT: &str = "Sign in with Microsoft";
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

// Versions
pub const LATEST_STABLE: &str = "Latest stable";
pub const MINECRAFT_VERSION: &str = "Minecraft";
pub const SHOW_ALL_VERSIONS: &str = "Show snapshots";
pub const MOD_LOADER: &str = "Mod loader";
pub const LOADER_VERSION: &str = "Loader version";
pub const LOADING_VERSIONS: &str = "Loading the version list…";
pub const VERSIONS_FROM_CACHE: &str = "Offline: showing the saved version list.";

pub fn versions_failed(why: &str) -> String {
    format!("The version list could not be loaded: {why}")
}

pub fn loader_versions_failed(why: &str) -> String {
    format!("The loader versions could not be loaded: {why}")
}

pub fn no_loader_versions(loader: &str) -> String {
    format!("{loader} has no version for this Minecraft version.")
}

// Profiles
pub const PROFILE_NAME: &str = "Name";
pub const PROFILE_NAME_PLACEHOLDER: &str = "My world";
pub const NAME_REQUIRED: &str = "Give the profile a name.";
pub const GAME_FOLDER: &str = "Game folder";
pub const DIR_OWN: &str = "Own";
pub const DIR_SHARED: &str = "Shared";
pub const DIR_FOLDER: &str = "Folder";
pub const DIR_OWN_HELP: &str = "Worlds, mods and settings of its own.";
pub const DIR_SHARED_HELP: &str = "Shared with the other profiles that use it.";
pub const DIR_FOLDER_HELP: &str =
    "For example an existing .minecraft. It is never deleted with the profile.";
pub const FOLDER_MUST_BE_ABSOLUTE: &str = "Enter the full path of the folder.";
pub const CREATE: &str = "Create";
pub const CREATE_ANYWAY: &str = "Create anyway";
pub const SAVE_ANYWAY: &str = "Save anyway";
pub const VERSIONS_CANNOT_WORK: &str = "These versions cannot be used as given.";
pub const COPY_PROFILE: &str = "Copy profile";
pub const COPY_NAME_HELP: &str = "Copies the settings, not the mods, worlds and other game files.";
pub const RENAME_PROFILE: &str = "Rename profile";
pub const RENAME_PROFILE_HELP: &str = "The game folder keeps its name.";
pub const DELETE_PROFILE: &str = "Delete profile";
pub const DELETE: &str = "Delete";
pub const DELETE_FOLDER_UNKNOWN: &str =
    "It is not certain which folder is its game folder, so no game files are deleted.";
pub const ALSO_DELETE_GAME_DIR: &str = "Also delete the game folder (saves, mods, settings)";
pub const NOTHING_CHANGED: &str = "Nothing to save.";
pub const PROFILE_SAVED: &str = "Profile saved";
pub const INSTALL_NOW: &str = "Install now";
pub const JAVA: &str = "Java";
pub const JAVA_AUTO: &str = "Automatic";
pub const JAVA_VERSION: &str = "Version";
pub const JAVA_PATH: &str = "Program";
pub const JAVA_AUTO_HELP: &str =
    "The one this Minecraft version asks for, downloaded if it is missing.";
pub const JAVA_DOWNLOADS: &str = "Download Java when needed";
pub const BROWSE: &str = "Browse…";
pub const MEMORY: &str = "Memory";
pub const AS_FOR_ALL_PROFILES: &str = "As for all profiles";
pub const ONLY_THIS_PROFILE: &str = "Only this profile";
pub const ONLY_THIS_TEMPLATE: &str = "Own amount";
pub const LET_JAVA_DECIDE: &str = "Let Java decide";
pub const SET_AN_AMOUNT: &str = "Set an amount";
pub const MEMORY_ONLY_HERE: &str = "Only for this profile";
pub const MEMORY_ONLY_TEMPLATE: &str = "For the profiles made from this template";
pub const MEMORY_EACH_PROFILE: &str = "For each profile without an amount of its own";
pub const MEMORY_BY_DEFAULT: &str = "The default for all profiles";
pub const MEMORY_BY_JAVA: &str = "Java decides how much.";
pub const CHANGE_IN_SETTINGS: &str = "Change in Settings";
pub const SET_IN_SETTINGS: &str = "Set one for all profiles";
pub const NOT_AN_AMOUNT: &str = "Enter an amount such as 4096 or 6 GB, at least 128 MB.";
pub const MEMORY_BY_ARGUMENTS: &str = "The Java arguments under Advanced set the memory.";
pub const SET_FIRST_HEAP: &str = "Set how much it starts with";
pub const FIRST_HEAP: &str = "Starts with";
pub const FIRST_HEAP_HELP: &str = "Rarely needed: Java takes more by itself.";
pub const MEMORY_FOR_ALL: &str = "Memory for all profiles";
pub const MEMORY_FOR_ALL_HELP: &str =
    "4 GB is enough for Minecraft itself. Large modpacks often need 6 to 8 GB.";

/// An amount of memory as the slider has it: whole or half GB where it is
/// that, and MB otherwise.
pub fn memory_size(mb: u32) -> String {
    match mb % 256 {
        0 if mb >= 1024 => format!("{} GB", f64::from(mb) / 1024.),
        _ => format!("{mb} MB"),
    }
}

pub fn with_size(profile: &str, mb: u32) -> String {
    format!("{profile} ({})", memory_size(mb))
}

pub fn about(amount: &str) -> String {
    format!("About {amount}")
}

pub fn of_computer(mb: u32) -> String {
    format!("of this computer's {}", memory_size(mb))
}

pub fn memory_tight(left: u32) -> String {
    format!(
        "Leaves only {} for the system and other programs.",
        memory_size(left)
    )
}

pub fn memory_too_much(mb: u32, computer: u32, fits: u32) -> String {
    let how = match mb.cmp(&computer) {
        std::cmp::Ordering::Less => "Nearly all the memory of this computer",
        std::cmp::Ordering::Equal => "All the memory of this computer",
        std::cmp::Ordering::Greater => "More than this computer has",
    };
    let fits = memory_size(fits);
    format!("{how}: the game can get very slow or crash. Up to {fits} fits well.")
}

pub fn own_memory(profiles: &[String]) -> String {
    let have = match profiles.len() {
        1 => "Has its own amount",
        _ => "Have their own amount",
    };
    format!("{have}: {}", some_of(profiles))
}
pub const WINDOW_SIZE: &str = "Window size";
pub const ACCOUNT: &str = "Account";
pub const DEFAULT_ACCOUNT: &str = "The account in use";
pub const DEFAULT: &str = "default";
pub const INVALID_NUMBER: &str = "Enter whole numbers, or leave the field empty for the default.";
pub const INVALID_JAVA_VERSION: &str = "Enter a Java major version such as 17 or 21.";
pub const INVALID_RESOLUTION: &str = "Give both the width and the height, or neither.";

pub fn copy_of(name: &str) -> String {
    format!("{name} (copy)")
}

pub fn delete_question(name: &str) -> String {
    format!("Delete the profile {name}? Its settings are removed.")
}

pub fn deleted(name: &str) -> String {
    format!("Deleted {name}")
}

pub fn note_neoforge_unpinned(
    old: &str,
    old_mc: &str,
    new_mc: &str,
    newest: Option<&str>,
) -> String {
    let newest = newest.map(|v| format!(" ({v})")).unwrap_or_default();
    format!(
        "NeoForge {old} was made for Minecraft {old_mc}; the profile now uses the newest NeoForge for {new_mc}{newest}."
    )
}

pub fn note_mods_other_versions(n: usize) -> String {
    format!(
        "{n} mod(s) were added for another Minecraft version or loader; check them in the Mods tab."
    )
}

pub fn note_library_overrides(n: usize) -> String {
    format!(
        "The profile has {n} library override(s); check them in the Advanced tab once the new version is installed."
    )
}

pub const NOTE_INSTALL_LATER: &str = "The new version is installed at the next launch, or now.";

// Mods that are built from a project of the user's
pub const ADD_MOD_PROJECT: &str = "Add mod project";
pub const EDIT_MOD_PROJECT: &str = "How it is built";
pub const ADD_AND_BUILD: &str = "Add and build";
pub const PROJECT_FOLDER: &str = "Project folder";
pub const PROJECT_FOLDER_PICK: &str = "Choose the project folder";
pub const PROJECT_FOLDER_EXAMPLE: &str = "The folder with the source of your mod";
pub const PROJECT_FOLDER_HELP: &str = "The command runs here. The folder stays where it is.";
pub const BUILD_COMMAND: &str = "Build command";
pub const BUILD_COMMAND_EXAMPLE: &str = "./gradlew build";
pub const BUILD_COMMAND_HELP: &str =
    "As you would type it in a terminal. ./gradlew works on Windows too.";
pub const BUILT_JAR: &str = "Built jar";
pub const BUILT_JAR_EXAMPLE: &str = "build/libs/*.jar";
pub const BUILT_JAR_HELP: &str = "Where the jar is after the build. * stands for any text, such as the version. Jars with the source are passed over.";
pub const AUTO_BUILD: &str = "Build when something changed";
pub const AUTO_BUILD_HELP: &str =
    "Before the game or the server starts, if git shows a change in the project, committed or not.";
pub const AUTO_BUILD_NEEDS_GIT: &str = "This folder is not under version control with git, so changes are not noticed. Build it with the hammer in the list.";
pub const BUILD_COMMAND_RUNS_AS_YOU: &str =
    "The build runs as you, outside of the game's sandbox. Only add projects that you trust.";
pub const BUILD_NOW: &str = "Build now";
pub const BUILD_AGAIN: &str = "Build again";
pub const SHOW_BUILD_LOG: &str = "Show build output";
pub const OPEN_PROJECT_FOLDER: &str = "Open project folder";
pub const PROJECT_SOURCE: &str = "Project";
pub const NOT_BUILT: &str = "Not built yet";
pub const BUILD_FAILED: &str = "Build failed";
pub const PROJECT_CHANGED: &str = "Changed since the build";
pub const CHANGES_UNKNOWN: &str = "Git gave an error";
pub const START_WITHOUT_BUILD: &str = "Without a build, with the jar from before";
pub const REMOVE_MOD_PROJECT: &str = "Remove mod project";

pub fn remove_mod_project_question(title: &str) -> String {
    format!("Take {title} out of this profile? Its jar goes from the mods folder.")
}

pub fn mod_project_stays(folder: &str) -> String {
    format!("The project itself stays as it is, in {folder}.")
}

pub fn building(title: &str) -> String {
    format!("Building {title}")
}

pub fn built(title: &str, version: &str, unchanged: bool) -> String {
    let built = format!("Built {title} {version}");
    match unchanged {
        true => format!("{}. The jar is the same as before.", built.trim_end()),
        false => built.trim_end().to_owned(),
    }
}

pub fn cannot_tell_changes(title: &str, why: &str) -> String {
    format!("Git cannot say whether {title} changed, so it is built: {why}")
}

pub fn made_way(title: &str, version: &str) -> String {
    format!("Took out {title} {version}, another copy of the mod")
}

// Mods tab
pub const ADD_MODS: &str = "Add mods";
pub const CHECK_UPDATES: &str = "Check for updates";
pub const CHECK_MODS: &str = "Check mods";
pub const OPEN_MODS_FOLDER: &str = "Open folder";
pub const OPEN_MODS: &str = "Open Mods";
pub const EXPORT_LIST: &str = "Export list";
pub const IMPORT_LIST: &str = "Import list";
pub const NO_LOADER_FOR_MODS: &str = "Mods need a mod loader. Choose one in Versions & Java.";
pub const NO_MODS: &str = "No mods yet. Add some, or drop files here.";
pub const ADD_THIS_FILE: &str = "Add this file";
pub const SWITCH_IT_ON: &str = "Switch it on";
pub const LEAVE_OUT: &str = "Leave out";
pub const NOT_ADDED: &str = "Not added";
pub const ADD_ANYWAY: &str = "Add anyway";

pub fn add_n_mods(n: usize) -> String {
    format!("Add {}", n_mods(n))
}

/// Follows what is dragged over a profile's page.
pub const DROP_FILES: &str = "Drop to add: mods, resource packs, shaders, worlds, modpacks";
pub const DROP_ON_PROFILE: &str =
    "Drop files onto a profile or its page. A modpack can become a new profile anywhere.";
pub const DROP_NEEDS_PROFILE: &str = "Create a profile first, then drop files onto its page.";
pub const FILES_LOCKED: &str = "Files can be added once the game and other jobs have finished.";
pub const COPYING_FILES: &str = "Copying files";
pub const RESOURCE_PACK: &str = "Resource pack";
pub const SHADER_PACK: &str = "Shader pack";
pub const WORLD: &str = "World";
pub const MODPACK: &str = "Modpack";
pub const ADD_AS_RESOURCE_PACK: &str = "Add as resource pack";
pub const ADD_AS_SHADER_PACK: &str = "Add as shader pack";
pub const ADD_AS_WORLD: &str = "Add as world";
pub const MAKE_NEW_PROFILE: &str = "Make a new profile";
pub const ADD_TO_THIS_PROFILE: &str = "Add to this profile";
pub const PACK_NEEDS_SHADER_MOD: &str = "That tab can add the shader mod it needs.";

pub fn files_need_folder(profile: &str) -> String {
    format!("Choose the game folder of {profile} first.")
}

pub fn add_files_to(profile: &str) -> String {
    format!("Add files to {profile}")
}

pub fn add_n_files(n: usize) -> String {
    format!("Add {n} files")
}

pub fn job_files(profile: &str) -> String {
    format!("Files for {profile}")
}

pub fn files_added(profile: &str) -> String {
    format!("Added to {profile}")
}

/// `Worlds: Island`
pub fn added_to(tab: &str, names: &str) -> String {
    format!("{tab}: {names}")
}

/// The first of `names`, and how many more there are.
pub fn some_names(names: &[String]) -> String {
    match names.len() {
        0..=3 => names.join(", "),
        n => format!("{} and {} more", names[..2].join(", "), n - 2),
    }
}

pub fn files_there_already(titles: &[String]) -> String {
    match titles {
        [one] => format!("{one} is there already."),
        more => format!("All {} are there already.", more.len()),
    }
}

pub const LOOKING_WHAT_THEY_NEED: &str = "Looking for what they need…";

pub fn get_instead(version: &str) -> String {
    format!("Get {version} instead")
}

pub fn looking_at_files(paths: &[std::path::PathBuf]) -> String {
    match paths {
        [one] => {
            let name = one.file_name().unwrap_or(one.as_os_str());
            format!("Looking at {}…", name.to_string_lossy())
        }
        more => format!("Looking at {} files…", more.len()),
    }
}

pub fn files_installed_already(titles: &[String]) -> String {
    match titles {
        [one] => format!("{one} is installed already."),
        more => format!("All {} mods are installed already.", more.len()),
    }
}

pub fn files_not_looked_up(sources: &[&str]) -> String {
    let sources = sources.join(" and ");
    format!(
        "{sources} could not be asked which mods these files are. They get no updates until you \
         add them again."
    )
}

pub fn jar_picker_failed(why: &str) -> String {
    format!(
        "{} Drop the files onto the list of mods instead.",
        file_picker_failed(why)
    )
}
pub const COL_NAME: &str = "Name";
pub const COL_VERSION: &str = "Version";
pub const COL_SOURCE: &str = "Source";
pub const COL_REQUIRED_BY: &str = "Required by";
pub const FILE_MISSING: &str = "File missing";
pub const MODS_LOCKED: &str = "Mods can be changed once the game and other jobs have finished.";
pub const ALL_UP_TO_DATE: &str = "All mods are up to date.";
pub const UPDATE_ALL: &str = "Update all";
pub const UPDATE: &str = "Update";
pub const UPDATE_ANYWAY: &str = "Update anyway";
pub const MAY_NOT_START: &str = "The game may not start then:";
pub const SHOW_UNSTABLE: &str = "Beta and alpha versions";
pub const SHOW_UNFIT: &str = "Incompatible versions";
pub const SHOW_UNSTABLE_HELP: &str = "Counts for every mod.";
pub const SHOW_UNFIT_HELP: &str =
    "Versions for other Minecraft versions or mod loaders. The game may not start with them.";
pub const CHANGE_VERSION: &str = "Change version";
pub const CHOOSE_VERSION: &str = "Choose version";
pub const USE_THIS_VERSION: &str = "Use this version";
pub const VERSION_INSTALLED: &str = "Installed";
pub const VERSION_NEWEST: &str = "Newest";
pub const NO_VERSION_SHOWS: &str = "No version to show. Tick a box above to see more.";
pub const VERSIONS_LOADING: &str = "Loading versions";
pub const CHANGE_ANYWAY: &str = "Change anyway";
pub const CHANGE: &str = "Change";
pub const HIDE_UPDATES: &str = "Hide list";
pub const SHOW_UPDATES: &str = "Show list";

pub fn n_mods(n: usize) -> String {
    filtered_count(n, n, "mod", "mods")
}

pub const NOT_ASKED: &str = "Not everything could be looked up:";
pub const DISMISS: &str = "Dismiss";
pub const MODS_CHECK_CLEAN: &str = "The mods check found no problems.";
pub const MODS_CHECK_SETTLED: &str = "What the mods check found is settled.";
pub const DOWNLOAD: &str = "Download";
pub const MORE_FIXES: &str = "More ways";
pub const CHOOSE_IN_VERSIONS: &str = "Choose in Versions & Java";
pub const CHOOSE_ONE_YOURSELF: &str = "The arrow beside the button lets you choose one yourself.";
pub const FIX_VERSION_TIP: &str = "Puts the newest version in place that settles this";
pub const FIX_ADD_TIP: &str = "Adds the newest version that settles this";
pub const FIX_LOADER_TIP: &str = "Uses the newest version that settles this";
pub const FIX_KEEP_ONLY_TIP: &str = "Switches the other copies off";
pub const FIX_INSTALL_GAME: &str = "Install the game";
pub const FIX_INSTALL_SERVER: &str = "Install the server";
pub const FIX_IGNORE: &str = "Ignore this";
pub const IGNORE: &str = "Ignore";
pub const IGNORE_TITLE: &str = "Ignore what a mod says";
pub const IGNORE_UNDO: &str =
    "You can take this back in the Mods tab, under \"Dependency overrides\".";

pub fn fix_version(title: &str) -> String {
    format!("Change {title}")
}

pub fn fix_add(title: &str) -> String {
    format!("Add {title}")
}

pub fn fix_download_again(title: &str) -> String {
    format!("Download {title} again")
}

pub fn fix_keep_only(file: &str) -> String {
    format!("Keep only {file}")
}

pub fn fix_loader(name: &str) -> String {
    format!("Change {name} version")
}

pub fn fix_java(major: u32) -> String {
    format!("Use Java {major}")
}

pub fn no_loader_fits(name: &str) -> String {
    format!("No version of {name} settles this.")
}

/// `mods` say something about the mod `about`.
pub fn ignore_question(mods: &[String], about: &str) -> String {
    let say = if mods.len() == 1 { "says" } else { "say" };
    format!(
        "The mod loader then ignores what {} {say} about {about}. The game may crash.",
        some_of(mods)
    )
}

pub fn only_unstable(title: &str, version: &str, channel: &str) -> String {
    format!("No release of {title} settles this, but {version} ({channel}) does.")
}

/// What the mods check found about a mod, to follow the mod's name. `name`
/// is what the mod with an id is called.
pub fn finding(problem: &ModProblem, name: impl Fn(&str) -> String) -> String {
    let wanted = |id: &str, range: &str| match range {
        "" | "*" => name(id),
        range => format!("{} {range}", name(id)),
    };
    // The jar matters where it is another mod's.
    let there = |found: &[Found]| {
        let each = found.iter().map(|f| {
            let version = f.version.as_deref().unwrap_or("an unknown version");
            match f.file.as_ref().filter(|_| f.bundled) {
                Some(file) => format!("{version} (in {file})"),
                None => version.to_owned(),
            }
        });
        each.collect::<Vec<_>>().join(", ")
    };
    match &problem.issue {
        ModIssue::Missing { id, range, off, .. } if !off.is_empty() => {
            format!("needs {}, which is switched off", wanted(id, range))
        }
        ModIssue::Missing {
            id, range, unread, ..
        } if unread.is_empty() => format!("needs {}, which is missing", wanted(id, range)),
        ModIssue::Missing {
            id, range, unread, ..
        } => format!(
            "needs {}, which is missing or in a file that cannot be read: {}",
            wanted(id, range),
            unread.join(", ")
        ),
        ModIssue::RecommendedMissing { id, range } => {
            format!("recommends {}, which is missing", wanted(id, range))
        }
        ModIssue::WrongVersion {
            relation,
            id,
            range,
            found,
        } if !found.is_empty() => {
            let needs = match relation {
                RelationKind::Recommended => "recommends",
                RelationKind::Optional => "works with",
                _ => "needs",
            };
            format!("{needs} {}, not {}", wanted(id, range), there(found))
        }
        ModIssue::Incompatible { id, range, found } => {
            let which = format!("{} {}", name(id), there(found));
            format!("does not work with {which}{}", in_range(range))
        }
        ModIssue::GameVersionUnknown { mods, .. } => {
            let mods = match mods.len() {
                1 => "1 mod was".to_owned(),
                n => format!("{n} mods were"),
            };
            format!("version is not known, so {mods} not checked against it")
        }
        ModIssue::Discouraged { id, range, found } => {
            let which = format!("{} {}", name(id), there(found));
            format!("may have problems with {which}{}", in_range(range))
        }
        _ => problem.message(),
    }
}

/// The versions that a mod named, after the one that is there.
fn in_range(range: &str) -> String {
    match range {
        "" | "*" => String::new(),
        range => format!(" (any {range})"),
    }
}

pub fn more_findings(n: usize) -> String {
    match n {
        1 => "1 more shows once one of these is settled.".into(),
        n => format!("{n} more show once some of these are settled."),
    }
}

pub const UNTRACKED_HELP: &str =
    "Ferrite does not update mods that were added by hand. To replace one, drop a newer jar here.";
pub const OVERRIDES_TITLE: &str = "Dependency overrides";
pub const OVERRIDES_HELP: &str =
    "Make the loader ignore what a mod says about another one, such as a version it needs.";
pub const OVERRIDE_PLACEHOLDER: &str = "mod:dependency, e.g. create:flywheel";
pub const DOWNLOADING_MODS: &str = "Downloading mods";
pub const REMOVE_MOD: &str = "Remove mod";

pub fn picked_for(target: &str) -> String {
    format!("Picked for {target}")
}

/// On the row of a mod in a version for another game.
pub const UNFIT: &str = "Incompatible";

pub fn updates_found(n: usize) -> String {
    match n {
        1 => "1 update found".into(),
        n => format!("{n} updates found"),
    }
}

/// `what` is `Fabric 1.21.4`.
pub fn made_for(what: &str) -> String {
    format!("for {what}")
}

pub fn more_games(n: usize) -> String {
    format!("+{n}")
}

pub fn change_version_of(title: &str) -> String {
    format!("Change the version of {title}")
}

pub fn choose_version_of(title: &str) -> String {
    format!("Choose a version of {title}")
}

pub fn change_to(version: &str) -> String {
    format!("Change to {version}")
}

pub fn newer_is_out(version: &str) -> String {
    format!("{version} is out. Click to choose a version.")
}

pub fn unfit_versions(titles: &[String], here: &str) -> String {
    let are = if titles.len() == 1 { "is" } else { "are" };
    format!(
        "{} {are} not made for {here}. The game may not start, or the mod may not work.",
        some_of(titles)
    )
}

pub fn update_mod(title: &str) -> String {
    format!("Update {title}")
}

pub fn from_to_version(from: &str, to: &str) -> String {
    format!("Update from {from} to {to}")
}

pub fn installed_version(version: &str) -> String {
    format!("{version} is installed. Click to choose another version.")
}

pub fn update_mod_to(version: &str) -> String {
    format!("Update to {version}")
}

/// The `n` mods that can be updated with `title` are listed below.
pub fn does_not_work_with(title: &str, n: usize) -> String {
    let these = if n == 1 { "this mod" } else { "these mods" };
    format!("The new version of {title} does not work with {these} as installed:")
}

pub const ALONG_HELP: &str = "Switched off here, a mod keeps the version it has and stays on.";
pub const KEEP_VERSION: &str = "Do not update this mod";
pub const TAKE_ALONG: &str = "Update this mod too";

pub fn keeps_version(title: &str, version: &str) -> String {
    format!("{title} stays at {version}")
}

pub fn mods_report(summary: &str) -> String {
    format!("Mods check: {summary}")
}

pub const OVERRIDES_UNUSED: &str = "Not used, as the profile has no mod loader.";

pub fn job_mods(profile: &str) -> String {
    format!("Mods of {profile}")
}

pub fn mods_installed(n: usize) -> String {
    match n {
        1 => "1 mod installed.".into(),
        n => format!("{n} mods installed."),
    }
}

pub fn remove_mod_question(title: &str) -> String {
    format!("Remove {title} from this profile?")
}

/// The mods that need it are listed below.
pub fn remove_mod_required(n: usize) -> String {
    match n {
        1 => "This mod needs it, and may stop working:".into(),
        _ => "These mods need it, and may stop working:".into(),
    }
}

/// The opt-in to also remove what only the removed mod needed, listed below.
/// Off by default: Sodium came in with Iris, yet players use it on its own.
pub fn remove_left_unused(n: usize) -> String {
    match n {
        1 => "Also remove this mod, which only this one needed".into(),
        _ => "Also remove these mods, which only this one needed".into(),
    }
}

// Switching mods and modpacks off and on
pub const MODS_WORD: &str = "mods";
pub const RESOURCE_PACKS_WORD: &str = "resource packs";
pub const SHADER_PACKS_WORD: &str = "shader packs";
pub const WORLDS_WORD: &str = "worlds";
pub const SERVERS_WORD: &str = "servers";
pub const SWITCH_MOD_OFF: &str = "Switch off";
pub const SWITCH_MOD_ON: &str = "Switch on";
pub const MOD_OFF: &str = "Off";
pub const COL_ON: &str = "On";
pub const HAND_ADDED_SOURCE: &str = "By hand";
pub const PACK_FROM_FILE: &str = "File";
pub const ONLY_THIS_ONE: &str = "Only this one";
pub const ONLY_THE_PACK: &str = "Only the modpack";
pub const KEEP_THOSE_ON: &str = "Keep those on";
pub const REMOVE_MODPACK: &str = "Remove modpack";
pub const SHOW_PACK_MODS: &str = "Show its mods";
pub const HIDE_PACK_MODS: &str = "Hide its mods";
pub const NOTHING_MATCHES: &str = "Nothing in the list matches.";
pub const PACK_SETTINGS_STAY: &str = "The settings that came with it stay.";

pub fn filter_placeholder(what: &str) -> String {
    format!("Filter {what}")
}

/// "12 of 305 mods"
pub fn filtered_count(shown: usize, all: usize, one: &str, many: &str) -> String {
    let what = if all == 1 { one } else { many };
    if shown == all {
        format!("{all} {what}")
    } else {
        format!("{shown} of {all} {what}")
    }
}

/// "2 mods off"
pub fn mods_off(n: usize) -> String {
    match n {
        1 => "1 mod off".into(),
        n => format!("{n} mods off"),
    }
}

/// "305 mods, 12 off"
pub fn mods_and_off(count: String, off: usize) -> String {
    match off {
        0 => count,
        n => format!("{count}, {n} off"),
    }
}

/// After the first few of a list.
pub fn and_more(n: usize) -> String {
    format!("and {n} more")
}

/// "A, B and 4 more", for a dialog that has to stay small.
pub fn some_of(names: &[String]) -> String {
    const MOST: usize = 5;
    match names {
        [] => String::new(),
        [one] => one.clone(),
        _ if names.len() <= MOST + 1 => {
            let (last, rest) = names.split_last().expect("there are several");
            format!("{} and {last}", rest.join(", "))
        }
        _ => format!(
            "{} and {} more",
            names[..MOST].join(", "),
            names.len() - MOST
        ),
    }
}

pub const NEEDED_BY: &str = "Needed by:";
pub const NEEDS_OFF: &str = "Needs these, which are off:";
pub const NEEDED_OUTSIDE: &str = "Other mods need these of it:";

pub fn switch_these_off(n: usize) -> String {
    match n {
        1 => "Switch that off too".into(),
        n => format!("Switch those {n} off too"),
    }
}

pub fn switch_these_on(n: usize) -> String {
    match n {
        1 => "Switch that on too".into(),
        n => format!("Switch those {n} on too"),
    }
}

pub fn mod_missing_for(title: &str, id: &str) -> String {
    format!("{title} needs {id}, which is not installed.")
}

pub fn remove_modpack_question(pack: &str, mods: usize, others: usize) -> String {
    let mods = match mods {
        1 => "its mod".to_owned(),
        n => format!("its {n} mods"),
    };
    match others {
        0 => format!("Remove {pack} and {mods}?"),
        1 => format!("Remove {pack} with {mods} and 1 other file?"),
        n => format!("Remove {pack} with {mods} and {n} other files?"),
    }
}

pub const STAYS_NEEDED: &str = "Stays, as other mods need it:";
pub const STAYS_OTHER_PACK: &str = "Stays, as another modpack has it:";

pub fn stays_changed(paths: &[String]) -> String {
    format!("Stays, as it was changed: {}", some_of(paths))
}

pub fn modpack_removed(pack: &str) -> String {
    format!("Removed {pack}.")
}

pub fn mods_removed(titles: &[String]) -> String {
    format!("Removed {}.", titles.join(", "))
}

// Finding problem mods
pub const CRASH_WHY: &str = "What went wrong";
pub const CRASH_MAYBE: &str = "What may have gone wrong";
pub const CRASH_UNKNOWN: &str = "The crash does not say what caused it";
pub const CRASH_SAID: &str = "In the crash";
pub const CRASH_GUESS: &str = "A guess";
pub const OPEN_CRASH_REPORT: &str = "Crash report";
pub const GAME_HAD_ERROR: &str = "The game closed after an error.";
pub const UNDO_UPDATE: &str = "Undo update";
pub const REDO_UPDATE: &str = "Redo update";
pub const UNDO_PACK_UPDATE: &str = "Undo modpack update";
pub const REDO_PACK_UPDATE: &str = "Redo modpack update";
pub const UNDO_UPDATE_HELP: &str = "Your worlds, settings and other mods stay as they are.";
pub const NOTHING_TO_UNDO: &str = "The mods are already as they were before the update.";

fn mods_were(n: usize) -> String {
    match n {
        1 => "1 mod was".into(),
        n => format!("{n} mods were"),
    }
}

pub fn last_update(n: usize, ago: &str) -> String {
    format!("{} updated {ago}.", mods_were(n))
}

pub fn update_failed(n: usize, ago: &str) -> String {
    format!("The game failed after {} updated {ago}.", mods_were(n))
}

pub fn update_undone(n: usize) -> String {
    match n {
        1 => "The last update, of 1 mod, is undone.".into(),
        n => format!("The last update, of {n} mods, is undone."),
    }
}

pub fn undo_changes(title: &str, from: &str, to: &str) -> String {
    format!("{title} {from} → {to}")
}

pub fn updated_before_failure(n: usize) -> String {
    format!("{} updated since the game last ran well.", mods_were(n))
}

pub const PACK_CHANGES_NOTHING: &str = "No mods and files change.";
pub const PACK_YOURS_STAYS: &str = "Stays as you have it";
pub const PACK_UPDATE_HELP: &str = "Your own mods, files, options, server list and worlds stay as they are. You can undo the update.";
pub const UNDO_PACK_HELP: &str = "Your worlds and what you changed since stay as they are.";

pub fn update_pack_to(name: &str, version: &str) -> String {
    format!("Update {name} to {version}")
}

pub fn comparing_pack(version: &str) -> String {
    format!("Getting {version} and comparing it with what is installed…")
}

/// `28 mods updated, 3 added, 1 removed, 12 other files changed`
pub fn pack_changes(updated: usize, added: usize, removed: usize, files: usize) -> String {
    let parts = [
        (updated, format!("{} updated", n_mods(updated))),
        (added, format!("{} added", n_mods(added))),
        (removed, format!("{} removed", n_mods(removed))),
        (
            files,
            format!(
                "{} changed",
                filtered_count(files, files, "other file", "other files")
            ),
        ),
    ];
    let parts = parts.into_iter().filter(|(n, _)| *n > 0).map(|(_, t)| t);
    parts.collect::<Vec<_>>().join(", ")
}

pub fn pack_for_other(made_for: &str, here: &str) -> String {
    format!(
        "This version is for {made_for}, and the profile has {here}. Your worlds and other mods may not work there, so this profile stays as it is. You can make a new one from the modpack."
    )
}

pub fn own_mod(title: &str, yours: &str, of_pack: &str) -> String {
    format!("{title} {yours} (the pack has {of_pack})")
}

pub fn take_pack_mods(n: usize) -> String {
    match n {
        1 => "Take the pack's version of this mod".into(),
        n => format!("Take the pack's versions of these {n} mods"),
    }
}

pub fn take_pack_files(n: usize) -> String {
    match n {
        1 => "Take the pack's version of this file".into(),
        n => format!("Take the pack's versions of these {n} files"),
    }
}

pub const PACK_GONE: &str = "Stay removed:";

pub fn pack_by_hand(n: usize) -> String {
    match n {
        1 => "1 file has to be downloaded by hand afterwards.".into(),
        n => format!("{n} files have to be downloaded by hand afterwards."),
    }
}

pub fn pack_guessed(from: &str) -> String {
    format!(
        "The files of {from} could not be downloaded to compare, so every file that differs counts as changed by you."
    )
}

pub fn job_update_pack(pack: &str, place: &str) -> String {
    format!("Update to {pack} in {place}")
}

pub fn pack_updated(pack: &str) -> String {
    format!("{pack} is in place.")
}

pub fn last_pack_update(name: &str, from: &str, to: &str, ago: &str) -> String {
    format!("{name} was updated from {from} to {to} {ago}.")
}

pub fn pack_update_failed(name: &str, version: &str, ago: &str) -> String {
    format!("The game failed after {name} was updated to {version} {ago}.")
}

pub fn pack_update_undone(name: &str, version: &str) -> String {
    format!("The last update of {name} is undone. It is {version} again.")
}

pub fn pack_updated_before_failure(name: &str, version: &str) -> String {
    format!("{name} was updated to {version} since the game last ran well.")
}

pub const CHANGED_SINCE: &str = "Changed since, and stay:";

pub fn job_undo(profile: &str, again: bool) -> String {
    let what = if again { REDO_UPDATE } else { UNDO_UPDATE };
    format!("{what} of {profile}")
}

pub fn undo_done(again: bool) -> &'static str {
    if again {
        "The update is made again."
    } else {
        "The mods are as they were before the update."
    }
}

pub fn undo_comes_back(title: &str, version: &str) -> String {
    format!("{title} {version} comes back")
}

pub fn undo_goes(title: &str, version: &str) -> String {
    format!("{title} {version} is taken out")
}

pub fn undo_changed_by_hand(file: &str) -> String {
    format!("{file} was changed by hand. It is kept only until the next update.")
}

pub fn undo_not_kept(title: &str) -> String {
    format!("{title} stays updated: its old file was missing at the update.")
}

pub fn undo_other_target(target: &str) -> String {
    format!("The old versions are for {target}, which this profile no longer uses.")
}

pub fn undo_problem(who: &str, problem: &str) -> String {
    format!("After this, {who} {problem}.")
}

pub fn undo_worlds(worlds: &[String]) -> String {
    format!(
        "Opened since the update: {}. The older mods may lose things in them. Copy the worlds first if that matters.",
        worlds.join(", ")
    )
}

pub fn undo_still_needed(title: &str, by: &[String]) -> String {
    if by.is_empty() {
        format!("{title} stays: you added it yourself since")
    } else {
        format!("{title} stays, now needed by {}", by.join(", "))
    }
}

pub const ADDED_SINCE: &str = "Added since, and stay:";
pub const REMOVED_SINCE: &str = "Removed since, and stay removed:";

pub const FIND_CULPRIT: &str = "Find problem mod";
pub const PAUSE_SEARCH: &str = "Pause search";
pub const CULPRIT_HELP: &str = "Ferrite starts the game a few times with some mods left out, until it knows which one it is. It uses a copy: your mods, settings and worlds stay as they are.";
pub const CULPRIT_PROBLEM: &str = "What goes wrong?";
pub const CULPRIT_START_CRASH: &str = "The game crashes while it starts";
pub const CULPRIT_START_CRASH_HELP: &str = "Ferrite sees it by itself.";
pub const CULPRIT_OTHER: &str = "Something else";
pub const CULPRIT_OTHER_HELP: &str = "You look for it in the game, and answer after each start.";
pub const CULPRIT_WORLD: &str = "World to open";
pub const CULPRIT_NO_WORLD: &str = "None";
pub const CULPRIT_WORLD_HELP: &str = "The game opens a fresh copy of it each time.";
pub const CULPRIT_WORLD_TOO_OLD: &str = "A fresh copy of it is in the list of worlds each time. This Minecraft version cannot open it by itself.";
pub const MORE_OPTIONS: &str = "More options";
pub const CULPRIT_KEEP: &str = "Mods that always stay in";
pub const CULPRIT_KEEP_HELP: &str = "The ones you need to see the problem.";
pub const CULPRIT_NEEDS: &str = "Requirements the mods do not declare";
pub const CULPRIT_NEEDS_HELP: &str =
    "For a mod that crashes without another one and does not say so.";
pub const CULPRIT_NEEDS_PLACEHOLDER: &str = "mod=needed mod, e.g. mymod=cloth-config";
pub const START_SEARCH: &str = "Start";
pub const CULPRIT_RUNNING: &str = "Looking for the problem mod";
pub const CULPRIT_PAUSED: &str = "The search is paused";
pub const CULPRIT_NOT_STARTED: &str = "The search has not started";
pub const CULPRIT_WATCHING: &str = "The game closes as soon as it reaches its title screen.";
pub const CULPRIT_CLOSING: &str = "Closing the game";
pub const CULPRIT_ASK: &str = "Is the problem there?";
pub const CULPRIT_ASK_RUNNING: &str = "Look for it in the game. Your answer closes the game.";
pub const CULPRIT_ASK_SILENT: &str =
    "The game has written nothing for two minutes. Your answer closes it.";
pub const CULPRIT_ASK_CLOSED: &str = "The game has closed.";
pub const CULPRIT_THERE: &str = "Yes, it is there";
pub const CULPRIT_GONE: &str = "No, it is gone";
pub const CULPRIT_UNCLEAR: &str = "Cannot tell";
pub const CULPRIT_AGAIN: &str = "Start again";
pub const CULPRIT_UNDO: &str = "Undo last answer";
pub const CONTINUE: &str = "Continue";
pub const START_OVER: &str = "Start over";
pub const DISCARD_SEARCH_TITLE: &str = "Discard the search?";
pub const DISCARD_SEARCH: &str = "Its answers so far are lost. Nothing else changes.";
pub const SEARCH_ANYWAY: &str = "Search anyway";
pub const CULPRIT_NOT_REPRODUCED: &str = "The problem did not show up";
pub const CULPRIT_NOT_REPRODUCED_HELP: &str = "It was not there with all mods in. If it is in one of your worlds, search again with that world.";
pub const CULPRIT_NOT_MODS: &str = "No mod causes the problem";
pub const CULPRIT_NOT_MODS_HELP: &str = "It is there without mods too. Look at the Minecraft and loader version, Java, the graphics driver, resource packs and settings.";
pub const CULPRIT_KEPT_ONLY: &str = "The problem is there with only the mods that stay in";
pub const CULPRIT_KEPT_ONLY_HELP: &str = "It is one of these, or the game itself:";
pub const CULPRIT_TOGETHER: &str = "The problem needs these together:";
pub const CULPRIT_ONE_OF: &str = "One of these, which could not be told apart:";
pub const CULPRIT_ANOTHER: &str = "Another one causes it too:";
pub const CULPRIT_UNCHANGED: &str = "Nothing in this profile was changed. Remove a mod here, or see whether a newer version fixes it.";
pub const CULPRIT_REMOVED: &str = "Not in the mods folder any more";
pub const CULPRIT_MODS_CHANGED: &str = "The search cannot go on";

pub fn more_causes(count: usize) -> String {
    format!("And {count} more. Check mods in the Mods tab shows everything.")
}

pub fn job_culprit(profile: &str) -> String {
    format!("Find the problem mod in {profile}")
}

/// "Start 3, about 4 left" next to the title of a running search.
pub fn culprit_start(number: usize, left: usize) -> String {
    match left {
        0 | 1 => format!("Start {number}, the last one if all goes well"),
        // The one being made is not left.
        n => format!("Start {number}, about {} more", n - 1),
    }
}

pub fn culprit_with_all(all: usize) -> String {
    format!("With all {all} mods, to see the problem.")
}

pub fn culprit_without(stay_in: usize) -> String {
    match stay_in {
        0 => "Without mods, to see that the problem is gone.".into(),
        1 => "With only the mod that stays in.".into(),
        n => format!("With only the {n} mods that stay in."),
    }
}

pub fn culprit_narrow(mods: usize, all: usize, suspects: usize) -> String {
    format!("With {mods} of {all} mods. {suspects} mods may still be the cause.")
}

/// The mods themselves are listed below.
pub fn culprit_alone(n: usize) -> String {
    let they = if n == 1 {
        "this mod and what it requires"
    } else {
        "these mods and what they require"
    };
    format!("With only {they}:")
}

pub const CULPRIT_CONFIRM: &str = "To make sure that the problem is gone, without:";

pub fn culprit_next(what: &str) -> String {
    format!("Next start: {what}")
}

pub fn culprit_copying(bytes: u64) -> String {
    match bytes >> 20 {
        0 => "Copying the game folder".into(),
        mib => format!("Copying the game folder ({mib} MiB)"),
    }
}

pub fn culprit_crashed(summary: &str) -> String {
    format!("The game crashed: {summary}")
}

pub fn earlier_starts(n: usize) -> String {
    format!("Earlier starts ({n})")
}

/// "3. 12 of 24 mods: the problem was gone".
pub fn earlier_start(number: usize, mods: usize, all: usize, outcome: &str) -> String {
    format!("{number}. {mods} of {all} mods: {outcome}")
}

pub const WAS_THERE: &str = "the problem was there";
pub const WAS_GONE: &str = "the problem was gone";
pub const WAS_UNCLEAR: &str = "could not be told";

pub fn culprit_found(n: usize) -> String {
    match n {
        1 => "Found the problem mod".into(),
        n => format!("Found {n} mods that cause the problem"),
    }
}

/// The mods are listed below.
pub fn culprit_gone_without(confirmed: bool) -> &'static str {
    if confirmed {
        "The problem was gone without:"
    } else {
        "It could not be told whether the problem is gone without:"
    }
}

pub fn culprit_mods_changed(change: &str) -> String {
    format!("The mods changed since it began ({change}). Put them back, or start over.")
}

pub fn culprit_check_stopped(summary: &str) -> String {
    format!(
        "The mods check found {summary}, which can be the problem itself. Fix the mods first, or search anyway."
    )
}

/// The toast when the search has ended while another page shows.
pub fn culprit_done(profile: &str) -> String {
    format!("The search in {profile} is done.")
}

// Add mods dialog
pub const SEARCH_MODS_PLACEHOLDER: &str = "Search mods";
pub const MORE_RESULTS: &str = "More results";
pub const NOTHING_FOUND: &str = "Nothing found.";
pub const INSTALLED: &str = "Installed";
pub const SELECT: &str = "Select";
pub const SELECTED: &str = "Selected";
pub const CLEAR_SELECTION: &str = "Clear";
pub const NEXT: &str = "Next";
pub const UNSELECT: &str = "Take out of the selection";
pub const VERSIONS_NOT_LOADED: &str = "Could not load its versions.";
pub const BACK: &str = "Back";
pub const REVIEW: &str = "Review";
pub const NEWEST_FITTING: &str = "Newest that fits";
pub const ALLOW_BETA: &str = "Allow beta and alpha versions";
pub const WITH_DEPENDENCIES: &str = "Install required dependencies";
pub const PLAN_INTRO: &str = "These changes are made to the mods folder:";
pub const NOTHING_TO_INSTALL: &str = "Nothing to install: everything is already there.";
pub const MANUAL_DOWNLOAD_ONLY: &str = "manual download only";

pub fn results_count(total: Option<u64>, source: &str) -> String {
    match total {
        Some(1) => format!("1 result on {source}"),
        Some(t) => format!("{t} results on {source}"),
        None => format!("Results on {source}"),
    }
}

pub fn by_author(author: &str) -> String {
    format!("by {author}")
}

pub fn downloads(n: u64) -> String {
    match n {
        n if n >= 1_000_000 => format!("{:.1}M downloads", n as f64 / 1_000_000.0),
        n if n >= 1_000 => format!("{:.1}k downloads", n as f64 / 1_000.0),
        n => format!("{n} downloads"),
    }
}

// The details of a project beside the results of a search
pub const DETAILS_HINT: &str = "Click a result to read about it here.";
pub const LOADING_DETAILS: &str = "Loading the details…";
pub const NO_DESCRIPTION: &str = "Its author wrote no description.";
pub const UNREADABLE_DESCRIPTION: &str =
    "The description is too tangled to show here. Its page has it.";
pub const TRY_AGAIN: &str = "Try again";
pub const BACK_TO_LIST: &str = "Back to the list";
pub const LINK_SOURCE: &str = "Source code";
pub const LINK_ISSUES: &str = "Issues";
pub const LINK_WIKI: &str = "Wiki";
pub const LINK_DISCORD: &str = "Discord";
pub const LINK_DONATE: &str = "Donate";
pub const FACT_LICENSE: &str = "License";
pub const FACT_UPDATED: &str = "Updated";
pub const FACT_PUBLISHED: &str = "Published";
pub const FACT_WORKS_WITH: &str = "Works with";
pub const FACT_MINECRAFT: &str = "Minecraft";
pub const FACT_CATEGORIES: &str = "Categories";
pub const PREVIOUS_PICTURE: &str = "Previous picture";
pub const NEXT_PICTURE: &str = "Next picture";
pub const PICTURE_FAILED: &str = "The picture could not be loaded.";
pub const PICTURES_LEFT_OUT: &str = "Pictures from other sites are not loaded, because those sites would see that you look at this.";
pub const LOAD_PICTURES: &str = "Load them";

pub fn page_at(source: &str) -> String {
    format!("Open on {source}")
}

pub fn donate_at(platform: &str) -> String {
    match platform.trim() {
        "" | "Other" => LINK_DONATE.to_owned(),
        platform => format!("{LINK_DONATE} ({platform})"),
    }
}

pub fn picture_of(n: usize, total: usize, title: Option<&str>) -> String {
    match title {
        Some(title) => format!("{n} of {total} · {title}"),
        None => format!("{n} of {total}"),
    }
}

/// Minecraft versions, the newest first: the first few by name.
pub fn versions_list(versions: &[&str]) -> String {
    const NAMED: usize = 5;
    let named = versions[..versions.len().min(NAMED)].join(", ");
    match versions.len().saturating_sub(NAMED) {
        0 => named,
        older => format!("{named} and {older} older"),
    }
}

/// What a project of this loader key works with, as the loader writes its
/// name.
pub fn loader_name(key: &str) -> String {
    match key {
        "neoforge" => "NeoForge".into(),
        "optifine" => "OptiFine".into(),
        "liteloader" => "LiteLoader".into(),
        "datapack" => "data packs".into(),
        _ => capitalized(&key.replace('-', " ")),
    }
}

/// `text` with a capital at its start.
pub fn capitalized(text: &str) -> String {
    let mut chars = text.chars();
    match chars.next() {
        Some(first) => first.to_uppercase().chain(chars).collect(),
        None => String::new(),
    }
}

pub fn plan_add(title: &str, version: &str) -> String {
    format!("Add {title} {version}")
}

pub fn plan_update(title: &str, from: &str, to: &str) -> String {
    format!("Update {title} {from} → {to}")
}

pub fn from_to(title: &str, from: &str, to: &str) -> String {
    format!("{title} {from} → {to}")
}

pub fn plan_switch_on(title: &str) -> String {
    format!("Switch on {title}")
}

pub fn plan_reinstall(title: &str, version: &str) -> String {
    format!("Download {title} {version} again")
}

pub fn required_by(title: &str) -> String {
    format!("required by {title}")
}

pub fn already_installed(title: &str, version: &str) -> String {
    format!("{title} {version} is already installed.")
}

pub fn optional_dependency(by: &str, source: &str, id: &str) -> String {
    format!("{by} can use the optional {source} project {id} (not installed).")
}

pub fn no_fitting_version(title: &str) -> String {
    format!("{title} has no version for this profile's Minecraft version and loader.")
}

/// "3 selected: Sodium, Lithium, Iris" under the search results.
pub fn n_selected(n: usize) -> String {
    match n {
        0 => "Nothing selected".into(),
        n => format!("{n} selected"),
    }
}

/// Heading of the selection step.
pub fn selection_heading(n: usize, mods: bool) -> String {
    let what = match (mods, n) {
        (true, 1) => "mod",
        (true, _) => "mods",
        (false, 1) => "pack",
        (false, _) => "packs",
    };
    format!("{n} {what} selected")
}

pub const SELECTION_BLOCKED: &str =
    "Take out the ones without a fitting version to review the rest.";

pub fn install_n_mods(n: usize) -> String {
    match n {
        1 => "Install 1 mod".into(),
        n => format!("Install {n} mods"),
    }
}

// Resource packs and shaders tabs
pub const ADD_RESOURCE_PACKS: &str = "Add resource packs";
pub const ADD_SHADER_PACKS: &str = "Add shader packs";
pub const ADD_FROM_FILE: &str = "Add from file";
pub const SEARCH_RESOURCE_PACKS_PLACEHOLDER: &str = "Search resource packs";
pub const SEARCH_SHADERS_PLACEHOLDER: &str = "Search shader packs";
pub const SWITCH_ON_AFTER: &str = "Switch it on after adding";
pub const USE_AFTER: &str = "Use it after adding";
pub const USE_FIRST_AFTER: &str = "Use the first one after adding (only one shader pack is in use)";
pub const SWITCH_ON_ALL_AFTER: &str = "Switch them on after adding";
pub const ANY_MINECRAFT_VERSION: &str = "Any Minecraft version";
pub const PACK_PLAN_INTRO: &str = "These files are added to the pack folder:";
pub const NO_RESOURCE_PACKS: &str = "No resource packs yet. Add some, or drop a .zip file here.";
pub const NO_SHADER_PACKS: &str = "No shader packs yet. Add some, or drop a .zip file here.";
pub const ON_HIGHEST_FIRST: &str = "On, highest priority first";
pub const OFF: &str = "Off";
pub const ADDED_BY_HAND: &str = "Added by hand";
pub const FOLDER: &str = "Folder";
pub const ANY_VERSION_BADGE: &str = "Any version";
pub const MOVE_TO_TOP: &str = "Move to the top";
pub const MOVE_UP: &str = "Move up";
pub const MOVE_DOWN: &str = "Move down";
pub const IN_USE_SHADER: &str = "In use";
pub const USE_SHADER: &str = "Use";
pub const SHADERS_OFF: &str = "Turn shaders off";
pub const SHADERS_ARE_OFF: &str = "Shaders are off.";
pub const SHADERS_NEED_LOADER: &str = "Shader packs need a shader mod, and that needs a mod loader. Choose Fabric or NeoForge in Versions & Java.";
pub const SHADERS_NEED_MOD: &str = "Shader packs need a shader mod such as Iris.";
pub const ADD_SHADER_MOD: &str = "Add a shader mod";
pub const REMOVE_PACK: &str = "Remove pack";
pub const DOWNLOADING_PACKS: &str = "Downloading packs";
pub const ALL_PACKS_UP_TO_DATE: &str = "All packs are up to date.";
pub const PACKS_LOCKED: &str = "Packs can be changed once the game and other jobs have finished.";

pub fn file_picker_failed(why: &str) -> String {
    format!("The file picker could not open ({why}).")
}

pub fn file_picker_failed_drop(why: &str) -> String {
    format!(
        "{} Drop the .zip file onto this tab instead.",
        file_picker_failed(why)
    )
}

pub fn shaders_load_through(name: &str) -> String {
    format!("Shader packs load through {name}.")
}

pub fn shader_mod_plan(name: &str) -> String {
    format!("Adding {name} installs these mods:")
}

pub fn install_n_packs(n: usize) -> String {
    match n {
        1 => "Install 1 pack".into(),
        n => format!("Install {n} packs"),
    }
}

pub fn job_packs(profile: &str) -> String {
    format!("Packs of {profile}")
}

pub fn packs_installed(n: usize) -> String {
    match n {
        1 => "1 pack installed.".into(),
        n => format!("{n} packs installed."),
    }
}

pub fn no_fit_yet(title: &str, version: &str) -> String {
    format!("{title} has no version for Minecraft {version} yet; the one it has stays.")
}

pub fn remove_pack_question(title: &str) -> String {
    format!("Remove {title} from this profile? Its file is deleted from the pack folder.")
}

pub fn pack_removed(title: &str) -> String {
    format!("Removed {title}.")
}

pub fn pack_copied(name: &str) -> String {
    format!("Added {name}.")
}

// Worlds tab
pub const OPEN_WORLD_TOOLTIP: &str = "Start the game and go straight into this world";
pub const NO_WORLDS: &str =
    "No worlds yet. Create one in the game, or drop its zip or folder here.";
pub const WORLD_DAMAGED: &str =
    "Its level.dat cannot be read. The game may offer to repair it when it opens the world.";

pub fn world_folder(folder: &str) -> String {
    format!("Folder {folder}")
}

pub fn world_played(when: &str) -> String {
    format!("played {when}")
}

pub fn cannot_open_worlds(version: &str) -> String {
    format!(
        "Minecraft {version} cannot open a world when it starts; that works from 1.20 on. Press Play and choose the world in the game."
    )
}

// Multiplayer tab
pub const REFRESH_SERVERS: &str = "Refresh";
pub const REFRESH_SERVERS_TOOLTIP: &str = "Ask the servers for their status again";
pub const ASKING_SERVER: &str = "Asking the server…";
pub const SERVER_NO_ADDRESS: &str = "Not a server address";
pub const SERVER_UNKNOWN_HOST: &str = "Host not found";
pub const SERVER_UNREACHABLE: &str = "Offline or unreachable";
pub const SERVER_NO_ANSWER: &str = "No answer";
pub const SERVER_NOT_MINECRAFT: &str = "Not a Minecraft server";
pub const JOIN: &str = "Join";
pub const JOIN_TOOLTIP: &str = "Start the game and go straight to this server";
pub const ADD_LISTED_SERVER: &str = "Add server";
pub const EDIT_LISTED_SERVER: &str = "Edit name or address";
pub const REMOVE_LISTED_SERVER: &str = "Remove from the list";
pub const NO_LISTED_SERVERS: &str = "No servers yet. Add one to join it from here.";
pub const LISTED_SERVERS_LOCKED: &str =
    "The list can be changed once the game and other jobs have finished.";
pub const BLOCKED_NETWORK_NO_SERVER: &str =
    "The network of this profile is blocked in the Sandbox tab, so the game cannot join servers.";
pub const LISTED_SERVER_NAME: &str = "Name";
pub const LISTED_SERVER_NAME_PLACEHOLDER: &str = "The address, if left empty";
pub const LISTED_SERVER_ADDRESS: &str = "Address";
pub const LISTED_SERVER_ADDRESS_PLACEHOLDER: &str = "play.example.org";
pub const LISTED_SERVER_ADDRESS_HELP: &str = "With :port at the end when it is not 25565.";

pub fn remove_listed_server_question(name: &str) -> String {
    format!("Take {name} out of the game's server list?")
}

pub fn listed_server_removed(name: &str) -> String {
    format!("{name} is no longer in the list.")
}

/// `3/20`, with commas in large numbers.
pub fn players(online: i64, max: i64) -> String {
    format!("{}/{}", with_commas(online), with_commas(max))
}

pub fn more_players(n: i64) -> String {
    format!("… and {} more", with_commas(n))
}

fn with_commas(n: i64) -> String {
    let digits = n.unsigned_abs().to_string();
    let mut out = String::from(if n < 0 { "-" } else { "" });
    for (i, digit) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(digit);
    }
    out
}

pub fn ping(time: std::time::Duration) -> String {
    format!("{} ms", time.as_millis())
}

// New profile: where it comes from
pub const WAY_NEW: &str = "New";
pub const WAY_MODPACK: &str = "From a modpack";
pub const WAY_LAUNCHER: &str = "From another launcher";

// From another launcher
pub const LOOKING_FOR_LAUNCHERS: &str = "Looking for other launchers…";
pub const MOVE_HELP: &str =
    "The other launcher keeps everything. Accounts are not copied: sign in to Ferrite once.";
pub const CHOOSE_ALL: &str = "All profiles";
pub const NOT_IN_ALL: &str =
    "Leaves out what was copied before and what cannot be copied as it is.";
pub const NO_LAUNCHERS: &str = "No other launcher was found in the usual places.";
pub const NO_LAUNCHERS_HELP: &str = "Choose the folder of a launcher or of one of its profiles, or a game folder such as .minecraft.";
pub const CHOOSE_FOLDER_MENU: &str = "Choose folder…";
pub const NOTHING_IN_LAUNCHER: &str = "It has no profiles.";
pub const NEEDS_VERSION: &str = "Which Minecraft version it runs is not known; you will be asked.";
pub const READING_PROFILES: &str = "Looking at what there is to copy…";
pub const WHAT_TO_COPY: &str = "What to copy";
pub const COPY_LINKED: &str = "Also copy folders and files that links lead to elsewhere";
pub const MOVE_NAME: &str = "Name";
pub const MOVE_VERSION: &str = "Minecraft version";
pub const MOVE_VERSION_PLACEHOLDER: &str = "For example 1.21.1";
pub const WITHOUT_MODS: &str = "Without mods";
pub const WITH_FABRIC: &str = "With Fabric instead";
pub const WITH_FABRIC_HELP: &str =
    "Most Quilt mods are Fabric mods and work. Mods made only for Quilt do not.";
pub const SHOW_NOT_TAKEN: &str = "What is not copied";
pub const COPY_PROFILES: &str = "Copy";
pub const COPY_ANYWAY: &str = "Copy anyway";
pub const VERSION_MISSING: &str = "Say which Minecraft version it is.";
pub const NOT_ENOUGH_SPACE: &str = "There is not enough space on the disk. Leave something out.";
pub const MOVE_JOB: &str = "Importing from another launcher";
pub const MOVE_CANCELLED: &str = "Cancelled. Nothing half copied is left.";
pub const DONE: &str = "Done";
pub const UPDATES_BY_FERRITE: &str =
    "Mods and packs that Modrinth or CurseForge knows can be updated in Ferrite.";

pub fn copied_before(profile: &str) -> String {
    format!("Copied before, as {profile}")
}

/// The button that adds the time a profile was played in its launcher to the
/// one it was copied to before.
pub fn add_play_time(time: &str) -> String {
    format!("Add its play time ({time})")
}

pub fn play_time_added(profiles: &[String]) -> String {
    format!("Play time added to {}", profiles.join(", "))
}

pub fn play_time_lost(why: &str) -> String {
    format!("How long it was played could not be noted: {why}")
}

pub fn loader_not_supported(loader: &str, is_quilt: bool) -> String {
    match is_quilt {
        true => format!(
            "Ferrite does not support {loader}. It can be copied with Fabric or without mods."
        ),
        false => format!("Ferrite does not support {loader}. It can be copied without its mods."),
    }
}

pub fn shares_folder(others: usize) -> String {
    match others {
        1 => "Uses one folder together with another profile; each gets a copy of it".to_owned(),
        n => format!("Uses one folder together with {n} others; each gets a copy of it"),
    }
}

pub fn cannot_be_read(name: &str, why: &str) -> String {
    format!("{name} cannot be read: {why}")
}

pub fn memory_of(mb: u32) -> String {
    format!("{} of memory", memory_size(mb))
}

pub fn continue_with(n: usize) -> String {
    match n {
        0 | 1 => CONTINUE.to_owned(),
        n => format!("Continue with {n}"),
    }
}

/// `2 of 9 chosen`
pub fn chosen_of(chosen: usize, all: usize) -> String {
    format!("{chosen} of {all} chosen")
}

pub fn choose_all_of(launcher: &str) -> String {
    format!("All profiles of {launcher}")
}

pub fn copied_part(part: Part) -> &'static str {
    match part {
        Part::Worlds => "Worlds",
        Part::Mods => "Mods and their settings",
        Part::Packs => "Resource packs and shaders",
        Part::Settings => "Game settings and servers",
        Part::Screenshots => "Screenshots",
        Part::Other => "Other files",
    }
}

pub fn part_with_size(part: Part, size: &str) -> String {
    format!("{} ({size})", copied_part(part))
}

pub fn space_needed(needed: &str, free: Option<&str>) -> String {
    match free {
        Some(free) => format!("Needs {needed}; {free} are free"),
        None => format!("Needs {needed}"),
    }
}

pub fn close_world(world: &str) -> String {
    format!("The world {world} is open in a game. Close the game first.")
}

pub fn copied_as(name: &str, files: u64, size: &str) -> String {
    format!("{name} is copied ({files} file(s), {size})")
}

pub fn not_copied(name: &str) -> String {
    format!("{name} was not copied")
}

pub fn unreadable_files(n: usize, first: &str) -> String {
    match n {
        1 => format!("{first} could not be read"),
        n => format!("{first} and {} more could not be read", n - 1),
    }
}

pub fn unknown_mods(names: &[String]) -> String {
    let shown = names[..names.len().min(5)].join(", ");
    match names.len().saturating_sub(5) {
        0 => format!("Not known where these are from: {shown}"),
        n => format!("Not known where these are from: {shown} and {n} more"),
    }
}

// From a modpack
pub const PACK_FILE: &str = "File";
pub const PACK_FILE_PLACEHOLDER: &str = "Path of a .mrpack or CurseForge modpack .zip";
pub const PACK_FILE_HELP: &str = "Choose the file, drop it onto this dialog, or type its path.";
pub const CHOOSE_FILE: &str = "Choose…";
pub const SEARCH_MODPACKS_PLACEHOLDER: &str = "Search, or paste a page's address";
pub const CHOOSE_PACK: &str = "Choose";
pub const PACK_VERSION: &str = "Version";
pub const MODPACKS: &str = "Modpacks";
pub const ADD_MODPACK: &str = "Add modpack";
pub const ADD_MODPACKS: &str = "Add modpacks";
pub const TEMPLATE_NO_MODPACKS: &str = "No modpacks.";
pub const PROFILE_FROM_PACK: &str = "Make a profile of it instead";
pub const NOTHING_REPLACED: &str = "Mods and settings that are already there stay as they are.";
pub const SERVER_PACK_SIDES: &str = "CurseForge does not say which mods only run in the game. If the server does not start, switch off the ones it names.";
pub const READ_PACK: &str = "Read pack";
pub const READING_PACK: &str = "Getting and reading the pack…";
pub const IMPORT_PROFILE_NAME: &str = "Profile name";
pub const INSTALL_OPTIONAL: &str = "Install the optional files";
pub const IMPORT: &str = "Import";
pub const IMPORT_ANYWAY: &str = "Import anyway";
pub const IMPORTING: &str = "Importing…";
pub const DOWNLOADING_PACK_FILES: &str = "Downloading the pack's files";
pub const COPYING_PACK_FILES: &str = "Copying files from the pack";
pub const IMPORT_FAILED: &str = "The import failed; nothing was left behind.";
pub const IMPORTED_ALL: &str = "Everything is in place.";
pub const OPEN_PROFILE: &str = "Open profile";
pub const MISSING_FILES_TITLE: &str = "Files to download by hand";
pub const MISSING_FILES_HELP: &str = "Their authors allow downloads only from CurseForge itself. Download each one from its page, and Ferrite puts it in place. The game may not start without them.";
pub const LOOK_AGAIN: &str = "Look in Downloads again";
pub const LOOK_IN_FOLDER: &str = "Look in another folder…";
pub const NO_DOWNLOADS_FOLDER: &str =
    "No Downloads folder was found; choose the folder your browser saves to.";
pub const ALL_FILES_IN_PLACE: &str = "All files are in place.";
pub const FILE_IN_PLACE: &str = "In place";
pub const FILES_HELD: &str =
    "This profile is in use. Files that arrive now are put in place afterwards.";
pub const SHOW: &str = "Show";

pub fn pack_by(author: &str) -> String {
    format!("by {author}")
}

pub fn pack_for(minecraft: &str, loader: &str) -> String {
    format!("Minecraft {minecraft} · {loader}")
}

pub fn pack_downloads(files: usize, bytes: u64) -> String {
    format!(
        "{files} file(s) to download ({:.1} MiB)",
        bytes as f64 / 1_048_576.0
    )
}

pub fn pack_overrides(n: usize) -> String {
    format!("{n} file(s) copied from the pack itself")
}

pub fn optional_files(n: usize, names: &str) -> String {
    format!("{n} optional file(s): {names}")
}

pub fn left_out(what: &str, why: &str) -> String {
    format!("Not installed: {what} ({why})")
}

pub const LEFT_OUT_SERVER: &str = "only for servers";
pub const LEFT_OUT_CLIENT: &str = "only for the game";
pub const LEFT_OUT_OPTIONAL: &str = "optional, left out";
pub const LEFT_OUT_DISABLED: &str = "switched off by the pack's author";

pub fn blocked_files(n: usize) -> String {
    format!("{n} file(s) have to be downloaded by hand from CurseForge after the import.")
}

/// "123 files are not installed (only for servers)."
pub fn left_out_many(n: usize, why: &str) -> String {
    format!("{n} files are not installed ({why})")
}

pub fn blocked_files_add(n: usize) -> String {
    format!("{n} file(s) have to be downloaded by hand from CurseForge afterwards.")
}

/// `now` is what the profile or its server has, if it is less.
pub fn recommended_memory_add(mb: u32, now: Option<u32>, server: bool) -> String {
    let recommends = format!("The pack recommends {}.", memory_of(mb));
    match now {
        Some(now) if now < mb => format!(
            "{recommends} {} has {}; you can change that {}.",
            if server { "The server" } else { "This profile" },
            memory_size(now),
            if server {
                "on the Server tab"
            } else {
                "under Versions & Java"
            }
        ),
        _ => recommends,
    }
}

pub fn other_loader_version(pack: &str, own: &str) -> String {
    format!("The pack was made with {pack}; this profile uses {own}.")
}

pub fn already_there(titles: &[String]) -> String {
    let stays = if titles.len() == 1 { "stays" } else { "stay" };
    format!("Already there, and {stays}: {}", some_of(titles))
}

pub fn title_off(title: &str) -> String {
    format!("{title} (off)")
}

pub fn job_add_pack(pack: &str, place: &str) -> String {
    format!("Add {pack} to {place}")
}

pub fn server_of(profile: &str) -> String {
    format!("the server of {profile}")
}

pub fn pack_added(pack: &str, mods: usize) -> String {
    let what = if mods == 1 { "mod" } else { "mods" };
    format!("{pack} added with {mods} {what}.")
}

pub fn own_files_kept(paths: &[String]) -> String {
    format!("Your own files stay: {}", some_of(paths))
}

pub fn client_only_left_out(titles: &[String]) -> String {
    format!(
        "Left out, because they only run in the game: {}",
        some_of(titles)
    )
}

pub fn recommended_memory(mb: u32, gets: PackMemory) -> String {
    let recommends = format!("The pack recommends {}", memory_of(mb));
    match gets {
        PackMemory::Own { less: false, .. } => format!("{recommends}; the profile gets that."),
        PackMemory::Own { mb, less: true } => format!(
            "{recommends}. The profile gets {}, as this computer has no more to give.",
            memory_size(mb)
        ),
        PackMemory::Default { mb } => format!(
            "{recommends}; the default for all profiles, {}, is enough.",
            memory_size(mb)
        ),
    }
}

pub fn job_import(name: &str) -> String {
    format!("Import {name}")
}

pub fn imported_as(name: &str) -> String {
    format!("Imported as the profile {name}.")
}

pub fn missing_files(n: usize) -> String {
    format!("{n} file(s) of the modpack are still missing.")
}

pub fn watching(dirs: &str) -> String {
    format!("While Ferrite is open, it watches {dirs}")
}

pub fn unreadable_folder(dir: &str, why: &str) -> String {
    format!("{dir} cannot be read: {why}")
}

pub fn files_placed(files: &[String], left: usize) -> String {
    let what = match files {
        [one] => format!("{one} was put in place."),
        many => format!("{} files were put in place.", many.len()),
    };
    match left {
        0 => format!("{what} Nothing is missing any more."),
        n => format!("{what} {n} file(s) are still missing."),
    }
}

pub fn nothing_found(dirs: &str) -> String {
    format!("None of the missing files is in {dirs}")
}

pub fn occupied_file(path: &str) -> String {
    format!(
        "{path} was downloaded, but another file is in its place. “{LOOK_AGAIN}” replaces that one."
    )
}

pub fn failed_file(path: &str, why: &str) -> String {
    format!("{path} was downloaded, but could not be put in place: {why}")
}

pub fn mismatched_file(path: &str, found: &str) -> String {
    format!("{found} has the name of {path} but other contents; it was not used.")
}

// Sandbox tab
pub const SANDBOX_FILES: &str = "Files and other programs";
pub const KEEP_FILES: &str = "Keep my files and other programs from the game";
pub const FILES_KEPT_HELP: &str = "The game has its own folder and what it needs of the system. It cannot look into other programs or end them. This applies from the next start.";
pub const FILES_OPEN_HELP: &str =
    "The game can open and change everything that you can. This applies from the next start.";
pub const SANDBOX_UNAVAILABLE: &str =
    "This computer cannot do that, so the game does not start with this setting.";
pub const SANDBOX_NOT_PROTECTED: &str = "Not protected here:";
/// Said about something else than the network, while the game runs.
pub const SANDBOX_RUNNING_FILES: &str =
    "The game that runs now stays as it was started, until you start it again.";
pub const SANDBOX_FOLDERS: &str = "Folders";
pub const SANDBOX_FOLDERS_HELP: &str = "Folders of yours that the game may use all the same, such as one with schematics. This applies from the next start.";
pub const SANDBOX_FOLDER_ADD: &str = "Add folder";
pub const SANDBOX_FOLDER_PICK: &str = "Let the game use";
pub const SANDBOX_NETWORK: &str = "Network";
pub const NETWORK_ALLOWED: &str = "Allow all";
pub const NETWORK_RULES: &str = "Follow rules";
pub const NETWORK_BLOCKED: &str = "Block all";
pub const NETWORK_ALLOWED_HELP: &str = "The game connects directly. Its traffic does not pass through Ferrite, so nothing slows it down.";
pub const NETWORK_RULES_HELP: &str =
    "Every connection of the game is checked against the rules below, which adds a little delay.";
pub const NETWORK_BLOCKED_HELP: &str =
    "The game has no network. It cannot join servers, and skins do not load.";
pub const NETWORK_RULES_NEED_SETTING: &str = "\"Follow rules\" cannot be chosen until \"Network rules on Windows\" is turned on in Ferrite's settings.";
pub const NETWORK_BLOCKED_NEEDS_SETTING: &str = "While the game may open your files, \"Block all\" cannot be chosen until \"Network rules on Windows\" is turned on in Ferrite's settings.";
pub const NETWORK_RULES_NOT_MACOS: &str = "\"Follow rules\" cannot be chosen: on macOS, the network of a game can only be allowed or blocked as a whole.";
pub const NETWORK_RULES_NOT_THIS_LINUX: &str = "\"Follow rules\" cannot be chosen: this Linux system does not let Ferrite watch the connections of a game. It needs Linux 5.13 or later with Landlock and seccomp.";
pub const NETWORK_BLOCKED_NOT_HERE: &str = "\"Block all\" cannot be chosen: this system does not let Ferrite take the network from a game.";
pub const NETWORK_NOW: &str = "The game that runs now goes by this already.";
pub const NETWORK_NEW_CONNECTIONS: &str = "The game that runs now goes by this for new connections. What is connected already stays connected, also over UDP, until you start the game again.";
pub const NETWORK_STILL_WATCHED: &str = "The game that runs now can connect anywhere, but its connections still pass through Ferrite. Start it again to have nothing in between.";
pub const NETWORK_NEXT_START_ALLOWED: &str =
    "The network of the game that runs now stays allowed until you start it again.";
pub const NETWORK_NEXT_START_LIMITED: &str =
    "The network of the game that runs now stays limited until you start it again.";
/// With open files, about the network and about the access token.
pub const NETWORK_WEAK: &str = "The game can open your files, so a mod made for it can get around this: it can change Ferrite's settings, or have another program connect for it.";
pub const TOKEN_WEAK: &str = "The game can open your files, so a mod made for it may still read the account that is saved on this computer.";
pub const SANDBOX_NETWORK_HELP: &str = "The narrowest rule about an address counts. Changes apply right away, also while the game runs. Joining servers with the account and loading skins always works, unless a rule blocks it.";
pub const SANDBOX_OTHERS: &str = "Everything else";
pub const SANDBOX_EVERYTHING: &str = "Everything";
pub const SANDBOX_OTHERS_ALLOW_TIP: &str = "Allow what no rule is about";
pub const SANDBOX_OTHERS_BLOCK_TIP: &str = "Block what no rule is about";
pub const SANDBOX_SETTINGS: &str = "Settings";
pub const SANDBOX_LOG: &str = "Access log";
pub const SANDBOX_LOG_HELP: &str = "What the game tried to reach outside its own folder, the latest first. The last column is the setting for the next time (for folders, from the next start), and can be changed here.";
pub const SANDBOX_LOG_HELP_FILES: &str = "What the game tried to reach, the latest first. Of files, those outside its own folder that it says it could not open. The last column is the setting for the next time (for folders, from the next start), and can be changed here.";
pub const LOG_FILES_OPEN: &str =
    "The game may open all files, so nothing is written down about them.";
pub const LOG_NETWORK_ALLOWED: &str = "The whole network is allowed: the game connects directly, so nothing is written down about its connections.";
pub const LOG_NETWORK_ALLOWED_TOLD: &str = "The whole network is allowed, so there is nothing to decide here. To decide about single addresses, choose \"Follow rules\" in the settings.";
pub const LOG_NETWORK_BLOCKED: &str =
    "The whole network is blocked, so the game connects to nothing.";
pub const SANDBOX_COLUMN_RESULT: &str = "Last time";
pub const SANDBOX_COLUMN_FILE: &str = "File or folder";
pub const SANDBOX_COLUMN_ADDRESS: &str = "Address";
pub const SANDBOX_COLUMN_TIMES: &str = "Tries";
pub const SANDBOX_COLUMN_SETTING: &str = "Setting";
pub const SANDBOX_WAS_READ: &str = "read";
pub const SANDBOX_WAS_WRITTEN: &str = "written";
pub const SANDBOX_WAS_NOT_READ: &str = "read refused";
pub const SANDBOX_WAS_NOT_WRITTEN: &str = "write refused";
pub const SANDBOX_WAS_CONNECTED: &str = "connected";
pub const SANDBOX_WAS_NOT_CONNECTED: &str = "refused";
pub const SANDBOX_CANNOT_ALLOW: &str = "Cannot be allowed";
pub const SANDBOX_OWN_FILE: &str = "Needs a copy";
pub const SANDBOX_OWN_FILE_TIP: &str = "The game may use its own folder, but Windows keeps this file closed. If it came while the game ran, it opens with the next start. If it is also a file elsewhere (a hard link), replace it with a copy.";
pub const SANDBOX_RULE_PLACEHOLDER: &str = "example.com or https://example.com/path";
pub const SANDBOX_RULE_PLACEHOLDER_CLOSED: &str = "example.com or https://example.com";
pub const SANDBOX_KEEP_HTTPS_CLOSED: &str = "Never open encrypted connections";
pub const SANDBOX_HTTPS_OPENED_HELP: &str = "A rule about a path, such as https://example.com/api, needs a look into the encryption of that site. Ferrite does that on this computer, with a certificate that only this game trusts.";
pub const SANDBOX_HTTPS_CLOSED_HELP: &str = "The game gets no certificate of Ferrite's, and rules about a path of an https site are off. A game that is started like this needs a restart before such rules work again.";
pub const SANDBOX_RULE_NOT_SEEN: &str = "The path of an https site is not seen while encrypted connections are never opened. Allow or block the whole site, or write http:// for unencrypted connections only.";
pub const SANDBOX_ALLOW: &str = "Allow";
pub const SANDBOX_BLOCK: &str = "Block";
pub const SANDBOX_READ: &str = "Read";
pub const SANDBOX_WRITE: &str = "Write";
pub const SANDBOX_OTHER_RULES: &str = "Other rules about this";
pub const SANDBOX_OTHER_FOLDERS: &str = "Other folders";
pub const SANDBOX_TRIED_NOTHING: &str = "Nothing yet. It shows here while the game runs.";
pub const SANDBOX_CLEAR_LOG: &str = "Clear";
pub const ACCOUNT_TOKEN: &str = "Account";
pub const KEEP_TOKEN: &str = "Keep the access token from the game";
pub const TOKEN_KEPT_HELP: &str = "Mods cannot take the account along. While the game runs they can still join servers with it. Works from Minecraft 1.16 on.";
/// The same with open files, where [`TOKEN_WEAK`] follows.
pub const TOKEN_NOT_GIVEN_HELP: &str = "The game gets a stand-in for the token, with which it can still join servers while it runs. Works from Minecraft 1.16 on.";
pub const TOKEN_GIVEN_HELP: &str = "Every mod can read the token and use the account for about a day. Some mods that change your skin from inside the game need it.";

pub fn sandbox_folder_refused(path: &std::path::Path, why: &str) -> String {
    format!("{} cannot be given to the game: {why}.", path.display())
}

/// Rules that are there while the network is allowed or blocked.
pub fn sandbox_rules_kept(count: usize) -> String {
    let rules = match count {
        0 => "What happens with addresses is".to_owned(),
        1 => "1 rule is".to_owned(),
        n => format!("{n} rules are"),
    };
    format!("{rules} kept for when you choose \"Follow rules\" again.")
}

pub fn sandbox_older(count: usize) -> String {
    format!("and {count} older")
}

pub fn sandbox_let_read(folder: &std::path::Path) -> String {
    format!("Let the game read {}", folder.display())
}

pub fn sandbox_let_write(folder: &std::path::Path) -> String {
    format!("Let the game read and write {}", folder.display())
}

pub fn sandbox_no_longer(folder: &std::path::Path) -> String {
    format!("No longer let the game use {}", folder.display())
}

pub fn sandbox_allow_site(site: &str) -> String {
    format!("Allow {site}")
}

/// What becomes of the encrypted connections to `site`, of which a rule about
/// a path does not count.
pub fn sandbox_rule_off(site: &str, only_for_http: bool, allowed: bool) -> String {
    let rule = match only_for_http {
        true => "Counts for http only.",
        false => "Off, because the path is not seen.",
    };
    let whole = match allowed {
        true => "allowed",
        false => "blocked",
    };
    format!("{rule} All of {site} is {whole}.")
}

/// Allows a site that a rule about a path keeps blocked, which goes with it.
pub fn sandbox_allow_with_paths(site: &str) -> String {
    format!("Allow {site} and its blocked paths")
}

pub fn sandbox_block_site(site: &str) -> String {
    format!("Block {site}")
}

// Advanced tab
pub const OPENS_ON: &str = "Opens on";
pub const OPENS_ON_LAST: &str = "The tab I left";
pub const ON_PLAY: &str = "On play";
pub const LOG_ON_PLAY: &str = "Go to the Log tab";
pub const LOG_ON_PLAY_OFF_HELP: &str = "If the start fails, a notification says why.";
pub const SHOW_LOG_TAB: &str = "Show";
pub const GAME_FILES: &str = "Game files";
pub const VERIFY_FILES: &str = "Verify hashes at each launch";
pub const VERIFY_FILES_OFF_HELP: &str =
    "Damaged files of the right size are not noticed. \"Install now\" repairs them.";
pub const MODS_CHECK_HELP: &str = "Runs before each launch.";
pub const MODS_CHANGED_TITLE: &str = "The game changed its mods folder while it ran";
pub const MODS_CHANGED_HELP: &str = "A mod may be trying to stay after it is removed, or to spread. Ferrite kept a copy of the mods from before the game started.";
pub const MODS_CHANGED_CHANGED: &str = "Changed";
pub const MODS_CHANGED_ADDED: &str = "Added";
pub const MODS_CHANGED_REMOVED: &str = "Removed";
pub const PUT_MODS_BACK: &str = "Put the mods back";
pub const MODS_PUT_BACK: &str = "The mods are as they were before the game started.";

pub fn mods_changed_line(changes: &ferrite_launcher::ModChanges) -> String {
    let names: Vec<&str> = changes.names().collect();
    format!(
        "The game changed its mods folder while it ran: {}",
        names.join(", ")
    )
}

pub fn mods_not_watched(problem: &str) -> String {
    format!("The mods folder of the sandboxed game is not watched: {problem}")
}

pub fn mods_not_put_back(missing: &[String]) -> String {
    format!(
        "The copies of {} are gone, so they were not put back.",
        missing.join(", ")
    )
}
pub const MODS_CHECK: &str = "Mods check";
pub const MODS_CHECK_STRICT: &str = "Stop on errors";
pub const MODS_CHECK_WARN: &str = "Only warn";
pub const MODS_CHECK_OFF: &str = "Off";
pub const JVM_ARGS: &str = "JVM arguments";
pub const GAME_ARGS: &str = "Game arguments";
pub const ARGS_HELP: &str = "One argument per line.";
pub const LIBRARIES: &str = "Libraries";
pub const LIBRARIES_HELP: &str =
    "Replace, leave out or add libraries. This applies at the next launch.";
pub const LIBRARIES_NOT_INSTALLED: &str = "Install the profile to see the libraries it uses.";
pub const SHOW_LIBRARIES: &str = "Show libraries";
pub const HIDE_LIBRARIES: &str = "Hide libraries";
pub const LIBRARY_OVERRIDES: &str = "Library changes";
pub const NO_LIBRARY_OVERRIDES: &str = "No changes.";
pub const RESET: &str = "Reset";
pub const LIB_USE_VERSION: &str = "Use version";
pub const LIB_USE_JAR: &str = "Use a jar";
pub const LIB_LEAVE_OUT: &str = "Leave out";
pub const LIB_ADD: &str = "Add";
pub const LIB_KEY_PLACEHOLDER: &str = "group:artifact, e.g. org.lwjgl:lwjgl";
pub const LIB_ADD_PLACEHOLDER: &str = "group:artifact:version";
pub const LIB_VERSION_PLACEHOLDER: &str = "Version, e.g. 3.3.4";
pub const LIB_JAR_PLACEHOLDER: &str = "Full path of the .jar file";
pub const LIB_REPO_PLACEHOLDER: &str = "Maven repository URL (optional)";
pub const APPLY: &str = "Apply";
pub const CHANGED_BY_OVERRIDE: &str = "changed";

pub fn libraries_of(version: &str, n: usize) -> String {
    format!("{n} libraries of {version}")
}

// History tab
pub const HISTORY_SWITCH: &str = "Keep a git history of the game folder";
pub const HISTORY_HELP: &str = "Ferrite commits it before each launch and after the game exits.";
pub const HISTORY_OFF_KEPT: &str = "Turning it on again continues the same history.";
pub const REMOTE_URL: &str = "Remote";
pub const REMOTE_URL_PLACEHOLDER: &str = "URL of a git repository to push to";
pub const SET_REMOTE: &str = "Set remote";
pub const PUSH_AFTER_COMMIT: &str = "Push after each commit";
pub const COMMIT_MESSAGE_PLACEHOLDER: &str = "Commit message (optional)";
pub const COMMIT_NOW: &str = "Commit now";
pub const PUSH_NOW: &str = "Push now";
pub const NO_COMMITS: &str = "No commits yet.";
pub const NO_CHANGES: &str = "No changes since the last commit.";
pub const NO_REMOTE: &str = "No remote set.";
pub const NOTHING_TO_COMMIT: &str = "Nothing changed since the last commit.";
pub const HISTORY_HAS_SERVER: &str = "The server has a history of its own, in the Server tab.";
// The server's history, in the Server tab
pub const SERVER_HISTORY: &str = "Git history";
pub const SERVER_HISTORY_SWITCH: &str = "Keep a git history of the server folder";
pub const SERVER_HISTORY_HELP: &str = "Ferrite commits the world, settings, player lists and mods before the server starts and after it stops.";
pub const SERVER_FOLDER: &str = "Server folder";

pub fn commits_count(n: u64) -> String {
    match n {
        1 => "1 commit".into(),
        n => format!("{n} commits"),
    }
}

// The commits, and going back to one
pub const OLDER_COMMITS: &str = "Show older";
pub const GO_BACK_TO: &str = "Go back…";
pub const GO_BACK: &str = "Go back";
pub const GO_BACK_HELP: &str = "What you tick goes back to how it was then. How things are now is committed first, so you can return.";
pub const SERVER_MODS_STAY: &str =
    "The server's mods stay. Installing the server puts in the ones that the profile has.";
pub const NOTHING_TO_GO_BACK: &str = "Everything is already as it was then.";

fn part_name(part: &HistoryPart) -> String {
    match part {
        HistoryPart::Mods => "mods".into(),
        HistoryPart::Packs => "packs".into(),
        HistoryPart::Settings => "settings".into(),
        HistoryPart::World(folder) => format!("world “{folder}”"),
        HistoryPart::Other => "other files".into(),
        HistoryPart::Profile => "profile settings".into(),
    }
}

/// The second line of a commit: when, which, and what it changed.
pub fn commit_line(ago: &str, hash: &str, parts: &[(HistoryPart, usize)]) -> String {
    let names: Vec<String> = parts.iter().map(|(p, _)| part_name(p)).collect();
    let mut out = format!("{ago} · {hash}");
    if !names.is_empty() {
        out.push_str(" · ");
        out.push_str(&names.join(", "));
    }
    out
}

/// The heading of a part that a commit changed.
pub fn part_title(part: &PartChange) -> String {
    match (&part.part, &part.world) {
        (HistoryPart::Mods, _) => "Mods".into(),
        (HistoryPart::Packs, _) => "Resource packs and shaders".into(),
        (HistoryPart::Settings, _) => "Settings".into(),
        (_, Some(w)) => format!("World “{}”", w.name),
        (HistoryPart::Profile, _) => "Profile settings".into(),
        _ => "Other files".into(),
    }
}

fn item_line(i: &ItemChange) -> String {
    let name = &i.name;
    match (i.from.as_deref(), i.to.as_deref()) {
        (Some(""), Some("")) => format!("{name} changed"),
        (Some(from), Some(to)) => format!("{name} {from} → {to}"),
        (None, Some(to)) => format!("+ {name} {to}").trim_end().to_owned(),
        (Some(from), None) => format!("− {name} {from}").trim_end().to_owned(),
        (None, None) => name.clone(),
    }
}

/// The first `most` of `items`, and one line for the others.
fn item_lines(items: &[ItemChange], most: usize) -> Vec<Told<'_>> {
    let told = items.iter().take(most).map(|i| Told {
        text: item_line(i),
        about: Some(i),
    });
    let more = (items.len() > most).then(|| Told::from(and_more(items.len() - most)));
    told.chain(more).collect()
}

/// A line about what changed, and the one thing that it is about.
pub struct Told<'a> {
    pub text: String,
    pub about: Option<&'a ItemChange>,
}

impl From<String> for Told<'_> {
    fn from(text: String) -> Self {
        Self { text, about: None }
    }
}

impl From<&str> for Told<'_> {
    fn from(text: &str) -> Self {
        text.to_owned().into()
    }
}

/// What a commit changed in a part, at most `most` lines and one more.
pub fn part_lines(part: &PartChange, most: usize) -> Vec<Told<'_>> {
    match &part.world {
        Some(w) if !w.existed => vec!["New".into()],
        Some(w) if !w.exists => vec!["Deleted".into()],
        Some(_) => vec!["Changed".into()],
        None => item_lines(&part.items, most),
    }
}

/// The label of a part that can go back.
pub fn going_back_title(part: &PartChange, version: bool) -> String {
    match part.part {
        HistoryPart::Mods if version => "Mods and the Minecraft version".into(),
        HistoryPart::Other => "Other files, such as screenshots and maps".into(),
        _ => part_title(part),
    }
}

/// What going back does to a part.
pub fn going_back_lines(part: &PartChange, most: usize, now: u64) -> Vec<Told<'_>> {
    if !part.can_go() {
        return vec![
            "Cannot go back: .gitignore leaves files of this world out of the history.".into(),
        ];
    }
    let mut out = match &part.world {
        Some(w) if !w.existed => vec!["Comes back. It was deleted since.".into()],
        Some(w) => {
            let mut out = Vec::new();
            if let (Some(is), Some(was)) = (w.played_before, w.played_after) {
                out.push(if was > is {
                    // Forward again, after going back.
                    format!("Last played {}; then {}.", ago(is, now), ago(was, now)).into()
                } else {
                    format!(
                        "Last played {}; goes back to when that was {}.",
                        ago(is, now),
                        ago(was, now)
                    )
                    .into()
                });
            }
            out.push("What was played since stays only in the history.".into());
            out
        }
        None => item_lines(&part.items, most),
    };
    out.extend(
        part.left_out
            .iter()
            .take(most)
            .map(|f| file_left_out(f).into()),
    );
    out
}

pub fn file_left_out(file: &str) -> String {
    format!("{file} stays as it is, because .gitignore leaves it out of the history.")
}

pub fn worlds_made_since(worlds: &[String]) -> String {
    format!("Made since then, and stays: {}", worlds.join(", "))
}

pub fn worlds_at_risk(worlds: &[&str]) -> String {
    format!(
        "Played since then: {}. They may lose things or not open with older mods or an older Minecraft. Copy them first, or tick them above.",
        worlds.join(", ")
    )
}

pub fn job_go_back(profile: &str, kind: HistoryKind) -> String {
    match kind {
        HistoryKind::Game => format!("Going back with {profile}"),
        HistoryKind::Server => format!("Going back with the server of {profile}"),
    }
}

/// `before` is the commit that holds how it was.
pub fn went_back(before: &str) -> String {
    format!("Done. How it was before is in commit {before}.")
}

pub fn went_back_not_committed(problem: &str) -> String {
    format!("It is done, but could not be committed: {problem}")
}

pub fn changes_count(n: usize) -> String {
    match n {
        1 => "1 path changed since the last commit:".into(),
        n => format!("{n} paths changed since the last commit:"),
    }
}

pub fn committed(hash: &str) -> String {
    format!("Committed {hash}.")
}

pub fn pushed_to(remote: &str) -> String {
    format!("Pushed to {remote}.")
}

pub fn commit_by_hand(profile: &str) -> String {
    format!("Commit of {profile} by hand")
}

pub fn server_commit_by_hand(profile: &str) -> String {
    format!("Commit of the server of {profile} by hand")
}

// Mod lists (export and import)
pub const EXPORT_MOD_LIST: &str = "Export mod list";
pub const IMPORT_MOD_LIST: &str = "Import mod list";
pub const EXPORT_LIST_HELP: &str = "The list says where each mod is from. It holds no mod files.";
pub const LIST_FORMAT_MODRINTH: &str = "Modrinth (.mrpack)";
pub const LIST_FORMAT_CURSEFORGE: &str = "CurseForge (.zip)";
pub const LIST_FORMAT_MODRINTH_HELP: &str =
    "For the Modrinth App, Prism Launcher, ATLauncher and others.";
pub const LIST_FORMAT_CURSEFORGE_HELP: &str = "For the CurseForge app, Prism Launcher and others. Mods from elsewhere are looked up on CurseForge, which needs an API key.";
pub const SAVE_TO: &str = "Save to";
pub const SAVE_LIST: &str = "Save list";
pub const LIST_PATH_HELP: &str = "Type the path to save the list to.";
pub const IMPORT_LIST_HELP: &str =
    "A Modrinth .mrpack or CurseForge modpack zip. Mods already installed stay as they are.";
pub const LIST_FILE_PLACEHOLDER: &str = "Path to a .mrpack or .zip";
pub const LIST_FILE_HELP: &str = "Choose the file or type its path.";
pub const READ_LIST: &str = "Read";
pub const READING_LIST: &str = "Reading the list and looking up its mods…";
pub const ADD_LISTED_MODS: &str = "Add mods";

pub fn looking_up_mods(source: &str) -> String {
    format!("Looking up this profile's mods on {source}…")
}

pub fn list_counts(listed: usize, left_out: usize) -> String {
    let mods = match listed {
        1 => "1 mod".to_owned(),
        n => format!("{n} mods"),
    };
    match left_out {
        0 => format!("The list names {mods}."),
        n => format!("The list names {mods}; {n} left out."),
    }
}

pub fn list_left_out(title: &str, why: &str) -> String {
    format!("{title} is left out: {why}.")
}

pub fn list_saved(n: usize, path: &str) -> String {
    match n {
        1 => format!("Saved a list of 1 mod to {path}."),
        n => format!("Saved a list of {n} mods to {path}."),
    }
}

pub fn job_mod_list(profile: &str) -> String {
    format!("Mod list into {profile}")
}

pub fn list_for(format: &str, minecraft: &str, loader: &str) -> String {
    format!("{format} list for Minecraft {minecraft}, {loader}")
}

pub fn list_adds(n: usize) -> String {
    match n {
        0 => "Nothing to add.".to_owned(),
        1 => "Adds 1 mod:".to_owned(),
        n => format!("Adds {n} mods:"),
    }
}

pub fn list_direct(file: &str) -> String {
    format!("Add {file} (not on Modrinth; from the list's own address)")
}

pub fn list_file_present(file: &str) -> String {
    format!("{file} is already in the mods folder.")
}

pub fn list_other_version(title: &str, listed: &str, chosen: &str) -> String {
    format!("{title} {listed} does not fit this profile; {chosen} is installed instead.")
}

pub fn list_unavailable(title: &str) -> String {
    format!("{title} has no version for this profile; not added.")
}

pub fn list_manual(title: &str, file: &str) -> String {
    format!(
        "The author of {title} allows downloads only on CurseForge; download {file} there and put it into the mods folder."
    )
}

pub fn list_unknown(file: &str) -> String {
    format!(
        "{file} could not be found, and the list gives no address it may be downloaded from; not added."
    )
}

pub fn list_left_out_of_import(what: &str) -> String {
    format!("Left out: {what}.")
}

pub fn list_not_mods(n: usize) -> String {
    format!(
        "{n} file(s) of the list are not mods (resource packs, shaders, settings); import it as a modpack to get them."
    )
}

pub fn list_overrides(n: usize) -> String {
    format!("The list carries {n} file(s) of its own; they are not copied.")
}

// Skin and cape
pub const SKIN_AND_CAPE: &str = "Skin and cape";
pub const SKIN: &str = "Skin";
pub const CAPE: &str = "Cape";
pub const NO_CAPE: &str = "No cape";
pub const ARMS: &str = "Arms";
pub const ARMS_CLASSIC: &str = "Classic (4 px)";
pub const ARMS_SLIM: &str = "Slim (3 px)";
pub const SKIN_FILE_PLACEHOLDER: &str = "Skin file (PNG, 64 x 64 or 64 x 32)";
pub const SKIN_FILE_HELP: &str = "Choose a file, type its path, or drop it here.";
pub const USE_DEFAULT_SKIN: &str = "Use the default skin";
pub const OWN_SKIN: &str = "Your own skin";
pub const SAVE_CHANGES: &str = "Save changes";
pub const DISCARD: &str = "Discard";
pub const SAVING: &str = "Saving…";
pub const SKIN_SAVED: &str = "Skin and cape saved";
pub const FRONT: &str = "Front";
pub const BACK_SIDE: &str = "Back";
pub const OUTER_LAYER: &str = "Outer layer";
pub const DRAG_TO_TURN: &str = "Drag to turn";
pub const NO_PREVIEW: &str = "No picture to show";
pub const NO_CAPES_OWNED: &str = "This account owns no capes.";
pub const CAPE_PICTURE_MISSING: &str = "?";
pub const OFFLINE_LOOK_TITLE: &str = "Offline accounts keep the default skin";
pub const OFFLINE_LOOK_TEXT: &str = "Skins and capes are for Microsoft accounts. An offline player looks like one of the game's default characters.";
pub const OFFLINE_NO_TEXTURE: &str =
    "Install Minecraft 1.19.3 or newer to see this skin here; its picture comes from the game.";
pub const SKIN_TEST_SERVICES: &str = "Minecraft services are replaced by another address (settings or FERRITE_SERVICES_URL), so changes go to that server.";
pub const NEW_SKIN_FROM_FILE: &str = "New skin from a file";

pub fn skin_of(name: &str) -> String {
    format!("{SKIN_AND_CAPE} · {name}")
}

pub fn default_skin_named(name: &str) -> String {
    format!("Default skin ({name})")
}

pub fn offline_default_skin(player: &str, skin: &str, slim: bool) -> String {
    let arms = if slim { "slim arms" } else { "classic arms" };
    format!("The game gives {player} the default skin {skin} ({arms}), picked from the name.")
}

pub fn not_saved(parts: &[&str]) -> String {
    format!("Not saved yet: {}", parts.join(", "))
}

pub const CHANGE_NEW_SKIN: &str = "new skin";
pub const CHANGE_DEFAULT_SKIN: &str = "default skin";
pub const CHANGE_ARMS: &str = "arm width";
pub const CHANGE_CAPE: &str = "cape";

pub fn missing_pictures(list: &[String]) -> String {
    format!("Could not fetch {}.", list.join("; "))
}

pub const EVERY_LAUNCH: &str = "Every launch";
pub const KEEP_LOOK: &str = "Put this skin and cape back at every launch";
pub const KEEP_LOOK_HELP: &str = "If another launcher, the Minecraft website or another device changed them. What you save here becomes the one kept.";
pub const KEPT_LOOK_DIFFERS: &str =
    "Another skin or cape is set now. The kept one comes back at the next launch.";

pub fn look_put_back(skin: bool, cape: bool) -> String {
    let what = match (skin, cape) {
        (true, true) => "skin and cape",
        (true, false) => "skin",
        _ => "cape",
    };
    format!("Put back your kept {what} before starting")
}

pub fn play_time_not_recorded(problem: &str) -> String {
    format!("How long you played could not be recorded: {problem}")
}

pub fn look_not_put_back(problem: &str) -> String {
    format!("Your kept skin and cape were not put back: {problem}")
}

// Skin library
pub const SKIN_LIBRARY: &str = "Skin library";
pub const SKIN_LIBRARY_HELP: &str = "Skins you added, and those Ferrite saw on your accounts.";
pub const SKIN_LIBRARY_KEEP_HELP: &str =
    "The one you save here is also the one put back at every launch.";
pub const SKIN_LIBRARY_EMPTY: &str =
    "Nothing here yet. Add skin files; the skins this account uses come in by themselves.";
pub const ADD_SKIN_FILES: &str = "Add skin files…";
pub const ADD_TO_LIBRARY: &str = "Add to library";
pub const REMOVE_FROM_LIBRARY: &str = "Remove from library";
pub const SKIN_NAME_PLACEHOLDER: &str = "Name (press Enter to save it)";
pub const KEPT: &str = "Kept";
pub const ADDED: &str = "Added";
pub const ADDED_TO_LIBRARY: &str = "Added to the skin library";
pub const REMOVED_FROM_LIBRARY: &str = "Removed from the skin library. No account's skin changed.";

pub fn library_count(n: usize) -> String {
    if n == 1 {
        "1 skin".into()
    } else {
        format!("{n} skins")
    }
}

/// A library skin's name, or whose skin it was.
pub fn library_skin_name(name: Option<&str>, seen_on: Option<&str>) -> String {
    match (name, seen_on) {
        (Some(n), _) => n.to_owned(),
        (None, Some(player)) => format!("{player}'s skin"),
        (None, None) => "Unnamed skin".to_owned(),
    }
}

pub fn own_skin_named(name: &str) -> String {
    format!("{OWN_SKIN}: {name}")
}

pub fn from_library(name: &str) -> String {
    format!("From the library: {name}")
}

pub fn library_problem(problem: &str) -> String {
    format!("The skin library could not be updated: {problem}")
}

pub fn skins_added(n: usize) -> String {
    if n == 1 {
        "Added 1 skin to the library".into()
    } else {
        format!("Added {n} skins to the library")
    }
}

// Templates
pub const TEMPLATES: &str = "Templates";
pub const TEMPLATE: &str = "Template";
pub const NEW_TEMPLATE: &str = "New template";
pub const TEMPLATES_HELP: &str =
    "Mods, packs and settings to start new profiles from. Ferrite picks the versions that fit.";
pub const NO_TEMPLATES: &str = "No templates yet";
pub const NO_TEMPLATES_HELP: &str =
    "Save a profile as a template from its page, or start an empty one here.";
pub const DELETE_TEMPLATE: &str = "Delete template";
pub const SAVE_AS_TEMPLATE: &str = "Save as template";
pub const TEMPLATE_NAME: &str = "Name";
pub const TEMPLATE_NAME_PLACEHOLDER: &str = "Fabric with performance mods";
pub const TEMPLATE_DESCRIPTION_PLACEHOLDER: &str = "What it is for (optional)";
pub const DESCRIPTION: &str = "Description";
pub const START_FROM: &str = "Start from";
pub const START_EMPTY: &str = "Empty";
pub const START_PROFILE: &str = "A profile";
pub const PROFILE: &str = "Profile";
pub const EMPTY_TEMPLATE_HELP: &str = "Mods and packs are added after creating it.";
pub const CREATE_TEMPLATE: &str = "Create template";
pub const IN_TEMPLATE: &str = "In the template";
pub const TEMPLATE_GONE: &str = "This template no longer exists.";
pub const TEMPLATE_SAVED: &str = "Template saved";
pub const NO_MODS_WITHOUT_LOADER: &str = "Choose Fabric or NeoForge to add mods.";
pub const TEMPLATE_NO_MODS: &str = "No mods yet.";
pub const TEMPLATE_NO_RESOURCE_PACKS: &str = "No resource packs.";
pub const TEMPLATE_NO_SHADERS: &str = "No shader packs.";
pub const SHADER_PACKS: &str = "Shader packs";
pub const SWITCHED_ON: &str = "On";
pub const TAKE_OUT: &str = "Take out of the template";
pub const NEW_PROFILE_SETTINGS: &str = "Settings of new profiles";
pub const AS_A_NEW_PROFILE: &str = "Default";
/// What a template says of the parts of the sandbox.
pub const TEMPLATE_FILES: &str = "Your files";
pub const TEMPLATE_TOKEN: &str = "Access token";
pub const TEMPLATE_KEPT: &str = "Kept from the game";
pub const TEMPLATE_OPEN: &str = "Open";
pub const TEMPLATE_GIVEN: &str = "Given to the game";
pub const TEMPLATE_LOADER_HELP: &str =
    "New profiles get its newest stable version. Without a loader, the template holds no mods.";
pub const UNSAVED_CHANGES: &str = "There are changes that are not saved.";
pub const TEMPLATE_USE_HELP: &str = "Mods that these need are found for each new profile.";
pub const NO_TEMPLATE: &str = "No template";
pub const CHECKING_TEMPLATE: &str = "Looking for versions that fit…";
pub const NO_FITTING_VERSION_SHORT: &str = "no version for this Minecraft; left out";
pub const DOWNLOADING_TEMPLATE: &str = "Downloading mods and packs";

pub fn delete_template_question(name: &str) -> String {
    format!("Delete the template {name}? Profiles made from it stay as they are.")
}

pub fn skipped_templates(n: usize) -> String {
    format!("{n} template file(s) could not be read")
}

/// "The template gets Fabric · 3 mods · 1 resource pack."
pub fn template_gets(summary: &str) -> String {
    format!("The template gets: {summary}.")
}

pub fn dependencies_not_kept(titles: &[&str]) -> String {
    format!(
        "Left out because they were only installed for other mods (found again for each new profile): {}",
        titles.join(", ")
    )
}

pub fn switched_off_not_kept(names: &[String]) -> String {
    format!("Switched off, so not in the template: {}", names.join(", "))
}

pub fn hand_added_left_out(names: &[&str]) -> String {
    format!(
        "Added by hand, so not in the template (a template only names mods and packs from Modrinth or CurseForge): {}",
        names.join(", ")
    )
}

pub fn add_n_to_template(n: usize) -> String {
    match n {
        0 | 1 => "Add to template".into(),
        n => format!("Add {n} to template"),
    }
}

pub fn channel_allowed(channel: &str) -> String {
    format!("{channel} versions allowed")
}

pub fn loader_from_template(loader: &str) -> String {
    format!("{loader} (from the template)")
}

pub fn not_looked_up(why: &str) -> String {
    format!("could not be looked up: {why}")
}

pub fn item_kind(kind: &str) -> String {
    kind.to_owned()
}

/// "5 of 7 fit Minecraft 1.20.1."
pub fn template_fit_summary(fitting: usize, total: usize, minecraft: &str) -> String {
    match total {
        0 => format!(
            "The template has no mods or packs; the profile gets its loader and settings for Minecraft {minecraft}."
        ),
        _ if fitting == total => {
            format!("All {total} mods and packs have a version for Minecraft {minecraft}.")
        }
        _ => format!(
            "{fitting} of {total} mods and packs have a version for Minecraft {minecraft}; the others are left out."
        ),
    }
}

pub const TEMPLATE_DEPENDENCIES: &str = "Added because the mods need them:";

pub fn template_left_out(minecraft: &str, titles: &[&str]) -> String {
    format!(
        "No version for Minecraft {minecraft}, so left out: {}",
        titles.join(", ")
    )
}

pub fn job_template(profile: &str) -> String {
    format!("Mods and packs of {profile}")
}

pub fn template_installed(mods: usize, packs: usize) -> String {
    format!("{mods} mod(s) and {packs} pack(s) installed.")
}

// Server tab
pub const TAB_SERVER: &str = "Server";
pub const HINT_EULA: &str = "Agree to the EULA";
pub const SERVER_NONE_TITLE: &str = "No server yet";
pub const SERVER_NONE_TEXT: &str = "Runs this profile's Minecraft version, loader and the mods that work on a server, in a folder of its own.";
pub const CREATE_SERVER: &str = "Create server";
pub const START_SERVER: &str = "Start server";
pub const STOP_SERVER: &str = "Stop server";
pub const KILL_SERVER: &str = "End now";
pub const INSTALL_SERVER: &str = "Install";
pub const REINSTALL_SERVER: &str = "Install again";
pub const DELETE_SERVER: &str = "Delete server";
pub const OPEN_SERVER_FOLDER: &str = "Open server folder";
pub const SERVER_NOT_INSTALLED: &str = "Not installed yet; the first start installs it.";
pub const SERVER_EULA_AGREED: &str = "You agreed to the Minecraft EULA.";
pub const SERVER_EULA_NOT_AGREED: &str = "The server starts once you agree to the Minecraft EULA.";
pub const SERVER_CONSOLE_EMPTY: &str = "The server's console shows here once it runs.";
pub const SERVER_COMMAND_PLACEHOLDER: &str = "Type a command, e.g. list or say hello";
pub const SEND: &str = "Send";
pub const SERVER_SETTINGS: &str = "Settings";
pub const SERVER_PORT: &str = "Port";
pub const SERVER_MOTD: &str = "Message";
pub const SERVER_MAX_PLAYERS: &str = "Most players";
pub const SERVER_MEMORY_HELP: &str = "This comes on top of the game's memory.";
pub const SERVER_SETTINGS_HELP: &str = "Changes apply at the next start.";
pub const SAVE_SERVER_SETTINGS: &str = "Save";
pub const SERVER_SAVED: &str = "Server settings saved";
pub const SHARED_MODS: &str = "Mods from the profile";
pub const SHARED_MODS_HELP: &str = "Switch one off to leave it out of the server.";
pub const SERVER_OWN_MODS: &str = "Mods of the server alone";
pub const SERVER_OWN_MODS_HELP: &str = "Not in the profile.";
pub const SERVER_OWN_MODS_EMPTY: &str = "None yet. You can drop jar files here.";
pub const ADD_SERVER_MODS: &str = "Add mods";
pub const ADD_SERVER_MODS_TITLE: &str = "Add mods to the server";
pub const NO_LOADER_SERVER_MODS: &str = "A server without a mod loader has no mods.";
pub const WORKS_ON_SERVERS_SOURCE: &str = "Works on servers (says its source)";
pub const CLIENT_ONLY_SOURCE: &str = "Client only (says its source)";
pub const WORKS_ON_SERVERS_JAR: &str = "Works on servers (says its jar)";
pub const CLIENT_ONLY_JAR: &str = "Client only (says its jar)";
pub const SERVER_UNKNOWN: &str = "Nobody says whether it works on servers";
pub const DEPENDENCY_BADGE: &str = "dependency";
pub const EULA_TITLE: &str = "Minecraft EULA";
pub const EULA_TEXT: &str = "A Minecraft server only starts once its owner agrees to the Minecraft End User License Agreement. Read it, and agree only if you accept it. Ferrite records your agreement in the server's eula.txt.";
pub const READ_EULA: &str = "Read the EULA";
pub const AGREE_EULA: &str = "I have read the EULA and agree";
pub const DELETE_SERVER_TITLE: &str = "Delete the server?";
pub const DELETE_SERVER_CONFIRM: &str = "Delete server and world";
pub const LOOK_UP_FAILED: &str =
    "Modrinth could not be asked which mods work on servers, so the list goes by their jars.";

pub fn job_server(profile: &str) -> String {
    format!("Server of {profile}")
}

pub fn server_installed(label: &str) -> String {
    format!("Installed: Minecraft {label}")
}

pub fn server_outdated(label: &str) -> String {
    format!("Installed: Minecraft {label}. The profile changed; the next start installs it again.")
}

pub fn server_folder(path: &str) -> String {
    format!("Folder: {path}")
}

pub fn server_running(label: &str) -> String {
    format!("Running Minecraft {label}")
}

pub fn server_started(label: &str, pid: u32) -> String {
    format!("Started the server (Minecraft {label}, process {pid})")
}

pub fn server_exited(code: Option<i32>) -> String {
    match code {
        Some(0) => "The server stopped.".to_owned(),
        Some(c) => format!("The server exited with code {c}."),
        None => "The server was ended.".to_owned(),
    }
}

pub const SERVER_STOPPING: &str = "Stopping the server (saving the world)…";
pub const SERVER_KILLED: &str = "The server did not stop in time and was ended.";

pub fn server_mods_synced(copied: usize, removed: usize) -> String {
    format!("Mods: {copied} copied from the profile, {removed} taken out")
}

pub fn server_sync_conflict(file: &str) -> String {
    format!(
        "The server already has another file named {file}; the profile's copy was not put there."
    )
}

pub fn server_sync_missing(file: &str) -> String {
    format!("{file} is missing from the profile's mods folder.")
}

pub fn shared_count(on: usize, all: usize) -> String {
    format!("{on} of {all} on the server")
}

pub fn needs_left_out(titles: &str) -> String {
    format!("Needs {titles}, which the server leaves out")
}

pub fn delete_server_text(path: &str) -> String {
    format!(
        "This deletes the server's folder with its world, settings and mods: {path}. The profile, its game folder and any git history of the server stay."
    )
}

pub fn bad_server_port(text: &str) -> String {
    format!("Port: {text:?} is not a port (1 to 65535).")
}

pub fn bad_max_players(text: &str) -> String {
    format!("Most players: {text:?} is not a number.")
}

pub fn server_mods_check_stopped(summary: &str) -> String {
    format!("The server's mods check found {summary}; it was not started.")
}

// Which folder is a profile's game folder.
pub const FOLDER_MISSING: &str = "The game folder was not found";
pub const FOLDER_UNSURE: &str = "Which folder is the game folder?";
pub fn folder_missing_text(path: &str) -> String {
    format!(
        "It was {path}. It may have been moved to another place or deleted. The game does not start and no files change until you choose."
    )
}
pub fn folder_unsure_text(path: &str) -> String {
    format!(
        "More than one folder could be it. It was {path}. The game does not start and no files change until you choose."
    )
}
pub fn folder_holds(mods: usize, worlds: usize) -> String {
    let count = |n: usize, one: &str| match n {
        1 => format!("1 {one}"),
        n => format!("{n} {one}s"),
    };
    format!("{} · {}", count(worlds, "world"), count(mods, "mod"))
}
pub const FOLDER_USED_BEFORE: &str = "Used before";
pub const FOLDER_USE: &str = "Use this folder";
pub const FOLDER_OPEN: &str = "Open";
pub const FOLDER_EMPTY: &str = "Start with an empty folder";
pub const FOLDER_CHOOSE: &str = "Choose a folder";
pub const FOLDER_LOOK_AGAIN: &str = "Look again";
pub const FOLDER_ALL: &str = "Open the folder of all profiles";
pub const FOLDER_SIDEBAR: &str = "Choose its game folder";

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn large_numbers_have_commas() {
        assert_eq!(players(3, 20), "3/20");
        assert_eq!(players(48213, 1_000_000), "48,213/1,000,000");
        assert_eq!(players(-1234, 0), "-1,234/0");
    }

    fn part(part: HistoryPart, items: &[(&str, Option<&str>, Option<&str>)]) -> PartChange {
        PartChange {
            part,
            files: items.len(),
            items: items
                .iter()
                .map(|(name, from, to)| ItemChange {
                    name: (*name).into(),
                    icon_url: None,
                    from: from.map(str::to_owned),
                    to: to.map(str::to_owned),
                })
                .collect(),
            world: None,
            left_out: Vec::new(),
        }
    }

    #[test]
    fn what_a_commit_changed_in_words() {
        let parts = [
            (HistoryPart::Mods, 3),
            (HistoryPart::World("a b".into()), 1),
        ];
        assert_eq!(
            commit_line("1 day ago", "0123456789", &parts),
            "1 day ago · 0123456789 · mods, world “a b”"
        );
        assert_eq!(commit_line("just now", "0123", &[]), "just now · 0123");
        let mods = part(
            HistoryPart::Mods,
            &[
                ("Iris", Some("1.7"), None),
                ("Lithium", None, Some("0.1")),
                ("Sodium", Some("0.5"), Some("0.6")),
                ("by-hand.jar", Some(""), Some("")),
                ("new.jar", None, Some("")),
            ],
        );
        let all = [
            "− Iris 1.7",
            "+ Lithium 0.1",
            "Sodium 0.5 → 0.6",
            "by-hand.jar changed",
        ];
        let lines = |most| -> Vec<String> {
            let told = part_lines(&mods, most).into_iter();
            told.map(|l| l.text).collect()
        };
        assert_eq!(lines(5)[..4], all);
        assert_eq!(lines(5)[4], "+ new.jar");
        assert_eq!(lines(4)[4], "and 1 more");
        assert_eq!(part_lines(&mods, 4)[0].about.unwrap().name, "Iris");
    }

    #[test]
    fn a_world_that_goes_back_says_what_happens_to_it() {
        let world = |existed, before, after| PartChange {
            world: Some(ferrite_app::flows::history::WorldChange {
                name: "Base".into(),
                existed,
                exists: true,
                played_before: before,
                played_after: after,
            }),
            ..part(HistoryPart::World("Base".into()), &[])
        };
        let lines = |p: &PartChange| -> Vec<String> {
            let told = going_back_lines(p, 6, 7200 * 2).into_iter();
            told.map(|l| l.text).collect()
        };
        assert_eq!(
            lines(&world(true, Some(7200), Some(0)))[0],
            "Last played 2 hours ago; goes back to when that was 4 hours ago."
        );
        assert_eq!(
            lines(&world(true, Some(0), Some(7200)))[0],
            "Last played 4 hours ago; then 2 hours ago."
        );
        assert_eq!(lines(&world(true, None, None)).len(), 1);
        assert_eq!(
            lines(&world(false, None, Some(1))),
            ["Comes back. It was deleted since."]
        );
        let mut kept_in_part = world(true, None, None);
        kept_in_part
            .left_out
            .push("saves/Base/region/r.0.0.mca".into());
        assert!(lines(&kept_in_part)[0].starts_with("Cannot go back"));
    }

    #[test]
    fn ago_words() {
        assert_eq!(ago(100, 110), "just now");
        assert_eq!(ago(0, 60), "1 minute ago");
        assert_eq!(ago(0, 7200), "2 hours ago");
        assert_eq!(ago(0, 86400 * 3), "3 days ago");
        assert_eq!(ago(10, 5), "just now");
        assert_eq!(ago_short(0, 150), "2 min ago");
        assert_eq!(ago_short(0, 7200), "2 h ago");
        assert_eq!(ago_short(0, 86400), "1 day ago");
    }

    #[test]
    fn download_counts() {
        assert_eq!(downloads(999), "999 downloads");
        assert_eq!(downloads(1_500), "1.5k downloads");
        assert_eq!(downloads(2_300_000), "2.3M downloads");
    }
}
