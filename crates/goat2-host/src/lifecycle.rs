//! What the app needs to quit well (PRD /lifecycle "앱을 끌 때"): how much work this host runs, and
//! the two answers to "N threads running on this Mac will stop": keep the host running in the
//! background (detach: it no longer exits when the app's stdin closes and becomes `owner:
//! service` in `host.json`, so no app stops it again), or stop it. Every route needs the UI token.
//! `goat2-host stop` uses the stop route with the token from `host.json`.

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
pub struct Lifecycle {
    detached: AtomicBool,
    stop: tokio::sync::Notify,
    stop_requested: AtomicBool,
    snapshots: Arc<HostJsonSnapshots>,
}

impl Lifecycle {
    pub fn new(snapshots: Arc<HostJsonSnapshots>, owner: HostOwner) -> Arc<Self> {
        Arc::new(Self {
            detached: AtomicBool::new(owner == HostOwner::Service),
            stop: tokio::sync::Notify::new(),
            stop_requested: AtomicBool::new(false),
            snapshots,
        })
    }

    /// True once nothing should end this host when its parent goes (service, or detached).
    pub fn detached(&self) -> bool {
        self.detached.load(Ordering::SeqCst)
    }

    /// Keep running without the app: ignore stdin EOF, record `owner: service`.
    pub fn detach(&self) -> Result<(), String> {
        self.snapshots.set_owner(HostOwner::Service)?;
        self.detached.store(true, Ordering::SeqCst);
        Ok(())
    }

    pub fn request_stop(&self) {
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
        .with_state(App { host, lifecycle })
}

async fn status(State(app): State<App>, headers: HeaderMap) -> Response {
    if !authorized(&app, &headers) {
        return StatusCode::UNAUTHORIZED.into_response();
    }
    axum::Json(json!({
        "busyThreads": app.host.busy_threads(),
        "detached": app.lifecycle.detached(),
    }))
    .into_response()
}

async fn detach(State(app): State<App>, headers: HeaderMap) -> Response {
    if !authorized(&app, &headers) {
        return StatusCode::UNAUTHORIZED.into_response();
    }
    match app.lifecycle.detach() {
        Ok(()) => axum::Json(json!({ "detached": true, "owner": "service" })).into_response(),
        Err(err) => (StatusCode::INTERNAL_SERVER_ERROR, err).into_response(),
    }
}

async fn stop(State(app): State<App>, headers: HeaderMap) -> Response {
    if !authorized(&app, &headers) {
        return StatusCode::UNAUTHORIZED.into_response();
    }
    app.lifecycle.request_stop();
    axum::Json(json!({ "stopping": true })).into_response()
}
