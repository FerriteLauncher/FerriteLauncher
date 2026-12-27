//! The order the user gives the profile list.
//!
//! Until a profile is put somewhere by hand there is no such order, and
//! whoever shows the list sorts it. From then on it is the list of profile
//! ids in `<root>/profiles/_order.json`. It is one list for all profiles;
//! within a group they stand in the order they have in it. What is not in
//! it, like a new profile, comes last, the oldest first. The groups are
//! sorted by name until one of them is put somewhere.
//!
//! The file is beside the profiles and not in them, so that moving one
//! profile does not write the others.

use std::collections::BTreeMap;
use std::fs;
use std::io;
use std::sync::{Mutex, MutexGuard};

use serde::{Deserialize, Serialize};

use crate::Profile;
use crate::groups::{group_key, grouped_in};
use crate::store::{ProfileStore, ProfilesError, profile_ids, write_atomic};

type Result<T, E = ProfilesError> = std::result::Result<T, E>;

/// Where a profile is put: right beside another one, given by its id, and
/// into the group of that one.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Spot {
    Before(String),
    After(String),
}

impl Spot {
    /// The profile beside which it is.
    pub fn beside(&self) -> &str {
        match self {
            Spot::Before(id) | Spot::After(id) => id,
        }
    }
}

/// The profiles in the user's own order.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Order {
    ids: Vec<String>,
    /// The keys of the groups, once one was put somewhere.
    groups: Vec<String>,
}

impl Order {
    /// The order that `profiles` have now.
    pub fn of<'a>(profiles: impl IntoIterator<Item = &'a Profile>) -> Self {
        Self {
            ids: profiles.into_iter().map(|p| p.id.clone()).collect(),
            groups: Vec::new(),
        }
    }

    /// Sort `profiles` by this order.
    pub fn sort(&self, profiles: &mut [Profile]) {
        profiles.sort_by_cached_key(|p| {
            let known = self.ids.iter().position(|id| *id == p.id);
            // Those that have a place need nothing more.
            let new = known
                .is_none()
                .then(|| (p.created_at, p.name.to_lowercase()));
            (known.unwrap_or(usize::MAX), new)
        });
    }

    /// Give each of `profiles` a place, those without one the last ones.
    pub fn fill(&mut self, profiles: &[Profile]) {
        let mut profiles = profiles.to_vec();
        self.sort(&mut profiles);
        for p in profiles {
            if !self.ids.contains(&p.id) {
                self.ids.push(p.id);
            }
        }
    }

    /// Put the profile `id` to `spot`. Nothing happens when there is no
    /// such spot.
    pub fn place(&mut self, id: &str, spot: &Spot) {
        if spot.beside() == id || !self.ids.iter().any(|i| i == spot.beside()) {
            return;
        }
        self.ids.retain(|i| i != id);
        let at = self.ids.iter().position(|i| i == spot.beside());
        let at = at.expect("looked for above");
        let at = match spot {
            Spot::Before(_) => at,
            Spot::After(_) => at + 1,
        };
        self.ids.insert(at, id.to_owned());
    }

    /// The place of the group with the key `key`. Groups without one are
    /// the last ones.
    pub(crate) fn group_place(&self, key: &str) -> usize {
        let known = self.groups.iter().position(|k| k == key);
        known.unwrap_or(usize::MAX)
    }

    /// Put the group `name` of `profiles` to `spot`, which names another
    /// group. Nothing happens when there is no such group or spot.
    pub fn place_group(&mut self, name: &str, spot: &Spot, profiles: &[Profile]) {
        let groups = grouped_in(profiles, Some(self)).groups;
        let mut keys: Vec<String> = groups.iter().map(|g| group_key(&g.name)).collect();
        let (key, beside) = (group_key(name), group_key(spot.beside()));
        if key == beside || !keys.contains(&key) || !keys.contains(&beside) {
            return;
        }
        keys.retain(|k| *k != key);
        let at = keys.iter().position(|k| *k == beside);
        let at = at.expect("looked for above");
        let at = match spot {
            Spot::Before(_) => at,
            Spot::After(_) => at + 1,
        };
        keys.insert(at, key);
        self.groups = keys;
    }

    /// Put the profile `id` last, which makes it the last one of whatever
    /// group it is in.
    fn put_last(&mut self, id: &str) {
        self.ids.retain(|i| i != id);
        self.ids.push(id.to_owned());
    }
}

/// `_order.json`.
#[derive(Debug, Default, Serialize, Deserialize)]
struct OnDisk {
    #[serde(default)]
    order: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    groups: Vec<String>,
    /// Fields written by a newer launcher, kept as they are.
    #[serde(flatten)]
    extra: BTreeMap<String, serde_json::Value>,
}

/// One change of the order at a time. Two programs that change it at the
/// same time keep the last one.
fn turn() -> MutexGuard<'static, ()> {
    static TURN: Mutex<()> = Mutex::new(());
    TURN.lock().unwrap_or_else(|e| e.into_inner())
}

impl ProfileStore {
    /// The user's own order of the profiles, if there is one.
    pub fn order(&self) -> Result<Option<Order>> {
        let file = self.read_order()?;
        Ok((!file.order.is_empty()).then_some(Order {
            ids: file.order,
            groups: file.groups,
        }))
    }

    /// Put the group `name` to `spot`, which names another group. Where
    /// there was no order of the user's own, it begins as `shown`.
    pub fn place_group(&self, name: &str, spot: &Spot, shown: &Order) -> Result<()> {
        let profiles = self.read_all()?.profiles;
        let groups = grouped_in(&profiles, None);
        for name in [name, spot.beside()] {
            if groups.get(name).is_none() {
                return Err(ProfilesError::NoGroup(name.to_owned()));
            }
        }
        if group_key(name) == group_key(spot.beside()) {
            return Ok(());
        }
        self.change_order(Some(shown), |order| {
            order.place_group(name, spot, &profiles)
        })
    }

    /// The group `name` is called `new_name` now, and stays where it is.
    pub(crate) fn order_renamed_group(&self, name: &str, new_name: &str) -> Result<()> {
        self.change_order(None, |order| {
            let key = group_key(name);
            if let Some(k) = order.groups.iter_mut().find(|k| **k == key) {
                *k = group_key(new_name);
            }
        })
    }

    /// Put the profile `key` (id or name) to `spot`, and into the group of
    /// the profile there. Where there was no order of the user's own, it
    /// begins as `shown`, the order in which the user saw the profiles.
    /// Returns the profile as it is now.
    pub fn place(&self, key: &str, spot: &Spot, shown: &Order) -> Result<Profile> {
        let mut profile = self.read(key)?;
        let beside = self.read(spot.beside())?;
        if beside.id == profile.id {
            return Ok(profile);
        }
        let group_of = |p: &Profile| p.group.as_deref().map(group_key);
        if group_of(&profile) != group_of(&beside) {
            profile.group = beside.group;
            self.save(&profile)?;
        }
        let spot = match spot {
            Spot::Before(_) => Spot::Before(beside.id),
            Spot::After(_) => Spot::After(beside.id),
        };
        self.change_order(Some(shown), |order| order.place(&profile.id, &spot))?;
        Ok(profile)
    }

    /// Give up the user's own order.
    pub fn forget_order(&self) -> Result<()> {
        let _turn = turn();
        let mut file = self.read_order()?;
        if file.order.is_empty() {
            return Ok(());
        }
        file.order.clear();
        file.groups.clear();
        self.write_order(&file)
    }

    /// Put the profiles `ids`, which came into another group, last there.
    /// Nothing to do while the user has no order of their own.
    pub(crate) fn order_last(&self, ids: &[&str]) -> Result<()> {
        self.change_order(None, |order| ids.iter().for_each(|id| order.put_last(id)))
    }

    /// Put the profile `id` right after `other`, if the user has an order
    /// of their own.
    pub(crate) fn order_after(&self, id: &str, other: &str) -> Result<()> {
        let spot = Spot::After(other.to_owned());
        self.change_order(None, |order| order.place(id, &spot))
    }

    /// Take what is not a profile any more out of the order.
    pub(crate) fn order_without_deleted(&self) -> Result<()> {
        self.change_order(None, |_| ())
    }

    /// Change the order when there is one, or begin it as `first`.
    fn change_order(&self, first: Option<&Order>, change: impl FnOnce(&mut Order)) -> Result<()> {
        let _turn = turn();
        let mut file = self.read_order()?;
        let before = Order {
            ids: std::mem::take(&mut file.order),
            groups: std::mem::take(&mut file.groups),
        };
        let mut order = match (before.ids.is_empty(), first) {
            (false, _) => before.clone(),
            (true, Some(first)) => first.clone(),
            (true, None) => return Ok(()),
        };
        // One whose file cannot be read now keeps its place.
        let there = profile_ids(self.layout());
        order.ids.retain(|id| there.contains(id));
        order.fill(&self.read_all()?.profiles);
        change(&mut order);
        if order == before {
            return Ok(());
        }
        file.order = order.ids;
        file.groups = order.groups;
        self.write_order(&file)
    }

    fn read_order(&self) -> Result<OnDisk> {
        let path = self.layout().order_file();
        match fs::read(&path) {
            // A damaged file is begun again: only the order is lost.
            Ok(bytes) => Ok(serde_json::from_slice(&bytes).unwrap_or_default()),
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(OnDisk::default()),
            Err(source) => Err(ProfilesError::Io { path, source }),
        }
    }

    fn write_order(&self, file: &OnDisk) -> Result<()> {
        let bytes = serde_json::to_vec_pretty(file).expect("serializable");
        write_atomic(&self.layout().order_file(), &bytes)
    }
}

#[cfg(test)]
mod tests {
    use ferrite_paths::Layout;

    use super::*;
    use crate::ProfileEdit;

    fn store(profiles: &[&str]) -> (tempfile::TempDir, ProfileStore) {
        let dir = tempfile::tempdir().unwrap();
        let store = ProfileStore::new(Layout::new(dir.path()));
        for name in profiles {
            store.create(name, "1.21.1", &Default::default()).unwrap();
        }
        (dir, store)
    }

    /// The names of all profiles as they are listed.
    fn listed(store: &ProfileStore) -> String {
        let list = store.list().unwrap();
        assert!(list.problems.is_empty());
        let names: Vec<_> = list.profiles.into_iter().map(|p| p.name).collect();
        names.join(" ")
    }

    fn before(id: &str) -> Spot {
        Spot::Before(id.into())
    }

    fn after(id: &str) -> Spot {
        Spot::After(id.into())
    }

    /// Place a profile in a list that the user sees by name.
    fn place(store: &ProfileStore, key: &str, spot: Spot) -> Profile {
        let shown = Order::of(&store.list().unwrap().profiles);
        store.place(key, &spot, &shown).unwrap()
    }

    #[test]
    fn begins_as_the_list_was_shown() {
        let (_dir, store) = store(&["A", "B", "C", "D"]);
        assert_eq!(store.order().unwrap(), None);
        assert_eq!(listed(&store), "A B C D");
        // Shown the other way round, as a list by date can be.
        let mut shown = store.list().unwrap().profiles;
        shown.reverse();
        let shown = Order::of(&shown);
        store.place("a", &before("c"), &shown).unwrap();
        assert_eq!(listed(&store), "D A C B");
        // What is shown does not matter any more.
        store.place("D", &after("b"), &Order::default()).unwrap();
        assert_eq!(listed(&store), "A C B D");
        // A place that is not in the list shown.
        store.forget_order().unwrap();
        store.place("D", &before("a"), &Order::default()).unwrap();
        assert_eq!(listed(&store), "D A B C");
    }

    #[test]
    fn beside_itself_or_nothing() {
        let (_dir, store) = store(&["A", "B"]);
        let shown = Order::of(&store.list().unwrap().profiles);
        store.place("a", &after("a"), &shown).unwrap();
        for (key, spot) in [("a", after("nope")), ("nope", after("a"))] {
            assert!(matches!(
                store.place(key, &spot, &shown),
                Err(ProfilesError::NotFound(_))
            ));
        }
        assert_eq!(store.order().unwrap(), None);
        // Where it is already, which makes the order the user's own.
        store.place("a", &before("b"), &shown).unwrap();
        assert_eq!(listed(&store), "A B");
        assert_eq!(store.order().unwrap(), Some(shown));
    }

    #[test]
    fn stays_when_played_renamed_and_edited() {
        let (_dir, store) = store(&["A", "B", "C"]);
        place(&store, "c", before("a"));
        store.mark_played("b", 99).unwrap();
        let edit = ProfileEdit {
            name: Some("0".into()),
            ..Default::default()
        };
        store.update("b", &edit).unwrap();
        assert_eq!(listed(&store), "C A 0");
    }

    #[test]
    fn new_ones_come_last_and_copies_beside() {
        let (_dir, store) = store(&["M", "N"]);
        place(&store, "n", before("m"));
        store.create("Z", "1.21.1", &Default::default()).unwrap();
        // Made later, though its name is before.
        let mut a = store.create("A", "1.21.1", &Default::default()).unwrap();
        a.created_at += 5;
        store.save(&a).unwrap();
        assert_eq!(listed(&store), "N M Z A");
        store.duplicate("n", "N2").unwrap();
        assert_eq!(listed(&store), "N N2 M Z A");
        // Without an order of the user's own there is none after a copy.
        store.forget_order().unwrap();
        store.duplicate("n", "B").unwrap();
        assert_eq!(store.order().unwrap(), None);
        assert_eq!(listed(&store), "A B M N N2 Z");
    }

    #[test]
    fn beside_a_profile_is_in_its_group() {
        let (_dir, store) = store(&["A", "B", "C", "D"]);
        store.set_group(&["c", "d"], Some("Modded")).unwrap();
        assert_eq!(store.order().unwrap(), None);
        let a = place(&store, "a", before("d"));
        assert_eq!(a.group.as_deref(), Some("Modded"));
        assert_eq!(store.get("a").unwrap().group, a.group);
        assert_eq!(listed(&store), "B C A D");
        let d = place(&store, "d", before("b"));
        assert_eq!(d.group, None);
        assert_eq!(listed(&store), "D B C A");
    }

    #[test]
    fn into_a_group_without_a_spot_is_last_there() {
        let (_dir, store) = store(&["A", "B", "C", "D"]);
        store.set_group(&["c", "d"], Some("Modded")).unwrap();
        place(&store, "d", before("c"));
        store.set_group(&["a"], Some("modded")).unwrap();
        assert_eq!(listed(&store), "B D C A");
        // It is in there already.
        store.set_group(&["d"], Some("Modded")).unwrap();
        assert_eq!(listed(&store), "B D C A");
        let to_none = ProfileEdit {
            group: Some(None),
            ..Default::default()
        };
        store.update("d", &to_none).unwrap();
        assert_eq!(listed(&store), "B C A D");
        store.rename_group("Modded", "0").unwrap();
        assert_eq!(listed(&store), "B C A D");
        store.dissolve_group("0").unwrap();
        assert_eq!(listed(&store), "B D C A");
    }

    #[test]
    fn groups_are_put_beside_others() {
        let (_dir, store) = store(&["A", "B", "C", "D"]);
        for (id, group) in [("a", "One"), ("b", "Three"), ("c", "Two")] {
            store.set_group(&[id], Some(group)).unwrap();
        }
        let groups = |store: &ProfileStore| {
            let list = store.list().unwrap();
            let grouped = grouped_in(&list.profiles, list.order.as_ref());
            let names: Vec<_> = grouped.groups.into_iter().map(|g| g.name).collect();
            names.join(" ")
        };
        let place = |name: &str, spot: Spot| {
            let shown = Order::of(&store.list().unwrap().profiles);
            store.place_group(name, &spot, &shown)
        };
        assert_eq!(groups(&store), "One Three Two");
        assert!(matches!(
            place("One", after("nope")),
            Err(ProfilesError::NoGroup(_))
        ));
        place("One", after("one")).unwrap();
        assert_eq!(store.order().unwrap(), None);
        place("two", before("ONE")).unwrap();
        assert_eq!(groups(&store), "Two One Three");
        assert_eq!(listed(&store), "A B C D");
        place("Two", after("One")).unwrap();
        assert_eq!(groups(&store), "One Two Three");

        // Another name does not move it, and a new group is the last one.
        store.rename_group("One", "Zero").unwrap();
        store.set_group(&["d"], Some("New")).unwrap();
        assert_eq!(groups(&store), "Zero Two Three New");
        // Moving a profile leaves them alone.
        super::tests::place(&store, "a", before("c"));
        assert_eq!(groups(&store), "Two Three New");
        store.forget_order().unwrap();
        assert_eq!(groups(&store), "New Three Two");
    }

    #[test]
    fn a_new_profile_of_a_deleted_name_is_new() {
        let (_dir, store) = store(&["A", "B", "C"]);
        place(&store, "b", before("a"));
        store.delete("b", true).unwrap();
        assert_eq!(listed(&store), "A C");
        assert_eq!(
            store.create("B", "1.21.1", &Default::default()).unwrap().id,
            "b"
        );
        assert_eq!(listed(&store), "A C B");
    }

    #[test]
    fn files_that_cannot_be_read() {
        let (_dir, store) = store(&["A", "B", "C"]);
        place(&store, "c", before("a"));
        // A profile that is damaged for a while keeps its place.
        let file = store.layout().profile_file("a");
        let good = fs::read(&file).unwrap();
        fs::write(&file, "{").unwrap();
        let shown = Order::default();
        store.place("b", &before("c"), &shown).unwrap();
        fs::write(&file, good).unwrap();
        assert_eq!(listed(&store), "B C A");
        // A damaged order is none, and can be begun again.
        fs::write(store.layout().order_file(), "{").unwrap();
        assert_eq!(listed(&store), "A B C");
        place(&store, "c", before("a"));
        assert_eq!(listed(&store), "C A B");
    }

    #[test]
    fn fields_of_newer_versions_stay() {
        let (_dir, store) = store(&["A", "B"]);
        let file = store.layout().order_file();
        // Ids twice, and of no profile.
        fs::write(&file, r#"{"order":["b","x","b"],"later":1}"#).unwrap();
        assert_eq!(listed(&store), "B A");
        place(&store, "a", before("b"));
        store.forget_order().unwrap();
        let text = fs::read_to_string(&file).unwrap();
        assert!(text.contains("later"), "{text}");
        assert_eq!(listed(&store), "A B");
    }
}
