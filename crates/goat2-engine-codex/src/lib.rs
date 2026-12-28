//! Codex app-server driver for the GOAT 2 host. One `codex app-server` process per thread.
//!
//! Wire types are hand-written for the subset GOAT uses and checked against the pinned schema in
//! `schema/codex-0.180.0/` (see `PROVENANCE.md`). Unknown notifications and fields are skipped;
//! unknown server requests get JSON-RPC error -32601 so Codex never waits for an answer.

pub mod approvals;
pub mod attachments;
pub mod auth;
mod auth_callback;
pub mod capabilities;
pub mod compaction;
pub mod context;
pub mod contract;
pub mod detail;
pub mod engine;
pub mod home_layout;
pub mod hooks;
pub mod items;
mod launch_control;
mod log_files;
pub mod output;
pub mod probe;
pub mod process;
mod program_fallback;
pub mod protocol;
pub mod realtime;
mod reset_credits;
mod reset_text;
mod retry;
pub mod runtime;
mod state_rebuild;
pub mod state_volume;
pub mod subagent_config;
pub mod subagents;
pub mod text_generation;
pub mod transcript;
pub mod transport;
pub mod usage;
pub mod windows_program;
mod workspace_trust;
#[cfg(test)]
mod workspace_trust_tests;

pub use engine::{CodexEngineFactory, CodexEngineOptions, CodexSession};
pub use workspace_trust::WorkspaceTrust;

/// The codex version whose schema is pinned in `schema/`.
pub const CODEX_SCHEMA_VERSION: &str = "0.180.0";
