//! The stored accounts.

use ferrite_accounts::{Account, Accounts};
use gpui::Context;

use crate::background;
use crate::state::AppState;

#[derive(Default)]
pub struct AccountsModel {
    pub accounts: Accounts,
    pub loaded: bool,
    pub error: Option<String>,
}

impl AccountsModel {
    /// The account a launch uses when the profile names none.
    pub fn selected(&self) -> Option<&Account> {
        self.accounts.find(None)
    }

    pub fn reload(&mut self, cx: &mut Context<Self>) {
        let services = AppState::services(cx);
        let load = background::run(move || services.launcher().load_accounts());
        cx.spawn(async move |this, cx| {
            let result = load.await;
            this.update(cx, |this, cx| {
                this.loaded = true;
                match result {
                    Ok(Ok(accounts)) => {
                        this.accounts = accounts;
                        this.error = None;
                    }
                    Ok(Err(e)) => {
                        this.error = Some(ferrite_app::Problem::from_error(&e).full_text())
                    }
                    Err(e) => this.error = Some(e),
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// Change the accounts file with `edit` on a worker thread, then show
    /// the result. `edit` returns a warning to show, if any.
    #[allow(dead_code)] // Used by the accounts page (step 2c).
    pub fn change(
        &mut self,
        cx: &mut Context<Self>,
        edit: impl FnOnce(
            &ferrite_launcher::Launcher,
            &mut Accounts,
        ) -> Result<Option<String>, ferrite_launcher::LauncherError>
        + Send
        + 'static,
        done: impl FnOnce(Result<Option<String>, String>, &mut gpui::App) + 'static,
    ) {
        let services = AppState::services(cx);
        let work = background::run(move || {
            let launcher = services.launcher();
            let mut accounts = launcher.load_accounts()?;
            let warning = edit(&launcher, &mut accounts)?;
            launcher.save_accounts(&accounts)?;
            Ok::<_, ferrite_launcher::LauncherError>((accounts, warning))
        });
        cx.spawn(async move |this, cx| {
            let result = work.await;
            let outcome = match result {
                Ok(Ok((accounts, warning))) => {
                    this.update(cx, |this, cx| {
                        this.accounts = accounts;
                        this.error = None;
                        cx.notify();
                    })
                    .ok();
                    Ok(warning)
                }
                Ok(Err(e)) => Err(ferrite_app::Problem::from_error(&e).full_text()),
                Err(e) => Err(e),
            };
            cx.update(|cx| done(outcome, cx));
        })
        .detach();
    }
}
