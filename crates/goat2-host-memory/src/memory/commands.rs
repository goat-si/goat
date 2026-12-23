//! UI WebSocket command handlers and `subscribe_memory` feed for memory wire frames:
//! - `subscribe_memory` → `HostFrame::MemoryStatus` (debounced 500ms)
//! - `memory_list_files`
//! - `memory_read_file`
//! - `memory_write_file`
//! - `memory_search`
//! - `memory_forget`
//! - `memory_sync_now`
//! - `memory_compact`
//! - `memory_rebuild_index`
//! - `memory_external_sources` / `memory_external_source_add` / `_refresh` / `_remove`
//! - `memory_dream_now`
//! - `memory_cancel_dream`
//! - `memory_dream_pending` / `memory_dream_resolve`
//! - `memory_turn_receipt`
//! - `memory_approve_pending_l1`
//! - `memory_reject_pending_l1`
//! - `memory_list_history_runs`
//! - `memory_revert_run`
//! - `memory_semantic_action`
//! - `memory_effective_prompt`

use std::collections::HashSet;

use goat2_contracts::{
    CommandError, CommandValue, HostFrame, MemoryHistoryRunKind, MemoryScope, MemoryStatusSnapshot,
    ThreadId,
};
use goat2_memory::search::HybridSearchV2Request;
use goat2_memory::{EditRequest, ForgetRequest, MemoryError, SearchRequest};
use serde_json::json;
use tokio::sync::watch;

use crate::api::{CommandReply, ErrorCode, Reason, command_error};

use super::service::{MemoryService, SyncOrigin};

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
        memory_file: Some(Box::new(doc)),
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
        memory_edit: Some(Box::new(res)),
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
    let thread_id_str = thread_id.map(|t| t.as_str().to_owned());
    let requested_limit = limit.map(|l| l as usize);
    // #5709: registered external folders join this search as they join the MCP tool's.
    let external_applies = super::service::external_search_applies(
        scope,
        project_key.is_some() || thread_id_str.is_some(),
        false,
    );
    let external_query = external_applies.then(|| query.clone());
    // Over-fetch before per-file deduplication so multiple chunks matching in one file don't
    // reduce the number of distinct files returned below the caller's requested limit.
    let v2_fetch_limit = requested_limit.map(|l| {
        l.saturating_mul(4)
            .min(goat2_contracts::limits::MEMORY_SEARCH_MAX_LIMIT)
    });
    let req = HybridSearchV2Request {
        query: query.clone(),
        scope,
        project_key: project_key.clone(),
        thread_id: thread_id_str.clone(),
        bot_id: None,
        exclude_shared_memory: false,
        include_bots: true,
        include_history: true,
        limit: v2_fetch_limit,
        time_budget_ms: None,
        byte_budget: None,
    };
    let v2 = service.search_hybrid(req).await.map_err(map_cmd_err)?;
    // When an explicit UI query consists solely of short/filler tokens (e.g. "CI", "UI", "Go",
    // "DB") that v2's per-turn recall stopword filter dropped before scanning any file, fall back
    // to exact/FTS substring search so explicit Settings searches still find matching files.
    let mut res = if v2.hits.is_empty() && v2.scanned_files == 0 && !query.trim().is_empty() {
        let fallback_req = SearchRequest {
            query,
            scope,
            project_key,
            thread_id: thread_id_str,
            limit: requested_limit,
            time_budget_ms: None,
            byte_budget: None,
        };
        service.search(fallback_req).await.map_err(map_cmd_err)?
    } else {
        let mut projected = v2.to_memory_search_result();
        // Keep the highest-ranked hit per file path (matching recall.rs and legacy best_by_path).
        let mut seen_paths = HashSet::new();
        projected
            .hits
            .retain(|hit| seen_paths.insert(hit.path.clone()));
        if let Some(lim) = requested_limit {
            projected.hits.truncate(lim);
        }
        projected
    };
    if let Some(external_query) = external_query {
        let limit = requested_limit.unwrap_or(goat2_contracts::limits::MEMORY_SEARCH_DEFAULT_LIMIT);
        service
            .merge_external_hits(&mut res, &external_query, limit)
            .await;
    }
    Ok(CommandValue {
        memory_search: Some(Box::new(res)),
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
        memory_forget: Some(Box::new(res)),
        ..CommandValue::default()
    })
}

pub async fn sync_now(service: &MemoryService, device_id: Option<String>) -> CommandReply {
    service.request_sync(device_id, SyncOrigin::Person);
    let status = service.refresh_status_now().await.map_err(map_cmd_err)?;
    Ok(CommandValue {
        memory_status: Some(Box::new(status)),
        ..CommandValue::default()
    })
}

pub async fn compact(service: &MemoryService) -> CommandReply {
    let res = service.compact().await.map_err(map_cmd_err)?;
    Ok(CommandValue {
        memory_compact: Some(Box::new(res)),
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

fn map_external_err(err: goat2_memory::external::ExternalError) -> CommandError {
    let code = match err.code {
        "external_sources_unsupported" => ErrorCode::FailedPrecondition,
        "external_index_error" | "external_registry_corrupt" => ErrorCode::Internal,
        "external_source_unknown" => ErrorCode::NotFound,
        _ => ErrorCode::InvalidRequest,
    };
    CommandError {
        code,
        reason: err.code.to_owned(),
        message: err.message,
        retryable: false,
        details: None,
    }
}

fn external_value(res: goat2_contracts::MemoryExternalSourcesResult) -> CommandValue {
    CommandValue {
        memory_external_sources: Some(Box::new(res)),
        ..CommandValue::default()
    }
}

/// `memory_external_sources`: every registered external read-only folder.
pub async fn external_sources(service: &MemoryService) -> CommandReply {
    let res = service.external_sources().await.map_err(map_external_err)?;
    Ok(external_value(res))
}

/// `memory_external_source_add`: validate fail-closed, register, index.
pub async fn external_source_add(
    service: &MemoryService,
    path: String,
    label: Option<String>,
) -> CommandReply {
    let res = service
        .external_source_add(path, label)
        .await
        .map_err(map_external_err)?;
    Ok(external_value(res))
}

/// `memory_external_source_refresh`: re-index one folder now.
pub async fn external_source_refresh(service: &MemoryService, source_id: String) -> CommandReply {
    let res = service
        .external_source_refresh(source_id)
        .await
        .map_err(map_external_err)?;
    Ok(external_value(res))
}

/// `memory_external_source_remove`: unregister and purge the cache (folder untouched).
pub async fn external_source_remove(service: &MemoryService, source_id: String) -> CommandReply {
    let res = service
        .external_source_remove(source_id)
        .await
        .map_err(map_external_err)?;
    Ok(external_value(res))
}

/// `memory_dream_now`. A real run answers at once with `status: "running"` and its run id, and
/// settles in the background; the outcome arrives in `MemoryStatus.dreamRecentOutcomes`. An LLM run
/// takes 30-180 s, past the client's 15 s command timeout. A dry run still answers with its report.
pub async fn dream_now(service: &MemoryService, dry_run: Option<bool>) -> CommandReply {
    let dream_model = service.dream_model_config();
    let opts = super::dream::TransactionalDreamOptions {
        dry_run: dry_run.unwrap_or(false),
        force: true,
        require_l1_approval: service.dream_require_l1_approval(),
        episodic_retention: service.episodic_retention(),
        model_policy: Some(super::dream::DreamModelPolicy::from_contract(&dream_model)),
        pinned_options: dream_model.selection.and_then(|s| s.options),
        ..super::dream::TransactionalDreamOptions::default()
    };
    if !opts.dry_run
        && let Some(service) = service.upgrade_arc()
    {
        return Ok(CommandValue {
            memory_dream: Some(Box::new(service.start_dream_now(opts))),
            ..CommandValue::default()
        });
    }
    let outcome = service
        .run_transactional_dream_now(opts)
        .await
        .map_err(map_cmd_err)?;
    Ok(CommandValue {
        memory_dream: Some(Box::new(outcome.report)),
        ..CommandValue::default()
    })
}

pub async fn cancel_dream(service: &MemoryService) -> CommandReply {
    let cancelled = service.cancel_dream();
    Ok(CommandValue {
        memory_dream_cancelled: Some(cancelled),
        ..CommandValue::default()
    })
}

pub async fn dream_pending(service: &MemoryService) -> CommandReply {
    let all_pending = service
        .dream_engine()
        .pending_l1_approvals()
        .map_err(map_cmd_err)?;
    let first = all_pending.first().cloned();
    Ok(CommandValue {
        memory_dream_pending: first.map(|pending| {
            Box::new(goat2_contracts::MemoryDreamPendingApproval {
                run_id: pending.run_id,
                at: pending.at,
                base_sha256: pending.base_sha256,
                proposed_content: pending.proposed_content,
                unified_diff: pending.unified_diff,
                path: pending.path,
                approvals: Some(all_pending),
            })
        }),
        ..CommandValue::default()
    })
}

pub async fn resolve_dream(
    service: &MemoryService,
    approve: bool,
    expected_run_id: Option<String>,
) -> CommandReply {
    if let Some(ref expected_run_id) = expected_run_id {
        let staged_run_id = service
            .dream_engine()
            .pending_l1_approval()
            .map_err(map_cmd_err)?
            .map(|pending| pending.run_id);
        if staged_run_id.as_deref() != Some(expected_run_id.as_str()) {
            return Ok(CommandValue {
                memory_dream_resolved: Some(false),
                ..CommandValue::default()
            });
        }
    }
    let resolved = if approve {
        service
            .dream_engine()
            .approve_pending_l1(service, expected_run_id.clone())
            .await
            .map_err(map_cmd_err)?
    } else {
        service
            .dream_engine()
            .dismiss_pending_l1(expected_run_id)
            .await
            .map_err(map_cmd_err)?
    };
    if resolved && let Err(error) = service.refresh_status_now().await {
        tracing::warn!(%error, "memory status refresh after dream resolution failed");
    }
    Ok(CommandValue {
        memory_dream_resolved: Some(resolved),
        ..CommandValue::default()
    })
}

pub async fn turn_receipt(
    service: &MemoryService,
    thread_id: goat2_contracts::ThreadId,
    turn_id: String,
) -> CommandReply {
    Ok(CommandValue {
        memory_turn_receipt: service.turn_receipt(&thread_id, &turn_id).map(Box::new),
        ..CommandValue::default()
    })
}

pub async fn approve_pending_l1(service: &MemoryService, run_id: Option<String>) -> CommandReply {
    let res = service
        .approve_pending_l1_approval(run_id)
        .await
        .map_err(map_cmd_err)?;
    Ok(CommandValue {
        memory_pending_l1: Some(Box::new(res)),
        ..CommandValue::default()
    })
}

pub async fn reject_pending_l1(service: &MemoryService, run_id: Option<String>) -> CommandReply {
    let res = service
        .reject_pending_l1_approval(run_id)
        .await
        .map_err(map_cmd_err)?;
    Ok(CommandValue {
        memory_pending_l1: Some(Box::new(res)),
        ..CommandValue::default()
    })
}

pub async fn list_history_runs(
    service: &MemoryService,
    limit: Option<u32>,
    kind: Option<MemoryHistoryRunKind>,
) -> CommandReply {
    let runs = service
        .list_history_runs(limit.map(|l| l as usize), kind)
        .await
        .map_err(map_cmd_err)?;
    Ok(CommandValue {
        memory_history_runs: Some(runs),
        ..CommandValue::default()
    })
}

pub async fn revert_run(
    service: &MemoryService,
    run_id: String,
    path: Option<String>,
) -> CommandReply {
    let res = service
        .revert_run(run_id, path)
        .await
        .map_err(map_cmd_err)?;
    Ok(CommandValue {
        memory_revert: Some(Box::new(res)),
        ..CommandValue::default()
    })
}

pub async fn remove_file(
    service: &MemoryService,
    path: String,
    base_revision: Option<String>,
) -> CommandReply {
    let run = service
        .remove_file(path, base_revision, "ui")
        .await
        .map_err(map_cmd_err)?;
    let removed_path = run
        .files
        .first()
        .map(|f| f.path.clone())
        .unwrap_or_default();
    Ok(CommandValue {
        memory_remove: Some(Box::new(goat2_contracts::MemoryRemoveResult {
            path: removed_path,
            run_id: run.run_id,
            removed: true,
        })),
        ..CommandValue::default()
    })
}

pub async fn semantic_action(service: &MemoryService, action: String) -> CommandReply {
    let status = service
        .handle_semantic_action(&action)
        .await
        .map_err(map_cmd_err)?;
    Ok(CommandValue {
        memory_semantic: Some(Box::new(status)),
        ..CommandValue::default()
    })
}

pub async fn effective_prompt(
    service: &MemoryService,
    bot_id: Option<String>,
    exclude_shared_memory: bool,
) -> CommandReply {
    let preview = service
        .effective_prompt_preview(bot_id, exclude_shared_memory)
        .await
        .map_err(map_cmd_err)?;
    Ok(CommandValue {
        memory_effective_prompt: Some(Box::new(preview)),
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
