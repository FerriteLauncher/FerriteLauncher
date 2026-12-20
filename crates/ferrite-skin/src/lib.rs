//! Skins and capes.
//!
//! - [`texture`]: reading skin and cape pictures and the conversions the
//!   game applies to them (old 64 x 32 skins, opaque base layer).
//! - [`default_skin`]: the skin the game gives a player without one.
//! - [`render`]: a software renderer of the player model for previews.
//!
//! Nothing here depends on a UI toolkit; the desktop app shows the
//! pictures [`render`] draws, and the command line can save them.

pub mod default_skin;
pub mod render;
pub mod texture;

pub use default_skin::DefaultSkin;
pub use render::{Scene, render};
pub use texture::{CapeTexture, Image, SkinModel, SkinTexture, TextureError};
