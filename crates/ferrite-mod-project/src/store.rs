//! The mod projects of a profile on the disk.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use ferrite_mods::model::is_safe_jar_name;
use serde::{Deserialize, Serialize};

use crate::model::folder_name;
use crate::{ModProject, ProjectError, ProjectSettings, Result, io_at};

const SCHEMA: u32 = 1;
const FILE: &str = "projects.json";

#[derive(Debug, Serialize, Deserialize)]
struct List {
    schema: u32,
    projects: Vec<ModProject>,
}

/// The mod projects of one profile, in a folder of the launcher's own:
/// `projects.json` and the output of the last build of each.
#[derive(Debug, Clone)]
pub struct ModProjects {
    dir: PathBuf,
}

impl ModProjects {
    pub fn new(dir: impl Into<PathBuf>) -> Self {
        Self { dir: dir.into() }
    }

    fn file(&self) -> PathBuf {
        self.dir.join(FILE)
    }

    /// What the last build of the project `id` wrote.
    pub fn log(&self, id: &str) -> PathBuf {
        self.dir.join(format!("{id}.log"))
    }

    pub fn list(&self) -> Result<Vec<ModProject>> {
        let path = self.file();
        let bytes = match fs::read(&path) {
            Ok(bytes) => bytes,
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
            Err(e) => return Err(io_at(&path)(e)),
        };
        #[derive(Deserialize)]
        struct Version {
            schema: u32,
        }
        let damaged = |source| ProjectError::Damaged {
            path: path.clone(),
            source,
        };
        let version: Version = serde_json::from_slice(&bytes).map_err(damaged)?;
        if version.schema > SCHEMA {
            return Err(ProjectError::Newer(path));
        }
        let list: List = serde_json::from_slice(&bytes).map_err(damaged)?;
        // Ids become file names, and the jar is a file that is replaced.
        let is_sound =
            |p: &ModProject| is_id(&p.id) && p.file.as_deref().is_none_or(is_safe_jar_name);
        match list.projects.iter().find(|p| !is_sound(p)) {
            Some(bad) => {
                let error = format!("the project {:?} has a name that cannot be used", bad.id);
                Err(damaged(serde::de::Error::custom(error)))
            }
            None => Ok(list.projects),
        }
    }

    fn save(&self, projects: Vec<ModProject>) -> Result<()> {
        let path = self.file();
        fs::create_dir_all(&self.dir).map_err(io_at(&self.dir))?;
        let list = List {
            schema: SCHEMA,
            projects,
        };
        let mut bytes = serde_json::to_vec_pretty(&list).expect("serializable");
        bytes.push(b'\n');
        let part = path.with_extension("tmp");
        fs::write(&part, bytes).map_err(io_at(&part))?;
        fs::rename(&part, &path).map_err(io_at(&path))
    }

    /// The project that `key` names, see [`ModProject::matches`].
    pub fn find(&self, key: &str) -> Result<ModProject> {
        let projects = self.list()?;
        if let Some(exact) = projects.iter().find(|p| p.id == key) {
            return Ok(exact.clone());
        }
        let mut found = projects.into_iter().filter(|p| p.matches(key));
        match (found.next(), found.next()) {
            (Some(one), None) => Ok(one),
            (None, _) => Err(ProjectError::NotFound(key.to_owned())),
            _ => Err(ProjectError::Ambiguous(key.to_owned())),
        }
    }

    /// Add a project, which is not built yet.
    pub fn add(&self, settings: ProjectSettings) -> Result<ModProject> {
        let settings = settings.checked()?;
        let mut projects = self.list()?;
        check_twice(&projects, &settings, None)?;
        let project = ModProject {
            id: free_id(&projects, &folder_name(&settings)),
            settings,
            file: None,
            built: None,
            failed_at: None,
            extra: Default::default(),
        };
        projects.push(project.clone());
        self.save(projects)?;
        Ok(project)
    }

    /// Change what the user said about the project `id`. It counts as changed
    /// after that, unless only building by itself was switched.
    pub fn set(&self, id: &str, settings: ProjectSettings) -> Result<ModProject> {
        let settings = settings.checked()?;
        check_twice(&self.list()?, &settings, Some(id))?;
        self.change(id, |p| {
            let same = p.settings.folder == settings.folder
                && p.settings.command == settings.command
                && p.settings.jar == settings.jar;
            if let Some(built) = p.built.as_mut().filter(|_| !same) {
                built.source.clear();
            }
            p.settings = settings;
        })
    }

    /// Change the project `id` as it is on the disk now.
    pub fn change(&self, id: &str, change: impl FnOnce(&mut ModProject)) -> Result<ModProject> {
        let mut projects = self.list()?;
        let found = projects.iter_mut().find(|p| p.id == id);
        let project = found.ok_or_else(|| ProjectError::NotFound(id.to_owned()))?;
        change(project);
        let project = project.clone();
        self.save(projects)?;
        Ok(project)
    }

    /// Take the project `id` off the list. Its folder stays as it is.
    pub fn remove(&self, id: &str) -> Result<ModProject> {
        let mut projects = self.list()?;
        let found = projects.iter().position(|p| p.id == id);
        let at = found.ok_or_else(|| ProjectError::NotFound(id.to_owned()))?;
        let project = projects.remove(at);
        self.save(projects)?;
        let _ = fs::remove_file(self.log(id));
        Ok(project)
    }
}

/// The same jar cannot be in the mods folder twice. Another one of the same
/// folder can: a project can hold several mods.
fn check_twice(
    projects: &[ModProject],
    settings: &ProjectSettings,
    but: Option<&str>,
) -> Result<()> {
    let real = |p: &Path| fs::canonicalize(p).unwrap_or_else(|_| p.to_owned());
    let folder = real(&settings.folder);
    let others = projects.iter().filter(|p| Some(p.id.as_str()) != but);
    let mut same = others.filter(|p| p.settings.jar == settings.jar);
    match same.any(|p| real(&p.settings.folder) == folder) {
        true => Err(ProjectError::Twice(settings.folder.clone())),
        false => Ok(()),
    }
}

fn is_id(id: &str) -> bool {
    let fits = |c: char| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-';
    !id.is_empty() && id.len() <= 80 && id.chars().all(fits)
}

fn free_id(projects: &[ModProject], name: &str) -> String {
    let mut base = String::new();
    for c in name.chars().take(40) {
        match c.to_ascii_lowercase() {
            c if c.is_ascii_alphanumeric() => base.push(c),
            _ if !base.is_empty() && !base.ends_with('-') => base.push('-'),
            _ => {}
        }
    }
    let base = match base.trim_end_matches('-') {
        "" => "mod",
        base => base,
    };
    let numbered = (2..).map(|n| format!("{base}-{n}"));
    std::iter::once(base.to_owned())
        .chain(numbered)
        .find(|id| !projects.iter().any(|p| p.id == *id))
        .expect("some number is free")
}
