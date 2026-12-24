//! Moving from other launchers.
//!
//! - [`launchers`]: find the launchers on this computer and read what their
//!   instances are made of.
//! - [`survey`]: what is in an instance, and what of it is not taken over.
//! - [`copy`]: copy it, without ever leaving half of it behind.
//! - [`version`]: what a version id, and a loader's name, stand for.
//! - [`java`]: which Java settings are taken over.
//! - [`places`]: the system's folders in which launchers are looked for.
//! - [`sqlite`], [`text`]: the formats their files are in.

pub mod copy;
pub mod java;
pub mod launchers;
pub mod places;
pub mod sqlite;
pub mod survey;
pub mod text;
pub mod version;
