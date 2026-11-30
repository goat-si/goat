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

const REGISTRY: &str = include_str!("registry.json");
fn registry() -> &'static Vec<Value> {
    static VALUE: OnceLock<Vec<Value>> = OnceLock::new();
    VALUE.get_or_init(|| {
        let mut entries: Vec<Value> =
            serde_json::from_str(REGISTRY).expect("valid embedded registry");
        let screen = entries
            .iter_mut()
            .find(|e| e["path"] == "screen.run")
            .expect("registry has screen.run");
        // The contracts generator is the single owner of the public request schema.
        screen["inputSchema"] =
            goat2_contracts::codegen::schema_value::<goat2_contracts::ScreenRunRequest>();
        entries
    })
}
fn entry(name: &str) -> Option<&'static Value> {
    registry().iter().find(|e| {
        e["path"] == name
            || e["name"] == name
            || e["aliases"]
                .as_array()
                .is_some_and(|a| a.iter().any(|v| v == name))
    })
}
fn version() -> String {
    let mut h = 0x811c9dc5u32;
    for b in serde_json::to_vec(registry()).expect("registry serializes") {
        h = (h ^ u32::from(b)).wrapping_mul(0x01000193);
    }
    format!("{h:08x}")
}
fn nearest(name: &str, screen_capable: bool) -> Vec<&'static str> {
    let first = name.split(['.', '_']).next().unwrap_or("");
    registry()
        .iter()
        .filter_map(|e| e["path"].as_str())
        .filter(|p| screen_capable || *p != "screen.run")
        .filter(|p| !first.is_empty() && p.contains(first))
        .take(3)
        .collect()
}
fn describe(args: &Value, screen_capable: bool) -> SurfaceResult {
    let entries = registry();
    if let Some(paths) = args.get("paths").and_then(Value::as_array) {
        let mut found = Vec::new();
        let mut missing = Vec::new();
        for p in paths {
            if let Some(s) = p.as_str() {
                if let Some(e) = entry(s).filter(|e| screen_capable || e["path"] != "screen.run") {
                    if !found.contains(e) {
                        found.push(e.clone());
                    }
                } else {
                    missing.push(json!({"path":s,"nearest":nearest(s, screen_capable)}));
                }
            }
        }
        return SurfaceResult::ok(json!({"depth":"paths","entries":found,"missing":missing}));
    }
    if let Some(q) = args.get("query").and_then(Value::as_str) {
        let words: Vec<_> = q.split_whitespace().map(str::to_lowercase).collect();
        let mut matches = Vec::new();
        for e in entries {
            if !screen_capable && e["path"] == "screen.run" {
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
                "{} {} {} {} {}",
                e["path"], e["name"], aliases, e["summary"], e["description"]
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
                let mut x = e.clone();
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
        if let Some(e) = entry(path).filter(|e| screen_capable || e["path"] != "screen.run") {
            return SurfaceResult::ok(json!({"depth":"path","entry":e}));
        }
        let selected: Vec<_> = entries
            .iter()
            .filter(|e| {
                if !screen_capable && e["path"] == "screen.run" {
                    return false;
                }
                e["path"]
                    .as_str()
                    .is_some_and(|p| p.split('.').next() == Some(path))
            })
            .collect();
        return SurfaceResult::ok(json!({"depth":"resource","resource":path,"entries":selected}));
    }
    let mut resources: BTreeMap<&str, Vec<&str>> = BTreeMap::new();
    for e in entries {
        if !screen_capable && e["path"] == "screen.run" {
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
// Unused on Windows, where keyed outcomes stay memory-only (lane E decision).
pub(crate) mod key_domains;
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
}

/// v1 `settlementOf` (envelope.ts:393-408 @916b5ccc1b2): what happens to a keyed call's key.
#[derive(Clone, Copy, PartialEq, Eq)]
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

async fn auth(
    axum::extract::State(host): axum::extract::State<Arc<dyn McpHost>>,
    mut req: Request<Body>,
    next: Next,
) -> Result<Response, StatusCode> {
    let token = req
        .headers()
        .get(AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.strip_prefix("Bearer "))
        .ok_or(StatusCode::UNAUTHORIZED)?;
    let grant = host.grant(token).ok_or(StatusCode::UNAUTHORIZED)?;
    req.extensions_mut().insert(grant);
    Ok(next.run(req).await)
}
/// Build the authenticated streamable HTTP MCP router.
pub fn router(host: Arc<dyn McpHost>) -> Router {
    let server = Service {
        host: host.clone(),
        reservations: Arc::new(Mutex::new(HashMap::new())),
        own_keys: match host.keys() {
            Some(_) => Keys::Memory,
            None => keys::open_handle(host.data_dir()).0,
        },
    };
    let service = StreamableHttpService::new(
        move || Ok(server.clone()),
        Arc::new(NeverSessionManager::default()),
        StreamableHttpServerConfig::default()
            .with_legacy_session_mode(false)
            .with_json_response(true)
            .enforce_origin_validation(),
    );
    Router::new()
        .nest_service("/mcp", service)
        .layer(middleware::from_fn_with_state(host, auth))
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
    host: &dyn McpHost,
    caller: &api::Caller,
    path: &str,
    args: Value,
    e: &Value,
    screen_capable: bool,
) -> SurfaceResult {
    match path {
        "screen.run" => {
            let request = match serde_json::from_value::<goat2_contracts::ScreenRunRequest>(args) {
                Ok(request) => request,
                Err(_) => return invalid(e, "invalid screen run arguments".into()),
            };
            host.screen_run(caller, request).await
        }
        "thread.start" => {
            let a = decode!(args, e, api::ThreadStartArgs);
            if a.timeout_ms.is_some_and(|n| n > 60000) {
                return invalid(e, "timeoutMs exceeds 60000".into());
            }
            host.thread_start(caller, a).await
        }
        "thread.send" => {
            host.thread_send(caller, decode!(args, e, api::ThreadSendArgs))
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
        "surface.describe" => describe(&args, screen_capable),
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

    async fn call(&self, grant: McpGrant, path: &str, args: Value) -> SurfaceResult {
        let Some(e) = entry(path) else {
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
            "thread.start" => {
                serde_json::from_value::<api::ThreadStartArgs>(args.clone()).map(|_| ())
            }
            "thread.send" => {
                serde_json::from_value::<api::ThreadSendArgs>(args.clone()).map(|_| ())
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
            _ => Ok(()),
        };
        if let Err(err) = valid {
            let message = if path == "screen.run" {
                "invalid screen run arguments".into()
            } else {
                err.to_string()
            };
            return invalid(e, message);
        }
        // v1's Schema length and integer checks, before any key is reserved.
        if path == "html.render"
            && let Err(message) = serde_json::from_value::<api::HtmlRenderArgs>(args.clone())
                .map_err(|err| err.to_string())
                .and_then(|a| a.check())
        {
            return invalid(e, message);
        }
        let caller = match self.host.caller(&grant).await {
            Ok(c) => c,
            Err(err) => return err.into(),
        };
        if path == "thread.report_result" && caller.kind != goat2_contracts::ThreadKind::Worker {
            return SurfaceResult::err(
                ErrorCode::PermissionDenied,
                "worker_only",
                "Only worker threads can report results",
                false,
            );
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
        if (path == "thread.start" || path == "thread.wait")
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
            tokio::spawn(async move {
                // An earlier start may have kept this key's outcome.
                // One store for the whole call: the reservation and the settlement.
                let keys = svc.keys();
                let early = match &keys {
                    Keys::Memory => None,
                    Keys::Unavailable => Some(storage_failed()),
                    Keys::Durable(store) => {
                        let (store, k, a) = (store.clone(), key.clone(), args.clone());
                        match tokio::task::spawn_blocking(move || store.reserve(&k, &a, now_ms()))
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
                let result = dispatch(
                    svc.host.as_ref(),
                    &caller,
                    &path,
                    args,
                    e,
                    grant.screen_capable,
                )
                .await;
                let settle = settlement(&result);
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
                tx.send_replace(Some(result));
            });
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
        dispatch(
            self.host.as_ref(),
            &caller,
            path,
            args,
            e,
            grant.screen_capable,
        )
        .await
    }
}
impl ServerHandler for Service {
    fn get_info(&self) -> ServerConfig {
        {
            let mut info = ServerConfig::default();
            info.capabilities = ServerCapabilities::builder().enable_tools().build();
            info
        }
    }
    async fn list_tools(
        &self,
        _: Option<PaginatedRequestParams>,
        ctx: RequestContext<RoleServer>,
    ) -> Result<ListToolsResult, ErrorData> {
        let screen_capable = ctx
            .extensions
            .get::<axum::http::request::Parts>()
            .and_then(|p| p.extensions.get::<McpGrant>())
            .is_some_and(|g| g.screen_capable);
        let tools = registry()
            .iter()
            .filter(|e| screen_capable || e["path"] != "screen.run")
            .filter(|e| {
                matches!(
                    e["name"].as_str(),
                    Some("goat_describe" | "goat_call" | "goat_screen_run")
                )
            })
            .map(|e| {
                Tool::new(
                    e["name"].as_str().unwrap_or("").to_owned(),
                    e["description"].as_str().unwrap_or("").to_owned(),
                    e["inputSchema"].as_object().cloned().unwrap_or_default(),
                )
            })
            .collect();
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
        let result = match req.name.as_ref() {
            "goat_screen_run" => self.call(grant, "screen.run", args).await,
            "goat_describe" => match self.host.caller(&grant).await {
                Ok(_) => describe(&args, grant.screen_capable),
                Err(e) => e.into(),
            },
            "goat_call" => {
                if let Some(path) = args.get("path").and_then(Value::as_str) {
                    self.call(
                        grant,
                        path,
                        args.get("args").cloned().unwrap_or_else(|| json!({})),
                    )
                    .await
                } else {
                    invalid(
                        entry("surface.call").expect("registry has surface.call"),
                        "Missing path".into(),
                    )
                }
            }
            _ => return Err(ErrorData::invalid_params("Unknown tool", None)),
        };
        let is_error = matches!(result, SurfaceResult::Error { .. });
        let value = serde_json::to_value(result)
            .map_err(|e| ErrorData::internal_error(e.to_string(), None))?;
        let mut output = CallToolResult::success(vec![ContentBlock::text(value.to_string())]);
        output.structured_content = Some(value);
        output.is_error = Some(is_error);
        Ok(output.into())
    }
}

#[cfg(test)]
mod tests;
