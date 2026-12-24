//! Router half of the Part 5 MCP paths (`worktree.status`, `worktree.handoff`, `worktree.restore`,
//! `project.clone`, `project.delete`, `thread.diff`, `queue.promote_to_steer`): the path list, pre-key argument
//! validation and dispatch into `McpHost::dispatch_part5`. The host-backed handlers stay in goat2-host
//! `mcp/part5_ops.rs` (PART_HOT Wave 2 W2-mcp), which re-exports this module.

use serde_json::Value;

use crate::api::{Caller, ErrorCode, SurfaceResult};

// The typed arguments and the repository / target-dir validators live in goat2-host-ports (the router
// validates with them, the host handlers decode and re-check with them).
pub use goat2_host_ports::mcp::part5_ops::*;

/// All canonical Part 5 MCP paths owned by this module.
pub const PART5_PATHS: &[&str] = &[
    "worktree.status",
    "worktree.handoff",
    "worktree.restore",
    "project.clone",
    "project.delete",
    "thread.delete",
    "thread.delete_finished",
    "thread.diff",
    "queue.promote_to_steer",
];

/// Whether `path` belongs to the Part 5 modular ops surface.
pub fn is_part5_path(path: &str) -> bool {
    PART5_PATHS.contains(&path)
}

fn valid_request_key(id: &str) -> bool {
    !id.trim().is_empty() && id.encode_utf16().count() <= 256
}

fn valid_nonblank_id(s: &str) -> bool {
    !s.trim().is_empty() && !s.chars().any(char::is_control) && s.encode_utf16().count() <= 256
}

fn valid_git_ref_input(raw: &str) -> bool {
    let trimmed = raw.trim();
    !trimmed.is_empty()
        && !trimmed.starts_with('-')
        && !trimmed.chars().any(|c| c.is_control() || c.is_whitespace())
        && trimmed.encode_utf16().count() <= 256
}

/// Pre-key validation run by `mcp::Service::call` before reserving any idempotency key.
pub fn validate(path: &str, args: &Value) -> Result<(), String> {
    match path {
        "worktree.status" => {
            let decoded: WorktreeStatusArgs =
                serde_json::from_value(args.clone()).map_err(|e| e.to_string())?;
            if decoded
                .thread_id
                .as_ref()
                .is_some_and(|t| !valid_nonblank_id(t.as_str()))
            {
                return Err("threadId must be a non-empty string".to_owned());
            }
            Ok(())
        }
        "worktree.handoff" => {
            let decoded: WorktreeHandoffArgs =
                serde_json::from_value(args.clone()).map_err(|e| e.to_string())?;
            if !valid_request_key(&decoded.client_request_id) {
                return Err("clientRequestId is required".to_owned());
            }
            if decoded
                .thread_id
                .as_ref()
                .is_some_and(|t| !valid_nonblank_id(t.as_str()))
            {
                return Err("threadId must be a non-empty string".to_owned());
            }
            if decoded
                .branch
                .as_deref()
                .is_some_and(|b| !valid_git_ref_input(b))
            {
                return Err("branch must be a valid non-empty git branch name".to_owned());
            }
            if decoded
                .base_ref
                .as_deref()
                .is_some_and(|r| !valid_git_ref_input(r))
            {
                return Err("baseRef must be a valid non-empty git ref".to_owned());
            }
            Ok(())
        }
        "project.clone" => {
            let decoded: ProjectCloneArgs =
                serde_json::from_value(args.clone()).map_err(|e| e.to_string())?;
            if !valid_request_key(&decoded.client_request_id) {
                return Err("clientRequestId is required".to_owned());
            }
            validate_and_normalize_repository(&decoded.repository)?;
            if let Some(target_dir) = decoded.target_dir.as_deref() {
                validate_target_dir(target_dir)?;
            }
            if decoded
                .title
                .as_deref()
                .is_some_and(|t| t.trim().is_empty() || t.chars().any(char::is_control))
            {
                return Err(
                    "title must be a non-empty string without control characters".to_owned(),
                );
            }
            Ok(())
        }
        "worktree.restore" => {
            let decoded: WorktreeRestoreArgs =
                serde_json::from_value(args.clone()).map_err(|e| e.to_string())?;
            if !valid_request_key(&decoded.client_request_id) {
                return Err("clientRequestId is required".to_owned());
            }
            if decoded
                .thread_id
                .as_ref()
                .is_some_and(|t| !valid_nonblank_id(t.as_str()))
            {
                return Err("threadId must be a non-empty string".to_owned());
            }
            Ok(())
        }
        "project.delete" => {
            let decoded: ProjectDeleteArgs =
                serde_json::from_value(args.clone()).map_err(|e| e.to_string())?;
            if !valid_request_key(&decoded.client_request_id) {
                return Err("clientRequestId is required".to_owned());
            }
            if !valid_nonblank_id(decoded.project_id.as_str()) {
                return Err("projectId is required".to_owned());
            }
            if !decoded.confirm {
                return Err("confirm must be true to delete a project".to_owned());
            }
            Ok(())
        }
        "thread.delete" => {
            let decoded: ThreadDeleteArgs =
                serde_json::from_value(args.clone()).map_err(|e| e.to_string())?;
            if !valid_nonblank_id(decoded.thread_id.as_str())
                || !valid_request_key(&decoded.client_request_id)
                || !decoded.confirm
            {
                return Err("threadId, confirm:true and clientRequestId are required".to_owned());
            }
            Ok(())
        }
        "thread.delete_finished" => {
            let decoded: ThreadDeleteFinishedArgs =
                serde_json::from_value(args.clone()).map_err(|e| e.to_string())?;
            if !valid_request_key(&decoded.client_request_id) {
                return Err("clientRequestId is required".to_owned());
            }
            decoded.check().map_err(str::to_owned)
        }
        "thread.diff" => {
            let decoded: ThreadDiffArgs =
                serde_json::from_value(args.clone()).map_err(|e| e.to_string())?;
            if decoded
                .thread_id
                .as_ref()
                .is_some_and(|t| !valid_nonblank_id(t.as_str()))
            {
                return Err("threadId must be a non-empty string".to_owned());
            }
            if decoded.to_checkpoint.is_some() && decoded.from_checkpoint.is_none() {
                return Err("fromCheckpoint is required when toCheckpoint is set".to_owned());
            }
            if let (Some(from), Some(to)) = (decoded.from_checkpoint, decoded.to_checkpoint)
                && from > to
            {
                return Err("fromCheckpoint must not exceed toCheckpoint".to_owned());
            }
            if decoded
                .max_patch_bytes
                .is_some_and(|n| n == 0 || (n as usize) > MAX_PATCH_BYTES_CAP)
            {
                return Err(format!(
                    "maxPatchBytes must be between 1 and {MAX_PATCH_BYTES_CAP}"
                ));
            }
            Ok(())
        }
        "queue.promote_to_steer" => {
            let decoded: QueuePromoteToSteerArgs =
                serde_json::from_value(args.clone()).map_err(|e| e.to_string())?;
            if !valid_request_key(&decoded.client_request_id) {
                return Err("clientRequestId is required".to_owned());
            }
            if decoded
                .thread_id
                .as_ref()
                .is_some_and(|t| !valid_nonblank_id(t.as_str()))
            {
                return Err("threadId must be a non-empty string".to_owned());
            }
            if !valid_nonblank_id(decoded.queued_run_id.as_str()) {
                return Err("queuedRunId is required".to_owned());
            }
            Ok(())
        }
        _ => Err(format!("Unknown Part 5 path: {path}")),
    }
}

/// Dispatch from `mcp::Service` into `McpHost::dispatch_part5`.
pub async fn dispatch(
    service: &super::Service,
    caller: &Caller,
    path: &str,
    args: Value,
    e: &Value,
) -> SurfaceResult {
    if let Err(message) = validate(path, &args) {
        return super::invalid(e, message);
    }
    match service.host.dispatch_part5(caller, path, args).await {
        Some(result) => result,
        None => SurfaceResult::err(
            ErrorCode::Unavailable,
            "not_supported",
            format!("{path} is not supported on this host"),
            false,
        ),
    }
}
