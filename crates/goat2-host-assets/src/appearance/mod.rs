//! Host-owned appearance persistence and CSS sanitizer (moved from goat2-host-core, P16-1).

pub mod client_patch;
pub mod sanitizer;
pub mod store;

pub use client_patch::AppearanceUpdateError;
pub use store::{AppearanceStore, KeybindingsSaveError};
