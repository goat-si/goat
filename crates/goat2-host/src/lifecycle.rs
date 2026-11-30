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
    match app.lifecycle.stop_if_owned_and_idle(|| host.busy_threads()) {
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
}
