//! `ferrite profile ...`: create, inspect, change, delete and launch profiles.

use std::path::PathBuf;

use anyhow::{Context, Result, bail};
use clap::{Args, Subcommand};
use ferrite_app::flows;
use ferrite_app::flows::play::PlayTarget;
use ferrite_app::flows::profile::{Note, SaveError, Saved};
use ferrite_launcher::access::{Entry, Log};
use ferrite_launcher::{
    Counts, Fit, FolderChoice, GameDir, HeapSource, JavaSetting, LaunchEvent, Launcher,
    LauncherConfig, ModCheck, ModLoader, NetworkAccess, NetworkRule, NetworkRules, NetworkSettings,
    PlayTime, Profile, ProfileEdit, ProfileIcon, ProfileTab, ProfilesError, QuickPlay, Resolution,
    SandboxChoice, SandboxSettings, SharedFolder, Site, VersionCheck, group_key, grouped_in,
    java_decides, most_that_fits,
};
use ferrite_net::download::CancelToken;
use serde::Serialize;

use crate::groups::GroupAction;
use crate::sandbox::SandboxArgs;
use crate::{prepare, progress, resolve_session, start};

#[derive(Subcommand)]
pub enum ProfileAction {
    /// List profiles (default) with how long each was played, group by
    /// group when there are groups. `*` marks the selected one.
    List {
        /// Only the profiles of this group.
        #[arg(long)]
        group: Option<String>,
        /// Print the profiles as JSON.
        #[arg(long)]
        json: bool,
    },
    /// Show all settings of a profile (default: the selected one).
    Show {
        profile: Option<String>,
        /// Print the profile as JSON.
        #[arg(long)]
        json: bool,
    },
    /// Create a profile.
    Create {
        /// Display name (the id is derived from it).
        name: String,
        /// Minecraft version, or `latest-release` / `latest-snapshot`.
        version: String,
        #[command(flatten)]
        settings: Box<SettingArgs>,
        /// Select the new profile.
        #[arg(long)]
        select: bool,
        /// Save even when the Minecraft, loader or Java version cannot
        /// be used as given (unknown version, loader that does not
        /// support it).
        #[arg(long)]
        force: bool,
        /// Start from this template: its loader, settings, and the
        /// versions of its mods and packs that fit VERSION (see
        /// `ferrite template`). Only --game-dir and --group of the settings
        /// apply.
        #[arg(long)]
        template: Option<String>,
        /// With --template: only show what the profile would get.
        #[arg(long, requires = "template")]
        dry_run: bool,
    },
    /// Change settings of a profile.
    Edit {
        profile: String,
        /// New display name (the id stays the same).
        #[arg(long)]
        name: Option<String>,
        /// Minecraft version, or `latest-release` / `latest-snapshot`.
        /// A pinned NeoForge version is unpinned (each NeoForge build is
        /// for one Minecraft version) unless --loader-version is given.
        #[arg(long)]
        version: Option<String>,
        #[command(flatten)]
        settings: Box<SettingArgs>,
        /// Save even when the Minecraft, loader or Java version cannot
        /// be used as given (unknown version, loader that does not
        /// support it).
        #[arg(long)]
        force: bool,
    },
    /// Copy a profile's settings into a new profile (game files are not copied).
    Copy { profile: String, new_name: String },
    /// Delete a profile.
    Delete {
        profile: String,
        /// Also delete the profile's own game directory (saves, mods,
        /// options) and its server (world included). Shared and custom
        /// game directories are never deleted.
        #[arg(long)]
        delete_game_dir: bool,
    },
    /// Show which folder is a profile's game directory (default: the
    /// selected profile). A folder that got another name is found by
    /// itself; --use and --new are for when that is not certain.
    Folder {
        profile: Option<String>,
        /// Use this folder: its name in `instances`, or the path of one
        /// that is elsewhere, which becomes a custom game directory.
        #[arg(long = "use", value_name = "FOLDER", conflicts_with = "new")]
        existing: Option<PathBuf>,
        /// Start with a new, empty folder. The others stay as they are.
        #[arg(long)]
        new: bool,
    },
    /// List what the sandboxed games of a profile tried to reach outside
    /// their own folder: files and network addresses, newest first (default:
    /// the selected profile). Linux only for now, apart from files that a
    /// game itself says it was refused.
    SandboxLog {
        profile: Option<String>,
        /// Only what was refused.
        #[arg(long)]
        refused: bool,
        /// Print the log as JSON.
        #[arg(long)]
        json: bool,
        /// Forget everything in the log.
        #[arg(long, conflicts_with_all = ["refused", "json"])]
        clear: bool,
    },
    /// Show or change what profiles without a setting of their own use.
    Defaults {
        /// Maximum heap in MiB, or `default` to let Java decide.
        #[arg(long, value_parser = parse_memory)]
        memory: Option<Reset<u32>>,
    },
    /// Make a profile the default for `ferrite profile launch`.
    Select { profile: String },
    /// Install (if needed) and start a profile (default: the selected one).
    Launch(Box<ProfileLaunchArgs>),
    /// Download and install everything a launch of the profile needs
    /// (game version, mod loader, libraries with the overrides applied,
    /// Java) without starting it, e.g. after changing versions.
    Install { profile: Option<String> },
    /// Change the libraries of the profile's version: another version of
    /// a library, a local jar instead, a library left out or added.
    Library {
        #[command(subcommand)]
        action: crate::libraries::LibraryAction,
    },
    /// Sort the profile list into groups.
    Group {
        #[command(subcommand)]
        action: Option<GroupAction>,
    },
    /// Put the profile list in an order of your own.
    Order {
        #[command(subcommand)]
        action: crate::order::OrderAction,
    },
    /// Keep the profile's game directory in git (commits before each
    /// launch and after the game exits, optional push).
    Git {
        #[command(subcommand)]
        action: crate::history::GitAction,
    },
}

/// Settings shared by `create` and `edit`. Every flag is optional; on
/// `edit`, only the flags given change anything.
#[derive(Args, Default)]
pub struct SettingArgs {
    /// Put the profile into this group (see `ferrite profile group`).
    #[arg(long, conflicts_with = "no_group")]
    group: Option<String>,
    /// Take the profile out of its group.
    #[arg(long)]
    no_group: bool,
    /// Icon in the desktop app: a symbol such as `pickaxe` (a wrong name
    /// lists them all), with `:` and a color if you like (`pickaxe:green`;
    /// `gray`, `brown`, `red`, `orange`, `yellow`, `green`, `teal`, `blue`,
    /// `purple` or `pink`), or `none` for the first letter of the name.
    /// Pictures, such as that of a mod, are chosen in the desktop app.
    #[arg(long, value_parser = parse_icon)]
    icon: Option<Reset<ProfileIcon>>,
    /// `fabric`, `neoforge` or `none`.
    #[arg(long, value_parser = parse_loader)]
    loader: Option<LoaderChoice>,
    /// Pin the loader version, or `latest` for the newest stable one.
    #[arg(long, value_parser = parse_latest)]
    loader_version: Option<Latest>,
    /// `instance` (own directory, the default), `shared`, or a path.
    #[arg(long, value_parser = parse_game_dir)]
    game_dir: Option<GameDir>,
    /// `auto` (what the Minecraft version asks for), a Java version such
    /// as `21`, or the path of a java executable.
    #[arg(long, value_parser = parse_java)]
    java: Option<JavaSetting>,
    /// Never download a Java runtime for this profile.
    #[arg(long, conflicts_with = "java_download")]
    no_java_download: bool,
    /// Allow downloading a Java runtime again.
    #[arg(long)]
    java_download: bool,
    /// Maximum heap in MiB, or `default`.
    #[arg(long, value_parser = parse_memory)]
    memory: Option<Reset<u32>>,
    /// Initial heap in MiB, or `default`.
    #[arg(long, value_parser = parse_memory)]
    min_memory: Option<Reset<u32>>,
    /// Window size as WIDTHxHEIGHT, or `default`.
    #[arg(long, value_parser = parse_resolution)]
    resolution: Option<Reset<Resolution>>,
    /// Extra JVM argument (repeatable; replaces the stored list).
    #[arg(long = "jvm-arg", allow_hyphen_values = true)]
    jvm_args: Vec<String>,
    /// Remove all extra JVM arguments.
    #[arg(long, conflicts_with = "jvm_args")]
    clear_jvm_args: bool,
    /// Extra game argument (repeatable; replaces the stored list).
    #[arg(long = "game-arg", allow_hyphen_values = true)]
    game_args: Vec<String>,
    /// Remove all extra game arguments.
    #[arg(long, conflicts_with = "game_args")]
    clear_game_args: bool,
    /// Stored account to play as, or `default` for the selected account.
    #[arg(long)]
    account: Option<String>,
    #[command(flatten)]
    sandbox: SandboxArgs,
    /// A folder of yours that a game without your files may read, such as one with
    /// schematics (repeatable, together with --sandbox-folder-rw; replaces
    /// the stored list).
    #[arg(long = "sandbox-folder", value_name = "PATH")]
    sandbox_folders: Vec<PathBuf>,
    /// A folder of yours that such a game may read and write.
    #[arg(long = "sandbox-folder-rw", value_name = "PATH")]
    sandbox_folders_rw: Vec<PathBuf>,
    /// Let such a game use no folder of yours besides its own.
    #[arg(long, conflicts_with_all = ["sandbox_folders", "sandbox_folders_rw"])]
    clear_sandbox_folders: bool,
    /// What a game whose network follows rules may connect to:
    /// [https://|http://|tcp://]HOST[:PORT][/PATH], where HOST is a name, an
    /// IP address, or *.NAME for every name below it (repeatable, together
    /// with --sandbox-block; replaces the stored rules). An allowed network
    /// follows rules from then on.
    #[arg(long = "sandbox-allow", value_name = "ADDRESS")]
    sandbox_allow: Vec<Site>,
    /// What it may not connect to, written the same way. Of the rules about
    /// an address the narrowest counts.
    #[arg(long = "sandbox-block", value_name = "ADDRESS")]
    sandbox_block: Vec<Site>,
    /// Remove the rules about single addresses.
    #[arg(long, conflicts_with_all = ["sandbox_allow", "sandbox_block"])]
    clear_sandbox_rules: bool,
    /// What happens with addresses that no rule is about: `allow` (default),
    /// or `block`, which leaves only the game's own services (joining
    /// servers, skins).
    #[arg(long, value_name = "ALLOW|BLOCK", value_parser = ["allow", "block"])]
    sandbox_others: Option<String>,
    /// Whether rules can be about a path of an https site: `on` (default),
    /// for which Ferrite opens the encryption of the sites with such a rule,
    /// with a certificate that the game gets to trust; or `off`, where the
    /// game gets no certificate and nothing is opened. Such rules are then
    /// kept without an effect, no new ones can be added, and a site of which
    /// only some paths are allowed is blocked as a whole.
    #[arg(long, value_name = "ON|OFF", value_parser = ["on", "off"])]
    sandbox_https_paths: Option<String>,
    /// Check the mods before each launch: `strict` (default; do not start
    /// when there are errors), `warn` (only report) or `off`.
    #[arg(long)]
    mod_check: Option<ModCheck>,
    /// Tab the desktop app shows each time the profile is opened: `log`,
    /// `mods`, `resource-packs`, `shaders`, `worlds`, `multiplayer`,
    /// `versions`, `advanced`, `history` or `server`; `last` (default) for
    /// the one that was left last.
    #[arg(long, value_parser = parse_open_tab)]
    open_tab: Option<Reset<ProfileTab>>,
    /// Stay on the tab in the desktop app when the game is started.
    #[arg(long, conflicts_with = "log_on_play")]
    no_log_on_play: bool,
    /// Go to the Log tab when the game is started in the desktop app
    /// (default).
    #[arg(long)]
    log_on_play: bool,
    /// Start the game without comparing the checksums of its files on the
    /// disk. Missing files and those of another size are still downloaded.
    #[arg(long, conflicts_with = "verify_files")]
    no_verify_files: bool,
    /// Compare the checksums of the game's files at each launch (default).
    #[arg(long)]
    verify_files: bool,
}

#[derive(Args)]
pub struct ProfileLaunchArgs {
    profile: Option<String>,
    /// Play offline under this name instead of the profile's account.
    /// Needs a signed-in Microsoft account that owns Minecraft.
    #[arg(long, conflicts_with = "account")]
    offline: Option<String>,
    /// Play as this stored account instead of the profile's account.
    #[arg(long)]
    account: Option<String>,
    /// Join this server when the game starts: its name, address or number
    /// in the profile's list (see `ferrite multiplayer list`), or another
    /// address. Works from Minecraft 1.6 on.
    #[arg(long, conflicts_with = "world")]
    server: Option<String>,
    /// Open this singleplayer world when the game starts: the name of its
    /// folder in `saves`, or its name in the game. Works from Minecraft
    /// 1.20 on.
    #[arg(long)]
    world: Option<String>,
    /// Start in demo mode.
    #[arg(long)]
    demo: bool,
    #[command(flatten)]
    sandbox: SandboxArgs,
    /// Do not check the mods before this launch.
    #[arg(long)]
    skip_mod_check: bool,
    /// Do not build the mods from projects that changed (see `ferrite mod
    /// project`); start with the jars that are there.
    #[arg(long)]
    no_build: bool,
    /// Print the command instead of starting the game.
    #[arg(long)]
    dry_run: bool,
    /// Do not forward the game's output.
    #[arg(long)]
    quiet: bool,
}

#[derive(Clone, Copy)]
enum LoaderChoice {
    None,
    Some(ModLoader),
}

#[derive(Clone)]
enum Latest {
    Latest,
    Version(String),
}

#[derive(Clone)]
pub enum Reset<T> {
    Default,
    Value(T),
}

impl<T> Reset<T> {
    fn into_option(self) -> Option<T> {
        match self {
            Reset::Default => None,
            Reset::Value(v) => Some(v),
        }
    }
}

fn parse_loader(s: &str) -> Result<LoaderChoice, String> {
    if s.eq_ignore_ascii_case("none") || s.eq_ignore_ascii_case("vanilla") {
        return Ok(LoaderChoice::None);
    }
    s.parse().map(LoaderChoice::Some)
}

fn parse_latest(s: &str) -> Result<Latest, String> {
    Ok(if s.eq_ignore_ascii_case("latest") {
        Latest::Latest
    } else {
        Latest::Version(s.to_owned())
    })
}

fn parse_game_dir(s: &str) -> Result<GameDir, String> {
    Ok(match s {
        "instance" => GameDir::Instance,
        "shared" => GameDir::Shared,
        path => GameDir::Custom {
            path: absolute(path)?,
        },
    })
}

pub(crate) fn parse_java(s: &str) -> Result<JavaSetting, String> {
    if s == "auto" {
        return Ok(JavaSetting::Auto);
    }
    // A Java version: `21`, `java21`, `java-21` or `1.8`.
    let digits = s
        .strip_prefix("java")
        .map(|r| r.trim_start_matches('-'))
        .unwrap_or(s);
    if !digits.is_empty() && digits.chars().all(|c| c.is_ascii_digit() || c == '.') {
        let major = ferrite_java::parse_major(digits)
            .filter(|_| !digits.contains('.') || digits.starts_with("1."))
            .ok_or_else(|| {
                format!("invalid Java version {s:?} (use the major version, e.g. 8, 17 or 21)")
            })?;
        return Ok(JavaSetting::Version { major });
    }
    // A bare command name (`java`) is looked up on PATH at launch time.
    let path = if s.contains(['/', '\\']) {
        absolute(s)?
    } else {
        PathBuf::from(s)
    };
    Ok(JavaSetting::Path { path })
}

fn absolute(path: &str) -> Result<PathBuf, String> {
    std::path::absolute(path).map_err(|e| format!("invalid path {path:?}: {e}"))
}

fn parse_memory(s: &str) -> Result<Reset<u32>, String> {
    if s == "default" {
        return Ok(Reset::Default);
    }
    s.parse()
        .map(Reset::Value)
        .map_err(|_| format!("invalid memory size {s:?} (MiB, e.g. 4096, or `default`)"))
}

fn parse_resolution(s: &str) -> Result<Reset<Resolution>, String> {
    if s == "default" {
        return Ok(Reset::Default);
    }
    s.parse().map(Reset::Value)
}

fn parse_icon(s: &str) -> Result<Reset<ProfileIcon>, String> {
    if s == "none" {
        return Ok(Reset::Default);
    }
    s.parse().map(Reset::Value)
}

fn parse_open_tab(s: &str) -> Result<Reset<ProfileTab>, String> {
    if s.eq_ignore_ascii_case("last") {
        return Ok(Reset::Default);
    }
    s.parse()
        .map(Reset::Value)
        .map_err(|e: String| format!("{e}, or last"))
}

impl SettingArgs {
    /// The rules for the network, if something about them was given. The rest
    /// stays as in `before`.
    fn sandbox_rules(&self, before: Option<&Profile>) -> Option<NetworkRules> {
        let is_list_given = self.clear_sandbox_rules
            || !self.sandbox_allow.is_empty()
            || !self.sandbox_block.is_empty();
        if !is_list_given && self.sandbox_others.is_none() && self.sandbox_https_paths.is_none() {
            return None;
        }
        let mut rules = before
            .map(|p| p.sandbox.network.rules.clone())
            .unwrap_or_default();
        if let Some(others) = &self.sandbox_others {
            rules.block_others = others == "block";
        }
        if let Some(paths) = &self.sandbox_https_paths {
            rules.keep_https_closed = paths == "off";
        }
        if is_list_given {
            rules.rules.clear();
            for (allow, sites) in [(true, &self.sandbox_allow), (false, &self.sandbox_block)] {
                for site in sites.iter().cloned() {
                    rules.set(NetworkRule { allow, site });
                }
            }
        }
        Some(rules)
    }

    /// The settings of the sandbox that were given. A rule is there to be
    /// followed, so with one an allowed network becomes one that follows them.
    fn sandbox(&self, before: Option<&Profile>) -> SandboxChoice {
        let new = ferrite_launcher::new_profile_sandbox();
        let before = before.map_or(&new, |p| &p.sandbox);
        let mut choice = self.sandbox.choice(before);
        let adds_rules = !self.sandbox_allow.is_empty()
            || !self.sandbox_block.is_empty()
            || self.sandbox_others.as_deref() == Some("block");
        if adds_rules
            && self.sandbox.network().is_none()
            && choice.network.unwrap_or(before.network.access) == NetworkAccess::Allowed
        {
            choice.network = Some(NetworkAccess::Rules);
        }
        choice
    }

    /// The folders given, each a full path, read-only ones first.
    fn sandbox_folders(&self) -> Option<Vec<SharedFolder>> {
        let full = |p: &PathBuf| std::path::absolute(p).unwrap_or_else(|_| p.clone());
        let folders: Vec<SharedFolder> = (self.sandbox_folders.iter())
            .map(|p| SharedFolder::read_only(full(p)))
            .chain(
                self.sandbox_folders_rw
                    .iter()
                    .map(|p| SharedFolder::writable(full(p))),
            )
            .collect();
        (self.clear_sandbox_folders || !folders.is_empty()).then_some(folders)
    }

    /// `before` is the profile that is changed, if there is one.
    fn edit(&self, before: Option<&Profile>) -> ProfileEdit {
        let list = |values: &Vec<String>, clear: bool| {
            (clear || !values.is_empty()).then(|| values.clone())
        };
        ProfileEdit {
            group: if self.no_group {
                Some(None)
            } else {
                self.group.clone().map(Some)
            },
            icon: self.icon.clone().map(Reset::into_option),
            loader: self.loader.map(|l| match l {
                LoaderChoice::None => None,
                LoaderChoice::Some(kind) => Some(kind),
            }),
            loader_version: self.loader_version.clone().map(|v| match v {
                Latest::Latest => None,
                Latest::Version(v) => Some(v),
            }),
            game_dir: self.game_dir.clone(),
            java: self.java.clone(),
            download_java: if self.no_java_download {
                Some(false)
            } else if self.java_download {
                Some(true)
            } else {
                None
            },
            max_memory_mb: self.memory.clone().map(Reset::into_option),
            min_memory_mb: self.min_memory.clone().map(Reset::into_option),
            resolution: self.resolution.clone().map(Reset::into_option),
            jvm_args: list(&self.jvm_args, self.clear_jvm_args),
            game_args: list(&self.game_args, self.clear_game_args),
            account: self.account.clone().map(|a| (a != "default").then_some(a)),
            sandbox: self.sandbox(before),
            sandbox_folders: self.sandbox_folders(),
            sandbox_rules: self.sandbox_rules(before),
            mod_check: self.mod_check,
            open_tab: self.open_tab.clone().map(Reset::into_option),
            log_on_play: if self.no_log_on_play {
                Some(false)
            } else if self.log_on_play {
                Some(true)
            } else {
                None
            },
            verify_files: if self.no_verify_files {
                Some(false)
            } else if self.verify_files {
                Some(true)
            } else {
                None
            },
            ..Default::default()
        }
    }
}

pub fn run(mut cfg: LauncherConfig, action: ProfileAction) -> Result<()> {
    let launcher = Launcher::new(cfg.clone());
    let store = launcher.profiles();
    match action {
        ProfileAction::List { json, group } => {
            let mut list = store.list()?;
            for (path, problem) in &list.problems {
                eprintln!("warning: skipped {}: {problem:#}", path.display());
            }
            if let Some(name) = &group {
                let key = group_key(name);
                list.profiles
                    .retain(|p| p.group.as_deref().is_some_and(|g| group_key(g) == key));
                if list.profiles.is_empty() {
                    return Err(ProfilesError::NoGroup(name.clone()))
                        .context("see `ferrite profile group`");
                }
            }
            for p in &list.profiles {
                if let Some(problem) = &p.folder.problem {
                    eprintln!(
                        "warning: {}; see `ferrite profile folder {}`",
                        problem.message(&p.name),
                        p.id
                    );
                }
            }
            if json {
                let list: Vec<_> = list.profiles.iter().map(ProfileJson::new).collect();
                println!("{}", serde_json::to_string_pretty(&list)?);
                return Ok(());
            }
            if list.profiles.is_empty() {
                println!("No profiles. Create one with `ferrite profile create <name> <version>`.");
            }
            let selected = store.selected()?;
            let print = |p: &Profile| {
                let mark = if selected.as_deref() == Some(p.id.as_str()) {
                    "*"
                } else {
                    " "
                };
                println!(
                    "{mark} {:<24} {:<16} {:<20} {:<12} {}",
                    p.name,
                    p.version,
                    p.loader_label(),
                    if p.play_time.is_some() {
                        p.play_time.to_string()
                    } else {
                        "-".to_owned()
                    },
                    p.id
                );
            };
            let grouped = grouped_in(&list.profiles, list.order.as_ref());
            grouped.ungrouped.iter().for_each(|p| print(p));
            for g in &grouped.groups {
                println!("{}:", g.name);
                g.profiles.iter().for_each(|p| print(p));
            }
        }
        ProfileAction::Show { profile, json } => {
            let p = store.resolve_read(profile.as_deref())?;
            if json {
                println!("{}", serde_json::to_string_pretty(&ProfileJson::new(&p))?);
            } else {
                show(&launcher, &p);
            }
        }
        ProfileAction::SandboxLog {
            profile,
            refused,
            json,
            clear,
        } => {
            let p = store.resolve_read(profile.as_deref())?;
            if clear {
                flows::access::clear(&launcher, &p.id, |_| true)?;
                println!("Cleared the sandbox log of profile {:?}", p.name);
                return Ok(());
            }
            let mut log = flows::access::log(&launcher, &p.id);
            log.entries.retain(|e| !refused || !e.allowed);
            if json {
                println!("{}", serde_json::to_string_pretty(&log)?);
            } else {
                print_sandbox_log(&log);
            }
        }
        ProfileAction::Defaults { memory } => {
            let defaults = match memory {
                Some(m) => store.set_default_memory(m.into_option())?,
                None => store.defaults()?,
            };
            show_defaults(&cfg, defaults.max_memory_mb, &store.list()?.profiles);
        }
        ProfileAction::Create {
            name,
            version,
            settings,
            select,
            force,
            template,
            dry_run,
        } => {
            if let Some(template) = template {
                let place = settings.edit(None);
                let others = ProfileEdit {
                    game_dir: None,
                    group: None,
                    ..place.clone()
                };
                if !others.is_empty() {
                    bail!(
                        "with --template only --game-dir and --group apply; change other settings afterwards with `ferrite profile edit`"
                    );
                }
                let made = crate::templates::create_profile(
                    &launcher, &template, &name, &version, &place, force, dry_run,
                )?;
                if let (Some(p), true) = (made, select) {
                    store.select(&p.id)?;
                }
                return Ok(());
            }
            warn_unknown_account(&launcher, settings.account.as_deref());
            let edit = settings.edit(None);
            let p = saved(flows::profile::create(
                &launcher, &name, &version, &edit, force,
            ))?
            .profile;
            if select {
                store.select(&p.id)?;
            }
            println!("Created profile {:?} (id {})", p.name, p.id);
        }
        ProfileAction::Edit {
            profile,
            name,
            version,
            settings,
            force,
        } => {
            let before = store.resolve_read(Some(&profile))?;
            let edit = ProfileEdit {
                name,
                version,
                ..settings.edit(Some(&before))
            };
            if edit.is_empty() {
                bail!("nothing to change; see `ferrite profile edit --help`");
            }
            warn_unknown_account(&launcher, settings.account.as_deref());
            let saved = saved(flows::profile::update(&launcher, &profile, &edit, force))?;
            println!("Updated profile {:?}", saved.profile.name);
            print_notes(&saved.profile, &saved.notes);
        }
        ProfileAction::Copy { profile, new_name } => {
            let p = store.duplicate(&profile, &new_name)?;
            println!("Created profile {:?} (id {})", p.name, p.id);
        }
        ProfileAction::Delete {
            profile,
            delete_game_dir,
        } => {
            let deleted = store.delete(&profile, delete_game_dir)?;
            println!("Deleted profile {:?}", deleted.profile.name);
            let dir = deleted.profile.game_dir_path(launcher.layout());
            if deleted.profile.folder.problem.is_some() {
                println!(
                    "No game files were deleted: it is not certain which folder is its game directory"
                );
            }
            match deleted.game_dir {
                Some(dir) => println!("Deleted its game directory {}", dir.display()),
                None if deleted.profile.game_dir.is_owned()
                    && deleted.profile.folder.problem.is_none()
                    && dir.exists() =>
                {
                    println!("Its game directory was kept: {}", dir.display())
                }
                None => {}
            }
            let repo = launcher.layout().profile_repo(&deleted.profile.id);
            match deleted.repo {
                Some(repo) => println!("Deleted its git history {}", repo.display()),
                None if repo.exists() => println!("Its git history was kept: {}", repo.display()),
                None => {}
            }
            let server = launcher.layout().server_dir(&deleted.profile.id);
            match deleted.server {
                Some(dir) => println!("Deleted its server {}", dir.display()),
                None if server.exists() => {
                    println!("Its server was kept: {}", server.display())
                }
                None => {}
            }
            let server_repo = launcher.layout().server_repo(&deleted.profile.id);
            match deleted.server_repo {
                Some(repo) => println!("Deleted its server's git history {}", repo.display()),
                None if server_repo.exists() => println!(
                    "Its server's git history was kept: {}",
                    server_repo.display()
                ),
                None => {}
            }
        }
        ProfileAction::Group { action } => {
            return crate::groups::run(&launcher, action.unwrap_or(GroupAction::List));
        }
        ProfileAction::Order { action } => return crate::order::run(&launcher, action),
        ProfileAction::Git { action } => return crate::history::run(&launcher, action),
        ProfileAction::Library { action } => return crate::libraries::run(&launcher, action),
        ProfileAction::Folder {
            profile,
            existing,
            new,
        } => {
            let mut p = store.resolve_read(profile.as_deref())?;
            let choice = match existing {
                Some(folder) => Some(FolderChoice::Existing(if p.game_dir.is_owned() {
                    // A path stays as it is when it is absolute.
                    launcher.layout().instances_dir().join(folder)
                } else {
                    std::path::absolute(folder)?
                })),
                None => new.then_some(FolderChoice::Empty),
            };
            if let Some(choice) = choice {
                p = store.use_folder(&p.id, &choice)?;
            }
            print_folder(&launcher, &p);
        }
        ProfileAction::Select { profile } => {
            let p = store.select(&profile)?;
            println!("Selected profile {:?}", p.name);
        }
        ProfileAction::Install { profile } => {
            let profile = store.resolve(profile.as_deref()).with_context(|| {
                if profile.is_none() {
                    "pass a profile name or run `ferrite profile select <name>`"
                } else {
                    "see `ferrite profile list`"
                }
            })?;
            cfg.apply_profile(&profile);
            // The setting is about launches; this is how to repair files.
            cfg.verify_files = true;
            let launcher = Launcher::new(cfg);
            let progress = progress::Printer::new();
            let prepared =
                launcher.prepare_profile(&profile, &CancelToken::new(), &|e: LaunchEvent| {
                    progress.launch(&e)
                })?;
            progress.finish();
            println!(
                "Installed {} for profile {:?}; it runs on Java {} ({})",
                prepared.installed.version.id,
                profile.name,
                prepared.java.version,
                prepared.java.executable.display()
            );
        }
        ProfileAction::Launch(args) => {
            let profile = store.resolve(args.profile.as_deref()).with_context(|| {
                if args.profile.is_none() {
                    "pass a profile name or run `ferrite profile select <name>`"
                } else {
                    "see `ferrite profile list`"
                }
            })?;
            cfg.apply_profile(&profile);
            args.sandbox.choice(&cfg.sandbox).apply(&mut cfg.sandbox);
            if args.skip_mod_check {
                cfg.mod_check = ModCheck::Off;
            }
            cfg.demo = args.demo;
            cfg.quick_play = match (&args.server, &args.world) {
                (Some(s), _) => Some(QuickPlay::Multiplayer(crate::multiplayer::to_join(
                    &Launcher::new(cfg.clone()),
                    &profile,
                    s,
                )?)),
                (_, Some(w)) => Some(QuickPlay::Singleplayer(crate::worlds::to_open(
                    &Launcher::new(cfg.clone()),
                    w,
                )?)),
                _ => None,
            };
            let launcher = Launcher::new(cfg);
            let account = args.account.as_deref().or(profile.account.as_deref());
            let session = resolve_session(&launcher, args.offline.as_deref(), account)?;

            eprintln!(
                "Profile {:?}: {} {}",
                profile.name,
                profile.version,
                profile.loader_label()
            );
            if !args.dry_run {
                crate::mod_projects::before_start(&launcher, &profile, args.no_build)?;
            }
            let prepared = prepare(&launcher, &PlayTarget::profile(&profile))?;
            crate::check::before_launch(
                &launcher,
                &prepared,
                launcher.config().mod_check,
                Some(&profile.id),
            )?;
            start(
                &launcher,
                &prepared,
                &session,
                Some(&profile.id),
                args.dry_run,
                args.quiet,
            )?;
        }
    }
    Ok(())
}

/// Print the version check of a profile that was saved, or of one that
/// was not (and why).
fn saved(result: Result<Saved, SaveError>) -> Result<Saved> {
    match result {
        Ok(saved) => {
            if let Some(check) = &saved.check {
                print_check(check);
            }
            Ok(saved)
        }
        Err(SaveError::VersionCheckFailed(check)) => {
            print_check(&check);
            bail!("nothing was saved; change the versions, or pass --force to save anyway")
        }
        Err(e) => Err(e.into()),
    }
}

/// Check the versions of a profile about to be saved. Fails (nothing is
/// saved) when they cannot work, unless `force`.
pub(crate) fn check_versions(
    launcher: &Launcher,
    p: &Profile,
    force: bool,
) -> Result<VersionCheck> {
    match flows::profile::check_versions(launcher, p, force) {
        Ok(check) => {
            print_check(&check);
            Ok(check)
        }
        Err(e) => saved(Err(e)).map(|s| s.check.unwrap_or_default()),
    }
}

fn print_check(check: &VersionCheck) {
    for w in &check.warnings {
        eprintln!("warning: {w}");
    }
    for e in &check.errors {
        // The launcher's text names no command; say where the list is.
        let hint = if e.starts_with("Minecraft ") && e.ends_with(" does not exist") {
            " (see `ferrite versions --all`)"
        } else {
            ""
        };
        eprintln!("error: {e}{hint}");
    }
}

/// What else changed for a profile whose Minecraft or loader version
/// changed, with the commands that act on it.
fn print_notes(p: &Profile, notes: &[Note]) {
    let id = &p.id;
    for note in notes {
        match note {
            Note::NeoForgeUnpinned {
                old_version,
                old_minecraft,
                new_minecraft,
                newest,
            } => {
                let newest = newest
                    .as_deref()
                    .map(|v| format!(" ({v})"))
                    .unwrap_or_default();
                println!(
                    "NeoForge {old_version} was made for Minecraft {old_minecraft}; the profile now uses the newest NeoForge for {new_minecraft}{newest}."
                );
            }
            Note::ModsForOtherVersions { count } => println!(
                "{count} mod(s) were added for another Minecraft version or loader: `ferrite mod update --profile {id}` gets versions for this one, `ferrite mod check --profile {id}` shows what no longer fits."
            ),
            Note::LibraryOverrides { count } => println!(
                "The profile has {count} library override(s); check them with `ferrite profile library list --profile {id}` once the new version is installed."
            ),
            Note::InstallAtNextLaunch => println!(
                "The new version is installed at the next launch, or now with `ferrite profile install {id}`."
            ),
        }
    }
}

/// Where the game directory of `p` is, or what it could be.
fn print_folder(launcher: &Launcher, p: &Profile) {
    let Some(problem) = &p.folder.problem else {
        println!("{}", p.game_dir_path(launcher.layout()).display());
        return;
    };
    println!("{}.", capitalized(&problem.message(&p.name)));
    for c in &problem.candidates {
        println!(
            "  {:<32} {} mod(s), {} world(s){}",
            format!("{:?}", c.name()),
            c.mods,
            c.worlds,
            if c.used_before {
                "; the one it used before"
            } else {
                ""
            }
        );
    }
    let id = &p.id;
    println!("Use one with `ferrite profile folder {id} --use <folder>`.");
    println!("Start with an empty one with `ferrite profile folder {id} --new`.");
}

fn capitalized(text: &str) -> String {
    let mut chars = text.chars();
    chars
        .next()
        .map(|first| first.to_uppercase().chain(chars).collect())
        .unwrap_or_default()
}

fn warn_unknown_account(launcher: &Launcher, account: Option<&str>) {
    let Some(account) = account.filter(|a| *a != "default") else {
        return;
    };
    if let Ok(accounts) = launcher.load_accounts() {
        if accounts.find(Some(account)).is_none() {
            eprintln!(
                "warning: no stored account {account:?} yet; add it before launching (see `ferrite accounts`)"
            );
        }
    }
}

/// `3 h in 2 games`, and what of it was in the launcher it was copied from.
fn play_time_text(time: &PlayTime) -> String {
    let here = match time.games {
        0 => None,
        1 => Some(format!("{} in 1 game", time.here())),
        n => Some(format!("{} in {n} games", time.here())),
    };
    let before = PlayTime::of_seconds(time.before);
    match (here, time.before) {
        (None, 0) => "none recorded".to_owned(),
        (None, _) => format!("{before}, all in the launcher it was copied from"),
        (Some(here), 0) => here,
        (Some(here), _) => {
            format!("{time}: {here}, and {before} in the launcher it was copied from")
        }
    }
}

/// A profile as JSON: its file, and how long it was played.
#[derive(Serialize)]
struct ProfileJson<'a> {
    #[serde(flatten)]
    profile: &'a Profile,
    play_time: PlayTime,
}

impl<'a> ProfileJson<'a> {
    fn new(profile: &'a Profile) -> Self {
        Self {
            profile,
            play_time: profile.play_time,
        }
    }
}

/// The memory of the profiles without an amount of their own, and who has
/// one.
fn show_defaults(cfg: &LauncherConfig, shared: Option<u32>, profiles: &[Profile]) {
    let computer = cfg.computer_memory_mb;
    let memory = match (shared, computer) {
        (Some(mb), _) => format!("{mb} MiB"),
        (None, Some(all)) => format!("Java decides, about {} MiB", java_decides(all)),
        (None, None) => "Java decides".to_owned(),
    };
    println!("Memory: {memory}");
    if let Some(all) = computer {
        println!("  this computer has {all} MiB");
        match shared.map(|mb| Fit::of(mb, all)) {
            Some(Fit::TooMuch) => println!(
                "  warning: with that much, the computer can run out of memory; {} MiB is the most that fits well",
                most_that_fits(all)
            ),
            Some(Fit::Tight) => println!("  that leaves little for the system and other programs"),
            Some(Fit::Fine) | None => {}
        }
    }
    for p in profiles {
        match (p.heap(shared).source, p.max_memory_mb) {
            (HeapSource::Profile, Some(mb)) => println!("  {} has its own: {mb} MiB", p.name),
            (HeapSource::Arguments, _) => println!("  {} sets it in its JVM args", p.name),
            _ => {}
        }
    }
}

fn show(launcher: &Launcher, p: &Profile) {
    let or_default = |v: Option<String>| v.unwrap_or_else(|| "default".to_owned());
    let game_dir = match &p.game_dir {
        GameDir::Instance => "own",
        GameDir::Shared => "shared",
        GameDir::Custom { .. } => "custom",
    };
    let java = p.java.label();
    let heap = p.heap(launcher.config().default_memory_mb);
    let rows = [
        ("Name", p.name.clone()),
        ("Id", p.id.clone()),
        (
            "Group",
            p.group.clone().unwrap_or_else(|| "none".to_owned()),
        ),
        (
            "Icon",
            p.icon
                .as_ref()
                .map_or_else(|| "none".to_owned(), ToString::to_string),
        ),
        ("Version", p.version.clone()),
        ("Loader", p.loader_label()),
        (
            "Game dir",
            format!(
                "{} ({game_dir}{})",
                p.game_dir_path(launcher.layout()).display(),
                if p.folder.problem.is_some() {
                    format!("; not certain, see `ferrite profile folder {}`", p.id)
                } else {
                    String::new()
                }
            ),
        ),
        (
            "Java",
            format!(
                "{java}{}",
                if p.download_java {
                    ""
                } else {
                    " (no downloads)"
                }
            ),
        ),
        (
            "Memory",
            format!(
                "max {}{}, min {}",
                or_default(heap.max_mb.map(|m| format!("{m} MiB"))),
                match heap.source {
                    HeapSource::Shared => " (the default for all profiles)",
                    HeapSource::Arguments => " (but see the JVM args)",
                    HeapSource::Profile | HeapSource::Java => "",
                },
                or_default(heap.min_mb.map(|m| format!("{m} MiB")))
            ),
        ),
        ("Window", or_default(p.resolution.map(|r| r.to_string()))),
        ("JVM args", p.jvm_args.join(" ")),
        ("Game args", p.game_args.join(" ")),
        ("Account", or_default(p.account.clone())),
        ("Files", sandbox_files(&p.sandbox)),
        ("Network", sandbox_network(&p.sandbox.network)),
        (
            "Token",
            match (p.sandbox.real_token, p.sandbox.files) {
                (true, _) => "given to the game",
                (false, true) => "kept from the game where possible",
                (false, false) => {
                    "not given to the game, but a mod may read it where the system keeps it"
                }
            }
            .to_owned(),
        ),
        (
            "Mod check",
            format!("{} ({})", p.mod_check, p.mod_check.description()),
        ),
        (
            "Opens on",
            match p.open_tab {
                None => "the tab left last (desktop app)".to_owned(),
                Some(tab) => format!("{tab} (desktop app)"),
            },
        ),
        (
            "On play",
            if p.log_on_play {
                "goes to the log (desktop app)".to_owned()
            } else {
                "stays on the tab (desktop app)".to_owned()
            },
        ),
        (
            "Game files",
            if p.verify_files {
                "checksums compared at each launch".to_owned()
            } else {
                "checksums not compared at a launch".to_owned()
            },
        ),
        (
            "Overrides",
            if p.dependency_overrides.is_empty() {
                "none".to_owned()
            } else {
                p.dependency_overrides
                    .iter()
                    .map(ToString::to_string)
                    .collect::<Vec<_>>()
                    .join(", ")
            },
        ),
        (
            "Libraries",
            if p.library_overrides.is_empty() {
                "as the version has them".to_owned()
            } else {
                p.library_overrides
                    .iter()
                    .map(ToString::to_string)
                    .collect::<Vec<_>>()
                    .join(", ")
            },
        ),
        (
            "Git",
            match &p.git {
                None => "off".to_owned(),
                Some(g) if g.push => format!("on, pushes to {}", g.remote),
                Some(_) => "on".to_owned(),
            },
        ),
        (
            "Last played",
            p.last_played
                .map(|t| format!("{t} (Unix time)"))
                .unwrap_or_else(|| "never".to_owned()),
        ),
        ("Play time", play_time_text(&p.play_time)),
    ];
    for (key, value) in rows {
        println!("{key:<12} {value}");
    }
}

fn print_sandbox_log(log: &Log) {
    let lists: [(&str, Vec<&Entry>); 2] = [
        ("Folders", log.files().collect()),
        ("Network", log.network().collect()),
    ];
    for (title, entries) in lists {
        println!("{title}:");
        if entries.is_empty() {
            println!("  nothing");
        }
        for e in entries {
            let result = if e.allowed { "allowed" } else { "refused" };
            println!("  {result}  {:>6}x  {}", e.times, e.target);
        }
    }
}

fn sandbox_network(network: &NetworkSettings) -> String {
    let rules = network_rules(&network.rules);
    let has_rules = network.rules != NetworkRules::default();
    match network.access {
        NetworkAccess::Rules => format!("follows the rules: {rules}"),
        // They are kept for when they are chosen again.
        access if has_rules => format!("{access} (rules not in use: {rules})"),
        access => access.to_string(),
    }
}

fn network_rules(rules: &NetworkRules) -> String {
    let others = match rules.block_others {
        true => "only the game's own services",
        false => "everything",
    };
    let one = |site: &Site| {
        let whole = match rules.allow_closed_https(site) {
            true => "allowed",
            false => "blocked",
        };
        match rules.counts(site) {
            Counts::Fully => site.to_string(),
            Counts::OnlyForHttp => format!("{site} (http only; https {whole} as a whole)"),
            Counts::Not => format!("{site} (off; site {whole} as a whole)"),
        }
    };
    let list = |allow| {
        let sites = rules.rules.iter().filter(|r| r.allow == allow);
        let sites: Vec<_> = sites.map(|r| one(&r.site)).collect();
        (!sites.is_empty()).then(|| sites.join(", "))
    };
    let mut text = others.to_owned();
    if let Some(allowed) = list(true) {
        text.push_str(&format!("; allowed: {allowed}"));
    }
    if let Some(blocked) = list(false) {
        text.push_str(&format!("; blocked: {blocked}"));
    }
    if rules.keep_https_closed {
        text.push_str("; https is never opened");
    }
    text
}

fn sandbox_files(sandbox: &SandboxSettings) -> String {
    let folders: Vec<String> = (sandbox.folders)
        .iter()
        .map(|f| {
            let how = if f.write { "read and write" } else { "read" };
            format!("{} ({how})", f.path.display())
        })
        .collect();
    let folders = folders.join(", ");
    match (sandbox.files, folders.is_empty()) {
        (true, true) => "only the game's own; other programs are kept from it too".to_owned(),
        (true, false) => {
            format!("only the game's own, and {folders}; other programs are kept from it too")
        }
        (false, true) => "all of yours".to_owned(),
        (false, false) => format!("all of yours (folders not in use: {folders})"),
    }
}
