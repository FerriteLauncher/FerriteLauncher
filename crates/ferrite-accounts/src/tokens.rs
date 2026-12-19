//! Where the secret part of a Microsoft account is kept.
//!
//! `accounts.json` holds only what is safe to show (name, UUID, expiry,
//! client id). The Minecraft access token and the Microsoft refresh token
//! go to a [`TokenStore`]: the operating system's keychain ([`Keychain`])
//! in the launcher, or [`MemoryStore`] in tests.

use std::collections::HashMap;
use std::sync::Mutex;

/// The secrets of one Microsoft account.
#[derive(Clone, PartialEq, Eq)]
pub struct Tokens {
    /// Minecraft services access token (a bearer token, about a day long).
    pub access_token: String,
    /// Microsoft refresh token, used to get a new access token.
    pub refresh_token: Option<String>,
}

impl std::fmt::Debug for Tokens {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Tokens")
            .field("access_token", &"<redacted>")
            .field(
                "refresh_token",
                &self.refresh_token.as_ref().map(|_| "<redacted>"),
            )
            .finish()
    }
}

#[derive(Debug, thiserror::Error)]
pub enum TokenStoreError {
    #[error(
        "the system keychain is not available ({0}); Microsoft accounts need it to store their tokens"
    )]
    Unavailable(String),
    #[error("keychain entry {entry:?}: {message}")]
    Entry { entry: String, message: String },
}

/// Storage for account secrets, keyed by account id.
pub trait TokenStore: Send + Sync {
    fn load(&self, account_id: &str) -> Result<Option<Tokens>, TokenStoreError>;
    fn save(&self, account_id: &str, tokens: &Tokens) -> Result<(), TokenStoreError>;
    /// Remove the account's secrets. Removing missing ones is not an error.
    fn delete(&self, account_id: &str) -> Result<(), TokenStoreError>;
    /// Fail early when secrets cannot be stored, for example before a
    /// sign-in starts.
    fn check(&self) -> Result<(), TokenStoreError> {
        Ok(())
    }
}

/// Service name of the keychain entries.
pub const KEYCHAIN_SERVICE: &str = "ferrite";

const ACCESS: &str = "access-token";
const REFRESH: &str = "refresh-token";

/// Name of a keychain entry: `<account id>/<access-token|refresh-token>`.
pub fn entry_name(account_id: &str, kind: &str) -> String {
    format!("{account_id}/{kind}")
}

/// The operating system's credential store: the login keychain on macOS,
/// Credential Manager on Windows, the Secret Service (GNOME Keyring,
/// KWallet) over D-Bus on Linux and BSD.
///
/// Each account uses two entries, so each value stays below the 2560-byte
/// limit of a Windows credential.
#[derive(Debug, Clone)]
pub struct Keychain {
    service: String,
}

impl Default for Keychain {
    fn default() -> Self {
        Self::new(KEYCHAIN_SERVICE)
    }
}

impl Keychain {
    pub fn new(service: impl Into<String>) -> Self {
        Self {
            service: service.into(),
        }
    }

    fn entry(&self, name: &str) -> Result<keyring::Entry, TokenStoreError> {
        keyring::Entry::new(&self.service, name).map_err(|e| self.error(name, e))
    }

    fn error(&self, name: &str, e: keyring::Error) -> TokenStoreError {
        match e {
            keyring::Error::NoStorageAccess(inner) | keyring::Error::PlatformFailure(inner) => {
                TokenStoreError::Unavailable(inner.to_string())
            }
            other => TokenStoreError::Entry {
                entry: format!("{}: {name}", self.service),
                message: other.to_string(),
            },
        }
    }

    /// Read the secret stored under `name` (for this keychain's service),
    /// `None` when there is none. Used for secrets other than account
    /// tokens, such as API keys.
    pub fn get(&self, name: &str) -> Result<Option<String>, TokenStoreError> {
        match self.entry(name)?.get_secret() {
            Ok(bytes) => String::from_utf8(bytes)
                .map(Some)
                .map_err(|_| TokenStoreError::Entry {
                    entry: format!("{}: {name}", self.service),
                    message: "not UTF-8".into(),
                }),
            Err(keyring::Error::NoEntry) => Ok(None),
            Err(e) => Err(self.error(name, e)),
        }
    }

    /// Store `value` under `name`, replacing what was there.
    pub fn set(&self, name: &str, value: &str) -> Result<(), TokenStoreError> {
        self.entry(name)?
            .set_secret(value.as_bytes())
            .map_err(|e| self.error(name, e))
    }

    /// Remove the secret under `name`. Removing a missing one is not an
    /// error.
    pub fn remove(&self, name: &str) -> Result<(), TokenStoreError> {
        match self.entry(name)?.delete_credential() {
            Ok(()) | Err(keyring::Error::NoEntry) => Ok(()),
            Err(e) => Err(self.error(name, e)),
        }
    }
}

impl TokenStore for Keychain {
    fn load(&self, account_id: &str) -> Result<Option<Tokens>, TokenStoreError> {
        let Some(access_token) = self.get(&entry_name(account_id, ACCESS))? else {
            return Ok(None);
        };
        let refresh_token = self.get(&entry_name(account_id, REFRESH))?;
        Ok(Some(Tokens {
            access_token,
            refresh_token,
        }))
    }

    fn save(&self, account_id: &str, tokens: &Tokens) -> Result<(), TokenStoreError> {
        // Refresh token first: an access token without it would look
        // complete but could not be renewed.
        let refresh = entry_name(account_id, REFRESH);
        match &tokens.refresh_token {
            Some(token) => self.set(&refresh, token)?,
            None => self.remove(&refresh)?,
        }
        self.set(&entry_name(account_id, ACCESS), &tokens.access_token)
    }

    fn delete(&self, account_id: &str) -> Result<(), TokenStoreError> {
        let access = self.remove(&entry_name(account_id, ACCESS));
        let refresh = self.remove(&entry_name(account_id, REFRESH));
        access.and(refresh)
    }

    fn check(&self) -> Result<(), TokenStoreError> {
        let name = "check";
        self.set(name, "ok")?;
        let read = self.get(name)?;
        self.remove(name)?;
        match read.as_deref() {
            Some("ok") => Ok(()),
            _ => Err(TokenStoreError::Unavailable(
                "a test entry could not be read back".into(),
            )),
        }
    }
}

/// Secrets kept in memory only, for tests and for programs that must not
/// touch the keychain.
#[derive(Debug, Default)]
pub struct MemoryStore {
    tokens: Mutex<HashMap<String, Tokens>>,
}

impl MemoryStore {
    pub fn new() -> Self {
        Self::default()
    }

    /// Ids of the accounts with stored secrets, sorted.
    pub fn ids(&self) -> Vec<String> {
        let mut ids: Vec<String> = self.tokens.lock().unwrap().keys().cloned().collect();
        ids.sort();
        ids
    }
}

impl TokenStore for MemoryStore {
    fn load(&self, account_id: &str) -> Result<Option<Tokens>, TokenStoreError> {
        Ok(self.tokens.lock().unwrap().get(account_id).cloned())
    }

    fn save(&self, account_id: &str, tokens: &Tokens) -> Result<(), TokenStoreError> {
        self.tokens
            .lock()
            .unwrap()
            .insert(account_id.to_owned(), tokens.clone());
        Ok(())
    }

    fn delete(&self, account_id: &str) -> Result<(), TokenStoreError> {
        self.tokens.lock().unwrap().remove(account_id);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tokens(refresh: Option<&str>) -> Tokens {
        Tokens {
            access_token: "secret-access".into(),
            refresh_token: refresh.map(Into::into),
        }
    }

    #[test]
    fn debug_hides_secrets() {
        let s = format!("{:?}", tokens(Some("secret-refresh")));
        assert!(!s.contains("secret"), "{s}");
    }

    #[test]
    fn memory_store_round_trip() {
        let store = MemoryStore::new();
        assert_eq!(store.load("u1").unwrap(), None);
        store.save("u1", &tokens(Some("r"))).unwrap();
        assert_eq!(store.load("u1").unwrap(), Some(tokens(Some("r"))));
        store.save("u1", &tokens(None)).unwrap();
        assert_eq!(store.load("u1").unwrap(), Some(tokens(None)));
        store.delete("u1").unwrap();
        store.delete("u1").unwrap();
        assert!(store.ids().is_empty());
    }

    #[test]
    fn entry_names() {
        assert_eq!(entry_name("abc", ACCESS), "abc/access-token");
        assert_eq!(entry_name("abc", REFRESH), "abc/refresh-token");
    }

    /// Uses the real keychain; run with `--ignored` on a desktop session.
    #[test]
    #[ignore = "needs a system keychain"]
    fn keychain_round_trip() {
        let store = Keychain::new("ferrite-test");
        store.check().unwrap();
        store.save("test-account", &tokens(Some("r"))).unwrap();
        assert_eq!(store.load("test-account").unwrap(), Some(tokens(Some("r"))));
        store.delete("test-account").unwrap();
        assert_eq!(store.load("test-account").unwrap(), None);
    }
}
