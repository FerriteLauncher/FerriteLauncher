//! The player session for a launch.

use ferrite_accounts::auth::Session;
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
/// account `account` (the selected one when `None`). Fails when it may
/// not play ([`Launcher::require_owner`]), so that a launch stops here,
/// before any download; [`Launcher::command`] checks it again.
pub fn resolve(
    launcher: &Launcher,
    offline: Option<&str>,
    account: Option<&str>,
) -> Result<Session, SessionError> {
    let session = match offline {
        Some(name) => ferrite_accounts::auth::offline(name).map_err(LauncherError::from)?,
        None => of_account(launcher, account)?,
    };
    launcher.require_owner(&session)?;
    Ok(session)
}

/// The session of the stored account `account` (the selected one when
/// `None`), for calls to Minecraft services. A Microsoft account whose
/// tokens were refreshed is saved back, so the next use does not refresh
/// again.
pub fn of_account(launcher: &Launcher, account: Option<&str>) -> Result<Session, SessionError> {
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
    use std::sync::Arc;

    use ferrite_accounts::auth::microsoft::SERVICES_URL;
    use ferrite_accounts::auth::{MicrosoftLogin, UserType, now_unix};
    use ferrite_accounts::{Account, Accounts, MemoryStore};
    use ferrite_launcher::LauncherConfig;

    use crate::Hint;

    fn login() -> MicrosoftLogin {
        MicrosoftLogin {
            session: Session {
                name: "Notch".into(),
                uuid: "u1".into(),
                access_token: "t".into(),
                user_type: UserType::Msa,
                xuid: None,
                expires_at: Some(now_unix() + 3600),
            },
            refresh_token: None,
            ownership_service: SERVICES_URL.into(),
        }
    }

    #[test]
    fn offline_and_stored_accounts() {
        let dir = tempfile::tempdir().unwrap();
        let launcher = Launcher::new(LauncherConfig::new(dir.path()))
            .with_token_store(Arc::new(MemoryStore::new()));
        let needs_owner = |r: Result<Session, SessionError>| {
            let e = r.unwrap_err();
            assert!(matches!(
                e,
                SessionError::Launcher(LauncherError::OfflineNeedsOwner)
            ));
            assert_eq!(Hint::of(&e), Some(Hint::ConfirmOwnership));
        };
        needs_owner(resolve(&launcher, Some("Alex"), None));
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
        needs_owner(resolve(&launcher, None, None));

        launcher
            .add_microsoft_account(&mut accounts, login(), "client")
            .unwrap();
        launcher.save_accounts(&accounts).unwrap();
        assert_eq!(resolve(&launcher, None, None).unwrap().name, "Notch");
        assert_eq!(resolve(&launcher, Some("Alex"), None).unwrap().name, "Alex");
        assert_eq!(
            resolve(&launcher, None, Some("Steve")).unwrap().name,
            "Steve"
        );
    }
}
