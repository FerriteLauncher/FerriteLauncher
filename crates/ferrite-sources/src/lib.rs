//! Where mods, resource packs, shaders and modpacks come from.
//!
//! * [`modrinth`] - Modrinth's API, which needs no key.
//! * [`curseforge`] - CurseForge's API, which does.
//! * [`details`] - what either tells about one project: the long
//!   description, links, pictures.
//!
//! Both implement [`ModProvider`](ferrite_mods::model::ModProvider) and
//! [`PackProvider`](ferrite_packs::model::PackProvider), so what installs
//! a mod or a pack does not know which of the two it came from.

pub mod curseforge;
pub mod details;
pub mod modrinth;

use ferrite_mods::model::ModLoader;

/// What a search for modpacks asks for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ModpackQuery {
    pub text: String,
    /// Only packs with a version for this Minecraft version; any when
    /// `None`.
    pub game_version: Option<String>,
    /// Only packs for this loader; any when `None`.
    pub loader: Option<ModLoader>,
    pub limit: u32,
    pub offset: u32,
}

impl ModpackQuery {
    pub fn new(text: impl Into<String>) -> Self {
        Self {
            text: text.into(),
            game_version: None,
            loader: None,
            limit: 20,
            offset: 0,
        }
    }
}
