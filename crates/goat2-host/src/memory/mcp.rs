//! MCP handlers for the 7 `memory.*` tools (`memory.search`, `memory.read`, `memory.edit`,
//! `memory.remember`, `memory.forget`, `memory.source`, `memory.status`).

use goat2_contracts::{MemoryScope, ThreadId};
use goat2_memory::{EditRequest, ForgetRequest, MemoryError, RememberRequest, SearchRequest};
use serde_json::{Value, json};

use crate::api::{
    Caller, ErrorCode, MemoryEditArgs, MemoryForgetArgs, MemoryReadArgs, MemoryRememberArgs,
    MemorySearchArgs, MemorySourceArgs, SurfaceError, SurfaceResult,
};

use super::access::{
    MemoryOperation, authorize_caller, authorize_thread_filter, authorize_thread_path,
};
use super::service::MemoryService;

/// Maps [`MemoryError`] into a structured MCP [`SurfaceResult`].
pub fn map_memory_error(err: MemoryError) -> SurfaceResult {
    let se = match err {
        MemoryError::Conflict {
            current_revision,
            current_content,
        } => SurfaceError {
            code: ErrorCode::Conflict,
            reason: "memory_conflict".to_owned(),
            message: "Memory file revision mismatch; reload current content and retry.".to_owned(),
            retryable: false,
            details: Some(json!({
                "currentRevision": current_revision,
                "currentContent": current_content,
            })),
        },
        MemoryError::SecretRefused { rules } => SurfaceError {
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
        } => SurfaceError {
            code: ErrorCode::FailedPrecondition,
            reason: "memory_shrink_refused".to_owned(),
            message: format!(
                "Memory write refused on {path}: shrinking from {old_bytes} to {new_bytes} bytes ({drop_percent}% drop on >4 KiB file); pass allowShrink:true to confirm."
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
        } => SurfaceError {
            code: ErrorCode::FailedPrecondition,
            reason: "memory_cap_exceeded".to_owned(),
            message: format!(
                "Memory file {path} ({bytes} bytes) exceeds cap ({max_bytes} bytes); shorten and retry."
            ),
            retryable: false,
            details: Some(json!({
                "path": path,
                "bytes": bytes,
                "maxBytes": max_bytes,
            })),
        },
        MemoryError::BudgetExceeded {
            current_bytes,
            projected_bytes,
            hard_bytes,
        } => SurfaceError {
            code: ErrorCode::FailedPrecondition,
            reason: "memory_store_full".to_owned(),
            message: format!(
                "Memory store budget exceeded ({projected_bytes} > {hard_bytes} bytes, current {current_bytes}); forget or shrink existing files first."
            ),
            retryable: false,
            details: Some(json!({
                "currentBytes": current_bytes,
                "projectedBytes": projected_bytes,
                "hardBytes": hard_bytes,
            })),
        },
        MemoryError::InvalidPath { path, reason } => SurfaceError {
            code: ErrorCode::InvalidRequest,
            reason: "memory_path_invalid".to_owned(),
            message: format!("Invalid memory path {path}: {reason}"),
            retryable: false,
            details: Some(json!({ "path": path })),
        },
        MemoryError::SymlinkRefused { path } => SurfaceError {
            code: ErrorCode::InvalidRequest,
            reason: "memory_path_invalid".to_owned(),
            message: format!("Symlink refused at memory path {path}"),
            retryable: false,
            details: Some(json!({ "path": path })),
        },
        MemoryError::ReadOnlyPath { path } => SurfaceError {
            code: ErrorCode::InvalidRequest,
            reason: "memory_path_invalid".to_owned(),
            message: format!("Memory path {path} is read-only and cannot be edited directly."),
            retryable: false,
            details: Some(json!({ "path": path })),
        },
        MemoryError::NotFound { path } => SurfaceError {
            code: ErrorCode::NotFound,
            reason: "memory_not_found".to_owned(),
            message: format!("Memory file not found: {path}"),
            retryable: false,
            details: Some(json!({ "path": path })),
        },
        MemoryError::Forgotten { tombstone_id } => SurfaceError {
            code: ErrorCode::FailedPrecondition,
            reason: "memory_forgotten".to_owned(),
            message: format!("Memory content is suppressed by forget tombstone {tombstone_id}."),
            retryable: false,
            details: Some(json!({ "tombstoneId": tombstone_id })),
        },
        MemoryError::InvalidRequest(msg) => SurfaceError {
            code: ErrorCode::InvalidRequest,
            reason: "invalid_request".to_owned(),
            message: msg,
            retryable: false,
            details: None,
        },
        other => SurfaceError {
            code: ErrorCode::Internal,
            reason: "storage_failed".to_owned(),
            message: other.to_string(),
            retryable: true,
            details: None,
        },
    };
    SurfaceResult::Error { error: se }
}

fn to_ok_value<T: serde::Serialize>(val: &T) -> SurfaceResult {
    match serde_json::to_value(val) {
        Ok(Value::Object(map)) => SurfaceResult::ok(Value::Object(map)),
        Ok(other) => SurfaceResult::ok(other),
        Err(e) => SurfaceResult::err(ErrorCode::Internal, "storage_failed", e.to_string(), false),
    }
}

pub async fn handle_search(
    service: &MemoryService,
    caller: &Caller,
    args: MemorySearchArgs,
) -> SurfaceResult {
    let ceiling = service.thread_ceiling(&caller.thread_id);
    if let Err(err) = authorize_caller(caller, service.is_enabled(), ceiling, MemoryOperation::Read)
    {
        return SurfaceResult::Error { error: err.into() };
    }
    if let Err(err) = authorize_thread_filter(&caller.thread_id, args.thread_id.as_deref()) {
        return SurfaceResult::Error { error: err.into() };
    }
    if let Some(environment_id) = &args.scope_environment_id {
        match service.device_id().await {
            Ok(local) if local == *environment_id => {}
            Ok(_) => {
                return SurfaceResult::err(
                    ErrorCode::PermissionDenied,
                    "capability_denied",
                    "Cannot search a thread in another environment.",
                    false,
                );
            }
            Err(error) => return map_memory_error(error),
        }
    }
    // Enforce thread-scope isolation: when caller asks for thread scope without specifying
    // threadId, default to caller's own thread; when searching broadly, never return another
    // thread's private thread-scoped files.
    let effective_thread = match args.scope {
        Some(MemoryScope::Thread) => Some(caller.thread_id.as_str().to_owned()),
        _ => args.thread_id.clone(),
    };
    let query_for_receipt = args.query.clone();
    let scope_for_receipt = args.scope.map(scope_label);
    let req = SearchRequest {
        query: args.query,
        scope: args.scope,
        // Remembered project files use sanitized keys (goat2-memory/src/lib.rs:1548).
        project_key: args
            .project_key
            .as_deref()
            .map(goat2_memory::paths::sanitize_slug),
        thread_id: effective_thread,
        limit: args.limit.map(|l| l as usize),
        time_budget_ms: None,
        byte_budget: None,
    };
    match service.search(req).await {
        Ok(mut res) => {
            // Defense-in-depth: never expose another thread's private thread-scoped memory.
            let own_thread_path = format!("threads/{}.md", caller.thread_id.as_str());
            res.hits
                .retain(|hit| !hit.path.starts_with("threads/") || hit.path == own_thread_path);
            service.receipts().record_search(
                &caller.thread_id,
                caller_turn_id(caller),
                &query_for_receipt,
                scope_for_receipt,
                &res.hits,
                res.incomplete,
            );
            to_ok_value(&res)
        }
        Err(e) => map_memory_error(e),
    }
}

pub async fn handle_read(
    service: &MemoryService,
    caller: &Caller,
    args: MemoryReadArgs,
) -> SurfaceResult {
    let ceiling = service.thread_ceiling(&caller.thread_id);
    if let Err(err) = authorize_caller(caller, service.is_enabled(), ceiling, MemoryOperation::Read)
    {
        return SurfaceResult::Error { error: err.into() };
    }
    if let Err(err) = authorize_thread_path(&caller.thread_id, &args.path) {
        return SurfaceResult::Error { error: err.into() };
    }
    if is_internal_tombstone_path(&args.path) {
        return SurfaceResult::err(
            ErrorCode::PermissionDenied,
            "capability_denied",
            "Tombstone ledger forgotten.jsonl is not directly readable via MCP tools.",
            false,
        );
    }
    match service
        .read_file(args.path, args.include_history.unwrap_or(false))
        .await
    {
        Ok(doc) => {
            service
                .receipts()
                .record_read(&caller.thread_id, caller_turn_id(caller), &doc);
            to_ok_value(&doc)
        }
        Err(e) => map_memory_error(e),
    }
}

pub async fn handle_edit(
    service: &MemoryService,
    caller: &Caller,
    args: MemoryEditArgs,
) -> SurfaceResult {
    let ceiling = service.thread_ceiling(&caller.thread_id);
    if let Err(err) = authorize_caller(
        caller,
        service.is_enabled(),
        ceiling,
        MemoryOperation::Write,
    ) {
        return SurfaceResult::Error { error: err.into() };
    }
    if let Err(err) = authorize_thread_path(&caller.thread_id, &args.path) {
        return SurfaceResult::Error { error: err.into() };
    }
    let excerpt_for_receipt = first_content_line(&args.content);
    let req = EditRequest {
        path: args.path,
        content: args.content,
        base_revision: args.base_revision,
        require_base_if_exists: false,
        allow_shrink: args.allow_shrink.unwrap_or(false),
        actor: format!("thread:{}", caller.thread_id.as_str()),
        source: args.source_id,
    };
    match service.write_file(req).await {
        Ok(res) => {
            service.receipts().record_write(
                &caller.thread_id,
                caller_turn_id(caller),
                None,
                &res.path,
                None,
                &res.revision,
                excerpt_for_receipt.as_deref(),
            );
            to_ok_value(&res)
        }
        Err(e) => map_memory_error(e),
    }
}

pub async fn handle_remember(
    service: &MemoryService,
    caller: &Caller,
    args: MemoryRememberArgs,
    default_project_key: Option<String>,
) -> SurfaceResult {
    let ceiling = service.thread_ceiling(&caller.thread_id);
    if let Err(err) = authorize_caller(
        caller,
        service.is_enabled(),
        ceiling,
        MemoryOperation::Write,
    ) {
        return SurfaceResult::Error { error: err.into() };
    }
    let project_key = args.project_key.or(default_project_key);
    let thread_id = if args.scope == MemoryScope::Thread {
        Some(caller.thread_id.as_str().to_owned())
    } else {
        None
    };
    let text_for_receipt = args.text.clone();
    let req = RememberRequest {
        scope: args.scope,
        text: args.text,
        memory_id: args.memory_id,
        project_key,
        thread_id,
        source_id: args
            .source_id
            .or_else(|| Some(format!("thread:{}", caller.thread_id.as_str()))),
        actor: format!("thread:{}", caller.thread_id.as_str()),
        provenance: args.provenance,
    };
    match service.remember(req).await {
        Ok(res) => {
            service.receipts().record_write(
                &caller.thread_id,
                caller_turn_id(caller),
                Some(&res.memory_id),
                &res.path,
                Some(scope_label(res.scope)),
                &res.revision,
                Some(&text_for_receipt),
            );
            to_ok_value(&res)
        }
        Err(e) => map_memory_error(e),
    }
}

pub async fn handle_forget(
    service: &MemoryService,
    caller: &Caller,
    args: MemoryForgetArgs,
) -> SurfaceResult {
    let ceiling = service.thread_ceiling(&caller.thread_id);
    if let Err(err) = authorize_caller(
        caller,
        service.is_enabled(),
        ceiling,
        MemoryOperation::Forget,
    ) {
        return SurfaceResult::Error { error: err.into() };
    }
    if let Some(path) = args.path.as_deref()
        && let Err(err) = authorize_thread_path(&caller.thread_id, path)
    {
        return SurfaceResult::Error { error: err.into() };
    }
    if let Some(src) = args.source_id.as_deref()
        && let Some(target_tid) = src.trim().strip_prefix("thread:")
        && target_tid != caller.thread_id.as_str()
    {
        return SurfaceResult::err(
            ErrorCode::PermissionDenied,
            "capability_denied",
            "Cannot forget memories scoped to another thread's sourceId.",
            false,
        );
    }
    let forgotten_memory_id = args.memory_id.clone();
    let req = ForgetRequest {
        memory_id: args.memory_id,
        sentence: args.sentence,
        source_id: args.source_id,
        path: args.path,
        actor: format!("thread:{}", caller.thread_id.as_str()),
        caller_thread_id: Some(caller.thread_id.as_str().to_owned()),
    };
    match service.forget(req).await {
        Ok(res) => {
            if !res.noop {
                service.receipts().scrub_forgotten(
                    &caller.thread_id,
                    forgotten_memory_id.as_deref(),
                    &res.removed_files,
                    &res.updated_files,
                );
            }
            service
                .receipts()
                .record_forget(&caller.thread_id, caller_turn_id(caller), &res);
            to_ok_value(&res)
        }
        Err(e) => map_memory_error(e),
    }
}

pub async fn handle_source(
    service: &MemoryService,
    caller: &Caller,
    args: MemorySourceArgs,
) -> SurfaceResult {
    let ceiling = service.thread_ceiling(&caller.thread_id);
    if let Err(err) = authorize_caller(
        caller,
        service.is_enabled(),
        ceiling,
        MemoryOperation::Source,
    ) {
        return SurfaceResult::Error { error: err.into() };
    }
    if let Err(err) = authorize_thread_path(&caller.thread_id, &args.path) {
        return SurfaceResult::Error { error: err.into() };
    }
    if is_internal_tombstone_path(&args.path) {
        return SurfaceResult::err(
            ErrorCode::PermissionDenied,
            "capability_denied",
            "Tombstone ledger forgotten.jsonl is not directly readable via MCP tools.",
            false,
        );
    }
    match service.read_sources(args.path).await {
        Ok(res) => to_ok_value(&res),
        Err(e) => map_memory_error(e),
    }
}

pub async fn handle_status(service: &MemoryService, caller: &Caller) -> SurfaceResult {
    let ceiling = service.thread_ceiling(&caller.thread_id);
    if let Err(err) = authorize_caller(
        caller,
        service.is_enabled(),
        ceiling,
        MemoryOperation::Status,
    ) {
        return SurfaceResult::Error { error: err.into() };
    }
    match service.refresh_status_now().await {
        Ok(status) => to_ok_value(&status),
        Err(e) => map_memory_error(e),
    }
}

/// Derives a portable `projectKey` slug from a thread's project id or normalized folder name.
pub fn derive_project_key(
    project_id: Option<&str>,
    cwd: Option<&str>,
    thread_id: &ThreadId,
) -> String {
    if let Some(pid) = project_id.filter(|s| !s.trim().is_empty()) {
        return sanitize_key(pid);
    }
    if let Some(dir) = cwd.filter(|s| !s.trim().is_empty()) {
        let name = std::path::Path::new(dir)
            .file_name()
            .and_then(|s| s.to_str())
            .unwrap_or("workspace");
        return format!("local-{}", sanitize_key(name));
    }
    format!("local-{}", sanitize_key(thread_id.as_str()))
}

fn caller_turn_id(caller: &Caller) -> Option<&str> {
    let raw = caller.run_id.as_str().trim();
    (!raw.is_empty()).then_some(raw)
}

fn scope_label(scope: MemoryScope) -> &'static str {
    match scope {
        MemoryScope::User => "user",
        MemoryScope::Project => "project",
        MemoryScope::Thread => "thread",
    }
}

fn first_content_line(content: &str) -> Option<String> {
    content
        .lines()
        .map(str::trim)
        .find(|line| !line.is_empty() && *line != "---")
        .map(ToOwned::to_owned)
}

fn is_internal_tombstone_path(path: &str) -> bool {
    path.trim()
        .replace('\\', "/")
        .trim_start_matches("./")
        .eq_ignore_ascii_case("forgotten.jsonl")
}

fn sanitize_key(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    for ch in raw.chars() {
        if ch.is_ascii_alphanumeric() || ch == '-' || ch == '_' {
            out.push(ch.to_ascii_lowercase());
        } else if !out.ends_with('-') {
            out.push('-');
        }
    }
    let trimmed = out.trim_matches('-');
    if trimmed.is_empty() {
        "default".to_owned()
    } else {
        trimmed.chars().take(64).collect()
    }
}
