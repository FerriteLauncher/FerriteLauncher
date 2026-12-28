//! Realms. The game has no property for the address of its servers, only
//! one that makes it ask this computer, always on the same port. So all
//! games of this program share one server there, and are told apart by
//! their stand-ins.

use std::sync::atomic::Ordering;
use std::sync::{Arc, Mutex};

use crate::http::{Answer, Request, Server};
use crate::{Account, lock};

/// The port that the game asks with `-Drealms.environment=local`.
pub(crate) const PORT: u16 = 8080;

static DESK: Mutex<Option<Desk>> = Mutex::new(None);

type Accounts = Arc<Mutex<Vec<Arc<Account>>>>;

struct Desk {
    accounts: Accounts,
    /// Stops when the last game is gone.
    _server: Server,
}

/// A game that can use Realms, until it is dropped.
pub(crate) struct Guest(Arc<Account>);

impl Guest {
    /// `None` when another program, or another Ferrite, has the port.
    pub fn arrive(account: Arc<Account>) -> Option<Self> {
        let mut desk = lock(&DESK);
        if desk.is_none() {
            let accounts = Accounts::default();
            let answering = accounts.clone();
            let server = Server::start(PORT, move |_, request| {
                let account = lock(&answering)
                    .iter()
                    .find(|a| a.is_named_by(request))
                    .cloned();
                match account {
                    Some(account) => answer(&account, request),
                    None => Answer::error(401, "no game of Ferrite asks this"),
                }
            })
            .ok()?;
            *desk = Some(Desk {
                accounts,
                _server: server,
            });
        }
        lock(&desk.as_ref()?.accounts).push(account.clone());
        Some(Self(account))
    }
}

impl Drop for Guest {
    fn drop(&mut self) {
        let mut desk = lock(&DESK);
        let last = desk.as_ref().is_some_and(|d| {
            let mut accounts = lock(&d.accounts);
            accounts.retain(|a| !Arc::ptr_eq(a, &self.0));
            accounts.is_empty()
        });
        if last {
            *desk = None;
        }
    }
}

/// Everything in Realms is the game's: it is where the player manages them.
pub(crate) fn answer(account: &Account, request: &Request) -> Answer {
    let services = &account.services;
    let server = if request.path().starts_with("/api/") {
        &services.realms_api
    } else if account.other_realms.load(Ordering::Relaxed) {
        &services.realms_other
    } else {
        &services.realms
    };
    let url = format!("{server}{}", request.target);
    let mut request = request.clone();
    // Only a game that asks this computer sends it.
    request
        .headers
        .retain(|(name, _)| !name.eq_ignore_ascii_case("x-realms-platform"));
    let answer = account.send(&request, url);
    if request.path() == "/feature/v1" && answer.status == 200 {
        // With this in the answer, a game that asks Realms itself goes on
        // with the other servers.
        let other = crate::contains(&answer.body, b"\"realms_in_aks\"");
        account.other_realms.store(other, Ordering::Relaxed);
    }
    answer
}
