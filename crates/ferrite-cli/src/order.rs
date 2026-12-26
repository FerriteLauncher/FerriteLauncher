//! `ferrite profile order ...`: the user's own order of the profile list.

use anyhow::Result;
use clap::{Args, Subcommand};
use ferrite_launcher::{Launcher, Order, Spot};

#[derive(Subcommand)]
pub enum OrderAction {
    /// Put a profile right before or after another one, and into the
    /// group of that one. From then on the list stays as it is, with new
    /// profiles last.
    Move {
        profile: String,
        #[command(flatten)]
        place: Place,
    },
    /// Give up that order: the list is sorted by itself again.
    Reset,
}

#[derive(Args)]
#[group(required = true, multiple = false)]
pub struct Place {
    /// Right before this profile.
    #[arg(long, value_name = "PROFILE")]
    before: Option<String>,
    /// Right after this profile.
    #[arg(long, value_name = "PROFILE")]
    after: Option<String>,
}

pub fn run(launcher: &Launcher, action: OrderAction) -> Result<()> {
    let store = launcher.profiles();
    match action {
        OrderAction::Move { profile, place } => {
            let (spot, word) = match (place.before, place.after) {
                (Some(other), _) => (Spot::Before(other), "before"),
                (None, other) => (Spot::After(other.unwrap_or_default()), "after"),
            };
            let shown = Order::of(&store.list()?.profiles);
            let moved = store.place(&profile, &spot, &shown)?;
            let other = store.read(spot.beside())?;
            let group = match &moved.group {
                Some(group) => format!("group {group:?}"),
                None => "no group".to_owned(),
            };
            println!(
                "{:?} is {word} {:?} now, in {group}.",
                moved.name, other.name
            );
        }
        OrderAction::Reset => {
            store.forget_order()?;
            println!("The list is sorted by itself again.");
        }
    }
    Ok(())
}
