//! Mods that come from the project their author develops them in.
//!
//! A [`ModProject`] names a folder with the source of a mod, the command that
//! builds it and where the jar is then ([`JarPattern`]). [`build`] runs the
//! command and finds the jar. [`look`] says whether the source changed since
//! the last build, which only a project under version control with git can
//! tell ([`ferrite_git::Contents`]).
//!
//! The projects of a profile are kept by [`ModProjects`], outside of its game
//! directory. The command runs as the user, without the game's sandbox, so
//! nothing but the user may say what it is: no modpack, template or git
//! history has one in it, and a game that is kept to its own files cannot
//! write here.

use std::fs::{self, File};
use std::io::{self, BufWriter, Write as _};
use std::path::{Path, PathBuf};

use ferrite_git::{Contents, Git, GitError};
use ferrite_mods::ModLoader;
use ferrite_process::shell::{self, Ended};

mod jar;
mod model;
mod output;
mod store;
mod suggest;

pub use jar::{BuiltJar, JarPattern, PatternError};
pub use model::{Built, ModProject, ProjectSettings};
pub use output::what_failed;
pub use store::ModProjects;
pub use suggest::{Suggestion, suggest};

#[derive(Debug, thiserror::Error)]
pub enum ProjectError {
    #[error("I/O error on {path}")]
    Io {
        path: PathBuf,
        #[source]
        source: io::Error,
    },
    #[error("the list of mod projects {path} is damaged")]
    Damaged {
        path: PathBuf,
        #[source]
        source: serde_json::Error,
    },
    #[error("the list of mod projects {0} was written by a newer Ferrite")]
    Newer(PathBuf),
    #[error("there is no mod project {0:?}")]
    NotFound(String),
    #[error("several mod projects are named {0:?}; use the id")]
    Ambiguous(String),
    #[error("{0} is in the list already, with the same jar")]
    Twice(PathBuf),
    #[error("the folder of a mod project has to be given as a whole path: {0}")]
    NotAbsolute(PathBuf),
    #[error("there is no folder {0}")]
    NoFolder(PathBuf),
    #[error("a mod project needs the command that builds it")]
    NoCommand,
    #[error("the command has to be one line")]
    CommandLines,
    #[error("where the jar is")]
    Pattern(#[from] PatternError),
    #[error("the build command of {0} could not be started")]
    Start(String, #[source] io::Error),
    #[error("the build of {name} failed{}", code.map(|c| format!(" (exit code {c})")).unwrap_or_default())]
    Failed {
        name: String,
        code: Option<i32>,
        /// The lines of its output that say why, as far as that can be told.
        why: Vec<String>,
    },
    #[error("the build was cancelled")]
    Cancelled,
    #[error("there is no jar {pattern} in {folder} after the build")]
    NoJar { pattern: String, folder: PathBuf },
    #[error("{file} is not a mod for {loader}{}", match others.as_slice() {
        [] => String::new(),
        others => format!(", but for {}", others.join(" / ")),
    })]
    OtherLoader {
        file: String,
        loader: &'static str,
        others: Vec<&'static str>,
    },
    #[error("{file} cannot be read: {why}")]
    Unreadable { file: String, why: String },
    #[error("only the jar with the source was found ({0}), not the mod")]
    OnlySources(String),
    #[error("the build made several jars that could be the mod: {}. Say which one, for example with {example}", files.join(", "))]
    SeveralJars { files: Vec<String>, example: String },
}

type Result<T, E = ProjectError> = std::result::Result<T, E>;

fn io_at(path: &Path) -> impl FnOnce(io::Error) -> ProjectError + '_ {
    move |source| ProjectError::Io {
        path: path.to_owned(),
        source,
    }
}

/// What can be told about the source of a project.
#[derive(Debug)]
pub enum Source {
    /// Nothing changed since the last build.
    Same,
    /// Something did, or it was never built.
    Changed,
    /// It is not under version control, so changes are not noticed.
    NotManaged,
    /// Git could not say.
    Unknown(GitError),
}

/// Whether the source of `project` changed since its last build. Files in
/// the folders `without` do not count.
pub fn look(git: &Git, project: &ModProject, without: &[PathBuf]) -> Source {
    match Contents::read(git, &project.settings.folder, without) {
        Ok(None) => Source::NotManaged,
        Ok(Some(now)) => {
            let built = project.built.as_ref();
            match built.is_some_and(|b| b.source.contains(&now.tree)) {
                true => Source::Same,
                false => Source::Changed,
            }
        }
        Err(e) => Source::Unknown(e),
    }
}

/// Runs the command of a project and finds the jar that it makes.
pub struct Build<'a> {
    pub git: &'a Git,
    pub project: &'a ModProject,
    pub loader: ModLoader,
    /// Folders whose files are no part of the source, like a game directory in
    /// the project.
    pub without: &'a [PathBuf],
    /// Gets all that the command writes, in place of what is in it.
    pub log: &'a Path,
}

/// What a build made.
#[derive(Debug)]
pub struct Made {
    pub jar: BuiltJar,
    /// What [`Built::source`] holds for it.
    pub source: Vec<String>,
}

impl Build<'_> {
    /// Run the command and find the jar. Nothing but the log changes outside
    /// of the project. See [`shell::run`] for `cancelled`.
    pub fn run(
        &self,
        cancelled: Option<&dyn Fn() -> bool>,
        on_line: &mut dyn FnMut(&str),
    ) -> Result<Made> {
        let settings = &self.project.settings;
        let name = self.project.title();
        if !settings.folder.is_dir() {
            return Err(ProjectError::NoFolder(settings.folder.clone()));
        }
        let pattern = JarPattern::parse(&settings.jar)?;
        if let Some(dir) = self.log.parent() {
            fs::create_dir_all(dir).map_err(io_at(dir))?;
        }
        let log = File::create(self.log).map_err(io_at(self.log))?;
        let mut log = BufWriter::new(log);
        // What changes from here on counts for the next build. That git cannot
        // tell is said when it is asked for changes.
        let contents = || Contents::read(self.git, &settings.folder, self.without).ok();
        let before = contents().flatten();
        let jars = pattern.before(&settings.folder);
        let _ = writeln!(log, "{}> {}", settings.folder.display(), settings.command);
        let mut tail = output::Tail::default();
        let ended = shell::run(
            &settings.command,
            &settings.folder,
            cancelled,
            &mut |line| {
                // The build matters more than its log.
                let _ = writeln!(log, "{line}");
                tail.push(line);
                on_line(line);
            },
        );
        let _ = log.flush();
        match ended.map_err(|e| ProjectError::Start(name.clone(), e))? {
            Ended::Cancelled => return Err(ProjectError::Cancelled),
            Ended::Exited(status) if !status.success() => {
                return Err(ProjectError::Failed {
                    name,
                    code: status.code(),
                    why: what_failed(tail.lines()),
                });
            }
            Ended::Exited(_) => {}
        }
        let jar = pattern.newest(&settings.folder, self.loader, &jars)?;
        let mut source = Vec::new();
        if let Some(before) = before {
            // Where the repository does not leave out what a build makes, the
            // new files would look like a change each time.
            if let Some(after) = contents().flatten() {
                if after.tree != before.tree && after.differs_in_new_files_only(&before) {
                    source.push(after.tree);
                }
            }
            source.push(before.tree);
        }
        Ok(Made { jar, source })
    }
}

#[cfg(test)]
mod tests;
