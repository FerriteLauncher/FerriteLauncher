//! Where mods, resource packs, shaders and modpacks come from.
//!
//! * [`modrinth`] - Modrinth's API, which needs no key.
//! * [`curseforge`] - CurseForge's API, which does.
//!
//! Both implement [`ModProvider`](ferrite_mods::model::ModProvider) and
//! [`PackProvider`](ferrite_packs::model::PackProvider), so what installs
//! a mod or a pack does not know which of the two it came from.

pub mod curseforge;
pub mod modrinth;
