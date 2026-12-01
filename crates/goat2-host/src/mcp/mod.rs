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
        CallToolRequestParams, CallToolResponse, CallToolResult, ContentBlock, ListToolsResult,
        PaginatedRequestParams, ServerCapabilities, ServerConfig, Tool,
    },
    service::{RequestContext, RoleServer},
    transport::streamable_http_server::{
        StreamableHttpServerConfig, StreamableHttpService, session::never::NeverSessionManager,
    },
};
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, HashMap},
    sync::{Arc, OnceLock},
};
use tokio::sync::{Mutex, watch};

mod catalog;
pub mod code_mode;
pub(crate) mod code_run;
pub(crate) mod host_status;
pub mod remote_dispatch;
pub(crate) mod workspace_path;
fn registry() -> &'static Vec<Value> {
    static VALUE: OnceLock<Vec<Value>> = OnceLock::new();
    VALUE.get_or_init(|| {
        let mut entries = catalog::load(catalog::SOURCES).expect("valid embedded registry");
        let screen = entries
            .iter_mut()
            .find(|e| e["path"] == "screen.run")
            .expect("registry has screen.run");
        // The contracts generator is the single owner of the public request schema.
        screen["inputSchema"] =
            goat2_contracts::codegen::schema_value::<goat2_contracts::ScreenRunRequest>();
        let code = entries
            .iter_mut()
            .find(|e| e["path"] == "code.run")
            .expect("registry has code.run");
        code["inputSchema"] =
            goat2_contracts::codegen::schema_value::<goat2_contracts::CodeRunRequest>();
        for e in &mut entries {
            if e["effect"].as_str().is_some_and(|eff| eff != "read")
                && e["capability"].as_str().is_some_and(|cap| cap != "none")
            {
                e["requiresApproval"] = json!(true);
            }
        }
        entries
    })
}
fn entry(name: &str) -> Option<&'static Value> {
    registry().iter().find(|e| {
        e["path"] == name
            || e["name"] == name
            || e["path"]
                .as_str()
                .is_some_and(|p| format!("goat_{}", p.replace('.', "_")) == name)
            || e["aliases"]
                .as_array()
                .is_some_and(|a| a.iter().any(|v| v == name))
    })
}
/// Whether this host's agent surface lists `path` (registry and catalog; core::instructions).
pub(crate) fn listed(path: &str) -> bool {
    registry().iter().any(|e| e["path"] == path)
}
fn described(e: &Value, detail: &str, path: bool) -> Value {
    if detail == "full" && path {
        return e.clone();
    }
    let mut result = json!({"path":e["path"], "name":e["name"], "summary":e["summary"]});
    if detail != "names" {
        for key in ["effect", "requires", "description", "requiresApproval"] {
            if let Some(value) = e.get(key) {
                result[key] = value.clone();
            }
        }
        result["signature"] = json!(signature(e));
        if path {
            for key in ["guide", "examples"] {
                if let Some(value) = e.get(key) {
                    result[key] = value.clone();
                }
            }
        }
    }
    result
}
fn version() -> String {
    catalog::fingerprint(catalog::SOURCES)
}
fn visible_in_describe(e: &Value, screen_capable: bool, code_mode_exposed: bool) -> bool {
    let p = e["path"].as_str().unwrap_or("");
    (screen_capable || p != "screen.run") && (code_mode_exposed || p != "code.run")
}
fn nearest(name: &str, screen_capable: bool, code_mode_exposed: bool) -> Vec<&'static str> {
    let first = name.split(['.', '_']).next().unwrap_or("");
    registry()
        .iter()
        .filter(|e| visible_in_describe(e, screen_capable, code_mode_exposed))
        .filter_map(|e| e["path"].as_str())
        .filter(|p| !first.is_empty() && p.contains(first))
        .take(3)
        .collect()
}
fn describe(args: &Value, screen_capable: bool, code_mode_exposed: bool) -> SurfaceResult {
    let entries = registry();
    let detail = args
        .get("detail")
        .and_then(Value::as_str)
        .unwrap_or("summary");
    if !["names", "summary", "full"].contains(&detail) {
        return invalid(entry("surface.describe").unwrap(), "Invalid detail".into());
    }
    if let Some(paths) = args.get("paths").and_then(Value::as_array) {
        let mut found = Vec::new();
        let mut missing = Vec::new();
        for p in paths {
            if let Some(s) = p.as_str() {
                if let Some(e) =
                    entry(s).filter(|e| visible_in_describe(e, screen_capable, code_mode_exposed))
                {
                    if !found.iter().any(|found: &Value| found["path"] == e["path"]) {
                        found.push(described(e, detail, true));
                    }
                } else {
                    missing.push(
                        json!({"path":s,"nearest":nearest(s, screen_capable, code_mode_exposed)}),
                    );
                }
            }
        }
        return SurfaceResult::ok(json!({"depth":"paths","entries":found,"missing":missing}));
    }
    if detail == "full" && (args.get("query").is_some() || args.get("path").is_none()) {
        return invalid(entry("surface.describe").unwrap(), "detail \"full\" describes paths: pass one as path, such as \"thread.send\", or up to 10 as paths, without query.".into());
    }
    if let Some(q) = args.get("query").and_then(Value::as_str) {
        let words: Vec<_> = q.split_whitespace().map(str::to_lowercase).collect();
        let mut matches = Vec::new();
        for e in entries {
            if !visible_in_describe(e, screen_capable, code_mode_exposed) {
                continue;
            }
            if let Some(resource) = args.get("path").and_then(Value::as_str)
                && e["path"]
                    .as_str()
                    .is_none_or(|p| p.split('.').next() != Some(resource))
            {
                continue;
            }
            let aliases = e["aliases"]
                .as_array()
                .map(|a| {
                    a.iter()
                        .filter_map(Value::as_str)
                        .collect::<Vec<_>>()
                        .join(" ")
                })
                .unwrap_or_default();
            let text = format!(
                "{} {} {} {} {} {}",
                e["path"], e["name"], aliases, e["summary"], e["description"], e["guide"]
            )
            .to_lowercase();
            let matched: Vec<_> = words
                .iter()
                .filter(|w| text.contains(w.as_str()))
                .cloned()
                .collect();
            let exact = e["path"]
                .as_str()
                .is_some_and(|p| p.eq_ignore_ascii_case(q))
                || e["name"]
                    .as_str()
                    .is_some_and(|p| p.eq_ignore_ascii_case(q))
                || e["aliases"].as_array().is_some_and(|a| {
                    a.iter()
                        .filter_map(Value::as_str)
                        .any(|p| p.eq_ignore_ascii_case(q))
                });
            if exact || !matched.is_empty() {
                let mut x = described(e, detail, false);
                x["match"] = json!(if exact {
                    "exact"
                } else if matched.len() == words.len() {
                    "all"
                } else {
                    "partial"
                });
                x["matchedWords"] = json!(matched);
                matches.push(x);
            }
        }
        let mode = if matches.iter().any(|e| e["match"] == "exact") {
            "exact"
        } else if matches.iter().any(|e| e["match"] == "all") {
            "all"
        } else if matches.is_empty() {
            "none"
        } else {
            "partial"
        };
        matches.retain(|e| e["match"] == mode);
        let total = matches.len();
        let limit = args
            .get("limit")
            .and_then(Value::as_u64)
            .unwrap_or(10)
            .clamp(1, 50) as usize;
        let offset = if let Some(cursor) = args.get("cursor").and_then(Value::as_str) {
            let Ok(c) = serde_json::from_str::<Value>(cursor) else {
                return invalid(
                    entry("surface.describe").expect("registry entry"),
                    "Invalid cursor".into(),
                );
            };
            if c["version"] != version()
                || c["query"] != q
                || c["path"] != args.get("path").cloned().unwrap_or(Value::Null)
            {
                return invalid(
                    entry("surface.describe").expect("registry entry"),
                    "Cursor belongs to another search".into(),
                );
            }
            match c["offset"].as_u64().and_then(|n| usize::try_from(n).ok()) {
                Some(n) if n < total => n,
                _ => {
                    return invalid(
                        entry("surface.describe").expect("registry entry"),
                        "Invalid cursor offset".into(),
                    );
                }
            }
        } else {
            0
        };
        let page: Vec<_> = matches.into_iter().skip(offset).take(limit).collect();
        let next = offset + page.len();
        let mut result = json!({"depth":"search","surfaceVersion":version(),"query":q,"mode":mode,"returned":page.len(),"total":total,"truncated":next<total,"entries":page});
        if next < total {
            result["nextCursor"] = json!(
                json!({"version":version(),"query":q,"path":args.get("path"),"offset":next})
                    .to_string()
            );
        }
        return SurfaceResult::ok(result);
    }
    if let Some(path) = args.get("path").and_then(Value::as_str) {
        if let Some(e) =
            entry(path).filter(|e| visible_in_describe(e, screen_capable, code_mode_exposed))
        {
            return SurfaceResult::ok(json!({"depth":"path","entry":described(e, detail, true)}));
        }
        let selected: Vec<_> = entries
            .iter()
            .filter(|e| {
                if !visible_in_describe(e, screen_capable, code_mode_exposed) {
                    return false;
                }
                e["path"]
                    .as_str()
                    .is_some_and(|p| p.split('.').next() == Some(path))
            })
            .collect();
        if selected.is_empty() {
            return SurfaceResult::err(
                ErrorCode::NotFound,
                "unknown_path",
                format!(
                    "No GOAT path or tool is named {path}. Search with goat_describe {{ query }}."
                ),
                false,
            );
        }
        let selected: Vec<_> = selected
            .into_iter()
            .map(|e| described(e, detail, false))
            .collect();
        return SurfaceResult::ok(json!({"depth":"resource","resource":path,"entries":selected}));
    }
    let mut resources: BTreeMap<&str, Vec<&str>> = BTreeMap::new();
    for e in entries {
        if !visible_in_describe(e, screen_capable, code_mode_exposed) {
            continue;
        }
        if let Some((r, v)) = e["path"].as_str().and_then(|s| s.split_once('.')) {
            resources.entry(r).or_default().push(v);
        }
    }
    let resources: Vec<_> = resources
        .into_iter()
        .map(|(r, v)| json!({"resource":r,"verbs":v}))
        .collect();
    SurfaceResult::ok(
        json!({"depth":"surface","surfaceVersion":version(),"resources":resources,"next":"Pass a resource, path, paths, or query to goat_describe."}),
    )
}

mod failure_classes;
pub(crate) mod key_domains;
mod operations;
// Unused on Windows, where keyed outcomes stay memory-only (lane E decision).
#[cfg_attr(windows, allow(dead_code))]
pub mod keys;
use keys::{Keys, now_ms};

type Reservation = (Value, watch::Receiver<Option<SurfaceResult>>);
type Reservations = Arc<Mutex<HashMap<(String, String, String), Reservation>>>;
#[derive(Clone)]
struct Service {
    host: Arc<dyn McpHost>,
    /// Keyed calls of this host start that are still running or just answered (waiters).
    reservations: Reservations,
    /// Keyed outcomes kept across restarts, for a host that has no store of its own (tests);
    /// otherwise each keyed call asks the host, so a store that opens later is used (review P2).
    own_keys: Keys,
    operations: operations::OperationRegistry,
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
        #[cfg(test)]
        producer_entry: None,
    };
    router_with_service_and_challenges(host, server, challenges, require_challenge)
}

#[cfg(test)]
fn router_with_service(host: Arc<dyn McpHost>, server: Service) -> Router {
    router_with_service_and_challenges(
        host,
        server,
        Arc::new(crate::http_guard::McpChallengeStore::new()),
        crate::http_guard::require_mcp_challenge_from_env(),
    )
}

fn router_with_service_and_challenges(
    host: Arc<dyn McpHost>,
    server: Service,
    challenges: Arc<crate::http_guard::McpChallengeStore>,
    require_challenge: bool,
) -> Router {
    let service = StreamableHttpService::new(
        move || Ok(server.clone()),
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
fn signature(e: &Value) -> String {
    let schema = &e["inputSchema"];
    let required = schema["required"].as_array();
    let mut s = format!("({}", e["path"].as_str().unwrap_or(""));
    if let Some(props) = schema["properties"].as_object() {
        for k in props.keys() {
            let needed = required.is_some_and(|r| r.contains(&json!(k)));
            s.push_str(&format!(" :{k}{}", if needed { "" } else { "?" }));
        }
    }
    s.push(')');
    s
}
fn invalid(e: &Value, message: String) -> SurfaceResult {
    let mut err =
        api::SurfaceError::new(ErrorCode::InvalidRequest, "invalid_params", message, false);
    err.details = Some(json!({"expectedSignature":signature(e)}));
    err.into()
}
macro_rules! decode {
    ($args:expr,$entry:expr,$ty:ty) => {
        match serde_json::from_value::<$ty>($args.clone()) {
            Ok(v) => v,
            Err(e) => return invalid($entry, e.to_string()),
        }
    };
}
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
            host.project_list(caller, decode!(args, e, goat2_contracts::ProjectListInput))
                .await
        }
        "provider.list" => {
            let mut a = decode!(args, e, api::ProviderListArgs);
            a.search = a.search.map(|s| s.trim().to_owned());
            host.provider_list(caller, a).await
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
            host.thread_read(caller, decode!(args, e, api::ThreadReadArgs))
                .await
        }
        "thread.list" => {
            host.thread_list(caller, decode!(args, e, api::ThreadListArgs))
                .await
        }
        "thread.wait" => {
            let a = decode!(args, e, api::ThreadWaitArgs);
            if a.timeout_ms.is_some_and(|n| n > 60000) {
                return invalid(e, "timeoutMs exceeds 60000".into());
            }
            match tokio::time::timeout(
                std::time::Duration::from_secs(60),
                host.thread_wait(caller, a),
            )
            .await
            {
                Ok(result) => result,
                Err(_) => SurfaceResult::err(
                    ErrorCode::Timeout,
                    "wait_timeout",
                    "Thread wait exceeded 60 seconds",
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
        "surface.describe" => describe(&args, screen_capable, code_mode_exposed),
        "html.render" => {
            host.html_render(caller, decode!(args, e, api::HtmlRenderArgs))
                .await
        }
        "bot.notes_read" => {
            host.bot_notes_read(caller, decode!(args, e, api::BotNotesReadArgs))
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
        _ => SurfaceResult::err(
            ErrorCode::InvalidRequest,
            "unknown_path",
            "Unknown path",
            false,
        ),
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

    #[allow(clippy::too_many_arguments)]
    async fn execute(
        &self,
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
            let svc = self.clone();
            let path = path.to_owned();
            let principal = caller.thread_id.to_string();
            return self
                .operations
                .start(kind, &principal, self.host.clone(), settled, async move {
                    dispatch(
                        &svc,
                        &caller,
                        screen_capable,
                        code_mode_exposed,
                        &path,
                        args,
                        e,
                    )
                    .await
                })
                .await;
        }
        (
            dispatch(
                self,
                &caller,
                screen_capable,
                code_mode_exposed,
                path,
                args,
                e,
            )
            .await,
            None,
        )
    }
    async fn call(&self, grant: McpGrant, path: &str, args: Value) -> SurfaceResult {
        #[cfg(test)]
        let selected = self
            .producer_entry
            .filter(|e| e["path"] == path || e["name"] == path)
            .or_else(|| entry(path));
        #[cfg(not(test))]
        let selected = entry(path);
        let Some(e) = selected else {
            return SurfaceResult::err(
                ErrorCode::InvalidRequest,
                "unknown_path",
                "Unknown path",
                false,
            );
        };
        let path = e["path"].as_str().unwrap_or("");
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
                serde_json::from_value::<goat2_contracts::ProjectListInput>(args.clone())
                    .map(|_| ())
            }
            "provider.list" => {
                serde_json::from_value::<api::ProviderListArgs>(args.clone()).map(|_| ())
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
            "thread.list" => {
                serde_json::from_value::<api::ThreadListArgs>(args.clone()).map(|_| ())
            }
            "thread.wait" => {
                serde_json::from_value::<api::ThreadWaitArgs>(args.clone()).map(|_| ())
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
            _ => Ok(()),
        };
        if let Err(err) = valid {
            let message = if path == "screen.run" {
                "invalid screen run arguments".into()
            } else if path == "code.run" {
                "invalid code run arguments".into()
            } else {
                err.to_string()
            };
            return invalid(e, message);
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
        if (path == "thread.organize" || path == "project.create" || path == "project.update")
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
            if !decoded.dry_run {
                return SurfaceResult::err(
                    ErrorCode::Unavailable,
                    "not_available",
                    "Worktree removal is not available yet",
                    false,
                );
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
            _ => {}
        }
        let caller = match self.host.caller(&grant).await {
            Ok(c) => c,
            Err(err) => return err.into(),
        };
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
            return code_run::execute_code_run(self, grant, &caller, request).await;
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
        ) {
            let target = if path == "machine.trust" {
                let decoded: api::MachineTrustArgs =
                    serde_json::from_value(args.clone()).expect("decoded");
                Some(format!("{}:{}", decoded.pen_node_id, decoded.device_id))
            } else {
                None
            };
            if let Err(result) = self
                .host
                .authorize_control_write(&caller, path, target.as_deref())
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
                || !valid_id(decoded.run_id.as_str())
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
            let Some(nested) = args.get("path").and_then(Value::as_str) else {
                return invalid(e, "Missing path".into());
            };
            return Box::pin(self.call(
                grant,
                nested,
                args.get("args").cloned().unwrap_or_else(|| json!({})),
            ))
            .await;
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
        if e["idempotency"] == "key"
            && let Some(id) = args.get("clientRequestId").and_then(Value::as_str)
        {
            let key = keys::key_for(caller.thread_id.as_str(), path, id);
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
                let (result, operation) = svc
                    .execute(
                        caller,
                        screen_capable,
                        code_mode_exposed,
                        &path,
                        args,
                        e,
                        Some(settled.clone()),
                    )
                    .await;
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
        self.execute(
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
fn core_signatures(entries: &[Value]) -> Vec<String> {
    const PATHS: &[&str] = &[
        "thread.read",
        "thread.send",
        "thread.status",
        "thread.list",
        "thread.search",
        "thread.wait",
        "thread.unwatch",
        "thread.launch",
        "thread.interrupt",
        "thread.report_result",
        "task.create",
        "task.read",
        "task.cancel",
        "origin.report",
        "pull_request.link",
        "pull_request.watch",
        "pull_request.unwatch",
        "pull_request.list",
        "review_findings.record",
        "host.status",
        "provider.list",
        "ssh.thread_launch",
        "schedule.create",
        "computer_use.request",
        "decision.request",
        "handoff.create",
    ];
    PATHS
        .iter()
        .filter_map(|path| entries.iter().find(|e| e["path"] == *path))
        .map(signature)
        .collect()
}
impl ServerHandler for Service {
    fn get_info(&self) -> ServerConfig {
        {
            let mut info = ServerConfig::default();
            info.capabilities = ServerCapabilities::builder().enable_tools().build();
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
            self.host
                .record_mcp_initialize(grant, client_name.as_deref(), has_native);
        }
        ctx.peer.set_peer_info(request.clone());
        self.negotiate_initialize(&request)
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
            Some(g) => self.host.resolve_code_mode_exposed(g).await,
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
                        Tool::new(
                            e["name"].as_str().unwrap_or("").to_owned(),
                            e["description"].as_str().unwrap_or("").to_owned(),
                            e["inputSchema"].as_object().cloned().unwrap_or_default(),
                        )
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
                        Tool::new(
                            e["name"].as_str().unwrap_or("").to_owned(),
                            e["description"].as_str().unwrap_or("").to_owned(),
                            e["inputSchema"].as_object().cloned().unwrap_or_default(),
                        )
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
        let max_bytes = mcp_result_max_bytes(grant.driver_kind.as_deref());
        let args = Value::Object(req.arguments.unwrap_or_default());
        let result = match entry(req.name.as_ref()).and_then(|e| e["path"].as_str()) {
            Some("screen.run") => self.call(grant, "screen.run", args).await,
            Some("code.run") => self.call(grant, "code.run", args).await,
            Some("surface.describe") => match self.host.caller(&grant).await {
                Ok(_) => {
                    let code_mode_exposed = self.host.resolve_code_mode_exposed(&grant).await;
                    describe(&args, grant.screen_capable, code_mode_exposed)
                }
                Err(e) => e.into(),
            },
            Some("surface.call") => {
                if let Some(path) = args.get("path").and_then(Value::as_str) {
                    if entry(path).is_some_and(|e| {
                        matches!(
                            e["path"].as_str(),
                            Some("surface.call" | "surface.describe")
                        )
                    }) {
                        // goat_call into goat_call or goat_describe is refused (no meta hops).
                        // screen.run stays reachable by path: Service::call applies the grant's
                        // screen binding (screen_engine_not_ready) and shares the direct call's
                        // admission, so a second hop cannot bypass it.
                        invalid(
                            entry("surface.call").unwrap(),
                            "This tool cannot run inside goat_call. Call it directly.".into(),
                        )
                    } else {
                        self.call(
                            grant,
                            path,
                            args.get("args").cloned().unwrap_or_else(|| json!({})),
                        )
                        .await
                    }
                } else {
                    invalid(
                        entry("surface.call").expect("registry has surface.call"),
                        "Missing path".into(),
                    )
                }
            }
            Some(path) => self.call(grant, path, args).await,
            None => return Err(ErrorData::invalid_params("Unknown tool", None)),
        };
        Ok(tool_result_with_cap(result, max_bytes)?.into())
    }
}

/// Default outbound byte cap for serialized MCP tool JSON payloads.
const DEFAULT_MCP_RESULT_MAX_BYTES: usize = 32 * 1024;
/// Tighter outbound byte cap for Antigravity and ACP callers to protect their tool context.
const ACP_MCP_RESULT_MAX_BYTES: usize = 8 * 1024;
/// Small responses up to this byte size keep both `content[0].text` and `structuredContent` so
/// existing MCP callers and tests stay untouched. Larger responses carry the complete capped JSON
/// in `content[0].text` (read by every MCP 2025-03-26 / 2025-06-18 client, including Pi, Claude,
/// Antigravity, Codex, and `goat2-contracts::tool_output`) and omit `structuredContent` so
/// serialized bytes are not doubled.
const STRUCTURED_CONTENT_DUPLICATE_MAX_BYTES: usize = 2 * 1024;
/// Maximum raw byte slice included in a truncated envelope's `preview` field.
const TRUNCATED_PREVIEW_MAX_BYTES: usize = 1024;
const TRUNCATED_HINT: &str =
    "Response exceeded outbound MCP byte cap; narrow the query or paginate with limit/cursor.";

fn mcp_result_max_bytes(driver_kind: Option<&str>) -> usize {
    match driver_kind {
        Some("antigravity" | "acpRegistry" | "grok" | "fx") => ACP_MCP_RESULT_MAX_BYTES,
        _ => DEFAULT_MCP_RESULT_MAX_BYTES,
    }
}

fn utf8_prefix(s: &str, max_bytes: usize) -> &str {
    if s.len() <= max_bytes {
        return s;
    }
    let mut end = max_bytes;
    while end > 0 && !s.is_char_boundary(end) {
        end -= 1;
    }
    &s[..end]
}

fn compact_cell_abort(raw: &Value, args_summary_cap: usize) -> Option<Value> {
    let obj = raw.as_object()?;
    let mut out = serde_json::Map::new();
    for key in ["journalId", "lineageId", "completedCount"] {
        if let Some(v) = obj.get(key) {
            out.insert(key.to_owned(), v.clone());
        }
    }
    if let Some(keys) = obj.get("recentKeys").and_then(Value::as_array) {
        let tail: Vec<Value> = if keys.len() > crate::screen::journal::MAX_RECENT_KEYS {
            keys[keys.len() - crate::screen::journal::MAX_RECENT_KEYS..].to_vec()
        } else {
            keys.clone()
        };
        if !tail.is_empty() {
            out.insert("recentKeys".to_owned(), Value::Array(tail));
        }
    }
    if let Some(ids) = obj.get("possiblyLandedCallIds").and_then(Value::as_array)
        && !ids.is_empty()
    {
        out.insert(
            "possiblyLandedCallIds".to_owned(),
            Value::Array(ids.clone()),
        );
    }
    if let Some(blocked) = obj.get("blockedCall").and_then(Value::as_object) {
        let mut b = serde_json::Map::new();
        for key in ["stepIndex", "path", "line"] {
            if let Some(v) = blocked.get(key) {
                b.insert(key.to_owned(), v.clone());
            }
        }
        if let Some(summary) = blocked.get("argsSummary").and_then(Value::as_str)
            && args_summary_cap > 0
        {
            b.insert(
                "argsSummary".to_owned(),
                Value::String(utf8_prefix(summary, args_summary_cap).to_owned()),
            );
        }
        out.insert("blockedCall".to_owned(), Value::Object(b));
    }
    Some(Value::Object(out))
}

fn compact_handoff(raw: &Value, title_cap: usize) -> Option<Value> {
    let obj = raw.as_object()?;
    let mut out = serde_json::Map::new();
    for key in ["handoffId", "kind", "state", "expiresAt", "targetPath"] {
        if let Some(v) = obj.get(key) {
            out.insert(key.to_owned(), v.clone());
        }
    }
    if let Some(title) = obj.get("title").and_then(Value::as_str) {
        out.insert(
            "title".to_owned(),
            Value::String(utf8_prefix(title, title_cap).to_owned()),
        );
    }
    Some(Value::Object(out))
}

fn build_truncated_envelope(
    value: &Value,
    original_bytes: usize,
    max_bytes: usize,
    preview: &str,
) -> Value {
    let status = value.get("status").and_then(Value::as_str).unwrap_or("ok");
    let mut out = json!({
        "status": status,
        "truncated": true,
        "originalBytes": original_bytes,
        "maxBytes": max_bytes,
        "preview": preview,
        "hint": TRUNCATED_HINT,
    });
    if status == "error"
        && let Some(err_obj) = value.get("error").and_then(Value::as_object)
    {
        let mut preserved = serde_json::Map::new();
        for key in ["code", "reason", "retryable"] {
            if let Some(v) = err_obj.get(key) {
                preserved.insert(key.to_owned(), v.clone());
            }
        }
        if let Some(msg) = err_obj.get("message").and_then(Value::as_str) {
            preserved.insert(
                "message".to_owned(),
                Value::String(utf8_prefix(msg, 256).to_owned()),
            );
        }
        out["error"] = Value::Object(preserved);
    }
    if status == "needs_human" {
        if let Some(handoff) = value.get("handoff").and_then(|h| compact_handoff(h, 512)) {
            out["handoff"] = handoff;
        }
        if let Some(next) = value.get("next") {
            out["next"] = next.clone();
        }
        if let Some(abort) = value
            .get("cellAbort")
            .and_then(|a| compact_cell_abort(a, crate::screen::journal::MAX_ARGS_SUMMARY_BYTES))
        {
            out["cellAbort"] = abort;
        }
    }
    out
}

fn truncate_value_to_cap(value: &Value, serialized: &str, max_bytes: usize) -> Value {
    let original_bytes = serialized.len();
    let mut preview_limit = TRUNCATED_PREVIEW_MAX_BYTES.min(max_bytes / 2);
    loop {
        let preview = utf8_prefix(serialized, preview_limit);
        let candidate = build_truncated_envelope(value, original_bytes, max_bytes, preview);
        if candidate.to_string().len() <= max_bytes {
            return candidate;
        }
        if preview_limit == 0 {
            let status = value.get("status").and_then(Value::as_str).unwrap_or("ok");
            let mut minimal = json!({
                "status": status,
                "truncated": true,
                "originalBytes": original_bytes,
                "maxBytes": max_bytes,
                "hint": TRUNCATED_HINT,
            });
            if status == "needs_human" {
                if let Some(handoff) = value.get("handoff").and_then(|h| compact_handoff(h, 256)) {
                    minimal["handoff"] = handoff;
                }
                if let Some(next) = value.get("next") {
                    minimal["next"] = next.clone();
                }
                if let Some(abort) = value
                    .get("cellAbort")
                    .and_then(|a| compact_cell_abort(a, 128))
                {
                    minimal["cellAbort"] = abort;
                }
            }
            if minimal.to_string().len() <= max_bytes {
                return minimal;
            }
            let mut bare = json!({
                "status": status,
                "truncated": true,
                "originalBytes": original_bytes,
            });
            if status == "needs_human" {
                if let Some(handoff) = value.get("handoff").and_then(|h| compact_handoff(h, 128)) {
                    bare["handoff"] = handoff;
                }
                if let Some(abort) = value
                    .get("cellAbort")
                    .and_then(|a| compact_cell_abort(a, 0))
                {
                    bare["cellAbort"] = abort;
                }
            }
            return bare;
        }
        preview_limit /= 2;
    }
}

/// The MCP tool result for a surface result using the default outbound byte cap.
#[cfg_attr(not(test), allow(dead_code))]
fn tool_result(result: SurfaceResult) -> Result<CallToolResult, ErrorData> {
    tool_result_with_cap(result, DEFAULT_MCP_RESULT_MAX_BYTES)
}

/// The MCP tool result for a surface result: its JSON capped to `max_bytes` in `content[0].text`
/// (and also in `structuredContent` for small responses up to
/// `STRUCTURED_CONTENT_DUPLICATE_MAX_BYTES`, omitted for larger responses so the payload is not
/// duplicated twice on the wire), plus one image block per screenshot a screen cell returned.
/// Screenshots travel outside the JSON (never serialized) and are base64-encoded only here, at
/// the edge.
fn tool_result_with_cap(
    mut result: SurfaceResult,
    max_bytes: usize,
) -> Result<CallToolResult, ErrorData> {
    let is_error = matches!(result, SurfaceResult::Error { .. });
    let images = match &mut result {
        SurfaceResult::Ok { images, .. } => std::mem::take(images),
        _ => Vec::new(),
    };
    let mut value =
        serde_json::to_value(result).map_err(|e| ErrorData::internal_error(e.to_string(), None))?;
    let mut serialized = value.to_string();
    if serialized.len() > max_bytes {
        value = truncate_value_to_cap(&value, &serialized, max_bytes);
        serialized = value.to_string();
    }
    let keep_structured = serialized.len() <= STRUCTURED_CONTENT_DUPLICATE_MAX_BYTES;
    let mut content = vec![ContentBlock::text(serialized)];
    for image in images {
        use base64::Engine as _;
        content.push(ContentBlock::image(
            base64::engine::general_purpose::STANDARD.encode(&image.bytes),
            image.mime_type,
        ));
    }
    let mut output = CallToolResult::success(content);
    output.structured_content = keep_structured.then_some(value);
    output.is_error = Some(is_error);
    Ok(output)
}

#[cfg(test)]
mod tests;
