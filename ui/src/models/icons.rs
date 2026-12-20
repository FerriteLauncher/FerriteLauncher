//! Pictures of mods and packs for lists, loaded in the background.
//!
//! Views ask [`IconsModel::get`] while they render; a picture not loaded
//! yet is handed to a few worker threads (see [`crate::icons`]) and the
//! view draws a placeholder until the model notifies that it arrived.
//! Results, pictures and their absence alike, are kept for the session,
//! so a project without a picture is looked for once.

use std::collections::HashMap;
use std::path::PathBuf;

use ferrite_net::Client;
use gpui::Context;

use crate::icons::{self, IconRequest};

/// Pictures fetched or read at once. Few, so a long list does not open
/// dozens of connections to the source.
const WORKERS: usize = 4;

enum IconState {
    Loading,
    Ready(PathBuf),
    Missing,
}

pub struct IconsModel {
    states: HashMap<IconRequest, IconState>,
    queue: async_channel::Sender<IconRequest>,
}

impl IconsModel {
    pub fn new(client: Client, cache_dir: PathBuf, cx: &mut Context<Self>) -> Self {
        let (queue, jobs) = async_channel::unbounded::<IconRequest>();
        let (done_tx, done) = async_channel::unbounded::<(IconRequest, Option<PathBuf>)>();
        for n in 0..WORKERS {
            let (jobs, done_tx) = (jobs.clone(), done_tx.clone());
            let (client, cache_dir) = (client.clone(), cache_dir.clone());
            let spawned = std::thread::Builder::new()
                .name(format!("ferrite-ui-icons-{n}"))
                .spawn(move || {
                    while let Ok(request) = jobs.recv_blocking() {
                        let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                            icons::load(&request, &client, &cache_dir)
                        }))
                        .ok()
                        .flatten();
                        if done_tx.send_blocking((request, result)).is_err() {
                            break;
                        }
                    }
                });
            if let Err(e) = spawned {
                eprintln!("ferrite-ui: could not start an icon worker: {e}");
            }
        }
        cx.spawn(async move |this, cx| {
            while let Ok(first) = done.recv().await {
                // Everything that arrived meanwhile in one redraw.
                let mut arrived = vec![first];
                while let Ok(more) = done.try_recv() {
                    arrived.push(more);
                }
                let updated = this.update(cx, |this, cx| {
                    for (request, result) in arrived {
                        let state = result.map_or(IconState::Missing, IconState::Ready);
                        this.states.insert(request, state);
                    }
                    cx.notify();
                });
                if updated.is_err() {
                    break;
                }
            }
        })
        .detach();
        Self {
            states: HashMap::new(),
            queue,
        }
    }

    /// The picture for `request` if it is loaded; otherwise `None`, and it
    /// is asked for unless it was already (the model notifies when it
    /// arrives).
    pub fn get(&mut self, request: &IconRequest) -> Option<PathBuf> {
        match self.states.get(request) {
            Some(IconState::Ready(path)) => Some(path.clone()),
            Some(IconState::Loading | IconState::Missing) => None,
            None => {
                if self.queue.try_send(request.clone()).is_ok() {
                    self.states.insert(request.clone(), IconState::Loading);
                }
                None
            }
        }
    }
}
