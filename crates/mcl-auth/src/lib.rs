//! Player sessions.
//!
//! * [`offline`] builds a session for offline play, with the same UUID
//!   scheme the game server uses for offline players.
//! * [`microsoft`] implements the Microsoft account sign-in chain
//!   (OAuth device code -> Xbox Live -> XSTS -> Minecraft services).

pub mod microsoft;
pub mod offline;

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum UserType {
    /// Microsoft account.
    Msa,
    /// Offline play.
    Legacy,
}

impl UserType {
    pub fn as_str(self) -> &'static str {
        match self {
            UserType::Msa => "msa",
            UserType::Legacy => "legacy",
        }
    }
}

/// Everything the game needs to know about the player.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Session {
    pub name: String,
    /// UUID without dashes.
    pub uuid: String,
    pub access_token: String,
    pub user_type: UserType,
    #[serde(default)]
    pub xuid: Option<String>,
    /// Unix time (seconds) when `access_token` expires, if known.
    #[serde(default)]
    pub expires_at: Option<u64>,
}

impl Session {
    pub fn is_expired(&self, now_unix: u64) -> bool {
        // Treat tokens as expired a minute early.
        self.expires_at.is_some_and(|t| now_unix + 60 >= t)
    }
}

pub fn now_unix() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

pub use microsoft::{AuthError, DeviceCode, MicrosoftAuth, MicrosoftLogin};
pub use offline::{OfflineError, offline, offline_uuid};
