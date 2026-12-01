//! UI WebSocket command handlers and `subscribe_memory` feed for the 9 memory wire frames:
//! - `subscribe_memory` → `HostFrame::MemoryStatus` (debounced 500ms)
//! - `memory_list_files`
//! - `memory_read_file`
//! - `memory_write_file`
//! - `memory_search`
//! - `memory_forget`
//! - `memory_sync_now`
//! - `memory_compact`
//! - `memory_rebuild_index`

use goat2_contracts::{
    CommandError, CommandValue, HostFrame, MemoryScope, MemoryStatusSnapshot, ThreadId,
};
use goat2_memory::{EditRequest, ForgetRequest, MemoryError, SearchRequest};
use serde_json::json;
use tokio::sync::watch;

use crate::api::{CommandReply, ErrorCode, Reason, command_error};

use super::service::MemoryService;

fn map_cmd_err(err: MemoryError) -> CommandError {
    match err {
        MemoryError::Conflict {
            current_revision,
            current_content,
        } => CommandError {
            code: ErrorCode::Conflict,
            reason: "memory_conflict".to_owned(),
            message: "Memory file revision mismatch; reload current content and retry.".to_owned(),
            retryable: false,
            details: Some(json!({
                "currentRevision": current_revision,
                "currentContent": current_content,
            })),
        },
        MemoryError::SecretRefused { rules } => CommandError {
            code: ErrorCode::InvalidRequest,
            reason: "memory_secret_refused".to_owned(),
            message: "Memory write refused because content appears to contain a secret.".to_owned(),
            retryable: false,
            details: Some(json!({ "rules": rules })),
        },
        MemoryError::ShrinkGateRefused {
            path,
            old_bytes,
            new_bytes,
            drop_percent,
        } => CommandError {
            code: ErrorCode::FailedPrecondition,
            reason: "memory_shrink_refused".to_owned(),
            message: format!(
                "Memory write refused on {path}: shrinking from {old_bytes} to {new_bytes} bytes ({drop_percent}% drop on >4 KiB file)."
            ),
            retryable: false,
            details: Some(json!({
                "path": path,
                "oldBytes": old_bytes,
                "newBytes": new_bytes,
                "dropPercent": drop_percent,
            })),
        },
        MemoryError::FileTooLarge {
            path,
            bytes,
            max_bytes,
        } => CommandError {
            code: ErrorCode::FailedPrecondition,
            reason: "memory_cap_exceeded".to_owned(),
            message: format!("Memory file {path} ({bytes} bytes) exceeds cap ({max_bytes} bytes)."),
            retryable: false,
            details: Some(json!({ "path": path, "bytes": bytes, "maxBytes": max_bytes })),
        },
        MemoryError::BudgetExceeded {
            current_bytes,
            projected_bytes,
            hard_bytes,
        } => CommandError {
            code: ErrorCode::FailedPrecondition,
            reason: "memory_store_full".to_owned(),
            message: format!(
                "Memory store budget exceeded ({projected_bytes} > {hard_bytes} bytes, current {current_bytes})."
            ),
            retryable: false,
            details: Some(json!({
                "currentBytes": current_bytes,
                "projectedBytes": projected_bytes,
                "hardBytes": hard_bytes,
            })),
        },
        MemoryError::InvalidPath { path, reason } => CommandError {
            code: ErrorCode::InvalidRequest,
            reason: "memory_path_invalid".to_owned(),
            message: format!("Invalid memory path {path}: {reason}"),
            retryable: false,
            details: Some(json!({ "path": path })),
        },
        MemoryError::SymlinkRefused { path } => CommandError {
            code: ErrorCode::InvalidRequest,
            reason: "memory_path_invalid".to_owned(),
            message: format!("Symlink refused at memory path {path}"),
            retryable: false,
            details: Some(json!({ "path": path })),
        },
        MemoryError::ReadOnlyPath { path } => CommandError {
            code: ErrorCode::InvalidRequest,
            reason: "memory_path_invalid".to_owned(),
            message: format!("Memory path {path} is read-only."),
            retryable: false,
            details: Some(json!({ "path": path })),
        },
        MemoryError::NotFound { path } => CommandError {
            code: ErrorCode::NotFound,
            reason: "memory_not_found".to_owned(),
            message: format!("Memory file not found: {path}"),
            retryable: false,
            details: Some(json!({ "path": path })),
        },
        MemoryError::Forgotten { tombstone_id } => CommandError {
            code: ErrorCode::FailedPrecondition,
            reason: "memory_forgotten".to_owned(),
            message: format!("Memory content is suppressed by forget tombstone {tombstone_id}."),
            retryable: false,
            details: Some(json!({ "tombstoneId": tombstone_id })),
        },
        MemoryError::InvalidRequest(msg) => command_error(Reason::InvalidRequest, msg),
        other => CommandError {
            code: ErrorCode::Internal,
            reason: "storage_failed".to_owned(),
            message: other.to_string(),
            retryable: true,
            details: None,
        },
    }
}

pub async fn list_files(
    service: &MemoryService,
    prefix: Option<String>,
    include_conflicts: Option<bool>,
) -> CommandReply {
    let files = service
        .list_files(prefix, include_conflicts.unwrap_or(true))
        .await
        .map_err(map_cmd_err)?;
    Ok(CommandValue {
        memory_files: Some(files),
        ..CommandValue::default()
    })
}

pub async fn read_file(
    service: &MemoryService,
    path: String,
    include_history: Option<bool>,
) -> CommandReply {
    let doc = service
        .read_file(path, include_history.unwrap_or(false))
        .await
        .map_err(map_cmd_err)?;
    Ok(CommandValue {
        memory_file: Some(doc),
        ..CommandValue::default()
    })
}

pub async fn write_file(
    service: &MemoryService,
    path: String,
    content: String,
    base_revision: Option<String>,
    allow_shrink: Option<bool>,
) -> CommandReply {
    let req = EditRequest {
        path,
        content,
        base_revision,
        require_base_if_exists: false,
        allow_shrink: allow_shrink.unwrap_or(false),
        actor: "ui".to_owned(),
        source: None,
    };
    let res = service.write_file(req).await.map_err(map_cmd_err)?;
    Ok(CommandValue {
        memory_edit: Some(res),
        ..CommandValue::default()
    })
}

pub async fn search(
    service: &MemoryService,
    query: String,
    scope: Option<MemoryScope>,
    project_key: Option<String>,
    thread_id: Option<ThreadId>,
    limit: Option<u32>,
) -> CommandReply {
    let req = SearchRequest {
        query,
        scope,
        project_key,
        thread_id: thread_id.map(|t| t.as_str().to_owned()),
        limit: limit.map(|l| l as usize),
        time_budget_ms: None,
        byte_budget: None,
    };
    let res = service.search(req).await.map_err(map_cmd_err)?;
    Ok(CommandValue {
        memory_search: Some(res),
        ..CommandValue::default()
    })
}

pub async fn forget(
    service: &MemoryService,
    memory_id: Option<String>,
    sentence: Option<String>,
    source_id: Option<String>,
    path: Option<String>,
) -> CommandReply {
    let req = ForgetRequest {
        memory_id,
        sentence,
        source_id,
        path,
        actor: "ui".to_owned(),
        caller_thread_id: None,
    };
    let res = service.forget(req).await.map_err(map_cmd_err)?;
    Ok(CommandValue {
        memory_forget: Some(res),
        ..CommandValue::default()
    })
}

pub async fn sync_now(service: &MemoryService, device_id: Option<String>) -> CommandReply {
    service.request_sync_now(device_id);
    let status = service.refresh_status_now().await.map_err(map_cmd_err)?;
    Ok(CommandValue {
        memory_status: Some(status),
        ..CommandValue::default()
    })
}

pub async fn compact(service: &MemoryService) -> CommandReply {
    let res = service.compact().await.map_err(map_cmd_err)?;
    Ok(CommandValue {
        memory_compact: Some(res),
        ..CommandValue::default()
    })
}

pub async fn rebuild_index(service: &MemoryService) -> CommandReply {
    let res = service.rebuild_index().await.map_err(map_cmd_err)?;
    Ok(CommandValue {
        memory_rebuild_index: Some(res),
        ..CommandValue::default()
    })
}

/// Streams `HostFrame::MemoryStatus` on subscribe and on every debounced change.
pub async fn serve_memory_subscription(
    mut rx: watch::Receiver<MemoryStatusSnapshot>,
    sub_id: String,
    mut emit: impl FnMut(HostFrame) -> bool,
) {
    loop {
        let status = rx.borrow_and_update().clone();
        if !emit(HostFrame::MemoryStatus {
            sub_id: sub_id.clone(),
            status,
        }) {
            return;
        }
        if rx.changed().await.is_err() {
            return;
        }
    }
}
