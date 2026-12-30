//!   escaped, so distinct keys never share an id.
//!   kind are removed, then inserted with their lanes; `updateItem` carries fields only, never a lane; lanes change only

pub mod board;
mod ids;
mod json;
mod projector;
mod queue;
mod reducer;
mod row;

pub use ids::{child_row_id, follow_row_id, live_row_id, named_row_id};
pub use projector::{
    EntryRow, FeedEntry, FollowTitle, LiveBinding, OpCounts, ProjectionError, ProjectorOptions,
    ProjectorStats, RowProjector, card_work_status, child_card_body, follow_work_status,
    followed_thread_body,
};
pub use queue::{OP_OVERHEAD_BYTES, op_cost, row_fields_payload_metrics, row_payload_metrics};
pub use reducer::FeedReducer;
pub use row::{
    ApprovalDecision, DrainBoundsError, DrainLimits, FeedAppliedBatch, FeedApplyOutcome, FeedRow,
    FeedRowKind, FeedViewCommands, InvalidRow, InvalidRowReason, MAX_SAFE_INTEGER, MediaItem,
    MediaItemKind, MessageAction, PlanItem, PlanItemState, RowBatch, RowBatchDiff, RowBatchInput,
    RowBatchRejection, RowBody, RowOp, RowOpInput, RowPosition, StatusTone, TextLane,
    TextLaneDelta, TextLaneName, TextLaneUpdate, WorkStatus, is_http_url,
};
