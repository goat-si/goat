//! Host-owned appearance persistence, CSS sanitizer, and MCP handlers.

pub mod client_patch;
pub mod mcp;
pub mod sanitizer;
pub mod store;

pub use client_patch::AppearanceUpdateError;
pub use store::{AppearanceStore, KeybindingsSaveError};
