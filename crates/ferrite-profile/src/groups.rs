//! Groups that sort the profile list.
//!
//! A profile names the group it is in ([`Profile::group`]), and a group
//! exists as long as a profile is in it: there is no list of groups that
//! could disagree with the profiles, and an empty group is gone. Two names
//! that differ only in case are the same group. A group changes nothing
//! about how its profiles run.

use serde::{Deserialize, Deserializer};

use crate::order::Order;
use crate::store::{ProfileStore, ProfilesError};
use crate::{MAX_NAME_LEN, Profile, ProfileError};

type Result<T, E = ProfilesError> = std::result::Result<T, E>;

/// The profiles of one group.
#[derive(Debug, Clone, PartialEq)]
pub struct Group<'a> {
    pub name: String,
    /// In the order they were given.
    pub profiles: Vec<&'a Profile>,
}

/// A profile list sorted into groups.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Grouped<'a> {
    /// Profiles that are in no group.
    pub ungrouped: Vec<&'a Profile>,
    /// In the user's own order if they put one somewhere, otherwise sorted
    /// by name (ignoring case).
    pub groups: Vec<Group<'a>>,
}

impl Grouped<'_> {
    pub fn get(&self, name: &str) -> Option<&Group<'_>> {
        let key = group_key(name);
        self.groups.iter().find(|g| group_key(&g.name) == key)
    }
}

/// Sort `profiles` into their groups, keeping their order within each. The
/// groups are sorted by name.
pub fn grouped<'a>(profiles: impl IntoIterator<Item = &'a Profile>) -> Grouped<'a> {
    grouped_in(profiles, None)
}

/// As [`grouped`], with the groups in the user's own `order`.
pub fn grouped_in<'a>(
    profiles: impl IntoIterator<Item = &'a Profile>,
    order: Option<&Order>,
) -> Grouped<'a> {
    let mut out = Grouped::default();
    for p in profiles {
        let Some(name) = &p.group else {
            out.ungrouped.push(p);
            continue;
        };
        let key = group_key(name);
        match out.groups.iter_mut().find(|g| group_key(&g.name) == key) {
            Some(g) => {
                // Files edited by hand can spell a group in several ways;
                // the same one is shown whatever the order.
                if *name < g.name {
                    g.name.clone_from(name);
                }
                g.profiles.push(p);
            }
            None => out.groups.push(Group {
                name: name.clone(),
                profiles: vec![p],
            }),
        }
    }
    out.groups.sort_by_cached_key(|g| {
        let key = group_key(&g.name);
        (order.map(|o| o.group_place(&key)), key)
    });
    out
}

/// What two names of the same group have in common.
pub fn group_key(name: &str) -> String {
    name.trim().to_lowercase()
}

/// `name` as a group is stored: without surrounding blanks.
pub fn clean_group_name(name: &str) -> Result<String, ProfileError> {
    let name = name.trim();
    if name.is_empty() || name.chars().count() > MAX_NAME_LEN || name.chars().any(char::is_control)
    {
        return Err(ProfileError::InvalidGroup);
    }
    Ok(name.to_owned())
}

/// A group name that cannot be used counts as none, so that it does not
/// make the whole profile unreadable.
pub(crate) fn known_group<'de, D: Deserializer<'de>>(d: D) -> Result<Option<String>, D::Error> {
    let value = Option::<serde_json::Value>::deserialize(d)?;
    Ok(value.and_then(|v| clean_group_name(v.as_str()?).ok()))
}

impl ProfileStore {
    /// Put the profiles `keys` (ids or names) into `group`, or into none.
    /// A group that does not exist yet begins with them. Where the user has
    /// an order of their own, they come last in the group. Nothing changes
    /// when one of the profiles does not exist. Returns the profiles as
    /// they are now.
    pub fn set_group(&self, keys: &[impl AsRef<str>], group: Option<&str>) -> Result<Vec<Profile>> {
        let group = group.map(clean_group_name).transpose()?;
        let mut profiles = keys
            .iter()
            .map(|k| self.read(k.as_ref()))
            .collect::<Result<Vec<_>>>()?;
        let mut moved = Vec::new();
        for p in &mut profiles {
            let before = p.group.clone();
            p.group.clone_from(&group);
            self.adopt_group_spelling(p)?;
            if p.group != before {
                self.save(p)?;
            }
            if p.group.as_deref().map(group_key) != before.as_deref().map(group_key) {
                moved.push(p.id.as_str());
            }
        }
        self.order_last(&moved)?;
        Ok(profiles)
    }

    /// Give the group `name` another name. A name that another group has
    /// is refused, so two groups never become one by accident. Returns the
    /// group's profiles.
    pub fn rename_group(&self, name: &str, new_name: &str) -> Result<Vec<Profile>> {
        let new_name = clean_group_name(new_name)?;
        let list = self.list()?;
        let groups = grouped(&list.profiles);
        let group = groups
            .get(name)
            .ok_or_else(|| ProfilesError::NoGroup(name.to_owned()))?;
        if group_key(name) != group_key(&new_name) {
            if let Some(other) = groups.get(&new_name) {
                return Err(ProfilesError::GroupTaken(other.name.clone()));
            }
        }
        let renamed = self.write_group(group, Some(new_name.clone()))?;
        self.order_renamed_group(name, &new_name)?;
        Ok(renamed)
    }

    /// Dissolve the group `name`. Its profiles are kept, in no group.
    /// Returns them.
    pub fn dissolve_group(&self, name: &str) -> Result<Vec<Profile>> {
        let list = self.list()?;
        let groups = grouped(&list.profiles);
        let group = groups
            .get(name)
            .ok_or_else(|| ProfilesError::NoGroup(name.to_owned()))?;
        let profiles = self.write_group(group, None)?;
        let ids: Vec<&str> = profiles.iter().map(|p| p.id.as_str()).collect();
        self.order_last(&ids)?;
        Ok(profiles)
    }

    fn write_group(&self, group: &Group<'_>, name: Option<String>) -> Result<Vec<Profile>> {
        group
            .profiles
            .iter()
            .map(|&p| {
                let p = Profile {
                    group: name.clone(),
                    ..p.clone()
                };
                self.save(&p)?;
                Ok(p)
            })
            .collect()
    }

    /// Spell the group of `profile` as the other profiles in it do.
    pub(crate) fn adopt_group_spelling(&self, profile: &mut Profile) -> Result<()> {
        if let Some(name) = &mut profile.group {
            let list = self.list()?;
            let others = grouped(list.profiles.iter().filter(|p| p.id != profile.id));
            if let Some(group) = others.get(name) {
                name.clone_from(&group.name);
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use ferrite_paths::Layout;

    use super::*;
    use crate::ProfileEdit;

    fn store(profiles: &[(&str, Option<&str>)]) -> (tempfile::TempDir, ProfileStore) {
        let dir = tempfile::tempdir().unwrap();
        let store = ProfileStore::new(Layout::new(dir.path()));
        for (name, group) in profiles {
            let edit = ProfileEdit {
                group: Some(group.map(str::to_owned)),
                ..Default::default()
            };
            store.create(name, "1.21.1", &edit).unwrap();
        }
        (dir, store)
    }

    /// Every profile with its group, by name.
    fn groups_of(store: &ProfileStore) -> Vec<(String, Option<String>)> {
        let list = store.list().unwrap();
        assert!(list.problems.is_empty());
        list.profiles
            .into_iter()
            .map(|p| (p.name, p.group))
            .collect()
    }

    fn want(rows: &[(&str, Option<&str>)]) -> Vec<(String, Option<String>)> {
        rows.iter()
            .map(|(n, g)| ((*n).to_owned(), g.map(str::to_owned)))
            .collect()
    }

    #[test]
    fn sorted_into_groups() {
        let mut profiles: Vec<Profile> = ["C", "B", "A", "D"]
            .iter()
            .map(|n| Profile::new(n.to_lowercase(), *n, "1.21.1"))
            .collect();
        profiles[0].group = Some("mods".into());
        profiles[1].group = Some("Alone".into());
        profiles[3].group = Some("Mods".into());
        let g = grouped(&profiles);
        let names = |v: &[&Profile]| v.iter().map(|p| p.name.clone()).collect::<Vec<_>>();
        assert_eq!(names(&g.ungrouped), ["A"]);
        assert_eq!(g.groups.len(), 2);
        assert_eq!(g.groups[0].name, "Alone");
        assert_eq!(names(&g.groups[0].profiles), ["B"]);
        assert_eq!(g.groups[1].name, "Mods");
        assert_eq!(names(&g.groups[1].profiles), ["C", "D"]);
        assert_eq!(g.get(" MODS ").unwrap().name, "Mods");
        // Not another name when the profiles come in another order.
        profiles.reverse();
        assert_eq!(grouped(&profiles).groups[1].name, "Mods");
    }

    #[test]
    fn moving_in_and_out() {
        let (_dir, store) = store(&[("A", None), ("B", None), ("C", None)]);
        store.set_group(&["a", "B"], Some(" Modded ")).unwrap();
        // Another case is the same group.
        store.set_group(&["C"], Some("modded")).unwrap();
        let all = want(&[
            ("A", Some("Modded")),
            ("B", Some("Modded")),
            ("C", Some("Modded")),
        ]);
        assert_eq!(groups_of(&store), all);
        // One unknown profile, and nothing changes.
        assert!(matches!(
            store.set_group(&["A", "nope"], None),
            Err(ProfilesError::NotFound(_))
        ));
        assert_eq!(groups_of(&store), all);
        let changed = store.set_group(&["A"], None).unwrap();
        assert_eq!(changed[0].group, None);
        assert_eq!(
            groups_of(&store),
            want(&[("A", None), ("B", Some("Modded")), ("C", Some("Modded"))])
        );
    }

    #[test]
    fn renaming() {
        let (_dir, store) = store(&[("A", Some("Old")), ("B", Some("Old")), ("C", Some("Other"))]);
        assert_eq!(store.rename_group("old", "New").unwrap().len(), 2);
        let renamed = want(&[("A", Some("New")), ("B", Some("New")), ("C", Some("Other"))]);
        assert_eq!(groups_of(&store), renamed);
        assert!(matches!(
            store.rename_group("Old", "Newer"),
            Err(ProfilesError::NoGroup(_))
        ));
        assert!(matches!(
            store.rename_group("New", "other"),
            Err(ProfilesError::GroupTaken(name)) if name == "Other"
        ));
        assert!(matches!(
            store.rename_group("New", "  "),
            Err(ProfilesError::Invalid(ProfileError::InvalidGroup))
        ));
        assert_eq!(groups_of(&store), renamed);
        // Only the case.
        store.rename_group("New", "NEW").unwrap();
        assert_eq!(groups_of(&store)[1].1.as_deref(), Some("NEW"));
    }

    #[test]
    fn dissolving_keeps_the_profiles() {
        let (_dir, store) = store(&[("A", Some("G")), ("B", Some("G")), ("C", Some("H"))]);
        assert_eq!(store.dissolve_group("g").unwrap().len(), 2);
        assert_eq!(
            groups_of(&store),
            want(&[("A", None), ("B", None), ("C", Some("H"))])
        );
        assert!(matches!(
            store.dissolve_group("G"),
            Err(ProfilesError::NoGroup(_))
        ));
    }

    #[test]
    fn edits_and_copies() {
        let (_dir, store) = store(&[("A", Some("Modded")), ("B", None)]);
        let to = |group: Option<&str>| ProfileEdit {
            group: Some(group.map(str::to_owned)),
            ..Default::default()
        };
        assert!(!to(None).is_empty());
        let b = store.update("B", &to(Some("MODDED"))).unwrap();
        assert_eq!(b.group.as_deref(), Some("Modded"));
        assert_eq!(store.duplicate("B", "B2").unwrap().group, b.group);
        assert_eq!(store.update("B", &to(None)).unwrap().group, None);
        let too_long = "x".repeat(MAX_NAME_LEN + 1);
        for bad in ["", " ", "a\nb", &too_long] {
            assert!(store.update("B", &to(Some(bad))).is_err(), "{bad:?}");
        }
        // Other edits leave the group alone.
        let edit = ProfileEdit {
            version: Some("1.21.4".into()),
            ..Default::default()
        };
        assert_eq!(
            store.update("A", &edit).unwrap().group.as_deref(),
            Some("Modded")
        );
    }

    #[test]
    fn files_of_other_versions_and_hands() {
        // From before groups: no group, and none is written.
        let old = r#"{"id":"a","name":"A","version":"1.21.1"}"#;
        let p: Profile = serde_json::from_str(old).unwrap();
        assert_eq!(p.group, None);
        assert!(!serde_json::to_string(&p).unwrap().contains("group"));
        for (value, want) in [
            (r#""Modded""#, Some("Modded")),
            (r#""  Modded ""#, Some("Modded")),
            (r#""""#, None),
            ("null", None),
            ("7", None),
            (r#"{"name":"Modded"}"#, None),
        ] {
            let json = format!(r#"{{"id":"a","name":"A","version":"1.21.1","group":{value}}}"#);
            let p: Profile = serde_json::from_str(&json).unwrap();
            assert_eq!(p.group.as_deref(), want, "{value}");
            p.validate().unwrap();
        }
    }
}
