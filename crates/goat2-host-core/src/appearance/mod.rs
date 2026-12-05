//! Host-owned appearance persistence, CSS sanitizer, and MCP handlers.

pub mod mcp;
pub mod sanitizer;
pub mod store;

pub use store::{AppearanceStore, KeybindingsSaveError};
