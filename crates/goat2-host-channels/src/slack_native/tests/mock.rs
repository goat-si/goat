//! A mock Slack for the native runtime's tests: the Web API (`/api/<method>`), a Socket Mode
//! WebSocket (`/link/`) the test drives frame by frame, and a file host (`/files-pri/...`), all on
//! loopback. The runtime still checks the real Slack URLs; only the dial goes here.

use std::collections::{HashMap, VecDeque};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use axum::Router;
use axum::body::Bytes;
use axum::extract::ws::{Message, WebSocket, WebSocketUpgrade};
use axum::extract::{Path, RawQuery, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::{any, get};
use futures_util::{SinkExt, StreamExt};
use serde_json::{Map, Value, json};
use tokio::sync::{mpsc, watch};

use crate::slack_native::sidecar::ReconnectPolicy;
use crate::slack_native::transport::{NativeSlackOptions, NativeSlackTransport};
use crate::slack_transport::{SlackBridgeEvent, SlackTransport, SlackTransportError};

pub const BOT_TOKEN: &str = "xoxb-1111-2222-botsecretvalue";
pub const APP_TOKEN: &str = "xapp-1-A0111-3333-appsecretvalue";
pub const USER_TOKEN: &str = "xoxp-4444-usersecretvalue";
pub const WAIT: Duration = Duration::from_secs(10);

/// One request Slack received.
#[derive(Debug, Clone)]
pub struct Call {
    pub method: String,
    pub auth: Option<String>,
    pub body: Map<String, Value>,
}

/// A canned answer: status, JSON body (or raw bytes for files), headers.
#[derive(Debug, Clone)]
pub struct Answer {
    pub status: u16,
    pub body: Vec<u8>,
    pub headers: Vec<(String, String)>,
}

impl Answer {
    pub fn json(body: Value) -> Self {
        Self {
            status: 200,
            body: body.to_string().into_bytes(),
            headers: vec![("content-type".into(), "application/json".into())],
        }
    }

    pub fn status(status: u16, body: Value) -> Self {
        Self {
            status,
            ..Self::json(body)
        }
    }

    pub fn header(mut self, name: &str, value: &str) -> Self {
        self.headers.push((name.into(), value.into()));
        self
    }
}

#[derive(Default)]
pub struct MockState {
    calls: Mutex<Vec<Call>>,
    answers: Mutex<HashMap<String, VecDeque<Answer>>>,
    socket_out: Mutex<Option<mpsc::UnboundedSender<String>>>,
    from_client: Mutex<Option<mpsc::UnboundedSender<String>>>,
    sockets: Mutex<Option<watch::Sender<u32>>>,
}

pub struct Mock {
    pub state: Arc<MockState>,
    pub origin: String,
    pub acks: mpsc::UnboundedReceiver<String>,
    sockets: watch::Receiver<u32>,
}

fn parse_form(raw: &str) -> Map<String, Value> {
    url::form_urlencoded::parse(raw.as_bytes())
        .map(|(k, v)| (k.into_owned(), Value::String(v.into_owned())))
        .collect()
}

fn default_answer(method: &str) -> Answer {
    Answer::json(match method {
        "auth.test" => {
            json!({ "ok": true, "team_id": "T0123", "user_id": "U0BOT", "team": "Acme", "bot_id": "B0BOT" })
        }
        "apps.connections.open" => {
            json!({ "ok": true, "url": "wss://wss-primary.slack.com/link/?ticket=tkt-secret&app_id=A1" })
        }
        "chat.postMessage" => json!({ "ok": true, "ts": "1700000000.000100" }),
        "chat.startStream" => json!({ "ok": true, "ts": "1700000000.000200" }),
        _ => json!({ "ok": true }),
    })
}

fn respond(answer: Answer) -> Response {
    let mut response = (
        StatusCode::from_u16(answer.status).unwrap_or(StatusCode::OK),
        answer.body,
    )
        .into_response();
    for (name, value) in answer.headers {
        if let (Ok(name), Ok(value)) = (
            axum::http::HeaderName::from_bytes(name.as_bytes()),
            axum::http::HeaderValue::from_str(&value),
        ) {
            response.headers_mut().insert(name, value);
        }
    }
    response
}

impl MockState {
    fn record(&self, method: &str, headers: &HeaderMap, body: Map<String, Value>) -> Answer {
        let auth = headers
            .get("authorization")
            .and_then(|v| v.to_str().ok())
            .map(str::to_owned);
        self.calls.lock().unwrap().push(Call {
            method: method.to_owned(),
            auth,
            body,
        });
        self.answers
            .lock()
            .unwrap()
            .get_mut(method)
            .and_then(VecDeque::pop_front)
            .unwrap_or_else(|| default_answer(method))
    }
}

async fn api(
    State(state): State<Arc<MockState>>,
    Path(method): Path<String>,
    RawQuery(query): RawQuery,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    let text = String::from_utf8_lossy(&body).into_owned();
    let content_type = headers
        .get("content-type")
        .and_then(|v| v.to_str().ok())
        .unwrap_or_default();
    let mut fields = if content_type.starts_with("application/json") {
        serde_json::from_str::<Map<String, Value>>(&text).unwrap_or_default()
    } else {
        parse_form(&text)
    };
    fields.extend(parse_form(&query.unwrap_or_default()));
    respond(state.record(&method, &headers, fields))
}

async fn file(
    State(state): State<Arc<MockState>>,
    Path(path): Path<String>,
    headers: HeaderMap,
) -> Response {
    let key = format!("file:/files-pri/{path}");
    let answer = state.record(&key, &headers, Map::new());
    respond(answer)
}

async fn upload(State(state): State<Arc<MockState>>, headers: HeaderMap, body: Bytes) -> Response {
    let mut fields = Map::new();
    fields.insert("bytes".into(), json!(body.len()));
    respond(state.record("upload", &headers, fields))
}

async fn link(State(state): State<Arc<MockState>>, ws: WebSocketUpgrade) -> Response {
    ws.on_upgrade(move |socket| serve_socket(state, socket))
}

async fn serve_socket(state: Arc<MockState>, socket: WebSocket) {
    let (mut sink, mut stream) = socket.split();
    let (tx, mut rx) = mpsc::unbounded_channel::<String>();
    *state.socket_out.lock().unwrap() = Some(tx);
    if let Some(count) = state.sockets.lock().unwrap().as_ref() {
        count.send_modify(|n| *n += 1);
    }
    let from_client = state.from_client.lock().unwrap().clone();
    loop {
        tokio::select! {
            out = rx.recv() => match out {
                Some(frame) if frame == "__close__" => {
                    let _ = sink.send(Message::Close(None)).await;
                    return;
                }
                Some(frame) => {
                    if sink.send(Message::Text(frame.into())).await.is_err() {
                        return;
                    }
                }
                None => return,
            },
            incoming = stream.next() => match incoming {
                Some(Ok(Message::Text(text))) => {
                    if let Some(tx) = &from_client {
                        let _ = tx.send(text.to_string());
                    }
                }
                Some(Ok(Message::Close(_))) | None | Some(Err(_)) => return,
                Some(Ok(_)) => {}
            },
        }
    }
}

impl Mock {
    pub async fn start() -> Self {
        let state = Arc::new(MockState::default());
        let (acks_tx, acks) = mpsc::unbounded_channel();
        *state.from_client.lock().unwrap() = Some(acks_tx);
        let (count_tx, sockets) = watch::channel(0u32);
        *state.sockets.lock().unwrap() = Some(count_tx);
        let app = Router::new()
            .route("/api/{method}", any(api))
            .route("/link/", get(link))
            .route("/files-pri/{*path}", get(file))
            .route("/upload/{*path}", any(upload))
            .with_state(state.clone());
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move {
            let _ = axum::serve(listener, app).await;
        });
        Self {
            state,
            origin: format!("http://{addr}"),
            acks,
            sockets,
        }
    }

    pub fn answer(&self, method: &str, answer: Answer) {
        self.state
            .answers
            .lock()
            .unwrap()
            .entry(method.to_owned())
            .or_default()
            .push_back(answer);
    }

    pub fn calls(&self, method: &str) -> Vec<Call> {
        self.state
            .calls
            .lock()
            .unwrap()
            .iter()
            .filter(|c| c.method == method)
            .cloned()
            .collect()
    }

    pub fn all_calls(&self) -> Vec<Call> {
        self.state.calls.lock().unwrap().clone()
    }

    /// Waits until at least `n` sockets have connected.
    pub async fn wait_sockets(&mut self, n: u32) {
        tokio::time::timeout(WAIT, self.sockets.wait_for(|count| *count >= n))
            .await
            .expect("socket connected in time")
            .expect("mock alive");
    }

    /// Sends a frame to the client on the current socket.
    pub fn push(&self, frame: Value) {
        let out = self
            .state
            .socket_out
            .lock()
            .unwrap()
            .clone()
            .expect("a socket");
        out.send(frame.to_string()).expect("socket open");
    }

    /// Closes the current socket from Slack's side.
    pub fn drop_socket(&self) {
        if let Some(out) = self.state.socket_out.lock().unwrap().as_ref() {
            let _ = out.send("__close__".into());
        }
    }

    pub async fn next_ack(&mut self) -> Value {
        let frame = tokio::time::timeout(WAIT, self.acks.recv())
            .await
            .expect("ack in time")
            .expect("ack channel");
        serde_json::from_str(&frame).expect("ack is JSON")
    }

    /// No ACK arrives within `window` (the handoff deadline already passed when this is called).
    pub async fn no_ack_within(&mut self, window: Duration) {
        if let Ok(Some(frame)) = tokio::time::timeout(window, self.acks.recv()).await {
            panic!("unexpected ACK {frame}");
        }
    }
}

/// The transport under test, its events, and everything it emitted (for the leak check).
pub struct Harness {
    pub mock: Mock,
    pub transport: Arc<NativeSlackTransport>,
    events: mpsc::UnboundedReceiver<SlackBridgeEvent>,
    pub seen: Vec<String>,
}

impl Harness {
    pub async fn new() -> Self {
        Self::with_handoff(Duration::from_secs(5)).await
    }

    pub async fn with_handoff(handoff: Duration) -> Self {
        let mock = Mock::start().await;
        let (tx, events) = mpsc::unbounded_channel();
        let options = NativeSlackOptions {
            api_base_url: format!("{}/api", mock.origin),
            handoff_timeout: handoff,
            reconnect: ReconnectPolicy {
                initial_ms: 10,
                max_ms: 50,
                multiplier: 2.0,
                jitter_ratio: 0.0,
            },
            host_rewrite: Some(mock.origin.clone()),
        };
        let transport = NativeSlackTransport::new(tx, options).expect("transport");
        Self {
            mock,
            transport,
            events,
            seen: Vec::new(),
        }
    }

    pub async fn req(&mut self, method: &str, params: Value) -> Result<Value, SlackTransportError> {
        let answer = self.transport.request(method, params, WAIT).await;
        self.seen.push(format!("{answer:?}"));
        answer
    }

    pub async fn ok(&mut self, method: &str, params: Value) -> Value {
        self.req(method, params)
            .await
            .unwrap_or_else(|e| panic!("{method}: {e:?}"))
    }

    /// The next event matching `pick` (others are kept in the leak log only).
    pub async fn event<T>(&mut self, mut pick: impl FnMut(&SlackBridgeEvent) -> Option<T>) -> T {
        let deadline = tokio::time::Instant::now() + WAIT;
        loop {
            let event = tokio::time::timeout_at(deadline, self.events.recv())
                .await
                .expect("event in time")
                .expect("event channel open");
            self.seen.push(format!("{event:?}"));
            if let Some(found) = pick(&event) {
                return found;
            }
        }
    }

    /// The next sidecar event of `kind`.
    pub async fn sidecar(&mut self, kind: &str) -> Value {
        self.event(|e| match e {
            SlackBridgeEvent::Sidecar { event, .. } if event["type"] == kind => Some(event.clone()),
            _ => None,
        })
        .await
    }

    /// The next status event in `state`.
    pub async fn status(&mut self, state: &str) -> Value {
        self.event(|e| match e {
            SlackBridgeEvent::Sidecar { event, .. }
                if event["type"] == "status" && event["status"]["state"] == state =>
            {
                Some(event["status"].clone())
            }
            _ => None,
        })
        .await
    }

    /// The next inbound handoff: (handoff id, envelope).
    pub async fn inbound(&mut self) -> (String, Value) {
        self.event(|e| match e {
            SlackBridgeEvent::Inbound {
                handoff_id,
                envelope,
                ..
            } => Some((handoff_id.clone(), envelope.clone())),
            _ => None,
        })
        .await
    }

    /// Starts `slack-main` under lease 1 and waits for its socket and `hello`.
    pub async fn start(&mut self, extra: Value) -> Value {
        let mut params = json!({
            "connectionId": "slack-main",
            "appToken": APP_TOKEN,
            "botToken": BOT_TOKEN,
            "botUserId": "U0BOT",
            "teamId": "T0123",
            "leaseSeq": 1,
            "agentEvents": true,
        });
        if let (Some(target), Some(more)) = (params.as_object_mut(), extra.as_object()) {
            target.extend(more.clone());
        }
        let status = self.ok("slack/start", params).await;
        self.mock.wait_sockets(1).await;
        self.mock.push(
            json!({ "type": "hello", "connection_info": { "approximate_connection_time": 3600 } }),
        );
        self.status("connected").await;
        status
    }

    /// No token ever left the runtime in an answer or an event.
    pub fn assert_no_secret(&self) {
        for line in &self.seen {
            for secret in [BOT_TOKEN, APP_TOKEN, USER_TOKEN, "tkt-secret"] {
                assert!(!line.contains(secret), "secret leaked: {line}");
            }
        }
    }
}

/// An `events_api` envelope carrying `event`.
pub fn events_api(envelope_id: &str, event_id: &str, event: Value) -> Value {
    json!({
        "type": "events_api",
        "envelope_id": envelope_id,
        "payload": {
            "type": "event_callback",
            "team_id": "T0123",
            "event_id": event_id,
            "event_time": 1_700_000_000,
            "event": event,
        },
    })
}

/// A DM from U0ALICE.
pub fn dm(text: &str, ts: &str) -> Value {
    json!({
        "type": "message",
        "channel": "D0DM",
        "channel_type": "im",
        "user": "U0ALICE",
        "text": text,
        "ts": ts,
        "client_msg_id": "cm-1",
    })
}
