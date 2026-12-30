//! Host-owned appearance persistence and CSS sanitizer (moved from goat2-host-core, P16-1).

pub mod background_image;
pub mod client_patch;
pub mod css_guard;
#[cfg(test)]
mod hooks_tests;
pub mod open_vsx;
pub use goat2_host_kit::appearance_sanitizer as sanitizer;
pub mod store;
mod theme_color;
pub mod vscode_import;

pub use client_patch::AppearanceUpdateError;
pub use store::{AppearanceStore, KeybindingsSaveError};
