//! The Code Mode task-local (moved from goat2-host `mcp/code_run.rs`, PART_HOT Wave 2 W2-ports).
//! The MCP router scopes it around each inner `goat.call` of a `goat_run` cell, and the host's
//! authorization gates read it; it lives in this one crate so both see the same task-local.

use crate::api::ActiveCodeCellCall;

tokio::task_local! {
    /// Per-call Code Mode context bound strictly to the future of one inner `Service::call`
    /// (both parallel reads and serialized writes).
    pub static ACTIVE_CODE_CELL_CALL: ActiveCodeCellCall;
}

/// Clone the task-local `ActiveCodeCellCall` for the current async task, if running inside a
/// `goat_run` cell call. Must be read on the async task BEFORE entering `spawn_blocking`.
pub fn current_active_code_cell() -> Option<ActiveCodeCellCall> {
    ACTIVE_CODE_CELL_CALL.try_with(Clone::clone).ok()
}
