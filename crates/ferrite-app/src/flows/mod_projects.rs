//! Building the mods that come from projects of the user's: before the game
//! or the server starts, those whose source changed, and one when asked.

use std::sync::LazyLock;
use std::time::Duration;

use ferrite_launcher::{
    Launcher, LauncherError, ModProject, ModProjectError, Profile, ProjectBuild, ProjectSource,
};
use ferrite_net::download::CancelToken;

use crate::jobs::KeyedLocks;

/// The folders that something is built in. The game and the server of a
/// profile can start at the same time, and several profiles can have one
/// project.
static BUILDING: LazyLock<KeyedLocks> = LazyLock::new(KeyedLocks::new);

/// Whether projects that changed are built before a start.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Builds {
    Changed,
    /// Start with the jars that are there.
    None,
}

/// What happens during a build, in order.
#[derive(Debug)]
pub enum BuildEvent {
    /// Git could not say whether this project changed, so it is built.
    CannotTell {
        title: String,
        why: String,
    },
    Started(Box<ModProject>),
    /// A line that the command wrote.
    Line(String),
    Done(Box<ProjectBuild>),
}

/// A project that was to be built before a start and was not.
#[derive(Debug, thiserror::Error)]
#[error("{} was not built, so nothing was started", project.title())]
pub struct BuildFailed {
    pub project: ModProject,
    #[source]
    pub error: LauncherError,
}

impl BuildFailed {
    /// What the output says about why.
    pub fn why(&self) -> &[String] {
        why(&self.error)
    }
}

/// The lines of the output that say why a build failed, if that is what
/// `error` is about.
pub fn why(error: &LauncherError) -> &[String] {
    match error {
        LauncherError::ModProject(ModProjectError::Failed { why, .. }) => why,
        _ => &[],
    }
}

pub fn is_cancelled(error: &LauncherError) -> bool {
    matches!(
        error,
        LauncherError::ModProject(ModProjectError::Cancelled) | LauncherError::Cancelled
    )
}

/// Build the project `id` of `profile`, whether it changed or not. See
/// [`Launcher::build_mod_project`] for `cancel`.
pub fn build(
    launcher: &Launcher,
    profile: &Profile,
    id: &str,
    cancel: Option<&CancelToken>,
    on_event: &(dyn Fn(BuildEvent) + Sync),
) -> Result<ProjectBuild, LauncherError> {
    let project = launcher.mod_projects(&profile.id).find(id)?;
    let folder = project.settings.folder.to_string_lossy().into_owned();
    let _only_one = loop {
        if let Some(lock) = BUILDING.try_lock(&folder) {
            break lock;
        }
        if cancel.is_some_and(CancelToken::is_cancelled) {
            return Err(LauncherError::Cancelled);
        }
        std::thread::sleep(Duration::from_millis(100));
    };
    on_event(BuildEvent::Started(Box::new(project)));
    let done = launcher.build_mod_project(profile, id, cancel, &mut |line| {
        on_event(BuildEvent::Line(line.to_owned()));
    })?;
    on_event(BuildEvent::Done(Box::new(done.clone())));
    Ok(done)
}

#[derive(Debug, thiserror::Error)]
pub enum BeforeStartError {
    #[error(transparent)]
    Build(Box<BuildFailed>),
    #[error(transparent)]
    Launcher(#[from] LauncherError),
}

/// Build the projects of `profile` that changed since their last build. The
/// first one that fails ends it: to start with an older jar of it would look
/// like the change does nothing.
pub fn before_start(
    launcher: &Launcher,
    profile: &Profile,
    builds: Builds,
    cancel: Option<&CancelToken>,
    on_event: &(dyn Fn(BuildEvent) + Sync),
) -> Result<(), BeforeStartError> {
    if builds == Builds::None {
        return Ok(());
    }
    for state in launcher.mod_projects_to_build(profile)? {
        let project = state.project;
        if let ProjectSource::Unknown(e) = &state.source {
            on_event(BuildEvent::CannotTell {
                title: project.title(),
                why: crate::Problem::from_error(e).full_text(),
            });
        }
        match build(launcher, profile, &project.id, cancel, on_event) {
            Ok(_) => {}
            Err(e) if is_cancelled(&e) => return Err(LauncherError::Cancelled.into()),
            Err(error) => {
                let failed = BuildFailed { project, error };
                return Err(BeforeStartError::Build(Box::new(failed)));
            }
        }
    }
    Ok(())
}
