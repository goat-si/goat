//! Thread, project and card JSON summaries, schedule conversion and runtime mode ranks.

use super::*;

pub(super) use goat2_host_ports::core::mcp_ops::{
    card_json, normalize_runtime_mode, project_summary_json, schedule_error_to_surface,
};
/// Room a `child.started` or `input.accepted` line needs besides its task text (ids, keys,
/// field names), so a task that passes `thread.start`'s check also fits both lines.
pub(super) const TASK_LOG_LINE_ROOM: usize = 1024;

pub(super) fn inventory_error(error: crate::worktree::inventory::InventoryError) -> SurfaceResult {
    use crate::worktree::inventory::InventoryError;
    match error {
        InventoryError::InvalidRequest(message) => {
            err(ErrorCode::InvalidRequest, "invalid_request", message)
        }
        InventoryError::Unavailable(message) => {
            err(ErrorCode::Unavailable, "projects_unavailable", message)
        }
    }
}
