//! MCP handlers for the 7 `memory.*` tools (`memory.search`, `memory.read`, `memory.edit`,
//! `memory.remember`, `memory.forget`, `memory.source`, `memory.status`).

use std::sync::Arc;

use goat2_contracts::{MemoryScope, ThreadId};
use goat2_memory::search::HybridSearchV2Request;
use goat2_memory::{EditRequest, ForgetRequest, MemoryError, RememberRequest};
use serde_json::{Value, json};

use crate::api::{
    Caller, ErrorCode, MemoryEditArgs, MemoryForgetArgs, MemoryReadArgs, MemoryRememberArgs,
    MemorySearchArgs, MemorySourceArgs, SurfaceError, SurfaceResult,
};

use super::access::{
    BotMemoryScope, MemoryOperation, authorize_bot_forget, authorize_bot_path,
    authorize_bot_remember_scope, authorize_caller, authorize_thread_filter,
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

async fn persist_receipts_for_caller(service: &MemoryService, thread_id: &ThreadId) {
    let receipts = Arc::clone(service.receipts());
    let root = service.memory_root().to_path_buf();
    receipts.configure_persistence_root(root.clone());
    if !receipts.has_receipts(thread_id) {
        return;
    }
    let tid = thread_id.clone();
    let _ = tokio::task::spawn_blocking(move || {
        if let Err(err) = receipts.save_thread_receipts(&root, &tid) {
            tracing::debug!(thread = %tid, %err, "failed to persist MCP turn memory receipts");
        }
    })
    .await;
}

pub async fn handle_search(
    service: &MemoryService,
    caller: &Caller,
    args: MemorySearchArgs,
) -> SurfaceResult {
    handle_search_with_scope(service, caller, args, &BotMemoryScope::default()).await
}

pub async fn handle_search_with_scope(
    service: &MemoryService,
    caller: &Caller,
    args: MemorySearchArgs,
    bot_scope: &BotMemoryScope,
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
    // Always bind thread_id to caller's own thread so `search_v2` excludes other threads'
    // private `threads/*.md` files before scoring/truncation while permitting isolated bots to
    // search their own `threads/<caller>.md` alongside `bots/<ownBotId>/*`.
    let effective_thread = Some(caller.thread_id.as_str().to_owned());
    let query_for_receipt = args.query.clone();
    let scope_for_receipt = args.scope.map(scope_label);
    let req = HybridSearchV2Request {
        query: args.query,
        scope: args.scope,
        // Remembered project files use sanitized keys (goat2-memory/src/lib.rs:1548).
        project_key: args
            .project_key
            .as_deref()
            .map(goat2_memory::paths::sanitize_slug),
        thread_id: effective_thread,
        bot_id: bot_scope.bot_id.clone(),
        exclude_shared_memory: bot_scope.exclude_shared_memory,
        include_bots: bot_scope.bot_id.is_some(),
        include_history: true,
        limit: args.limit.map(|l| l as usize),
        time_budget_ms: None,
        byte_budget: None,
    };
    match service.search_hybrid(req).await {
        Ok(hybrid_res) => {
            let mut res = hybrid_res.to_memory_search_result();
            // Defense-in-depth: never expose another thread's private thread-scoped memory,
            // another bot's private `bots/<otherBotId>/*`, or shared memory to an isolated bot.
            res.hits
                .retain(|hit| authorize_bot_path(&caller.thread_id, bot_scope, &hit.path).is_ok());
            service
                .receipts()
                .configure_persistence_root(service.memory_root());
            service.receipts().record_search(
                &caller.thread_id,
                caller_turn_id(caller),
                &query_for_receipt,
                scope_for_receipt,
                &res.hits,
                res.incomplete,
            );
            persist_receipts_for_caller(service, &caller.thread_id).await;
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
    handle_read_with_scope(service, caller, args, &BotMemoryScope::default()).await
}

pub async fn handle_read_with_scope(
    service: &MemoryService,
    caller: &Caller,
    args: MemoryReadArgs,
    bot_scope: &BotMemoryScope,
) -> SurfaceResult {
    let ceiling = service.thread_ceiling(&caller.thread_id);
    if let Err(err) = authorize_caller(caller, service.is_enabled(), ceiling, MemoryOperation::Read)
    {
        return SurfaceResult::Error { error: err.into() };
    }
    if let Err(err) = authorize_bot_path(&caller.thread_id, bot_scope, &args.path) {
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
                .configure_persistence_root(service.memory_root());
            service
                .receipts()
                .record_read(&caller.thread_id, caller_turn_id(caller), &doc);
            persist_receipts_for_caller(service, &caller.thread_id).await;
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
    handle_edit_with_scope(service, caller, args, &BotMemoryScope::default()).await
}

pub async fn handle_edit_with_scope(
    service: &MemoryService,
    caller: &Caller,
    args: MemoryEditArgs,
    bot_scope: &BotMemoryScope,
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
    if let Err(err) = authorize_bot_path(&caller.thread_id, bot_scope, &args.path) {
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
            service
                .receipts()
                .configure_persistence_root(service.memory_root());
            service.receipts().record_write(
                &caller.thread_id,
                caller_turn_id(caller),
                None,
                &res.path,
                None,
                &res.revision,
                excerpt_for_receipt.as_deref(),
            );
            persist_receipts_for_caller(service, &caller.thread_id).await;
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
    handle_remember_with_scope(
        service,
        caller,
        args,
        default_project_key,
        &BotMemoryScope::default(),
    )
    .await
}

pub async fn handle_remember_with_scope(
    service: &MemoryService,
    caller: &Caller,
    args: MemoryRememberArgs,
    default_project_key: Option<String>,
    bot_scope: &BotMemoryScope,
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
    if let Err(err) = authorize_bot_remember_scope(bot_scope, args.scope) {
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
            service
                .receipts()
                .configure_persistence_root(service.memory_root());
            service.receipts().record_write(
                &caller.thread_id,
                caller_turn_id(caller),
                Some(&res.memory_id),
                &res.path,
                Some(scope_label(res.scope)),
                &res.revision,
                Some(&text_for_receipt),
            );
            persist_receipts_for_caller(service, &caller.thread_id).await;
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
    handle_forget_with_scope(service, caller, args, &BotMemoryScope::default()).await
}

pub async fn handle_forget_with_scope(
    service: &MemoryService,
    caller: &Caller,
    args: MemoryForgetArgs,
    bot_scope: &BotMemoryScope,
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
    if let Err(err) = authorize_bot_forget(
        &caller.thread_id,
        bot_scope,
        args.path.as_deref(),
        args.source_id.as_deref(),
    ) {
        return SurfaceResult::Error { error: err.into() };
    }
    let forgotten_memory_id = args.memory_id.clone();
    let forgotten_sentence = args.sentence.clone();
    let req = ForgetRequest {
        memory_id: args.memory_id,
        sentence: args.sentence,
        source_id: args.source_id,
        path: args.path,
        actor: format!("thread:{}", caller.thread_id.as_str()),
        caller_thread_id: Some(caller.thread_id.as_str().to_owned()),
    };
    // Only bot-owned (or orphaned/isolated) callers restrict the bot purge scope. Ordinary
    // user/worker forgets retain BotPurgeScope::All locally, matching the replicated Forget op.
    let restrict_bots = bot_scope.bot_id.is_some() || bot_scope.exclude_shared_memory;
    match service
        .forget_with_bot_scope(req, bot_scope.bot_id.clone(), restrict_bots)
        .await
    {
        Ok(res) => {
            service
                .receipts()
                .configure_persistence_root(service.memory_root());
            if !res.noop {
                service.receipts().scrub_forgotten_with_sentence(
                    &caller.thread_id,
                    forgotten_memory_id.as_deref(),
                    forgotten_sentence.as_deref(),
                    &res.removed_files,
                    &res.updated_files,
                );
            }
            service
                .receipts()
                .record_forget(&caller.thread_id, caller_turn_id(caller), &res);
            persist_receipts_for_caller(service, &caller.thread_id).await;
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
    handle_source_with_scope(service, caller, args, &BotMemoryScope::default()).await
}

pub async fn handle_source_with_scope(
    service: &MemoryService,
    caller: &Caller,
    args: MemorySourceArgs,
    bot_scope: &BotMemoryScope,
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
    if let Err(err) = authorize_bot_path(&caller.thread_id, bot_scope, &args.path) {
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
    handle_status_with_scope(service, caller, &BotMemoryScope::default()).await
}

pub async fn handle_status_with_scope(
    service: &MemoryService,
    caller: &Caller,
    bot_scope: &BotMemoryScope,
) -> SurfaceResult {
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
        Ok(mut status) => {
            // Isolated bots (`excludeSharedMemory=true`) must never see shared account
            // `MEMORY.md` diffs/proposals, host filesystem paths, or shared tombstone IDs.
            if bot_scope.exclude_shared_memory {
                status.pending_l1_approval = None;
                status.memory_root_path.clear();
                status.tombstone_purge_progress.clear();
            }
            to_ok_value(&status)
        }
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

#[cfg(test)]
mod tests {
    use super::*;
    use goat2_contracts::{MemorySearchResult, RunId, ThreadKind};
    use std::fs;

    fn make_caller(thread_id: &str, run_id: &str, kind: ThreadKind) -> Caller {
        Caller {
            thread_id: ThreadId::new(thread_id),
            run_id: RunId::new(run_id),
            process_generation: 1,
            kind,
        }
    }

    fn assert_denied(res: &SurfaceResult, label: &str) {
        match res {
            SurfaceResult::Error { error } => {
                assert_eq!(
                    error.code,
                    ErrorCode::PermissionDenied,
                    "{label}: expected PermissionDenied, got {error:?}"
                );
                assert_eq!(
                    error.reason, "capability_denied",
                    "{label}: expected capability_denied, got {error:?}"
                );
            }
            other => panic!("{label}: expected PermissionDenied error, got {other:?}"),
        }
    }

    #[tokio::test]
    async fn isolated_bot_blocks_every_shared_memory_mcp_op_and_cross_bot_access() {
        let dir = tempfile::tempdir().expect("tempdir");
        let svc = MemoryService::open(dir.path().to_path_buf(), "dev-iso", true, false)
            .expect("open service");

        let root = svc.memory_root();
        fs::create_dir_all(root.join("projects")).unwrap();
        fs::create_dir_all(root.join("bots/bot-alpha")).unwrap();
        fs::create_dir_all(root.join("bots/bot-beta")).unwrap();
        fs::write(root.join("USER.md"), "- Shared user secret omega_token.\n").unwrap();
        fs::write(
            root.join("MEMORY.md"),
            "- Shared global rule omega_token.\n",
        )
        .unwrap();
        fs::write(
            root.join("projects/alpha.md"),
            "## Current\n<!-- fact:alpha.secret observed:2026-12-01 src:user -->\n- Shared project omega_token.\n",
        )
        .unwrap();
        fs::write(
            root.join("bots/bot-alpha/MEMORY.md"),
            "## Current\n<!-- fact:alpha.bot observed:2026-12-01 src:user -->\n- Alpha bot own omega_token.\n",
        )
        .unwrap();
        fs::write(
            root.join("bots/bot-beta/MEMORY.md"),
            "## Current\n<!-- fact:beta.bot observed:2026-12-01 src:user -->\n- Beta bot secret omega_token.\n",
        )
        .unwrap();
        svc.rebuild_index().await.unwrap();

        let alpha_caller = make_caller("thr-bot-alpha", "run-a1", ThreadKind::Bot);
        let alpha_isolated = BotMemoryScope::for_bot("bot-alpha", true);

        // 1. memory.search returns ONLY bots/bot-alpha/* (zero shared, zero bot-beta).
        let search_res = handle_search_with_scope(
            &svc,
            &alpha_caller,
            MemorySearchArgs {
                query: "omega_token".into(),
                scope_environment_id: None,
                scope: None,
                project_key: None,
                thread_id: None,
                limit: Some(20),
            },
            &alpha_isolated,
        )
        .await;
        let SurfaceResult::Ok { value, .. } = search_res else {
            panic!("expected ok search result, got {search_res:?}");
        };
        let parsed: MemorySearchResult = serde_json::from_value(value).unwrap();
        assert_eq!(parsed.hits.len(), 1);
        assert_eq!(parsed.hits[0].path, "bots/bot-alpha/MEMORY.md");

        // 2. memory.read refuses shared paths and other bots, allows own bot path.
        for forbidden in [
            "USER.md",
            "MEMORY.md",
            "projects/alpha.md",
            "bots/bot-beta/MEMORY.md",
        ] {
            let r = handle_read_with_scope(
                &svc,
                &alpha_caller,
                MemoryReadArgs {
                    path: forbidden.into(),
                    include_history: Some(false),
                },
                &alpha_isolated,
            )
            .await;
            assert_denied(&r, &format!("read {forbidden}"));
        }
        let own_read = handle_read_with_scope(
            &svc,
            &alpha_caller,
            MemoryReadArgs {
                path: "bots/bot-alpha/MEMORY.md".into(),
                include_history: Some(false),
            },
            &alpha_isolated,
        )
        .await;
        assert!(matches!(own_read, SurfaceResult::Ok { .. }));

        // 3. memory.edit refuses shared paths and other bots, allows own bot path.
        for forbidden in ["MEMORY.md", "projects/alpha.md", "bots/bot-beta/MEMORY.md"] {
            let e = handle_edit_with_scope(
                &svc,
                &alpha_caller,
                MemoryEditArgs {
                    path: forbidden.into(),
                    content: "# Hacked\n".into(),
                    base_revision: None,
                    allow_shrink: None,
                    source_id: None,
                    client_request_id: None,
                },
                &alpha_isolated,
            )
            .await;
            assert_denied(&e, &format!("edit {forbidden}"));
        }
        let own_edit = handle_edit_with_scope(
            &svc,
            &alpha_caller,
            MemoryEditArgs {
                path: "bots/bot-alpha/routines/nightly.md".into(),
                content: "## Current\n- Nightly routine.\n".into(),
                base_revision: None,
                allow_shrink: None,
                source_id: None,
                client_request_id: None,
            },
            &alpha_isolated,
        )
        .await;
        assert!(matches!(own_edit, SurfaceResult::Ok { .. }));

        // 4. memory.remember refuses shared User and Project scopes, allows Thread scope.
        let rem_user = handle_remember_with_scope(
            &svc,
            &alpha_caller,
            MemoryRememberArgs {
                scope: MemoryScope::User,
                text: "Attempt shared user write".into(),
                memory_id: None,
                project_key: None,
                source_id: None,
                provenance: None,
                client_request_id: None,
            },
            None,
            &alpha_isolated,
        )
        .await;
        assert_denied(&rem_user, "remember user");

        let rem_proj = handle_remember_with_scope(
            &svc,
            &alpha_caller,
            MemoryRememberArgs {
                scope: MemoryScope::Project,
                text: "Attempt shared project write".into(),
                memory_id: None,
                project_key: Some("alpha".into()),
                source_id: None,
                provenance: None,
                client_request_id: None,
            },
            None,
            &alpha_isolated,
        )
        .await;
        assert_denied(&rem_proj, "remember project");

        let rem_thread = handle_remember_with_scope(
            &svc,
            &alpha_caller,
            MemoryRememberArgs {
                scope: MemoryScope::Thread,
                text: "Isolated thread-local omega_token note.".into(),
                memory_id: None,
                project_key: None,
                source_id: None,
                provenance: None,
                client_request_id: None,
            },
            None,
            &alpha_isolated,
        )
        .await;
        assert!(matches!(rem_thread, SurfaceResult::Ok { .. }));

        // 5. memory.source refuses shared paths and other bots, allows own bot path.
        assert_denied(
            &handle_source_with_scope(
                &svc,
                &alpha_caller,
                MemorySourceArgs {
                    path: "projects/alpha.md".into(),
                },
                &alpha_isolated,
            )
            .await,
            "source shared",
        );
        assert_denied(
            &handle_source_with_scope(
                &svc,
                &alpha_caller,
                MemorySourceArgs {
                    path: "bots/bot-beta/MEMORY.md".into(),
                },
                &alpha_isolated,
            )
            .await,
            "source other bot",
        );
        assert!(matches!(
            handle_source_with_scope(
                &svc,
                &alpha_caller,
                MemorySourceArgs {
                    path: "bots/bot-alpha/MEMORY.md".into(),
                },
                &alpha_isolated,
            )
            .await,
            SurfaceResult::Ok { .. }
        ));

        // 6. memory.forget refuses unscoped forget, shared paths, and other bots; allows own path.
        assert_denied(
            &handle_forget_with_scope(
                &svc,
                &alpha_caller,
                MemoryForgetArgs {
                    memory_id: None,
                    sentence: Some("omega_token".into()),
                    source_id: None,
                    path: None,
                    client_request_id: None,
                },
                &alpha_isolated,
            )
            .await,
            "unscoped forget",
        );
        assert_denied(
            &handle_forget_with_scope(
                &svc,
                &alpha_caller,
                MemoryForgetArgs {
                    memory_id: None,
                    sentence: None,
                    source_id: None,
                    path: Some("projects/alpha.md".into()),
                    client_request_id: None,
                },
                &alpha_isolated,
            )
            .await,
            "forget shared path",
        );
        assert_denied(
            &handle_forget_with_scope(
                &svc,
                &alpha_caller,
                MemoryForgetArgs {
                    memory_id: None,
                    sentence: None,
                    source_id: None,
                    path: Some("bots/bot-beta/MEMORY.md".into()),
                    client_request_id: None,
                },
                &alpha_isolated,
            )
            .await,
            "forget other bot path",
        );
        assert!(matches!(
            handle_forget_with_scope(
                &svc,
                &alpha_caller,
                MemoryForgetArgs {
                    memory_id: None,
                    sentence: None,
                    source_id: None,
                    path: Some("bots/bot-alpha/routines/nightly.md".into()),
                    client_request_id: None,
                },
                &alpha_isolated,
            )
            .await,
            SurfaceResult::Ok { .. }
        ));
        // Shared files must remain completely untouched!
        assert!(
            fs::read_to_string(root.join("projects/alpha.md"))
                .unwrap()
                .contains("Shared project omega_token")
        );

        // 7. Non-bot User thread also cannot read/search/edit/forget private bots/<id>/*.
        let user_caller = make_caller("thr-user-1", "run-u1", ThreadKind::User);
        let user_scope = BotMemoryScope::default();
        assert_denied(
            &handle_read_with_scope(
                &svc,
                &user_caller,
                MemoryReadArgs {
                    path: "bots/bot-beta/MEMORY.md".into(),
                    include_history: Some(false),
                },
                &user_scope,
            )
            .await,
            "user read private bot",
        );
        let user_search = handle_search_with_scope(
            &svc,
            &user_caller,
            MemorySearchArgs {
                query: "omega_token".into(),
                scope_environment_id: None,
                scope: None,
                project_key: None,
                thread_id: None,
                limit: Some(20),
            },
            &user_scope,
        )
        .await;
        let SurfaceResult::Ok {
            value: user_val, ..
        } = user_search
        else {
            panic!("expected ok user search");
        };
        let user_parsed: MemorySearchResult = serde_json::from_value(user_val).unwrap();
        assert!(
            user_parsed
                .hits
                .iter()
                .all(|h| !h.path.starts_with("bots/")),
            "user search must never leak private bots/* files: {:?}",
            user_parsed.hits
        );

        // 8. MCP handlers automatically persisted turn receipts to `.receipts/<slug>.json`.
        let reloaded = crate::memory::receipts::TurnMemoryReceiptStore::with_memory_root(
            svc.memory_root().to_path_buf(),
        );
        let alpha_receipt = reloaded
            .receipt_for_turn(&alpha_caller.thread_id, "run-a1")
            .expect("persisted receipt reloaded from disk");
        assert!(!alpha_receipt.entries.is_empty());
    }

    #[tokio::test]
    async fn memory_search_mcp_uses_v2_hybrid_search_with_2char_korean_and_zero_noise() {
        let dir = tempfile::tempdir().expect("tempdir");
        let svc = MemoryService::open(dir.path().to_path_buf(), "dev-v2", true, false)
            .expect("open service");

        let root = svc.memory_root();
        fs::create_dir_all(root.join("people")).unwrap();
        fs::write(
            root.join("people/jun.md"),
            "---\nid: 01JE9MCPV20000000000000001\nkind: people\n---\n\n## Current\n<!-- fact:people.jun observed:2026-12-01 src:user -->\n- 병준은 서울 타임존에서 작업한다.\n",
        )
        .unwrap();
        svc.rebuild_index().await.unwrap();

        let caller = make_caller("thr-v2-search", "run-v2", ThreadKind::User);

        // 2-char Korean name with particle hits via Memory v2 hybrid search.
        let ko_res = handle_search(
            &svc,
            &caller,
            MemorySearchArgs {
                query: "병준님".into(),
                scope_environment_id: None,
                scope: None,
                project_key: None,
                thread_id: None,
                limit: Some(5),
            },
        )
        .await;
        let SurfaceResult::Ok { value, .. } = ko_res else {
            panic!("expected ok ko search, got {ko_res:?}");
        };
        let parsed: MemorySearchResult = serde_json::from_value(value).unwrap();
        assert_eq!(parsed.hits.len(), 1);
        assert_eq!(parsed.hits[0].path, "people/jun.md");

        // Stopword-only filler query produces 0 hits under Memory v2 zero-noise gate.
        let filler = handle_search(
            &svc,
            &caller,
            MemorySearchArgs {
                query: "hi ok".into(),
                scope_environment_id: None,
                scope: None,
                project_key: None,
                thread_id: None,
                limit: Some(5),
            },
        )
        .await;
        let SurfaceResult::Ok {
            value: filler_val, ..
        } = filler
        else {
            panic!("expected ok filler search");
        };
        let filler_parsed: MemorySearchResult = serde_json::from_value(filler_val).unwrap();
        assert!(filler_parsed.hits.is_empty());
    }

    #[tokio::test]
    async fn isolated_bot_status_redacts_pending_l1_and_unscoped_bot_forget_preserves_other_bots() {
        let dir = tempfile::tempdir().expect("tempdir");
        let svc = MemoryService::open(dir.path().to_path_buf(), "dev-iso-status", true, false)
            .expect("open service");

        // Stage a pending MEMORY.md approval containing sensitive global rules.
        let shard_dir = svc.memory_root().join("episodic/2026-12-02");
        fs::create_dir_all(&shard_dir).unwrap();
        fs::write(
            shard_dir.join("dev-iso-status.md"),
            "# Episodic Log — 2026-12-02 (device: dev-iso-status)\n\n## 10:00 UTC · thread:t1 · project:goat2\n<!-- e:01JE9ISOSTATUS000000000001 src:user observed:2026-12-02 scope:shared -->\n- Always rotate SECRET_SHARED_RULE_999 before release.\n",
        )
        .unwrap();
        let _ = svc
            .run_transactional_dream_now(crate::memory::dream::TransactionalDreamOptions {
                force: true,
                require_l1_approval: true,
                episodic_retention: goat2_contracts::MemoryEpisodicRetention::Never,
                ..crate::memory::dream::TransactionalDreamOptions::default()
            })
            .await
            .expect("stage pending l1");
        assert!(svc.pending_l1_approval().unwrap().is_some());

        // 1. Non-isolated caller sees pendingL1Approval in memory.status.
        let user_caller = make_caller("thr-user", "run-u", ThreadKind::User);
        let user_status =
            handle_status_with_scope(&svc, &user_caller, &BotMemoryScope::default()).await;
        let SurfaceResult::Ok {
            value: user_val, ..
        } = user_status
        else {
            panic!("expected ok user status");
        };
        assert!(user_val.get("pendingL1Approval").is_some());
        assert!(!user_val["memoryRootPath"].as_str().unwrap_or("").is_empty());

        // 2. Isolated bot caller (exclude_shared_memory=true) NEVER sees pendingL1Approval or
        //    memoryRootPath in memory.status.
        let bot_caller = make_caller("thr-bot-iso", "run-b", ThreadKind::Bot);
        let iso_scope = BotMemoryScope::for_bot("bot-alpha", true);
        let iso_status = handle_status_with_scope(&svc, &bot_caller, &iso_scope).await;
        let SurfaceResult::Ok { value: iso_val, .. } = iso_status else {
            panic!("expected ok isolated bot status");
        };
        assert!(
            iso_val.get("pendingL1Approval").is_none(),
            "isolated bot memory.status must not leak pendingL1Approval: {iso_val}"
        );
        assert!(
            iso_val.get("memoryRootPath").is_none()
                || iso_val["memoryRootPath"].as_str() == Some(""),
            "isolated bot memory.status must not leak memoryRootPath: {iso_val}"
        );

        // 3. Non-isolated bot-alpha calling unscoped memory.forget {sentence} is refused so it
        //    cannot emit a global tombstone that scrubs bot-beta locally OR on Pen 2 peers;
        //    explicitly scoping path to bots/bot-alpha/MEMORY.md succeeds and leaves bot-beta intact.
        let alpha_path = svc.memory_root().join("bots/bot-alpha/MEMORY.md");
        let beta_path = svc.memory_root().join("bots/bot-beta/MEMORY.md");
        fs::create_dir_all(alpha_path.parent().unwrap()).unwrap();
        fs::create_dir_all(beta_path.parent().unwrap()).unwrap();
        fs::write(
            &alpha_path,
            "- Shared phrase ALPHA_BETA_PHRASE_77.\n- Keep alpha.\n",
        )
        .unwrap();
        fs::write(
            &beta_path,
            "- Shared phrase ALPHA_BETA_PHRASE_77.\n- Keep beta.\n",
        )
        .unwrap();

        let shared_alpha_scope = BotMemoryScope::for_bot("bot-alpha", false);
        let unscoped_forget = handle_forget_with_scope(
            &svc,
            &bot_caller,
            MemoryForgetArgs {
                memory_id: None,
                sentence: Some("ALPHA_BETA_PHRASE_77".into()),
                source_id: None,
                path: None,
                client_request_id: None,
            },
            &shared_alpha_scope,
        )
        .await;
        assert!(
            matches!(
                unscoped_forget,
                SurfaceResult::Error { ref error } if error.code == ErrorCode::PermissionDenied
            ),
            "unscoped bot forget must be refused to prevent cross-bot tombstone replication: {unscoped_forget:?}"
        );

        let scoped_forget = handle_forget_with_scope(
            &svc,
            &bot_caller,
            MemoryForgetArgs {
                memory_id: None,
                sentence: Some("ALPHA_BETA_PHRASE_77".into()),
                source_id: None,
                path: Some("bots/bot-alpha/MEMORY.md".into()),
                client_request_id: None,
            },
            &shared_alpha_scope,
        )
        .await;
        assert!(matches!(scoped_forget, SurfaceResult::Ok { .. }));
        let beta_after = fs::read_to_string(&beta_path).unwrap();
        assert!(
            beta_after.contains("ALPHA_BETA_PHRASE_77"),
            "bot-alpha path-scoped forget must never mutate bots/bot-beta/*: {beta_after}"
        );
        let alpha_after = fs::read_to_string(&alpha_path).unwrap();
        assert!(
            !alpha_after.contains("ALPHA_BETA_PHRASE_77"),
            "bot-alpha's own file should be scrubbed: {alpha_after}"
        );

        // A non-bot caller retains the base's global bot purge locally. Before this regression
        // check, local None scope preserved this line while the emitted Forget op removed it on
        // peers, leaving the stores permanently divergent.
        let user_forget = handle_forget_with_scope(
            &svc,
            &user_caller,
            MemoryForgetArgs {
                memory_id: None,
                sentence: Some("ALPHA_BETA_PHRASE_77".into()),
                source_id: None,
                path: None,
                client_request_id: None,
            },
            &BotMemoryScope::default(),
        )
        .await;
        assert!(matches!(user_forget, SurfaceResult::Ok { .. }));
        let beta_after_user = fs::read_to_string(&beta_path).unwrap();
        assert!(
            !beta_after_user.contains("ALPHA_BETA_PHRASE_77"),
            "ordinary-user forget must use the same bot scope as its replicated op: {beta_after_user}"
        );
    }
}
