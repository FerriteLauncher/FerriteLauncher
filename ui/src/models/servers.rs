//! What multiplayer servers say about themselves, asked in the background
//! and kept for the session. Profiles that list the same address share an
//! answer.

use std::collections::{HashMap, VecDeque};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use ferrite_multiplayer::address::Address;
use ferrite_multiplayer::status::{Status, StatusError};
use gpui::Context;

use crate::strings as s;
use crate::{background, icons};

/// Servers asked at once. One that is silent takes some seconds, and
/// should not keep the others waiting.
const ASKED_AT_ONCE: usize = 16;
/// How old an answer may be before opening the list asks again.
const FRESH: Duration = Duration::from_secs(15);

/// A server's last answer.
pub enum Answer {
    Online {
        status: Status,
        /// Its icon on disk.
        picture: Option<PathBuf>,
    },
    Offline {
        /// A word or two.
        why: &'static str,
        details: String,
    },
}

#[derive(Default)]
struct Entry {
    answer: Option<(Answer, Instant)>,
    asking: bool,
}

pub struct ServersModel {
    cache_dir: PathBuf,
    /// By address, as the list has it.
    entries: HashMap<String, Entry>,
    waiting: VecDeque<String>,
    being_asked: usize,
}

impl ServersModel {
    pub fn new(cache_dir: PathBuf) -> Self {
        Self {
            cache_dir,
            entries: HashMap::new(),
            waiting: VecDeque::new(),
            being_asked: 0,
        }
    }

    /// The last answer of the server at `address`. It stays while the
    /// server is asked again.
    pub fn answer(&self, address: &str) -> Option<&Answer> {
        let (answer, _) = self.entries.get(address)?.answer.as_ref()?;
        Some(answer)
    }

    pub fn is_asking(&self, address: &str) -> bool {
        self.entries.get(address).is_some_and(|e| e.asking)
    }

    /// Ask those of `addresses` that were never asked.
    pub fn ask_new<'a>(
        &mut self,
        addresses: impl IntoIterator<Item = &'a str>,
        cx: &mut Context<Self>,
    ) {
        self.ask_where(addresses, |entry| entry.answer.is_none(), cx);
    }

    /// Ask those of `addresses` whose answer is no longer fresh.
    pub fn ask_old<'a>(
        &mut self,
        addresses: impl IntoIterator<Item = &'a str>,
        cx: &mut Context<Self>,
    ) {
        let is_old = |entry: &Entry| {
            let answer = entry.answer.as_ref();
            answer.is_none_or(|(_, at)| at.elapsed() >= FRESH)
        };
        self.ask_where(addresses, is_old, cx);
    }

    /// Ask all of `addresses`.
    pub fn ask<'a>(
        &mut self,
        addresses: impl IntoIterator<Item = &'a str>,
        cx: &mut Context<Self>,
    ) {
        self.ask_where(addresses, |_| true, cx);
    }

    fn ask_where<'a>(
        &mut self,
        addresses: impl IntoIterator<Item = &'a str>,
        wanted: impl Fn(&Entry) -> bool,
        cx: &mut Context<Self>,
    ) {
        for address in addresses {
            let entry = self.entries.entry(address.to_owned()).or_default();
            if !entry.asking && wanted(entry) {
                entry.asking = true;
                self.waiting.push_back(address.to_owned());
            }
        }
        self.ask_next(cx);
    }

    fn ask_next(&mut self, cx: &mut Context<Self>) {
        while self.being_asked < ASKED_AT_ONCE
            && let Some(address) = self.waiting.pop_front()
        {
            self.being_asked += 1;
            let (asked, cache_dir) = (address.clone(), self.cache_dir.clone());
            let work = background::run(move || ask_one(&asked, &cache_dir));
            cx.spawn(async move |this, cx| {
                let answer = work.await.unwrap_or_else(|details| Answer::Offline {
                    why: s::SERVER_NO_ANSWER,
                    details,
                });
                this.update(cx, |this, cx| {
                    this.being_asked -= 1;
                    let entry = this.entries.entry(address).or_default();
                    entry.asking = false;
                    entry.answer = Some((answer, Instant::now()));
                    this.ask_next(cx);
                    cx.notify();
                })
                .ok();
            })
            .detach();
        }
    }
}

/// Blocks until the server answered or its time is over.
fn ask_one(address: &str, cache_dir: &Path) -> Answer {
    let parsed: Address = match address.parse() {
        Ok(parsed) => parsed,
        Err(e) => return offline(s::SERVER_NO_ADDRESS, &e),
    };
    match ferrite_multiplayer::status::query(&parsed) {
        Ok(status) => Answer::Online {
            picture: status
                .icon
                .as_deref()
                .and_then(|bytes| icons::from_server(address, bytes, cache_dir)),
            status,
        },
        Err(e) => {
            let why = match &e {
                StatusError::UnknownHost(_) => s::SERVER_UNKNOWN_HOST,
                StatusError::Unreachable(_) => s::SERVER_UNREACHABLE,
                StatusError::TimedOut => s::SERVER_NO_ANSWER,
                StatusError::NotMinecraft => s::SERVER_NOT_MINECRAFT,
            };
            offline(why, &e)
        }
    }
}

fn offline(why: &'static str, error: &dyn std::error::Error) -> Answer {
    let mut details = error.to_string();
    if let Some(cause) = error.source() {
        details.push_str(&format!(": {cause}"));
    }
    Answer::Offline { why, details }
}

#[cfg(test)]
mod tests {
    use std::net::TcpListener;

    use gpui::{AppContext as _, TestAppContext};

    use super::*;

    #[gpui::test]
    async fn asks_each_server_once_and_keeps_the_answer(cx: &mut TestAppContext) {
        // The servers are asked on real threads.
        cx.executor().allow_parking();
        // More than are asked at once, and nothing listens there any more.
        let ports: Vec<_> = (0..ASKED_AT_ONCE + 4)
            .map(|_| TcpListener::bind("127.0.0.1:0").unwrap())
            .collect();
        let mut addresses: Vec<String> = ports
            .iter()
            .map(|p| p.local_addr().unwrap().to_string())
            .collect();
        drop(ports);
        addresses.push("no address".into());
        let all = || addresses.iter().map(String::as_str);

        let model = cx.new(|_| ServersModel::new("unused".into()));
        model.update(cx, |m, cx| {
            m.ask_new(all(), cx);
            m.ask_new(all(), cx);
            assert_eq!(m.being_asked, ASKED_AT_ONCE);
            assert_eq!(m.waiting.len(), addresses.len() - ASKED_AT_ONCE);
            assert!(all().all(|a| m.is_asking(a) && m.answer(a).is_none()));
        });
        while model.read_with(cx, |m, _| m.being_asked > 0) {
            cx.executor().timer(Duration::from_millis(10)).await;
            cx.run_until_parked();
            std::thread::sleep(Duration::from_millis(5));
        }
        model.update(cx, |m, cx| {
            for address in all() {
                let Some(Answer::Offline { why, .. }) = m.answer(address) else {
                    panic!("{address} has no answer");
                };
                let expected = match address {
                    "no address" => s::SERVER_NO_ADDRESS,
                    _ => s::SERVER_UNREACHABLE,
                };
                assert_eq!(*why, expected);
            }
            // Fresh answers are not asked for again, unless told to.
            m.ask_new(all(), cx);
            m.ask_old(all(), cx);
            assert_eq!(m.being_asked, 0);
            m.ask(all().take(1), cx);
            assert!(m.is_asking(&addresses[0]) && m.answer(&addresses[0]).is_some());
        });
    }
}
