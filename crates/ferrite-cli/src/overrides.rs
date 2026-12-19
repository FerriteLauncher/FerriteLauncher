//! `ferrite mod override ...`: dependency overrides of a profile, which
//! tell the loader to ignore what a mod declares about another mod.

use anyhow::{Context, Result};
use clap::Subcommand;
use ferrite_launcher::{DependencyOverride, Launcher, OverrideChange, Profile, overrides_file_for};

#[derive(Subcommand)]
pub enum OverrideAction {
    /// List the profile's dependency overrides.
    List {
        #[arg(long)]
        profile: Option<String>,
    },
    /// Make the loader ignore what a mod declares about another mod
    /// (a requirement, a version range, an incompatibility). Written to
    /// the loader's own override file before each launch; the mod's jar
    /// is not changed.
    Add {
        /// `<mod>:<dependency>`, for example `create:flywheel` or
        /// `sodium:minecraft`.
        #[arg(required = true)]
        overrides: Vec<String>,
        #[arg(long)]
        profile: Option<String>,
    },
    /// Remove dependency overrides; the launcher takes them out of the
    /// loader's file at the next launch.
    Remove {
        /// `<mod>:<dependency>`.
        #[arg(required = true)]
        overrides: Vec<String>,
        #[arg(long)]
        profile: Option<String>,
    },
}

fn profile(launcher: &Launcher, key: Option<&str>) -> Result<Profile> {
    launcher
        .profiles()
        .resolve(key)
        .context("no profile given and none selected (use --profile)")
}

fn parse(specs: &[String]) -> Result<Vec<DependencyOverride>> {
    specs
        .iter()
        .map(|s| DependencyOverride::parse(s).with_context(|| format!("bad override {s:?}")))
        .collect()
}

fn where_written(profile: &Profile) -> String {
    match &profile.loader {
        Some(l) => format!("written to {} at launch", overrides_file_for(l.kind)),
        None => "not used: the profile has no mod loader".to_owned(),
    }
}

pub fn run(launcher: &Launcher, action: OverrideAction) -> Result<()> {
    match action {
        OverrideAction::List { profile: key } => {
            let p = profile(launcher, key.as_deref())?;
            if p.dependency_overrides.is_empty() {
                println!("{} has no dependency overrides.", p.name);
                return Ok(());
            }
            for o in &p.dependency_overrides {
                println!(
                    "{o}  ({} ignores what it declares about {})",
                    o.mod_id, o.dependency
                );
            }
            eprintln!(
                "{} override(s), {}.",
                p.dependency_overrides.len(),
                where_written(&p)
            );
        }
        OverrideAction::Add {
            overrides,
            profile: key,
        } => {
            let mut p = profile(launcher, key.as_deref())?;
            for o in parse(&overrides)? {
                match p.add_override(o.clone())? {
                    OverrideChange::Added => println!("Added {o}"),
                    OverrideChange::Changed => println!("Changed {o}"),
                    OverrideChange::Unchanged => println!("{o} is already there"),
                }
            }
            launcher.profiles().save(&p)?;
            eprintln!(
                "{}: {} override(s), {}.",
                p.name,
                p.dependency_overrides.len(),
                where_written(&p)
            );
        }
        OverrideAction::Remove {
            overrides,
            profile: key,
        } => {
            let mut p = profile(launcher, key.as_deref())?;
            for o in parse(&overrides)? {
                if p.remove_override(&o) {
                    println!("Removed {o}");
                } else {
                    println!("{o} was not there");
                }
            }
            launcher.profiles().save(&p)?;
        }
    }
    Ok(())
}
