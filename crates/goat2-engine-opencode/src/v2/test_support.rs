//! Test doubles for the OpenCode 2 I/O tests: an axum mock of the 2.x server's `/api/info` and
//! `/api/event` routes (the helper's `test/fakes/opencode2-runtime.ts` state: requests,
//! authorizations, a held subscription, an early event, stream control) and a fake owned [Server]
//! (the fake module's `startFakeServer`: counts closes, exits on demand).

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
use serde_json::json;
use tokio::sync::{Notify, mpsc, oneshot, watch};

use crate::runtime::{
    http::basic_auth_header,
    server::{Server, SharedServer},
};

use super::runtime::{LaunchRequest, Launcher};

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
