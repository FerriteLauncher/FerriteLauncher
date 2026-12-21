//! Templates on disk, one JSON file each.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use ferrite_paths::Layout;
use ferrite_profile::ModLoader;

use crate::{Template, TemplateError};

#[derive(Debug, thiserror::Error)]
pub enum TemplatesError {
    #[error("I/O error on {path}")]
    Io {
        path: PathBuf,
        #[source]
        source: io::Error,
    },
    #[error("template file {path} is corrupt")]
    Corrupt {
        path: PathBuf,
        #[source]
        source: serde_json::Error,
    },
    #[error("template file {path} names a different id ({found:?})")]
    IdMismatch { path: PathBuf, found: String },
    #[error(transparent)]
    Invalid(#[from] TemplateError),
    #[error("no template {0:?}")]
    NotFound(String),
    #[error("a template named {0:?} already exists")]
    NameTaken(String),
}

type Result<T, E = TemplatesError> = std::result::Result<T, E>;

/// All readable templates, plus the files that could not be read.
#[derive(Debug, Default)]
pub struct TemplateList {
    /// Sorted by name (ignoring case).
    pub templates: Vec<Template>,
    /// Files that are unreadable, corrupt or invalid; left untouched.
    pub problems: Vec<(PathBuf, TemplatesError)>,
}

/// Reads and writes templates under one launcher root.
#[derive(Debug, Clone)]
pub struct TemplateStore {
    layout: Layout,
}

impl TemplateStore {
    pub fn new(layout: Layout) -> Self {
        Self { layout }
    }

    /// Read every template.
    pub fn list(&self) -> Result<TemplateList> {
        let dir = self.layout.templates_dir();
        let entries = match fs::read_dir(&dir) {
            Ok(e) => e,
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(TemplateList::default()),
            Err(source) => return Err(TemplatesError::Io { path: dir, source }),
        };
        let mut list = TemplateList::default();
        for entry in entries {
            let entry = entry.map_err(|source| TemplatesError::Io {
                path: dir.clone(),
                source,
            })?;
            let path = entry.path();
            let Some(id) = template_id_of(&path) else {
                continue;
            };
            match read_template(&path, &id) {
                Ok(t) => list.templates.push(t),
                Err(e) => list.problems.push((path, e)),
            }
        }
        list.templates.sort_by_key(|t| t.name.to_lowercase());
        Ok(list)
    }

    /// The template with this exact id.
    pub fn get(&self, id: &str) -> Result<Template> {
        if !ferrite_profile::is_valid_profile_id(id) {
            return Err(TemplatesError::NotFound(id.to_owned()));
        }
        let path = self.layout.template_file(id);
        if !path.exists() {
            return Err(TemplatesError::NotFound(id.to_owned()));
        }
        read_template(&path, id)
    }

    /// Find a template by id, or else by name (ignoring case).
    pub fn find(&self, key: &str) -> Result<Template> {
        match self.get(key) {
            Err(TemplatesError::NotFound(_)) => {}
            other => return other,
        }
        self.list()?
            .templates
            .into_iter()
            .find(|t| t.name.eq_ignore_ascii_case(key.trim()))
            .ok_or_else(|| TemplatesError::NotFound(key.to_owned()))
    }

    /// Create an empty template named `name`.
    pub fn create(&self, name: &str, loader: Option<ModLoader>) -> Result<Template> {
        self.insert(Template::new(String::new(), name, loader))
    }

    /// Store `template` as a new one: it gets an id from its name and
    /// the time of creation; its own id is ignored.
    pub fn insert(&self, mut template: Template) -> Result<Template> {
        template.name = template.name.trim().to_owned();
        ferrite_profile::validate_name(&template.name).map_err(TemplateError::from)?;
        template.id =
            ferrite_profile::unique_id(&template.name, |id| self.layout.template_file(id).exists());
        template.created_at = now_unix();
        self.save(&template)?;
        Ok(template)
    }

    /// Save a template that already has an id. It is validated, and its
    /// name must stay unique among templates.
    pub fn save(&self, template: &Template) -> Result<()> {
        template.validate()?;
        let others = self.list()?;
        if others
            .templates
            .iter()
            .any(|t| t.id != template.id && t.name.eq_ignore_ascii_case(template.name.trim()))
        {
            return Err(TemplatesError::NameTaken(template.name.clone()));
        }
        let bytes = serde_json::to_vec_pretty(template).expect("serializable");
        write_atomic(&self.layout.template_file(&template.id), &bytes)
    }

    /// Delete the template `key` and return it.
    pub fn delete(&self, key: &str) -> Result<Template> {
        let template = self.find(key)?;
        let path = self.layout.template_file(&template.id);
        fs::remove_file(&path).map_err(|source| TemplatesError::Io { path, source })?;
        Ok(template)
    }
}

fn now_unix() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

fn template_id_of(path: &Path) -> Option<String> {
    if path.extension()? != "json" {
        return None;
    }
    let stem = path.file_stem()?.to_str()?;
    ferrite_profile::is_valid_profile_id(stem).then(|| stem.to_owned())
}

fn read_template(path: &Path, id: &str) -> Result<Template> {
    let bytes = fs::read(path).map_err(|source| TemplatesError::Io {
        path: path.to_path_buf(),
        source,
    })?;
    let template: Template =
        serde_json::from_slice(&bytes).map_err(|source| TemplatesError::Corrupt {
            path: path.to_path_buf(),
            source,
        })?;
    if template.id != id {
        return Err(TemplatesError::IdMismatch {
            path: path.to_path_buf(),
            found: template.id,
        });
    }
    template.validate()?;
    Ok(template)
}

fn write_atomic(path: &Path, bytes: &[u8]) -> Result<()> {
    let io_err = |source| TemplatesError::Io {
        path: path.to_path_buf(),
        source,
    };
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).map_err(io_err)?;
    }
    let tmp = path.with_extension("json.ferrite-part");
    fs::write(&tmp, bytes).map_err(io_err)?;
    fs::rename(&tmp, path).map_err(io_err)
}
