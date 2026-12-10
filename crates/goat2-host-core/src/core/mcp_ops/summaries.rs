//! Thread, project and card JSON summaries, schedule conversion and runtime mode ranks.

use super::*;

pub(super) use goat2_host_ports::core::mcp_ops::{
    card_json, convert_notification_policy, convert_schedule_trigger, normalize_runtime_mode,
    project_summary_json, runtime_mode_rank, schedule_error_to_surface,
};
pub(super) use goat2_host_ports::scheduled_tasks::derive_schedule_title;
/// Room a `child.started` or `input.accepted` line needs besides its task text (ids, keys,
/// field names), so a task that passes `thread.start`'s check also fits both lines.
pub(super) const TASK_LOG_LINE_ROOM: usize = 1024;

/// The first non-empty trimmed line of a text, cut cleanly (shared with `thread.search`).
pub(super) use goat2_host_mcp::thread_search::compact_single_line;

/// Compact high-signal summary for `thread.list` / `thread.search` (`detail: "summary"`).
pub(super) fn thread_summary_json(card: &ThreadCard, busy: bool) -> serde_json::Value {
    goat2_host_ports::core::mcp_ops::thread_summary_json(
        card,
        busy,
        compact_single_line,
        SUMMARY_LINE_MAX_CHARS,
    )
}

/// Full thread record for `thread.list` / `thread.search` (`detail: "full"`).
pub(super) fn thread_full_json(card: &ThreadCard, busy: bool) -> serde_json::Value {
    goat2_host_ports::core::mcp_ops::thread_full_json(
        card,
        busy,
        compact_single_line,
        SUMMARY_LINE_MAX_CHARS,
    )
}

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
