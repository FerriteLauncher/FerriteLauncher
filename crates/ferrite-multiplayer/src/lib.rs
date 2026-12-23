//! Multiplayer servers as the game knows them.
//!
//! * [`address`] - the addresses a player types.
//! * [`list`] - the game's list of servers, `servers.dat`.
//! * [`status`] - what a server says about itself: icon, message, players.
//!
//! The server that a profile runs itself is `ferrite-server`'s job.

pub mod address;
pub mod list;
pub mod status;
