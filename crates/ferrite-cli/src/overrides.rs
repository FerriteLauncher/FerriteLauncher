//! `ferrite mod override ...`: dependency overrides of a profile, which
//! tell the loader to ignore what a mod declares about another mod.

use anyhow::{Context, Result};
use clap::Subcommand;
use ferrite_launcher::{
    DependencyOverride, Launcher, OverrideChange, OverrideMode, Profile, overrides_file_for,
};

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
    /// is not changed. Adding a pair that is already there changes its
    /// mode.
    Add {
        /// `<mod>:<dependency>`, for example `create:flywheel` or
        /// `sodium:minecraft`.
        #[arg(required = true)]
        overrides: Vec<String>,
        #[arg(long)]
        profile: Option<String>,
        /// `remove` drops the relation, load order included;
        /// `any-version` keeps the requirement and load order but accepts
        /// any version (and drops incompatibilities).
        #[arg(long, default_value = "remove", value_parser = parse_mode)]
        mode: OverrideMode,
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

fn parse_mode(s: &str) -> Result<OverrideMode, String> {
    s.parse()
        .map_err(|e: ferrite_launcher::OverrideError| e.to_string())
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
                println!("{:<40} {}: {}", o.pair(), o.mode, o.mode.description());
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
            mode,
        } => {
            let mut p = profile(launcher, key.as_deref())?;
            for mut o in parse(&overrides)? {
                o.mode = mode;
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
                    println!("Removed {}", o.pair());
                } else {
                    println!("{} was not there", o.pair());
                }
            }
            launcher.profiles().save(&p)?;
        }
    }
    Ok(())
}
