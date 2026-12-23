//! Stores accounts in a JSON file so the player signs in once.
//!
//! The file holds only what is safe to show: names, UUIDs, token expiry
//! and client ids. The tokens of Microsoft accounts are kept by a
//! [`TokenStore`], normally the operating system's keychain. The file is
//! still written with owner-only permissions on Unix.
//!
//! Signing in, and what a session holds, is in [`auth`].

use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use crate::auth::microsoft::SERVICES_URL;
use crate::auth::{Session, UserType};
use serde::{Deserialize, Serialize};

pub mod auth;
pub mod tokens;

pub use tokens::{Keychain, MemoryStore, TokenStore, TokenStoreError, Tokens};

#[derive(Debug, thiserror::Error)]
pub enum AccountsError {
    #[error("I/O error on {path}")]
    Io {
        path: PathBuf,
        #[source]
        source: io::Error,
    },
    #[error("account file {path} is corrupt")]
    Corrupt {
        path: PathBuf,
        #[source]
        source: serde_json::Error,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "lowercase")]
pub enum Account {
    Offline {
        name: String,
    },
    Microsoft {
        /// The public part of the last session. Its tokens are in the
        /// [`TokenStore`] under [`Account::id`].
        session: MicrosoftProfile,
        /// Application id the refresh token belongs to.
        client_id: String,
        /// Address of the Minecraft services that confirmed, at the last
        /// sign-in or refresh, that the account owns the game. `None`
        /// when they said it does not, or when an earlier version wrote
        /// the entry.
        #[serde(default)]
        ownership_service: Option<String>,
    },
}

/// A Microsoft account's session without its access token.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MicrosoftProfile {
    pub name: String,
    /// UUID without dashes.
    pub uuid: String,
    #[serde(default)]
    pub xuid: Option<String>,
    /// Unix time (seconds) when the stored access token expires, if known.
    #[serde(default)]
    pub expires_at: Option<u64>,
}

impl MicrosoftProfile {
    /// The public part of `session`.
    pub fn of(session: &Session) -> Self {
        Self {
            name: session.name.clone(),
            uuid: session.uuid.clone(),
            xuid: session.xuid.clone(),
            expires_at: session.expires_at,
        }
    }

    /// The full session, with `access_token` from the token store.
    pub fn session(&self, access_token: String) -> Session {
        Session {
            name: self.name.clone(),
            uuid: self.uuid.clone(),
            access_token,
            user_type: UserType::Msa,
            xuid: self.xuid.clone(),
            expires_at: self.expires_at,
        }
    }

    pub fn is_expired(&self, now_unix: u64) -> bool {
        self.session(String::new()).is_expired(now_unix)
    }
}

impl Account {
    pub fn name(&self) -> &str {
        match self {
            Account::Offline { name } => name,
            Account::Microsoft { session, .. } => &session.name,
        }
    }

    /// Stable id: the UUID for Microsoft accounts, the name for offline ones.
    pub fn id(&self) -> String {
        match self {
            Account::Offline { name } => format!("offline:{name}"),
            Account::Microsoft { session, .. } => session.uuid.clone(),
        }
    }

    /// Whether Minecraft services confirmed that this account owns the
    /// game. Only the real services count, not a replacement address.
    pub fn owns_minecraft(&self) -> bool {
        match self {
            Account::Offline { .. } => false,
            Account::Microsoft {
                ownership_service, ..
            } => ownership_service.as_deref() == Some(SERVICES_URL),
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Accounts {
    #[serde(default)]
    pub accounts: Vec<Account>,
    /// Id of the account used when none is specified.
    #[serde(default)]
    pub selected: Option<String>,
    /// The file still holds tokens written by an earlier version, which
    /// kept them there. They are not used and disappear with the next save.
    #[serde(skip)]
    pub plaintext_tokens: bool,
}

impl Accounts {
    pub fn load(path: &Path) -> Result<Self, AccountsError> {
        match fs::read(path) {
            Ok(bytes) => {
                let corrupt = |source| AccountsError::Corrupt {
                    path: path.to_path_buf(),
                    source,
                };
                let value: serde_json::Value = serde_json::from_slice(&bytes).map_err(corrupt)?;
                let plaintext_tokens = has_tokens(&value);
                let mut accounts: Self = serde_json::from_value(value).map_err(corrupt)?;
                accounts.plaintext_tokens = plaintext_tokens;
                Ok(accounts)
            }
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(Self::default()),
            Err(source) => Err(AccountsError::Io {
                path: path.to_path_buf(),
                source,
            }),
        }
    }

    pub fn save(&self, path: &Path) -> Result<(), AccountsError> {
        let io_err = |source| AccountsError::Io {
            path: path.to_path_buf(),
            source,
        };
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).map_err(io_err)?;
        }
        let tmp = path.with_extension("json.ferrite-part");
        let bytes = serde_json::to_vec_pretty(self).expect("serializable");
        write_private(&tmp, &bytes).map_err(io_err)?;
        fs::rename(&tmp, path).map_err(io_err)
    }

    /// Add or replace an account (matched by id) and select it.
    pub fn upsert(&mut self, account: Account) {
        let id = account.id();
        self.accounts.retain(|a| a.id() != id);
        self.accounts.push(account);
        self.selected = Some(id);
    }

    pub fn remove(&mut self, id_or_name: &str) -> Option<Account> {
        let pos = self
            .accounts
            .iter()
            .position(|a| a.id() == id_or_name || a.name().eq_ignore_ascii_case(id_or_name))?;
        let removed = self.accounts.remove(pos);
        if self.selected.as_deref() == Some(&removed.id()) {
            self.selected = self.accounts.first().map(Account::id);
        }
        Some(removed)
    }

    /// Find by id or (case-insensitive) name; `None` selects the default.
    pub fn find(&self, id_or_name: Option<&str>) -> Option<&Account> {
        match id_or_name {
            Some(key) => self
                .accounts
                .iter()
                .find(|a| a.id() == key || a.name().eq_ignore_ascii_case(key)),
            None => self
                .selected
                .as_deref()
                .and_then(|id| self.accounts.iter().find(|a| a.id() == id))
                .or_else(|| self.accounts.first()),
        }
    }
}

/// Whether an `accounts.json` value contains tokens, as files written
/// before the keychain was used do.
fn has_tokens(value: &serde_json::Value) -> bool {
    let Some(accounts) = value.get("accounts").and_then(|a| a.as_array()) else {
        return false;
    };
    accounts.iter().any(|a| {
        a.get("refresh_token").is_some()
            || a.get("session")
                .and_then(|s| s.get("access_token"))
                .is_some()
    })
}

#[cfg(unix)]
fn write_private(path: &Path, bytes: &[u8]) -> io::Result<()> {
    use std::io::Write;
    use std::os::unix::fs::OpenOptionsExt;
    let mut f = fs::OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(true)
        .mode(0o600)
        .open(path)?;
    f.write_all(bytes)
}

#[cfg(not(unix))]
fn write_private(path: &Path, bytes: &[u8]) -> io::Result<()> {
    fs::write(path, bytes)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ms(name: &str, uuid: &str) -> Account {
        Account::Microsoft {
            session: MicrosoftProfile {
                name: name.into(),
                uuid: uuid.into(),
                xuid: None,
                expires_at: Some(1),
            },
            client_id: "c".into(),
            ownership_service: Some(SERVICES_URL.into()),
        }
    }

    #[test]
    fn only_the_real_services_confirm_ownership() {
        let with = |service: Option<&str>| {
            let mut a = ms("Alex", "u1");
            if let Account::Microsoft {
                ownership_service, ..
            } = &mut a
            {
                *ownership_service = service.map(Into::into);
            }
            a.owns_minecraft()
        };
        assert!(with(Some(SERVICES_URL)));
        assert!(!with(Some("http://127.0.0.1:9")));
        assert!(!with(None));
        assert!(
            !Account::Offline {
                name: "Steve".into()
            }
            .owns_minecraft()
        );
    }

    #[test]
    fn round_trip_and_selection() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("accounts.json");
        let mut a = Accounts::load(&path).unwrap();
        assert!(a.find(None).is_none());
        a.upsert(Account::Offline {
            name: "Steve".into(),
        });
        a.upsert(ms("Alex", "u1"));
        a.upsert(ms("Alex2", "u1"));
        assert_eq!(a.accounts.len(), 2);
        assert_eq!(a.find(None).unwrap().name(), "Alex2");
        a.save(&path).unwrap();
        let b = Accounts::load(&path).unwrap();
        assert_eq!(a, b);
        assert_eq!(b.find(Some("steve")).unwrap().id(), "offline:Steve");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(
                fs::metadata(&path).unwrap().permissions().mode() & 0o777,
                0o600
            );
        }
    }

    #[test]
    fn remove_reselects() {
        let mut a = Accounts::default();
        a.upsert(Account::Offline { name: "A1".into() });
        a.upsert(Account::Offline { name: "B1".into() });
        a.remove("b1").unwrap();
        assert_eq!(a.selected.as_deref(), Some("offline:A1"));
    }

    #[test]
    fn saved_file_has_no_tokens() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("accounts.json");
        let mut a = Accounts::default();
        a.upsert(ms("Alex", "u1"));
        a.save(&path).unwrap();
        let text = fs::read_to_string(&path).unwrap();
        assert!(!text.contains("token"), "{text}");
        assert!(!Accounts::load(&path).unwrap().plaintext_tokens);
    }

    #[test]
    fn reads_files_of_earlier_versions_without_their_tokens() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("accounts.json");
        fs::write(
            &path,
            r#"{"accounts":[{"kind":"microsoft","session":{"name":"Alex","uuid":"u1",
            "access_token":"old-access","user_type":"msa","xuid":"x","expires_at":5},
            "refresh_token":"old-refresh","client_id":"c"},{"kind":"offline","name":"Steve"}],
            "selected":"u1"}"#,
        )
        .unwrap();
        let a = Accounts::load(&path).unwrap();
        assert!(a.plaintext_tokens);
        assert_eq!(
            a.find(None).unwrap(),
            &Account::Microsoft {
                session: MicrosoftProfile {
                    name: "Alex".into(),
                    uuid: "u1".into(),
                    xuid: Some("x".into()),
                    expires_at: Some(5),
                },
                client_id: "c".into(),
                ownership_service: None,
            }
        );
        a.save(&path).unwrap();
        let text = fs::read_to_string(&path).unwrap();
        assert!(!text.contains("old-"), "{text}");
        assert!(!Accounts::load(&path).unwrap().plaintext_tokens);
    }

    #[test]
    fn profile_session_round_trip() {
        let p = MicrosoftProfile {
            name: "Alex".into(),
            uuid: "u1".into(),
            xuid: Some("x".into()),
            expires_at: Some(100),
        };
        let s = p.session("tok".into());
        assert_eq!(s.access_token, "tok");
        assert_eq!(s.user_type, UserType::Msa);
        assert_eq!(MicrosoftProfile::of(&s), p);
        assert!(p.is_expired(50));
        assert!(!p.is_expired(10));
    }
}
