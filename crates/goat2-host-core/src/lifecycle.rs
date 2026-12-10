//! What the app needs to quit well (PRD /lifecycle "앱을 끌 때"): how much work this host runs, and
//! the two answers to "N threads running on this Mac will stop": keep the host running in the
//! background (detach: it no longer exits when the app's stdin closes and becomes `owner:
//! service` in `host.json`, so no app stops it again), or stop it. Every route needs the UI token.
//! `goat2-host stop` uses the stop route with the token from `host.json`.
//!
//! The host decides between detach and the app's stop: one state (owned, detached, stopping) under
//! one lock. `POST /lifecycle/stop-if-owned` (the app ending the host it started) is refused with
//! 409 once the host is detached; `POST /lifecycle/detach` is refused with 409 once it is stopping.
//! So a stale view in the app can never stop a detached host or detach a stopping one.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use axum::Router;
use axum::extract::State;
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use serde_json::json;

use crate::config::HostOwner;
use crate::core::Host;
use crate::server::HostJsonSnapshots;

/// Shared between the routes and `main` (stdin watcher, stop).
/// Who may end this host.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Ownership {
    /// The app that started it may stop it.
    Owned,
    /// Kept running without the app: only an explicit stop (CLI) ends it.
    Detached,
    /// A stop was accepted.
    Stopping,
}

pub struct Lifecycle {
    state: std::sync::Mutex<Ownership>,
    /// Detached at some point (also while stopping): stdin EOF no longer ends the host.
    detached: AtomicBool,
    stop: tokio::sync::Notify,
    stop_requested: AtomicBool,
    snapshots: Arc<HostJsonSnapshots>,
}

/// Why a lifecycle change was refused.
#[derive(Debug, PartialEq, Eq)]
pub enum Refused {
    Detached,
    Stopping,
    /// Work is running (this many threads).
    Busy(usize),
    Failed(String),
}

impl Lifecycle {
    pub fn new(snapshots: Arc<HostJsonSnapshots>, owner: HostOwner) -> Arc<Self> {
        let service = owner == HostOwner::Service;
        Arc::new(Self {
            state: std::sync::Mutex::new(if service {
                Ownership::Detached
            } else {
                Ownership::Owned
            }),
            detached: AtomicBool::new(service),
            stop: tokio::sync::Notify::new(),
            stop_requested: AtomicBool::new(false),
            snapshots,
        })
    }

    /// True once nothing should end this host when its parent goes (service, or detached).
    pub fn detached(&self) -> bool {
        self.detached.load(Ordering::SeqCst)
    }

    /// True as soon as a stop has been accepted, even while shutdown is still in progress.
    pub fn stopping(&self) -> bool {
        *self.state.lock().expect("lifecycle") == Ownership::Stopping
    }

    /// Keep running without the app: ignore stdin EOF, record `owner: service`. Refused once a
    /// stop was accepted.
    pub fn detach(&self) -> Result<(), Refused> {
        let mut state = self.state.lock().expect("lifecycle");
        match *state {
            Ownership::Stopping => Err(Refused::Stopping),
            Ownership::Detached => Ok(()),
            Ownership::Owned => {
                self.snapshots
                    .set_owner(HostOwner::Service)
                    .map_err(Refused::Failed)?;
                self.detached.store(true, Ordering::SeqCst);
                *state = Ownership::Detached;
                Ok(())
            }
        }
    }

    /// The app ending the host it started (its stop request, or its stdin closing): refused once
    /// the host was ever detached, also after an explicit stop began.
    pub fn stop_if_owned(&self) -> Result<(), Refused> {
        let mut state = self.state.lock().expect("lifecycle");
        if self.detached.load(Ordering::SeqCst) || *state == Ownership::Detached {
            return Err(Refused::Detached);
        }
        *state = Ownership::Stopping;
        drop(state);
        self.notify_stop();
        Ok(())
    }

    /// An explicit stop (`goat2-host stop`, a person): accepted in every state.
    pub fn request_stop(&self) {
        *self.state.lock().expect("lifecycle") = Ownership::Stopping;
        self.notify_stop();
    }

    /// The app that proved it started this host replacing it (Restart GOAT host): accepted only
    /// while the host is app-owned and `busy` reports no running work, decided under the lock
    /// that also decides a detach. A run that starts after this is fenced by shutdown.
    pub fn stop_if_owned_and_idle(&self, busy: impl FnOnce() -> usize) -> Result<(), Refused> {
        let mut state = self.state.lock().expect("lifecycle");
        if self.detached.load(Ordering::SeqCst) || *state == Ownership::Detached {
            return Err(Refused::Detached);
        }
        if *state == Ownership::Stopping {
            return Err(Refused::Stopping);
        }
        let running = busy();
        if running > 0 {
            return Err(Refused::Busy(running));
        }
        *state = Ownership::Stopping;
        drop(state);
        self.notify_stop();
        Ok(())
    }

    fn notify_stop(&self) {
        self.stop_requested.store(true, Ordering::SeqCst);
        self.stop.notify_waiters();
    }

    /// Resolves when a stop was requested (also if it was requested before the call).
    pub async fn stopped(&self) {
        loop {
            let notified = self.stop.notified();
            if self.stop_requested.load(Ordering::SeqCst) {
                return;
            }
            notified.await;
        }
    }
}

#[derive(Clone)]
struct App {
    host: Host,
    lifecycle: Arc<Lifecycle>,
}

/// SIGINT and SIGTERM: an explicit stop, marked under the lifecycle lock before `stop` hears of
/// it, so a detach from then on is refused (409) instead of answered 200 by a host that is ending.
/// The SIGTERM handler is installed before this returns. Call inside the Tokio runtime.
pub fn stop_on_signals(
    lifecycle: Arc<Lifecycle>,
    stop: tokio::sync::mpsc::UnboundedSender<&'static str>,
) {
    // Both handlers are installed before this returns (a signal right after start is a stop,
    // never the default termination that would leave engine groups running).
    #[cfg(unix)]
    if let Ok(mut interrupt) =
        tokio::signal::unix::signal(tokio::signal::unix::SignalKind::interrupt())
    {
        let lifecycle = lifecycle.clone();
        let stop = stop.clone();
        tokio::spawn(async move {
            if interrupt.recv().await.is_some() {
                lifecycle.request_stop();
                let _ = stop.send("interrupt");
            }
        });
    }
    #[cfg(not(unix))]
    if let Ok(mut interrupt) = tokio::signal::windows::ctrl_c() {
        let lifecycle = lifecycle.clone();
        let stop = stop.clone();
        tokio::spawn(async move {
            if interrupt.recv().await.is_some() {
                lifecycle.request_stop();
                let _ = stop.send("interrupt");
            }
        });
    }
    #[cfg(unix)]
    if let Ok(mut term) = tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())
    {
        tokio::spawn(async move {
            if term.recv().await.is_some() {
                lifecycle.request_stop();
                let _ = stop.send("terminate");
            }
        });
    }
    #[cfg(not(unix))]
    let _ = (lifecycle, stop);
}

fn authorized(app: &App, headers: &HeaderMap) -> bool {
    let expected = crate::api::WsHost::ui_token(&app.host);
    headers
        .get(axum::http::header::AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
        .and_then(|s| s.strip_prefix("Bearer "))
        .is_some_and(|s| crate::util::token_eq(s, &expected))
}

pub fn router(host: Host, lifecycle: Arc<Lifecycle>) -> Router {
    Router::new()
        .route("/lifecycle", get(status))
        .route("/lifecycle/detach", post(detach))
        .route("/lifecycle/stop", post(stop))
        .route("/lifecycle/stop-if-owned", post(stop_if_owned))
        .route("/lifecycle/stop-if-idle", post(stop_if_idle))
        .route("/lifecycle/cua/session-lock", post(cua_session_lock))
        .route(
            "/lifecycle/cua/invalidate-readiness",
            post(cua_invalidate_readiness),
        )
        .route("/lifecycle/cua/emergency-stop", post(cua_emergency_stop))
        .route("/lifecycle/cua/status", get(cua_status))
        .route("/lifecycle/cua/events", get(cua_events))
        .route("/lifecycle/cua/permissions", get(cua_permissions))
        .route(
            "/lifecycle/cua/permissions/request",
            post(cua_request_permissions),
        )
        .with_state(App { host, lifecycle })
}

async fn status(State(app): State<App>, headers: HeaderMap) -> Response {
    if !authorized(&app, &headers) {
        return StatusCode::UNAUTHORIZED.into_response();
    }
    axum::Json(json!({
        "busyThreads": app.host.busy_threads(),
        "detached": app.lifecycle.detached(),
        "stopping": app.lifecycle.stopping(),
    }))
    .into_response()
}

async fn detach(State(app): State<App>, headers: HeaderMap) -> Response {
    if !authorized(&app, &headers) {
        return StatusCode::UNAUTHORIZED.into_response();
    }
    match app.lifecycle.detach() {
        Ok(()) => axum::Json(json!({ "detached": true, "owner": "service" })).into_response(),
        // A detach never reports busy work; both refuse the same way.
        Err(Refused::Stopping | Refused::Busy(_)) => (
            StatusCode::CONFLICT,
            axum::Json(json!({ "refused": "stopping" })),
        )
            .into_response(),
        Err(Refused::Detached) => axum::Json(json!({ "detached": true })).into_response(),
        Err(Refused::Failed(err)) => (StatusCode::INTERNAL_SERVER_ERROR, err).into_response(),
    }
}

async fn stop_if_owned(State(app): State<App>, headers: HeaderMap) -> Response {
    if !authorized(&app, &headers) {
        return StatusCode::UNAUTHORIZED.into_response();
    }
    match app.lifecycle.stop_if_owned() {
        Ok(()) => axum::Json(json!({ "stopping": true })).into_response(),
        Err(_) => (
            StatusCode::CONFLICT,
            axum::Json(json!({ "refused": "detached" })),
        )
            .into_response(),
    }
}

async fn stop(State(app): State<App>, headers: HeaderMap) -> Response {
    if !authorized(&app, &headers) {
        return StatusCode::UNAUTHORIZED.into_response();
    }
    app.lifecycle.request_stop();
    axum::Json(json!({ "stopping": true })).into_response()
}

async fn stop_if_idle(State(app): State<App>, headers: HeaderMap) -> Response {
    if !authorized(&app, &headers) {
        return StatusCode::UNAUTHORIZED.into_response();
    }
    let host = app.host.clone();
    match stop_if_idle_fenced(&app.lifecycle, &host) {
        Ok(()) => axum::Json(json!({ "stopping": true })).into_response(),
        Err(Refused::Busy(n)) => (
            StatusCode::CONFLICT,
            axum::Json(json!({ "refused": "busy", "busyThreads": n })),
        )
            .into_response(),
        Err(Refused::Detached) => (
            StatusCode::CONFLICT,
            axum::Json(json!({ "refused": "detached" })),
        )
            .into_response(),
        Err(Refused::Stopping) => (
            StatusCode::CONFLICT,
            axum::Json(json!({ "refused": "stopping" })),
        )
            .into_response(),
        Err(Refused::Failed(err)) => (StatusCode::INTERNAL_SERVER_ERROR, err).into_response(),
    }
}

/// `/lifecycle/stop-if-idle` without a race (#4768): admission of new runs closes first, then idle is
/// read (threads with work, runs, engine starts not settled yet), so no run is admitted between the
/// read and the stop. An accepted stop keeps admission closed until this process exits (a stop is
/// final); a refused one reopens it.
pub(crate) fn stop_if_idle_fenced(lifecycle: &Lifecycle, host: &Host) -> Result<(), Refused> {
    let hold = host.inner.sched.hold_new_runs();
    let decided = lifecycle.stop_if_owned_and_idle(|| crate::auto_update::work_in_flight(host));
    if decided.is_ok() {
        std::mem::forget(hold);
    }
    decided
}

#[derive(serde::Deserialize)]
#[serde(rename_all = "camelCase")]
struct CuaSessionLockBody {
    locked: bool,
    #[serde(default)]
    reasons: Vec<String>,
    #[serde(default)]
    invalidate_readiness: bool,
}

async fn cua_session_lock(
    State(app): State<App>,
    headers: HeaderMap,
    body: axum::body::Bytes,
) -> Response {
    if !authorized(&app, &headers) {
        return StatusCode::UNAUTHORIZED.into_response();
    }
    let Ok(payload) = serde_json::from_slice::<CuaSessionLockBody>(&body) else {
        return (
            StatusCode::BAD_REQUEST,
            axum::Json(json!({ "error": "invalid_json" })),
        )
            .into_response();
    };
    app.host
        .on_computer_use_session_lock(payload.locked, &payload.reasons)
        .await;
    if payload.invalidate_readiness {
        app.host.invalidate_computer_use_readiness();
    }
    let state = app.host.cua_activity_state();
    axum::Json(json!({
        "ok": true,
        "locked": payload.locked,
        "active": state.active,
    }))
    .into_response()
}

async fn cua_invalidate_readiness(State(app): State<App>, headers: HeaderMap) -> Response {
    if !authorized(&app, &headers) {
        return StatusCode::UNAUTHORIZED.into_response();
    }
    app.host.invalidate_computer_use_readiness();
    axum::Json(json!({ "ok": true })).into_response()
}

#[derive(serde::Deserialize, Default)]
#[serde(rename_all = "camelCase")]
struct CuaEmergencyStopBody {
    #[serde(default)]
    reason: Option<String>,
}

async fn cua_emergency_stop(
    State(app): State<App>,
    headers: HeaderMap,
    body: axum::body::Bytes,
) -> Response {
    if !authorized(&app, &headers) {
        return StatusCode::UNAUTHORIZED.into_response();
    }
    let parsed = if body.iter().all(u8::is_ascii_whitespace) {
        CuaEmergencyStopBody::default()
    } else {
        match serde_json::from_slice::<CuaEmergencyStopBody>(&body) {
            Ok(body) => body,
            Err(_) => {
                return (
                    StatusCode::BAD_REQUEST,
                    axum::Json(json!({ "error": "invalid_json" })),
                )
                    .into_response();
            }
        }
    };
    let reason = parsed
        .reason
        .as_deref()
        .unwrap_or(crate::cua::leases::EMERGENCY_STOP_ESC_REASON);
    let halted_threads = app.host.emergency_stop_computer_use(reason).await;
    axum::Json(json!({
        "ok": true,
        "emergencyStopped": true,
        "haltedThreads": halted_threads,
    }))
    .into_response()
}

async fn cua_status(State(app): State<App>, headers: HeaderMap) -> Response {
    if !authorized(&app, &headers) {
        return StatusCode::UNAUTHORIZED.into_response();
    }
    axum::Json(app.host.cua_activity_state()).into_response()
}

async fn cua_permissions(State(app): State<App>, headers: HeaderMap) -> Response {
    if !authorized(&app, &headers) {
        return StatusCode::UNAUTHORIZED.into_response();
    }
    axum::Json(app.host.read_computer_use_permissions().await).into_response()
}

/// Settings > Computer use Allow (desktop only, this Mac): the helper raises macOS's prompts for
/// its own missing grants so its switch appears in System Settings. Answers the outcome
/// (`requested`, `no_helper`, `helper_unreachable` or `unsupported`); granting stays with the person.
async fn cua_request_permissions(State(app): State<App>, headers: HeaderMap) -> Response {
    if !authorized(&app, &headers) {
        return StatusCode::UNAUTHORIZED.into_response();
    }
    axum::Json(app.host.request_computer_use_permissions().await).into_response()
}

/// An idle `/lifecycle/cua/events` stream writes an empty line this often. Node's fetch (undici)
/// drops a response body that sends nothing for 300 s (`bodyTimeout`), which the desktop's safety
/// bridge logged as "cua-safety: events stream dropped: TypeError: terminated" every 5 minutes,
/// clearing its Esc stop and power hold until it reconnected. Readers skip empty lines.
const CUA_EVENTS_HEARTBEAT: std::time::Duration = std::time::Duration::from_secs(30);

/// The NDJSON lines of the CUA activity stream: the current state, each change, and an empty
/// heartbeat line after `heartbeat` without a change. Ends when the watch closes.
fn cua_event_lines(
    initial: crate::screen::app_port::CuaActivityState,
    rx: Option<tokio::sync::watch::Receiver<crate::screen::app_port::CuaActivityState>>,
    heartbeat: std::time::Duration,
) -> impl futures_util::Stream<Item = String> {
    let line = |state: &crate::screen::app_port::CuaActivityState| {
        format!(
            "{}\n",
            serde_json::to_string(state).unwrap_or_else(|_| "{}".to_owned())
        )
    };
    futures_util::stream::unfold((Some(initial), rx), move |(pending, rx)| async move {
        if let Some(state) = pending {
            return Some((line(&state), (None, rx)));
        }
        let mut rx = rx?;
        match tokio::time::timeout(heartbeat, rx.changed()).await {
            Err(_) => Some(("\n".to_owned(), (None, Some(rx)))),
            Ok(Err(_)) => None,
            Ok(Ok(())) => {
                let state = *rx.borrow_and_update();
                Some((line(&state), (None, Some(rx))))
            }
        }
    })
}

async fn cua_events(State(app): State<App>, headers: HeaderMap) -> Response {
    if !authorized(&app, &headers) {
        return StatusCode::UNAUTHORIZED.into_response();
    }
    let mut rx = app.host.watch_cua_activity();
    let initial = rx
        .as_mut()
        .map(|r| *r.borrow_and_update())
        .unwrap_or_else(|| app.host.cua_activity_state());
    let stream = futures_util::StreamExt::map(
        cua_event_lines(initial, rx, CUA_EVENTS_HEARTBEAT),
        Ok::<_, std::convert::Infallible>,
    );
    Response::builder()
        .status(StatusCode::OK)
        .header(
            axum::http::header::CONTENT_TYPE,
            axum::http::HeaderValue::from_static("application/x-ndjson"),
        )
        .header(
            axum::http::header::CACHE_CONTROL,
            axum::http::HeaderValue::from_static("no-store"),
        )
        .body(axum::body::Body::from_stream(stream))
        .unwrap_or_else(|_| StatusCode::INTERNAL_SERVER_ERROR.into_response())
}
#[cfg(test)]
mod tests {
    use super::*;

    fn lifecycle(dir: &std::path::Path) -> Arc<Lifecycle> {
        let snapshots = Arc::new(HostJsonSnapshots::new(
            dir.join("host.json"),
            crate::server::HostJson::default(),
        ));
        Lifecycle::new(snapshots, HostOwner::App)
    }

    /// Desktop log: "cua-safety: events stream dropped: TypeError: terminated" every 5 minutes
    /// (undici's 300 s bodyTimeout on an idle stream). An idle stream now writes an empty line
    /// every heartbeat, and a change still arrives as its own line.
    #[tokio::test(start_paused = true)]
    async fn an_idle_cua_events_stream_sends_heartbeat_lines() {
        use futures_util::StreamExt;
        use std::time::Duration;
        let (tx, rx) =
            tokio::sync::watch::channel(crate::screen::app_port::CuaActivityState::default());
        let mut lines = Box::pin(cua_event_lines(
            crate::screen::app_port::CuaActivityState::default(),
            Some(rx),
            CUA_EVENTS_HEARTBEAT,
        ));
        let first = lines.next().await.unwrap();
        assert!(first.starts_with('{') && first.ends_with('\n'), "{first:?}");
        let started = tokio::time::Instant::now();
        assert_eq!(lines.next().await.as_deref(), Some("\n"));
        assert_eq!(started.elapsed(), CUA_EVENTS_HEARTBEAT);
        assert!(CUA_EVENTS_HEARTBEAT < Duration::from_secs(300));
        tx.send_modify(|s| s.active = true);
        let changed = lines.next().await.unwrap();
        assert!(changed.contains("\"active\":true"), "{changed:?}");
        drop(tx);
        assert_eq!(lines.next().await, None);
    }

    // Final review a65106bb77 finding 3: once detached, the app's stop stays refused, also after
    // an explicit stop began; an owned stop (stdin EOF) first refuses a later detach.
    #[test]
    fn detached_stays_detached_through_an_explicit_stop() {
        let dir = crate::server::test_support::private_tempdir();
        let l = lifecycle(dir.path());
        l.detach().unwrap();
        l.request_stop();
        assert_eq!(l.stop_if_owned(), Err(Refused::Detached));
        assert!(l.detached());
        let dir = crate::server::test_support::private_tempdir();
        let l = lifecycle(dir.path());
        l.stop_if_owned().unwrap();
        assert_eq!(l.detach(), Err(Refused::Stopping));
        assert!(!l.detached());
    }

    // Lane R-L slice 1b (owner rule): the app replaces a host it proved its own only while no run
    // is in flight; busy refuses and changes nothing, detached refuses, idle stops.
    #[test]
    fn stop_if_owned_and_idle_refuses_busy_and_detached_hosts() {
        let dir = crate::server::test_support::private_tempdir();
        let l = lifecycle(dir.path());
        assert_eq!(l.stop_if_owned_and_idle(|| 2), Err(Refused::Busy(2)));
        l.detach().unwrap();
        assert_eq!(l.stop_if_owned_and_idle(|| 0), Err(Refused::Detached));
        let dir = crate::server::test_support::private_tempdir();
        let l = lifecycle(dir.path());
        l.stop_if_owned_and_idle(|| 0).unwrap();
        assert_eq!(l.detach(), Err(Refused::Stopping));
        assert_eq!(l.stop_if_owned_and_idle(|| 0), Err(Refused::Stopping));
    }

    /// #4768: `/lifecycle/stop-if-idle` closes admission before it reads idle, counts an engine
    /// start admitted but not settled yet, reopens admission when it refuses, and keeps it closed
    /// once the stop is accepted (no run is admitted between the read and the stop).
    #[tokio::test]
    async fn stop_if_idle_closes_admission_before_it_reads_idle_and_keeps_it_closed() {
        use crate::core::HostOptions;
        use crate::engine::fake::{FakeEngine, FakeScript};
        let dir = crate::server::test_support::private_tempdir();
        let (store, _) = crate::store::LaneAStore::open(dir.path()).unwrap();
        let host = Host::open(
            HostOptions::new(dir.path().to_path_buf(), 1, "t".into(), "/tmp".into()),
            Arc::new(store),
            Arc::new(FakeEngine::new(FakeScript::default())),
            crate::stall::StallRecorder::open(dir.path()).unwrap(),
        )
        .unwrap();
        host.start(&[]).await.unwrap();
        let l = lifecycle(dir.path());

        // An engine start admitted before the check: busy, and the hold it took is gone again.
        let start = host.admit_start().unwrap();
        assert_eq!(stop_if_idle_fenced(&l, &host), Err(Refused::Busy(1)));
        assert!(
            !host.inner.sched.holds_new_runs(),
            "a refused stop reopens admission"
        );
        // The automatic update's idle hold counts it too.
        assert!(crate::auto_update::hold_new_work(&host).is_none());
        assert!(!host.inner.sched.holds_new_runs());
        host.settle_start(start);

        assert!(crate::auto_update::hold_new_work(&host).is_some());
        assert!(
            !host.inner.sched.holds_new_runs(),
            "the dropped hold reopened admission"
        );
        stop_if_idle_fenced(&l, &host).unwrap();
        assert!(
            host.inner.sched.holds_new_runs(),
            "an accepted stop keeps new runs out until this process exits"
        );
    }

    #[tokio::test]
    async fn lifecycle_cua_routes_enforce_auth_mutate_state_and_stream_ndjson_events() {
        use crate::core::HostOptions;
        use crate::cua::engine::{ApprovalDesk, CuaAppEngine};
        use crate::engine::fake::{FakeEngine, FakeScript};
        use crate::screen::app_port::{AppEngine, AppReadiness, CuaActivityState};
        use crate::stall::StallRecorder;
        use crate::store::LaneAStore;
        use futures_util::StreamExt;
        use goat2_contracts::{RunId, ThreadId};

        struct NoopDesk;
        #[async_trait::async_trait]
        impl ApprovalDesk for NoopDesk {
            async fn ask(&self, _: &ThreadId, _: &RunId, _: &str) -> Result<(), ()> {
                Ok(())
            }
            async fn answer(
                &self,
                _: &ThreadId,
                _: &RunId,
                _: &str,
            ) -> Option<crate::cua::approvals::AppAnswer> {
                None
            }
        }

        let dir = crate::server::test_support::private_tempdir();
        let (store, _) = LaneAStore::open(dir.path()).unwrap();
        let cua = Arc::new(CuaAppEngine::new(None, None, Arc::new(NoopDesk)));
        let mut opts = HostOptions::new(
            dir.path().to_path_buf(),
            1,
            "secret-ui-token".into(),
            dir.path().to_string_lossy().into_owned(),
        );
        opts.app_engine = Some(cua.clone());
        let host = Host::open(
            opts,
            Arc::new(store),
            Arc::new(FakeEngine::new(FakeScript::default())),
            StallRecorder::open(dir.path()).unwrap(),
        )
        .unwrap();
        let lc = lifecycle(dir.path());
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let server_task = tokio::spawn(async move {
            let _ = axum::serve(listener, router(host, lc)).await;
        });

        let client = reqwest::Client::new();
        let base = format!("http://{addr}");
        let auth = "Bearer secret-ui-token";

        // 1. All 6 routes reject missing Bearer auth with 401.
        for (method, path) in [
            (reqwest::Method::POST, "/lifecycle/cua/session-lock"),
            (reqwest::Method::POST, "/lifecycle/cua/invalidate-readiness"),
            (reqwest::Method::POST, "/lifecycle/cua/emergency-stop"),
            (reqwest::Method::GET, "/lifecycle/cua/status"),
            (reqwest::Method::GET, "/lifecycle/cua/events"),
            (reqwest::Method::GET, "/lifecycle/cua/permissions"),
            (reqwest::Method::POST, "/lifecycle/cua/permissions/request"),
        ] {
            let resp = client
                .request(method, format!("{base}{path}"))
                .send()
                .await
                .unwrap();
            assert_eq!(resp.status(), reqwest::StatusCode::UNAUTHORIZED, "{path}");
        }

        // 1b. GET /lifecycle/cua/permissions returns valid ComputerUsePermissions JSON with auth.
        let perms_resp = client
            .get(format!("{base}/lifecycle/cua/permissions"))
            .header("Authorization", auth)
            .send()
            .await
            .unwrap();
        assert_eq!(perms_resp.status(), reqwest::StatusCode::OK);
        let perms_body: goat2_contracts::ComputerUsePermissions = perms_resp.json().await.unwrap();
        assert!(perms_body.checked_at > 0);

        // 1c. POST /lifecycle/cua/permissions/request answers a typed outcome. A test binary runs
        // outside any .app with no bundled helper, so it never prompts: no_helper on macOS.
        let request_body: serde_json::Value = client
            .post(format!("{base}/lifecycle/cua/permissions/request"))
            .header("Authorization", auth)
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        if cfg!(target_os = "macos") {
            assert_eq!(
                request_body,
                json!({"outcome": "no_helper", "standaloneHost": true})
            );
        } else {
            assert_eq!(request_body, json!({"outcome": "unsupported"}));
        }

        // 2. GET /lifecycle/cua/status returns initial CuaActivityState.
        let status_body: CuaActivityState = client
            .get(format!("{base}/lifecycle/cua/status"))
            .header("Authorization", auth)
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        assert!(!status_body.active);
        assert!(!status_body.session_locked);
        assert!(!status_body.emergency_stopped);

        // 3. Open GET /lifecycle/cua/events NDJSON stream and verify initial snapshot + live update.
        let events_resp = client
            .get(format!("{base}/lifecycle/cua/events"))
            .header("Authorization", auth)
            .send()
            .await
            .unwrap();
        assert_eq!(events_resp.status(), reqwest::StatusCode::OK);
        assert_eq!(
            events_resp
                .headers()
                .get(reqwest::header::CONTENT_TYPE)
                .and_then(|v| v.to_str().ok()),
            Some("application/x-ndjson")
        );
        let mut stream = events_resp.bytes_stream();
        let first_chunk = tokio::time::timeout(std::time::Duration::from_secs(5), stream.next())
            .await
            .expect("initial NDJSON event")
            .unwrap()
            .unwrap();
        let first_state: CuaActivityState =
            serde_json::from_str(std::str::from_utf8(&first_chunk).unwrap().trim()).unwrap();
        assert!(!first_state.session_locked);

        // 4. POST /lifecycle/cua/session-lock locked=true updates state and pushes NDJSON event.
        let lock_resp: serde_json::Value = client
            .post(format!("{base}/lifecycle/cua/session-lock"))
            .header("Authorization", auth)
            .json(&json!({
                "locked": true,
                "reasons": ["screen_locked"],
                "invalidateReadiness": true
            }))
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        assert_eq!(lock_resp["ok"], json!(true));
        assert_eq!(lock_resp["locked"], json!(true));
        assert_eq!(lock_resp["active"], json!(false));
        assert_eq!(
            cua.readiness(&ThreadId::new("t")).await,
            AppReadiness::NotReady {
                code: "screen_locked",
                next_step: "The screen is locked. Ask the person to unlock the screen, then observe and call again.",
            }
        );

        let next_chunk = tokio::time::timeout(std::time::Duration::from_secs(5), stream.next())
            .await
            .expect("session lock NDJSON update")
            .unwrap()
            .unwrap();
        let locked_state: CuaActivityState =
            serde_json::from_str(std::str::from_utf8(&next_chunk).unwrap().trim()).unwrap();
        assert!(locked_state.session_locked);

        // 5. POST /lifecycle/cua/invalidate-readiness returns 200 ok.
        let inv_resp: serde_json::Value = client
            .post(format!("{base}/lifecycle/cua/invalidate-readiness"))
            .header("Authorization", auth)
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        assert_eq!(inv_resp["ok"], json!(true));

        // 6. POST /lifecycle/cua/emergency-stop triggers emergency stop and streams update.
        let estop_resp: serde_json::Value = client
            .post(format!("{base}/lifecycle/cua/emergency-stop"))
            .header("Authorization", auth)
            .json(&json!({ "reason": "global shortcut" }))
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        assert_eq!(estop_resp["ok"], json!(true));
        assert_eq!(estop_resp["emergencyStopped"], json!(true));
        assert!(cua.is_emergency_stopped());

        let estop_chunk = tokio::time::timeout(std::time::Duration::from_secs(5), stream.next())
            .await
            .expect("emergency stop NDJSON update")
            .unwrap()
            .unwrap();
        let estop_state: CuaActivityState =
            serde_json::from_str(std::str::from_utf8(&estop_chunk).unwrap().trim()).unwrap();
        assert!(estop_state.emergency_stopped);

        server_task.abort();
    }

    #[tokio::test]
    async fn lifecycle_cua_routes_surface_audit_failure_in_status_and_permissions() {
        use crate::core::HostOptions;
        use crate::cua::audit_log::AuditErrorCode;
        use crate::cua::desk::HostDesk;
        use crate::cua::engine::CuaAppEngine;
        use crate::engine::fake::{FakeEngine, FakeScript};
        use crate::screen::app_port::{AppCallCtx, AppEngine, AppLimits, AppMethod};
        use crate::stall::StallRecorder;
        use crate::store::LaneAStore;
        use futures_util::StreamExt;
        use goat2_contracts::{RunId, ThreadId};

        async fn next_ndjson_json<S, E>(stream: &mut S, buf: &mut Vec<u8>) -> serde_json::Value
        where
            S: futures_util::Stream<Item = Result<axum::body::Bytes, E>> + Unpin,
            E: std::fmt::Debug,
        {
            loop {
                if let Some(pos) = buf.iter().position(|&b| b == b'\n') {
                    let line = buf.drain(..=pos).collect::<Vec<_>>();
                    let text = std::str::from_utf8(&line).unwrap().trim();
                    if !text.is_empty() {
                        return serde_json::from_str(text).unwrap();
                    }
                }
                let chunk = tokio::time::timeout(std::time::Duration::from_secs(5), stream.next())
                    .await
                    .expect("timed out waiting for NDJSON line")
                    .expect("NDJSON stream ended early")
                    .unwrap();
                buf.extend_from_slice(&chunk);
            }
        }

        let dir = crate::server::test_support::private_tempdir();
        std::fs::create_dir(dir.path().join("computer-audit.jsonl")).unwrap();
        let (store, _) = LaneAStore::open(dir.path()).unwrap();
        let desk = Arc::new(HostDesk::default());
        let cua = Arc::new(CuaAppEngine::new(None, None, desk.clone()));
        let mut opts = HostOptions::new(
            dir.path().to_path_buf(),
            1,
            "secret-ui-token".into(),
            dir.path().to_string_lossy().into_owned(),
        );
        opts.cua_desk = Some(desk.clone());
        opts.app_engine = Some(cua.clone());
        let host = Host::open(
            opts,
            Arc::new(store),
            Arc::new(FakeEngine::new(FakeScript::default())),
            StallRecorder::open(dir.path()).unwrap(),
        )
        .unwrap();
        let lc = lifecycle(dir.path());
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let server_task = tokio::spawn(async move {
            let _ = axum::serve(listener, router(host, lc)).await;
        });

        let client = reqwest::Client::new();
        let base = format!("http://{addr}");
        let auth = "Bearer secret-ui-token";

        let status_json: serde_json::Value = client
            .get(format!("{base}/lifecycle/cua/status"))
            .header("Authorization", auth)
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        assert_eq!(status_json["auditError"], json!("audit_open_failed"));
        assert_eq!(
            status_json["auditError"],
            json!(AuditErrorCode::AuditOpenFailed)
        );

        let events_resp = client
            .get(format!("{base}/lifecycle/cua/events"))
            .header("Authorization", auth)
            .send()
            .await
            .unwrap();
        assert_eq!(events_resp.status(), reqwest::StatusCode::OK);
        let mut stream = events_resp.bytes_stream();
        let mut ndjson_buf = Vec::new();
        let first_json = next_ndjson_json(&mut stream, &mut ndjson_buf).await;
        assert_eq!(first_json["auditError"], json!("audit_open_failed"));

        let perms_body: goat2_contracts::ComputerUsePermissions = client
            .get(format!("{base}/lifecycle/cua/permissions"))
            .header("Authorization", auth)
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        let diag = perms_body
            .diagnostic_reason
            .as_deref()
            .expect("audit failure must surface in /lifecycle/cua/permissions");
        assert!(diag.contains("audit_open_failed"), "diag: {diag}");
        assert!(
            !diag.contains(&dir.path().to_string_lossy().to_string()),
            "diagnostic must not leak host data directory path"
        );

        // Repairing the directory and issuing an audited call clears auditError on the wire.
        std::fs::remove_dir(dir.path().join("computer-audit.jsonl")).unwrap();
        let ctx = AppCallCtx {
            thread: ThreadId::new("thread"),
            run_id: RunId::new("run"),
            turn_id: "turn".into(),
            cell_id: "cell".into(),
            call_id: 1,
            binding: None,
            target_ref: None,
            binding_hints: Default::default(),
            limits: AppLimits::default(),
            secret_requests: None,
            deadline: tokio::time::Instant::now() + std::time::Duration::from_secs(1),
        };
        let _ = cua
            .call(ctx, AppMethod::ListApps, serde_json::json!({}))
            .await;

        let cleared_json = next_ndjson_json(&mut stream, &mut ndjson_buf).await;
        assert!(
            cleared_json.get("auditError").is_none(),
            "recovery NDJSON frame must omit auditError: {cleared_json}"
        );

        let status_after: serde_json::Value = client
            .get(format!("{base}/lifecycle/cua/status"))
            .header("Authorization", auth)
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        assert!(
            status_after.get("auditError").is_none(),
            "status after recovery must omit auditError: {status_after}"
        );

        let perms_after: goat2_contracts::ComputerUsePermissions = client
            .get(format!("{base}/lifecycle/cua/permissions"))
            .header("Authorization", auth)
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        if let Some(diag) = perms_after.diagnostic_reason.as_deref() {
            assert!(
                !diag.contains("audit_open_failed") && !diag.contains("computer_audit_unavailable"),
                "stale audit diagnostic remained on /lifecycle/cua/permissions: {diag}"
            );
        }

        server_task.abort();
    }
}
