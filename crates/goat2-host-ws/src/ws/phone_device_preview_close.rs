//! Paired-phone `POST /api/device/close`: "Remove from thread" (owner 2026-12-23).
//!
//! Ends one thread's session of one device of this machine and nothing else. The device service's own close is wider: it
//! closes every device of the thread when no device is named, reaches other machines, and powers a virtual device off with
//! `shutdown`. None of that is reachable from here. Both ids are required, only `hostId: "local"` exists, any `shutdown`
//! but `false` is refused, and the body sent on is built from the checked fields, never passed through. Powering off
//! stays its own route (`/api/device/shutdown`).
//!
//! Like every control route of this router it needs a listed owner phone with `orchestration:operate` and devices shared
//! for control (`remoteLiveAccess.devices`), checked before the request is sent and again after the answer.

use axum::body::Body;
use axum::extract::{RawQuery, State};
use axum::http::{HeaderMap, Method, StatusCode};
use axum::response::Response;
use goat2_contracts::LiveAccessMode;
use serde::{Deserialize, Serialize};

use crate::ws::phone::PhoneAddr;

use super::{
    MAX_JSON_RESPONSE_BYTES, PhoneDevicePreviewState, admit_device_live_access, error_json,
    is_valid_hub_device_id, is_valid_retry_host_id, proxy_loopback, read_validated_json_body,
    reject_any_query,
};

const MAX_CLOSE_BODY_BYTES: usize = 4 * 1024;
const MAX_THREAD_ID_BYTES: usize = 256;

/// A field that is there: null is a value of its own, never "left away".
fn present<'de, T: Deserialize<'de>, D: serde::Deserializer<'de>>(
    deserializer: D,
) -> Result<Option<T>, D::Error> {
    T::deserialize(deserializer).map(Some)
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct PhoneDeviceCloseRequest {
    thread_id: String,
    device_id: String,
    #[serde(default, deserialize_with = "present")]
    host_id: Option<String>,
    #[serde(default, deserialize_with = "present")]
    shutdown: Option<serde_json::Value>,
}

/// What the device service is asked: every field spelled out.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct ForwardDeviceCloseRequest {
    host_id: &'static str,
    thread_id: String,
    device_id: String,
    shutdown: bool,
}

fn is_valid_thread_id(raw: &str) -> bool {
    !raw.is_empty()
        && raw.len() <= MAX_THREAD_ID_BYTES
        && !raw.chars().any(|c| c.is_control() || c.is_whitespace())
}

/// The one session a phone may end with this body, or why not.
fn checked_close(raw: &[u8]) -> Result<ForwardDeviceCloseRequest, Box<Response>> {
    let invalid = || {
        Box::new(error_json(
            StatusCode::BAD_REQUEST,
            "invalid_input",
            "Name exactly one thread and one device of this machine.",
        ))
    };
    // Only an object: serde would also read an array as the fields in order.
    if raw.iter().find(|b| !b.is_ascii_whitespace()) != Some(&b'{') {
        return Err(invalid());
    }
    let request: PhoneDeviceCloseRequest = serde_json::from_slice(raw).map_err(|_| invalid())?;
    if request
        .shutdown
        .is_some_and(|value| value != serde_json::Value::Bool(false))
    {
        return Err(Box::new(error_json(
            StatusCode::FORBIDDEN,
            "device_shutdown_forbidden",
            "Removing a device from a thread never powers it off.",
        )));
    }
    if !is_valid_thread_id(&request.thread_id)
        || !is_valid_hub_device_id(&request.device_id)
        || request
            .host_id
            .is_some_and(|host| !is_valid_retry_host_id(&host))
    {
        return Err(invalid());
    }
    Ok(ForwardDeviceCloseRequest {
        host_id: "local",
        thread_id: request.thread_id,
        device_id: request.device_id,
        shutdown: false,
    })
}

pub(super) async fn post_close(
    State(state): State<PhoneDevicePreviewState>,
    axum::extract::ConnectInfo(PhoneAddr(client)): axum::extract::ConnectInfo<PhoneAddr>,
    RawQuery(query): RawQuery,
    headers: HeaderMap,
    body: Body,
) -> Response {
    if let Err(resp) = reject_any_query(query.as_deref()) {
        return *resp;
    }
    let ticket = match admit_device_live_access(state.host.as_ref(), LiveAccessMode::Control) {
        Ok(ticket) => ticket,
        Err(resp) => return *resp,
    };
    let raw = match read_validated_json_body(&headers, body, MAX_CLOSE_BODY_BYTES).await {
        Ok(bytes) => bytes,
        Err(resp) => return *resp,
    };
    let forward = match checked_close(&raw) {
        Ok(forward) => forward,
        Err(resp) => return *resp,
    };
    let Ok(body) = serde_json::to_vec(&forward) else {
        return error_json(
            StatusCode::INTERNAL_SERVER_ERROR,
            "internal_error",
            "Failed to serialize device close request.",
        );
    };
    proxy_loopback(
        &state,
        &client,
        &ticket,
        Method::POST,
        "/api/device/close",
        Some(body),
        MAX_JSON_RESPONSE_BYTES,
    )
    .await
}
