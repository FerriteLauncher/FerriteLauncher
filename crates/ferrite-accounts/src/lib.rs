//! Stores accounts in a JSON file so the player signs in once.
//!
//! The file holds Microsoft refresh tokens and is written with
//! owner-only permissions on Unix. It is not encrypted.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use ferrite_auth::Session;
use serde::{Deserialize, Serialize};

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
        /// Last known session; refreshed before use when expired.
        session: Session,
        refresh_token: Option<String>,
        /// Application id the refresh token belongs to.
        client_id: String,
    },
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
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Accounts {
    #[serde(default)]
    pub accounts: Vec<Account>,
    /// Id of the account used when none is specified.
    #[serde(default)]
    pub selected: Option<String>,
}

impl Accounts {
    pub fn load(path: &Path) -> Result<Self, AccountsError> {
        match fs::read(path) {
            Ok(bytes) => serde_json::from_slice(&bytes).map_err(|source| AccountsError::Corrupt {
                path: path.to_path_buf(),
                source,
            }),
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
    use ferrite_auth::UserType;

    use super::*;

    fn ms(name: &str, uuid: &str) -> Account {
        Account::Microsoft {
            session: Session {
                name: name.into(),
                uuid: uuid.into(),
                access_token: "t".into(),
                user_type: UserType::Msa,
                xuid: None,
                expires_at: Some(1),
            },
            refresh_token: Some("r".into()),
            client_id: "c".into(),
        }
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
}
