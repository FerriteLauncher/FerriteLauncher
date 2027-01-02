//! `ferrite mod project ...`: mods that are built from a project of the
//! user's, and building those that changed before a start.

use std::path::PathBuf;

use anyhow::{Context, Result, bail};
use clap::Subcommand;
use ferrite_app::flows::mod_projects::{self as flow, BeforeStartError, BuildEvent, Builds};
use ferrite_launcher::switch::Place;
use ferrite_launcher::{
    Launcher, ModProject, Profile, ProjectBuild, ProjectSettings, ProjectSource, ProjectState,
    suggest_mod_project,
};

use crate::output::note;

#[derive(Subcommand)]
pub enum ProjectAction {
    /// Add the project in a folder as a mod, and build it. It is built again
    /// before each start of the game or the server when git says that its
    /// files changed, committed or not.
    Add {
        /// The folder of the project, where the command runs.
        folder: PathBuf,
        /// The command line that builds it, such as "./gradlew build". It runs
        /// as you, outside of the game's sandbox. Without it, what is usual for
        /// Gradle and Maven is taken.
        #[arg(long, short)]
        command: Option<String>,
        /// Where the jar is then, in the folder, such as "build/libs/*.jar". `*`
        /// stands for any text in a name. Jars with the source are passed over.
        #[arg(long, short)]
        jar: Option<String>,
        /// Build it only with `ferrite mod project build`.
        #[arg(long)]
        no_auto_build: bool,
        #[arg(long)]
        profile: Option<String>,
    },
    /// List the projects, with whether they changed since their last build.
    List {
        #[arg(long)]
        profile: Option<String>,
        /// Print them as JSON.
        #[arg(long)]
        json: bool,
    },
    /// Build projects now and put the jars in the mods folder, whether they
    /// changed or not.
    Build {
        /// Id, name of the mod or the folder, or file name. All by default.
        projects: Vec<String>,
        #[arg(long)]
        profile: Option<String>,
    },
    /// Change how a project is built.
    Set {
        /// Id, name of the mod or the folder, or file name.
        project: String,
        #[arg(long)]
        folder: Option<PathBuf>,
        #[arg(long, short)]
        command: Option<String>,
        #[arg(long, short)]
        jar: Option<String>,
        /// Whether it is built before a start when git says that it changed.
        #[arg(long)]
        auto_build: Option<bool>,
        #[arg(long)]
        profile: Option<String>,
    },
    /// Take a project out of the profile, with its jar. The folder of the
    /// project stays as it is.
    Remove {
        /// Id, name of the mod or the folder, or file name.
        project: String,
        /// Leave the jar in the mods folder, as one added by hand.
        #[arg(long)]
        keep_jar: bool,
        #[arg(long)]
        profile: Option<String>,
    },
}

pub fn run(launcher: &Launcher, action: ProjectAction) -> Result<()> {
    let open = |profile: Option<&str>| {
        launcher
            .profiles()
            .resolve(profile)
            .context("no profile given and none selected (use --profile)")
    };
    match action {
        ProjectAction::Add {
            folder,
            command,
            jar,
            no_auto_build,
            profile,
        } => {
            let profile = open(profile.as_deref())?;
            let folder = whole(folder)?;
            let usual = suggest_mod_project(&folder, launcher.mod_target(&profile)?.loader);
            let (usual_command, usual_jar) = match usual {
                Some(s) => (Some(s.command), Some(s.jar)),
                None => (None, None),
            };
            let settings = ProjectSettings {
                command: command.or(usual_command).context(
                    "this is neither a Gradle nor a Maven project; give the command that builds it with --command",
                )?,
                jar: jar.or(usual_jar).context(
                    "say where the jar is after the build with --jar, for example --jar \"build/libs/*.jar\"",
                )?,
                folder,
                auto_build: !no_auto_build,
            };
            launcher.check_mod_project_folder(&settings.folder)?;
            let project = launcher.mod_projects(&profile.id).add(settings)?;
            println!("Added the project {} to {}.", project.id, profile.name);
            build(launcher, &profile, &project).with_context(|| {
                let id = &project.id;
                format!(
                    "the project is kept; change how it is built with `ferrite mod project set {id}`, try again with `ferrite mod project build {id}`, or take it out with `ferrite mod project remove {id}`"
                )
            })?;
            let states = launcher.look_at_mod_projects(&profile)?;
            let state = states.iter().find(|s| s.project.id == project.id);
            if let Some(ProjectSource::NotManaged) = state.map(|s| &s.source) {
                println!(
                    "Its folder is not under version control with git, so changes are not noticed: build it with `ferrite mod project build {}`.",
                    project.id
                );
            }
            Ok(())
        }
        ProjectAction::List { profile, json } => {
            let profile = open(profile.as_deref())?;
            let states = launcher.look_at_mod_projects(&profile)?;
            if json {
                let projects: Vec<&ModProject> = states.iter().map(|s| &s.project).collect();
                println!("{}", serde_json::to_string_pretty(&projects)?);
                return Ok(());
            }
            println!("Mod projects of {}:", profile.name);
            if states.is_empty() {
                println!("  none yet; add one with `ferrite mod project add <folder>`");
            }
            for state in &states {
                print(state);
            }
            Ok(())
        }
        ProjectAction::Build { projects, profile } => {
            let profile = open(profile.as_deref())?;
            let store = launcher.mod_projects(&profile.id);
            let chosen = match projects.as_slice() {
                [] => store.list()?,
                names => {
                    let found = names.iter().map(|n| store.find(n));
                    found.collect::<Result<Vec<_>, _>>()?
                }
            };
            if chosen.is_empty() {
                bail!(
                    "{} has no mod projects; add one with `ferrite mod project add <folder>`",
                    profile.name
                );
            }
            for project in &chosen {
                build(launcher, &profile, project)?;
            }
            Ok(())
        }
        ProjectAction::Set {
            project,
            folder,
            command,
            jar,
            auto_build,
            profile,
        } => {
            let profile = open(profile.as_deref())?;
            let store = launcher.mod_projects(&profile.id);
            let project = store.find(&project)?;
            let old = project.settings;
            let settings = ProjectSettings {
                folder: folder.map(whole).transpose()?.unwrap_or(old.folder),
                command: command.unwrap_or(old.command),
                jar: jar.unwrap_or(old.jar),
                auto_build: auto_build.unwrap_or(old.auto_build),
            };
            launcher.check_mod_project_folder(&settings.folder)?;
            let project = store.set(&project.id, settings)?;
            println!("Saved the project {}.", project.id);
            let states = launcher.look_at_mod_projects(&profile)?;
            states
                .iter()
                .filter(|s| s.project.id == project.id)
                .for_each(print);
            Ok(())
        }
        ProjectAction::Remove {
            project,
            keep_jar,
            profile,
        } => {
            let profile = open(profile.as_deref())?;
            let gone = launcher.remove_mod_project(&profile, &project, !keep_jar)?;
            println!(
                "Took {} out of {}. Its folder is as it was: {}",
                gone.title(),
                profile.name,
                gone.settings.folder.display()
            );
            Ok(())
        }
    }
}

/// `folder` as it is from everywhere.
fn whole(folder: PathBuf) -> Result<PathBuf> {
    let path = std::path::absolute(&folder);
    path.with_context(|| format!("the folder {} cannot be found", folder.display()))
}

fn print(state: &ProjectState) {
    let p = &state.project;
    let mut notes = Vec::new();
    notes.push(match (&p.built, &state.source) {
        (None, _) => "not built yet".to_owned(),
        (_, ProjectSource::Same) => "up to date".to_owned(),
        (_, ProjectSource::Changed) => "changed since the last build".to_owned(),
        (_, ProjectSource::NotManaged) => "no git, so changes are not noticed".to_owned(),
        (_, ProjectSource::Unknown(e)) => format!("git cannot say whether it changed: {e}"),
    });
    let up_to_date = p.built.is_some() && matches!(state.source, ProjectSource::Same);
    if p.failed_at.is_some() && !up_to_date {
        notes.push("the last build failed".to_owned());
    }
    match state.place {
        Some(Place::Off) => notes.push("off, so not built by itself".to_owned()),
        Some(Place::Missing) => {
            notes.push("its jar is not in the mods folder, so not built by itself".to_owned())
        }
        _ if !p.settings.auto_build => notes.push("not built by itself".to_owned()),
        _ => {}
    }
    println!(
        "  {} {} [{}] ({})",
        p.title(),
        p.version().unwrap_or("-"),
        p.id,
        notes.join("; ")
    );
    println!("      folder:  {}", p.settings.folder.display());
    println!("      command: {}", p.settings.command);
    println!("      jar:     {}", p.settings.jar);
}

fn on_event(e: BuildEvent) {
    match e {
        BuildEvent::CannotTell { title, why } => {
            note!("warning: git cannot say whether {title} changed, so it is built: {why}")
        }
        BuildEvent::Started(p) => note!("Building {} ({})", p.title(), p.settings.command),
        BuildEvent::Line(line) => note!("  {line}"),
        BuildEvent::Done(done) => tell(&done),
    }
}

fn tell(done: &ProjectBuild) {
    let p = &done.project;
    let version = p.version().unwrap_or_default();
    let file = p.file.as_deref().unwrap_or_default();
    match done.unchanged {
        true => note!(
            "Built {} {version}: the jar is the same as before",
            p.title()
        ),
        false => note!("Built {} {version} -> {file}", p.title()),
    }
    let Some(update) = &done.update else { return };
    for l in &update.plan.leaving {
        let version = l.version.as_deref().unwrap_or_default();
        note!("Took out {} {version} {}", l.title, l.file);
    }
    for m in &update.plan.mods {
        note!(
            "Added {} {}, which it needs",
            m.project.title,
            m.version.version_number
        );
    }
    for m in &update.plan.switch_on {
        note!("Switched on {}", m.title);
    }
    for missing in &update.plan.missing {
        note!("warning: {missing}");
    }
    for problem in &update.problems {
        let who = problem.mod_id.as_deref().unwrap_or(&problem.file);
        note!("warning: {who} {}", problem.message());
    }
}

fn build(launcher: &Launcher, profile: &Profile, project: &ModProject) -> Result<()> {
    // Ctrl+C reaches the build too.
    flow::build(launcher, profile, &project.id, None, &on_event)?;
    Ok(())
}

/// Build the projects of `profile` that changed, before its game or server
/// starts, unless the user gave `--no-build`.
pub fn before_start(launcher: &Launcher, profile: &Profile, no_build: bool) -> Result<()> {
    let builds = match no_build {
        true => Builds::None,
        false => Builds::Changed,
    };
    match flow::before_start(launcher, profile, builds, None, &on_event) {
        Ok(()) => Ok(()),
        Err(BeforeStartError::Build(failed)) => {
            let title = failed.project.title();
            Err(anyhow::Error::from(failed.error).context(format!(
                "{title} was not built, so nothing was started (pass --no-build to start with the jar from before)"
            )))
        }
        Err(BeforeStartError::Launcher(e)) => Err(e.into()),
    }
}
