//! A scripted OpenCode 2 server for the session tests: the Rust counterpart of the TS
//! `apps/engine-helper/test/fakes/opencode2-session.ts` `scriptedRuntime`, served over real HTTP and
//! SSE by axum on 127.0.0.1:0, so the session's real API client, runtime and event decoder run.

use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use async_trait::async_trait;
use axum::Router;
use axum::body::Body;
use axum::extract::{Path, Query, State};
use axum::http::{StatusCode, header};
use axum::response::{IntoResponse, Response};
use axum::routing::{delete, get, post, put};
use goat2_contracts::{InputId, ModelSelection, ProviderInteractionMode, RuntimeMode};
use goat2_engine_api::{EngineError, McpEndpoint};
use serde_json::{Map, Value, json};
use tokio::sync::mpsc;

use super::Session;
use crate::runtime::server::{Server, SharedServer};
use crate::seam::{Input, Settings, StartParams};
use crate::v2::runtime::{Launcher, Options, Startup, connect_with};
use crate::v2::test_support::RecordingSink;
use crate::v2::timing::{Cancelled, Delay, Signal};

type Shared = Arc<Mutex<FakeState>>;

/// A held route: `reached` fires when a request arrives, the route answers after `release`.
#[derive(Clone)]
pub(crate) struct Gate {
    pub reached: Signal,
    release: Signal,
}

impl Gate {
    pub(crate) async fn reached(&self) {
        tokio::time::timeout(Duration::from_secs(10), self.reached.cancelled())
            .await
            .expect("gate reached");
    }
    pub(crate) fn release(&self) {
        self.release.abort();
    }
}

#[derive(Default)]
pub(crate) struct FakeState {
    pub calls: Vec<(String, Value)>,
    sse: Option<mpsc::UnboundedSender<Option<String>>>,
    pending: Vec<String>,
    seq: u64,
    version: String,
    pub history: Vec<Value>,
    pub models: Vec<Value>,
    pub active: Map<String, Value>,
    pub keep_active: HashSet<String>,
    pub native_directory: Option<String>,
    pub requests: Vec<Value>,
    pub forms: HashMap<String, Vec<Value>>,
    pub inbox: HashMap<String, Vec<Value>>,
    pub parents: HashMap<String, String>,
    pub mcp_failure: bool,
    pub mcp_server_failures: HashSet<String>,
    pub active_failure: bool,
    pub cancel_failure: bool,
    pub update_failure: bool,
    pub suppress_cancellation_events: bool,
    /// (status, JSON body) a prompt answers with instead of success.
    pub prompt_error: Option<(u16, Value)>,
    pub form_reply_error: Option<(u16, Value)>,
    pub failed_interrupt: Option<String>,
    pub instructions_error: Option<(u16, Value)>,
    /// A non-JSON 404 for the instructions entry (an older server without the endpoint).
    pub instructions_missing: bool,
    pub reconnect_failures: usize,
    /// Shutdown's interrupt and MCP removals hang forever (a stuck server).
    pub hang_pre_close: bool,
    /// What `opencode.goal` answers; the goal command changes it.
    pub goal: Value,
    /// The command route fails without saying why.
    pub command_failure: bool,
    /// Sessions whose interrupt finds nothing to stop.
    pub idle: HashSet<String>,
    subscriptions: usize,
    gates: HashMap<&'static str, Gate>,
    interrupt_target: Option<String>,
}

/// The fake server's handle.
#[derive(Clone)]
pub(crate) struct Fake {
    pub state: Shared,
    pub url: String,
    exited: Signal,
}

fn json_reply(status: u16, body: Value) -> Response {
    let status = StatusCode::from_u16(status).unwrap_or(StatusCode::INTERNAL_SERVER_ERROR);
    (status, axum::Json(body)).into_response()
}

fn ok(body: Value) -> Response {
    json_reply(200, body)
}

fn no_content() -> Response {
    StatusCode::NO_CONTENT.into_response()
}

fn failure() -> Response {
    json_reply(500, json!({"message": "synthetic-secret-token"}))
}

impl Fake {
    pub(crate) async fn new() -> Self {
        Self::with_version("2.0.28").await
    }

    pub(crate) async fn with_version(version: &str) -> Self {
        let state: Shared = Arc::new(Mutex::new(FakeState {
            version: version.into(),
            ..FakeState::default()
        }));
        let app = Router::new()
            .route("/api/info", get(info))
            .route("/api/event", get(event))
            .route("/api/model", get(model_list))
            .route("/api/session", post(session_create))
            .route("/api/session/active", get(session_active))
            .route("/api/session/{id}", get(session_get).patch(session_update))
            .route("/api/session/{id}/move", post(session_move))
            .route("/api/session/{id}/model", post(session_model))
            .route("/api/session/{id}/prompt", post(session_prompt))
            .route("/api/session/{id}/compact", post(session_compact))
            .route("/api/session/{id}/command", post(session_command))
            .route("/api/rpc/opencode.goal/get", post(goal_get))
            .route("/api/session/{id}/interrupt", post(session_interrupt))
            .route("/api/session/{id}/inbox", get(inbox_list))
            .route("/api/session/{id}/inbox/{inbox}", delete(inbox_cancel))
            .route("/api/session/{id}/form", get(form_list))
            .route("/api/session/{id}/form/{form}", delete(form_cancel))
            .route("/api/session/{id}/form/{form}/reply", post(form_reply))
            .route(
                "/api/session/{id}/permission/{request}/reply",
                post(permission_reply),
            )
            .route("/api/session/{id}/message", get(message_list))
            .route(
                "/api/experimental/session/{id}/instructions/entries/{key}",
                put(instructions_put),
            )
            .route("/api/permission/request", get(permission_list))
            .route(
                "/api/experimental/mcp/{server}",
                put(mcp_add).delete(mcp_remove),
            )
            .with_state(state.clone());
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
            .await
            .expect("bind");
        let address = listener.local_addr().expect("address");
        tokio::spawn(async move {
            let _ = axum::serve(listener, app).await;
        });
        Self {
            state,
            url: format!("http://{address}"),
            exited: Signal::new(),
        }
    }

    pub(crate) fn with<T>(&self, change: impl FnOnce(&mut FakeState) -> T) -> T {
        change(&mut self.state.lock().unwrap())
    }

    /// Emit one bus event (`fake.emit(type, data)`).
    pub(crate) fn emit(&self, kind: &str, data: Value) {
        self.emit_with(kind, data, None);
    }

    pub(crate) fn emit_with(&self, kind: &str, data: Value, id: Option<&str>) {
        let mut st = self.state.lock().unwrap();
        push_event(&mut st, kind, data, id);
    }

    /// Send a raw SSE data line (e.g. something that is not JSON).
    pub(crate) fn emit_raw(&self, data: &str) {
        let mut st = self.state.lock().unwrap();
        send(&mut st, format!("data: {data}\n\n"));
    }

    /// End the current event stream (`fake.breakStream()`).
    pub(crate) fn break_stream(&self) {
        let mut st = self.state.lock().unwrap();
        if let Some(sse) = st.sse.take() {
            let _ = sse.send(None);
        }
    }

    /// The owned server exits on its own (`fake.crash()`).
    pub(crate) fn crash(&self) {
        self.exited.abort();
    }

    pub(crate) fn hold(&self, route: &'static str) -> Gate {
        let gate = Gate {
            reached: Signal::new(),
            release: Signal::new(),
        };
        self.with(|st| st.gates.insert(route, gate.clone()));
        gate
    }

    pub(crate) fn hold_interrupt(&self, target: Option<&str>) -> Gate {
        self.with(|st| st.interrupt_target = target.map(str::to_owned));
        self.hold("interrupt")
    }

    pub(crate) fn calls(&self) -> Vec<(String, Value)> {
        self.with(|st| st.calls.clone())
    }

    pub(crate) fn calls_of(&self, method: &str) -> Vec<Value> {
        self.calls()
            .into_iter()
            .filter(|(m, _)| m == method)
            .map(|(_, input)| input)
            .collect()
    }

    pub(crate) fn count(&self, method: &str) -> usize {
        self.calls_of(method).len()
    }

    /// Index of the first / last call matching `predicate`.
    pub(crate) fn index(&self, predicate: impl Fn(&str, &Value) -> bool) -> Option<usize> {
        self.calls().iter().position(|(m, i)| predicate(m, i))
    }
    pub(crate) fn last_index(&self, predicate: impl Fn(&str, &Value) -> bool) -> Option<usize> {
        self.calls().iter().rposition(|(m, i)| predicate(m, i))
    }

    /// Start a session on this server.
    pub(crate) async fn start(
        &self,
        params: StartParams,
        sink: Arc<RecordingSink>,
        timer: Delay,
    ) -> Result<Session, EngineError> {
        let options = Options {
            cwd: params.cwd.clone(),
            launch: None,
            external: None,
            skill_dirs: Vec::new(),
            session: false,
        };
        let classify = |version: &str| Some((version.starts_with('2'), version.to_owned()));
        // The runtime's launcher seam hands out the fake owned server instead of `opencode serve`.
        let server: SharedServer = Arc::new(FakeServer {
            url: self.url.clone(),
            state: self.state.clone(),
            exited: self.exited.clone(),
        });
        let launcher: Launcher = Arc::new(move |_| {
            let server = server.clone();
            Box::pin(async move { Ok(server) })
        });
        let startup = Startup {
            launcher: Some(launcher),
            ..Startup::default()
        };
        let runtime = connect_with(options, classify, startup)
            .await
            .map_err(EngineError::StartFailed)?;
        Session::from_runtime(runtime, params, sink, timer).await
    }
}

/// The server a test session owns: exits on [Fake::crash], records its close.
struct FakeServer {
    url: String,
    state: Shared,
    exited: Signal,
}

#[async_trait]
impl Server for FakeServer {
    fn url(&self) -> &str {
        &self.url
    }
    fn password(&self) -> &str {
        ""
    }
    fn is_external(&self) -> bool {
        false
    }
    async fn exited(&self) {
        self.exited.cancelled().await;
    }
    async fn close(&self) {
        let mut st = self.state.lock().unwrap();
        st.calls.push(("close".into(), json!({})));
        if let Some(sse) = st.sse.take() {
            let _ = sse.send(None);
        }
    }
}

fn send(st: &mut FakeState, chunk: String) {
    let delivered = st
        .sse
        .as_ref()
        .is_some_and(|sse| sse.send(Some(chunk.clone())).is_ok());
    if !delivered {
        st.sse = None;
        st.pending.push(chunk);
    }
}

fn push_event(st: &mut FakeState, kind: &str, data: Value, id: Option<&str>) {
    st.seq += 1;
    let seq = st.seq;
    let id = id.map(str::to_owned).unwrap_or(format!("event-{seq}"));
    let version = if kind.starts_with("session.tool.") {
        2
    } else {
        1
    };
    let event = json!({"id": id, "created": seq, "type": kind, "data": data, "durable": {"aggregateID": "session-v2", "seq": seq, "version": version}});
    send(st, format!("data: {event}\n\n"));
}

fn record(state: &Shared, method: &str, input: Value) {
    state.lock().unwrap().calls.push((method.into(), input));
}

async fn pass_gate(state: &Shared, route: &'static str, target: Option<&str>) {
    let gate = {
        let st = state.lock().unwrap();
        let aimed = route != "interrupt"
            || st.interrupt_target.is_none()
            || st.interrupt_target.as_deref() == target;
        st.gates.get(route).filter(|_| aimed).cloned()
    };
    if let Some(gate) = gate {
        gate.reached.abort();
        gate.release.cancelled().await;
        let mut st = state.lock().unwrap();
        if st
            .gates
            .get(route)
            .is_some_and(|current| current.release.same(&gate.release))
        {
            st.gates.remove(route);
            if route == "interrupt" {
                st.interrupt_target = None;
            }
        }
    }
}

fn body_with(session: &str, body: &Value) -> Value {
    let mut input = json!({"sessionID": session});
    if let Some(object) = body.as_object() {
        for (key, value) in object {
            input[key] = value.clone();
        }
    }
    input
}

async fn info(State(state): State<Shared>) -> Response {
    let version = state.lock().unwrap().version.clone();
    ok(json!({"version": version}))
}

async fn event(State(state): State<Shared>) -> Response {
    let receiver = {
        let mut st = state.lock().unwrap();
        if st.subscriptions > 0 {
            st.calls.push(("reconnect".into(), json!({})));
            if st.reconnect_failures > 0 {
                st.reconnect_failures -= 1;
                return failure();
            }
        }
        st.subscriptions += 1;
        let (sender, receiver) = mpsc::unbounded_channel();
        let _ = sender.send(Some(": connected\n\n".to_owned()));
        for chunk in st.pending.drain(..) {
            let _ = sender.send(Some(chunk));
        }
        st.sse = Some(sender);
        receiver
    };
    let stream = futures_util::stream::unfold(receiver, |mut receiver| async move {
        match receiver.recv().await {
            Some(Some(chunk)) => Some((Ok::<_, std::io::Error>(chunk), receiver)),
            _ => None,
        }
    });
    (
        [(header::CONTENT_TYPE, "text/event-stream")],
        Body::from_stream(stream),
    )
        .into_response()
}

async fn model_list(State(state): State<Shared>) -> Response {
    record(&state, "model.list", json!({}));
    pass_gate(&state, "model_list", None).await;
    let models = state.lock().unwrap().models.clone();
    ok(json!({"data": models, "location": {"directory": "/tmp"}}))
}

async fn session_create(
    State(state): State<Shared>,
    axum::Json(body): axum::Json<Value>,
) -> Response {
    record(&state, "session.create", body);
    pass_gate(&state, "session_create", None).await;
    ok(json!({"data": {"id": "session-v2"}}))
}

async fn session_get(State(state): State<Shared>, Path(id): Path<String>) -> Response {
    record(&state, "session.get", json!({"sessionID": id}));
    pass_gate(&state, "session_get", None).await;
    let st = state.lock().unwrap();
    let mut session = json!({"id": id});
    if let Some(parent) = st.parents.get(&id) {
        session["parentID"] = json!(parent);
    }
    if let Some(directory) = &st.native_directory {
        session["location"] = json!({"directory": directory});
    }
    ok(json!({"data": session}))
}

async fn session_active(State(state): State<Shared>) -> Response {
    record(&state, "session.active", json!({}));
    pass_gate(&state, "active", None).await;
    let st = state.lock().unwrap();
    if st.active_failure {
        return failure();
    }
    ok(json!({"data": Value::Object(st.active.clone())}))
}

async fn session_update(
    State(state): State<Shared>,
    Path(id): Path<String>,
    axum::Json(body): axum::Json<Value>,
) -> Response {
    record(&state, "session.update", body_with(&id, &body));
    pass_gate(&state, "update", None).await;
    if state.lock().unwrap().update_failure {
        return failure();
    }
    no_content()
}

async fn session_move(
    State(state): State<Shared>,
    Path(id): Path<String>,
    axum::Json(body): axum::Json<Value>,
) -> Response {
    record(&state, "session.move", body_with(&id, &body));
    no_content()
}

async fn session_model(
    State(state): State<Shared>,
    Path(id): Path<String>,
    axum::Json(body): axum::Json<Value>,
) -> Response {
    record(&state, "session.switchModel", body_with(&id, &body));
    no_content()
}

async fn session_prompt(
    State(state): State<Shared>,
    Path(id): Path<String>,
    axum::Json(body): axum::Json<Value>,
) -> Response {
    record(&state, "session.prompt", body_with(&id, &body));
    pass_gate(&state, "prompt", None).await;
    if let Some((status, error)) = state.lock().unwrap().prompt_error.clone() {
        return json_reply(status, error);
    }
    ok(json!({"data": {"id": body["id"], "sessionID": "session-v2", "type": "user"}}))
}

async fn session_compact(
    State(state): State<Shared>,
    Path(id): Path<String>,
    axum::Json(body): axum::Json<Value>,
) -> Response {
    record(&state, "session.compact", body_with(&id, &body));
    ok(json!({"data": {"id": "compact", "sessionID": "session-v2", "type": "compaction"}}))
}

/// The goal command as OpenCode 2.6.7 answers it. The events it sends are the test's.
async fn session_command(
    State(state): State<Shared>,
    Path(id): Path<String>,
    axum::Json(body): axum::Json<Value>,
) -> Response {
    record(&state, "session.command", body_with(&id, &body));
    let mut st = state.lock().unwrap();
    if st.command_failure {
        return failure();
    }
    let status = st.goal["status"].as_str().unwrap_or_default().to_owned();
    let refusal = match body["text"].as_str().unwrap_or_default() {
        "pause" if status != "active" => "No active goal to pause.",
        "resume" if status != "paused" => "No paused goal to resume.",
        "clear" if st.goal.is_null() => "No goal is set.",
        "pause" => {
            st.goal["status"] = json!("paused");
            return no_content();
        }
        "resume" => {
            st.goal["status"] = json!("active");
            return no_content();
        }
        "clear" => {
            st.goal = Value::Null;
            return no_content();
        }
        _ => return no_content(),
    };
    json_reply(
        500,
        json!({"_tag": "CommandExecutionError", "command": "goal", "message": refusal}),
    )
}

async fn goal_get(State(state): State<Shared>, axum::Json(body): axum::Json<Value>) -> Response {
    record(&state, "goal.get", body);
    let goal = state.lock().unwrap().goal.clone();
    pass_gate(&state, "goal", None).await;
    ok(json!({ "output": goal }))
}

async fn session_interrupt(State(state): State<Shared>, Path(id): Path<String>) -> Response {
    record(&state, "session.interrupt", json!({"sessionID": id}));
    if state.lock().unwrap().hang_pre_close {
        std::future::pending::<()>().await;
    }
    pass_gate(&state, "interrupt", Some(&id)).await;
    let mut st = state.lock().unwrap();
    if st.failed_interrupt.as_deref() == Some(id.as_str()) {
        return failure();
    }
    if st.idle.contains(&id) {
        return ok(json!({"interrupted": false}));
    }
    if !st.keep_active.contains(&id) {
        st.active.remove(&id);
    }
    ok(json!({"interrupted": true}))
}

async fn inbox_list(State(state): State<Shared>, Path(id): Path<String>) -> Response {
    record(&state, "session.inbox.list", json!({"sessionID": id}));
    pass_gate(&state, "inbox_list", None).await;
    let entries = state
        .lock()
        .unwrap()
        .inbox
        .get(&id)
        .cloned()
        .unwrap_or_default();
    ok(json!({"data": entries}))
}

async fn inbox_cancel(
    State(state): State<Shared>,
    Path((id, inbox)): Path<(String, String)>,
) -> Response {
    record(
        &state,
        "session.inbox.cancel",
        json!({"sessionID": id, "inboxID": inbox}),
    );
    if state.lock().unwrap().cancel_failure {
        return failure();
    }
    no_content()
}

async fn form_list(State(state): State<Shared>, Path(id): Path<String>) -> Response {
    record(&state, "session.form.list", json!({"sessionID": id}));
    pass_gate(&state, "form_list", None).await;
    let forms = state
        .lock()
        .unwrap()
        .forms
        .get(&id)
        .cloned()
        .unwrap_or_default();
    ok(json!({"data": forms}))
}

async fn form_cancel(
    State(state): State<Shared>,
    Path((id, form)): Path<(String, String)>,
) -> Response {
    record(
        &state,
        "session.form.cancel",
        json!({"sessionID": id, "formID": form}),
    );
    let mut st = state.lock().unwrap();
    if let Some((status, error)) = st.form_reply_error.clone() {
        return json_reply(status, error);
    }
    if !st.suppress_cancellation_events {
        push_event(
            &mut st,
            "form.cancelled",
            json!({"sessionID": id, "id": form}),
            None,
        );
    }
    no_content()
}

async fn form_reply(
    State(state): State<Shared>,
    Path((id, form)): Path<(String, String)>,
    axum::Json(body): axum::Json<Value>,
) -> Response {
    record(
        &state,
        "session.form.reply",
        json!({"sessionID": id, "formID": form, "answer": body["answer"]}),
    );
    if let Some((status, error)) = state.lock().unwrap().form_reply_error.clone() {
        return json_reply(status, error);
    }
    no_content()
}

async fn permission_reply(
    State(state): State<Shared>,
    Path((id, request)): Path<(String, String)>,
    axum::Json(body): axum::Json<Value>,
) -> Response {
    let mut input = json!({"sessionID": id, "requestID": request, "decision": body["decision"]});
    if let Some(message) = body.get("message") {
        input["message"] = message.clone();
    }
    record(&state, "permission.reply", input);
    pass_gate(&state, "reply", None).await;
    let mut st = state.lock().unwrap();
    if !st.suppress_cancellation_events && body["decision"] == "reject" {
        push_event(
            &mut st,
            "permission.replied",
            json!({"sessionID": id, "requestID": request, "reply": "reject"}),
            None,
        );
    }
    no_content()
}

async fn message_list(
    State(state): State<Shared>,
    Path(id): Path<String>,
    Query(query): Query<HashMap<String, String>>,
) -> Response {
    let mut input = json!({"sessionID": id});
    for (key, value) in query {
        input[key] = json!(value);
    }
    record(&state, "message.list", input);
    pass_gate(&state, "history", None).await;
    let history = state.lock().unwrap().history.clone();
    ok(json!({"data": history, "cursor": {}}))
}

async fn instructions_put(
    State(state): State<Shared>,
    Path((id, key)): Path<(String, String)>,
    axum::Json(body): axum::Json<Value>,
) -> Response {
    record(
        &state,
        "session.instructions.entry.put",
        json!({"sessionID": id, "key": key, "value": body["value"]}),
    );
    pass_gate(&state, "instructions", None).await;
    let st = state.lock().unwrap();
    if st.instructions_missing {
        return (StatusCode::NOT_FOUND, "Not Found").into_response();
    }
    if let Some((status, error)) = st.instructions_error.clone() {
        return json_reply(status, error);
    }
    no_content()
}

async fn permission_list(State(state): State<Shared>) -> Response {
    record(&state, "permission.list", json!({}));
    pass_gate(&state, "permission_list", None).await;
    let requests = state.lock().unwrap().requests.clone();
    ok(json!({"data": requests}))
}

async fn mcp_add(
    State(state): State<Shared>,
    Path(server): Path<String>,
    Query(query): Query<HashMap<String, String>>,
    axum::Json(body): axum::Json<Value>,
) -> Response {
    let directory = query
        .get("location[directory]")
        .cloned()
        .unwrap_or_default();
    record(
        &state,
        "mcp.add",
        json!({"server": server, "location": {"directory": directory}, "config": body["config"]}),
    );
    let st = state.lock().unwrap();
    if st.mcp_failure || st.mcp_server_failures.contains(&server) {
        return failure();
    }
    no_content()
}

async fn mcp_remove(
    State(state): State<Shared>,
    Path(server): Path<String>,
    Query(query): Query<HashMap<String, String>>,
) -> Response {
    let directory = query
        .get("location[directory]")
        .cloned()
        .unwrap_or_default();
    record(
        &state,
        "mcp.remove",
        json!({"server": server, "location": {"directory": directory}}),
    );
    if state.lock().unwrap().hang_pre_close {
        std::future::pending::<()>().await;
    }
    no_content()
}

/// `opencode2-session-fixtures.ts`: model selection, settings and start parameters.
pub(crate) fn selection(options: Option<Value>) -> ModelSelection {
    let mut value = json!({"instanceId": "opencode", "model": "test/model"});
    if let Some(options) = options {
        value["options"] = options;
    }
    serde_json::from_value(value).expect("model selection")
}

pub(crate) fn settings() -> Settings {
    Settings {
        model_selection: selection(None),
        runtime_mode: RuntimeMode::FullAccess,
        interaction_mode: ProviderInteractionMode::Default,
    }
}

pub(crate) fn settings_mode(mode: RuntimeMode) -> Settings {
    Settings {
        runtime_mode: mode,
        ..settings()
    }
}

pub(crate) fn params() -> StartParams {
    StartParams {
        thread_id: "thread-v2".into(),
        cwd: "/tmp".into(),
        resume: None,
        settings: settings(),
        mcp: McpEndpoint {
            url: String::new(),
            bearer_token: String::new(),
        },
        instructions: None,
        launch: None,
        external_mcp_servers: Vec::new(),
        native_subagent_limit: None,
        skills: Default::default(),
        instance_id: "opencode".into(),
        external: None,
        additional_workspace_roots: Vec::new(),
    }
}

pub(crate) fn with_mcp(mut params: StartParams) -> StartParams {
    params.mcp = McpEndpoint {
        url: "http://127.0.0.1:1/mcp".into(),
        bearer_token: "synthetic-token".into(),
    };
    params
}

pub(crate) fn input(id: &str, text: &str) -> Vec<Input> {
    vec![Input {
        input_id: InputId::new(id),
        text: text.into(),
        attachments: Vec::new(),
    }]
}

/// The TS `async () => {}` timer: every wait ends at once (unless already cancelled).
pub(crate) fn instant() -> Delay {
    Arc::new(|_, signal: Signal| {
        Box::pin(async move {
            if signal.aborted() {
                Err(Cancelled)
            } else {
                Ok(())
            }
        })
    })
}

/// A timer that reports each wait and holds it until `gate` fires (or its signal does).
pub(crate) fn held(gate: Signal, reached: mpsc::UnboundedSender<Duration>) -> Delay {
    Arc::new(move |duration, signal: Signal| {
        let gate = gate.clone();
        let reached = reached.clone();
        Box::pin(async move {
            let _ = reached.send(duration);
            tokio::select! {
                _ = gate.cancelled() => Ok(()),
                _ = signal.cancelled() => Err(Cancelled),
            }
        })
    })
}

/// Let in-flight events and spawned tasks run (the TS `tick()`, generously).
pub(crate) async fn tick() {
    tokio::time::sleep(Duration::from_millis(60)).await;
}
