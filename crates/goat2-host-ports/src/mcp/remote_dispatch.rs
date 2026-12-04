//! Pre-reservation checks of the remote dispatch MCP paths (moved from goat2-host
//! `mcp/remote_dispatch.rs`, PART_HOT Wave 2 W2-ports): the router runs them before it reserves a
//! `clientRequestId`; the rest of `remote_dispatch` is host side.

use goat2_contracts::limits::BLOB_THRESHOLD_BYTES;
use goat2_contracts::{StartMode, ThreadKind};

// The /mesh/rpc wire types and the PeerDialer transport abstraction (goat2-host-peer), as at the old path.
pub use goat2_host_peer::rpc::*;

use crate::api::{
    Caller, ErrorCode, OriginReportArgs, ReportDeliveryMode, SurfaceResult, TaskCreateArgs,
    ThreadLaunchArgs, ThreadSendArgs,
};

/// Maximum UTF-16 code units permitted for an `origin.report` summary (v1 `origin.ts`).
pub const MAX_ORIGIN_REPORT_SUMMARY_UTF16: usize = 4_000;

// ------------------------------------------------------------------ Validation helpers

pub fn valid_id_token(s: &str) -> bool {
    let trimmed = s.trim();
    !trimmed.is_empty()
        && s.encode_utf16().count() <= 256
        && !s.chars().any(char::is_control)
        && !s.contains(['\u{2028}', '\u{2029}'])
}

/// Pre-reservation validation & depth check for `thread.launch` (runs in `mcp/mod.rs` before
/// reserving `clientRequestId`).
#[allow(clippy::result_large_err)]
pub fn precheck_thread_launch(
    caller: &Caller,
    args: &ThreadLaunchArgs,
) -> Result<(), SurfaceResult> {
    if caller.kind == ThreadKind::Worker {
        return Err(SurfaceResult::err(
            ErrorCode::PermissionDenied,
            "depth_limit",
            "a worker thread cannot launch threads (depth 1)",
            false,
        ));
    }
    let title = args.title.trim();
    if title.is_empty() || title.chars().count() > 200 {
        return Err(SurfaceResult::err(
            ErrorCode::InvalidRequest,
            "invalid_params",
            "title must be 1 to 200 characters",
            false,
        ));
    }
    if args.host.as_deref().is_some_and(|h| h.trim().is_empty()) {
        return Err(SurfaceResult::err(
            ErrorCode::InvalidRequest,
            "invalid_params",
            "host must not be blank",
            false,
        ));
    }
    if args
        .client_request_id
        .as_deref()
        .is_some_and(|k| !valid_id_token(k))
    {
        return Err(SurfaceResult::err(
            ErrorCode::InvalidRequest,
            "invalid_params",
            "clientRequestId must be 1 to 256 non-control characters",
            false,
        ));
    }
    if args
        .message
        .as_ref()
        .is_some_and(|m| m.encode_utf16().count() > 120_000)
    {
        return Err(SurfaceResult::err(
            ErrorCode::InvalidRequest,
            "payload_too_large",
            "message exceeds 120000 UTF-16 code units",
            false,
        ));
    }
    if args.report_delivery == Some(ReportDeliveryMode::Inbox) {
        return Err(SurfaceResult::err(
            ErrorCode::Unavailable,
            "not_available",
            "reportDelivery 'inbox' is not available yet; use 'wake' or 'none'",
            false,
        ));
    }
    Ok(())
}

/// Pre-reservation validation & depth check for `task.create`.
#[allow(clippy::result_large_err)]
pub fn precheck_task_create(caller: &Caller, args: &TaskCreateArgs) -> Result<(), SurfaceResult> {
    if args.mode == Some(StartMode::Wait)
        && crate::mcp::code_run::current_active_code_cell().is_some()
    {
        return Err(SurfaceResult::err(
            ErrorCode::InvalidRequest,
            "wait_forbidden",
            "mode 'wait' is forbidden for task.create inside an active goat_run code cell; use mode 'async' and let GOAT wake you.",
            false,
        ));
    }
    if caller.kind == ThreadKind::Worker {
        return Err(SurfaceResult::err(
            ErrorCode::PermissionDenied,
            "depth_limit",
            "a worker thread cannot start children (depth 1)",
            false,
        ));
    }
    if args.task.trim().is_empty() {
        return Err(SurfaceResult::err(
            ErrorCode::InvalidRequest,
            "invalid_params",
            "task is empty",
            false,
        ));
    }
    if args.task.len() > BLOB_THRESHOLD_BYTES {
        return Err(SurfaceResult::err(
            ErrorCode::InvalidRequest,
            "payload_too_large",
            "task is larger than 64 KB",
            false,
        ));
    }
    if args
        .client_request_id
        .as_deref()
        .is_some_and(|k| !valid_id_token(k))
    {
        return Err(SurfaceResult::err(
            ErrorCode::InvalidRequest,
            "invalid_params",
            "clientRequestId must be 1 to 256 non-control characters",
            false,
        ));
    }
    let target_host = args.target.as_ref().and_then(|t| t.host.as_deref());
    if args.host.as_deref().is_some_and(|h| h.trim().is_empty())
        || target_host.is_some_and(|h| h.trim().is_empty())
    {
        return Err(SurfaceResult::err(
            ErrorCode::InvalidRequest,
            "invalid_params",
            "host must not be blank",
            false,
        ));
    }
    if let (Some(a), Some(b)) = (args.host.as_deref(), target_host)
        && a.trim() != b.trim()
    {
        return Err(SurfaceResult::err(
            ErrorCode::InvalidRequest,
            "invalid_params",
            "Conflicting host and target.host values",
            false,
        ));
    }
    if let (Some(host_str), Some(machine)) = (
        args.host.as_deref().or(target_host).map(str::trim),
        args.machine.as_ref(),
    ) && host_str != machine.node_id
        && host_str != machine.name
    {
        return Err(SurfaceResult::err(
            ErrorCode::InvalidRequest,
            "invalid_params",
            "Conflicting host and machine values",
            false,
        ));
    }
    Ok(())
}

/// Pre-reservation validation for `thread.send`.
#[allow(clippy::result_large_err)]
pub fn precheck_thread_send(args: &ThreadSendArgs) -> Result<(), SurfaceResult> {
    if args.host.as_deref().is_some_and(|h| h.trim().is_empty()) {
        return Err(SurfaceResult::err(
            ErrorCode::InvalidRequest,
            "invalid_params",
            "host must not be blank",
            false,
        ));
    }
    if args.text.len() > BLOB_THRESHOLD_BYTES {
        return Err(SurfaceResult::err(
            ErrorCode::InvalidRequest,
            "payload_too_large",
            "text is larger than 64 KB",
            false,
        ));
    }
    if args
        .client_request_id
        .as_deref()
        .is_some_and(|k| !valid_id_token(k))
    {
        return Err(SurfaceResult::err(
            ErrorCode::InvalidRequest,
            "invalid_params",
            "clientRequestId must be 1 to 256 non-control characters",
            false,
        ));
    }
    Ok(())
}

/// Pre-reservation validation for `origin.report`.
#[allow(clippy::result_large_err)]
pub fn precheck_origin_report(args: &OriginReportArgs) -> Result<(), SurfaceResult> {
    let summary = args.summary.trim();
    if summary.is_empty() || summary.encode_utf16().count() > MAX_ORIGIN_REPORT_SUMMARY_UTF16 {
        return Err(SurfaceResult::err(
            ErrorCode::InvalidRequest,
            "invalid_params",
            "summary must be 1 to 4000 characters",
            false,
        ));
    }
    if args
        .client_request_id
        .as_deref()
        .is_some_and(|k| !valid_id_token(k))
    {
        return Err(SurfaceResult::err(
            ErrorCode::InvalidRequest,
            "invalid_params",
            "clientRequestId must be 1 to 256 non-control characters",
            false,
        ));
    }
    Ok(())
}
