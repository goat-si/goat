//! HTTP side of the Android companion bridge: the connection request of the phone, and the pair and
//! unpair requests of a person.

use std::future::Future;
use std::sync::Arc;

use axum::body::Bytes;
use axum::extract::ws::rejection::WebSocketUpgradeRejection;
use axum::extract::{State, WebSocketUpgrade};
use axum::http::header::ORIGIN;
use axum::http::{HeaderMap, HeaderValue, StatusCode};
use axum::response::{IntoResponse, Response};
use serde::Deserialize;
use serde_json::json;

use super::android_bridge_client::{MAX_INBOUND_FRAME_BYTES, websocket_frames};
use super::android_bridge_pairing::{
    AndroidBridgePeer, HEADER_DEVICE, HEADER_NONCE, HEADER_PROOF, UpgradeProof,
};
use super::proxy::{
    ProxyState, device_error_response, is_bearer_authorized, json_ok, unauthorized_response,
};
use super::{DeviceError, DeviceService};

/// Answers a companion app's connection request and serves the connection until it ends or
/// `cancelled` completes. Every refusal is a plain 401.
pub fn accept_android_bridge(
    service: &Arc<DeviceService>,
    headers: &HeaderMap,
    ws: Result<WebSocketUpgrade, WebSocketUpgradeRejection>,
    peer: &AndroidBridgePeer,
    cancelled: impl Future<Output = ()> + Send + 'static,
) -> Response {
    let header = |name: &str| headers.get(name).and_then(|v| v.to_str().ok());
    let refused = || StatusCode::UNAUTHORIZED.into_response();
    // A page in a browser always sends an Origin; the companion app never does.
    if headers.contains_key(ORIGIN) {
        return refused();
    }
    let (Some(device), Some(nonce), Some(proof)) = (
        header(HEADER_DEVICE),
        header(HEADER_NONCE),
        header(HEADER_PROOF),
    ) else {
        return refused();
    };
    let ws = match ws {
        Ok(ws) => ws,
        Err(rejection) => return rejection.into_response(),
    };
    let proof = UpgradeProof {
        device,
        nonce,
        proof,
    };
    let Some(accepted) = service.accept_android_bridge(proof, peer) else {
        return refused();
    };
    let Ok(host_proof) = HeaderValue::from_str(&accepted.host_proof) else {
        return refused();
    };
    let service = service.clone();
    let mut response = ws
        .max_message_size(MAX_INBOUND_FRAME_BYTES)
        .max_frame_size(MAX_INBOUND_FRAME_BYTES)
        .on_upgrade(move |socket| async move {
            service
                .serve_android_bridge(accepted, websocket_frames(socket), cancelled)
                .await;
        });
    response.headers_mut().insert(HEADER_PROOF, host_proof);
    response
}

/// `GET /android-bridge/v1` on this host's own server: a companion app that connects directly.
pub(crate) async fn get_direct_bridge(
    State(state): State<ProxyState>,
    headers: HeaderMap,
    ws: Result<WebSocketUpgrade, WebSocketUpgradeRejection>,
) -> Response {
    accept_android_bridge(
        &state.service,
        &headers,
        ws,
        &AndroidBridgePeer::Direct,
        std::future::pending(),
    )
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct PairRequest {
    #[serde(default)]
    endpoint: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct UnpairRequest {
    device_id: String,
}

/// Only a person's own window may pair: the UI token, and no foreign page.
fn person(state: &ProxyState, headers: &HeaderMap) -> Result<(), Box<Response>> {
    if !is_bearer_authorized(&state.service, headers) {
        return Err(Box::new(unauthorized_response(&state.http_guard, headers)));
    }
    if headers.contains_key(ORIGIN) && state.http_guard.allowed_origin_header(headers).is_none() {
        return Err(Box::new(StatusCode::FORBIDDEN.into_response()));
    }
    Ok(())
}

fn body<T: serde::de::DeserializeOwned>(raw: &Bytes) -> Result<T, DeviceError> {
    serde_json::from_slice(raw)
        .map_err(|_| DeviceError::invalid_input("Invalid companion phone request."))
}

/// `POST /api/device/android/bridge/pair`: a new code. The answer holds the token and is not cached.
pub(crate) async fn post_pair(
    State(state): State<ProxyState>,
    headers: HeaderMap,
    raw: Bytes,
) -> Response {
    if let Err(response) = person(&state, &headers) {
        return *response;
    }
    let paired = body::<PairRequest>(&raw)
        .and_then(|req| state.service.pair_android_bridge(req.endpoint.as_deref()));
    match paired {
        Ok(invite) => json_ok(&state.http_guard, &headers, json!(invite)),
        Err(err) => device_error_response(&state.http_guard, &headers, err),
    }
}

/// `POST /api/device/android/bridge/unpair`: the phone cannot connect again without a new code.
pub(crate) async fn post_unpair(
    State(state): State<ProxyState>,
    headers: HeaderMap,
    raw: Bytes,
) -> Response {
    if let Err(response) = person(&state, &headers) {
        return *response;
    }
    let removed = match body::<UnpairRequest>(&raw) {
        Ok(req) => state.service.unpair_android_bridge(&req.device_id).await,
        Err(err) => Err(err),
    };
    match removed {
        Ok(()) => json_ok(&state.http_guard, &headers, json!({ "ok": true })),
        Err(err) => device_error_response(&state.http_guard, &headers, err),
    }
}
