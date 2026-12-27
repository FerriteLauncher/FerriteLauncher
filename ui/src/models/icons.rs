//! Pictures of mods and packs for lists, loaded in the background.
//!
//! Views ask [`IconsModel::get`] while they render; a picture not loaded
//! yet is handed to a few worker threads (see [`crate::icons`]) and the
//! view draws a placeholder until the model notifies that it arrived.
//! Results, pictures and their absence alike, are kept for the session,
//! so a project without a picture is looked for once.

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use ferrite_app::flows::modpack::mods_of;
use ferrite_app::flows::mods::{self, InstalledMods};
use ferrite_launcher::{LauncherError, PackRuns};
use ferrite_net::Client;
use gpui::Context;

use crate::background;
use crate::icons::{self, IconRequest};
use crate::mod_icons::{ModIcons, ModsOf};
use crate::state::AppState;

/// Pictures fetched or read at once. Few, so a long list does not open
/// dozens of connections to the source.
const WORKERS: usize = 4;

/// How far a picture is.
#[derive(Clone)]
pub enum IconState {
    Loading,
    Ready(PathBuf),
    /// There is none.
    Missing,
}

pub struct IconsModel {
    states: HashMap<IconRequest, IconState>,
    queue: async_channel::Sender<IconRequest>,
    /// Where the pictures of installed mods are. `None` while the mods are
    /// being read.
    mods: HashMap<ModsOf, Option<ModIcons>>,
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
            mods: HashMap::new(),
        }
    }

    /// The picture for `request` if it is loaded; otherwise `None`, and it
    /// is asked for unless it was already (the model notifies when it
    /// arrives).
    pub fn get(&mut self, request: &IconRequest) -> Option<PathBuf> {
        match self.state(request) {
            IconState::Ready(path) => Some(path),
            IconState::Loading | IconState::Missing => None,
        }
    }

    /// The mods of a folder were read: `list`, in `dir`.
    pub fn know_mods(
        &mut self,
        of: ModsOf,
        list: &InstalledMods,
        dir: &Path,
        cx: &mut Context<Self>,
    ) {
        let icons = Some(ModIcons::new(list, dir));
        if self.mods.get(&of) != Some(&icons) {
            self.mods.insert(of, icons);
            cx.notify();
        }
    }

    /// Where the picture of the installed mod called `name` is. The mods are
    /// read for it when that was not done yet (the model notifies then).
    pub fn of_mod(
        &mut self,
        of: &ModsOf,
        name: &str,
        cx: &mut Context<Self>,
    ) -> Option<IconRequest> {
        match self.mods.get(of) {
            Some(icons) => {
                if let Some(icon) = icons.as_ref().and_then(|i| i.get(name)) {
                    return Some(icon.clone());
                }
            }
            None => self.read_mods(of, cx),
        }
        // A server has most of its mods from the profile.
        let client = of.server.then(|| ModsOf {
            server: false,
            ..of.clone()
        })?;
        self.of_mod(&client, name, cx)
    }

    /// The title of the installed mod called `name`, once the mods are read.
    pub fn title_of(&self, of: &ModsOf, name: &str) -> Option<&str> {
        let title = |of: &ModsOf| self.mods.get(of)?.as_ref()?.title(name);
        title(of).or_else(|| {
            let client = of.server.then(|| ModsOf {
                server: false,
                ..of.clone()
            })?;
            title(&client)
        })
    }

    fn read_mods(&mut self, of: &ModsOf, cx: &mut Context<Self>) {
        self.mods.insert(of.clone(), None);
        let state = AppState::get(cx);
        let Some(profile) = state.profiles.read(cx).get(&of.profile).cloned() else {
            return;
        };
        let runs = match of.server {
            true => PackRuns::Server,
            false => PackRuns::Client,
        };
        let services = AppState::services(cx);
        let work = background::run(move || -> Result<_, LauncherError> {
            let launcher = services.launcher_for(&profile);
            let folder = mods_of(&launcher, &profile, runs)?;
            Ok(ModIcons::new(
                &mods::installed(&folder)?,
                &folder.mods_dir(),
            ))
        });
        let of = of.clone();
        cx.spawn(async move |this, cx| {
            // Without them the names have tiles.
            let Ok(Ok(icons)) = work.await else { return };
            this.update(cx, |this, cx| {
                // A list may have been shown meanwhile.
                this.mods.entry(of).or_default().get_or_insert(icons);
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// The same, telling a picture that is on its way from none.
    pub fn state(&mut self, request: &IconRequest) -> IconState {
        if let Some(state) = self.states.get(request) {
            return state.clone();
        }
        if self.queue.try_send(request.clone()).is_err() {
            return IconState::Missing;
        }
        self.states.insert(request.clone(), IconState::Loading);
        IconState::Loading
    }
}
