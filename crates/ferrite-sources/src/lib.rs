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

use ferrite_mods::model::{ModLoader, ModSource};
use ferrite_net::url::encode_component;

/// What a page on the website of a source is about.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PageOf {
    Mod,
    Modpack,
    ResourcePack,
    Shader,
}

/// The page of the project `id` on the website of its source. The record of
/// something installed has no address, but it has this.
pub fn project_page(source: ModSource, of: PageOf, id: &str, slug: Option<&str>) -> String {
    match source {
        // The name in an address can change, and an id leads there too.
        ModSource::Modrinth => {
            let section = match of {
                PageOf::Mod => "mod",
                PageOf::Modpack => "modpack",
                PageOf::ResourcePack => "resourcepack",
                PageOf::Shader => "shader",
            };
            format!("{}/{section}/{}", modrinth::SITE_URL, encode_component(id))
        }
        ModSource::CurseForge => {
            let section = match of {
                PageOf::Mod => "mc-mods",
                PageOf::Modpack => "modpacks",
                PageOf::ResourcePack => "texture-packs",
                PageOf::Shader => "shaders",
            };
            let site = curseforge::SITE_URL;
            match slug {
                Some(slug) => format!("{site}/minecraft/{section}/{}", encode_component(slug)),
                None => format!("{site}/projects/{}", encode_component(id)),
            }
        }
    }
}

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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pages_of_projects() {
        let page = |source, of, slug| project_page(source, of, "12", slug);
        let (modrinth, curseforge) = (ModSource::Modrinth, ModSource::CurseForge);
        assert_eq!(
            page(modrinth, PageOf::Shader, Some("a")),
            "https://modrinth.com/shader/12"
        );
        assert_eq!(
            page(curseforge, PageOf::ResourcePack, Some("a b")),
            "https://www.curseforge.com/minecraft/texture-packs/a%20b"
        );
        assert_eq!(
            page(curseforge, PageOf::Mod, None),
            "https://www.curseforge.com/projects/12"
        );
        // A record that was tampered with leads nowhere else.
        assert_eq!(
            project_page(modrinth, PageOf::Mod, "../@evil.example/", None),
            "https://modrinth.com/mod/..%2F%40evil.example%2F"
        );
    }
}
