//! Test doubles for the OpenCode 2 I/O tests: an axum mock of the 2.x server's `/api/info` and
//! `/api/event` routes (the helper's `test/fakes/opencode2-runtime.ts` state: requests,
//! authorizations, a held subscription, an early event, stream control) and a fake owned [Server]
//! (the fake module's `startFakeServer`: counts closes, exits on demand).
//!
//! A [RecordingSink] records every event as the helper's JSON event line
//! (`apps/engine-helper/PROTOCOL.md`), so session assertions read like the TS tests.

use std::{
    convert::Infallible,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicUsize, Ordering},
    },
    time::Duration,
};

use async_trait::async_trait;
use axum::{
    Router,
    body::{Body, Bytes},
    extract::State,
    http::{HeaderMap, StatusCode, Uri, header},
    response::{IntoResponse, Response},
    routing::get,
};
use goat2_contracts::{
    ContentStreamKind, InputId, RequestKind, ThreadTokenUsageSnapshot, TurnItemStatus,
};
use goat2_engine_api::{SteerStatus, TurnOutcome};
use serde_json::{Value, json};
use tokio::sync::{Notify, mpsc, oneshot, watch};

use crate::runtime::{
    http::basic_auth_header,
    server::{Server, SharedServer},
};

use super::runtime::{LaunchRequest, Launcher};

use crate::seam::{LogLevel, Sink};

/// The mock's state; tests change it between steps.
pub(crate) struct MockState {
    pub requests: Vec<String>,
    pub authorizations: Vec<String>,
    /// The only password the mock accepts; None accepts any (and none).
    pub password: Option<String>,
    pub info_status: u16,
    pub version: String,
    pub event_status: u16,
    pub event_type: String,
    pub early_event: bool,
    /// Raw chunks every new stream starts with (after the early event).
    pub early_chunks: Vec<String>,
    /// Holds the next `/api/event` answer until the sender fires (or is dropped).
    pub hold: Option<oneshot::Receiver<()>>,
    /// One sender per accepted stream; dropping it ends that stream.
    pub streams: Vec<Option<mpsc::UnboundedSender<Bytes>>>,
}

/// A running mock; dropping it stops serving.
pub(crate) struct Mock {
    pub url: String,
    pub state: Arc<Mutex<MockState>>,
    /// Notified when an `/api/event` request arrives.
    pub requested: Arc<Notify>,
    /// Counts stream bodies the server stopped sending (the client went away).
    pub cancelled: Arc<AtomicUsize>,
    task: tokio::task::JoinHandle<()>,
}

impl Drop for Mock {
    fn drop(&mut self) {
        self.task.abort();
    }
}

#[derive(Clone)]
struct Shared {
    state: Arc<Mutex<MockState>>,
    requested: Arc<Notify>,
    cancelled: Arc<AtomicUsize>,
}

struct CancelGuard(Arc<AtomicUsize>);
impl Drop for CancelGuard {
    fn drop(&mut self) {
        self.0.fetch_add(1, Ordering::SeqCst);
    }
}

fn record(shared: &Shared, uri: &Uri, headers: &HeaderMap) -> bool {
    let mut state = shared.state.lock().unwrap();
    state.requests.push(uri.path().to_owned());
    let authorization = headers
        .get(header::AUTHORIZATION)
        .and_then(|value| value.to_str().ok())
        .unwrap_or_default()
        .to_owned();
    state.authorizations.push(authorization.clone());
    state
        .password
        .as_ref()
        .is_none_or(|password| authorization == basic_auth_header(password))
}

async fn info(State(shared): State<Shared>, uri: Uri, headers: HeaderMap) -> Response {
    if !record(&shared, &uri, &headers) {
        return (
            StatusCode::UNAUTHORIZED,
            axum::Json(json!({"message":"no"})),
        )
            .into_response();
    }
    let (status, version) = {
        let state = shared.state.lock().unwrap();
        (state.info_status, state.version.clone())
    };
    let status = StatusCode::from_u16(status).unwrap();
    (
        status,
        axum::Json(json!({"version": version, "pid": 1, "urls": [], "paths": {"tmp": "/tmp"}})),
    )
        .into_response()
}

async fn event(State(shared): State<Shared>, uri: Uri, headers: HeaderMap) -> Response {
    let authorized = record(&shared, &uri, &headers);
    let hold = shared.state.lock().unwrap().hold.take();
    shared.requested.notify_one();
    if let Some(hold) = hold {
        let _ = hold.await;
    }
    if !authorized {
        return StatusCode::UNAUTHORIZED.into_response();
    }
    let (tx, rx) = mpsc::unbounded_channel::<Bytes>();
    let (status, content_type) = {
        let mut state = shared.state.lock().unwrap();
        if state.early_event {
            let _ = tx.send(Bytes::from_static(
                b"data: {\"id\":\"evt-1\",\"type\":\"test\",\"data\":{}}\n\n",
            ));
        }
        for chunk in &state.early_chunks {
            let _ = tx.send(Bytes::from(chunk.clone()));
        }
        state.streams.push(Some(tx));
        (state.event_status, state.event_type.clone())
    };
    let guard = CancelGuard(shared.cancelled.clone());
    let body = futures_util::stream::unfold((rx, guard), |(mut rx, guard)| async move {
        rx.recv()
            .await
            .map(|chunk| (Ok::<_, Infallible>(chunk), (rx, guard)))
    });
    Response::builder()
        .status(status)
        .header(header::CONTENT_TYPE, content_type)
        .body(Body::from_stream(body))
        .unwrap()
}

impl Mock {
    /// The info and event routes plus `extra` routes, on 127.0.0.1.
    pub(crate) async fn start(extra: Router) -> Self {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        Self::serve(listener, extra)
    }

    /// [Mock::start] on a listener the test bound.
    pub(crate) fn serve(listener: tokio::net::TcpListener, extra: Router) -> Self {
        let state = Arc::new(Mutex::new(MockState {
            requests: Vec::new(),
            authorizations: Vec::new(),
            password: Some(PASSWORD.into()),
            info_status: 200,
            version: "2.0.28".into(),
            event_status: 200,
            event_type: "text/event-stream".into(),
            early_event: false,
            early_chunks: Vec::new(),
            hold: None,
            streams: Vec::new(),
        }));
        let shared = Shared {
            state: state.clone(),
            requested: Arc::new(Notify::new()),
            cancelled: Arc::new(AtomicUsize::new(0)),
        };
        let app = Router::new()
            .route("/api/info", get(info))
            .route("/api/event", get(event))
            .with_state(shared.clone())
            .merge(extra);
        let url = format!("http://{}", listener.local_addr().unwrap());
        // Small writes (keep-alives) leave at once, so paused-time tests see them.
        let listener = axum::serve::ListenerExt::tap_io(listener, |tcp| {
            let _ = tcp.set_nodelay(true);
        });
        let task = tokio::spawn(async move {
            let _ = axum::serve(listener, app).await;
        });
        Self {
            url,
            state,
            requested: shared.requested,
            cancelled: shared.cancelled,
            task,
        }
    }

    /// Hold the next subscription; fire (or drop) the sender to release it.
    pub(crate) fn hold_next(&self) -> oneshot::Sender<()> {
        let (tx, rx) = oneshot::channel();
        self.state.lock().unwrap().hold = Some(rx);
        tx
    }

    /// Send raw bytes on stream `index`.
    pub(crate) fn push(&self, index: usize, bytes: &'static [u8]) {
        let state = self.state.lock().unwrap();
        if let Some(Some(stream)) = state.streams.get(index) {
            let _ = stream.send(Bytes::from_static(bytes));
        }
    }

    /// Send one JSON event on the newest stream.
    pub(crate) fn emit(&self, event: serde_json::Value) {
        let state = self.state.lock().unwrap();
        if let Some(Some(stream)) = state.streams.last() {
            let _ = stream.send(Bytes::from(format!("data: {event}\n\n")));
        }
    }

    /// End stream `index` (EOF).
    pub(crate) fn end(&self, index: usize) {
        if let Some(stream) = self.state.lock().unwrap().streams.get_mut(index) {
            stream.take();
        }
    }

    pub(crate) fn requests(&self) -> Vec<String> {
        self.state.lock().unwrap().requests.clone()
    }

    pub(crate) fn event_requests(&self) -> usize {
        self.requests()
            .iter()
            .filter(|path| *path == "/api/event")
            .count()
    }

    /// Wait (bounded) until at least `count` stream bodies were dropped.
    pub(crate) async fn wait_cancelled(&self, count: usize) -> bool {
        for _ in 0..200 {
            if self.cancelled.load(Ordering::SeqCst) >= count {
                return true;
            }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
        false
    }
}

/// The password test servers expect.
pub(crate) const PASSWORD: &str = "pw";

/// A fake owned server in front of a mock: it never runs a process, counts closes and exits when
/// told (an exit after close is not reported, as for [crate::runtime::server::OwnedServer]).
pub(crate) struct FakeServer {
    url: String,
    /// Preset, or taken from the first launch request (the fake module got the password too).
    password: std::sync::OnceLock<String>,
    closes: AtomicUsize,
    closed: AtomicBool,
    exit: watch::Sender<bool>,
}

impl FakeServer {
    pub(crate) fn new(url: &str, password: &str) -> Arc<Self> {
        let preset = std::sync::OnceLock::new();
        if !password.is_empty() {
            let _ = preset.set(password.to_owned());
        }
        Arc::new(Self {
            url: url.to_owned(),
            password: preset,
            closes: AtomicUsize::new(0),
            closed: AtomicBool::new(false),
            exit: watch::channel(false).0,
        })
    }

    pub(crate) fn exit(&self) {
        self.exit.send_replace(true);
    }

    pub(crate) fn closes(&self) -> usize {
        self.closes.load(Ordering::SeqCst)
    }
}

#[async_trait]
impl Server for FakeServer {
    fn url(&self) -> &str {
        &self.url
    }
    fn password(&self) -> &str {
        self.password.get().map(String::as_str).unwrap_or_default()
    }
    fn is_external(&self) -> bool {
        false
    }
    async fn exited(&self) {
        let mut exit = self.exit.subscribe();
        let _ = exit.wait_for(|gone| *gone).await;
        if self.closed.load(Ordering::SeqCst) {
            std::future::pending::<()>().await;
        }
    }
    async fn close(&self) {
        self.closed.store(true, Ordering::SeqCst);
        self.closes.fetch_add(1, Ordering::SeqCst);
    }
}

/// What a fake launcher was asked to start.
#[derive(Debug, Clone)]
pub(crate) struct Started {
    pub cwd: std::path::PathBuf,
    pub launch: Option<goat2_engine_api::LaunchSpec>,
    pub password: String,
}

/// A launcher that hands out `server` (which adopts the generated password unless preset) and
/// records each request.
pub(crate) fn launcher(server: Arc<FakeServer>, started: Arc<Mutex<Vec<Started>>>) -> Launcher {
    Arc::new(move |request: LaunchRequest| {
        let server = server.clone();
        let started = started.clone();
        Box::pin(async move {
            let _ = server.password.set(request.password.clone());
            started.lock().unwrap().push(Started {
                cwd: request.cwd,
                launch: request.launch,
                password: request.password,
            });
            Ok(server as SharedServer)
        })
    })
}

#[derive(Default)]
pub(crate) struct RecordingSink {
    accounts: Mutex<Vec<goat2_engine_api::AccountSignal>>,
    events: Mutex<Vec<Value>>,
    failures: Mutex<Vec<String>>,
    logs: Mutex<Vec<(LogLevel, String)>>,
    secrets: Mutex<Vec<String>>,
}

fn to_json<T: serde::Serialize>(value: T) -> Value {
    serde_json::to_value(value).unwrap_or(Value::Null)
}

impl RecordingSink {
    pub(crate) fn new() -> Arc<Self> {
        Arc::new(Self::default())
    }

    /// What the sink was told about the account, in order.
    pub(crate) fn accounts(&self) -> Vec<goat2_engine_api::AccountSignal> {
        self.accounts.lock().unwrap().clone()
    }

    fn push(&self, event: Value) {
        self.events.lock().unwrap().push(event);
    }

    pub(crate) fn events(&self) -> Vec<Value> {
        self.events.lock().unwrap().clone()
    }

    pub(crate) fn failures(&self) -> Vec<String> {
        self.failures.lock().unwrap().clone()
    }

    pub(crate) fn logs(&self) -> Vec<(LogLevel, String)> {
        self.logs.lock().unwrap().clone()
    }

    pub(crate) fn secrets(&self) -> Vec<String> {
        self.secrets.lock().unwrap().clone()
    }

    /// Events of one type.
    pub(crate) fn of(&self, kind: &str) -> Vec<Value> {
        self.events()
            .into_iter()
            .filter(|event| event["type"] == kind)
            .collect()
    }

    /// How many events satisfy `predicate`.
    pub(crate) fn count(&self, predicate: impl Fn(&Value) -> bool) -> usize {
        self.events()
            .iter()
            .filter(|event| predicate(event))
            .count()
    }

    /// Index of the first event satisfying `predicate`.
    pub(crate) fn position(&self, predicate: impl Fn(&Value) -> bool) -> Option<usize> {
        self.events().iter().position(predicate)
    }

    /// All `text_delta` texts joined.
    pub(crate) fn text(&self) -> String {
        self.of("text_delta")
            .iter()
            .filter_map(|event| event["text"].as_str().map(str::to_owned))
            .collect()
    }

    /// The `text_delta` texts one by one.
    pub(crate) fn texts(&self) -> Vec<String> {
        self.of("text_delta")
            .iter()
            .filter_map(|event| event["text"].as_str().map(str::to_owned))
            .collect()
    }

    /// `turn_finished` outcome types in order.
    pub(crate) fn finished(&self) -> Vec<String> {
        self.of("turn_finished")
            .iter()
            .filter_map(|event| event["outcome"]["type"].as_str().map(str::to_owned))
            .collect()
    }

    /// Wait (bounded) until `predicate` holds over the recorded events; false on timeout.
    pub(crate) async fn wait_until(&self, predicate: impl Fn(&RecordingSink) -> bool) -> bool {
        let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
        while tokio::time::Instant::now() < deadline {
            if predicate(self) {
                return true;
            }
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        predicate(self)
    }
}

impl Sink for RecordingSink {
    fn text_delta(&self, turn_id: &str, item_id: &str, text: &str) {
        self.push(
            json!({"type": "text_delta", "turnId": turn_id, "itemId": item_id, "text": text}),
        );
    }
    fn content_delta(&self, turn_id: &str, item_id: &str, kind: ContentStreamKind, text: &str) {
        self.push(json!({"type": "content_delta", "turnId": turn_id, "itemId": item_id, "streamKind": to_json(kind), "text": text}));
    }
    fn item_completed(&self, turn_id: &str, item: Value, locator: Option<(String, String)>) {
        let locator = locator.map(|(turn, item)| json!({"turnId": turn, "itemId": item}));
        self.push(
            json!({"type": "item_completed", "turnId": turn_id, "item": item, "locator": locator}),
        );
    }
    fn request_opened(
        &self,
        turn_id: &str,
        key: &str,
        item_id: Option<&str>,
        kind: RequestKind,
        summary: &str,
        item: Option<Value>,
    ) {
        self.push(json!({"type": "request_opened", "turnId": turn_id, "key": key, "itemId": item_id, "kind": to_json(kind), "summary": summary, "item": item}));
    }
    fn request_closed(&self, key: &str) {
        self.push(json!({"type": "request_closed", "key": key}));
    }
    fn session_request_opened(
        &self,
        key: &str,
        item_id: Option<&str>,
        kind: RequestKind,
        summary: &str,
        item: Option<Value>,
    ) {
        self.push(json!({"type": "session_request_opened", "key": key, "itemId": item_id, "kind": to_json(kind), "summary": summary, "item": item}));
    }
    fn continuation_requested(&self, key: &str, text: &str) {
        self.push(json!({"type": "continuation_requested", "key": key, "text": text}));
    }
    fn continuation_withdrawn(&self, key: &str) {
        self.push(json!({"type": "continuation_withdrawn", "key": key}));
    }
    fn auth_required(
        &self,
        turn_id: Option<&str>,
        url: Option<&str>,
        message: &str,
        key: Option<&str>,
    ) {
        self.push(json!({"type": "auth_required", "turnId": turn_id, "url": url, "message": message, "key": key}));
    }
    fn usage_limited(&self, turn_id: Option<&str>, message: &str, reset_at: Option<&str>) {
        self.push(json!({"type": "usage_limited", "turnId": turn_id, "message": message, "resetAt": reset_at}));
    }
    fn provider_retry(
        &self,
        turn_id: &str,
        failure: goat2_contracts::ProviderFailure,
        retry: goat2_contracts::ProviderRetry,
    ) {
        self.push(json!({"type": "provider_retry", "turnId": turn_id, "failure": failure, "retry": retry}));
    }
    fn account_signal(&self, signal: goat2_engine_api::AccountSignal) {
        self.accounts.lock().unwrap().push(signal);
    }
    fn token_usage(&self, turn_id: Option<&str>, usage: ThreadTokenUsageSnapshot) {
        self.push(json!({"type": "token_usage", "turnId": turn_id, "usage": to_json(usage)}));
    }
    fn subagent_update(
        &self,
        turn_id: Option<&str>,
        subagent_id: &str,
        status: TurnItemStatus,
        title: Option<&str>,
        progress: Option<&str>,
    ) {
        self.push(json!({"type": "subagent_update", "turnId": turn_id, "subagentId": subagent_id, "status": to_json(status), "title": title, "progress": progress}));
    }
    fn goal_updated(&self, goal: Option<goat2_contracts::ProviderGoal>) {
        self.push(json!({"type": "goal_updated", "goal": goal}));
    }
    fn turn_finished(&self, turn_id: &str, outcome: TurnOutcome) {
        let outcome = match outcome {
            TurnOutcome::Done => json!({"type": "done"}),
            TurnOutcome::Interrupted => json!({"type": "interrupted"}),
            TurnOutcome::Failed { reason } => json!({"type": "failed", "reason": reason}),
        };
        self.push(json!({"type": "turn_finished", "turnId": turn_id, "outcome": outcome}));
    }
    fn steer_updated(&self, turn_id: &str, input_ids: Vec<InputId>, status: SteerStatus) {
        let status = match status {
            SteerStatus::Completed => json!({"type": "completed"}),
            SteerStatus::Cancelled { reason } => json!({"type": "cancelled", "reason": reason}),
        };
        self.push(json!({"type": "steer_updated", "turnId": turn_id, "inputIds": to_json(input_ids), "status": status}));
    }
    fn exited(&self, reason: &str) {
        self.failures.lock().unwrap().push(reason.to_owned());
    }
    fn log(&self, level: LogLevel, message: &str) {
        self.logs.lock().unwrap().push((level, message.to_owned()));
    }
    fn add_secrets(&self, secrets: &[String]) {
        self.secrets.lock().unwrap().extend(secrets.iter().cloned());
    }
    fn now(&self) -> String {
        "2026-01-01T00:00:00Z".into()
    }
}
