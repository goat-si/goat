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
pub mod asked_items;
pub use goat2_host_ports::mcp::cell_recover;
pub mod circuit_breaker;
pub use goat2_host_ports::mcp::code_mode;
mod code_cell_images;
pub(crate) mod code_run;
pub mod control_extended;
mod describe;
pub mod device_dispatch;
pub mod events;
pub mod exec_approval_gate;
// The argument types of these host-backed files live in goat2-host-ports; their handlers (and
// `host_status`) stay in goat2-host (PART_HOT Wave 2 W2-mcp).
use goat2_host_ports::mcp::{docs, environment};
pub mod extra_dispatch;
pub mod launch_lines;
pub mod media_gen;
pub(crate) use goat2_host_ports::mcp::outbound;
pub mod outbound_upload_guard;
pub mod part5_ops;
pub mod pending_request;
pub mod private_inference_guard;
pub mod process_supervisor;
pub mod safety_gate;
pub mod stdio_pool;
pub mod storage_ops;
pub mod thread_search;
pub mod tool_approval_policy;
pub(crate) use goat2_host_ports::mcp::workspace_path;
use goat2_host_ports::mcp::{remote_dispatch, schedule};
mod aside_connection;
mod aside_turn;
mod call_pipeline;
#[cfg(test)]
mod circuit_breaker_wiring_tests;
mod circuit_guard;
#[cfg(test)]
mod core_signature_tests;
mod fence_rules;
mod handlers;
mod http;
mod listen_sessions;
mod listing;
mod outside_client;
mod saved_output;
mod server_handler;
mod status_batch;
mod tasks_protocol;
mod thread_links;
pub(crate) use circuit_guard::circuit_key_for_call;
#[cfg(test)]
use circuit_guard::should_trip_circuit;
use circuit_guard::{
    CircuitGuardedService, check_input_loop, circuit_open_result, run_guarded_call,
    settle_circuit_permit,
};
use handlers::{PLAN_MODE_ASK_REPORT_PATHS, compact_signature, dispatch};
pub use handlers::{brain_fenced_path, plan_mode_allows_path};
#[cfg(all(test, unix))]
use http::router_with_service;
pub use http::{router, router_with_challenge_store, router_with_circuit_breaker};
pub(super) use listen_sessions::ListenSessionTracker;
use listen_sessions::{
    LISTEN_AUTH_RECHECK_INTERVAL, MAX_REPLY_SUBSCRIPTIONS, REPLIES_RESOURCE_DESCRIPTION,
    recv_any_watch, replies_grant, replies_thread, surface_to_mcp,
};
#[cfg(test)]
use listen_sessions::{MAX_LISTEN_SESSIONS_HOST, MAX_LISTEN_SESSIONS_PER_CALLER};
#[cfg(test)]
use listing::{CORE_SIGNATURE_PATHS, PINNED_OPTIONALS, core_signatures};
use listing::{always_load_meta, listed_tools};
#[cfg(test)]
use outside_client::thread_wait_guard;
pub(crate) use outside_client::{
    OUTSIDE_CLIENT_THREAD_REQUIRED_REASON, check_outside_client_policy,
};
use outside_client::{
    redact_surface_result_client_tokens, scope_spawned_caller_context, thread_wait_guard_for,
};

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
use outbound::{mcp_result_max_bytes, uses_write_receipt_cap};
use saved_output::PrivateThreads;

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
    "pull_request.create",
    "terminal.read",
    "workspace.read",
    "workspace.search",
    // Directory entries can contain attacker-controlled file names.
    "workspace.list",
    // Patch text and file names originate in the repository.
    "thread.diff",
    // Symbol names, signatures and file names originate in the repository.
    "repo.map",
    // External MCP server notifications and event payloads originate from external servers.
    "mcp.events",
    // Dynamic workflow script stdout/stderr originate from executed workspace scripts.
    "workflow.run",
    // The headers and the body are whatever the called site answered.
    "secret.fetch",
];

pub(crate) fn is_untrusted_output_path(path: &str) -> bool {
    // Installed apps are written by strangers, and so are their names and answers.
    UNTRUSTED_OUTPUT_PATHS.contains(&path) || goat2_host_ports::mcp::goat_apps::handles(path)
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
    /// Injectable MCP event bus for `goat://mcp/events*` Push subscriptions and resource reads.
    pub(super) event_bus: Arc<events::McpEventBus>,
    /// Exec approval, ceiling, reviewer sanitization, and concurrency gate.
    pub(super) exec_approval_gate: Arc<exec_approval_gate::McpExecApprovalGate>,
    /// Threads whose code cells may hold an answer that stays out of files.
    private_threads: PrivateThreads,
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
    // A write gate opened a card, so nothing ran: the same call runs once a person answered.
    if let SurfaceResult::NeedsHuman { handoff, .. } = result
        && handoff.kind == "approval"
        && goat2_host_ports::grants::is_grant_request(&handoff.handoff_id.as_str().into())
    {
        return Settle::Release;
    }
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

fn outcome_unknown(path: &str) -> SurfaceResult {
    let message = if path == "pull_request.create" {
        "Creation may have succeeded. Check pull_request.list with scope search, relation all and the base owner/name in repositories. Inspect the forge if unconfirmed. Do not resend with a new clientRequestId."
    } else if path.starts_with("cloud.") {
        "The step may have happened, and a started session costs money. Look with cloud.status before anything else, and do not send it again with a new clientRequestId before that."
    } else {
        "The original call did not complete"
    };
    SurfaceResult::err(ErrorCode::UnknownOutcome, "outcome_unknown", message, false)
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

    /// Puts a short name in the place of each id of a turn in arguments. True when there was one.
    ///
    /// Arguments are compared: as keys for repeats, names, paths, and by other MCP servers in fields GOAT does not know.
    /// So two ids never become equal and one id always gives the same name, also after a restart. The name comes from a
    /// hash with the secret of the store of keys. It names no turn, and it fits where the longer id did.
    fn replace_turns(&self, args: &mut Value) -> bool {
        goat2_engine_api::goat_turn::replace_goat_turns(args, &|id| {
            static THIS_START: std::sync::LazyLock<String> =
                std::sync::LazyLock::new(|| uuid::Uuid::new_v4().simple().to_string());
            let hash = match self.keys() {
                Keys::Durable(store) => store.digest(&json!({ "goatTurn": id })),
                Keys::Memory | Keys::Unavailable => {
                    keys::hex_digest(THIS_START.as_bytes(), id.as_bytes())
                }
            };
            format!("turnref-{}", &hash[..24])
        })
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
            event_bus: Arc::clone(events::global_mcp_event_bus()),
            exec_approval_gate: Arc::new(exec_approval_gate::McpExecApprovalGate::new()),
            host,
            reservations: Arc::new(Mutex::new(HashMap::new())),
            private_threads: PrivateThreads::default(),
            #[cfg(test)]
            producer_entry: None,
        }
    }

    /// Access the MCP service's exec approval, ceiling, reviewer sanitization, and concurrency gate.
    pub fn exec_approval_gate(&self) -> &Arc<exec_approval_gate::McpExecApprovalGate> {
        &self.exec_approval_gate
    }

    /// Replace the MCP event bus on this service (for isolated multi-host tests).
    pub fn with_event_bus(mut self, bus: Arc<events::McpEventBus>) -> Self {
        self.event_bus = bus;
        self
    }

    // discipline-allow: suppression-reason moved unchanged within mcp/mod.rs (R3-SPLIT-HOST-CORE-MCP-MOD)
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
        let _busy = self.host.call_busy(); // SB-06: the host's stall ticker runs while calls do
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
        let args = match status_batch::reads(path, args) {
            status_batch::Reads::One(args) => args,
            status_batch::Reads::Many(reads) => {
                let caller = &caller;
                let answer = status_batch::run(breaker, reads, |args| {
                    dispatch(
                        self,
                        caller,
                        screen_capable,
                        code_mode_exposed,
                        path,
                        args,
                        e,
                    )
                });
                return (answer.await, None);
            }
        };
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
        mut args: Value,
    ) -> SurfaceResult {
        // Every call passes here, those of code cells included, before anything is stored or sent on.
        self.replace_turns(&mut args);
        let (path, mut args) = goat2_host_ports::mcp::goat_apps::one_path(path, args);
        if let Err(refused) = thread_links::resolve(path, &mut args) {
            return *refused;
        }
        let outside_client = grant.client.clone();
        let aside_token = (grant.aside_turn.as_ref()).map(|turn| turn.client_token_id.clone());
        let (reader, asked) = (grant.clone(), args.clone());
        let run = self.call_inner(breaker, grant, path, args);
        let run = crate::auth::ACTIVE_ASIDE_TOKEN.scope(aside_token, run);
        let mut result = crate::auth::ACTIVE_OUTSIDE_CLIENT
            .scope(outside_client, run)
            .await;
        // Every answer passes here, replays and code cells' own calls included. The two containers
        // return what their inner calls already had screened.
        let path = entry(path).and_then(|e| e["path"].as_str()).unwrap_or(path);
        if let SurfaceResult::Ok { value, .. } = &mut result
            && !matches!(path, "surface.call" | "code.run")
        {
            let whole = std::mem::take(value);
            *value = (self.host)
                .screen_tool_result(&reader, path, &asked, whole)
                .await;
            aside_turn::note_hidden_text(path, value);
        }
        redact_surface_result_client_tokens(&mut result);
        remote_mcp_policy::redact_surface_result_remote_tokens(&mut result);
        result
    }
}
#[cfg(test)]
mod tests;
