//! Board refusals as surface errors: the board's code is the reason, its body the details.

use goat2_contracts::BoardErrorCode;
use goat2_host_ports::board::BoardServiceError;
use serde_json::{Value, json};

use crate::api::{ErrorCode, SurfaceError, SurfaceResult};

use super::access::Access;

/// The surface error for a refused board call. A post's `attachment_rejected` adds where board
/// attachments come from: the owner thread's uploads (a member's own uploads are not copied).
pub(super) fn surface(error: BoardServiceError, post_by: Option<&Access>) -> SurfaceResult {
    let mut body = *error.body;
    let (code, retryable) = category(body.code);
    let reason = serde_json::to_value(body.code)
        .ok()
        .and_then(|value| value.as_str().map(str::to_owned))
        .unwrap_or_else(|| "board_error".to_owned());
    let mut details = serde_json::to_value(&body).unwrap_or(Value::Null);
    if body.code == BoardErrorCode::AttachmentRejected
        && let Some(access) = post_by.filter(|access| !access.is_owner())
    {
        body.message = format!(
            "{} Board attachments must be uploads of the board owner's thread {}; a member's own uploads are not copied to the board. Post the file's path or its text instead.",
            body.message, access.owner
        );
        details["message"] = json!(body.message);
        details["boardOwnerThreadId"] = json!(access.owner);
    }
    SurfaceError::new(code, reason, body.message, retryable)
        .with_details(details)
        .into()
}

fn category(code: BoardErrorCode) -> (ErrorCode, bool) {
    use BoardErrorCode as B;
    match code {
        B::NotFound => (ErrorCode::NotFound, false),
        B::NotMember | B::Forbidden | B::HistoryBlocked => (ErrorCode::PermissionDenied, false),
        B::InvalidInput | B::PayloadTooLarge | B::AttachmentRejected | B::CursorAhead => {
            (ErrorCode::InvalidRequest, false)
        }
        B::IdempotencyConflict | B::PlanConflict | B::StaleMembership => {
            (ErrorCode::Conflict, false)
        }
        B::EventCompacted
        | B::CursorExpired
        | B::EpochMismatch
        | B::Tombstoned
        | B::ReadOnly
        | B::CrossedDeadlock
        | B::NestedWait => (ErrorCode::FailedPrecondition, false),
        B::HopLimit | B::LoopDetected => (ErrorCode::ResourceExhausted, false),
        B::Cooldown | B::RateLimited | B::BroadcastDenied => (ErrorCode::ResourceExhausted, true),
        // A post retried with the same clientRequestId cannot write twice.
        B::Busy | B::Io => (ErrorCode::Unavailable, true),
    }
}
