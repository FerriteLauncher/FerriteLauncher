//! `ferrite profile group ...`: sort the profile list into groups.

use anyhow::Result;
use clap::{Args, Subcommand};
use ferrite_launcher::{Launcher, Order, Profile, Spot, grouped_in};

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
    /// Put a group right before or after another one. From then on the
    /// list stays as it is, with new groups last. `ferrite profile order
    /// reset` gives that up.
    Move {
        group: String,
        #[command(flatten)]
        place: Place,
    },
    /// Give a group another name.
    Rename { group: String, new_name: String },
    /// Dissolve a group. Its profiles are kept, in no group.
    Dissolve { group: String },
}

#[derive(Args)]
#[group(required = true, multiple = false)]
pub struct Place {
    /// Right before this group.
    #[arg(long, value_name = "GROUP")]
    before: Option<String>,
    /// Right after this group.
    #[arg(long, value_name = "GROUP")]
    after: Option<String>,
}

pub fn run(launcher: &Launcher, action: GroupAction) -> Result<()> {
    let store = launcher.profiles();
    match action {
        GroupAction::List => {
            let list = store.list()?;
            let grouped = grouped_in(&list.profiles, list.order.as_ref());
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
        GroupAction::Move { group, place } => {
            let (spot, word) = match (place.before, place.after) {
                (Some(other), _) => (Spot::Before(other), "before"),
                (None, other) => (Spot::After(other.unwrap_or_default()), "after"),
            };
            let shown = Order::of(&store.list()?.profiles);
            store.place_group(&group, &spot, &shown)?;
            println!("Group {group:?} is {word} {:?} now.", spot.beside());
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
