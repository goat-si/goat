//! The control and metrics HTTP routes of the fake host, for the runner and the page.

use super::*;

#[derive(Deserialize)]
struct PhaseBody {
    name: String,
    at: Option<f64>,
}

#[derive(Deserialize)]
struct ChurnBody {
    on: bool,
}

pub(super) fn control_router(shared: Arc<Shared>) -> Router {
    Router::new()
        .route("/ready", get(ready))
        .route("/metrics", get(metrics))
        .route("/phase", get(get_phase).post(post_phase))
        .route("/drop", axum::routing::post(post_drop))
        .route("/overflow", axum::routing::post(post_overflow))
        .route("/epoch", axum::routing::post(post_epoch))
        .route("/churn", axum::routing::post(post_churn))
        .layer(axum::middleware::from_fn(cors))
        .with_state(shared)
}

/// The spec may call the control endpoint from the page as well as from Node.
async fn cors(request: Request, next: Next) -> Response {
    let preflight = request.method() == Method::OPTIONS;
    let mut response = if preflight {
        StatusCode::NO_CONTENT.into_response()
    } else {
        next.run(request).await
    };
    let headers = response.headers_mut();
    headers.insert("access-control-allow-origin", HeaderValue::from_static("*"));
    headers.insert(
        "access-control-allow-methods",
        HeaderValue::from_static("GET, POST, OPTIONS"),
    );
    headers.insert(
        "access-control-allow-headers",
        HeaderValue::from_static("content-type"),
    );
    response
}

fn json_response(status: StatusCode, value: Value) -> Response {
    (status, axum::Json(value)).into_response()
}

async fn ready(State(shared): State<Arc<Shared>>) -> Response {
    let ready = shared.ready.load(Ordering::SeqCst);
    let (cards, epoch) = {
        let core = lock(&shared.core);
        (core.world.cards().len(), core.world.epoch().to_string())
    };
    let status = if ready {
        StatusCode::OK
    } else {
        StatusCode::SERVICE_UNAVAILABLE
    };
    json_response(
        status,
        json!({"ready": ready, "cards": cards, "epoch": epoch, "churn": shared.churn_on.load(Ordering::SeqCst)}),
    )
}

async fn metrics(State(shared): State<Arc<Shared>>) -> Response {
    (StatusCode::OK, axum::Json(shared.metrics_report())).into_response()
}

async fn get_phase(State(shared): State<Arc<Shared>>) -> Response {
    let metrics = lock(&shared.metrics);
    let now = now_ms();
    let current = metrics
        .phase_index_at(now)
        .map(|i| metrics.phases()[i].clone());
    json_response(
        StatusCode::OK,
        json!({"name": current.as_ref().map(|p| p.name.clone()), "at": current.map(|p| p.at), "now": now}),
    )
}

async fn post_phase(State(shared): State<Arc<Shared>>, body: axum::body::Bytes) -> Response {
    let Ok(body) = serde_json::from_slice::<PhaseBody>(&body) else {
        return json_response(
            StatusCode::BAD_REQUEST,
            json!({"error": "body must be {\"name\": string, \"at\"?: number (ms since 1970)}"}),
        );
    };
    let name = body.name.trim().to_owned();
    if name.is_empty() || name.len() > 64 {
        return json_response(
            StatusCode::BAD_REQUEST,
            json!({"error": "name must be 1-64 characters"}),
        );
    }
    let received = now_ms();
    let at = body.at.filter(|at| at.is_finite()).unwrap_or(received);
    lock(&shared.metrics).mark_phase(name.clone(), at, received);
    json_response(
        StatusCode::OK,
        json!({"ok": true, "name": name, "at": at, "receivedAt": received}),
    )
}

async fn post_drop(State(shared): State<Arc<Shared>>) -> Response {
    let closed = shared.close_all(Control::Drop, "drop");
    json_response(StatusCode::OK, json!({"ok": true, "closed": closed}))
}

async fn post_overflow(State(shared): State<Arc<Shared>>) -> Response {
    // Nothing closes: every cards subscription is caught up in place.
    let connections = shared.close_all(Control::Overflow, "overflow");
    json_response(
        StatusCode::OK,
        json!({"ok": true, "connections": connections}),
    )
}

async fn post_epoch(State(shared): State<Arc<Shared>>) -> Response {
    // Logged while the world is locked, so no card change of the new epoch is logged before the
    // epoch control (the log's card changes never mix epochs).
    let (epoch, closed) = {
        let mut core = lock(&shared.core);
        core.batcher.clear();
        let epoch = core.world.new_epoch().to_string();
        (epoch, shared.close_all(Control::Epoch, "epoch"))
    };
    json_response(
        StatusCode::OK,
        json!({"ok": true, "epoch": epoch, "closed": closed}),
    )
}

async fn post_churn(State(shared): State<Arc<Shared>>, body: axum::body::Bytes) -> Response {
    let Ok(body) = serde_json::from_slice::<ChurnBody>(&body) else {
        return json_response(
            StatusCode::BAD_REQUEST,
            json!({"error": "body must be {\"on\": boolean}"}),
        );
    };
    shared.churn_on.store(body.on, Ordering::SeqCst);
    shared.churn_wake.notify_one();
    shared.record(
        None,
        EventKind::Control {
            action: if body.on { "churn on" } else { "churn off" }.into(),
            closed: 0,
        },
    );
    json_response(StatusCode::OK, json!({"ok": true, "on": body.on}))
}
