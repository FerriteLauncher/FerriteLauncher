//! The profiles on disk.

use ferrite_launcher::{Order, Profile, Spot};
use gpui::Context;

use crate::background;
use crate::state::AppState;

/// The places that list every profile.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum List {
    Sidebar,
    /// All profiles.
    Cards,
}

#[derive(Default)]
pub struct ProfilesModel {
    /// In the user's own order. While there is none, most recently played
    /// first, then by name.
    pub profiles: Vec<Profile>,
    /// The user's own order, once a profile was put somewhere.
    pub order: Option<Order>,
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
                        this.profiles = list.profiles;
                        this.order = list.order;
                        this.sort();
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
    pub fn put(&mut self, profile: Profile, cx: &mut Context<Self>) {
        match self.profiles.iter_mut().find(|p| p.id == profile.id) {
            Some(p) => *p = profile,
            None => self.profiles.push(profile),
        }
        self.sort();
        cx.notify();
    }

    /// Replace profiles that changed, and the order.
    pub fn take(&mut self, profiles: Vec<Profile>, order: Option<Order>, cx: &mut Context<Self>) {
        self.order = order;
        for p in profiles {
            self.put(p, cx);
        }
        self.sort();
        cx.notify();
    }

    /// The profiles as All profiles has them: by name, not by when they
    /// were played, while there is no order of the user's own. A card must
    /// not move from under the pointer when a game starts or ends.
    pub fn cards(&self) -> Vec<&Profile> {
        let mut cards: Vec<&Profile> = self.profiles.iter().collect();
        if self.order.is_none() {
            cards.sort_by_cached_key(|p| p.name.to_lowercase());
        }
        cards
    }

    /// The order in which `list` shows the profiles.
    pub fn shown(&self, list: List) -> Order {
        match list {
            List::Sidebar => Order::of(&self.profiles),
            List::Cards => Order::of(self.cards()),
        }
    }

    /// Show the profile `id` at `spot`, as `ProfileStore::place` will put
    /// it.
    pub fn place(&mut self, id: &str, spot: &Spot, shown: &Order, cx: &mut Context<Self>) {
        let Some(group) = self.get(spot.beside()).map(|p| p.group.clone()) else {
            return;
        };
        let order = self.order.get_or_insert_with(|| shown.clone());
        order.fill(&self.profiles);
        order.place(id, spot);
        if let Some(p) = self.profiles.iter_mut().find(|p| p.id == id) {
            p.group = group;
        }
        self.sort();
        cx.notify();
    }

    /// Show the group `name` at `spot`, as `ProfileStore::place_group` will
    /// put it.
    pub fn place_group(&mut self, name: &str, spot: &Spot, shown: &Order, cx: &mut Context<Self>) {
        let order = self.order.get_or_insert_with(|| shown.clone());
        order.fill(&self.profiles);
        order.place_group(name, spot, &self.profiles);
        self.sort();
        cx.notify();
    }

    fn sort(&mut self) {
        match &self.order {
            Some(order) => order.sort(&mut self.profiles),
            None => sort(&mut self.profiles),
        }
    }
}

/// Most recently played first; never played ones after, by name.
fn sort(profiles: &mut [Profile]) {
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
