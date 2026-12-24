//! `ferrite profile group ...`: sort the profile list into groups.

use anyhow::Result;
use clap::Subcommand;
use ferrite_launcher::{Launcher, Profile, grouped};

#[derive(Subcommand)]
pub enum GroupAction {
    /// List the groups with their profiles (default).
    List,
    /// Put profiles into a group, out of the one they were in. A group
    /// that does not exist yet begins with them.
    Add {
        group: String,
        #[arg(required = true)]
        profiles: Vec<String>,
    },
    /// Take profiles out of their group. A group without profiles is gone.
    Remove {
        #[arg(required = true)]
        profiles: Vec<String>,
    },
    /// Give a group another name.
    Rename { group: String, new_name: String },
    /// Dissolve a group. Its profiles are kept, in no group.
    Dissolve { group: String },
}

pub fn run(launcher: &Launcher, action: GroupAction) -> Result<()> {
    let store = launcher.profiles();
    match action {
        GroupAction::List => {
            let list = store.list()?;
            let grouped = grouped(&list.profiles);
            if grouped.groups.is_empty() {
                println!("No groups. Make one with `ferrite profile group add <group> <profile>`.");
            }
            for g in &grouped.groups {
                println!("{}: {}", g.name, names(g.profiles.iter().copied()));
            }
        }
        GroupAction::Add { group, profiles } => {
            let changed = store.set_group(&profiles, Some(&group))?;
            // As the group was spelled before, if it existed.
            let group = changed[0].group.as_deref().unwrap_or(&group);
            println!("In group {group:?} now: {}", names(&changed));
        }
        GroupAction::Remove { profiles } => {
            let changed = store.set_group(&profiles, None)?;
            println!("In no group now: {}", names(&changed));
        }
        GroupAction::Rename { group, new_name } => {
            let changed = store.rename_group(&group, &new_name)?;
            let new_name = changed[0].group.as_deref().unwrap_or(&new_name);
            println!("Renamed the group to {new_name:?}: {}", names(&changed));
        }
        GroupAction::Dissolve { group } => {
            let changed = store.dissolve_group(&group)?;
            println!("Dissolved the group; in no group now: {}", names(&changed));
        }
    }
    Ok(())
}

fn names<'a>(profiles: impl IntoIterator<Item = &'a Profile>) -> String {
    let names: Vec<&str> = profiles.into_iter().map(|p| p.name.as_str()).collect();
    names.join(", ")
}
