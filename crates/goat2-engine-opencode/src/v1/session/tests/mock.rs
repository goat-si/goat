//! A scripted OpenCode 1.x server on loopback: the Rust counterpart of the helper's SDK double
//! (`apps/engine-helper/test/fakes/opencode-sdk.ts`), serving the routes the session calls and the
//! `/event` bus. Prompts are scripted by their text (`hold`, `reject-prompt`, `fail-prompt`,
//! `unread-steer`, `inline-steer`, `inline-events`, `approve`, `question`, `hold-for-steer`,
//! `compact-turn`, `echo-attachment`, `reasoning-turn`, anything else streams a finished answer).
//! Events the fake pushes are counted so a test can wait until the session routed them.

use std::{
    collections::HashMap,
    sync::{
        Arc, Mutex,
        atomic::{AtomicU64, Ordering},
    },
    time::Duration,
};

use axum::{
    Json, Router,
    body::Body,
    extract::{Path, State},
    http::StatusCode,
    response::{IntoResponse, Response},
    routing::{get, post},
};
use serde_json::{Value, json};
use tokio::sync::{mpsc, watch};

pub(super) const SESSION: &str = "session-fake";
/// A chunk the `/event` body turns into a failed connection.
const FAIL_STREAM: &str = "\u{0}fail-stream";
const WAIT: Duration = Duration::from_secs(5);

/// A barrier a route waits on until the test releases it.
#[derive(Clone)]
pub(super) struct Gate {
    reached: watch::Sender<bool>,
    released: watch::Sender<bool>,
    failed: watch::Sender<bool>,
    finished: watch::Sender<bool>,
}

impl Gate {
    fn new() -> Self {
        Self {
            reached: watch::channel(false).0,
            released: watch::channel(false).0,
            failed: watch::channel(false).0,
            finished: watch::channel(false).0,
        }
    }

    /// Wait until a request reached the gate.
    pub(super) async fn reached(&self) {
        let mut reached = self.reached.subscribe();
        tokio::time::timeout(WAIT, reached.wait_for(|reached| *reached))
            .await
            .expect("gate not reached")
            .expect("gate dropped");
    }

    pub(super) fn release(&self) {
        self.released.send_replace(true);
    }

    /// Release the gate with a failure (the history read answers 500).
    pub(super) fn fail(&self) {
        self.failed.send_replace(true);
        self.release();
    }

    /// Wait until the gated request answered.
    pub(super) async fn finished(&self) {
        let mut finished = self.finished.subscribe();
        tokio::time::timeout(WAIT, finished.wait_for(|finished| *finished))
            .await
            .expect("gated request did not finish")
            .expect("gate dropped");
    }

    async fn pass(&self) -> bool {
        self.reached.send_replace(true);
        let mut released = self.released.subscribe();
        let _ = released.wait_for(|released| *released).await;
        self.finished.send_replace(true);
        !*self.failed.borrow()
    }
}

#[derive(Default)]
struct FakeState {
    calls: Vec<(String, Value)>,
    children: HashMap<String, Vec<String>>,
    permissions: HashMap<String, Value>,
    metadata: HashMap<String, Value>,
    statuses: HashMap<String, String>,
    mcp_status: Option<String>,
    mcp_failures: HashMap<String, String>,
    /// Holds every external MCP registration (never GOAT's own).
    mcp_gate: Option<Gate>,
    /// Policy updates of a session answer this HTTP status instead of success.
    update_failures: HashMap<String, u16>,
    /// Holds the first policy update of this session.
    update_gate: Option<(String, Gate)>,
    history: Vec<Value>,
    model_limits: Option<Value>,
    active: bool,
    abort_failure: Option<String>,
    abort_gate: Option<(String, Gate)>,
    status_gate: Option<Gate>,
    capture_status: bool,
    /// `/session/status` answers something that is no list of sessions.
    broken_status: bool,
    prompt_gate: Option<Gate>,
    provider_gate: Option<Gate>,
    history_gate: Option<Gate>,
    /// `/event` answers 503 instead of a stream.
    refuse_events: bool,
}

struct Shared {
    state: Mutex<FakeState>,
    sse: Mutex<Option<mpsc::UnboundedSender<String>>>,
    pushed: AtomicU64,
    sequence: AtomicU64,
}

/// One mock server.
#[derive(Clone)]
pub(super) struct Fake {
    pub url: String,
    shared: Arc<Shared>,
}

type App = State<Arc<Shared>>;

impl Fake {
    pub(super) async fn start() -> Self {
        let shared = Arc::new(Shared {
            state: Mutex::new(FakeState::default()),
            sse: Mutex::new(None),
            pushed: AtomicU64::new(0),
            sequence: AtomicU64::new(0),
        });
        let app = Router::new()
            .route("/global/health", get(health))
            .route("/event", get(events))
            .route("/session", post(create))
            .route("/session/status", get(status))
            .route("/session/{id}", get(session_get).patch(update))
            .route("/session/{id}/children", get(children))
            .route("/session/{id}/message", get(messages))
            .route("/session/{id}/prompt_async", post(prompt))
            .route("/session/{id}/summarize", post(summarize))
            .route("/session/{id}/abort", post(abort))
            .route("/mcp", post(mcp_add))
            .route("/provider", get(providers))
            .route("/permission/{id}/reply", post(permission_reply))
            .route("/question/{id}/reply", post(question_reply))
            .route("/question/{id}/reject", post(question_reject))
            .with_state(Arc::clone(&shared));
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        tokio::spawn(async move {
            let _ = axum::serve(listener, app).await;
        });
        Self { url, shared }
    }

    fn with<T>(&self, f: impl FnOnce(&mut FakeState) -> T) -> T {
        f(&mut self.shared.state.lock().unwrap())
    }

    /// The rules session has now.
    pub(super) fn stored_rules(&self, id: &str) -> Vec<Value> {
        self.with(|state| state.permissions.get(id).cloned())
            .and_then(|rules| rules.as_array().cloned())
            .unwrap_or_default()
    }

    /// Every call so far as (method, arguments), method names as the TS fake recorded them.
    pub(super) fn calls(&self) -> Vec<(String, Value)> {
        self.with(|state| state.calls.clone())
    }

    pub(super) fn calls_of(&self, method: &str) -> Vec<Value> {
        self.calls()
            .into_iter()
            .filter(|(name, _)| name == method)
            .map(|(_, args)| args)
            .collect()
    }

    pub(super) fn count(&self, method: &str) -> usize {
        self.calls_of(method).len()
    }

    /// The `update` calls for session `id`.
    pub(super) fn updates_of(&self, id: &str) -> Vec<Value> {
        self.calls_of("update")
            .into_iter()
            .filter(|args| args["sessionID"] == id)
            .collect()
    }

    pub(super) fn set_children(&self, parent: &str, ids: &[&str]) {
        let ids = ids.iter().map(|id| (*id).to_owned()).collect();
        self.with(|state| state.children.insert(parent.to_owned(), ids));
    }

    pub(super) fn set_permission(&self, id: &str, rules: Value) {
        self.with(|state| state.permissions.insert(id.to_owned(), rules));
    }

    pub(super) fn set_metadata(&self, id: &str, metadata: Value) {
        self.with(|state| state.metadata.insert(id.to_owned(), metadata));
    }

    pub(super) fn set_status(&self, id: &str, status: &str) {
        self.with(|state| state.statuses.insert(id.to_owned(), status.to_owned()));
    }

    pub(super) fn break_status(&self) {
        self.with(|state| state.broken_status = true);
    }

    pub(super) fn set_mcp_status(&self, status: &str) {
        self.with(|state| state.mcp_status = Some(status.to_owned()));
    }

    pub(super) fn set_mcp_failure(&self, name: &str, message: &str) {
        self.with(|state| {
            state
                .mcp_failures
                .insert(name.to_owned(), message.to_owned())
        });
    }

    /// Hold every external MCP registration.
    pub(super) fn hold_external_mcp(&self) -> Gate {
        let gate = Gate::new();
        self.with(|state| state.mcp_gate = Some(gate.clone()));
        gate
    }

    /// Hold the next policy update of a session before the server takes it.
    pub(super) fn hold_update(&self, id: &str) -> Gate {
        let gate = Gate::new();
        self.with(|state| state.update_gate = Some((id.to_owned(), gate.clone())));
        gate
    }

    /// Answer the policy updates of session `id` with `status`.
    pub(super) fn fail_update(&self, id: &str, status: u16) {
        self.with(|state| state.update_failures.insert(id.to_owned(), status));
    }

    pub(super) fn set_history(&self, history: Value) {
        let entries = history.as_array().cloned().unwrap_or_default();
        self.with(|state| state.history = entries);
    }

    pub(super) fn set_model_limits(&self, limits: Value) {
        self.with(|state| state.model_limits = Some(limits));
    }

    pub(super) fn fail_abort(&self, id: &str) {
        self.with(|state| state.abort_failure = Some(id.to_owned()));
    }

    pub(super) fn hold_abort(&self, id: &str) -> Gate {
        let gate = Gate::new();
        self.with(|state| state.abort_gate = Some((id.to_owned(), gate.clone())));
        gate
    }

    /// Hold `/session/status`; with `capture` the answer is the snapshot taken before waiting.
    pub(super) fn hold_status(&self, capture: bool) -> Gate {
        let gate = Gate::new();
        self.with(|state| {
            state.status_gate = Some(gate.clone());
            state.capture_status = capture;
        });
        gate
    }

    /// Hold prompts and summaries.
    pub(super) fn hold_prompt(&self) -> Gate {
        let gate = Gate::new();
        self.with(|state| state.prompt_gate = Some(gate.clone()));
        gate
    }

    pub(super) fn hold_provider(&self) -> Gate {
        let gate = Gate::new();
        self.with(|state| state.provider_gate = Some(gate.clone()));
        gate
    }

    pub(super) fn hold_history(&self) -> Gate {
        let gate = Gate::new();
        self.with(|state| state.history_gate = Some(gate.clone()));
        gate
    }

    /// Events pushed on the current `/event` connection.
    pub(super) fn pushed(&self) -> u64 {
        self.shared.pushed.load(Ordering::SeqCst)
    }

    /// Make `/event` refuse subscriptions (503).
    pub(super) fn refuse_events(&self) {
        self.with(|state| state.refuse_events = true);
    }

    /// Break the `/event` connection mid-stream (the body fails, the client sees a transport error).
    pub(super) fn fail_events(&self) {
        if let Some(sender) = self.shared.sse.lock().unwrap().as_ref() {
            let _ = sender.send(FAIL_STREAM.to_owned());
        }
    }

    /// End the `/event` stream cleanly.
    pub(super) fn end_events(&self) {
        self.shared.sse.lock().unwrap().take();
    }

    /// Push one bus event to the subscribed session.
    pub(super) fn push(&self, kind: &str, properties: Value) {
        push(&self.shared, kind, properties);
    }
}

fn push(shared: &Shared, kind: &str, properties: Value) {
    let id = shared.sequence.fetch_add(1, Ordering::SeqCst) + 1;
    let event = json!({"type": kind, "properties": properties, "id": format!("event-{id}")});
    if let Some(sender) = shared.sse.lock().unwrap().as_ref()
        && sender.send(format!("data: {event}\n\n")).is_ok()
    {
        shared.pushed.fetch_add(1, Ordering::SeqCst);
    }
}

fn record(shared: &Shared, method: &str, args: Value) {
    shared
        .state
        .lock()
        .unwrap()
        .calls
        .push((method.to_owned(), args));
}

fn with_session(id: &str, body: Value) -> Value {
    let mut args = body.as_object().cloned().unwrap_or_default();
    args.insert("sessionID".into(), json!(id));
    Value::Object(args)
}

/// `emitFinish`: an assistant answer with text, a command tool and a usage step, then idle.
fn emit_finish(
    shared: &Shared,
    session: &str,
    message: &str,
    custom: Option<String>,
    reasoning: bool,
) {
    let assistant = format!("assistant-{message}");
    let part = format!("part-{message}");
    push(
        shared,
        "message.updated",
        json!({"sessionID": session, "info": {"id": assistant, "sessionID": session, "role": "assistant", "parentID": message, "time": {}}}),
    );
    if reasoning {
        let id = format!("reason-{message}");
        push(
            shared,
            "message.part.updated",
            json!({"sessionID": session, "part": {"id": id, "sessionID": session, "messageID": assistant, "type": "reasoning", "text": "Thinking"}}),
        );
        push(
            shared,
            "message.part.delta",
            json!({"sessionID": session, "messageID": assistant, "partID": id, "field": "text", "delta": " carefully"}),
        );
    }
    let streamed = custom.is_none();
    push(
        shared,
        "message.part.updated",
        json!({"sessionID": session, "part": {"id": part, "sessionID": session, "messageID": assistant, "type": "text", "text": custom.unwrap_or_else(|| "Hello".into())}}),
    );
    if streamed {
        push(
            shared,
            "message.part.delta",
            json!({"sessionID": session, "messageID": assistant, "partID": part, "field": "text", "delta": " world"}),
        );
    }
    push(
        shared,
        "message.part.updated",
        json!({"sessionID": session, "part": {"id": format!("tool-{message}"), "sessionID": session, "messageID": assistant, "type": "tool", "callID": format!("call-{message}"), "tool": "bash", "state": {"status": "completed", "input": {"command": "pwd"}, "output": "", "title": "Working directory", "time": {"start": 1, "end": 2}}}}),
    );
    push(
        shared,
        "message.part.updated",
        json!({"sessionID": session, "part": {"id": format!("step-{message}"), "sessionID": session, "messageID": assistant, "type": "step-finish", "reason": "stop", "cost": 0, "tokens": {"input": 7, "output": 8, "reasoning": 2, "cache": {"read": 3, "write": 4}}}}),
    );
    push(
        shared,
        "message.updated",
        json!({"sessionID": session, "info": {"id": assistant, "sessionID": session, "role": "assistant", "parentID": message, "time": {"completed": 2}}}),
    );
    shared.state.lock().unwrap().active = false;
    push(shared, "session.idle", json!({"sessionID": session}));
}

async fn events(State(shared): App) -> Response {
    record(&shared, "subscribe", Value::Null);
    if shared.state.lock().unwrap().refuse_events {
        return Response::builder().status(503).body(Body::empty()).unwrap();
    }
    let (sender, receiver) = mpsc::unbounded_channel::<String>();
    *shared.sse.lock().unwrap() = Some(sender);
    shared.pushed.store(0, Ordering::SeqCst);
    let stream = futures_util::stream::unfold(receiver, |mut receiver| async move {
        receiver.recv().await.map(|chunk| {
            let item = if chunk == FAIL_STREAM {
                Err(std::io::Error::other("connection reset"))
            } else {
                Ok(chunk)
            };
            (item, receiver)
        })
    });
    Response::builder()
        .header("content-type", "text/event-stream")
        .body(Body::from_stream(stream))
        .unwrap()
}

/// Keep the policy a request wrote as OpenCode 1.15 does: rules are added to the ones the session has
/// (the last match wins), metadata is replaced.
fn store_policy(shared: &Shared, id: &str, body: &Value) {
    let mut state = shared.state.lock().unwrap();
    if let Some(permission) = body.get("permission") {
        let rules = state
            .permissions
            .entry(id.to_owned())
            .or_insert_with(|| json!([]));
        if let (Some(rules), Some(added)) = (rules.as_array_mut(), permission.as_array()) {
            rules.extend(added.iter().cloned());
        }
    }
    if let Some(metadata) = body.get("metadata") {
        state.metadata.insert(id.to_owned(), metadata.clone());
    }
}

async fn create(State(shared): App, Json(body): Json<Value>) -> Json<Value> {
    store_policy(&shared, SESSION, &body);
    record(&shared, "create", body);
    Json(json!({"id": SESSION}))
}

async fn session_get(State(shared): App, Path(id): Path<String>) -> Json<Value> {
    record(&shared, "get", json!({"sessionID": id}));
    let state = shared.state.lock().unwrap();
    let mut found =
        json!({"id": id, "permission": state.permissions.get(&id).cloned().unwrap_or(json!([]))});
    if let Some(metadata) = state.metadata.get(&id) {
        found["metadata"] = metadata.clone();
    }
    Json(found)
}

async fn children(State(shared): App, Path(id): Path<String>) -> Json<Value> {
    record(&shared, "children", json!({"sessionID": id}));
    let state = shared.state.lock().unwrap();
    let listed: Vec<Value> = state
        .children
        .get(&id)
        .cloned()
        .unwrap_or_default()
        .into_iter()
        .map(|child| {
            let mut entry = json!({"id": child, "permission": state.permissions.get(&child).cloned().unwrap_or(json!([]))});
            if let Some(metadata) = state.metadata.get(&child) {
                entry["metadata"] = metadata.clone();
            }
            entry
        })
        .collect();
    Json(Value::Array(listed))
}

fn snapshot(state: &FakeState) -> Value {
    let mut statuses = serde_json::Map::new();
    statuses.insert(
        SESSION.into(),
        json!({"type": if state.active { "busy" } else { "idle" }}),
    );
    for (id, status) in &state.statuses {
        statuses.insert(id.clone(), json!({"type": status}));
    }
    Value::Object(statuses)
}

async fn health() -> Json<Value> {
    Json(json!({"healthy": true, "version": "1.19.6"}))
}

async fn status(State(shared): App) -> Json<Value> {
    record(&shared, "status", json!({}));
    let (gate, before) = {
        let state = shared.state.lock().unwrap();
        (
            state.status_gate.clone(),
            state.capture_status.then(|| snapshot(&state)),
        )
    };
    if let Some(gate) = gate {
        gate.pass().await;
    }
    if shared.state.lock().unwrap().broken_status {
        return Json(json!([]));
    }
    Json(before.unwrap_or_else(|| snapshot(&shared.state.lock().unwrap())))
}

async fn update(State(shared): App, Path(id): Path<String>, Json(body): Json<Value>) -> Response {
    record(&shared, "update", with_session(&id, body.clone()));
    let gate = {
        let mut state = shared.state.lock().unwrap();
        state.update_gate.take_if(|(held, _)| *held == id)
    };
    if let Some((_, gate)) = gate {
        gate.pass().await;
    }
    let failure = shared
        .state
        .lock()
        .unwrap()
        .update_failures
        .get(&id)
        .copied();
    if let Some(status) = failure {
        return StatusCode::from_u16(status).unwrap().into_response();
    }
    store_policy(&shared, &id, &body);
    Json(json!({})).into_response()
}

async fn messages(State(shared): App) -> Response {
    record(&shared, "messages", json!({}));
    let gate = shared.state.lock().unwrap().history_gate.clone();
    if let Some(gate) = gate
        && !gate.pass().await
    {
        return StatusCode::INTERNAL_SERVER_ERROR.into_response();
    }
    let history: Vec<Value> = shared
        .state
        .lock()
        .unwrap()
        .history
        .iter()
        .map(|entry| {
            let mut entry = entry.clone();
            if entry.get("parts").is_none() {
                entry["parts"] = json!([]);
            }
            entry
        })
        .collect();
    Json(Value::Array(history)).into_response()
}

async fn prompt(State(shared): App, Path(id): Path<String>, Json(body): Json<Value>) -> Response {
    record(&shared, "prompt", with_session(&id, body.clone()));
    let gate = shared.state.lock().unwrap().prompt_gate.clone();
    if let Some(gate) = gate {
        gate.pass().await;
    }
    let message = body["messageID"].as_str().unwrap_or("").to_owned();
    let text = body["parts"][0]["text"].as_str().unwrap_or("").to_owned();
    if text.contains("reject-prompt") {
        return (
            StatusCode::BAD_REQUEST,
            Json(json!({"name": "BadRequestError"})),
        )
            .into_response();
    }
    if text.contains("fail-prompt") {
        // The connection drops after the request went out (the TS fake's ECONNRESET).
        let broken =
            futures_util::stream::once(async { Err::<String, _>(std::io::Error::other("reset")) });
        return Response::new(Body::from_stream(broken));
    }
    if text.contains("unread-steer") {
        return StatusCode::NO_CONTENT.into_response();
    }
    if text.contains("inline-steer") {
        push(
            &shared,
            "message.updated",
            json!({"sessionID": id, "info": {"id": message, "sessionID": id, "role": "user", "time": {}}}),
        );
        return StatusCode::NO_CONTENT.into_response();
    }
    shared.state.lock().unwrap().active = true;
    if text.contains("inline-events") {
        emit_finish(&shared, &id, &message, None, false);
        return StatusCode::NO_CONTENT.into_response();
    }
    push(
        &shared,
        "message.updated",
        json!({"sessionID": id, "info": {"id": message, "sessionID": id, "role": "user", "time": {}}}),
    );
    push(
        &shared,
        "session.status",
        json!({"sessionID": id, "status": {"type": "busy"}}),
    );
    if text.contains("approve") {
        push(
            &shared,
            "permission.asked",
            json!({"id": "request-1", "sessionID": id, "permission": "bash", "patterns": ["*"], "metadata": {}, "always": []}),
        );
    } else if text.contains("question") {
        push(
            &shared,
            "question.asked",
            json!({"id": "question-1", "sessionID": id, "questions": [{"header": "Color", "question": "Choose", "options": [{"label": "Blue", "description": "Color"}]}]}),
        );
    } else if text.contains("hold-for-steer") {
        let assistant = format!("assistant-{message}");
        push(
            &shared,
            "message.updated",
            json!({"sessionID": id, "info": {"id": assistant, "sessionID": id, "role": "assistant", "parentID": message, "time": {}}}),
        );
        push(
            &shared,
            "message.part.updated",
            json!({"sessionID": id, "part": {"id": format!("ready-{message}"), "sessionID": id, "messageID": assistant, "type": "text", "text": "ready"}}),
        );
        push(
            &shared,
            "message.updated",
            json!({"sessionID": id, "info": {"id": assistant, "sessionID": id, "role": "assistant", "parentID": message, "time": {"completed": 1}}}),
        );
    } else if !text.contains("hold") {
        if text.contains("compact-turn") {
            push(&shared, "session.compacted", json!({"sessionID": id}));
        }
        let custom = text.contains("echo-attachment").then(|| {
            let file = body["parts"]
                .as_array()
                .and_then(|parts| parts.iter().find(|part| part["type"] == "file"))
                .and_then(|part| part["url"].as_str())
                .unwrap_or("none")
                .to_owned();
            format!(
                "{text}\nFILE:{file}\nMODEL:{}/{}",
                body["model"]["providerID"].as_str().unwrap_or(""),
                body["model"]["modelID"].as_str().unwrap_or("")
            )
        });
        emit_finish(
            &shared,
            &id,
            &message,
            custom,
            text.contains("reasoning-turn"),
        );
    }
    StatusCode::NO_CONTENT.into_response()
}

async fn summarize(
    State(shared): App,
    Path(id): Path<String>,
    Json(body): Json<Value>,
) -> Json<Value> {
    record(&shared, "summarize", with_session(&id, body));
    let gate = shared.state.lock().unwrap().prompt_gate.clone();
    if let Some(gate) = gate {
        gate.pass().await;
    }
    Json(json!(true))
}

async fn abort(State(shared): App, Path(id): Path<String>) -> Response {
    record(&shared, "abort", json!({"sessionID": id}));
    let (gate, failure) = {
        let state = shared.state.lock().unwrap();
        (
            state
                .abort_gate
                .clone()
                .filter(|(target, _)| *target == id)
                .map(|(_, gate)| gate),
            state.abort_failure.as_deref() == Some(id.as_str()),
        )
    };
    if let Some(gate) = gate {
        gate.pass().await;
    }
    if failure {
        return StatusCode::INTERNAL_SERVER_ERROR.into_response();
    }
    shared.state.lock().unwrap().active = false;
    push(&shared, "session.idle", json!({"sessionID": id}));
    Json(json!(true)).into_response()
}

async fn mcp_add(State(shared): App, Json(body): Json<Value>) -> Response {
    record(&shared, "mcp.add", body.clone());
    let name = body["name"].as_str().unwrap_or("goat").to_owned();
    let gate = shared.state.lock().unwrap().mcp_gate.clone();
    if let Some(gate) = gate.filter(|_| name != "goat") {
        gate.pass().await;
    }
    let (failure, status) = {
        let state = shared.state.lock().unwrap();
        (
            state.mcp_failures.get(&name).cloned(),
            state
                .mcp_status
                .clone()
                .unwrap_or_else(|| "connected".into()),
        )
    };
    if let Some(message) = failure {
        return (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(json!({"message": message})),
        )
            .into_response();
    }
    if name != "goat" {
        return Json(json!({name: {"status": "connected"}})).into_response();
    }
    Json(match status.as_str() {
        "missing" => json!({}),
        "failed" => json!({"goat": {"status": "failed", "error": "synthetic failure"}}),
        other => json!({"goat": {"status": other}}),
    })
    .into_response()
}

async fn providers(State(shared): App) -> Json<Value> {
    let (gate, limits) = {
        let state = shared.state.lock().unwrap();
        (state.provider_gate.clone(), state.model_limits.clone())
    };
    if let Some(gate) = gate {
        gate.pass().await;
    }
    let mut model = json!({"id": "model", "name": "Test model"});
    if let Some(limits) = limits {
        model["limit"] = limits;
    }
    Json(
        json!({"all": [{"id": "test", "name": "Test", "models": {"model": model}}], "connected": ["test"], "default": {"test": "model"}}),
    )
}

async fn permission_reply(
    State(shared): App,
    Path(id): Path<String>,
    Json(body): Json<Value>,
) -> Json<Value> {
    let mut args = body.as_object().cloned().unwrap_or_default();
    args.insert("requestID".into(), json!(id));
    record(&shared, "permission.reply", Value::Object(args));
    if id == "request-1" {
        emit_finish(&shared, SESSION, "answer", None, false);
    }
    Json(json!(true))
}

async fn question_reply(
    State(shared): App,
    Path(id): Path<String>,
    Json(body): Json<Value>,
) -> Json<Value> {
    let mut args = body.as_object().cloned().unwrap_or_default();
    args.insert("requestID".into(), json!(id));
    record(&shared, "question.reply", Value::Object(args));
    if id == "question-1" {
        emit_finish(&shared, SESSION, "question-answer", None, false);
    }
    Json(json!(true))
}

async fn question_reject(State(shared): App, Path(id): Path<String>) -> Json<Value> {
    record(&shared, "question.reject", json!({"requestID": id}));
    Json(json!(true))
}
