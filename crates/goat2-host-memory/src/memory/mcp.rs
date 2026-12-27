//! MCP handlers for the 7 `memory.*` tools (`memory.search`, `memory.read`, `memory.edit`,
//! `memory.remember`, `memory.forget`, `memory.source`, `memory.status`).

use std::sync::Arc;

use goat2_contracts::{MemoryScope, ThreadId};
use goat2_host_kit::inline_marks::strip_inline_marks;
use goat2_memory::search::HybridSearchV2Request;
use goat2_memory::{EditRequest, ForgetRequest, MemoryError, RememberRequest};
use serde_json::{Value, json};
use sha2::Digest as _;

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
    let external_applies = super::service::external_search_applies(
        args.scope,
        args.project_key.is_some() || args.thread_id.is_some(),
        bot_scope.exclude_shared_memory,
    );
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
            // Memory v3: registered external read-only folders join an unscoped or user-scope
            // search with `externalSource` provenance; never for an isolated bot or a project or
            // thread filter.
            if external_applies {
                let limit = args
                    .limit
                    .map_or(goat2_contracts::limits::MEMORY_SEARCH_DEFAULT_LIMIT, |l| {
                        l as usize
                    });
                service
                    .merge_external_hits(&mut res, &query_for_receipt, limit)
                    .await;
            }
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
    if args
        .path
        .starts_with(goat2_memory::external::EXTERNAL_PATH_PREFIX)
    {
        return match service.external_read(&args.path).await {
            Ok(Some(doc)) => to_ok_value(&doc),
            Ok(None) => SurfaceResult::err(
                ErrorCode::NotFound,
                "memory_not_found",
                "No indexed external file at that path (it may be forgotten, removed, or its folder unregistered).",
                false,
            ),
            Err(e) => SurfaceResult::err(ErrorCode::Internal, e.code, e.message, false),
        };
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

/// The page an agent writes, without the mark syntax it may carry over from an answer. A page that already shows the
/// syntax keeps it: those are a person's words, such as a rule about how to write marks.
async fn page_from_agent(service: &MemoryService, path: &str, content: String) -> String {
    let std::borrow::Cow::Owned(plain) = strip_inline_marks(&content) else {
        return content;
    };
    let shown = service.read_file(path.to_owned(), false).await;
    if shown.is_ok_and(|page| page.content.contains(":mark[")) {
        return content;
    }
    plain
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
    let content = page_from_agent(service, &args.path, args.content).await;
    let excerpt_for_receipt = first_content_line(&content);
    let req = EditRequest {
        path: args.path,
        content,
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
    // Memory v3: an isolated bot files an explicit taxonomy category into its own
    // `bots/<botId>/<folder>/`; every other user-scope write from it stays refused.
    let explicit_taxonomy = args
        .category
        .is_some_and(|c| c != goat2_contracts::MemoryCategory::Rules);
    let bot_private = bot_scope.exclude_shared_memory
        && args.scope == MemoryScope::User
        && explicit_taxonomy
        && bot_scope
            .bot_id
            .as_deref()
            .is_some_and(|b| !b.trim().is_empty());
    if !bot_private && let Err(err) = authorize_bot_remember_scope(bot_scope, args.scope) {
        return SurfaceResult::Error { error: err.into() };
    }
    let taxonomy = (args.scope == MemoryScope::User).then(|| goat2_memory::RememberTaxonomy {
        category: args.category.unwrap_or_default(),
        subject: args.subject.clone(),
        entity_kind: args.entity_kind.clone(),
        due: args.due.clone(),
        status: args.status,
        bot_id: bot_private.then(|| bot_scope.bot_id.clone()).flatten(),
    });
    let project_key = args.project_key.or(default_project_key);
    let thread_id = if args.scope == MemoryScope::Thread {
        Some(caller.thread_id.as_str().to_owned())
    } else {
        None
    };
    let text = strip_inline_marks(&args.text).into_owned();
    let text_for_receipt = text.clone();
    let req = RememberRequest {
        taxonomy,
        scope: args.scope,
        text,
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
    if let Some(path) = args
        .path
        .as_deref()
        .filter(|p| p.starts_with(goat2_memory::external::EXTERNAL_PATH_PREFIX))
    {
        // An external file is read-only: forgetting it drops it from the cache and keeps it out
        // of later passes; nothing is written to the folder or to the synced tombstone ledger.
        return match service.external_forget_path(path).await {
            Ok(existed) => to_ok_value(&goat2_contracts::MemoryForgetResult {
                tombstone_id: String::new(),
                removed_files: Vec::new(),
                updated_files: Vec::new(),
                scrubbed_history_entries: 0,
                purged_ops: 0,
                removed_conflicts: 0,
                noop: !existed,
                external_untouched: vec![path.to_owned()],
            }),
            Err(e) => SurfaceResult::err(ErrorCode::InvalidRequest, e.code, e.message, false),
        };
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
            // The new tombstone also scrubs the external cache; search, read and recall filter
            // external text against tombstones at query time, so a failed scrub here never
            // exposes forgotten text.
            if !res.noop
                && let Err(e) = service.external_apply_tombstones().await
            {
                tracing::warn!(code = e.code, "external cache scrub after forget failed");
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

/// Maximum length of the human-readable basename slug in `local-<slug>-<hash16>` so the complete
/// key (`<= 71` bytes) stays well below `goat2_memory::paths::sanitize_slug`'s 128-byte cap.
const LOCAL_CWD_SLUG_MAX_LEN: usize = 48;

/// Derives a portable `projectKey` slug from a thread's project id or normalized workspace path.
///
/// When `project_id` is absent and `cwd` is provided, appends a 16-hex-char SHA-256 prefix of the
/// canonicalized/normalized full path (`local-<slug>-<hash16>`) so distinct directories sharing a
/// basename (e.g. `/repos/team-a/foo bar` vs `/repos/team-b/foo-bar`) never collide.
pub fn derive_project_key(
    project_id: Option<&str>,
    cwd: Option<&str>,
    thread_id: &ThreadId,
) -> String {
    if let Some(pid) = project_id.filter(|s| !s.trim().is_empty()) {
        return sanitize_key(pid);
    }
    // Check emptiness with trim(), but preserve exact leading/trailing path whitespace because
    // directories like `/tmp/foo ` and `/tmp/foo` are distinct on POSIX filesystems.
    if let Some(dir) = cwd.filter(|s| !s.trim().is_empty()) {
        let (basename, hash_input) = normalize_cwd_for_project_key(dir);
        let slug_raw = sanitize_key(&basename);
        let slug: String = slug_raw.chars().take(LOCAL_CWD_SLUG_MAX_LEN).collect();
        let slug = slug.trim_end_matches('-');
        let slug = if slug.is_empty() { "workspace" } else { slug };
        let digest = sha2::Sha256::digest(&hash_input);
        let mut hash16 = String::with_capacity(16);
        for byte in &digest[..8] {
            use std::fmt::Write as _;
            let _ = write!(&mut hash16, "{byte:02x}");
        }
        return format!("local-{slug}-{hash16}");
    }
    format!("local-{}", sanitize_key(thread_id.as_str()))
}

/// Returns `(human_basename_for_slug, lossless_normalized_path_bytes_for_hash)`.
///
/// Lossy UTF-8 conversion is used ONLY for the human-readable slug; hashing operates on lossless
/// native path bytes (`OsStrExt::as_bytes` on Unix, UTF-8/UTF-16 wide units on Windows) so two
/// UTF-8 symlinks targeting distinct non-UTF-8 canonical directories never collide.
fn normalize_cwd_for_project_key(raw: &str) -> (String, Vec<u8>) {
    if let Ok(canon) = std::fs::canonicalize(raw) {
        if let Some(utf8) = canon.to_str() {
            let normalized = normalize_path_lexically(utf8);
            let basename = basename_from_normalized_cwd(&normalized).to_owned();
            return (basename, normalized.into_bytes());
        }
        let basename = canon
            .file_name()
            .map(|name| name.to_string_lossy().into_owned())
            .filter(|name| !name.is_empty() && name != "." && name != "..")
            .unwrap_or_else(|| "workspace".to_owned());
        let hash_bytes = lossless_canonical_path_bytes(&canon);
        return (basename, hash_bytes);
    }
    let normalized = normalize_path_lexically(raw);
    let basename = basename_from_normalized_cwd(&normalized).to_owned();
    (basename, normalized.into_bytes())
}

#[cfg(unix)]
fn lossless_canonical_path_bytes(canon: &std::path::Path) -> Vec<u8> {
    use std::os::unix::ffi::OsStrExt as _;
    // On Unix, `fs::canonicalize` (`realpath`) already resolves symlinks, `.`/`..`, duplicate `/`,
    // and trailing `/` while preserving exact non-UTF-8 filename bytes losslessly.
    canon.as_os_str().as_bytes().to_vec()
}

#[cfg(windows)]
fn lossless_canonical_path_bytes(canon: &std::path::Path) -> Vec<u8> {
    use std::os::windows::ffi::OsStrExt as _;
    // Domain-separate raw UTF-16 code units (for paths with unpaired surrogates that cannot be
    // represented in UTF-8) so they never collide with valid UTF-8 normalized paths.
    let mut units: Vec<u16> = canon.as_os_str().encode_wide().collect();
    for u in &mut units {
        if *u == b'\\' as u16 {
            *u = b'/' as u16;
        }
    }
    let mut bytes = Vec::with_capacity(4 + units.len() * 2);
    bytes.extend_from_slice(b"w16:");
    for u in units {
        bytes.extend_from_slice(&u.to_le_bytes());
    }
    bytes
}

#[cfg(not(any(unix, windows)))]
fn lossless_canonical_path_bytes(canon: &std::path::Path) -> Vec<u8> {
    canon.as_os_str().as_encoded_bytes().to_vec()
}

fn is_windows_style_path(raw: &str) -> bool {
    if cfg!(windows) {
        return true;
    }
    if raw.starts_with(r"\\?\") || raw.starts_with(r"\\") {
        return true;
    }
    let bytes = raw.as_bytes();
    bytes.len() >= 2
        && bytes[0].is_ascii_alphabetic()
        && bytes[1] == b':'
        && (bytes.len() == 2 || bytes[2] == b'\\' || bytes[2] == b'/')
}

fn normalize_path_lexically(raw: &str) -> String {
    if !is_windows_style_path(raw) {
        // POSIX path: preserve `\` and whitespace inside path components verbatim; only `/` is a
        // directory separator.
        let (prefix, rest, rooted) = if let Some(abs) = raw.strip_prefix('/') {
            ("/", abs, true)
        } else {
            ("", raw, false)
        };
        return normalize_slash_segments(prefix, rest, rooted);
    }

    // Windows path: strip verbatim prefixes (`\\?\UNC\server\share` -> `//server/share`,
    // `\\?\C:\...` -> `C:\...`) and unify `\` to `/`.
    let stripped: std::borrow::Cow<'_, str> = if let Some(rest) = raw
        .strip_prefix(r"\\?\UNC\")
        .or_else(|| raw.strip_prefix(r"\\?\unc\"))
    {
        std::borrow::Cow::Owned(format!("//{rest}"))
    } else if let Some(rest) = raw.strip_prefix(r"\\?\") {
        std::borrow::Cow::Borrowed(rest)
    } else {
        std::borrow::Cow::Borrowed(raw)
    };
    let unified = stripped.replace('\\', "/");

    let (prefix, rest, rooted) = if let Some(unc) = unified.strip_prefix("//") {
        ("//".to_owned(), unc, true)
    } else if unified.len() >= 2
        && unified.as_bytes()[0].is_ascii_alphabetic()
        && unified.as_bytes()[1] == b':'
    {
        let drive = format!("{}:", unified.as_bytes()[0].to_ascii_uppercase() as char);
        let after = &unified[2..];
        if let Some(rooted_rest) = after.strip_prefix('/') {
            (format!("{drive}/"), rooted_rest, true)
        } else {
            (drive, after, false)
        }
    } else if let Some(abs) = unified.strip_prefix('/') {
        ("/".to_owned(), abs, true)
    } else {
        (String::new(), unified.as_str(), false)
    };

    normalize_slash_segments(&prefix, rest, rooted)
}

fn normalize_slash_segments(prefix: &str, rest: &str, rooted: bool) -> String {
    let mut stack: Vec<&str> = Vec::new();
    for seg in rest.split('/') {
        match seg {
            "" | "." => {}
            ".." => {
                if let Some(&last) = stack.last() {
                    if last != ".." {
                        stack.pop();
                    } else if !rooted {
                        stack.push("..");
                    }
                } else if !rooted {
                    stack.push("..");
                }
            }
            other => stack.push(other),
        }
    }

    if stack.is_empty() {
        if prefix.is_empty() {
            ".".to_owned()
        } else {
            prefix.to_owned()
        }
    } else {
        let joined = stack.join("/");
        if prefix.is_empty() {
            joined
        } else if prefix.ends_with('/') {
            format!("{prefix}{joined}")
        } else {
            format!("{prefix}/{joined}")
        }
    }
}

fn basename_from_normalized_cwd(normalized: &str) -> &str {
    let trimmed = normalized.trim_end_matches('/');
    if trimmed.is_empty() {
        return "workspace";
    }
    let last = trimmed.rsplit('/').next().unwrap_or("");
    let is_drive_only =
        last.len() == 2 && last.as_bytes()[0].is_ascii_alphabetic() && last.as_bytes()[1] == b':';
    if last.is_empty() || last == "." || last == ".." || is_drive_only {
        "workspace"
    } else {
        last
    }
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
mod tests;
