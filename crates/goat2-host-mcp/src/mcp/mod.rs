//! Authenticated agent MCP endpoint and its Part 1 registry.
use crate::api::{self, ErrorCode, McpGrant, McpHost, SurfaceResult};
use axum::{
    Router,
    body::Body,
    http::{Request, StatusCode, header::AUTHORIZATION},
    middleware::{self, Next},
    response::Response,
};
use rmcp::{
    ErrorData, ServerHandler,
    model::{
        CallToolRequestParams, CallToolResponse, ListToolsResult, PaginatedRequestParams,
        ServerCapabilities, ServerConfig, Tool,
    },
    service::{RequestContext, RoleServer},
    transport::streamable_http_server::{
        StreamableHttpServerConfig, StreamableHttpService, session::never::NeverSessionManager,
    },
};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{collections::HashMap, sync::Arc};
use tokio::sync::{Mutex, watch};

#[cfg(test)]
use goat2_host_mcp_catalog::catalog;
pub mod artifacts;
pub use goat2_host_ports::mcp::cell_recover;
pub mod circuit_breaker;
pub use goat2_host_ports::mcp::code_mode;
pub(crate) mod code_run;
pub mod control_extended;
mod describe;
pub mod device_dispatch;
// The argument types of these host-backed files live in goat2-host-ports; their handlers (and
// `host_status`) stay in goat2-host (PART_HOT Wave 2 W2-mcp).
use goat2_host_ports::mcp::{docs, environment};
pub mod extra_dispatch;
pub(crate) use goat2_host_ports::mcp::outbound;
pub mod part5_ops;
pub mod private_inference_guard;
pub(crate) use goat2_host_ports::mcp::workspace_path;
use goat2_host_ports::mcp::{remote_dispatch, schedule};

#[cfg(test)]
use describe::describe;
use describe::describe_with_proposals;
// `invalid` and `signature` live in goat2-host-ports (the router and the host halves both answer with them).
use goat2_host_ports::mcp::{invalid, invalid_args, signature};
#[cfg(test)]
use outbound::{
    ANTIGRAVITY_MCP_RESULT_MAX_BYTES, DEFAULT_MCP_RESULT_MAX_BYTES,
    STRUCTURED_CONTENT_DUPLICATE_MAX_BYTES, tool_result, tool_result_with_cap,
};
use outbound::{mcp_result_max_bytes, tool_result_with_policy, uses_write_receipt_cap};

pub use goat2_host_mcp_catalog::SCREEN_TARGET_API;
use goat2_host_mcp_catalog::{entry, registry, version};

const CALL_ARG_KEYS: &[&str] = &[
    "path",
    "name",
    "tool",
    "resource",
    "verb",
    "args",
    "arguments",
    "input",
];

// Forge PR reads contain contributor text and check output; terminal reads contain process
// output; workspace reads/searches contain repository content that may come from outside parties.
const UNTRUSTED_OUTPUT_PATHS: &[&str] = &[
    "pull_request.read",
    "pull_request.activity",
    "pull_request.checks",
    // Linked pull request titles are supplied by forge contributors.
    "pull_request.list",
    // The accepted answer can carry the pull request's summary (contributor-supplied title).
    "pull_request.action",
    "terminal.read",
    "workspace.read",
    "workspace.search",
    // Directory entries can contain attacker-controlled file names.
    "workspace.list",
    // Patch text and file names originate in the repository.
    "thread.diff",
];

pub(crate) fn is_untrusted_output_path(path: &str) -> bool {
    UNTRUSTED_OUTPUT_PATHS.contains(&path)
}

fn is_meta_path(path: &str) -> bool {
    entry(path).is_some_and(|e| {
        matches!(
            e["path"].as_str(),
            Some("surface.call" | "surface.describe")
        )
    })
}

/// Fail-closed argument resolver for `goat_call` (`surface.call`), matching
/// `goat2_contracts::goat_call_target` alias rules.
fn resolve_call_args(args: &Value) -> Result<(String, Value), String> {
    let Some(obj) = args.as_object() else {
        return Err("Expected object arguments".into());
    };
    for key in obj.keys() {
        if !CALL_ARG_KEYS.contains(&key.as_str()) {
            return Err(format!("Unknown goat_call argument: {key}"));
        }
    }
    let mut targets: Vec<String> = Vec::new();
    for key in ["path", "name", "tool"] {
        if let Some(v) = obj.get(key) {
            let Some(s) = v.as_str().filter(|s| !s.trim().is_empty()) else {
                return Err(format!("{key} must be a non-empty string"));
            };
            targets.push(s.to_owned());
        }
    }
    match (obj.get("resource"), obj.get("verb")) {
        (Some(r), Some(v)) => {
            let Some(rs) = r.as_str().filter(|s| !s.trim().is_empty()) else {
                return Err("resource and verb must be non-empty strings".into());
            };
            let Some(vs) = v.as_str().filter(|s| !s.trim().is_empty()) else {
                return Err("resource and verb must be non-empty strings".into());
            };
            targets.push(format!("{rs}.{vs}"));
        }
        (None, None) => {}
        _ => return Err("resource and verb must both be provided".into()),
    }
    if targets.is_empty() {
        return Err("Missing path".into());
    }
    let target = targets[0].clone();
    if targets.iter().any(|t| t != &target) {
        return Err("Conflicting path aliases".into());
    }
    let mut payloads: Vec<&Value> = Vec::new();
    for key in ["args", "arguments", "input"] {
        if let Some(v) = obj.get(key) {
            if !v.is_object() && !v.is_null() {
                return Err("args must be an object".into());
            }
            payloads.push(v);
        }
    }
    if payloads.windows(2).any(|pair| pair[0] != pair[1]) {
        return Err("Conflicting argument aliases".into());
    }
    let payload = match payloads.first().copied() {
        Some(v) if v.is_object() => v.clone(),
        _ => json!({}),
    };
    Ok((target, payload))
}

// `failure_classes` lives in goat2-host-ports (the Part 5 host handlers settle keys by it too).
use goat2_host_ports::mcp::failure_classes;
pub(crate) use goat2_host_ports::mcp::key_domains;
mod operations;
pub mod remote_mcp_policy;
pub use remote_mcp_policy::{
    REMOTE_MCP_ALLOWED_METHODS, REMOTE_MCP_MAX_REQUEST_BYTES, REMOTE_MCP_MAX_RESPONSE_BYTES,
    RemoteMcpDispatcher, check_remote_external_mcp_policy, is_local_only_control_plane,
};
// The shared MCP model lives in goat2-host-ports (Wave 2 W2-ports); goat2-host keeps the `keys` shim
// with its host test.
use goat2_host_ports::mcp::keys;
use keys::{Keys, now_ms};

/// Maximum concurrent MCP thread history reads (`thread.read`, `thread.list`, `thread.search`)
/// to prevent parallel multi-worker reads from spiking host memory or starving the event loop
/// (T3 Code `#48831` `historyReads = Semaphore(2)` pattern).
pub(super) const HISTORY_READ_CONCURRENCY_LIMIT: usize = 2;

type Reservation = (Value, watch::Receiver<Option<SurfaceResult>>);
type Reservations = Arc<Mutex<HashMap<(String, String, String), Reservation>>>;
#[derive(Clone)]
pub struct Service {
    host: Arc<dyn McpHost>,
    /// Keyed calls of this host start that are still running or just answered (waiters).
    reservations: Reservations,
    /// Keyed outcomes kept across restarts, for a host that has no store of its own (tests);
    /// otherwise each keyed call asks the host, so a store that opens later is used (review P2).
    own_keys: Keys,
    operations: operations::OperationRegistry,
    /// Bounded concurrency semaphore guarding `thread.read` / `thread.list` / `thread.search`.
    pub(super) history_reads: Arc<tokio::sync::Semaphore>,
    /// Bounded concurrency tracker guarding active `subscriptions/listen` streams.
    pub(super) listen_sessions: Arc<ListenSessionTracker>,
    #[cfg(test)]
    producer_entry: Option<&'static Value>,
}

/// v1 `settlementOf` (envelope.ts:393-408 @916b5ccc1b2): what happens to a keyed call's key.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Settle {
    /// Nothing ran: the key may be used again.
    Release,
    /// The outcome is kept and replayed.
    Complete,
    /// Effects are uncertain: the key stays taken for good and replays outcome_unknown.
    Unknown,
}

/// v1 `settlementOf`: the failure's class comes from its reason (v1 `FAILURE_CLASSES`, with
/// GOAT 2's own reasons), else from its code alone, which proves nothing ran for no failure.
/// unknown_outcome stays unknown; a non-transient failure completes unless it releases the key;
/// a transient one (unavailable, timeout, resource_exhausted, internal) releases the key only
/// when it proves nothing ran, else its outcome is unknown. (Before: `retryable` stood in for
/// nothing-ran; owner, gaps row E2-MCPKEYS.) As in v1, a known reason's class code wins over
/// the code the failure was raised with (lane E read).
fn settlement(result: &SurfaceResult) -> Settle {
    let SurfaceResult::Error { error } = result else {
        return Settle::Complete;
    };
    let failure =
        failure_classes::class_of(&error.reason).unwrap_or(failure_classes::c(error.code));
    if error.code == ErrorCode::UnknownOutcome || failure.code == ErrorCode::UnknownOutcome {
        return Settle::Unknown;
    }
    let transient = matches!(
        failure.code,
        ErrorCode::Unavailable
            | ErrorCode::Timeout
            | ErrorCode::ResourceExhausted
            | ErrorCode::Internal
    );
    if !transient {
        return if failure.releases_key {
            Settle::Release
        } else {
            Settle::Complete
        };
    }
    if failure.nothing_ran {
        Settle::Release
    } else {
        Settle::Unknown
    }
}

fn storage_failed() -> SurfaceResult {
    SurfaceResult::err(
        ErrorCode::Unavailable,
        "storage_failed",
        "The call could not be recorded, so nothing ran",
        true,
    )
}

fn idempotency_mismatch() -> SurfaceResult {
    SurfaceResult::err(
        ErrorCode::Conflict,
        "idempotency_mismatch",
        "Key already used with different arguments",
        false,
    )
}

fn outcome_unknown() -> SurfaceResult {
    SurfaceResult::err(
        ErrorCode::UnknownOutcome,
        "outcome_unknown",
        "The original call did not complete",
        false,
    )
}

pub(crate) const OUTSIDE_CLIENT_THREAD_REQUIRED_REASON: &str =
    "Needs an agent running inside a GOAT thread.";

/// The longest a reply-mode `thread.wait` waits in the host (the host's `max_wait`).
const REPLY_WAIT_MAX: std::time::Duration = std::time::Duration::from_secs(60);

/// The MCP edge's outer guard on `thread.wait`. The host bounds every wait itself; a reply-mode
/// wait promises `still_running` with its cursor at its timeout, so its guard leaves room past
/// the wait: the caller's run slot resume (local), or the Pen handshake (up to 30 s) and GOAT 1's
/// 60 s answer margin (remote, HostThreadsMcpService.ts:760 @916b5ccc1b2). A plain wait keeps 60 s.
fn thread_wait_guard(a: &api::ThreadWaitArgs) -> std::time::Duration {
    if !a.reply_mode() {
        return std::time::Duration::from_secs(60);
    }
    let wait = a.timeout_ms.map_or(REPLY_WAIT_MAX, |ms| {
        std::time::Duration::from_millis(ms).min(REPLY_WAIT_MAX)
    });
    let margin = if a.host.is_some() { 95 } else { 15 };
    wait + std::time::Duration::from_secs(margin)
}

fn outside_client_thread_required(path: &str) -> api::SurfaceError {
    api::SurfaceError::new(
        ErrorCode::Unauthenticated,
        "thread_credential_required",
        format!(
            "{path} acts as the calling GOAT thread, so it needs an agent running inside GOAT. This MCP client signed in from outside a thread."
        ),
        false,
    )
}

fn outside_client_capability_denied(message: impl Into<String>) -> api::SurfaceError {
    api::SurfaceError::new(
        ErrorCode::PermissionDenied,
        "capability_denied",
        message,
        false,
    )
}

/// Centralized access-control policy for external MCP client bearer tokens (matching GOAT v1
/// `McpToolAccess.ts:97-642` and `toolAvailability.ts:69-117`), enforced by both `Service::call`
/// and `describe.rs` availability reporting.
#[allow(clippy::result_large_err)]
pub(crate) fn check_outside_client_policy(
    client: &crate::auth::ClientTokenGrant,
    path: &str,
    entry: &Value,
    args: Option<&Value>,
) -> Result<(), api::SurfaceError> {
    use crate::auth::{
        ClientTokenMode, SCOPE_DIAGNOSTICS_READ, SCOPE_ENVIRONMENT_MAINTAIN, SCOPE_FILESYSTEM_READ,
        SCOPE_FILESYSTEM_WRITE, SCOPE_MEMORY_READ, SCOPE_MEMORY_WRITE, SCOPE_ORCHESTRATION_OPERATE,
        SCOPE_ORCHESTRATION_READ, SCOPE_PROVIDERS_MANAGE, SCOPE_SETTINGS_WRITE,
        SCOPE_SOURCE_CONTROL_WRITE, SCOPE_TERMINAL_OPERATE,
    };

    // 1. Strictly thread-only tools ALWAYS return `thread_credential_required` (checked before
    // read-only caps, matching v1 `toolAvailability.ts:94-108`).
    if matches!(
        path,
        "origin.report"
            | "thread.report_result"
            | "mailbox.send"
            | "task.create"
            | "task.read"
            | "task.cancel"
            | "thread.start"
            | "thread.stop"
            | "thread.unwatch"
            | "thread.fork"
            | "thread.merge_back"
            | "thread.diff"
            | "thread.send_attachments"
            | "terminal.list"
            | "terminal.read"
            | "user.send"
            | "request.ask"
            | "handoff.create"
            | "handoff.withdraw"
            | "decision.request"
            | "decision.list"
            | "decision.read"
            | "decision.answer"
            | "decision.escalate"
            | "computer_use.request"
            | "computer_use.update"
            | "screen.run"
            | "code.run"
            | "html.preview"
            | "html.list"
            | "html.render"
            | "bot.notes_read"
            | "bot.wait_until"
            | "bot.list_waits"
            | "bot.cancel_wait"
            | "bot.notes_change"
            | "bot.propose"
            | "bot.proposals"
            | "review_findings.record"
            | "review_findings.export"
            | "pull_request.watch"
            | "pull_request.unwatch"
            | "pull_request.link"
            | "pull_request.action"
            | "worktree.handoff"
            | "worktree.status"
            | "queue.promote_to_steer"
            | "queue.edit"
            | "queue.cancel"
            | "queue.reorder"
            | "queue.resume"
            | "queued_run.start"
            | "operation.read"
            | "operation.wait"
            | "operation.cancel"
            | "attachment.prepare_upload"
            | "attachment.pending_list"
            | "attachment.discard"
            | "remote_update.status"
            | "remote_update.pre_stage"
            | "remote_update.apply_staged_restart"
            | "remote_update.rollback"
            | "ssh.thread_launch"
            | "ssh.host_prepare"
            | "ssh.host_add"
            | "ssh.host_forget"
    ) {
        return Err(outside_client_thread_required(path));
    }

    // 2. Meta tools are always callable by any authenticated outside client.
    if matches!(path, "surface.describe" | "surface.call") {
        return Ok(());
    }

    // An outside client waits only for a reply (lane goat2_mcp_reply_delivery S1): a plain wait on
    // a child registers as the waiter of its run, and that run's result belongs to the thread that
    // owns it (GOAT 1 keeps thread.wait thread-only, toolAvailability.ts:94-95 @916b5ccc1b2).
    if path == "thread.wait"
        && args.is_some_and(|a| {
            !["afterSeq", "inputId", "returnReply"]
                .iter()
                .any(|k| a.get(*k).is_some_and(|v| !v.is_null()))
        })
    {
        return Err(api::SurfaceError::new(
            ErrorCode::Unauthenticated,
            "thread_credential_required",
            "thread.wait from outside a GOAT thread waits only for a reply: pass afterSeq (goat_thread_send's baselineSeq), inputId or returnReply.",
            false,
        ));
    }

    // Searching the forge reaches every pull request the host's forge credential can see, not only
    // GOAT's own links, so it stays with agent threads on this host (lane L5).
    if path == "pull_request.list"
        && args.is_some_and(|a| a.get("scope").and_then(Value::as_str) == Some("search"))
    {
        return Err(api::SurfaceError::new(
            ErrorCode::Unauthenticated,
            "thread_credential_required",
            "pull_request.list with scope \"search\" searches the forge with this host's credential, so it needs an agent running inside GOAT. Outside clients can list linked pull requests (scope \"linked\").",
            false,
        ));
    }

    // 3. SSH-reaching calls are always refused for read-only clients (v1 `McpToolAccess.ts:121-123`).
    if path.starts_with("ssh.") && client.is_read_only() {
        return Err(outside_client_capability_denied(
            "This call reaches other machines with this machine's SSH keys, and this MCP client was approved for read-only access.",
        ));
    }

    // 4. Approval-gated / control-plane / settings / project / workspace / terminal / worktree
    // write paths: enforce read-only cap, then FullAccess + scope cap, then refuse cleanly as
    // thread-bound since GOAT 2 approval cards require a live calling thread.
    if let Some(required_scope) = match path {
        "environment.settings_update"
        | "project.create"
        | "project.update"
        | "project.delete"
        | "project.clone"
        | "appearance.theme_set"
        | "bot.create"
        | "bot.update"
        | "skill.set_enabled" => Some(SCOPE_SETTINGS_WRITE),
        "provider.set_enabled" | "provider.update" | "provider.set_default" | "provider.check" => {
            Some(SCOPE_PROVIDERS_MANAGE)
        }
        "machine.connect"
        | "machine.trust"
        | "machine.forget"
        | "machine.cordon"
        | "machine.uncordon"
        | "machine.drain"
        | "machine.complete_drain"
        | "machine.color_set"
        | "schedule.create"
        | "schedule.update"
        | "schedule.delete"
        | "schedule.run" => Some(SCOPE_ENVIRONMENT_MAINTAIN),
        "workspace.write" => Some(SCOPE_FILESYSTEM_WRITE),
        "terminal.open" | "terminal.write" | "terminal.clear" | "terminal.restart"
        | "terminal.close" => Some(SCOPE_TERMINAL_OPERATE),
        "worktree.remove" | "worktree.cleanup" => Some(SCOPE_SOURCE_CONTROL_WRITE),
        _ => None,
    } {
        if client.is_read_only() {
            return Err(outside_client_capability_denied(
                "This tool changes the environment, and this MCP client was approved for read-only access.",
            ));
        }
        if client.mode != ClientTokenMode::FullAccess || !client.has_scope(required_scope) {
            return Err(outside_client_capability_denied(
                "Changing projects or environment settings needs a live full-access/default calling thread or a full-access client.",
            ));
        }
        return Err(outside_client_thread_required(path));
    }

    // 5. Explicitly allowed outside-client tools: enforce read-only cap and scope requirements.
    let required_scope = match path {
        "thread.send" | "thread.launch" | "thread.interrupt" | "thread.organize"
        | "thread.resend" | "mailbox.register" | "mailbox.close" => SCOPE_ORCHESTRATION_OPERATE,
        "thread.list"
        | "thread.read"
        | "thread.status"
        | "thread.wait"
        | "thread.replies_inbox"
        | "mailbox.read"
        | "mailbox.wait"
        | "thread.search"
        | "thread.turn_diff"
        | "project.list"
        | "project.read"
        | "provider.list"
        | "provider.diagnose"
        | "provider.addable_list"
        | "host.status"
        | "machine.status"
        | "machine.placement"
        | "environment.read"
        | "environment.settings_read"
        | "environment.settings_schema"
        | "environment.usage"
        | "docs.search"
        | "docs.read"
        | "appearance.theme_read"
        | "bot.list"
        | "bot.read"
        | "mcp_server.list"
        | "mcp_server.status"
        | "skill.list"
        | "secret.list"
        | "channel.list"
        | "channel.status"
        | "scheduler.status"
        | "schedule.list"
        | "schedule.delivery_list"
        | "ssh.host_list"
        | "ssh.host_status"
        | "worktree.list"
        | "worktree.inventory"
        | "pull_request.list"
        | "pull_request.read"
        | "pull_request.checks"
        | "pull_request.activity"
        | "queue.list"
        | "queue.read" => SCOPE_ORCHESTRATION_READ,
        "host.diagnostics" => SCOPE_DIAGNOSTICS_READ,
        "memory.search" | "memory.read" | "memory.source" | "memory.status" => SCOPE_MEMORY_READ,
        "memory.edit" | "memory.remember" | "memory.forget" => SCOPE_MEMORY_WRITE,
        "workspace.list" | "workspace.read" | "workspace.search" => SCOPE_FILESYSTEM_READ,
        // Fail closed for any unknown or future tool not explicitly opened to outside clients.
        _ => return Err(outside_client_thread_required(path)),
    };

    if client.is_read_only() && entry["effect"].as_str() != Some("read") {
        return Err(outside_client_capability_denied(
            "This tool changes the environment, and this MCP client was approved for read-only access.",
        ));
    }

    if !client.has_scope(required_scope) {
        return Err(outside_client_capability_denied(format!(
            "This MCP client token does not have the required '{required_scope}' scope for {path}."
        )));
    }

    Ok(())
}

/// Captures both `ACTIVE_OUTSIDE_CLIENT` and `ACTIVE_REMOTE_MCP` task-locals from the current
/// task and binds them around a future before it crosses a `tokio::spawn` boundary.
fn scope_spawned_caller_context<F: std::future::Future>(
    fut: F,
) -> impl std::future::Future<Output = F::Output> {
    let outside_client = crate::auth::active_outside_client();
    let remote_mcp = crate::auth::active_remote_mcp();
    crate::auth::ACTIVE_REMOTE_MCP.scope(
        remote_mcp,
        crate::auth::ACTIVE_OUTSIDE_CLIENT.scope(outside_client, fut),
    )
}

fn redact_surface_result_client_tokens(result: &mut SurfaceResult) {
    match result {
        SurfaceResult::Ok { value, meta, .. } => {
            crate::auth::redact_client_tokens_value(value);
            if let Some(meta) = meta {
                crate::auth::redact_client_tokens_value(meta);
            }
        }
        SurfaceResult::Error { error } => {
            error.message = crate::auth::redact_client_tokens(&error.message);
            if let Some(details) = &mut error.details {
                crate::auth::redact_client_tokens_value(details);
            }
        }
        SurfaceResult::NeedsHuman { handoff, next, .. } => {
            handoff.title = crate::auth::redact_client_tokens(&handoff.title);
            if let Some(next) = next
                && let Some(args) = &mut next.args
            {
                crate::auth::redact_client_tokens_value(args);
            }
        }
    }
}

#[derive(Clone)]
struct AuthState {
    host: Arc<dyn McpHost>,
    challenges: Arc<crate::http_guard::McpChallengeStore>,
    require_challenge: bool,
}

#[derive(Clone)]
struct VerifiedMcpToken(String);

impl std::fmt::Debug for VerifiedMcpToken {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("VerifiedMcpToken(<redacted>)")
    }
}

async fn auth(
    axum::extract::State(state): axum::extract::State<AuthState>,
    mut req: Request<Body>,
    next: Next,
) -> Response {
    use axum::response::IntoResponse;
    let Some(token) = req
        .headers()
        .get(AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.strip_prefix("Bearer "))
        .map(str::to_owned)
    else {
        return StatusCode::UNAUTHORIZED.into_response();
    };
    let Some(grant) = state.host.grant(&token) else {
        return StatusCode::UNAUTHORIZED.into_response();
    };
    let path = req.uri().path().to_owned();
    if path == crate::http_guard::MCP_RUNTIME_CHALLENGE_PATH {
        req.extensions_mut().insert(grant);
        req.extensions_mut().insert(VerifiedMcpToken(token));
        return next.run(req).await;
    }
    if let Err(rejection) = state.challenges.precheck_headers(
        req.headers(),
        &token,
        req.method(),
        &path,
        state.require_challenge,
    ) {
        return rejection.into_response();
    }
    req.extensions_mut().insert(grant);
    next.run(req).await
}

async fn issue_runtime_challenge(
    axum::extract::State(challenges): axum::extract::State<
        Arc<crate::http_guard::McpChallengeStore>,
    >,
    axum::extract::Extension(verified): axum::extract::Extension<VerifiedMcpToken>,
) -> Response {
    use axum::http::{HeaderName, HeaderValue, header};
    use axum::response::IntoResponse;
    let challenge = challenges.issue(&verified.0);
    let mut response = (StatusCode::OK, axum::Json(challenge)).into_response();
    let headers = response.headers_mut();
    headers.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    headers.insert(header::PRAGMA, HeaderValue::from_static("no-cache"));
    headers.insert(
        HeaderName::from_static("x-content-type-options"),
        HeaderValue::from_static("nosniff"),
    );
    response
}

/// Build the authenticated streamable HTTP MCP router.
pub fn router(host: Arc<dyn McpHost>) -> Router {
    router_with_challenge_store(
        host,
        Arc::new(crate::http_guard::McpChallengeStore::new()),
        crate::http_guard::require_mcp_challenge_from_env(),
    )
}

#[derive(Clone)]
struct CircuitGuardedService {
    inner: Service,
    breaker: circuit_breaker::McpCircuitBreaker,
}

fn sanitize_circuit_target(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty()
        || trimmed.len() > 128
        || !trimmed
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b':'))
    {
        return None;
    }
    Some(trimmed.to_ascii_lowercase())
}

fn is_local_host_alias(target: &str) -> bool {
    matches!(target, "local" | "localhost" | "self" | "127.0.0.1" | "::1")
}

fn extract_remote_host_target(args: &Value) -> Option<String> {
    let raw = args
        .get("host")
        .and_then(Value::as_str)
        .or_else(|| {
            args.get("target")
                .and_then(|t| t.get("host"))
                .and_then(Value::as_str)
        })
        .or_else(|| {
            args.get("machine")
                .and_then(|m| m.get("nodeId").or_else(|| m.get("name")))
                .and_then(Value::as_str)
        })?;
    let target = sanitize_circuit_target(raw)?;
    if is_local_host_alias(&target) {
        return None;
    }
    Some(target)
}

/// Derive a deterministic `(provider, tool)` circuit key ONLY for remote / external-routed MCP
/// calls, returning `None` for all local GOAT MCP tools (`screen.run`, local `thread.*`,
/// local `task.*`, `memory.*`, `workspace.*`, `worktree.*`, `operation.*`, `surface.*`, etc.).
///
/// Target identifiers are strictly normalized and bounded so malformed caller arguments cannot
/// pollute the circuit breaker table.
pub(crate) fn circuit_key_for_call(
    path: &str,
    args: &Value,
) -> Option<circuit_breaker::CircuitKey> {
    // Remote-host-routable paths: guarded ONLY when routing to an explicit remote host target.
    if matches!(
        path,
        "thread.launch"
            | "thread.read"
            | "thread.send"
            | "thread.status"
            | "thread.list"
            | "thread.search"
            | "thread.wait"
            | "thread.unwatch"
            | "thread.interrupt"
            | "thread.stop"
            | "thread.organize"
            | "thread.resend"
            | "task.create"
            | "task.read"
            | "task.cancel"
            | "artifact.pull"
            | "artifact.push"
            | "host.status"
            | "host.diagnostics"
            | "environment.usage"
            | "environment.settings_read"
            | "environment.settings_update"
            | "provider.list"
            | "provider.diagnose"
            | "provider.addable_list"
            | "provider.set_enabled"
            | "provider.update"
            | "provider.set_default"
    ) {
        let remote = extract_remote_host_target(args)?;
        return Some(circuit_breaker::CircuitKey::new(
            format!("remote:{remote}"),
            path,
        ));
    }

    // Remote SSH commands targeting an external host.
    if matches!(
        path,
        "ssh.thread_launch" | "ssh.host_status" | "ssh.host_prepare" | "ssh.host_add"
    ) {
        let target = args
            .get("host")
            .and_then(Value::as_str)
            .and_then(sanitize_circuit_target)
            .filter(|t| !is_local_host_alias(t))?;
        return Some(circuit_breaker::CircuitKey::new(
            format!("ssh:{target}"),
            path,
        ));
    }

    // External cloud machine operations: guard only when scoped to a specific target.
    if path.starts_with("cloud_machine.") {
        let target = args
            .get("host")
            .or_else(|| args.get("machineId"))
            .or_else(|| args.get("name"))
            .and_then(Value::as_str)
            .and_then(sanitize_circuit_target)?;
        return Some(circuit_breaker::CircuitKey::new(
            format!("cloud:{target}"),
            path,
        ));
    }

    // Remote update operations targeting an external machine: guard only when scoped to a
    // non-local target (omitted target on `remote_update.status` reads the local snapshot).
    if path.starts_with("remote_update.") {
        let target = args
            .get("target")
            .or_else(|| args.get("host"))
            .and_then(Value::as_str)
            .and_then(sanitize_circuit_target)
            .filter(|t| !is_local_host_alias(t))?;
        return Some(circuit_breaker::CircuitKey::new(
            format!("remote_update:{target}"),
            path,
        ));
    }

    // Remote peer connection attempts.
    if path == "machine.connect" {
        let target = args
            .get("nodeId")
            .and_then(Value::as_str)
            .and_then(sanitize_circuit_target)?;
        return Some(circuit_breaker::CircuitKey::new(
            format!("machine:{target}"),
            path,
        ));
    }

    // External provider health/catalog check: isolate remote targets by host (+ optional instanceId),
    // and guard local checks only when scoped to a specific instanceId.
    if path == "provider.check" {
        let instance = args
            .get("instanceId")
            .and_then(Value::as_str)
            .and_then(sanitize_circuit_target);
        if let Some(remote) = extract_remote_host_target(args) {
            let key = match instance {
                Some(inst) => format!("remote:{remote}:{inst}"),
                None => format!("remote:{remote}"),
            };
            return Some(circuit_breaker::CircuitKey::new(key, path));
        }
        let target = instance?;
        return Some(circuit_breaker::CircuitKey::new(target, path));
    }

    // All other paths are local host operations and must never be circuit-broken.
    None
}

/// Returns `true` ONLY when an MCP failure represents a genuine downstream transport,
/// connectivity, crash, or external-provider outage that should trip the circuit breaker.
///
/// Caller/domain errors, local timeouts (`timeout`, `wait_timeout`), script execution errors
/// (`PreviewAutomationExecutionError`), storage errors (`storage_failed`), and orchestration
/// errors NEVER trip the circuit breaker.
pub(crate) fn should_trip_circuit(result: &SurfaceResult) -> bool {
    let SurfaceResult::Error { error } = result else {
        return false;
    };
    matches!(
        error.reason.as_str(),
        "peer_unreachable"
            | "host_unreachable"
            | "host_unavailable"
            | "remote_host_unreachable"
            | "remote_hosts_unavailable"
            | "provider_unavailable"
            | "providers_unavailable"
            | "fleet_unavailable"
            | "transport_error"
            | "transfer_failed"
            | "coordinator_closed"
            | "unreachable"
            | "startup_failed"
            | "ssh_failed"
            | "catalog_sync_failed"
            | "fetch_failed"
            | "remote_init_failed"
    )
}

fn circuit_open_result(err: circuit_breaker::CircuitOpenError) -> SurfaceResult {
    let mut surface = api::SurfaceError::new(
        ErrorCode::Unavailable,
        circuit_breaker::CIRCUIT_OPEN_ERROR_CODE,
        err.to_string(),
        true,
    );
    surface.details = Some(err.to_json_value());
    surface.into()
}

fn settle_circuit_permit(permit: circuit_breaker::CircuitPermit, result: &SurfaceResult) {
    match result {
        SurfaceResult::Ok { .. } | SurfaceResult::NeedsHuman { .. } => {
            permit.record_success();
        }
        SurfaceResult::Error { .. } if should_trip_circuit(result) => {
            permit.record_failure();
        }
        SurfaceResult::Error { .. } => {
            // Caller or domain refusal (InvalidRequest, PermissionDenied, NotFound, Conflict,
            // etc.): never count against downstream health and release any half-open probe slot
            // neutrally without re-opening the circuit for another cooldown.
            permit.release_neutral();
        }
    }
}

async fn run_guarded_call<F, Fut>(
    breaker: &circuit_breaker::McpCircuitBreaker,
    path: &str,
    args: &Value,
    call: F,
) -> SurfaceResult
where
    F: FnOnce() -> Fut,
    Fut: std::future::Future<Output = SurfaceResult>,
{
    let permit = if let Some(key) = circuit_key_for_call(path, args) {
        match breaker.acquire(key) {
            Ok(permit) => Some(permit),
            Err(open_err) => return circuit_open_result(open_err),
        }
    } else {
        None
    };
    let result = call().await;
    if let Some(permit) = permit {
        settle_circuit_permit(permit, &result);
    }
    result
}

/// Build the authenticated streamable HTTP MCP router backed by a caller-supplied
/// [circuit_breaker::McpCircuitBreaker].
pub fn router_with_circuit_breaker(
    host: Arc<dyn McpHost>,
    breaker: circuit_breaker::McpCircuitBreaker,
) -> Router {
    let server = Service {
        host: host.clone(),
        reservations: Arc::new(Mutex::new(HashMap::new())),
        own_keys: match host.keys() {
            Some(_) => Keys::Memory,
            None => keys::open_handle(host.data_dir()).0,
        },
        operations: operations::OperationRegistry::new(host.data_dir()),
        history_reads: Arc::new(tokio::sync::Semaphore::new(HISTORY_READ_CONCURRENCY_LIMIT)),
        listen_sessions: Arc::new(ListenSessionTracker::default()),
        #[cfg(test)]
        producer_entry: None,
    };
    router_with_service_challenges_and_breaker(
        host,
        server,
        Arc::new(crate::http_guard::McpChallengeStore::new()),
        crate::http_guard::require_mcp_challenge_from_env(),
        breaker,
    )
}

/// Build the authenticated streamable HTTP MCP router backed by a caller-supplied
/// [crate::http_guard::McpChallengeStore].
pub fn router_with_challenge_store(
    host: Arc<dyn McpHost>,
    challenges: Arc<crate::http_guard::McpChallengeStore>,
    require_challenge: bool,
) -> Router {
    let server = Service {
        host: host.clone(),
        reservations: Arc::new(Mutex::new(HashMap::new())),
        own_keys: match host.keys() {
            Some(_) => Keys::Memory,
            None => keys::open_handle(host.data_dir()).0,
        },
        operations: operations::OperationRegistry::new(host.data_dir()),
        history_reads: Arc::new(tokio::sync::Semaphore::new(HISTORY_READ_CONCURRENCY_LIMIT)),
        listen_sessions: Arc::new(ListenSessionTracker::default()),
        #[cfg(test)]
        producer_entry: None,
    };
    router_with_service_challenges_and_breaker(
        host,
        server,
        challenges,
        require_challenge,
        circuit_breaker::McpCircuitBreaker::with_default_config(),
    )
}

#[cfg(all(test, unix))]
fn router_with_service(host: Arc<dyn McpHost>, server: Service) -> Router {
    router_with_service_challenges_and_breaker(
        host,
        server,
        Arc::new(crate::http_guard::McpChallengeStore::new()),
        crate::http_guard::require_mcp_challenge_from_env(),
        circuit_breaker::McpCircuitBreaker::with_default_config(),
    )
}

fn router_with_service_challenges_and_breaker(
    host: Arc<dyn McpHost>,
    server: Service,
    challenges: Arc<crate::http_guard::McpChallengeStore>,
    require_challenge: bool,
    breaker: circuit_breaker::McpCircuitBreaker,
) -> Router {
    let guarded = CircuitGuardedService {
        inner: server,
        breaker,
    };
    let service = StreamableHttpService::new(
        move || Ok(guarded.clone()),
        Arc::new(NeverSessionManager::default()),
        StreamableHttpServerConfig::default()
            .with_legacy_session_mode(false)
            .with_json_response(true)
            .enforce_origin_validation(),
    );
    let auth_state = AuthState {
        host,
        challenges: challenges.clone(),
        require_challenge,
    };
    Router::new()
        .route_service("/mcp", service)
        .route(
            crate::http_guard::MCP_RUNTIME_CHALLENGE_PATH,
            axum::routing::post(issue_runtime_challenge).with_state(challenges),
        )
        .layer(middleware::from_fn_with_state(auth_state, auth))
}
fn compact_signature(e: &Value, max_optional: usize) -> String {
    let schema = &e["inputSchema"];
    let required = schema["required"].as_array();
    let mut s = format!("({}", e["path"].as_str().unwrap_or(""));
    if let Some(props) = schema["properties"].as_object() {
        let mut optional_shown = 0usize;
        let mut optional_omitted = false;
        for k in props.keys() {
            let needed = required.is_some_and(|r| r.contains(&json!(k)));
            if needed || optional_shown < max_optional {
                s.push_str(&format!(" :{k}{}", if needed { "" } else { "?" }));
                if !needed {
                    optional_shown += 1;
                }
            } else {
                optional_omitted = true;
            }
        }
        if optional_omitted {
            s.push_str(" ...");
        }
    }
    s.push(')');
    s
}
macro_rules! decode {
    ($args:expr,$entry:expr,$ty:ty) => {
        match serde_json::from_value::<$ty>($args.clone()) {
            Ok(v) => v,
            Err(e) => return invalid_args($entry, &$args, e.to_string()),
        }
    };
}
/// Returns `true` when a thread in read-only Plan mode is allowed to reach `path`.
/// Every registry `effect == "read"` path is allowed; among non-read paths only the read-only
/// QuickJS batch container (`code.run`, whose inner `goat.call`s re-enter `Service::call` and
/// hit this guard), non-mutating user questions/reports ([PLAN_MODE_ASK_REPORT_PATHS]), and
/// child-delegation paths (which enforce Plan-mode inheritance and refuse escalation with
/// `interaction_mode_escalation_denied`) may proceed. `decision.request` opens a durable
/// decision card and stays fenced (W2-A S3-01). Every other `write` and `destructive` path
/// (including `screen.run`,
/// `computer_use.*`, `terminal.{open,write,clear,restart,close}`, `workspace.write`, `worktree.*`
/// mutations, `thread.{send,merge_back,...}`, `pull_request.link`, `html.render`,
/// `bot.notes_change`, etc.) is hard-refused with `plan_mode_read_only`.
pub fn plan_mode_allows_path(path: &str, entry: &Value) -> bool {
    if path == "html.preview" {
        return false;
    }
    if entry["effect"].as_str() == Some("read") {
        return true;
    }
    PLAN_MODE_ASK_REPORT_PATHS.contains(&path)
        || matches!(
            path,
            "code.run" | "thread.start" | "task.create" | "thread.launch" | "thread.fork"
        )
}

/// Non-mutating ask/report paths a Plan thread keeps under either Plan detector: a Plan child
/// must still be able to ask the person and report its result to its parent.
const PLAN_MODE_ASK_REPORT_PATHS: &[&str] = &[
    "request.ask",
    "decision.escalate",
    "origin.report",
    "thread.report_result",
    "user.send",
];

/// Whether the router asks [api::McpHost::brain_fence] before `path`: every registry entry whose
/// `effect` is not `read` (`write` and `destructive`, and an entry with no effect at all), except
/// the two containers whose inner calls each come back through the router (`code.run`,
/// `surface.call`).
pub fn brain_fenced_path(path: &str, entry: &Value) -> bool {
    !matches!(path, "code.run" | "surface.call") && entry["effect"].as_str() != Some("read")
}

/// Runs one handler: the brain fence again right before it (after authorization, which may wait
/// on a person, and key reservation), and a gated handler inside its brain deadline.
async fn dispatch(
    service: &Service,
    caller: &api::Caller,
    screen_capable: bool,
    code_mode_exposed: bool,
    path: &str,
    args: Value,
    e: &Value,
) -> SurfaceResult {
    let host = service.host.as_ref();
    if brain_fenced_path(path, e) {
        if let Err(refused) = host.brain_fence(caller, path).await {
            return refused;
        }
        match host.brain_deadline(caller) {
            Err(refused) => return refused,
            Ok(None) => {}
            Ok(Some(deadline)) => {
                return goat2_host_ports::brain_deadline::CALL_BRAIN_DEADLINE
                    .scope(
                        deadline,
                        run_handler(
                            service,
                            caller,
                            screen_capable,
                            code_mode_exposed,
                            path,
                            args,
                            e,
                        ),
                    )
                    .await;
            }
        }
    }
    run_handler(
        service,
        caller,
        screen_capable,
        code_mode_exposed,
        path,
        args,
        e,
    )
    .await
}

async fn run_handler(
    service: &Service,
    caller: &api::Caller,
    screen_capable: bool,
    code_mode_exposed: bool,
    path: &str,
    args: Value,
    e: &Value,
) -> SurfaceResult {
    let host = service.host.as_ref();
    match path {
        "screen.run" => {
            let request = match serde_json::from_value::<goat2_contracts::ScreenRunRequest>(args) {
                Ok(request) => request,
                Err(_) => return invalid(e, "invalid screen run arguments".into()),
            };
            host.screen_run(caller, request, screen_capable).await
        }
        "operation.read" => {
            let a = decode!(args, e, operations::ReadArgs);
            service
                .operations
                .read(caller.thread_id.as_str(), &a.operation_id)
                .await
        }
        "operation.wait" => {
            let a = decode!(args, e, operations::WaitArgs);
            service
                .operations
                .wait(caller.thread_id.as_str(), &a.operation_id, a.timeout_ms)
                .await
        }
        "operation.cancel" => {
            let a = decode!(args, e, operations::CancelArgs);
            let keys = service.keys();
            service
                .operations
                .cancel(&keys, caller.thread_id.as_str(), &a)
                .await
        }
        "thread.start" => {
            // C5-41: the host clamps a wait above 60000 ms, never refuses it.
            host.thread_start(caller, decode!(args, e, api::ThreadStartMcpInput))
                .await
        }
        "thread.launch" => {
            host.thread_launch(caller, decode!(args, e, api::ThreadLaunchArgs))
                .await
        }
        "task.create" => {
            host.task_create(caller, decode!(args, e, api::TaskCreateArgs))
                .await
        }
        "thread.status" => {
            host.thread_status(caller, decode!(args, e, api::ThreadStatusArgs))
                .await
        }
        "origin.report" => {
            host.origin_report(caller, decode!(args, e, api::OriginReportArgs))
                .await
        }
        "artifact.pull" => {
            host.artifact_pull(caller, decode!(args, e, api::ArtifactPullArgs))
                .await
        }
        "artifact.push" => {
            host.artifact_push(caller, decode!(args, e, api::ArtifactPushArgs))
                .await
        }
        "memory.search" => {
            host.memory_search(caller, decode!(args, e, api::MemorySearchArgs))
                .await
        }
        "memory.read" => {
            host.memory_read(caller, decode!(args, e, api::MemoryReadArgs))
                .await
        }
        "memory.edit" => {
            host.memory_edit(caller, decode!(args, e, api::MemoryEditArgs))
                .await
        }
        "memory.remember" => {
            host.memory_remember(caller, decode!(args, e, api::MemoryRememberArgs))
                .await
        }
        "memory.forget" => {
            host.memory_forget(caller, decode!(args, e, api::MemoryForgetArgs))
                .await
        }
        "memory.source" => {
            host.memory_source(caller, decode!(args, e, api::MemorySourceArgs))
                .await
        }
        "memory.status" => {
            host.memory_status(caller, decode!(args, e, api::MemoryStatusArgs))
                .await
        }
        "schedule.create" => {
            host.schedule_create(caller, decode!(args, e, schedule::ScheduleCreateArgs))
                .await
        }
        "schedule.list" => {
            host.schedule_list(caller, decode!(args, e, schedule::ScheduleListArgs))
                .await
        }
        "schedule.update" => {
            host.schedule_update(caller, decode!(args, e, schedule::ScheduleUpdateArgs))
                .await
        }
        "schedule.delete" => {
            host.schedule_delete(caller, decode!(args, e, schedule::ScheduleDeleteArgs))
                .await
        }
        "schedule.run" => {
            host.schedule_run(caller, decode!(args, e, schedule::ScheduleRunArgs))
                .await
        }
        "schedule.delivery_list" => {
            host.schedule_delivery_list(
                caller,
                decode!(args, e, schedule::ScheduleDeliveryListArgs),
            )
            .await
        }
        "scheduler.status" => {
            host.scheduler_status(caller, decode!(args, e, schedule::SchedulerStatusArgs))
                .await
        }
        "thread.fork" => {
            host.thread_fork(caller, decode!(args, e, api::ThreadForkArgs))
                .await
        }
        "thread.merge_back" => {
            host.thread_merge_back(caller, decode!(args, e, api::ThreadMergeBackArgs))
                .await
        }
        "thread.interrupt" => {
            host.thread_interrupt(caller, decode!(args, e, api::ThreadInterruptArgs))
                .await
        }
        "thread.organize" => {
            host.thread_organize(
                caller,
                decode!(args, e, goat2_contracts::ThreadOrganizeInput),
            )
            .await
        }
        "thread.resend" => {
            host.thread_resend(caller, decode!(args, e, api::ThreadResendArgs))
                .await
        }
        "thread.send" => {
            host.thread_send(caller, decode!(args, e, api::ThreadSendArgs))
                .await
        }
        "thread.send_attachments" => {
            host.thread_send_attachments(caller, decode!(args, e, api::ThreadSendAttachmentsArgs))
                .await
        }
        "attachment.prepare_upload" => {
            host.attachment_prepare_upload(
                caller,
                decode!(args, e, api::AttachmentPrepareUploadArgs),
            )
            .await
        }
        "attachment.pending_list" => {
            host.attachment_pending_list(caller, decode!(args, e, api::AttachmentPendingListArgs))
                .await
        }
        "attachment.discard" => {
            host.attachment_discard(caller, decode!(args, e, api::AttachmentDiscardArgs))
                .await
        }
        "workspace.list" => {
            host.workspace_list(caller, decode!(args, e, api::WorkspaceListArgs))
                .await
        }
        "workspace.search" => {
            host.workspace_search(caller, decode!(args, e, api::WorkspaceSearchArgs))
                .await
        }
        "workspace.write" => {
            host.workspace_write(caller, decode!(args, e, api::WorkspaceWriteArgs))
                .await
        }
        "workspace.read" => {
            host.workspace_read(caller, decode!(args, e, api::WorkspaceReadArgs))
                .await
        }
        "worktree.list" => {
            host.worktree_list(caller, decode!(args, e, api::WorktreeListArgs))
                .await
        }
        "worktree.inventory" => {
            host.worktree_inventory(caller, decode!(args, e, api::WorktreeInventoryArgs))
                .await
        }
        "worktree.remove" => {
            host.worktree_remove(caller, decode!(args, e, api::WorktreeRemoveArgs))
                .await
        }
        "worktree.cleanup" => {
            host.worktree_cleanup(caller, decode!(args, e, api::WorktreeCleanupArgs))
                .await
        }
        "project.list" => {
            host.project_list(caller, decode!(args, e, api::ProjectListArgs))
                .await
        }
        "provider.list" => {
            let mut a = decode!(args, e, api::ProviderListArgs);
            a.search = a.search.map(|s| s.trim().to_owned());
            host.provider_list(caller, a).await
        }
        "provider.diagnose" => {
            host.provider_diagnose(caller, decode!(args, e, api::ProviderDiagnoseArgs))
                .await
        }
        "provider.addable_list" => {
            host.provider_addable_list(caller, decode!(args, e, api::ProviderAddableListArgs))
                .await
        }
        "terminal.list" => {
            host.terminal_list(caller, decode!(args, e, api::TerminalListArgs))
                .await
        }
        "terminal.read" => {
            host.terminal_read(caller, decode!(args, e, api::TerminalReadArgs))
                .await
        }
        "terminal.open" => {
            host.terminal_open(caller, decode!(args, e, api::TerminalOpenArgs))
                .await
        }
        "terminal.write" => {
            host.terminal_write(caller, decode!(args, e, api::TerminalWriteArgs))
                .await
        }
        "terminal.clear" => {
            host.terminal_clear(caller, decode!(args, e, api::TerminalHandleKeyedArgs))
                .await
        }
        "terminal.restart" => {
            host.terminal_restart(caller, decode!(args, e, api::TerminalHandleKeyedArgs))
                .await
        }
        "terminal.close" => {
            host.terminal_close(caller, decode!(args, e, api::TerminalHandleKeyedArgs))
                .await
        }
        "device.list" => device_dispatch::dispatch(service, caller, "device.list", args, e).await,
        "device.open" => device_dispatch::dispatch(service, caller, "device.open", args, e).await,
        "device.screenshot" => {
            device_dispatch::dispatch(service, caller, "device.screenshot", args, e).await
        }
        "device.close" => device_dispatch::dispatch(service, caller, "device.close", args, e).await,
        "project.read" => {
            host.project_read(caller, decode!(args, e, goat2_contracts::ProjectReadInput))
                .await
        }
        "project.create" => {
            host.project_create(caller, decode!(args, e, api::ProjectCreateArgs))
                .await
        }
        "project.update" => {
            host.project_update(caller, decode!(args, e, api::ProjectUpdateArgs))
                .await
        }
        "thread.read" => {
            let decoded = decode!(args, e, api::ThreadReadArgs);
            let _permit = service.history_reads.acquire().await.ok();
            host.thread_read(caller, decoded).await
        }
        "thread.turn_diff" => {
            host.thread_turn_diff(caller, decode!(args, e, api::ThreadTurnDiffArgs))
                .await
        }
        "thread.list" => {
            let decoded = decode!(args, e, api::ThreadListArgs);
            let _permit = service.history_reads.acquire().await.ok();
            host.thread_list(caller, decoded).await
        }
        "thread.replies_inbox" => {
            host.thread_replies_inbox(caller, decode!(args, e, api::ThreadRepliesInboxArgs))
                .await
        }
        "mailbox.register" => {
            host.mailbox_register(caller, decode!(args, e, api::MailboxRegisterArgs))
                .await
        }
        "mailbox.send" => {
            host.mailbox_send(caller, decode!(args, e, api::MailboxSendArgs))
                .await
        }
        "mailbox.read" => {
            host.mailbox_read(caller, decode!(args, e, api::MailboxReadArgs))
                .await
        }
        "mailbox.wait" => {
            let a = decode!(args, e, api::MailboxWaitArgs);
            if a.timeout_ms.is_some_and(|n| n == 0 || n > 25_000) {
                return invalid(e, "timeoutMs must be between 1 and 25000".into());
            }
            let wait_ms = a.timeout_ms.unwrap_or(20_000);
            let guard =
                std::time::Duration::from_millis(wait_ms) + std::time::Duration::from_secs(10);
            match tokio::time::timeout(guard, host.mailbox_wait(caller, a)).await {
                Ok(result) => result,
                Err(_) => SurfaceResult::err(
                    ErrorCode::Timeout,
                    "wait_timeout",
                    "Mailbox wait exceeded its time limit",
                    true,
                ),
            }
        }
        "mailbox.close" => {
            host.mailbox_close(caller, decode!(args, e, api::MailboxCloseArgs))
                .await
        }
        "thread.wait" => {
            let a = decode!(args, e, api::ThreadWaitArgs);
            if a.timeout_ms.is_some_and(|n| n > 60000) {
                return invalid(e, "timeoutMs exceeds 60000".into());
            }
            let guard = thread_wait_guard(&a);
            match tokio::time::timeout(guard, host.thread_wait(caller, a)).await {
                Ok(result) => result,
                Err(_) => SurfaceResult::err(
                    ErrorCode::Timeout,
                    "wait_timeout",
                    "Thread wait exceeded its time limit",
                    true,
                ),
            }
        }
        "thread.stop" => {
            host.thread_stop(caller, decode!(args, e, api::ThreadStopArgs))
                .await
        }
        "thread.report_result" => {
            host.report_result(caller, decode!(args, e, api::ReportResultArgs))
                .await
        }
        "user.send" => {
            host.user_send(caller, decode!(args, e, api::UserSendArgs))
                .await
        }
        "request.ask" => {
            let a = decode!(args, e, api::RequestAskArgs);
            if a.kind == api::AskKind::Decision && a.options.is_empty() {
                return invalid(e, "decision requires options".into());
            }
            if let Err(message) = crate::bot::asks::check(&a) {
                return invalid(e, message);
            }
            host.request_ask(caller, a).await
        }
        "decision.list" => {
            host.decision_list(
                caller,
                decode!(args, e, crate::bot::decisions::DecisionListArgs),
            )
            .await
        }
        "decision.read" => {
            host.decision_read(
                caller,
                decode!(args, e, crate::bot::decisions::DecisionReadArgs),
            )
            .await
        }
        "decision.answer" => {
            host.decision_answer(
                caller,
                decode!(args, e, goat2_contracts::DecisionAnswerInput),
            )
            .await
        }
        "decision.escalate" => {
            host.decision_escalate(
                caller,
                decode!(args, e, goat2_contracts::DecisionEscalateInput),
            )
            .await
        }
        "surface.describe" => describe_with_proposals(
            &args,
            caller,
            screen_capable,
            code_mode_exposed,
            describe::Switches::of(host),
        ),
        "html.list" => {
            host.html_list(caller, decode!(args, e, api::HtmlListArgs))
                .await
        }
        "html.render" => {
            host.html_render(caller, decode!(args, e, api::HtmlRenderArgs))
                .await
        }
        "bot.notes_read" => {
            host.bot_notes_read(caller, decode!(args, e, api::BotNotesReadArgs))
                .await
        }
        "bot.wait_until" => {
            host.bot_wait_until(caller, decode!(args, e, api::BotWaitUntilArgs))
                .await
        }
        "bot.list_waits" => {
            host.bot_list_waits(caller, decode!(args, e, api::BotListWaitsArgs))
                .await
        }
        "bot.cancel_wait" => {
            host.bot_cancel_wait(caller, decode!(args, e, api::BotCancelWaitArgs))
                .await
        }
        "bot.propose" => {
            host.bot_propose(caller, decode!(args, e, api::BotProposeArgs))
                .await
        }
        "bot.proposals" => {
            host.bot_proposals(caller, decode!(args, e, api::BotProposalsArgs))
                .await
        }
        "bot.notes_change" => {
            host.bot_notes_change(caller, decode!(args, e, api::BotNotesChangeArgs))
                .await
        }
        "handoff.create" => {
            host.handoff_create(
                caller,
                decode!(args, e, goat2_contracts::RequestSecretInput),
            )
            .await
        }
        "handoff.withdraw" => {
            host.handoff_withdraw(caller, decode!(args, e, api::HandoffWithdrawArgs))
                .await
        }
        "queued_run.start" => {
            host.queued_run_start(caller, decode!(args, e, api::QueuedRunStartArgs))
                .await
        }
        "host.status" => {
            host.mcp_host_status(caller, decode!(args, e, api::HostStatusArgs))
                .await
        }
        "host.diagnostics" => {
            host.mcp_host_diagnostics(caller, decode!(args, e, api::HostDiagnosticsArgs))
                .await
        }
        "environment.settings_read" => {
            host.environment_settings_read(
                caller,
                decode!(args, e, api::EnvironmentSettingsReadArgs),
            )
            .await
        }
        "environment.settings_update" => {
            host.environment_settings_update(
                caller,
                decode!(args, e, api::EnvironmentSettingsUpdateArgs),
            )
            .await
        }
        "environment.usage" => {
            host.environment_usage(caller, decode!(args, e, api::EnvironmentUsageArgs))
                .await
        }
        "provider.set_enabled" => {
            host.provider_set_enabled(caller, decode!(args, e, api::ProviderSetEnabledArgs))
                .await
        }
        "provider.update" => {
            host.provider_update(caller, decode!(args, e, api::ProviderUpdateArgs))
                .await
        }
        "provider.set_default" => {
            host.provider_set_default(caller, decode!(args, e, api::ProviderSetDefaultArgs))
                .await
        }
        "provider.check" => {
            host.provider_check(caller, decode!(args, e, api::ProviderCheckArgs))
                .await
        }
        "machine.status" => {
            host.machine_status(caller, decode!(args, e, api::MachineStatusArgs))
                .await
        }
        "machine.connect" => {
            host.machine_connect(caller, decode!(args, e, api::MachineConnectArgs))
                .await
        }
        "machine.trust" => {
            host.machine_trust(caller, decode!(args, e, api::MachineTrustArgs))
                .await
        }
        "machine.forget" => {
            host.machine_forget(caller, decode!(args, e, api::MachineForgetArgs))
                .await
        }
        "machine.cordon" => {
            host.machine_cordon(caller, decode!(args, e, api::MachineCordonArgs))
                .await
        }
        "machine.uncordon" => {
            host.machine_uncordon(caller, decode!(args, e, api::MachineUncordonArgs))
                .await
        }
        "machine.drain" => {
            host.machine_drain(caller, decode!(args, e, api::MachineDrainArgs))
                .await
        }
        "machine.complete_drain" => {
            host.machine_complete_drain(caller, decode!(args, e, api::MachineCompleteDrainArgs))
                .await
        }
        "machine.placement" => {
            host.machine_placement(caller, decode!(args, e, api::MachinePlacementArgs))
                .await
        }
        "appearance.theme_read" => {
            host.appearance_theme_read(caller, decode!(args, e, api::AppearanceThemeReadArgs))
                .await
        }
        "appearance.theme_set" => {
            host.appearance_theme_set(
                caller,
                decode!(args, e, goat2_contracts::AppearanceThemeSetInput),
            )
            .await
        }
        "machine.color_set" => {
            host.machine_color_set(
                caller,
                decode!(args, e, goat2_contracts::MachineColorSetInput),
            )
            .await
        }
        _ if part5_ops::is_part5_path(path) => {
            part5_ops::dispatch(service, caller, path, args, e).await
        }
        _ if artifacts::handles(path) => artifacts::dispatch(service, caller, path, args).await,
        _ => {
            if control_extended::handles(path) {
                control_extended::dispatch(service, caller, path, args, e)
                    .await
                    .unwrap_or_else(|| {
                        SurfaceResult::err(
                            ErrorCode::InvalidRequest,
                            "unknown_path",
                            "Unknown path",
                            false,
                        )
                    })
            } else if let Some(result) =
                extra_dispatch::dispatch(service, caller, path, args, e).await
            {
                result
            } else {
                SurfaceResult::err(
                    ErrorCode::InvalidRequest,
                    "unknown_path",
                    "Unknown path",
                    false,
                )
            }
        }
    }
}
impl Service {
    /// The keyed-outcome store for one keyed call: the host's (reopened by the host if it
    /// was unavailable), else this router's own.
    fn keys(&self) -> Keys {
        match self.host.keys() {
            Some(handle) => handle.0,
            None => self.own_keys.clone(),
        }
    }

    #[cfg(any(test, feature = "test-support"))]
    pub fn for_test(host: Arc<dyn McpHost>) -> Self {
        Self {
            own_keys: match host.keys() {
                Some(_) => Keys::Memory,
                None => keys::open_handle(host.data_dir()).0,
            },
            operations: operations::OperationRegistry::new(host.data_dir()),
            history_reads: Arc::new(tokio::sync::Semaphore::new(HISTORY_READ_CONCURRENCY_LIMIT)),
            listen_sessions: Arc::new(ListenSessionTracker::default()),
            host,
            reservations: Arc::new(Mutex::new(HashMap::new())),
            #[cfg(test)]
            producer_entry: None,
        }
    }

    #[allow(clippy::too_many_arguments)]
    async fn execute(
        &self,
        breaker: &circuit_breaker::McpCircuitBreaker,
        caller: api::Caller,
        screen_capable: bool,
        code_mode_exposed: bool,
        path: &str,
        args: Value,
        e: &'static Value,
        settled: Option<Arc<tokio::sync::Notify>>,
    ) -> (SurfaceResult, Option<watch::Receiver<operations::Snapshot>>) {
        if let Some(kind) = e.get("operation") {
            if !matches!(self.keys(), Keys::Durable(_)) {
                return (storage_failed(), None);
            }
            let Ok(kind) = serde_json::from_value::<operations::Kind>(kind.clone()) else {
                return (
                    SurfaceResult::err(
                        ErrorCode::Internal,
                        "invalid_operation_kind",
                        "Invalid operation kind",
                        false,
                    ),
                    None,
                );
            };
            let permit = if let Some(key) = circuit_key_for_call(path, &args) {
                match breaker.acquire(key) {
                    Ok(permit) => Some(permit),
                    Err(open_err) => return (circuit_open_result(open_err), None),
                }
            } else {
                None
            };
            let svc = self.clone();
            let path = path.to_owned();
            let principal = caller.thread_id.to_string();
            let scoped = scope_spawned_caller_context(async move {
                let result = dispatch(
                    &svc,
                    &caller,
                    screen_capable,
                    code_mode_exposed,
                    &path,
                    args,
                    e,
                )
                .await;
                if let Some(permit) = permit {
                    settle_circuit_permit(permit, &result);
                }
                result
            });
            return self
                .operations
                .start(kind, &principal, self.host.clone(), settled, scoped)
                .await;
        }
        let result = run_guarded_call(breaker, path, &args, || {
            dispatch(
                self,
                &caller,
                screen_capable,
                code_mode_exposed,
                path,
                args.clone(),
                e,
            )
        })
        .await;
        (result, None)
    }
    pub async fn call(
        &self,
        breaker: &circuit_breaker::McpCircuitBreaker,
        grant: McpGrant,
        path: &str,
        args: Value,
    ) -> SurfaceResult {
        let outside_client = grant.client.clone();
        let mut result = crate::auth::ACTIVE_OUTSIDE_CLIENT
            .scope(outside_client, self.call_inner(breaker, grant, path, args))
            .await;
        redact_surface_result_client_tokens(&mut result);
        remote_mcp_policy::redact_surface_result_remote_tokens(&mut result);
        result
    }
    async fn call_inner(
        &self,
        breaker: &circuit_breaker::McpCircuitBreaker,
        grant: McpGrant,
        path: &str,
        args: Value,
    ) -> SurfaceResult {
        #[cfg(test)]
        let selected = self
            .producer_entry
            .filter(|e| e["path"] == path || e["name"] == path)
            .or_else(|| entry(path));
        #[cfg(not(test))]
        let selected = entry(path);
        let Some(e) = selected else {
            return SurfaceResult::err(
                ErrorCode::NotFound,
                "unknown_path",
                goat2_host_mcp_catalog::unknown_path_message(path),
                false,
            );
        };
        let path = e["path"].as_str().unwrap_or("");
        let resolved_caller = if let Some(remote) = crate::auth::active_remote_mcp() {
            let caller = match self.host.caller(&grant).await {
                Ok(c) => c,
                Err(err) => return err.into(),
            };
            if let Err(err) = check_remote_external_mcp_policy(&remote, path, e, Some(&args)) {
                return err.into();
            }
            Some(caller)
        } else if let Some(client) = grant.client.as_ref() {
            let caller = match self.host.caller(&grant).await {
                Ok(c) => c,
                Err(err) => return err.into(),
            };
            if let Err(err) = check_outside_client_policy(client, path, e, Some(&args)) {
                return err.into();
            }
            Some(caller)
        } else {
            None
        };
        if code_run::current_active_code_cell().is_some()
            && (path.ends_with(".wait")
                || (matches!(path, "task.create" | "thread.start")
                    && args
                        .get("mode")
                        .and_then(Value::as_str)
                        .is_some_and(|m| m.trim().eq_ignore_ascii_case("wait"))))
        {
            return SurfaceResult::err(
                ErrorCode::InvalidRequest,
                "wait_forbidden",
                "Blocking waits are forbidden inside a code cell.",
                false,
            );
        }
        if path == "screen.run" && !grant.screen_capable {
            if let Err(error) = self.host.caller(&grant).await {
                return error.into();
            }
            return SurfaceResult::err(
                ErrorCode::Unavailable,
                "screen_engine_not_ready",
                "This engine cannot run screen cells yet.",
                false,
            );
        }
        // Decode before reserving: invalid calls must never hold a key.
        let valid = match path {
            "screen.run" => {
                serde_json::from_value::<goat2_contracts::ScreenRunRequest>(args.clone())
                    .map(|_| ())
            }
            "code.run" => {
                serde_json::from_value::<goat2_contracts::CodeRunRequest>(args.clone()).map(|_| ())
            }
            "thread.start" => {
                serde_json::from_value::<api::ThreadStartMcpInput>(args.clone()).map(|_| ())
            }
            "thread.launch" => {
                serde_json::from_value::<api::ThreadLaunchArgs>(args.clone()).map(|_| ())
            }
            "task.create" => {
                serde_json::from_value::<api::TaskCreateArgs>(args.clone()).map(|_| ())
            }
            "thread.status" => {
                serde_json::from_value::<api::ThreadStatusArgs>(args.clone()).map(|_| ())
            }
            "origin.report" => {
                serde_json::from_value::<api::OriginReportArgs>(args.clone()).map(|_| ())
            }
            "artifact.pull" => {
                serde_json::from_value::<api::ArtifactPullArgs>(args.clone()).map(|_| ())
            }
            "artifact.push" => {
                serde_json::from_value::<api::ArtifactPushArgs>(args.clone()).map(|_| ())
            }
            "thread.fork" => {
                serde_json::from_value::<api::ThreadForkArgs>(args.clone()).map(|_| ())
            }
            "thread.merge_back" => {
                serde_json::from_value::<api::ThreadMergeBackArgs>(args.clone()).map(|_| ())
            }
            "thread.organize" => {
                serde_json::from_value::<goat2_contracts::ThreadOrganizeInput>(args.clone())
                    .map(|_| ())
            }
            "thread.resend" => {
                serde_json::from_value::<api::ThreadResendArgs>(args.clone()).map(|_| ())
            }
            "thread.send" => {
                serde_json::from_value::<api::ThreadSendArgs>(args.clone()).map(|_| ())
            }
            "thread.send_attachments" => {
                serde_json::from_value::<api::ThreadSendAttachmentsArgs>(args.clone()).map(|_| ())
            }
            "attachment.prepare_upload" => {
                serde_json::from_value::<api::AttachmentPrepareUploadArgs>(args.clone()).map(|_| ())
            }
            "attachment.pending_list" => {
                serde_json::from_value::<api::AttachmentPendingListArgs>(args.clone()).map(|_| ())
            }
            "attachment.discard" => {
                serde_json::from_value::<api::AttachmentDiscardArgs>(args.clone()).map(|_| ())
            }
            "workspace.list" => {
                serde_json::from_value::<api::WorkspaceListArgs>(args.clone()).map(|_| ())
            }
            "workspace.search" => {
                serde_json::from_value::<api::WorkspaceSearchArgs>(args.clone()).map(|_| ())
            }
            "workspace.write" => {
                serde_json::from_value::<api::WorkspaceWriteArgs>(args.clone()).map(|_| ())
            }
            "workspace.read" => {
                serde_json::from_value::<api::WorkspaceReadArgs>(args.clone()).map(|_| ())
            }
            "worktree.list" => {
                serde_json::from_value::<api::WorktreeListArgs>(args.clone()).map(|_| ())
            }
            "worktree.inventory" => {
                serde_json::from_value::<api::WorktreeInventoryArgs>(args.clone()).map(|_| ())
            }
            "worktree.remove" => {
                serde_json::from_value::<api::WorktreeRemoveArgs>(args.clone()).map(|_| ())
            }
            "worktree.cleanup" => {
                serde_json::from_value::<api::WorktreeCleanupArgs>(args.clone()).map(|_| ())
            }
            // GOAT 2 reads projects on this machine only until Part 4 opens host routing.
            "project.list" | "project.read" | "project.create" | "project.update"
                if args.get("host").is_some() =>
            {
                return invalid(
                    e,
                    "host is not supported: projects are read on this machine".into(),
                );
            }
            "project.list" => {
                serde_json::from_value::<api::ProjectListArgs>(args.clone()).map(|_| ())
            }
            "provider.list" => {
                serde_json::from_value::<api::ProviderListArgs>(args.clone()).map(|_| ())
            }
            "provider.diagnose" => {
                serde_json::from_value::<api::ProviderDiagnoseArgs>(args.clone()).map(|_| ())
            }
            "provider.addable_list" => {
                serde_json::from_value::<api::ProviderAddableListArgs>(args.clone()).map(|_| ())
            }
            "terminal.list" => {
                serde_json::from_value::<api::TerminalListArgs>(args.clone()).map(|_| ())
            }
            "terminal.read" => {
                serde_json::from_value::<api::TerminalReadArgs>(args.clone()).map(|_| ())
            }
            "terminal.open" => {
                serde_json::from_value::<api::TerminalOpenArgs>(args.clone()).map(|_| ())
            }
            "terminal.write" => {
                serde_json::from_value::<api::TerminalWriteArgs>(args.clone()).map(|_| ())
            }
            "terminal.clear" | "terminal.restart" | "terminal.close" => {
                serde_json::from_value::<api::TerminalHandleKeyedArgs>(args.clone()).map(|_| ())
            }
            "device.list" => {
                serde_json::from_value::<device_dispatch::DeviceListArgs>(args.clone()).map(|_| ())
            }
            "device.open" => {
                serde_json::from_value::<device_dispatch::DeviceOpenArgs>(args.clone()).map(|_| ())
            }
            "device.screenshot" => {
                serde_json::from_value::<device_dispatch::DeviceScreenshotArgs>(args.clone())
                    .map(|_| ())
            }
            "device.close" => {
                serde_json::from_value::<device_dispatch::DeviceCloseArgs>(args.clone()).map(|_| ())
            }
            "project.read" => {
                serde_json::from_value::<goat2_contracts::ProjectReadInput>(args.clone())
                    .map(|_| ())
            }
            "project.create" => {
                serde_json::from_value::<api::ProjectCreateArgs>(args.clone()).map(|_| ())
            }
            "project.update" => {
                serde_json::from_value::<api::ProjectUpdateArgs>(args.clone()).map(|_| ())
            }
            "thread.read" => {
                serde_json::from_value::<api::ThreadReadArgs>(args.clone()).map(|_| ())
            }
            "thread.turn_diff" => {
                serde_json::from_value::<api::ThreadTurnDiffArgs>(args.clone()).map(|_| ())
            }
            "thread.list" => {
                serde_json::from_value::<api::ThreadListArgs>(args.clone()).map(|_| ())
            }
            "thread.wait" => {
                serde_json::from_value::<api::ThreadWaitArgs>(args.clone()).map(|_| ())
            }
            "thread.replies_inbox" => {
                serde_json::from_value::<api::ThreadRepliesInboxArgs>(args.clone()).map(|_| ())
            }
            "mailbox.register" => {
                serde_json::from_value::<api::MailboxRegisterArgs>(args.clone()).map(|_| ())
            }
            "mailbox.send" => {
                serde_json::from_value::<api::MailboxSendArgs>(args.clone()).map(|_| ())
            }
            "mailbox.read" => {
                serde_json::from_value::<api::MailboxReadArgs>(args.clone()).map(|_| ())
            }
            "mailbox.wait" => {
                serde_json::from_value::<api::MailboxWaitArgs>(args.clone()).map(|_| ())
            }
            "mailbox.close" => {
                serde_json::from_value::<api::MailboxCloseArgs>(args.clone()).map(|_| ())
            }
            "thread.stop" => {
                serde_json::from_value::<api::ThreadStopArgs>(args.clone()).map(|_| ())
            }
            "thread.interrupt" => {
                serde_json::from_value::<api::ThreadInterruptArgs>(args.clone()).map(|_| ())
            }
            "thread.report_result" => {
                serde_json::from_value::<api::ReportResultArgs>(args.clone()).map(|_| ())
            }
            "user.send" => serde_json::from_value::<api::UserSendArgs>(args.clone()).map(|_| ()),
            "request.ask" => {
                serde_json::from_value::<api::RequestAskArgs>(args.clone()).map(|_| ())
            }
            "html.render" => {
                serde_json::from_value::<api::HtmlRenderArgs>(args.clone()).map(|_| ())
            }
            "handoff.create" => {
                serde_json::from_value::<goat2_contracts::RequestSecretInput>(args.clone())
                    .map(|_| ())
            }
            "handoff.withdraw" => {
                serde_json::from_value::<api::HandoffWithdrawArgs>(args.clone()).map(|_| ())
            }
            "operation.read" => {
                serde_json::from_value::<operations::ReadArgs>(args.clone()).map(|_| ())
            }
            "operation.wait" => {
                serde_json::from_value::<operations::WaitArgs>(args.clone()).map(|_| ())
            }
            "operation.cancel" => {
                serde_json::from_value::<operations::CancelArgs>(args.clone()).map(|_| ())
            }
            "queued_run.start" => {
                serde_json::from_value::<api::QueuedRunStartArgs>(args.clone()).map(|_| ())
            }
            "host.status" => {
                serde_json::from_value::<api::HostStatusArgs>(args.clone()).map(|_| ())
            }
            "environment.settings_read" => {
                serde_json::from_value::<api::EnvironmentSettingsReadArgs>(args.clone()).map(|_| ())
            }
            "environment.settings_update" => {
                serde_json::from_value::<api::EnvironmentSettingsUpdateArgs>(args.clone())
                    .map(|_| ())
            }
            "environment.usage" => {
                serde_json::from_value::<api::EnvironmentUsageArgs>(args.clone()).map(|_| ())
            }
            "provider.set_enabled" => {
                serde_json::from_value::<api::ProviderSetEnabledArgs>(args.clone()).map(|_| ())
            }
            "provider.update" => {
                serde_json::from_value::<api::ProviderUpdateArgs>(args.clone()).map(|_| ())
            }
            "provider.set_default" => {
                serde_json::from_value::<api::ProviderSetDefaultArgs>(args.clone()).map(|_| ())
            }
            "provider.check" => {
                serde_json::from_value::<api::ProviderCheckArgs>(args.clone()).map(|_| ())
            }
            "machine.status" => {
                serde_json::from_value::<api::MachineStatusArgs>(args.clone()).map(|_| ())
            }
            "machine.connect" => {
                serde_json::from_value::<api::MachineConnectArgs>(args.clone()).map(|_| ())
            }
            "machine.trust" => {
                serde_json::from_value::<api::MachineTrustArgs>(args.clone()).map(|_| ())
            }
            "machine.forget" => {
                serde_json::from_value::<api::MachineForgetArgs>(args.clone()).map(|_| ())
            }
            "machine.cordon" => {
                serde_json::from_value::<api::MachineCordonArgs>(args.clone()).map(|_| ())
            }
            "machine.uncordon" => {
                serde_json::from_value::<api::MachineUncordonArgs>(args.clone()).map(|_| ())
            }
            "machine.drain" => {
                serde_json::from_value::<api::MachineDrainArgs>(args.clone()).map(|_| ())
            }
            "machine.complete_drain" => {
                serde_json::from_value::<api::MachineCompleteDrainArgs>(args.clone()).map(|_| ())
            }
            "machine.placement" => {
                serde_json::from_value::<api::MachinePlacementArgs>(args.clone()).map(|_| ())
            }
            "schedule.create" => {
                serde_json::from_value::<schedule::ScheduleCreateArgs>(args.clone()).map(|_| ())
            }
            "schedule.list" => {
                serde_json::from_value::<schedule::ScheduleListArgs>(args.clone()).map(|_| ())
            }
            "schedule.update" => {
                serde_json::from_value::<schedule::ScheduleUpdateArgs>(args.clone()).map(|_| ())
            }
            "schedule.delete" => {
                serde_json::from_value::<schedule::ScheduleDeleteArgs>(args.clone()).map(|_| ())
            }
            "schedule.run" => {
                serde_json::from_value::<schedule::ScheduleRunArgs>(args.clone()).map(|_| ())
            }
            "schedule.delivery_list" => {
                serde_json::from_value::<schedule::ScheduleDeliveryListArgs>(args.clone())
                    .map(|_| ())
            }
            "scheduler.status" => {
                serde_json::from_value::<schedule::SchedulerStatusArgs>(args.clone()).map(|_| ())
            }
            "appearance.theme_read" => {
                serde_json::from_value::<api::AppearanceThemeReadArgs>(args.clone()).map(|_| ())
            }
            "appearance.theme_set" => {
                serde_json::from_value::<goat2_contracts::AppearanceThemeSetInput>(args.clone())
                    .map(|_| ())
            }
            "machine.color_set" => {
                serde_json::from_value::<goat2_contracts::MachineColorSetInput>(args.clone())
                    .map(|_| ())
            }
            _ if part5_ops::is_part5_path(path) => {
                if let Err(message) = part5_ops::validate(path, &args) {
                    return invalid_args(e, &args, message);
                }
                Ok(())
            }
            _ if artifacts::handles(path) => {
                if let Some(Err(message)) = artifacts::validate(path, &args) {
                    return invalid_args(e, &args, message);
                }
                Ok(())
            }
            _ => control_extended::validate(path, &args)
                .or_else(|| extra_dispatch::validate(path, &args))
                .unwrap_or(Ok(())),
        };
        if let Err(err) = valid {
            let message = if path == "screen.run" {
                "invalid screen run arguments".into()
            } else if path == "code.run" {
                "invalid code run arguments".into()
            } else {
                api::with_model_shape_hint(path, &args, err.to_string())
            };
            return invalid_args(e, &args, message);
        }
        if path == "provider.diagnose"
            && ["instanceId", "driver", "cwd", "host"].iter().any(|key| {
                args.get(*key)
                    .is_some_and(|v| v.as_str().is_none_or(|s| s.trim().is_empty()))
            })
        {
            return invalid(e, "Invalid provider diagnosis selector".into());
        }
        if path == "provider.diagnose" {
            for key in ["instanceId", "driver"] {
                if args
                    .get(key)
                    .and_then(Value::as_str)
                    .is_some_and(|v| !crate::providers::valid_instance_id(v))
                {
                    return invalid(e, "Invalid provider selector".into());
                }
            }
            if args
                .get("host")
                .and_then(Value::as_str)
                .is_some_and(|host| {
                    host.len() > 64
                        || !host
                            .as_bytes()
                            .first()
                            .is_some_and(u8::is_ascii_alphanumeric)
                        || !host
                            .bytes()
                            .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'.' | b'_' | b'-'))
                })
            {
                return invalid(e, "Invalid host alias".into());
            }
        }
        if path == "provider.list"
            && args.get("search").is_some_and(|search| {
                search.as_str().is_none_or(|s| {
                    let trimmed = s.trim();
                    trimmed.is_empty() || trimmed.encode_utf16().count() > 200
                })
            })
        {
            return invalid(e, "Invalid provider search".into());
        }
        if path == "workspace.search" {
            let a: api::WorkspaceSearchArgs =
                serde_json::from_value(args.clone()).expect("decoded");
            if !a.valid() {
                return invalid(e, "Invalid workspace search".into());
            }
        }
        if path == "workspace.write" {
            let a: api::WorkspaceWriteArgs = serde_json::from_value(args.clone()).expect("decoded");
            if !a.valid()
                || a.client_request_id.is_empty()
                || a.contents.len() > 32768
                || a.path.len() > 4096
                || a.path.trim().is_empty()
                || !workspace_path::valid_agent_relative_path(&a.path, false)
            {
                return invalid(e, "Invalid workspace write".into());
            }
        }
        if path == "workspace.read" {
            let a: api::WorkspaceReadArgs = serde_json::from_value(args.clone()).expect("decoded");
            if a.path.len() > 4096
                || a.path.trim().is_empty()
                || !workspace_path::valid_agent_relative_path(&a.path, false)
                || a.max_bytes.is_some_and(|n| !(1..=32768).contains(&n))
                || a.offset.is_some_and(|n| n > 9_007_199_254_740_991)
            {
                return invalid(e, "Invalid workspace path or page range".into());
            }
        }
        if path == "workspace.list" {
            let a: api::WorkspaceListArgs = serde_json::from_value(args.clone()).expect("decoded");
            if a.path.as_ref().is_some_and(|p| {
                p.len() > 4096 || !workspace_path::valid_agent_relative_path(p, true)
            }) || a.limit.is_some_and(|n| !(1..=200).contains(&n))
                || a.cursor.as_ref().is_some_and(|c| c.len() > 8192)
            {
                return invalid(e, "Invalid workspace path or page range".into());
            }
        }
        // v1's Schema length and integer checks, before any key is reserved.
        if path == "html.render"
            && let Err(message) = serde_json::from_value::<api::HtmlRenderArgs>(args.clone())
                .map_err(|err| err.to_string())
                .and_then(|a| a.check())
        {
            return invalid(e, message);
        }
        if path.starts_with("operation.") {
            if !args
                .get("operationId")
                .and_then(Value::as_str)
                .is_some_and(operations::valid_id)
            {
                return invalid(e, "operationId must contain 1..=4096 bytes".into());
            }
            if path == "operation.wait"
                && args.get("timeoutMs").is_some_and(|timeout| {
                    timeout.as_u64().is_none_or(|n| !(1..=300_000).contains(&n))
                })
            {
                return invalid(e, "timeoutMs must be between 1 and 300000".into());
            }
            if path == "operation.cancel"
                && args
                    .get("clientRequestId")
                    .and_then(Value::as_str)
                    .is_none_or(str::is_empty)
            {
                return invalid(e, "clientRequestId is required".into());
            }
        }
        if (path == "thread.organize"
            || path == "thread.resend"
            || path == "project.create"
            || path == "project.update")
            && args
                .get("clientRequestId")
                .and_then(Value::as_str)
                .is_none_or(str::is_empty)
        {
            return invalid(e, "clientRequestId is required".into());
        }
        // v1 TrimmedNonEmptyString ids (assets.ts:139,149; chatAttachment.ts ChatAttachmentId) and
        // v1's send limits (tools.ts:80-86: message at most 120000, 1..=8 attachments), before any
        // key is reserved or the caller is resolved.
        if matches!(
            path,
            "attachment.prepare_upload" | "attachment.discard" | "thread.send_attachments"
        ) {
            let valid_id = |v: &Value| {
                v.as_str()
                    .is_some_and(|s| !s.trim().is_empty() && s.encode_utf16().count() <= 256)
            };
            if path != "attachment.discard" && !args.get("clientRequestId").is_some_and(valid_id) {
                return invalid(e, "clientRequestId is required".into());
            }
            if path == "attachment.discard" && !args.get("attachmentId").is_some_and(valid_id) {
                return invalid(e, "attachmentId must be 1 to 256 characters".into());
            }
            if path == "thread.send_attachments" {
                let a: api::ThreadSendAttachmentsArgs =
                    serde_json::from_value(args.clone()).expect("decoded");
                let text =
                    |s: &str, max: usize| !s.trim().is_empty() && s.encode_utf16().count() <= max;
                if a.thread_id.as_ref().is_some_and(|t| !text(t.as_str(), 256))
                    || a.message
                        .as_ref()
                        .is_some_and(|m| m.encode_utf16().count() > 120_000)
                    || !(1..=8).contains(&a.attachments.len())
                    || a.attachments.iter().any(|x| {
                        !text(&x.id, 256) || !text(&x.name, 255) || !text(&x.mime_type, 100)
                    })
                {
                    return invalid(e, "invalid attachment send arguments".into());
                }
            }
        }
        if matches!(path, "thread.fork" | "thread.merge_back") {
            let valid_id = |name: &str| {
                args.get(name).is_none_or(|v| {
                    v.as_str()
                        .is_some_and(|id| !id.trim().is_empty() && id.encode_utf16().count() <= 256)
                })
            };
            if ![
                "threadId",
                "sourceThreadId",
                "targetThreadId",
                "runId",
                "clientRequestId",
            ]
            .into_iter()
            .all(valid_id)
                || args
                    .get("title")
                    // v1 TrimmedNonEmptyString (toolkits/thread/tools.ts:187): a blank title is refused.
                    .is_some_and(|v| {
                        v.as_str().is_none_or(|title| {
                            title.trim().is_empty() || title.chars().count() > 200
                        })
                    })
                || args.get("workspace").is_some_and(Value::is_null)
            {
                return invalid(e, "invalid fork or merge arguments".into());
            }
        }
        if path == "worktree.remove" {
            let decoded: api::WorktreeRemoveArgs =
                serde_json::from_value(args.clone()).expect("decoded");
            if decoded.client_request_id.trim().is_empty()
                || decoded.path.is_some() == decoded.thread_id.is_some()
                || decoded
                    .path
                    .as_ref()
                    .is_some_and(|v| v.trim().is_empty() || !std::path::Path::new(v).is_absolute())
                || decoded
                    .thread_id
                    .as_ref()
                    .is_some_and(|v| v.trim().is_empty())
            {
                return invalid(e, "provide a key and exactly one target".into());
            }
        }
        if path == "worktree.cleanup" {
            let decoded: api::WorktreeCleanupArgs =
                serde_json::from_value(args.clone()).expect("decoded");
            if decoded.client_request_id.trim().is_empty() {
                return invalid(e, "clientRequestId is required".into());
            }
        }
        if path == "worktree.list"
            && args
                .get("limit")
                .and_then(Value::as_u64)
                .is_some_and(|n| !(1..=200).contains(&n))
        {
            return invalid(e, "limit must be between 1 and 200".into());
        }
        if matches!(path, "worktree.inventory" | "worktree.cleanup")
            && args.get("repo").is_some_and(|value| {
                value
                    .as_str()
                    .is_none_or(|p| p.trim().is_empty() || !std::path::Path::new(p).is_absolute())
            })
        {
            return invalid(e, "repo must be an absolute path".into());
        }
        if matches!(
            path,
            "terminal.read"
                | "terminal.open"
                | "terminal.write"
                | "terminal.clear"
                | "terminal.restart"
                | "terminal.close"
        ) {
            let valid_handle = |s: &str| !s.is_empty() && s.len() <= 16_384;
            if matches!(
                path,
                "terminal.read"
                    | "terminal.write"
                    | "terminal.clear"
                    | "terminal.restart"
                    | "terminal.close"
            ) && args
                .get("handle")
                .and_then(Value::as_str)
                .is_none_or(|h| !valid_handle(h))
            {
                return invalid(e, "handle must be 1 to 16384 bytes".into());
            }
            if path == "terminal.read" {
                if args
                    .get("cursor")
                    .is_some_and(|v| v.as_str().is_none_or(|c| !valid_handle(c)))
                {
                    return invalid(e, "cursor must be 1 to 16384 bytes".into());
                }
                if args
                    .get("maxBytes")
                    .is_some_and(|v| v.as_u64().is_none_or(|n| !(1..=32_768).contains(&n)))
                {
                    return invalid(e, "maxBytes must be an integer between 1 and 32768".into());
                }
            }
            if matches!(
                path,
                "terminal.open"
                    | "terminal.write"
                    | "terminal.clear"
                    | "terminal.restart"
                    | "terminal.close"
            ) && args
                .get("clientRequestId")
                .and_then(Value::as_str)
                .is_none_or(|id| id.trim().is_empty() || id.encode_utf16().count() > 256)
            {
                return invalid(e, "clientRequestId is required".into());
            }
            if path == "terminal.write"
                && args
                    .get("data")
                    .and_then(Value::as_str)
                    .is_none_or(|d| d.is_empty() || d.len() > 16_384)
            {
                return invalid(e, "data must be between 1 byte and 16 KiB".into());
            }
        }
        // Validate control-plane arguments before resolving the caller, authorizing, or
        // reserving a key so disallowed settings never trigger approval popups or burn keys.
        let valid_control_key =
            |id: &str| !id.trim().is_empty() && id.encode_utf16().count() <= 256;
        if matches!(
            path,
            "remote_update.pre_stage"
                | "remote_update.apply_staged_restart"
                | "remote_update.rollback"
                | "ssh.host_prepare"
                | "ssh.host_add"
                | "ssh.host_forget"
        ) && args
            .get("clientRequestId")
            .and_then(Value::as_str)
            .is_none_or(|id| !valid_control_key(id))
        {
            return invalid(e, "clientRequestId is required".into());
        }
        if matches!(
            path,
            "environment.settings_read"
                | "environment.settings_update"
                | "provider.list"
                | "provider.diagnose"
                | "provider.addable_list"
                | "provider.set_enabled"
                | "provider.update"
                | "provider.set_default"
                | "provider.check"
        ) && let Some(host_val) = args.get("host")
            && host_val.as_str().is_none_or(|h| {
                let t = h.trim();
                t.is_empty() || t.encode_utf16().count() > 256 || t.chars().any(char::is_control)
            })
        {
            return invalid(
                e,
                "host must be a non-empty machine identifier (1 to 256 characters)".into(),
            );
        }
        match path {
            "environment.settings_read" => {
                let decoded: api::EnvironmentSettingsReadArgs =
                    serde_json::from_value(args.clone()).expect("decoded");
                if let Some(keys) = &decoded.keys
                    && let Err(err) = crate::control::settings::validate_read_keys(keys)
                {
                    return (*err).into();
                }
            }
            "environment.settings_update" => {
                let decoded: api::EnvironmentSettingsUpdateArgs =
                    serde_json::from_value(args.clone()).expect("decoded");
                if !valid_control_key(&decoded.client_request_id) {
                    return invalid(e, "clientRequestId is required".into());
                }
                if let Err(err) = crate::control::settings::validate_patch(&decoded.patch) {
                    return (*err).into();
                }
            }
            "provider.set_enabled" => {
                let decoded: api::ProviderSetEnabledArgs =
                    serde_json::from_value(args.clone()).expect("decoded");
                if !valid_control_key(&decoded.client_request_id) {
                    return invalid(e, "clientRequestId is required".into());
                }
                if !crate::control::provider::validate_instance_id(&decoded.instance_id) {
                    return invalid(e, "invalid instanceId".into());
                }
            }
            "provider.update" => {
                let decoded: api::ProviderUpdateArgs =
                    serde_json::from_value(args.clone()).expect("decoded");
                if !valid_control_key(&decoded.client_request_id) {
                    return invalid(e, "clientRequestId is required".into());
                }
                if !crate::control::provider::validate_instance_id(&decoded.instance_id) {
                    return invalid(e, "invalid instanceId".into());
                }
                if decoded.enabled.is_none() && decoded.code_mode.is_none() {
                    return invalid(
                        e,
                        "at least one of enabled or codeMode must be provided".into(),
                    );
                }
            }
            "provider.set_default" => {
                let decoded: api::ProviderSetDefaultArgs =
                    serde_json::from_value(args.clone()).expect("decoded");
                if !valid_control_key(&decoded.client_request_id) {
                    return invalid(e, "clientRequestId is required".into());
                }
                if !crate::control::provider::validate_instance_id(&decoded.instance_id) {
                    return invalid(e, "invalid instanceId".into());
                }
                if decoded
                    .model
                    .as_deref()
                    .is_some_and(|m| m.trim().is_empty())
                {
                    return invalid(e, "model must not be blank".into());
                }
            }
            "provider.check" => {
                let decoded: api::ProviderCheckArgs =
                    serde_json::from_value(args.clone()).expect("decoded");
                if !valid_control_key(&decoded.client_request_id) {
                    return invalid(e, "clientRequestId is required".into());
                }
                if decoded
                    .instance_id
                    .as_deref()
                    .is_some_and(|id| !crate::control::provider::validate_instance_id(id))
                {
                    return invalid(e, "invalid instanceId".into());
                }
            }
            "machine.status" => {
                let decoded: api::MachineStatusArgs =
                    serde_json::from_value(args.clone()).expect("decoded");
                if decoded
                    .node_id
                    .as_deref()
                    .is_some_and(|id| !crate::control::machine::validate_device_id(id))
                {
                    return invalid(e, "invalid nodeId".into());
                }
            }
            "machine.connect" => {
                let decoded: api::MachineConnectArgs =
                    serde_json::from_value(args.clone()).expect("decoded");
                if !valid_control_key(&decoded.client_request_id) {
                    return invalid(e, "clientRequestId is required".into());
                }
                if !crate::control::machine::validate_device_id(&decoded.node_id) {
                    return invalid(e, "invalid nodeId".into());
                }
                if decoded
                    .interest
                    .as_deref()
                    .is_some_and(|i| crate::control::machine::parse_interest(i).is_none())
                {
                    return invalid(e, "invalid interest".into());
                }
            }
            "machine.trust" => {
                let decoded: api::MachineTrustArgs =
                    serde_json::from_value(args.clone()).expect("decoded");
                if !valid_control_key(&decoded.client_request_id) {
                    return invalid(e, "clientRequestId is required".into());
                }
                if !crate::control::machine::validate_pen_node_id(&decoded.pen_node_id) {
                    return invalid(e, "invalid penNodeId".into());
                }
                if !crate::control::machine::validate_device_id(&decoded.device_id) {
                    return invalid(e, "invalid deviceId".into());
                }
            }
            "machine.forget" => {
                let decoded: api::MachineForgetArgs =
                    serde_json::from_value(args.clone()).expect("decoded");
                if !valid_control_key(&decoded.client_request_id) {
                    return invalid(e, "clientRequestId is required".into());
                }
                if !crate::control::machine::validate_device_id(&decoded.node_id) {
                    return invalid(e, "invalid nodeId".into());
                }
            }
            "machine.cordon" => {
                let decoded: api::MachineCordonArgs =
                    serde_json::from_value(args.clone()).expect("decoded");
                if !valid_control_key(&decoded.client_request_id) {
                    return invalid(e, "clientRequestId is required".into());
                }
                if !crate::control::machine::validate_device_id(&decoded.node_id) {
                    return invalid(e, "invalid nodeId".into());
                }
            }
            "machine.uncordon" => {
                let decoded: api::MachineUncordonArgs =
                    serde_json::from_value(args.clone()).expect("decoded");
                if !valid_control_key(&decoded.client_request_id) {
                    return invalid(e, "clientRequestId is required".into());
                }
                if !crate::control::machine::validate_device_id(&decoded.node_id) {
                    return invalid(e, "invalid nodeId".into());
                }
            }
            "machine.drain" => {
                let decoded: api::MachineDrainArgs =
                    serde_json::from_value(args.clone()).expect("decoded");
                if !valid_control_key(&decoded.client_request_id) {
                    return invalid(e, "clientRequestId is required".into());
                }
                if !crate::control::machine::validate_device_id(&decoded.node_id) {
                    return invalid(e, "invalid nodeId".into());
                }
            }
            "machine.complete_drain" => {
                let decoded: api::MachineCompleteDrainArgs =
                    serde_json::from_value(args.clone()).expect("decoded");
                if !valid_control_key(&decoded.client_request_id) {
                    return invalid(e, "clientRequestId is required".into());
                }
                if !crate::control::machine::validate_device_id(&decoded.node_id) {
                    return invalid(e, "invalid nodeId".into());
                }
            }
            "machine.placement" => {
                let decoded: api::MachinePlacementArgs =
                    serde_json::from_value(args.clone()).expect("decoded");
                for (field, val) in [
                    ("platform", decoded.platform.as_deref()),
                    (
                        "providerInstanceId",
                        decoded.provider_instance_id.as_deref(),
                    ),
                    ("driver", decoded.driver.as_deref()),
                ] {
                    if val.is_some_and(|s| s.trim().is_empty()) {
                        return invalid(e, format!("{field} must not be blank"));
                    }
                }
            }
            "schedule.create" => {
                let decoded: schedule::ScheduleCreateArgs =
                    serde_json::from_value(args.clone()).expect("decoded");
                if let Err(message) = schedule::validate_create(&decoded) {
                    return invalid(e, message);
                }
                if decoded.fresh_session == Some(true) {
                    return SurfaceResult::err(
                        ErrorCode::Unavailable,
                        "not_available",
                        "freshSession is not available yet; use bindToCurrentThread: false for a fresh thread per run",
                        false,
                    );
                }
                if decoded.schedule.kind == schedule::ScheduleTriggerKind::Webhook {
                    return SurfaceResult::err(
                        ErrorCode::Unavailable,
                        "not_available",
                        "webhook scheduled tasks are not available yet; use interval or fixed_time schedules",
                        false,
                    );
                }
            }
            "schedule.list" => {
                let decoded: schedule::ScheduleListArgs =
                    serde_json::from_value(args.clone()).expect("decoded");
                if let Err(message) = schedule::validate_list(&decoded) {
                    return invalid(e, message);
                }
            }
            "schedule.update" => {
                let decoded: schedule::ScheduleUpdateArgs =
                    serde_json::from_value(args.clone()).expect("decoded");
                if let Err(message) = schedule::validate_update(&decoded) {
                    return invalid(e, message);
                }
                if decoded.fresh_session == Some(true) {
                    return SurfaceResult::err(
                        ErrorCode::Unavailable,
                        "not_available",
                        "freshSession is not available yet; use bindToCurrentThread: false for a fresh thread per run",
                        false,
                    );
                }
                if decoded
                    .schedule
                    .as_ref()
                    .is_some_and(|s| s.kind == schedule::ScheduleTriggerKind::Webhook)
                {
                    return SurfaceResult::err(
                        ErrorCode::Unavailable,
                        "not_available",
                        "webhook scheduled tasks are not available yet; use interval or fixed_time schedules",
                        false,
                    );
                }
            }
            "schedule.delete" => {
                let decoded: schedule::ScheduleDeleteArgs =
                    serde_json::from_value(args.clone()).expect("decoded");
                if let Err(message) = schedule::validate_delete(&decoded) {
                    return invalid(e, message);
                }
            }
            "schedule.run" => {
                let decoded: schedule::ScheduleRunArgs =
                    serde_json::from_value(args.clone()).expect("decoded");
                if let Err(message) = schedule::validate_run(&decoded) {
                    return invalid(e, message);
                }
            }
            "schedule.delivery_list" => {
                let decoded: schedule::ScheduleDeliveryListArgs =
                    serde_json::from_value(args.clone()).expect("decoded");
                if let Err(message) = schedule::validate_delivery_list(&decoded) {
                    return invalid(e, message);
                }
            }
            "appearance.theme_set" => {
                let decoded: goat2_contracts::AppearanceThemeSetInput =
                    serde_json::from_value(args.clone()).expect("decoded");
                if !valid_control_key(&decoded.client_request_id) {
                    return invalid(e, "clientRequestId is required".into());
                }
            }
            "machine.color_set" => {
                let decoded: goat2_contracts::MachineColorSetInput =
                    serde_json::from_value(args.clone()).expect("decoded");
                if !valid_control_key(&decoded.client_request_id) {
                    return invalid(e, "clientRequestId is required".into());
                }
            }
            _ => {
                if let Some(err) = device_dispatch::prevalidate(path, &args, e) {
                    return err;
                }
                if let Some(err) = control_extended::prevalidate(path, &args, e) {
                    return err;
                }
            }
        }
        let caller = match resolved_caller {
            Some(c) => c,
            None => match self.host.caller(&grant).await {
                Ok(c) => c,
                Err(err) => return err.into(),
            },
        };
        // Two Plan detectors: the card-level one (`is_plan_mode`) also drives child Plan
        // inheritance, so the child-delegation paths (which refuse escalation with
        // `interaction_mode_escalation_denied`) pass only for it. Ask/report paths pass for
        // either; every other non-read path is fenced for either detector (the broader
        // host-authoritative `caller_in_plan_mode` -- unknown runtime mode, provider launch
        // args -- is not known to inheritance at all).
        let plan_card = self.host.is_plan_mode(&caller).await;
        if plan_card && !plan_mode_allows_path(path, e) {
            return crate::core::plan_mode_read_only_error(path);
        }
        let plan_delegation = plan_card
            && matches!(
                path,
                "thread.start" | "task.create" | "thread.launch" | "thread.fork"
            );
        if !plan_delegation
            && path != "code.run"
            && path != "surface.call"
            && !PLAN_MODE_ASK_REPORT_PATHS.contains(&path)
            && (e["effect"].as_str() != Some("read") || path == "html.preview")
            && (plan_card || self.host.caller_in_plan_mode(&caller).await)
        {
            return SurfaceResult::err(
                ErrorCode::PermissionDenied,
                "plan_mode_read_only",
                format!(
                    "Tool '{path}' is blocked because this thread is in Plan mode (read-only)."
                ),
                false,
            );
        }
        // The Pool's main bot changes nothing unless this machine holds the Pool's brain: one
        // chokepoint for every non-read tool, so a new write tool is fenced without its own call.
        if brain_fenced_path(path, e)
            && let Err(refused) = self.host.brain_fence(&caller, path).await
        {
            return refused;
        }
        if path == "code.run" {
            if let Some(reason) = self.host.sandbox_gate_reason() {
                return SurfaceResult::err(
                    ErrorCode::Unavailable,
                    "code_mode_unavailable",
                    format!("Code Mode (goat_run) is unavailable: {reason}"),
                    false,
                );
            }
            let exposed = self.host.resolve_code_mode_exposed(&grant).await;
            if !exposed {
                return SurfaceResult::err(
                    ErrorCode::Unavailable,
                    "code_mode_disabled",
                    "Code Mode (goat_run) is not enabled for this provider session.",
                    false,
                );
            }
            let request: goat2_contracts::CodeRunRequest =
                serde_json::from_value(args).expect("decoded");
            return code_run::execute_code_run(self, breaker, grant, &caller, request).await;
        }
        // Bound to the engine when its process started; never taken from the caller's arguments.
        let screen_capable = grant.screen_capable;
        let code_mode_exposed = if path == "surface.describe" {
            self.host.resolve_code_mode_exposed(&grant).await
        } else {
            false
        };
        if path == "workspace.write" {
            let decoded = serde_json::from_value(args.clone()).expect("decoded");
            if let Err(error) = self.host.authorize_workspace_write(&caller, &decoded).await {
                return error.into();
            }
        }
        if matches!(
            path,
            "terminal.open"
                | "terminal.write"
                | "terminal.clear"
                | "terminal.restart"
                | "terminal.close"
        ) {
            let handle = args.get("handle").and_then(Value::as_str);
            if let Err(result) = self
                .host
                .authorize_terminal_operate(&caller, path, handle)
                .await
            {
                return result;
            }
        }
        if matches!(path, "appearance.theme_set" | "machine.color_set")
            && let Err(result) = self
                .host
                .precheck_appearance_write(&caller, path, &args)
                .await
        {
            return result;
        }
        if control_extended::is_write_path(path)
            && let Err(result) = self
                .host
                .precheck_control_extended_write(&caller, path, &args)
                .await
        {
            return result;
        }
        if matches!(
            path,
            "environment.settings_update"
                | "provider.set_enabled"
                | "provider.update"
                | "provider.set_default"
                | "provider.check"
                | "machine.connect"
                | "machine.trust"
                | "machine.forget"
                | "machine.cordon"
                | "machine.uncordon"
                | "machine.drain"
                | "machine.complete_drain"
                | "appearance.theme_set"
                | "machine.color_set"
        ) || control_extended::is_write_path(path)
        {
            let target = if path == "machine.trust" {
                let decoded: api::MachineTrustArgs =
                    serde_json::from_value(args.clone()).expect("decoded");
                Some(format!("{}:{}", decoded.pen_node_id, decoded.device_id))
            } else if matches!(
                path,
                "environment.settings_update"
                    | "provider.set_enabled"
                    | "provider.update"
                    | "provider.set_default"
                    | "provider.check"
            ) {
                args.get("host")
                    .and_then(Value::as_str)
                    .map(|host| format!("mcp_host:{host}"))
            } else {
                control_extended::write_gate_target(path, &args)
            };
            if let Err(result) = self
                .host
                .authorize_control_write(&caller, path, target.as_deref())
                .await
            {
                return result;
            }
        }
        if extra_dispatch::is_approval_gated_write_path(path)
            && let Err(result) = self.host.authorize_extra_write(&caller, path, &args).await
        {
            return result;
        }
        if matches!(
            path,
            "schedule.create" | "schedule.update" | "schedule.delete" | "schedule.run"
        ) {
            let (target_task_id, mutates_execution) = match path {
                "schedule.update" => {
                    let decoded: schedule::ScheduleUpdateArgs =
                        serde_json::from_value(args.clone()).expect("decoded");
                    let mutates = decoded.prompt.is_some()
                        || decoded.schedule.is_some()
                        || decoded.bind_to_current_thread.is_some()
                        || decoded.enabled == Some(true);
                    (Some(decoded.scheduled_task_id), mutates)
                }
                "schedule.delete" => {
                    let decoded: schedule::ScheduleDeleteArgs =
                        serde_json::from_value(args.clone()).expect("decoded");
                    (Some(decoded.scheduled_task_id), true)
                }
                "schedule.run" => {
                    let decoded: schedule::ScheduleRunArgs =
                        serde_json::from_value(args.clone()).expect("decoded");
                    (Some(decoded.task_id), true)
                }
                _ => (None, true),
            };
            if let Err(result) = self
                .host
                .authorize_schedule_write(
                    &caller,
                    path,
                    target_task_id.as_deref(),
                    mutates_execution,
                )
                .await
            {
                return result;
            }
        }
        if path == "thread.fork" {
            let decoded: api::ThreadForkArgs =
                serde_json::from_value(args.clone()).expect("decoded");
            let source_id = match &decoded.source_point {
                api::MergeBackSourcePoint::LatestStable => None,
                api::MergeBackSourcePoint::Run { run_id } => Some(run_id.as_str()),
                api::MergeBackSourcePoint::Checkpoint { checkpoint_id } => {
                    Some(checkpoint_id.as_str())
                }
            };
            if decoded.client_request_id.trim().is_empty()
                || decoded.client_request_id.encode_utf16().count() > 256
                || decoded
                    .title
                    .as_ref()
                    .is_some_and(|t| t.chars().count() > 200)
            {
                return invalid(e, "invalid fork arguments".into());
            }
            if source_id.is_some_and(|id| id.trim().is_empty() || id.encode_utf16().count() > 256) {
                return invalid(e, "invalid fork arguments".into());
            }
            if matches!(
                decoded.source_point,
                api::MergeBackSourcePoint::Checkpoint { .. }
            ) {
                return SurfaceResult::err(
                    ErrorCode::Unavailable,
                    "not_available",
                    "checkpoint fork is not available yet",
                    false,
                );
            }
            if let Err(error) = self.host.authorize_thread_fork(&caller, &decoded).await {
                return error.into();
            }
        }
        if path == "thread.merge_back" {
            let decoded: api::ThreadMergeBackArgs =
                serde_json::from_value(args.clone()).expect("decoded");
            let source_id = match &decoded.source_point {
                api::MergeBackSourcePoint::LatestStable => None,
                api::MergeBackSourcePoint::Run { run_id } => Some(run_id.as_str()),
                api::MergeBackSourcePoint::Checkpoint { checkpoint_id } => {
                    Some(checkpoint_id.as_str())
                }
            };
            if decoded.client_request_id.trim().is_empty()
                || decoded.client_request_id.encode_utf16().count() > 256
                || source_id
                    .is_some_and(|id| id.trim().is_empty() || id.encode_utf16().count() > 256)
            {
                return invalid(e, "invalid merge arguments".into());
            }
            if matches!(
                decoded.source_point,
                api::MergeBackSourcePoint::Checkpoint { .. }
            ) {
                return SurfaceResult::err(
                    ErrorCode::Unavailable,
                    "not_available",
                    "checkpoint merge-back is not available yet",
                    false,
                );
            }
            if let Err(error) = self
                .host
                .authorize_thread_merge_back(&caller, &decoded)
                .await
            {
                return error.into();
            }
        }
        if path == "queued_run.start" {
            let decoded: api::QueuedRunStartArgs =
                serde_json::from_value(args.clone()).expect("decoded");
            let valid_id = |s: &str| !s.trim().is_empty() && s.encode_utf16().count() <= 256;
            if !valid_id(decoded.thread_id.as_str())
                || !valid_id(decoded.queued_run_id.as_str())
                || decoded
                    .client_request_id
                    .as_deref()
                    .is_none_or(|id| !valid_id(id))
            {
                return invalid(e, "invalid queued start arguments".into());
            }
            if let Err(error) = self
                .host
                .authorize_queued_run_start(&caller, &decoded)
                .await
            {
                return error.into();
            }
        }
        if path == "thread.interrupt" {
            let decoded: api::ThreadInterruptArgs =
                serde_json::from_value(args.clone()).expect("decoded");
            let valid_id = |s: &str| !s.trim().is_empty() && s.encode_utf16().count() <= 256;
            if !valid_id(decoded.thread_id.as_str())
                || !valid_id(&decoded.client_request_id)
                || decoded
                    .run_id
                    .as_ref()
                    .is_some_and(|id| !valid_id(id.as_str()))
                || decoded
                    .reason
                    .as_ref()
                    .is_some_and(|s| s.encode_utf16().count() > 2000)
            {
                return invalid(e, "invalid interrupt arguments".into());
            }
            if decoded.stop_cascade {
                return SurfaceResult::err(
                    ErrorCode::Unavailable,
                    "not_available",
                    "stopCascade is not available yet",
                    false,
                );
            }
            if let Err(error) = self
                .host
                .authorize_thread_interrupt(&caller, &decoded)
                .await
            {
                return error.into();
            }
        }
        if path == "thread.organize" {
            let decoded = serde_json::from_value(args.clone()).expect("decoded");
            if let Err(error) = self.host.authorize_thread_organize(&caller, &decoded).await {
                return error.into();
            }
        }
        if path == "thread.resend" {
            let decoded = serde_json::from_value(args.clone()).expect("decoded");
            if let Err(error) = self.host.authorize_thread_resend(&caller, &decoded).await {
                return error.into();
            }
        }
        if path == "worktree.cleanup" {
            let decoded = serde_json::from_value(args.clone()).expect("decoded");
            if let Err(error) = self
                .host
                .authorize_worktree_cleanup(&caller, &decoded)
                .await
            {
                return error.into();
            }
        }
        if path == "worktree.remove" {
            let decoded = serde_json::from_value(args.clone()).expect("decoded");
            if let Err(error) = self.host.authorize_worktree_remove(&caller, &decoded).await {
                return error.into();
            }
        }
        if path == "project.create" {
            let decoded = serde_json::from_value(args.clone()).expect("decoded");
            if let Err(error) = self.host.authorize_project_create(&caller, &decoded).await {
                return error.into();
            }
        }
        if path == "project.update" {
            let decoded = serde_json::from_value(args.clone()).expect("decoded");
            if let Err(error) = self.host.authorize_project_update(&caller, &decoded).await {
                return error.into();
            }
        }
        if part5_ops::is_part5_path(path)
            && let Err(error) = self.host.authorize_part5(&caller, path, &args).await
        {
            return error.into();
        }
        if path == "attachment.prepare_upload" {
            let decoded = serde_json::from_value(args.clone()).expect("decoded");
            if let Err(error) = self
                .host
                .authorize_attachment_prepare_upload(&caller, &decoded)
                .await
            {
                return error.into();
            }
        }
        if path == "thread.send_attachments" {
            let decoded: api::ThreadSendAttachmentsArgs =
                serde_json::from_value(args.clone()).expect("decoded");
            // Only the caller's own thread (lane E: two thread locks are never taken), refused
            // here before the host is asked or a key is reserved.
            if decoded
                .thread_id
                .as_ref()
                .is_some_and(|t| t != &caller.thread_id)
            {
                return SurfaceResult::err(
                    ErrorCode::Unavailable,
                    "not_available",
                    "Attachments can be sent only to the calling thread; other threads are not available yet",
                    false,
                );
            }
            if let Err(error) = self
                .host
                .authorize_thread_send_attachments(&caller, &decoded)
                .await
            {
                return error.into();
            }
        }
        if path == "thread.report_result" && caller.kind != goat2_contracts::ThreadKind::Worker {
            return SurfaceResult::err(
                ErrorCode::PermissionDenied,
                "worker_only",
                "Only worker threads can report results",
                false,
            );
        }
        // Validate and authorize remote-dispatch paths before reserving any idempotency key (P1-2).
        if path == "thread.launch" {
            let decoded: api::ThreadLaunchArgs =
                serde_json::from_value(args.clone()).expect("decoded");
            if let Err(err) = remote_dispatch::precheck_thread_launch(&caller, &decoded) {
                return err;
            }
        }
        if path == "task.create" {
            let decoded: api::TaskCreateArgs =
                serde_json::from_value(args.clone()).expect("decoded");
            if let Err(err) = remote_dispatch::precheck_task_create(&caller, &decoded) {
                return err;
            }
        }
        if path == "thread.send" {
            let decoded: api::ThreadSendArgs =
                serde_json::from_value(args.clone()).expect("decoded");
            if let Err(err) = remote_dispatch::precheck_thread_send(&decoded) {
                return err;
            }
        }
        if path == "origin.report" {
            let decoded: api::OriginReportArgs =
                serde_json::from_value(args.clone()).expect("decoded");
            if let Err(err) = remote_dispatch::precheck_origin_report(&decoded) {
                return err;
            }
        }
        if path == "surface.call" {
            let (nested_path, nested_args) = match resolve_call_args(&args) {
                Ok(resolved) => resolved,
                Err(message) => return invalid(e, message),
            };
            if is_meta_path(&nested_path) {
                return invalid(
                    e,
                    "This tool cannot run inside goat_call. Call it directly.".into(),
                );
            }
            return Box::pin(self.call(breaker, grant, &nested_path, nested_args)).await;
        }
        // thread.start clamps its wait in the host (C5-41); thread.wait refuses above 60 s.
        if path == "thread.wait"
            && args
                .get("timeoutMs")
                .and_then(Value::as_u64)
                .is_some_and(|n| n > 60000)
        {
            return invalid(e, "timeoutMs exceeds 60000".into());
        }
        // thread.send {waitForReply} waits at most 60 s too (lane goat2_mcp_reply_delivery S1).
        if path == "thread.send"
            && args
                .get("waitTimeoutMs")
                .and_then(Value::as_u64)
                .is_some_and(|n| n > 60000)
        {
            return invalid(e, "waitTimeoutMs exceeds 60000".into());
        }
        if path == "request.ask"
            && args.get("kind") == Some(&json!("decision"))
            && args
                .get("options")
                .and_then(Value::as_array)
                .is_none_or(Vec::is_empty)
        {
            return invalid(e, "decision requires options".into());
        }
        if e.get("operation").is_some() {
            // The generic operation registry is in-memory and cannot atomically admit an
            // operation handle with a domain's own durable key settlement. Keep this
            // combination closed until a durable producer supplies that integration.
            if self.host.settles_own_key(path) {
                return SurfaceResult::err(
                    ErrorCode::Unavailable,
                    "self_settling_operation_unavailable",
                    "Self-settling operation producers are not available",
                    false,
                );
            }
            if !matches!(self.keys(), Keys::Durable(_)) {
                return storage_failed();
            }
            if let Err(error) = self.operations.ready().await {
                return error;
            }
        }
        if path == "device.open"
            && let Err(result) = self.host.authorize_device_open(&caller).await
        {
            return result;
        }
        // A wait's key lives with its active row, and becomes reusable after it fires or is
        // cancelled. Generic MCP receipts outlive that row and would replay a stale wait.
        if path != "bot.wait_until"
            && e["idempotency"] == "key"
            && let Some(id) = args.get("clientRequestId").and_then(Value::as_str)
        {
            // S3: every answer to a keyed send, a replayed one included, passes the reply inbox (a
            // replay never reaches thread_send, so the watch a restart dropped is made again there).
            let inbox_caller = (path == "thread.send").then(|| caller.clone());
            let key = keys::key_for(caller.thread_id.as_str(), path, id);
            let result: SurfaceResult = async {
                let mut map = self.reservations.lock().await;
                if let Some((old, rx)) = map.get(&key) {
                    if old != &args {
                        return SurfaceResult::err(
                            ErrorCode::Conflict,
                            "idempotency_mismatch",
                            "Key already used with different arguments",
                            false,
                        );
                    }
                    let mut rx = rx.clone();
                    drop(map);
                    loop {
                        if let Some(result) = rx.borrow().clone() {
                            return result;
                        }
                        if rx.changed().await.is_err() {
                            return SurfaceResult::err(
                                ErrorCode::UnknownOutcome,
                                "outcome_unknown",
                                "The original call did not complete",
                                false,
                            );
                        }
                    }
                }
                // Not running in this start. The map entry goes in first (callers with this key now
                // wait on it); the store lookup, the reservation, the call and its settlement all run
                // in one detached task, so a caller that goes away can never leave a reserved key
                // behind without its call (review r3 P2).
                let (tx, mut rx) = watch::channel(None);
                map.insert(key.clone(), (args.clone(), rx.clone()));
                drop(map);
                let svc = self.clone();
                let breaker = breaker.clone();
                let path = path.to_owned();
                let active_code_cell = code_run::current_active_code_cell();
                let run_keyed = async move {
                    // An earlier start may have kept this key's outcome.
                    // One store for the whole call: the reservation and the settlement.
                    let keys = svc.keys();
                    let early = match &keys {
                        Keys::Memory => None,
                        Keys::Unavailable => Some(storage_failed()),
                        Keys::Durable(store) => {
                            let (reserve_store, k, a) = (store.clone(), key.clone(), args.clone());
                            match tokio::task::spawn_blocking(move || {
                                reserve_store.reserve(&k, &a, now_ms())
                            })
                            .await
                            {
                                Ok(Ok(keys::Found::Reserved)) => None,
                                Ok(Ok(keys::Found::Replay(result))) => Some(*result),
                                Ok(Ok(keys::Found::Mismatch)) => Some(idempotency_mismatch()),
                                Ok(Ok(keys::Found::Unknown)) => Some(outcome_unknown()),
                                // v1 storage_failed: the key could not be recorded, so nothing ran.
                                Ok(Err(_)) | Err(_) => Some(storage_failed()),
                            }
                        }
                    };
                    if let Some(answer) = early {
                        // Nothing ran in this start: the answer is the store's (or a refusal).
                        svc.reservations.lock().await.remove(&key);
                        tx.send_replace(Some(answer));
                        return;
                    }
                    let held_args = args.clone();
                    let settled = Arc::new(tokio::sync::Notify::new());
                    let (mut result, operation) = svc
                        .execute(
                            &breaker,
                            caller,
                            screen_capable,
                            code_mode_exposed,
                            &path,
                            args,
                            e,
                            Some(settled.clone()),
                        )
                        .await;
                    redact_surface_result_client_tokens(&mut result);
                    remote_mcp_policy::redact_surface_result_remote_tokens(&mut result);
                    let settle = if let Some(mut operation) = operation {
                        // Publish the accepted handle immediately; keep the durable reservation and
                        // the in-process replay until the work supplies a final observation.
                        tx.send_replace(Some(result.clone()));
                        loop {
                            if let Some(settle) = operation.borrow_and_update().settle {
                                break settle;
                            }
                            if operation.changed().await.is_err() {
                                break Settle::Unknown;
                            }
                        }
                    } else {
                        if path == "worktree.remove"
                            && matches!(&result, SurfaceResult::Error { error } if matches!(error.reason.as_str(), "busy" | "main_checkout" | "project_folder" | "unsaved_work" | "default_branch" | "in_use" | "not_a_worktree" | "not_available" | "no_active_run" | "not_allowed" | "thread_not_found"))
                        {
                            Settle::Release
                        } else {
                            settlement(&result)
                        }
                    };
                    let release = settle == Settle::Release;
                    // A domain that settles its own key does so in its own transaction with its
                    // record: it admitted its accepted answer (replayed by the store while this start
                    // runs), completed, released or marked it unknown. The router writes nothing and
                    // keeps nothing in memory: a retry reads the store, so a later settlement is never
                    // shadowed by an answer held here (P5-M review).
                    if let (true, Keys::Durable(store)) = (svc.host.settles_own_key(&path), &keys) {
                        // A call refused before the domain took the key (bad arguments, an early
                        // error) leaves this start's row running: the router settles that one as
                        // any other call; a row the domain admitted or settled is left alone
                        // (review P2).
                        let (store, k, r) = (store.clone(), key.clone(), result.clone());
                        let written = tokio::task::spawn_blocking(move || {
                            store.with_db(|db| {
                                let tx = db.transaction()?;
                                let untouched = store
                                    .state_in(&tx, &k)?
                                    .is_some_and(|row| row.this_boot && row.state == "running");
                                if untouched {
                                    match settle {
                                        Settle::Release => store.release_in(&tx, &k)?,
                                        Settle::Complete => store.complete_in(&tx, &k, &r, now_ms())?,
                                        Settle::Unknown => store.unknown_in(&tx, &k)?,
                                    }
                                }
                                tx.commit()
                            })
                        })
                        .await;
                        // Unconfirmed (the store could not be read or written): nobody hears an
                        // answer the store may not back, every waiter gets outcome_unknown, and the
                        // key keeps whatever row it has, so nothing reruns (P5-M review).
                        let answer = if matches!(written, Ok(Ok(()))) {
                            result
                        } else {
                            tracing::warn!(%path, "a keyed MCP outcome could not be confirmed");
                            outcome_unknown()
                        };
                        svc.reservations.lock().await.remove(&key);
                        tx.send_replace(Some(answer));
                        return;
                    }
                    // Settled durably before anyone hears the outcome, so a retry after a restart
                    // replays what this call did. If that write fails, the caller still gets the
                    // outcome (as v1, ToolAdmission.ts settle: logged, receipt abandoned) and the
                    // row stays running, which a later start reads as outcome_unknown.
                    let kept = match &keys {
                        Keys::Durable(store) => {
                            let (store, k, r) = (store.clone(), key.clone(), result.clone());
                            let written = tokio::task::spawn_blocking(move || match settle {
                                Settle::Release => store.release(&k),
                                Settle::Complete => store.complete(&k, &r, now_ms()),
                                Settle::Unknown => store.unknown(&k),
                            })
                            .await;
                            let written = matches!(written, Ok(Ok(())));
                            if !written {
                                tracing::warn!(%path, "a keyed MCP outcome was not recorded");
                            }
                            written
                        }
                        Keys::Memory | Keys::Unavailable => false,
                    };
                    // Released keys go; a kept outcome is served by the store from now on (memory
                    // stays bounded); otherwise the map keeps replaying it for this start.
                    if release || kept {
                        svc.reservations.lock().await.remove(&key);
                    } else if settle == Settle::Unknown {
                        // Not kept durably (memory-only, or the write failed): later retries in this
                        // start read outcome_unknown as a durable store would answer, while the
                        // callers waiting now hear the outcome (review P2).
                        let (_, unknown) = watch::channel(Some(outcome_unknown()));
                        svc.reservations
                            .lock()
                            .await
                            .insert(key.clone(), (held_args, unknown));
                    }
                    settled.notify_one();
                    if tx.borrow().is_none() {
                        tx.send_replace(Some(result));
                    }
                };
                let run_keyed = scope_spawned_caller_context(run_keyed);
                if let Some(ctx) = active_code_cell {
                    tokio::spawn(code_run::ACTIVE_CODE_CELL_CALL.scope(ctx, run_keyed));
                } else {
                    tokio::spawn(run_keyed);
                }
                loop {
                    if let Some(result) = rx.borrow().clone() {
                        return result;
                    }
                    if rx.changed().await.is_err() {
                        return SurfaceResult::err(
                            ErrorCode::UnknownOutcome,
                            "outcome_unknown",
                            "The original call did not complete",
                            false,
                        );
                    }
                }
            }
            .await;
            return match inbox_caller {
                Some(caller) => self.host.refresh_send_inbox(&caller, result).await,
                None => result,
            };
        }
        self.execute(
            breaker,
            caller,
            screen_capable,
            code_mode_exposed,
            path,
            args,
            e,
            None,
        )
        .await
        .0
    }
}
fn listed_tools(entries: &[Value]) -> Vec<Tool> {
    entries
        .iter()
        .filter(|e| e["listing"] == "core")
        .map(|e| {
            let mut tool = Tool::new(
                e["name"].as_str().unwrap_or("").to_owned(),
                if e["path"] == "surface.call" {
                    format!(
                        "{}\nCommon paths: {}",
                        e["description"].as_str().unwrap_or(""),
                        core_signatures(entries).join(" ")
                    )
                } else {
                    e["description"].as_str().unwrap_or("").to_owned()
                },
                e["inputSchema"].as_object().cloned().unwrap_or_default(),
            );
            tool.meta = Some(rmcp::model::MetaObject(
                json!({"anthropic/alwaysLoad": true})
                    .as_object()
                    .unwrap()
                    .clone(),
            ));
            tool
        })
        .collect()
}
/// Paths whose signatures goat_call's description lists as "Common paths" on every session:
/// the orchestration core plus the paths the resident rules name. Paths used in one narrow flow
/// (review_findings.record, ssh.thread_launch, computer_use.request) are named by that flow's
/// brief or skill and found with goat_describe.
const CORE_SIGNATURE_PATHS: &[&str] = &[
    "thread.read",
    "thread.send",
    "thread.status",
    "thread.list",
    "thread.search",
    "thread.wait",
    "thread.launch",
    "thread.interrupt",
    "thread.report_result",
    "task.create",
    "task.read",
    "task.cancel",
    "origin.report",
    "pull_request.link",
    "pull_request.list",
    "host.status",
    "provider.list",
    "schedule.create",
    "decision.request",
    "handoff.create",
];

fn core_signatures(entries: &[Value]) -> Vec<String> {
    let selected: Vec<&Value> = CORE_SIGNATURE_PATHS
        .iter()
        .filter_map(|path| entries.iter().find(|e| e["path"] == *path))
        .collect();
    let full: Vec<String> = selected.iter().map(|e| signature(e)).collect();
    let full_len = "\nCommon paths: ".encode_utf16().count()
        + full.iter().map(|s| s.encode_utf16().count()).sum::<usize>()
        + full.len().saturating_sub(1);
    if full_len <= 1500 {
        return full;
    }
    selected
        .into_iter()
        .map(|e| compact_signature(e, 3))
        .collect()
}
/// Replies resource subscriptions one `subscriptions/listen` may hold.
const MAX_REPLY_SUBSCRIPTIONS: usize = 32;
/// Maximum concurrent `subscriptions/listen` sessions per caller identity (outside client token
/// or thread caller).
const MAX_LISTEN_SESSIONS_PER_CALLER: usize = 4;
/// Maximum concurrent `subscriptions/listen` sessions host-wide.
const MAX_LISTEN_SESSIONS_HOST: usize = 64;
/// Re-check interval for active `subscriptions/listen` streams to detect revoked/expired tokens
/// or host shutdown promptly (in addition to re-checking immediately before every emitted update).
const LISTEN_AUTH_RECHECK_INTERVAL: std::time::Duration = std::time::Duration::from_millis(250);

#[derive(Default)]
struct ListenSessionCounts {
    total: usize,
    per_caller: HashMap<String, usize>,
}

pub(super) struct ListenSessionTracker {
    max_per_caller: usize,
    max_host: usize,
    counts: std::sync::Mutex<ListenSessionCounts>,
}

impl Default for ListenSessionTracker {
    fn default() -> Self {
        Self::new(MAX_LISTEN_SESSIONS_PER_CALLER, MAX_LISTEN_SESSIONS_HOST)
    }
}

impl ListenSessionTracker {
    fn new(max_per_caller: usize, max_host: usize) -> Self {
        Self {
            max_per_caller,
            max_host,
            counts: std::sync::Mutex::new(ListenSessionCounts::default()),
        }
    }

    fn try_acquire(self: &Arc<Self>, caller_key: String) -> Result<ListenSessionGuard, ErrorData> {
        let mut counts = self.counts.lock().unwrap_or_else(|p| p.into_inner());
        if counts.total >= self.max_host {
            return Err(ErrorData::invalid_request(
                format!(
                    "too many concurrent subscriptions/listen sessions on this host (limit: {})",
                    self.max_host
                ),
                None,
            ));
        }
        let current = counts.per_caller.get(&caller_key).copied().unwrap_or(0);
        if current >= self.max_per_caller {
            return Err(ErrorData::invalid_request(
                format!(
                    "too many concurrent subscriptions/listen sessions for this client (limit: {})",
                    self.max_per_caller
                ),
                None,
            ));
        }
        counts.total += 1;
        counts.per_caller.insert(caller_key.clone(), current + 1);
        Ok(ListenSessionGuard {
            tracker: Arc::clone(self),
            caller_key,
        })
    }
}

struct ListenSessionGuard {
    tracker: Arc<ListenSessionTracker>,
    caller_key: String,
}

impl Drop for ListenSessionGuard {
    fn drop(&mut self) {
        let mut counts = self
            .tracker
            .counts
            .lock()
            .unwrap_or_else(|p| p.into_inner());
        counts.total = counts.total.saturating_sub(1);
        if let Some(slot) = counts.per_caller.get_mut(&self.caller_key) {
            if *slot <= 1 {
                counts.per_caller.remove(&self.caller_key);
            } else {
                *slot -= 1;
            }
        }
    }
}

/// Polls all active thread-reply watch receivers in a single fan-in future without spawning
/// per-URI forwarder tasks. Dropping the future (or `watches`) drops every `mpsc::Receiver`,
/// immediately closing upstream watch tasks with zero leaked tasks.
async fn recv_any_watch(
    watches: &mut Vec<(String, tokio::sync::mpsc::Receiver<()>)>,
) -> Option<String> {
    std::future::poll_fn(|cx| {
        let mut i = 0;
        while i < watches.len() {
            match watches[i].1.poll_recv(cx) {
                std::task::Poll::Ready(Some(())) => {
                    let item = watches.remove(i);
                    let uri = item.0.clone();
                    watches.push(item);
                    return std::task::Poll::Ready(Some(uri));
                }
                std::task::Poll::Ready(None) => {
                    watches.swap_remove(i);
                }
                std::task::Poll::Pending => {
                    i += 1;
                }
            }
        }
        if watches.is_empty() {
            std::task::Poll::Ready(None)
        } else {
            std::task::Poll::Pending
        }
    })
    .await
}

const REPLIES_RESOURCE_DESCRIPTION: &str = "Where a GOAT thread's replies stand: the latest run end with its final answer (replyText), whether a run is going, and an open request that needs an answer. Subscribe with subscriptions/listen {resourceSubscriptions:[uri]} to get notifications/resources/updated once when the listen starts and whenever a run starts or ends or a request opens or is answered; thread.wait with afterSeq and inputId waits for the reply to one message.";

/// The thread of a replies resource uri, or the MCP error for any other uri.
fn replies_thread(uri: &str) -> Result<goat2_contracts::ThreadId, ErrorData> {
    goat2_contracts::parse_thread_replies_uri(uri).ok_or_else(|| {
        ErrorData::resource_not_found(
            "unknown resource: expected goat://threads/<threadId>/replies",
            None,
        )
    })
}

/// The request's grant, with a client token's `orchestration:read` scope checked (the scope
/// `thread.read` needs).
fn replies_grant(ctx: &RequestContext<RoleServer>) -> Result<McpGrant, ErrorData> {
    let grant = ctx
        .extensions
        .get::<axum::http::request::Parts>()
        .and_then(|p| p.extensions.get::<McpGrant>())
        .cloned()
        .ok_or_else(|| ErrorData::invalid_request("no MCP credential on this request", None))?;
    if let Some(client) = &grant.client
        && !client.has_scope(crate::auth::SCOPE_ORCHESTRATION_READ)
    {
        return Err(ErrorData::invalid_request(
            format!(
                "This MCP client token does not have the required '{}' scope for thread replies.",
                crate::auth::SCOPE_ORCHESTRATION_READ
            ),
            None,
        ));
    }
    Ok(grant)
}

fn surface_to_mcp(error: api::SurfaceError) -> ErrorData {
    let message = crate::auth::redact_client_tokens(&error.message);
    match error.code {
        ErrorCode::NotFound => ErrorData::resource_not_found(message, None),
        ErrorCode::InvalidRequest => ErrorData::invalid_params(message, None),
        ErrorCode::Internal => ErrorData::internal_error(message, None),
        _ => ErrorData::invalid_request(message, None),
    }
}

impl ServerHandler for CircuitGuardedService {
    fn get_info(&self) -> ServerConfig {
        {
            let mut info = ServerConfig::default();
            // Resources: a thread's replies (goat://threads/{threadId}/replies), read and
            // subscriptions/listen (lane goat2_mcp_reply_delivery S2).
            info.capabilities = ServerCapabilities::builder()
                .enable_tools()
                .enable_resources()
                .enable_resources_subscribe()
                .build();
            info
        }
    }
    async fn initialize(
        &self,
        request: rmcp::model::InitializeRequestParams,
        ctx: RequestContext<RoleServer>,
    ) -> Result<rmcp::model::InitializeResult, ErrorData> {
        if let Some(grant) = ctx
            .extensions
            .get::<axum::http::request::Parts>()
            .and_then(|p| p.extensions.get::<McpGrant>())
        {
            let (client_name, has_native) = code_mode::detect_mcp_init_native_code_mode(&request);
            self.inner
                .host
                .record_mcp_initialize(grant, client_name.as_deref(), has_native);
        }
        ctx.peer.set_peer_info(request.clone());
        self.negotiate_initialize(&request)
    }
    async fn list_resource_templates(
        &self,
        _: Option<PaginatedRequestParams>,
        _: RequestContext<RoleServer>,
    ) -> Result<rmcp::model::ListResourceTemplatesResult, ErrorData> {
        Ok(rmcp::model::ListResourceTemplatesResult::with_all_items(
            vec![
                rmcp::model::ResourceTemplate::new(
                    goat2_contracts::THREAD_REPLIES_URI_TEMPLATE,
                    "thread_replies",
                )
                .with_description(REPLIES_RESOURCE_DESCRIPTION)
                .with_mime_type("application/json"),
            ],
        ))
    }
    async fn read_resource(
        &self,
        request: rmcp::model::ReadResourceRequestParams,
        ctx: RequestContext<RoleServer>,
    ) -> Result<rmcp::model::ReadResourceResponse, ErrorData> {
        let thread = replies_thread(&request.uri)?;
        let grant = replies_grant(&ctx)?;
        let host = self.inner.host.clone();
        let outside = grant.client.clone();
        let result = crate::auth::ACTIVE_OUTSIDE_CLIENT
            .scope(outside, async move {
                let caller = host.caller(&grant).await.map_err(surface_to_mcp)?;
                let mut raw = host.thread_replies_read(&caller, thread).await;
                redact_surface_result_client_tokens(&mut raw);
                remote_mcp_policy::redact_surface_result_remote_tokens(&mut raw);
                match raw {
                    SurfaceResult::Ok { value, .. } => Ok(value),
                    SurfaceResult::Error { error } => Err(surface_to_mcp(error)),
                    SurfaceResult::NeedsHuman { .. } => Err(ErrorData::internal_error(
                        "the replies read needs a person",
                        None,
                    )),
                }
            })
            .await?;
        let mut contents = rmcp::model::ResourceContents::text(result.to_string(), request.uri);
        if let rmcp::model::ResourceContents::TextResourceContents { mime_type, .. } = &mut contents
        {
            *mime_type = Some("application/json".into());
        }
        Ok(rmcp::model::ReadResourceResponse::Complete(
            rmcp::model::ReadResourceResult::new(vec![contents]),
        ))
    }
    /// MCP 2026-07-28 `subscriptions/listen`: only replies resource uris (at most
    /// [MAX_REPLY_SUBSCRIPTIONS]); who may read them is checked in [Self::listen], which has the caller.
    fn accepted_subscription_filter(
        &self,
        requested: &rmcp::model::SubscriptionFilter,
    ) -> Option<rmcp::model::SubscriptionFilter> {
        let uris: Vec<String> = requested
            .resource_subscriptions
            .iter()
            .flatten()
            .filter(|uri| goat2_contracts::parse_thread_replies_uri(uri).is_some())
            .take(MAX_REPLY_SUBSCRIPTIONS)
            .cloned()
            .collect();
        let mut accepted = rmcp::model::SubscriptionFilter::new();
        accepted.resource_subscriptions = (!uris.is_empty()).then_some(uris);
        Some(accepted)
    }
    /// Sends `notifications/resources/updated` for each accepted replies uri when its thread's run
    /// ends or a request opens, until the client cancels. A uri the caller may not read ends the
    /// subscription with that error before anything is sent.
    async fn listen(&self, context: rmcp::service::SubscriptionContext) -> Result<(), ErrorData> {
        let grant = replies_grant(context.request_context())?;
        let host = self.inner.host.clone();
        let uris = context
            .accepted()
            .resource_subscriptions
            .clone()
            .unwrap_or_default();
        let outside = grant.client.clone();
        let caller = crate::auth::ACTIVE_OUTSIDE_CLIENT
            .scope(outside.clone(), host.caller(&grant))
            .await
            .map_err(surface_to_mcp)?;
        let _session_guard = self
            .inner
            .listen_sessions
            .try_acquire(caller.thread_id.as_str().to_owned())?;
        let watch_host = host.clone();
        let mut watches = crate::auth::ACTIVE_OUTSIDE_CLIENT
            .scope(outside.clone(), async move {
                let mut watches = Vec::with_capacity(uris.len());
                for uri in uris {
                    let thread = replies_thread(&uri)?;
                    let rx = watch_host
                        .thread_replies_watch(&caller, &thread)
                        .map_err(|e| surface_to_mcp(*e))?;
                    watches.push((uri, rx));
                }
                Ok::<_, ErrorData>(watches)
            })
            .await?;
        // rmcp sends the acknowledgment before this runs, so a change between the two would
        // be lost: with every watch in place, invalidate each uri once and the client rereads.
        for (uri, _) in &watches {
            if context
                .sink()
                .notify_resource_updated(uri.clone())
                .await
                .is_err()
            {
                return Ok(());
            }
        }
        let mut auth_recheck = tokio::time::interval(LISTEN_AUTH_RECHECK_INTERVAL);
        auth_recheck.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        // Consume the immediate first tick; `grant` was just validated on open.
        auth_recheck.tick().await;
        loop {
            tokio::select! {
                biased;
                _ = context.cancelled() => return Ok(()),
                _ = auth_recheck.tick() => {
                    if let Err(err) = crate::auth::ACTIVE_OUTSIDE_CLIENT
                        .scope(outside.clone(), host.caller(&grant))
                        .await
                    {
                        return Err(surface_to_mcp(err));
                    }
                }
                uri = recv_any_watch(&mut watches) => match uri {
                    Some(uri) => {
                        if let Err(err) = crate::auth::ACTIVE_OUTSIDE_CLIENT
                            .scope(outside.clone(), host.caller(&grant))
                            .await
                        {
                            return Err(surface_to_mcp(err));
                        }
                        if context.sink().notify_resource_updated(uri).await.is_err() {
                            return Ok(());
                        }
                    }
                    // Every watched thread is gone (deleted) or host shut down its watches.
                    None => return Ok(()),
                },
            }
        }
    }
    async fn list_tools(
        &self,
        _: Option<PaginatedRequestParams>,
        ctx: RequestContext<RoleServer>,
    ) -> Result<ListToolsResult, ErrorData> {
        let grant = ctx
            .extensions
            .get::<axum::http::request::Parts>()
            .and_then(|p| p.extensions.get::<McpGrant>())
            .cloned();
        let screen_capable = grant.as_ref().is_some_and(|g| g.screen_capable);
        let code_mode_exposed = match grant.as_ref() {
            Some(g) => self.inner.host.resolve_code_mode_exposed(g).await,
            None => false,
        };
        let mut tools = listed_tools(registry());
        // goat_screen_run is listed after the core pair, only for engines that may run cells.
        if screen_capable {
            tools.extend(
                registry()
                    .iter()
                    .filter(|e| e["listing"] == "screen")
                    .map(|e| {
                        let mut tool = Tool::new(
                            e["name"].as_str().unwrap_or("").to_owned(),
                            e["description"].as_str().unwrap_or("").to_owned(),
                            e["inputSchema"].as_object().cloned().unwrap_or_default(),
                        );
                        tool.meta = Some(rmcp::model::MetaObject(
                            json!({"anthropic/alwaysLoad": true})
                                .as_object()
                                .unwrap()
                                .clone(),
                        ));
                        tool
                    }),
            );
        }
        // goat_run is listed only when the 2-layer capability probe exposes Code Mode.
        if code_mode_exposed {
            tools.extend(
                registry()
                    .iter()
                    .filter(|e| e["listing"] == "code_mode")
                    .map(|e| {
                        let mut tool = Tool::new(
                            e["name"].as_str().unwrap_or("").to_owned(),
                            e["description"].as_str().unwrap_or("").to_owned(),
                            e["inputSchema"].as_object().cloned().unwrap_or_default(),
                        );
                        tool.meta = Some(rmcp::model::MetaObject(
                            json!({"anthropic/alwaysLoad": true})
                                .as_object()
                                .unwrap()
                                .clone(),
                        ));
                        tool
                    }),
            );
        }
        Ok(ListToolsResult::with_all_items(tools))
    }
    async fn call_tool(
        &self,
        req: CallToolRequestParams,
        ctx: RequestContext<RoleServer>,
    ) -> Result<CallToolResponse, ErrorData> {
        let grant = ctx
            .extensions
            .get::<axum::http::request::Parts>()
            .and_then(|p| p.extensions.get::<McpGrant>())
            .cloned()
            .ok_or_else(|| ErrorData::internal_error("Missing authenticated grant", None))?;
        let args = Value::Object(req.arguments.unwrap_or_default());
        let progress = ctx
            .meta
            .get_progress_token()
            .map(|token| code_run::ActiveMcpProgress {
                peer: ctx.peer.clone(),
                token,
            });
        let path = entry(req.name.as_ref()).and_then(|e| e["path"].as_str());
        let framing_target = if path == Some("surface.call") {
            resolve_call_args(&args).ok().and_then(|(p, a)| {
                entry(&p)
                    .and_then(|e| e["path"].as_str())
                    .map(|canonical| (canonical.to_owned(), a))
            })
        } else {
            path.map(|p| (p.to_owned(), args.clone()))
        };
        let tier = grant
            .model_id
            .as_deref()
            .map(goat2_host_ports::untrusted::classify_model_trust_tier)
            .unwrap_or(goat2_host_ports::untrusted::ModelTrustTier::LowerCapability);
        let is_turn_diff = path == Some("thread.turn_diff")
            || (path == Some("surface.call")
                && resolve_call_args(&args).is_ok_and(|(path, _)| {
                    entry(&path).is_some_and(|e| e["path"] == "thread.turn_diff")
                }));
        let is_host_status = path == Some("host.status")
            || (path == Some("surface.call")
                && resolve_call_args(&args).is_ok_and(|(path, _)| {
                    entry(&path).is_some_and(|e| e["path"] == "host.status")
                }));
        let max_bytes = mcp_result_max_bytes(grant.driver_kind.as_deref());
        let outside_client = grant.client.clone();
        let cell_taint = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let (mut result, is_write) = code_run::CELL_OUTPUT_TAINT
            .scope(
                cell_taint.clone(),
                crate::auth::ACTIVE_OUTSIDE_CLIENT.scope(outside_client, async {
                    match entry(req.name.as_ref()).and_then(|e| e["path"].as_str()) {
                        Some("screen.run") => Ok((
                            self.inner
                                .call(&self.breaker, grant, "screen.run", args)
                                .await,
                            uses_write_receipt_cap(entry("screen.run")),
                        )),
                        // `code.run` returns arbitrary JS results and enforces its own per-call write receipts
                        // and replay journal; `uses_write_receipt_cap` keeps it on the caller's outbound
                        // `max_bytes` cap (e.g. 8 KiB for Antigravity, 32 KiB default) both directly and via
                        // `goat_call`.
                        Some("code.run") => {
                            let fut = self.inner.call(&self.breaker, grant, "code.run", args);
                            let result = match progress {
                                Some(active) => {
                                    code_run::ACTIVE_MCP_PROGRESS.scope(active, fut).await
                                }
                                None => fut.await,
                            };
                            Ok((result, uses_write_receipt_cap(entry("code.run"))))
                        }
                        Some("surface.describe") => Ok((
                            match self.inner.host.caller(&grant).await {
                                Ok(caller) => {
                                    let code_mode_exposed =
                                        self.inner.host.resolve_code_mode_exposed(&grant).await;
                                    describe_with_proposals(
                                        &args,
                                        &caller,
                                        grant.screen_capable,
                                        code_mode_exposed,
                                        describe::Switches::of(self.inner.host.as_ref()),
                                    )
                                }
                                Err(e) => e.into(),
                            },
                            false,
                        )),
                        Some("surface.call") => match resolve_call_args(&args) {
                            Ok((target_path, target_args)) => {
                                if is_meta_path(&target_path) {
                                    // goat_call into goat_call or goat_describe is refused (no meta hops).
                                    // screen.run stays reachable by path: Service::call applies the grant's
                                    // screen binding (screen_engine_not_ready) and shares the direct call's
                                    // admission, so a second hop cannot bypass it.
                                    Ok((
                                    invalid(
                                        entry("surface.call").expect("registry has surface.call"),
                                        "This tool cannot run inside goat_call. Call it directly."
                                            .into(),
                                    ),
                                    false,
                                ))
                                } else {
                                    let target_is_write =
                                        uses_write_receipt_cap(entry(&target_path));
                                    let is_code_run = entry(&target_path)
                                        .and_then(|e| e["path"].as_str())
                                        == Some("code.run");
                                    let fut = self.inner.call(
                                        &self.breaker,
                                        grant,
                                        &target_path,
                                        target_args,
                                    );
                                    let result = match (is_code_run, progress) {
                                        (true, Some(active)) => {
                                            code_run::ACTIVE_MCP_PROGRESS.scope(active, fut).await
                                        }
                                        _ => fut.await,
                                    };
                                    Ok((result, target_is_write))
                                }
                            }
                            Err(message) => Ok((
                                invalid(
                                    entry("surface.call").expect("registry has surface.call"),
                                    message,
                                ),
                                false,
                            )),
                        },
                        Some(path) => Ok((
                            self.inner.call(&self.breaker, grant, path, args).await,
                            uses_write_receipt_cap(entry(path)),
                        )),
                        None => Err(ErrorData::invalid_params("Unknown tool", None)),
                    }
                }),
            )
            .await?;
        redact_surface_result_client_tokens(&mut result);
        if is_turn_diff {
            outbound::clip_turn_diff(&mut result, max_bytes);
        }
        if is_host_status {
            outbound::compact_host_status(&mut result, max_bytes);
        }
        let frame = result.is_ok()
            && framing_target.as_ref().is_some_and(|(p, _)| {
                is_untrusted_output_path(p)
                    || (p == "code.run" && cell_taint.load(std::sync::atomic::Ordering::Acquire))
            });
        if frame
            && tier == goat2_host_ports::untrusted::ModelTrustTier::LowerCapability
            && let SurfaceResult::Ok { value, meta, .. } = &mut result
        {
            goat2_host_ports::untrusted::neutralize_json_value(value);
            if let Some(meta) = meta {
                goat2_host_ports::untrusted::neutralize_json_value(meta);
            }
        }
        let mut output = tool_result_with_policy(result, max_bytes, is_write)?;
        if frame {
            output.structured_content = None;
            let (target, args) = framing_target.expect("checked framing target");
            let mut hash = Sha256::new();
            hash.update(target.as_bytes());
            hash.update([0]);
            hash.update(args.to_string().as_bytes());
            let call_id = format!("{:x}", hash.finalize());
            for content in &mut output.content {
                if let rmcp::model::ContentBlock::Text(text) = content {
                    text.text = goat2_host_ports::untrusted::frame_untrusted_tool_output(
                        &call_id,
                        &target,
                        &[goat2_host_ports::untrusted::UntrustedPart::Json(&text.text)],
                        tier,
                    );
                }
            }
        }
        Ok(output.into())
    }
}

#[cfg(test)]
mod circuit_breaker_wiring_tests {
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::time::Duration;

    use super::*;

    #[tokio::test]
    async fn live_dispatch_trips_circuit_on_repeated_downstream_failures_and_fails_fast() {
        let cfg = circuit_breaker::CircuitBreakerConfig {
            failure_threshold: 3,
            window: Duration::from_secs(600),
            cooldown: Duration::from_secs(600),
            half_open_max_probes: 1,
            half_open_success_threshold: 1,
            max_tracked_keys: 64,
        };
        let breaker = circuit_breaker::McpCircuitBreaker::new(cfg).unwrap();
        let invocations = Arc::new(AtomicUsize::new(0));
        let args = json!({"instanceId": "external-mcp-a"});

        // First 3 downstream Unavailable failures hit the handler and open the circuit.
        for _ in 0..3 {
            let count = invocations.clone();
            let res = run_guarded_call(&breaker, "provider.check", &args, || async move {
                count.fetch_add(1, Ordering::SeqCst);
                SurfaceResult::err(
                    ErrorCode::Unavailable,
                    "provider_unavailable",
                    "simulated downstream outage",
                    true,
                )
            })
            .await;
            match res {
                SurfaceResult::Error { error } => assert_eq!(error.reason, "provider_unavailable"),
                other => panic!("expected provider_unavailable, got {other:?}"),
            }
        }
        assert_eq!(invocations.load(Ordering::SeqCst), 3);

        // 4th call fails fast with `circuit_open` without invoking the downstream handler again.
        let count = invocations.clone();
        let fast_fail = run_guarded_call(&breaker, "provider.check", &args, || async move {
            count.fetch_add(1, Ordering::SeqCst);
            SurfaceResult::ok(json!({}))
        })
        .await;
        assert_eq!(settlement(&fast_fail), Settle::Release);
        match fast_fail {
            SurfaceResult::Error { error } => {
                assert_eq!(error.code, ErrorCode::Unavailable);
                assert_eq!(error.reason, circuit_breaker::CIRCUIT_OPEN_ERROR_CODE);
                assert!(error.retryable);
                let details = error.details.expect("structured circuit_open details");
                assert_eq!(details["code"], "circuit_open");
                assert_eq!(details["provider"], "external-mcp-a");
                assert_eq!(details["tool"], "provider.check");
                assert_eq!(details["state"], "open");
                assert_eq!(details["failure_count"], 3);
                assert!(details["retry_after_ms"].as_u64().unwrap() > 0);
            }
            other => panic!("expected circuit_open error, got {other:?}"),
        }
        assert_eq!(invocations.load(Ordering::SeqCst), 3);

        // A distinct provider target remains isolated and succeeds cleanly.
        let other_args = json!({"instanceId": "external-mcp-b"});
        let other_res = run_guarded_call(&breaker, "provider.check", &other_args, || async move {
            SurfaceResult::ok(json!({"healthy": true}))
        })
        .await;
        assert!(matches!(other_res, SurfaceResult::Ok { .. }));
    }

    #[tokio::test]
    async fn live_dispatch_does_not_trip_circuit_on_caller_errors() {
        let cfg = circuit_breaker::CircuitBreakerConfig {
            failure_threshold: 2,
            window: Duration::from_secs(600),
            cooldown: Duration::from_secs(600),
            half_open_max_probes: 1,
            half_open_success_threshold: 1,
            max_tracked_keys: 64,
        };
        let breaker = circuit_breaker::McpCircuitBreaker::new(cfg).unwrap();
        let invocations = Arc::new(AtomicUsize::new(0));
        let args = json!({"instanceId": "external-mcp-caller-err"});

        for _ in 0..4 {
            let count = invocations.clone();
            let res = run_guarded_call(&breaker, "provider.check", &args, || async move {
                count.fetch_add(1, Ordering::SeqCst);
                SurfaceResult::err(
                    ErrorCode::PermissionDenied,
                    "permission_denied",
                    "caller lacks grant",
                    false,
                )
            })
            .await;
            match res {
                SurfaceResult::Error { error } => assert_eq!(error.reason, "permission_denied"),
                other => panic!("expected permission_denied, got {other:?}"),
            }
        }
        assert_eq!(invocations.load(Ordering::SeqCst), 4);
        assert_eq!(breaker.stats().open_count, 0);
    }

    #[tokio::test]
    async fn local_core_tools_and_non_outage_reasons_never_trip_circuit() {
        let cfg = circuit_breaker::CircuitBreakerConfig {
            failure_threshold: 2,
            window: Duration::from_secs(600),
            cooldown: Duration::from_secs(600),
            half_open_max_probes: 1,
            half_open_success_threshold: 1,
            max_tracked_keys: 64,
        };
        let breaker = circuit_breaker::McpCircuitBreaker::new(cfg).unwrap();

        // Core local tools return None from circuit_key_for_call even on repeated errors.
        assert!(circuit_key_for_call("screen.run", &json!({"code": "1+1"})).is_none());
        assert!(circuit_key_for_call("thread.wait", &json!({"threadId": "t1"})).is_none());
        assert!(
            circuit_key_for_call("thread.send", &json!({"threadId": "t1", "text": "hi"})).is_none()
        );
        assert!(circuit_key_for_call("thread.read", &json!({"threadId": "t1"})).is_none());
        assert!(circuit_key_for_call("thread.launch", &json!({"title": "local"})).is_none());
        assert!(circuit_key_for_call("task.create", &json!({"task": "local"})).is_none());
        assert!(circuit_key_for_call("memory.search", &json!({"query": "x"})).is_none());
        assert!(circuit_key_for_call("provider.list", &json!({})).is_none());
        // Local host aliases and malformed caller-supplied targets are ignored.
        assert!(circuit_key_for_call("thread.send", &json!({"host": "localhost"})).is_none());
        assert!(circuit_key_for_call("thread.send", &json!({"host": "bad host\nname"})).is_none());

        for (path, reason, code) in [
            ("screen.run", "timeout", ErrorCode::Timeout),
            (
                "screen.run",
                "PreviewAutomationExecutionError",
                ErrorCode::Internal,
            ),
            ("thread.wait", "wait_timeout", ErrorCode::Timeout),
            ("thread.send", "orchestration_error", ErrorCode::Internal),
            ("thread.send", "storage_failed", ErrorCode::Internal),
        ] {
            for _ in 0..4 {
                let res = run_guarded_call(&breaker, path, &json!({}), || async move {
                    SurfaceResult::err(code, reason, "local non-outage failure", true)
                })
                .await;
                match res {
                    SurfaceResult::Error { error } => assert_eq!(error.reason, reason),
                    other => panic!("expected {reason}, got {other:?}"),
                }
            }
        }
        assert_eq!(breaker.stats().tracked_keys, 0);
        assert_eq!(breaker.stats().open_count, 0);

        // Even on a remote-routed call, non-outage reasons must never trip the breaker.
        let remote_args = json!({"host": "peer-a", "threadId": "t1", "text": "hi"});
        for (reason, code) in [
            ("timeout", ErrorCode::Timeout),
            ("wait_timeout", ErrorCode::Timeout),
            ("PreviewAutomationExecutionError", ErrorCode::Internal),
            ("orchestration_error", ErrorCode::Internal),
            ("storage_failed", ErrorCode::Internal),
        ] {
            for _ in 0..3 {
                let res = run_guarded_call(&breaker, "thread.send", &remote_args, || async move {
                    SurfaceResult::err(code, reason, "non-outage error", true)
                })
                .await;
                match res {
                    SurfaceResult::Error { error } => assert_eq!(error.reason, reason),
                    other => panic!("expected {reason}, got {other:?}"),
                }
            }
        }
        assert_eq!(breaker.stats().open_count, 0);
    }

    #[tokio::test]
    async fn remote_transport_outages_trip_breaker_and_half_open_caller_error_releases_neutrally() {
        let cfg = circuit_breaker::CircuitBreakerConfig {
            failure_threshold: 2,
            window: Duration::from_secs(600),
            cooldown: Duration::from_millis(20),
            half_open_max_probes: 1,
            half_open_success_threshold: 1,
            max_tracked_keys: 64,
        };
        let breaker = circuit_breaker::McpCircuitBreaker::new(cfg).unwrap();
        let args = json!({"host": "peer-east", "threadId": "t1", "text": "ping"});
        let key = circuit_key_for_call("thread.send", &args).expect("remote call has circuit key");
        assert_eq!(key.provider, "remote:peer-east");
        assert_eq!(key.tool, "thread.send");

        // 2 genuine downstream transport failures trip the circuit.
        for reason in ["peer_unreachable", "host_unavailable"] {
            let res = run_guarded_call(&breaker, "thread.send", &args, || async move {
                SurfaceResult::err(ErrorCode::Unavailable, reason, "remote peer down", true)
            })
            .await;
            match res {
                SurfaceResult::Error { error } => assert_eq!(error.reason, reason),
                other => panic!("expected {reason}, got {other:?}"),
            }
        }

        // Open circuit fails fast immediately.
        let fast_fail = run_guarded_call(&breaker, "thread.send", &args, || async move {
            panic!("handler must not run while circuit is open")
        })
        .await;
        match fast_fail {
            SurfaceResult::Error { error } => {
                assert_eq!(error.reason, circuit_breaker::CIRCUIT_OPEN_ERROR_CODE);
            }
            other => panic!("expected circuit_open, got {other:?}"),
        }

        // Wait past short test cooldown (20 ms) so circuit admits a half-open probe.
        tokio::time::sleep(Duration::from_millis(30)).await;

        // First half-open probe hits a caller error (`permission_denied`): settles neutrally
        // without re-opening the circuit!
        let caller_err = run_guarded_call(&breaker, "thread.send", &args, || async move {
            SurfaceResult::err(
                ErrorCode::PermissionDenied,
                "permission_denied",
                "bad scope",
                false,
            )
        })
        .await;
        match caller_err {
            SurfaceResult::Error { error } => assert_eq!(error.reason, "permission_denied"),
            other => panic!("expected permission_denied, got {other:?}"),
        }
        let snap = breaker.snapshot(&key).unwrap();
        assert_eq!(snap.state, circuit_breaker::CircuitState::HalfOpen);
        assert_eq!(snap.in_flight_probes, 0);

        // Next valid probe runs immediately (NOT blocked by cooldown!) and closes the circuit.
        let recovered = run_guarded_call(&breaker, "thread.send", &args, || async move {
            SurfaceResult::ok(json!({"delivered": true}))
        })
        .await;
        assert!(matches!(recovered, SurfaceResult::Ok { .. }));
        assert_eq!(
            breaker.snapshot(&key).unwrap().state,
            circuit_breaker::CircuitState::Closed
        );
    }

    /// Review round 1 P1: a reply-mode wait that runs its whole (default or maximum) time must
    /// end in the host's `still_running` answer, so the edge guard outlasts the host's 60 s bound
    /// plus the resume; a remote one outlasts GOAT 1's 60 s answer margin too.
    #[test]
    fn reply_waits_outlast_the_host_bound_at_the_edge() {
        let wait = |extra: serde_json::Value| {
            let mut args = json!({"threadId": "t", "returnReply": true});
            args.as_object_mut()
                .unwrap()
                .extend(extra.as_object().unwrap().clone());
            thread_wait_guard(&serde_json::from_value::<api::ThreadWaitArgs>(args).unwrap())
        };
        let host_max = Duration::from_secs(60);
        for local in [wait(json!({})), wait(json!({"timeoutMs": 60000}))] {
            assert!(local >= host_max + Duration::from_secs(10), "{local:?}");
        }
        assert!(wait(json!({"timeoutMs": 1000})) >= Duration::from_secs(11));
        assert!(wait(json!({"host": "peer-b"})) >= host_max + Duration::from_secs(90));
        let plain: api::ThreadWaitArgs = serde_json::from_value(json!({"threadId": "t"})).unwrap();
        assert_eq!(thread_wait_guard(&plain), host_max);
    }

    #[test]
    fn circuit_key_for_call_covers_environment_usage_and_remote_update() {
        // `environment.usage`: remote host is guarded; local, omitted, and fleet rollup are not.
        let usage_remote =
            circuit_key_for_call("environment.usage", &json!({ "host": "Peer-East" }))
                .expect("remote environment.usage must produce a circuit key");
        assert_eq!(usage_remote.provider, "remote:peer-east");
        assert_eq!(usage_remote.tool, "environment.usage");

        assert!(circuit_key_for_call("environment.usage", &json!({})).is_none());
        assert!(circuit_key_for_call("environment.usage", &json!({ "host": "local" })).is_none());
        assert!(circuit_key_for_call("environment.usage", &json!({ "fleet": true })).is_none());

        // `remote_update.*`: guarded whenever scoped to a non-local target.
        for path in [
            "remote_update.status",
            "remote_update.pre_stage",
            "remote_update.apply_staged_restart",
            "remote_update.rollback",
        ] {
            let key = circuit_key_for_call(path, &json!({ "target": "Dev-Linux-1" }))
                .unwrap_or_else(|| panic!("{path} with remote target must produce a circuit key"));
            assert_eq!(key.provider, "remote_update:dev-linux-1");
            assert_eq!(key.tool, path);
        }
        assert!(circuit_key_for_call("remote_update.status", &json!({})).is_none());
        assert!(
            circuit_key_for_call("remote_update.status", &json!({ "target": "localhost" }))
                .is_none()
        );
        assert!(
            circuit_key_for_call(
                "remote_update.pre_stage",
                &json!({ "target": "bad target\n" })
            )
            .is_none()
        );
    }

    #[test]
    fn should_trip_circuit_recognizes_providers_fleet_usage_and_remote_update_outages() {
        for reason in [
            "provider_unavailable",
            "providers_unavailable",
            "fleet_unavailable",
            "remote_host_unreachable",
            "remote_hosts_unavailable",
            "transfer_failed",
            "coordinator_closed",
        ] {
            let res = SurfaceResult::err(ErrorCode::Unavailable, reason, "simulated outage", true);
            assert!(
                should_trip_circuit(&res),
                "expected should_trip_circuit to return true for '{reason}'"
            );
        }

        for reason in [
            "permission_denied",
            "not_supported",
            "timeout",
            "storage_failed",
            "invalid_params",
        ] {
            let res = SurfaceResult::err(ErrorCode::Unavailable, reason, "non-outage", false);
            assert!(
                !should_trip_circuit(&res),
                "expected should_trip_circuit to return false for '{reason}'"
            );
        }
    }
}

#[cfg(test)]
mod tests;

#[cfg(test)]
mod core_signature_tests {
    use super::*;

    #[test]
    fn core_signature_paths_exclude_unavailable_paths_and_fit_budget() {
        for unavailable in [
            "thread.unwatch",
            "pull_request.watch",
            "pull_request.unwatch",
        ] {
            assert!(
                !CORE_SIGNATURE_PATHS.contains(&unavailable),
                "{unavailable} must not be listed in CORE_SIGNATURE_PATHS until implemented"
            );
        }
        let sigs = core_signatures(registry());
        assert_eq!(sigs.len(), CORE_SIGNATURE_PATHS.len());
        let added = format!("\nCommon paths: {}", sigs.join(" "));
        assert!(
            added.encode_utf16().count() <= 1500,
            "common paths exceeded 1500 UTF-16 budget: {}",
            added.encode_utf16().count()
        );
    }

    #[test]
    fn html_preview_is_blocked_in_plan_even_with_read_effect() {
        assert!(!plan_mode_allows_path(
            "html.preview",
            &json!({"effect":"read"})
        ));
    }

    #[test]
    fn plan_mode_blocks_every_non_read_listed_path_except_explicit_allowlist() {
        const EXPLICIT_NON_READ_ALLOWLIST: &[&str] = &[
            "code.run",
            "request.ask",
            "decision.escalate",
            "origin.report",
            "thread.report_result",
            "user.send",
            "thread.start",
            "task.create",
            "thread.launch",
            "thread.fork",
        ];
        let mut checked_reads = 0usize;
        let mut checked_blocked = 0usize;
        for entry in registry() {
            let path = entry["path"].as_str().expect("registry path");
            let effect = entry["effect"].as_str().expect("registry effect");
            let allowed = plan_mode_allows_path(path, entry);
            if path == "html.preview" {
                assert!(!allowed, "preview scripts may send public network requests");
                checked_blocked += 1;
            } else if effect == "read" {
                assert!(
                    allowed,
                    "read-only path {path} must stay allowed in Plan mode"
                );
                checked_reads += 1;
            } else if EXPLICIT_NON_READ_ALLOWLIST.contains(&path) {
                assert!(
                    allowed,
                    "allowlisted path {path} must reach its dedicated Plan-mode handler"
                );
            } else {
                assert!(
                    !allowed,
                    "non-read path {path} (effect={effect}) must be blocked by Plan mode guard"
                );
                checked_blocked += 1;
            }
        }
        assert!(
            checked_reads >= 40,
            "expected >=40 read paths, saw {checked_reads}"
        );
        assert!(
            checked_blocked >= 60,
            "expected >=60 blocked write/destructive paths, saw {checked_blocked}"
        );
        // Spot-check every concrete bypass called out in security review.
        for must_block in [
            "terminal.open",
            "terminal.write",
            "terminal.clear",
            "terminal.restart",
            "terminal.close",
            "screen.run",
            "computer_use.request",
            "computer_use.update",
            "device.open",
            "device.close",
            "workspace.write",
            "worktree.handoff",
            "worktree.remove",
            "worktree.cleanup",
            "thread.send",
            "thread.send_attachments",
            "thread.merge_back",
            "thread.interrupt",
            "thread.stop",
            "thread.organize",
            "thread.resend",
            "pull_request.link",
            "html.render",
            "bot.notes_change",
            "bot.wait_until",
            "bot.cancel_wait",
            "ssh.thread_launch",
            "ssh.host_add",
            "ssh.host_forget",
            "remote_update.pre_stage",
            "remote_update.apply_staged_restart",
            "remote_update.rollback",
            "decision.request",
        ] {
            let entry =
                entry(must_block).unwrap_or_else(|| panic!("missing registry entry {must_block}"));
            assert!(
                !plan_mode_allows_path(must_block, entry),
                "{must_block} must be blocked in Plan mode"
            );
        }
    }

    #[test]
    fn signature_shows_all_keys_for_normal_schemas_and_preserves_oversized_keys() {
        let launch = entry("thread.launch").expect("thread.launch registered");
        let sig = signature(launch);
        assert!(
            !sig.contains("..."),
            "normal schema signature must not truncate optional keys: {sig}"
        );
        assert!(sig.contains(":workspaceStrategy?"), "{sig}");
        assert!(sig.contains(":reportDelivery?"), "{sig}");

        let mut oversized = launch.clone();
        oversized["inputSchema"]["properties"]["é".repeat(800)] = json!({"type": "string"});
        assert!(
            signature(&oversized).len() > 1500,
            "oversized key must remain visible so signature budget validation catches it"
        );
    }

    #[test]
    fn pull_request_aliases_resolve_to_canonical_paths() {
        for (alias, canonical) in [
            ("link_pull_request", "pull_request.link"),
            ("list_thread_pull_requests", "pull_request.list"),
            ("watch_pull_request", "pull_request.watch"),
            ("unwatch_pull_request", "pull_request.unwatch"),
        ] {
            let found = entry(alias).unwrap_or_else(|| panic!("missing alias {alias}"));
            assert_eq!(found["path"], canonical);
        }
    }
}
