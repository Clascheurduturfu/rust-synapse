//! rsyn-core — device layer, Razer USB vendor protocol, config/profile store.
//!
//! Canonical contract types for the whole workspace. See `docs/ARCHITECTURE.md`.
//! Implementation waves: keep public shapes stable; report deviations, don't
//! silently break them.

pub mod commands;
pub mod config;
pub mod device;
pub mod frame;
pub(crate) mod hid;
pub mod keys;
pub mod protocol;
pub mod razer;
pub mod registry;

pub use config::*;
pub use device::*;
pub use keys::KeyCode;
pub use protocol::*;
