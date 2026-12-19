//! The profiles on disk.

use ferrite_launcher::Profile;
use gpui::Context;

use crate::background;
use crate::state::AppState;

#[derive(Default)]
pub struct ProfilesModel {
    /// Most recently played first, then by name.
    pub profiles: Vec<Profile>,
    /// The profile `ferrite profile launch` uses by default.
    pub selected: Option<String>,
    /// Profile files that could not be read.
    pub skipped: Vec<String>,
    pub loaded: bool,
    pub error: Option<String>,
}

impl ProfilesModel {
    pub fn get(&self, id: &str) -> Option<&Profile> {
        self.profiles.iter().find(|p| p.id == id)
    }

    /// Read the profiles again, on a worker thread.
    pub fn reload(&mut self, cx: &mut Context<Self>) {
        let services = AppState::services(cx);
        let load = background::run(move || {
            let store = services.profiles();
            let list = store.list()?;
            let selected = store.selected()?;
            Ok::<_, ferrite_launcher::ProfilesError>((list, selected))
        });
        cx.spawn(async move |this, cx| {
            let result = load.await;
            this.update(cx, |this, cx| {
                this.loaded = true;
                match result {
                    Ok(Ok((list, selected))) => {
                        let mut profiles = list.profiles;
                        sort(&mut profiles);
                        this.profiles = profiles;
                        this.skipped = list
                            .problems
                            .iter()
                            .map(|(path, problem)| format!("{}: {problem:#}", path.display()))
                            .collect();
                        this.selected = selected;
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

    /// Make `id` the selected profile, in the file too (quietly).
    pub fn select(&mut self, id: &str, cx: &mut Context<Self>) {
        if self.selected.as_deref() == Some(id) {
            return;
        }
        self.selected = Some(id.to_owned());
        cx.notify();
        let services = AppState::services(cx);
        let id = id.to_owned();
        cx.background_executor()
            .spawn(background::run(move || {
                services.profiles().select(&id).map(|_| ())
            }))
            .detach();
    }

    /// Replace one profile after it changed (keeps the order rules).
    #[allow(dead_code)] // Used once profiles are edited in the window (step 2d).
    pub fn put(&mut self, profile: Profile, cx: &mut Context<Self>) {
        match self.profiles.iter_mut().find(|p| p.id == profile.id) {
            Some(p) => *p = profile,
            None => self.profiles.push(profile),
        }
        sort(&mut self.profiles);
        cx.notify();
    }
}

/// Most recently played first; never played ones after, by name.
pub fn sort(profiles: &mut [Profile]) {
    profiles.sort_by(|a, b| {
        b.last_played
            .cmp(&a.last_played)
            .then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase()))
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn recently_played_first() {
        let mut a = Profile::new("a", "Alpha", "1.21.1");
        let mut b = Profile::new("b", "beta", "1.21.1");
        let c = Profile::new("c", "Gamma", "1.21.1");
        a.last_played = Some(10);
        b.last_played = Some(20);
        let mut v = vec![c, a, b];
        sort(&mut v);
        let ids: Vec<_> = v.iter().map(|p| p.id.as_str()).collect();
        assert_eq!(ids, ["b", "a", "c"]);
    }
}
