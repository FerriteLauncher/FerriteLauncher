//! Profile templates: a mod loader, modpacks, mods, resource packs, shader packs and
//! a few settings, kept apart from any Minecraft version, to start new
//! profiles from.
//!
//! A template names each mod and pack by its project at its source, never
//! by a file: which file fits depends on the Minecraft version, so it is
//! picked when a profile is made from the template. Only the mods a user
//! added on purpose are kept; the mods they require are looked up again
//! for the version the new profile uses.
//!
//! Templates are stored one JSON file each, `<root>/templates/<id>.json`
//! ([`TemplateStore`]), written like profiles: to a temporary file first,
//! then renamed into place.

mod store;

use std::collections::BTreeMap;
use std::fmt;
use std::str::FromStr;

use ferrite_mods::model::{Channel, ModSource};
use ferrite_profile::{
    ModCheck, ModLoader, NetworkAccess, Profile, ProfileEdit, ProfileError, SandboxChoice,
    SandboxSettings,
};
use serde::{Deserialize, Serialize};

pub use store::{TemplateList, TemplateStore, TemplatesError};

/// Version of the template file format.
pub const SCHEMA_VERSION: u32 = 1;
/// Longest description, in characters.
pub const MAX_DESCRIPTION_LEN: usize = 500;
/// Most items one list of a template may hold.
pub const MAX_ITEMS: usize = 512;
/// Longest project id, slug or title an item may have.
const MAX_FIELD_LEN: usize = 256;

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum TemplateError {
    #[error(transparent)]
    Profile(#[from] ProfileError),
    #[error("unsupported template file version {0}")]
    UnsupportedSchema(u32),
    #[error("invalid template id {0:?}")]
    InvalidId(String),
    #[error("the description is longer than {MAX_DESCRIPTION_LEN} characters")]
    DescriptionTooLong,
    #[error("a template with mods needs a mod loader")]
    ModsWithoutLoader,
    #[error("a template may hold at most {MAX_ITEMS} {0}")]
    TooManyItems(&'static str),
    #[error("an item of the {0} has no usable project id or title")]
    BadItem(&'static str),
    #[error("{title} is in the template twice")]
    Duplicate { title: String },
    #[error("only one shader pack can be in use")]
    SeveralShadersOn,
}

/// The lists a template holds.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum ItemKind {
    Modpack,
    Mod,
    ResourcePack,
    Shader,
}

impl ItemKind {
    pub const ALL: [ItemKind; 4] = [
        ItemKind::Modpack,
        ItemKind::Mod,
        ItemKind::ResourcePack,
        ItemKind::Shader,
    ];

    /// Plural, for messages ("mods", "resource packs", "shader packs").
    pub fn plural(self) -> &'static str {
        match self {
            ItemKind::Modpack => "modpacks",
            ItemKind::Mod => "mods",
            ItemKind::ResourcePack => "resource packs",
            ItemKind::Shader => "shader packs",
        }
    }

    /// Singular, for messages.
    pub fn singular(self) -> &'static str {
        match self {
            ItemKind::Modpack => "modpack",
            ItemKind::Mod => "mod",
            ItemKind::ResourcePack => "resource pack",
            ItemKind::Shader => "shader pack",
        }
    }

    /// The key used on the command line.
    pub fn key(self) -> &'static str {
        match self {
            ItemKind::Modpack => "modpack",
            ItemKind::Mod => "mod",
            ItemKind::ResourcePack => "resource-pack",
            ItemKind::Shader => "shader",
        }
    }
}

impl fmt::Display for ItemKind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.singular())
    }
}

impl FromStr for ItemKind {
    type Err = String;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s.to_ascii_lowercase().as_str() {
            "modpack" | "modpacks" => Ok(ItemKind::Modpack),
            "mod" | "mods" => Ok(ItemKind::Mod),
            "resource-pack" | "resource-packs" | "resourcepack" | "pack" => {
                Ok(ItemKind::ResourcePack)
            }
            "shader" | "shaders" | "shader-pack" => Ok(ItemKind::Shader),
            _ => Err(format!(
                "unknown kind {s:?} (expected modpack, mod, resource-pack or shader)"
            )),
        }
    }
}

fn is_false(b: &bool) -> bool {
    !*b
}

fn is_release(c: &Channel) -> bool {
    *c == Channel::Release
}

/// A mod or pack of a template: a project at its source.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Item {
    pub source: ModSource,
    /// Stable id at the source.
    pub project_id: String,
    /// Readable id at the source; it can change.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub slug: Option<String>,
    pub title: String,
    /// Least stable versions to accept.
    #[serde(default, skip_serializing_if = "is_release")]
    pub channel: Channel,
    /// Address of the project's icon, as the source gave it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub icon_url: Option<String>,
    /// Packs: take versions made for any Minecraft version.
    #[serde(default, skip_serializing_if = "is_false")]
    pub any_version: bool,
    /// Packs: switched on in a new profile (a resource pack in use, or the
    /// shader pack picked).
    #[serde(default, skip_serializing_if = "is_false")]
    pub on: bool,
    /// Modpacks: the mods that are off in a new profile, by
    /// [`ferrite_profile::shared_mod_key`].
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub off: Vec<String>,
    /// Fields written by a newer launcher, kept as they are.
    #[serde(flatten)]
    pub extra: BTreeMap<String, serde_json::Value>,
}

impl Item {
    pub fn new(source: ModSource, project_id: impl Into<String>, title: impl Into<String>) -> Self {
        Self {
            source,
            project_id: project_id.into(),
            slug: None,
            title: title.into(),
            channel: Channel::Release,
            icon_url: None,
            any_version: false,
            on: false,
            off: Vec::new(),
            extra: BTreeMap::new(),
        }
    }

    /// Whether it is the project `id` (an id or slug) at `source`.
    pub fn is(&self, source: ModSource, id: &str) -> bool {
        self.source == source
            && (self.project_id == id
                || self
                    .slug
                    .as_deref()
                    .is_some_and(|s| s.eq_ignore_ascii_case(id)))
    }

    /// Whether `key` names it: its title, slug or project id, ignoring
    /// case, optionally prefixed with its source (`modrinth:sodium`).
    pub fn matches(&self, key: &str) -> bool {
        let key = key.trim();
        let (source, name) = match key.split_once(':') {
            Some((s, rest)) => match s.parse::<ModSource>() {
                Ok(source) => (Some(source), rest),
                Err(_) => (None, key),
            },
            None => (None, key),
        };
        if source.is_some_and(|s| s != self.source) {
            return false;
        }
        self.project_id.eq_ignore_ascii_case(name)
            || self.title.eq_ignore_ascii_case(name)
            || self
                .slug
                .as_deref()
                .is_some_and(|s| s.eq_ignore_ascii_case(name))
    }

    fn validate(&self, kind: ItemKind) -> Result<(), TemplateError> {
        let usable = |s: &str| {
            !s.trim().is_empty() && s.len() <= MAX_FIELD_LEN && !s.chars().any(char::is_control)
        };
        if !usable(&self.project_id)
            || !usable(&self.title)
            || self.slug.as_deref().is_some_and(|s| !usable(s))
        {
            return Err(TemplateError::BadItem(kind.plural()));
        }
        Ok(())
    }
}

/// Settings a new profile gets from a template. Each one left unset
/// keeps the default of a new profile.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Settings {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_memory_mb: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub min_memory_mb: Option<u32>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub jvm_args: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub game_args: Vec<String>,
    #[serde(flatten)]
    pub sandbox: SandboxChoice,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mod_check: Option<ModCheck>,
}

impl Settings {
    pub fn is_empty(&self) -> bool {
        *self == Settings::default()
    }

    /// The settings of `profile` that differ from a new profile's.
    pub fn of_profile(profile: &Profile) -> Self {
        let fresh = Profile::new("x", "x", "x");
        Settings {
            max_memory_mb: profile.max_memory_mb,
            min_memory_mb: profile.min_memory_mb,
            jvm_args: profile.jvm_args.clone(),
            game_args: profile.game_args.clone(),
            sandbox: sandbox_of(&profile.sandbox),
            mod_check: (profile.mod_check != fresh.mod_check).then_some(profile.mod_check),
        }
    }
}

/// What a template says of the sandbox of a profile. A profile that keeps
/// nothing from its games leaves it to the new one. A template holds no
/// rules for the network, so it does not say to follow them.
fn sandbox_of(sandbox: &SandboxSettings) -> SandboxChoice {
    if !sandbox.protection().is_any() && sandbox.real_token {
        return SandboxChoice::default();
    }
    SandboxChoice {
        files: Some(sandbox.files),
        network: Some(match sandbox.network.access {
            NetworkAccess::Rules => NetworkAccess::Allowed,
            access => access,
        }),
        real_token: Some(sandbox.real_token),
    }
}

/// A profile template.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Template {
    #[serde(default = "schema_default")]
    pub schema: u32,
    /// File name stem; never changes, also when the name does.
    pub id: String,
    pub name: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub description: String,
    /// The mod loader new profiles use, at its newest stable version for
    /// their Minecraft version. `None` for vanilla.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub loader: Option<ModLoader>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub modpacks: Vec<Item>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub mods: Vec<Item>,
    /// Resource packs; those that are on come first, highest priority
    /// first.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub resource_packs: Vec<Item>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub shaders: Vec<Item>,
    #[serde(default, skip_serializing_if = "Settings::is_empty")]
    pub settings: Settings,
    /// The Minecraft version the template was made from or last used with.
    /// Only a hint: searches for things to add start there.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub made_for: Option<String>,
    /// Unix time (seconds) it was created.
    #[serde(default)]
    pub created_at: u64,
    /// Fields written by a newer launcher, kept as they are.
    #[serde(flatten)]
    pub extra: BTreeMap<String, serde_json::Value>,
}

fn schema_default() -> u32 {
    SCHEMA_VERSION
}

impl Template {
    pub fn new(id: impl Into<String>, name: impl Into<String>, loader: Option<ModLoader>) -> Self {
        Self {
            schema: SCHEMA_VERSION,
            id: id.into(),
            name: name.into(),
            description: String::new(),
            loader,
            modpacks: Vec::new(),
            mods: Vec::new(),
            resource_packs: Vec::new(),
            shaders: Vec::new(),
            settings: Settings::default(),
            made_for: None,
            created_at: 0,
            extra: BTreeMap::new(),
        }
    }

    pub fn validate(&self) -> Result<(), TemplateError> {
        if self.schema > SCHEMA_VERSION {
            return Err(TemplateError::UnsupportedSchema(self.schema));
        }
        if !ferrite_profile::is_valid_profile_id(&self.id) {
            return Err(TemplateError::InvalidId(self.id.clone()));
        }
        ferrite_profile::validate_name(&self.name)?;
        if self.description.chars().count() > MAX_DESCRIPTION_LEN {
            return Err(TemplateError::DescriptionTooLong);
        }
        if self.loader.is_none() && !(self.mods.is_empty() && self.modpacks.is_empty()) {
            return Err(TemplateError::ModsWithoutLoader);
        }
        for kind in ItemKind::ALL {
            let items = self.items(kind);
            if items.len() > MAX_ITEMS {
                return Err(TemplateError::TooManyItems(kind.plural()));
            }
            for (i, item) in items.iter().enumerate() {
                item.validate(kind)?;
                if items[..i]
                    .iter()
                    .any(|o| o.source == item.source && o.project_id == item.project_id)
                {
                    return Err(TemplateError::Duplicate {
                        title: item.title.clone(),
                    });
                }
            }
        }
        if self.shaders.iter().filter(|s| s.on).count() > 1 {
            return Err(TemplateError::SeveralShadersOn);
        }
        // The settings must make a valid profile.
        let mut probe = Profile::new("probe", "Probe", "latest-release");
        self.profile_edit().apply(&mut probe)?;
        Ok(())
    }

    pub fn items(&self, kind: ItemKind) -> &[Item] {
        match kind {
            ItemKind::Modpack => &self.modpacks,
            ItemKind::Mod => &self.mods,
            ItemKind::ResourcePack => &self.resource_packs,
            ItemKind::Shader => &self.shaders,
        }
    }

    pub fn items_mut(&mut self, kind: ItemKind) -> &mut Vec<Item> {
        match kind {
            ItemKind::Modpack => &mut self.modpacks,
            ItemKind::Mod => &mut self.mods,
            ItemKind::ResourcePack => &mut self.resource_packs,
            ItemKind::Shader => &mut self.shaders,
        }
    }

    /// Add `item` at the end of its list. Returns `false` (and changes
    /// nothing) when the project is already there.
    pub fn add(&mut self, kind: ItemKind, item: Item) -> bool {
        let list = self.items_mut(kind);
        if list
            .iter()
            .any(|o| o.source == item.source && o.project_id == item.project_id)
        {
            return false;
        }
        list.push(item);
        true
    }

    /// Take the project `project_id` at `source` out of the `kind` list.
    pub fn remove(&mut self, kind: ItemKind, source: ModSource, project_id: &str) -> Option<Item> {
        let list = self.items_mut(kind);
        let i = list
            .iter()
            .position(|o| o.source == source && o.project_id == project_id)?;
        Some(list.remove(i))
    }

    /// Items of `kind` that `key` names (see [`Item::matches`]).
    pub fn find(&self, kind: ItemKind, key: &str) -> Vec<&Item> {
        self.items(kind).iter().filter(|i| i.matches(key)).collect()
    }

    /// Change the mod loader. A template without one cannot hold mods or
    /// modpacks, so they are returned and dropped.
    pub fn set_loader(&mut self, loader: Option<ModLoader>) -> Vec<Item> {
        self.loader = loader;
        if loader.is_none() {
            let mut dropped = std::mem::take(&mut self.modpacks);
            dropped.append(&mut self.mods);
            dropped
        } else {
            Vec::new()
        }
    }

    /// Make `project_id` at `source` the shader pack in use (or none).
    pub fn set_shader_on(&mut self, on: Option<(ModSource, &str)>) {
        for s in &mut self.shaders {
            s.on = on.is_some_and(|(src, id)| s.source == src && s.project_id == id);
        }
    }

    /// The settings of a new profile made from the template: its loader
    /// and [`Settings`].
    pub fn profile_edit(&self) -> ProfileEdit {
        let s = &self.settings;
        ProfileEdit {
            loader: Some(self.loader),
            max_memory_mb: s.max_memory_mb.map(Some),
            min_memory_mb: s.min_memory_mb.map(Some),
            jvm_args: (!s.jvm_args.is_empty()).then(|| s.jvm_args.clone()),
            game_args: (!s.game_args.is_empty()).then(|| s.game_args.clone()),
            sandbox: s.sandbox,
            mod_check: s.mod_check,
            ..ProfileEdit::default()
        }
    }

    /// "Fabric · 12 mods · 2 resource packs" and the like.
    pub fn summary(&self) -> String {
        let mut parts = vec![self.loader.map_or("Vanilla", |l| l.name()).to_owned()];
        for kind in ItemKind::ALL {
            let n = self.items(kind).len();
            if n > 0 {
                let what = if n == 1 {
                    kind.singular()
                } else {
                    kind.plural()
                };
                parts.push(format!("{n} {what}"));
            }
        }
        parts.join(" · ")
    }
}

#[cfg(test)]
mod tests;
