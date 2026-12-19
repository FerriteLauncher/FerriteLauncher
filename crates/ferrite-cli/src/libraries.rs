//! `ferrite profile library ...`: the libraries of a profile's version,
//! and overrides that use another version of a library, a local jar
//! instead, leave one out or add one.

use std::path::PathBuf;

use anyhow::{Context, Result, bail};
use clap::Subcommand;
use ferrite_launcher::{
    Launcher, LauncherError, LibraryKey, LibraryOverride, LibrarySource, Profile,
};

#[derive(Subcommand)]
pub enum LibraryAction {
    /// List the libraries a launch uses (with the overrides applied;
    /// `*` marks the ones an override put there) and the overrides.
    List {
        #[arg(long)]
        profile: Option<String>,
    },
    /// Use another version of a library of the game or its mod loader,
    /// or a local jar instead of it.
    Set {
        /// `group:artifact` (the jar and every natives jar of it) or
        /// `group:artifact:classifier`, e.g. `org.lwjgl:lwjgl`.
        library: String,
        /// The version to use, e.g. `3.3.4`.
        #[arg(required_unless_present = "file", conflicts_with = "file")]
        version: Option<String>,
        /// Use this jar instead (copied into the launcher's libraries
        /// folder). Replaces only the library without a classifier, or
        /// the one whose classifier is named.
        #[arg(long)]
        file: Option<PathBuf>,
        /// Maven repository to download the version from (default: the
        /// one the library came from).
        #[arg(long, conflicts_with = "file")]
        repo: Option<String>,
        #[arg(long)]
        profile: Option<String>,
    },
    /// Add a library the version does not have, at the end of the
    /// classpath.
    Add {
        /// `group:artifact:version[:classifier]`, or `group:artifact`
        /// with `--file`.
        library: String,
        /// Use this jar (copied into the launcher's libraries folder).
        #[arg(long)]
        file: Option<PathBuf>,
        /// Maven repository to download it from (default: Mojang's
        /// library server).
        #[arg(long, conflicts_with = "file")]
        repo: Option<String>,
        #[arg(long)]
        profile: Option<String>,
    },
    /// Leave a library out of the classpath.
    Remove {
        /// `group:artifact` or `group:artifact:classifier`.
        library: String,
        #[arg(long)]
        profile: Option<String>,
    },
    /// Drop the override of a library, so the version's own one is used
    /// again.
    Reset {
        /// `group:artifact` or `group:artifact:classifier`.
        #[arg(required_unless_present = "all", conflicts_with = "all")]
        library: Option<String>,
        /// Drop every library override of the profile.
        #[arg(long)]
        all: bool,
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

fn key(s: &str) -> Result<LibraryKey> {
    Ok(s.parse()?)
}

pub fn run(launcher: &Launcher, action: LibraryAction) -> Result<()> {
    match action {
        LibraryAction::List { profile: p } => list(launcher, &profile(launcher, p.as_deref())?),
        LibraryAction::Set {
            library,
            version,
            file,
            repo,
            profile: p,
        } => {
            let key = key(&library)?;
            let source = source(launcher, version, file, repo)?;
            change(
                launcher,
                p.as_deref(),
                LibraryOverride::replace(key, source),
            )
        }
        LibraryAction::Add {
            library,
            file,
            repo,
            profile: p,
        } => {
            let o = match file {
                Some(path) => {
                    let key = key(&library)
                        .context("with --file, name the library as group:artifact (no version)")?;
                    LibraryOverride::add(key, launcher.import_library_file(&path)?)
                }
                None => {
                    let (key, version) = LibraryKey::parse_with_version(&library)?;
                    LibraryOverride::add(key, LibrarySource::maven(version, repo))
                }
            };
            change(launcher, p.as_deref(), o)
        }
        LibraryAction::Remove {
            library,
            profile: p,
        } => change(
            launcher,
            p.as_deref(),
            LibraryOverride::remove(key(&library)?),
        ),
        LibraryAction::Reset {
            library,
            all,
            profile: p,
        } => {
            let mut prof = profile(launcher, p.as_deref())?;
            if all {
                let n = prof.library_overrides.len();
                prof.library_overrides.clear();
                launcher.profiles().save(&prof)?;
                println!("Dropped {n} library override(s) of {}", prof.name);
                return Ok(());
            }
            let key = key(library.as_deref().unwrap_or_default())?;
            match prof.remove_library_override(&key) {
                Some(o) => {
                    launcher.profiles().save(&prof)?;
                    println!("Dropped \"{o}\" from {}", prof.name);
                }
                None => bail!("{} has no override for {key}", prof.name),
            }
            Ok(())
        }
    }
}

fn source(
    launcher: &Launcher,
    version: Option<String>,
    file: Option<PathBuf>,
    repo: Option<String>,
) -> Result<LibrarySource> {
    match (version, file) {
        (_, Some(path)) => Ok(launcher.import_library_file(&path)?),
        (Some(v), None) => Ok(LibrarySource::maven(v, repo)),
        (None, None) => bail!("give a version or --file"),
    }
}

fn change(launcher: &Launcher, key: Option<&str>, o: LibraryOverride) -> Result<()> {
    let mut prof = profile(launcher, key)?;
    let old = prof.set_library_override(o.clone())?;
    launcher.profiles().save(&prof)?;
    match old {
        Some(old) => println!("{}: \"{old}\" is now \"{o}\"", prof.name),
        None => println!("{}: {o}", prof.name),
    }
    report(launcher, &prof)
}

/// After a change: what the installed version makes of the overrides,
/// and whether new jars can be downloaded.
fn report(launcher: &Launcher, prof: &Profile) -> Result<()> {
    match launcher.profile_libraries(prof) {
        Ok(libs) => {
            for w in &libs.warnings {
                eprintln!("warning: {w}");
            }
        }
        Err(LauncherError::NotInstalled(_)) => {
            eprintln!(
                "The version is not installed yet; the override is checked when it is (`ferrite profile install`)."
            );
            return Ok(());
        }
        Err(e) => return Err(e.into()),
    }
    for probe in launcher.probe_library_downloads(prof) {
        if let Err(e) = &probe.result {
            eprintln!(
                "warning: {} cannot be downloaded from {}: {e}; the launch will fail until it can (try --repo)",
                probe.name, probe.url
            );
        }
    }
    Ok(())
}

fn list(launcher: &Launcher, prof: &Profile) -> Result<()> {
    let libs = match launcher.profile_libraries(prof) {
        Ok(libs) => libs,
        Err(LauncherError::NotInstalled(_)) if !prof.library_overrides.is_empty() => {
            eprintln!(
                "{} is not installed yet, so its libraries are not known (`ferrite profile install`).",
                prof.name
            );
            print_overrides(prof);
            return Ok(());
        }
        Err(e) => return Err(e.into()),
    };
    println!("Libraries of {} ({}):", prof.name, libs.version_id);
    for l in &libs.libraries {
        println!("{} {}", if l.changed { "*" } else { " " }, l.name);
    }
    if !libs.changes.is_empty() {
        println!("Changed by the overrides:");
        for c in &libs.changes {
            println!("  {c}");
        }
    }
    print_overrides(prof);
    for w in &libs.warnings {
        eprintln!("warning: {w}");
    }
    Ok(())
}

fn print_overrides(prof: &Profile) {
    if prof.library_overrides.is_empty() {
        println!("No library overrides.");
        return;
    }
    println!("Overrides:");
    for o in &prof.library_overrides {
        println!("  {o}");
    }
}
