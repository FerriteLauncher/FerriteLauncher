//! Microsoft sign-in with a device code, cancellable.

use std::time::{Duration, Instant};

use ferrite_accounts::auth::microsoft::{MsaToken, PollState};
use ferrite_accounts::auth::{AuthError, DeviceCode, MicrosoftAuth};
use ferrite_launcher::{Launcher, LauncherError};
use ferrite_net::download::CancelToken;

/// A started sign-in: show [`DeviceLogin::code`] to the player, then call
/// [`DeviceLogin::finish`].
pub struct DeviceLogin {
    auth: MicrosoftAuth,
    code: DeviceCode,
    client_id: String,
}

#[derive(Debug, thiserror::Error)]
pub enum LoginError {
    #[error("the sign-in was cancelled")]
    Cancelled,
    #[error(transparent)]
    Launcher(#[from] LauncherError),
}

impl From<AuthError> for LoginError {
    fn from(e: AuthError) -> Self {
        LoginError::Launcher(e.into())
    }
}

/// Check that tokens can be stored (before the player does anything), then
/// ask Microsoft for a device code.
pub fn start(launcher: &Launcher, client_id: &str) -> Result<DeviceLogin, LauncherError> {
    launcher.check_token_store()?;
    let auth = launcher.microsoft_auth(client_id);
    let code = auth.start_device_code()?;
    Ok(DeviceLogin {
        auth,
        code,
        client_id: client_id.to_owned(),
    })
}

impl DeviceLogin {
    /// The code and the page to enter it on.
    pub fn code(&self) -> &DeviceCode {
        &self.code
    }

    /// Wait for the player to finish signing in, then sign in to
    /// Minecraft, store the tokens and add the account (selected).
    /// Returns the player name.
    pub fn finish(self, launcher: &Launcher, cancel: &CancelToken) -> Result<String, LoginError> {
        let msa = self.poll(cancel)?;
        let login = self.auth.login_minecraft(&msa)?;
        let mut accounts = launcher.load_accounts()?;
        let name = login.session.name.clone();
        launcher.add_microsoft_account(&mut accounts, login, &self.client_id)?;
        launcher.save_accounts(&accounts)?;
        Ok(name)
    }

    fn poll(&self, cancel: &CancelToken) -> Result<MsaToken, LoginError> {
        let mut interval = Duration::from_secs(self.code.interval.max(1));
        let deadline = Instant::now() + Duration::from_secs(self.code.expires_in);
        loop {
            sleep_unless_cancelled(interval, cancel)?;
            match self.auth.poll_once(&self.code)? {
                Ok(token) => return Ok(token),
                Err(PollState::Pending) => {}
                Err(PollState::SlowDown) => interval += Duration::from_secs(5),
            }
            if Instant::now() >= deadline {
                return Err(AuthError::Expired.into());
            }
        }
    }
}

fn sleep_unless_cancelled(total: Duration, cancel: &CancelToken) -> Result<(), LoginError> {
    let step = Duration::from_millis(100);
    let end = Instant::now() + total;
    while Instant::now() < end {
        if cancel.is_cancelled() {
            return Err(LoginError::Cancelled);
        }
        std::thread::sleep(step.min(end.saturating_duration_since(Instant::now())));
    }
    if cancel.is_cancelled() {
        return Err(LoginError::Cancelled);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cancel_interrupts_the_wait() {
        let cancel = CancelToken::new();
        cancel.cancel();
        let t = Instant::now();
        assert!(matches!(
            sleep_unless_cancelled(Duration::from_secs(5), &cancel),
            Err(LoginError::Cancelled)
        ));
        assert!(t.elapsed() < Duration::from_secs(1));
    }
}
