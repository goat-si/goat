//! The native feed row projector (PRD Part 12, P12-9a): core state in, [RowBatch]es for
//! `apps/mobile/modules/goat-thread-feed` out.
//!
//! A [RowProjector] holds one [crate::StreamScope] (a thread or a GOAT Bot conversation, same code). It reads three
//! inputs and keeps the native feed's rows equal to what they ask for:
//!
//! | input | call | what it changes |
//! |---|---|---|
//! | the caller's structural list ([FeedEntry]) | [RowProjector::set_entries] | rows, their order, fields and committed text |
//! | drained core batches ([crate::ChangeBatch]) | [RowProjector::apply_change_batch] | live text lanes of rows that bind a stream |
//! | index notifications ([crate::IndexNotifications]) | [RowProjector::apply_index_notifications] | `subagent` and `botActivity` rows |
//!
//! Rules:
//! - **Ids**: caller rows are `row:<key>` ([named_row_id]), child cards `child:<list>:<node>:<thread>`, followed
//!   threads `follow:<bot>:<environment>:<thread>:<task>`, unlisted replies `live:<source>:<run>:<item>`; every part is
//!   escaped, so distinct keys never share an id.
//! - **Structure**: a keyed diff of the order. Rows gone, moved (outside a longest run already in order) or changing
//!   kind are removed, then inserted with their lanes; `updateItem` carries fields only, never a lane; lanes change only
//!   through `appendText` / `replaceText`. An unchanged list makes no op.
//! - **Streaming** (P12-3): a core append for a row whose shown lane holds exactly that stream's text becomes one
//!   `appendText` with the core's own offset and base, and nothing else is looked at. A row with `hide_while_blank` (a
//!   reply that has said nothing yet) is inserted at its first non-blank text and removed if it goes blank again.
//! - **Completion**: `ItemCleared` settles a stream: its row keeps the streamed text until the caller's committed text
//!   is newer than the last streamed text, then shows the committed text (no flash when the completion and the final
//!   text arrive in either order). `SourceReset` settles every stream of the source the same way (a re-stream replaces
//!   it). `ScopeRemoved` makes the projector inert. `ToolOutputFinished` marks the tool row `finished` and it stays so.
//! - **Cards** (P12-4/P12-7): only told lists and bots are re-read, only rows whose card instance changed are rebuilt,
//!   and a running child's answer excerpt is not shown, so its excerpt-only ticks make no op.
//! - **Batches**: ops queue in order, each made against the rows as the ops before it leave them; text ops of one lane
//!   fold until an op names the row. [RowProjector::drain] takes ops within a byte budget. A batch's revision is above
//!   its `fromRevision` and above every revision handed out before, so a stale batch is only ever refused as a gap.
//!   After the native feed refuses a batch, [RowProjector::reset_window] sends the whole window from the revision the
//!   refusal reported; a projector that takes over a view starts with [RowProjector::for_view].
//! - **Seeding**: [RowProjector::seed_streams] takes the core's held streams only when the core queue is drained, so the
//!   next batch starts at that cut; streams the core no longer holds keep their shown text as settled.
//! - **Indexes**: call [RowProjector::apply_index_notifications] after every index change, and
//!   [RowProjector::refresh_cards] after replacing the indexes.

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

/// Indices into `items` forming a longest strictly increasing subsequence of `key(item)`.
pub(super) fn longest_increasing_indices<T>(
    items: &[T],
    mut key: impl FnMut(&T) -> usize,
) -> Vec<usize> {
    let n = items.len();
    if n == 0 {
        return Vec::new();
    }
    let mut tails_val: Vec<usize> = Vec::with_capacity(n);
    let mut tails_idx: Vec<usize> = Vec::with_capacity(n);
    let mut prev = vec![usize::MAX; n];

    for (i, item) in items.iter().enumerate() {
        let v = key(item);
        let at = tails_val.partition_point(|&t| t < v);
        if at > 0 {
            prev[i] = tails_idx[at - 1];
        }
        if at == tails_val.len() {
            tails_val.push(v);
            tails_idx.push(i);
        } else {
            tails_val[at] = v;
            tails_idx[at] = i;
        }
    }

    let mut out = Vec::with_capacity(tails_idx.len());
    let Some(&last_tail) = tails_idx.last() else {
        return out;
    };
    let mut cursor = last_tail;
    while cursor != usize::MAX {
        out.push(cursor);
        cursor = prev[cursor];
    }
    out.reverse();
    out
}
