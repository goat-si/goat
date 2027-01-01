//! GOAT 2 Claude driver: drives the `claude` CLI over its stream-json control protocol and
//! implements `goat2-engine-api`. Behaviour is lifted from GOAT v1's `ClaudeAdapterV2`; see each
//! module's header for the v1 sources and `docs/PROVENANCE.md`.
#![cfg_attr(not(test), deny(clippy::unwrap_used, clippy::expect_used))]

pub mod auth;
mod auto_memory;
pub mod capabilities;
pub mod catalog;
pub mod engine;
mod fence;
pub mod gemini_wire;
pub mod items;
pub mod launch;
mod model_infer;
pub mod models;
pub mod pre_compaction;
pub mod probe;
pub mod process;
pub mod project_mcp;
pub mod protocol;
mod session_removal;
mod skill_dispatch;
pub mod skills;
pub mod text_generation;
pub mod usage;
pub mod util;
mod windows_cwd;
pub mod windows_program;

pub use capabilities::claude_capabilities;
pub use engine::{
    AttachmentResolver, ClaudeCliFacts, ClaudeEngineFactory, ClaudeEngineOptions, ClaudeSession,
    MAX_IDLE_PIN, TaskOutput, WorkflowAgent, WorkflowAgentState, WorkflowPhaseCounts,
    WorkflowSnapshot,
};
pub use goat2_engine_api::WorkspaceTrust;
pub use launch::{LaunchOptions, PermissionMode};
pub use protocol::ContextUsageDetail;

#[cfg(all(test, unix))]
#[path = "../../goat2-engine-acp/tests/support/script.rs"]
mod test_script;
