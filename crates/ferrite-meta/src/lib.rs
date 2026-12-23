//! Data models for the JSON documents published by Mojang for the
//! official launcher. This crate is pure data: it does no I/O.
//!
//! * [`manifest`] - the global list of versions.
//! * [`version`] - the per-version JSON (libraries, arguments, downloads).
//! * [`assets`] - asset indexes.
//! * [`rules`] - which libraries and arguments apply to a computer.
//! * [`maven`] - the names of libraries and the paths they stand for.

pub mod assets;
pub mod manifest;
pub mod maven;
pub mod rules;
pub mod version;

pub use assets::{AssetIndex, AssetObject};
pub use manifest::{ManifestEntry, VersionManifest, VersionType};
pub use version::{
    Argument, ArgumentValue, Arguments, AssetIndexRef, Download, Library, LibraryDownloads,
    VersionJson,
};

/// Default URL of the version manifest.
pub const MANIFEST_URL: &str = "https://piston-meta.mojang.com/mc/game/version_manifest_v2.json";
/// Default base URL for asset objects.
pub const ASSETS_BASE_URL: &str = "https://resources.download.minecraft.net/";
/// Default maven repository for libraries without explicit download info.
pub const LIBRARIES_BASE_URL: &str = "https://libraries.minecraft.net/";

#[derive(Debug, thiserror::Error)]
pub enum MetaError {
    #[error("failed to parse {what}")]
    Parse {
        what: &'static str,
        #[source]
        source: serde_json::Error,
    },
    #[error("version {child} inherits from {expected}, but {got} was given")]
    InheritanceMismatch {
        child: String,
        expected: String,
        got: String,
    },
}
