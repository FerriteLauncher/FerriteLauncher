//! The application layer between `ferrite-launcher` and the front ends.
//!
//! Both the `ferrite` command and the desktop UI sit on top of this crate,
//! so the order of the steps of a launch, the handling of a refreshed
//! account, the version check before saving a profile and the device-code
//! sign-in behave the same in both. Nothing here prints or depends on a UI
//! toolkit: flows report through callbacks and return values, and each
//! front end words and shows them itself.
//!
//! - [`services`]: the shared launcher configuration, HTTP client and
//!   secret stores, and a [`Launcher`](ferrite_launcher::Launcher) per
//!   profile.
//! - [`settings`]: settings of the desktop app kept in
//!   `<root>/settings.json`, and the CurseForge API key in the keychain.
//! - [`jobs`]: long-running work on threads of its own, reporting events
//!   through a channel, with cancellation and per-key locks.
//! - [`progress`]: one progress value folded from the launcher's events.
//! - [`problems`]: an error as a title, causes and a hint a front end can
//!   turn into words or a button.
//! - [`log`]: the output of a game or a server, without a limit, and searching
//!   it.
//! - [`catalog`]: Minecraft and loader versions for pickers.
//! - [`downloads_folder`]: where browsers put downloads.
//! - [`flows`]: sign-in, account session, play, profile saving, mods, packs, modpack import
//!   and the git history.

pub mod catalog;
mod downloads_folder;
pub mod flows;
pub mod jobs;
pub mod log;
pub mod presence;
pub mod problems;
pub mod progress;
pub mod secrets;
pub mod services;
pub mod settings;

pub use downloads_folder::downloads_folder;
pub use jobs::{JobContext, JobHandle, JobId, KeyedLocks};
pub use log::{LogBuffer, LogStream};
pub use problems::{Hint, Problem};
pub use progress::JobProgress;
pub use secrets::{KeychainSecrets, MemorySecrets, SecretStore};
pub use services::Services;
pub use settings::{AppSettings, DiscordPresence, Mirrors, OnClose, ThemeSetting};
