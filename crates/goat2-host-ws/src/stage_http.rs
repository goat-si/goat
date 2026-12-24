//! Routes for the desktop shell's stage (the window an agent holds in front, beside GOAT) and for the last
//! picture of a finished run. Same bearer token as the UI's other routes; nothing here is cached.

use crate::account_http::{attach_origin_cors, cors_preflight_response};
use crate::cua::engine::{CuaAppEngine, ForegroundWindow, StageRequest};
use axum::Router;
use axum::extract::{DefaultBodyLimit, Path as UrlPath, State};
use axum::http::{HeaderMap, HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use serde_json::json;
use std::sync::Arc;
use tokio::sync::watch;

/// Under undici's 300 s body timeout, like the activity stream.
const HEARTBEAT: std::time::Duration = std::time::Duration::from_secs(30);

#[derive(Clone)]
struct Stage {
    engine: Option<Arc<CuaAppEngine>>,
    ui_token: String,
    http_guard: crate::http_guard::HttpGuard,
}

pub fn router(
    engine: Option<Arc<CuaAppEngine>>,
    ui_token: String,
    http_guard: crate::http_guard::HttpGuard,
) -> Router {
    Router::new()
        .route("/api/computer-use/stage/foreground", get(foreground))
        .route("/api/computer-use/stage/place", post(place))
        .route("/api/computer-use/stage/restore", post(restore))
        .route(
            "/api/threads/{thread_id}/computer-use/final-frame",
            get(final_frame).options(preflight),
        )
        .layer(DefaultBodyLimit::max(4 * 1024))
        .with_state(Stage {
            engine,
            ui_token,
            http_guard,
        })
}

impl Stage {
    fn authorized(&self, headers: &HeaderMap) -> bool {
        headers
            .get(header::AUTHORIZATION)
            .and_then(|v| v.to_str().ok())
            .and_then(|s| s.strip_prefix("Bearer "))
            .is_some_and(|presented| crate::util::token_eq(presented, &self.ui_token))
    }

    /// The engine, or why there is no answer.
    fn engine(&self, headers: &HeaderMap) -> Result<Arc<CuaAppEngine>, StatusCode> {
        if !self.authorized(headers) {
            return Err(StatusCode::UNAUTHORIZED);
        }
        self.engine.clone().ok_or(StatusCode::NOT_FOUND)
    }
}

fn no_store(answer: impl IntoResponse) -> Response {
    let mut answer = answer.into_response();
    answer
        .headers_mut()
        .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    answer
}

/// The held window, each change, and an empty line while nothing changes.
fn foreground_lines(
    rx: watch::Receiver<Option<ForegroundWindow>>,
) -> impl futures_util::Stream<Item = Result<String, std::convert::Infallible>> {
    futures_util::stream::unfold((true, rx), |(first, mut rx)| async move {
        if !first {
            match tokio::time::timeout(HEARTBEAT, rx.changed()).await {
                Err(_) => return Some((Ok("\n".to_owned()), (false, rx))),
                Ok(Err(_)) => return None,
                Ok(Ok(())) => {}
            }
        }
        let line = format!("{}\n", json!({ "foreground": *rx.borrow_and_update() }));
        Some((Ok(line), (false, rx)))
    })
}

async fn foreground(State(stage): State<Stage>, headers: HeaderMap) -> Response {
    match stage.engine(&headers) {
        Err(status) => no_store(status),
        Ok(engine) => no_store((
            [(header::CONTENT_TYPE, "application/x-ndjson")],
            axum::body::Body::from_stream(foreground_lines(engine.watch_foreground())),
        )),
    }
}

async fn place(
    State(stage): State<Stage>,
    headers: HeaderMap,
    request: Result<axum::Json<StageRequest>, axum::extract::rejection::JsonRejection>,
) -> Response {
    let engine = match stage.engine(&headers) {
        Ok(engine) => engine,
        Err(status) => return no_store(status),
    };
    let Ok(axum::Json(request)) = request else {
        return no_store(StatusCode::BAD_REQUEST);
    };
    // Its own task: a client that gives up must not leave a half-done move behind.
    match tokio::spawn(async move { engine.stage_place(request).await }).await {
        Ok(answer) => no_store(axum::Json(answer)),
        Err(_) => no_store(StatusCode::INTERNAL_SERVER_ERROR),
    }
}

async fn restore(State(stage): State<Stage>, headers: HeaderMap) -> Response {
    let engine = match stage.engine(&headers) {
        Ok(engine) => engine,
        Err(status) => return no_store(status),
    };
    match tokio::spawn(async move { engine.stage_restore().await }).await {
        Ok(answer) => no_store(axum::Json(answer)),
        Err(_) => no_store(StatusCode::INTERNAL_SERVER_ERROR),
    }
}

async fn preflight(State(stage): State<Stage>, headers: HeaderMap) -> Response {
    cors_preflight_response(&stage.http_guard, &headers, "GET, OPTIONS", "authorization")
}

/// The image, once; 204 when there is none.
async fn final_frame(
    State(stage): State<Stage>,
    UrlPath(thread_id): UrlPath<String>,
    headers: HeaderMap,
) -> Response {
    let mut answer = if !stage.authorized(&headers) {
        no_store(StatusCode::UNAUTHORIZED)
    } else {
        let thread = goat2_contracts::ThreadId::new(thread_id);
        let frame = match &stage.engine {
            Some(engine) => engine.take_final_frame(&thread).await,
            None => None,
        };
        match frame {
            None => no_store(StatusCode::NO_CONTENT),
            Some(frame) => no_store((
                [
                    (header::CONTENT_TYPE, frame.image.mime_type),
                    (header::X_CONTENT_TYPE_OPTIONS, "nosniff"),
                ],
                frame.image.bytes,
            )),
        }
    };
    attach_origin_cors(&stage.http_guard, &headers, &mut answer);
    answer
}
