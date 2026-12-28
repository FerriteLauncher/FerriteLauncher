//! Which requests get the token: those that the game itself makes, read
//! from Mojang's authlib 1.6.25 (Minecraft 1.16) to 13.0.85 (26.4).

use serde_json::Value;

use crate::http::{Answer, Request};
use crate::{Account, Event, lock};

/// Requests that get the token on the servers with an address of their own.
/// Not in it, though the token would do: the account's name, skin and cape.
const OF_THE_GAME: [(&str, &str); 11] = [
    ("POST", JOIN),
    ("GET", "/services/player/attributes"),
    ("POST", "/services/player/attributes"),
    ("GET", "/services/privileges"),
    ("POST", "/services/player/certificates"),
    ("GET", "/services/privacy/blocklist"),
    ("GET", "/services/friends"),
    ("PUT", "/services/friends"),
    ("POST", "/services/presence"),
    ("POST", "/services/player/report"),
    ("POST", "/services/events"),
];
const JOIN: &str = "/session/session/minecraft/join";

/// The same from the list of addresses: the group and the name in it.
const LISTED: [(&str, &str); 10] = [
    ("session", "join"),
    ("player", "getAttributes"),
    ("player", "updateAttributes"),
    ("player", "getCertificates"),
    ("player", "getBlocklist"),
    ("player", "getFriends"),
    ("player", "updateFriends"),
    ("player", "updatePresence"),
    ("player", "sendReport"),
    ("telemetry", "sendEvents"),
];

/// Answer a request that the game sent to the relay on `port`.
pub(crate) fn answer(account: &Account, port: u16, request: &Request) -> Answer {
    let path = request.path();
    if path == "/list" {
        return list(account, port, request);
    }
    let named = account.is_named_by(request);
    if path.starts_with("/listed/") {
        // Only the addresses of `LISTED` are there.
        let Some(url) = lock(&account.listed).get(path).cloned() else {
            return Answer::error(404, "not in the list");
        };
        return sent(
            account,
            request,
            url,
            named && path == "/listed/session/join",
        );
    }
    let servers = [
        ("/session", &account.services.session),
        ("/services", &account.services.services),
    ];
    for (name, server) in servers {
        let Some(rest) = request.target.strip_prefix(name) else {
            continue;
        };
        if !rest.starts_with('/') {
            continue;
        }
        if named && !OF_THE_GAME.contains(&(request.method.as_str(), path)) {
            return account.refuse(request, path.strip_prefix(name).unwrap_or(path));
        }
        let url = format!("{server}{rest}");
        return sent(account, request, url, named && path == JOIN);
    }
    Answer::error(404, "no such server")
}

fn sent(account: &Account, request: &Request, url: String, joins: bool) -> Answer {
    let answer = account.send(request, url);
    if joins && (200..300).contains(&answer.status) {
        (account.on_event)(Event::Joined);
    }
    answer
}

/// The list of addresses, with the relay in the places that get the token.
fn list(account: &Account, port: u16, request: &Request) -> Answer {
    let mut answer = account.send(request, account.services.list.clone());
    let Ok(mut list) = serde_json::from_slice::<Value>(&answer.body) else {
        return answer;
    };
    for (group, name) in LISTED {
        let place = format!("/discovery/{group}/endpoints/{name}/uri");
        let Some(uri) = list.pointer_mut(&place) else {
            continue;
        };
        // An address that is not Mojang's, or that the game still has to
        // fill in, stays: the game then shows the stand-in there, which
        // does no harm.
        let Some(url) = uri
            .as_str()
            .filter(|u| account.services.trusts(u) && !u.contains('{'))
        else {
            continue;
        };
        let path = format!("/listed/{group}/{name}");
        lock(&account.listed).insert(path.clone(), url.to_owned());
        *uri = format!("http://127.0.0.1:{port}{path}").into();
    }
    answer.body = list.to_string().into_bytes();
    answer
}
