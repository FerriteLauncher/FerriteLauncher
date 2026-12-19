//! The player session for a launch.

use ferrite_auth::Session;
use ferrite_launcher::{Launcher, LauncherError};

#[derive(Debug, thiserror::Error)]
pub enum SessionError {
    /// No account was named and none is stored or selected.
    #[error("no account")]
    NoAccount,
    #[error("no account {0:?}")]
    UnknownAccount(String),
    #[error(transparent)]
    Launcher(#[from] LauncherError),
}

/// The session to play with: offline under `offline`, or the stored
/// account `account` (the selected one when `None`). A Microsoft account
/// whose tokens were refreshed is saved back, so the next launch does not
/// refresh again.
pub fn resolve(
    launcher: &Launcher,
    offline: Option<&str>,
    account: Option<&str>,
) -> Result<Session, SessionError> {
    if let Some(name) = offline {
        return Ok(ferrite_auth::offline(name).map_err(LauncherError::from)?);
    }
    let mut accounts = launcher.load_accounts()?;
    let Some(found) = accounts.find(account).cloned() else {
        return Err(match account {
            Some(a) => SessionError::UnknownAccount(a.to_owned()),
            None => SessionError::NoAccount,
        });
    };
    let (session, updated) = launcher.session_for(&found)?;
    if let Some(updated) = updated {
        accounts.upsert(updated);
        launcher.save_accounts(&accounts)?;
    }
    Ok(session)
}

#[cfg(test)]
mod tests {
    use super::*;
    use ferrite_accounts::{Account, Accounts};
    use ferrite_launcher::LauncherConfig;

    #[test]
    fn offline_and_stored_accounts() {
        let dir = tempfile::tempdir().unwrap();
        let launcher = Launcher::new(LauncherConfig::new(dir.path()));
        assert_eq!(resolve(&launcher, Some("Alex"), None).unwrap().name, "Alex");
        assert!(matches!(
            resolve(&launcher, None, None),
            Err(SessionError::NoAccount)
        ));
        assert!(matches!(
            resolve(&launcher, None, Some("Bob")),
            Err(SessionError::UnknownAccount(a)) if a == "Bob"
        ));
        let mut accounts = Accounts::default();
        accounts.upsert(Account::Offline {
            name: "Steve".into(),
        });
        launcher.save_accounts(&accounts).unwrap();
        assert_eq!(resolve(&launcher, None, None).unwrap().name, "Steve");
    }
}
