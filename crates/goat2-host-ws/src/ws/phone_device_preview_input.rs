//! Paired-phone `POST /api/device/input` endpoint for live simulator/emulator & physical-iOS input.
//!
//! Accepts canonical `PhoneRelayInput` payloads (`tap`, `swipe`, `button`, `pressKey`, `releaseHid`)
//! and `rotate` orientation commands on the authenticated, owner-scoped, live-access-fenced phone
//! device preview router.

use axum::body::Body;
use axum::extract::{RawQuery, State};
use axum::http::{HeaderMap, Method, StatusCode};
use axum::response::{IntoResponse, Response};
use goat2_contracts::{
    AgentSurfaceErrorCode, DeviceSettingsRequest, LiveAccessMode, PhoneRelayButton, PhoneRelayInput,
};
use serde::Deserialize;
use serde_json::json;

use crate::api::Command;
use crate::ws::phone::PhoneAddr;

use super::{
    MAX_ACTION_BODY_BYTES, MAX_JSON_RESPONSE_BYTES, PhoneDevicePreviewState,
    admit_device_live_access, attach_security_headers, check_ticket, error_json,
    is_valid_hub_device_id, is_valid_retry_host_id, owner_device_preview_admitted, proxy_loopback,
    read_validated_json_body, reject_any_query,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub(super) enum DeviceInputPlatform {
    Ios,
    Android,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(super) enum DeviceOrientation {
    Portrait,
    PortraitUpsideDown,
    LandscapeLeft,
    LandscapeRight,
}

impl DeviceOrientation {
    pub(super) fn as_str(self) -> &'static str {
        match self {
            Self::Portrait => "portrait",
            Self::PortraitUpsideDown => "portrait_upside_down",
            Self::LandscapeLeft => "landscape_left",
            Self::LandscapeRight => "landscape_right",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
enum PhoneInputButton {
    Home,
    Back,
    #[serde(alias = "app_switcher")]
    AppSwitcher,
}

impl From<PhoneInputButton> for PhoneRelayButton {
    fn from(value: PhoneInputButton) -> Self {
        match value {
            PhoneInputButton::Home => Self::Home,
            PhoneInputButton::Back => Self::Back,
            PhoneInputButton::AppSwitcher => Self::AppSwitcher,
        }
    }
}

#[derive(Debug, Deserialize)]
#[serde(tag = "type", rename_all = "camelCase", deny_unknown_fields)]
enum PhoneDeviceInputPayload {
    Tap {
        x: u16,
        y: u16,
    },
    Swipe {
        x1: u16,
        y1: u16,
        x2: u16,
        y2: u16,
        #[serde(default, rename = "durationMs")]
        duration_ms: Option<u64>,
    },
    PressKey {
        key: String,
    },
    Button {
        #[serde(alias = "button")]
        name: PhoneInputButton,
    },
    ReleaseHid,
    Rotate {
        #[serde(alias = "value")]
        orientation: DeviceOrientation,
    },
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct PhoneDeviceInputRequest {
    device_id: String,
    #[serde(default)]
    host_id: Option<String>,
    #[serde(default)]
    #[allow(dead_code)]
    platform: Option<DeviceInputPlatform>,
    input: PhoneDeviceInputPayload,
}

pub(super) async fn post_input(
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
    let raw = match read_validated_json_body(&headers, body, MAX_ACTION_BODY_BYTES).await {
        Ok(bytes) => bytes,
        Err(resp) => return *resp,
    };
    let parsed: PhoneDeviceInputRequest = match serde_json::from_slice(&raw) {
        Ok(req) => req,
        Err(_) => {
            return error_json(
                StatusCode::BAD_REQUEST,
                "invalid_input",
                "Invalid device input request payload.",
            );
        }
    };
    if !is_valid_hub_device_id(&parsed.device_id) {
        return error_json(
            StatusCode::BAD_REQUEST,
            "invalid_input",
            "Invalid deviceId in device input request.",
        );
    }
    if let Some(ref host_id) = parsed.host_id
        && !is_valid_retry_host_id(host_id)
    {
        return error_json(
            StatusCode::BAD_REQUEST,
            "invalid_input",
            "Only hostId=local is allowed on phone device input.",
        );
    }

    match parsed.input {
        PhoneDeviceInputPayload::Rotate { orientation } => {
            let action_body = match serde_json::to_vec(&json!({
                "type": "setOrientation",
                "hostId": parsed.host_id.as_deref().unwrap_or("local"),
                "deviceId": parsed.device_id,
                "value": orientation.as_str(),
            })) {
                Ok(bytes) => bytes,
                Err(_) => {
                    return error_json(
                        StatusCode::INTERNAL_SERVER_ERROR,
                        "internal_error",
                        "Failed to serialize device orientation request.",
                    );
                }
            };
            proxy_loopback(
                &state,
                &client,
                &ticket,
                Method::POST,
                "/api/device/action",
                Some(action_body),
                MAX_JSON_RESPONSE_BYTES,
            )
            .await
        }
        other => {
            let relay_input = match other {
                PhoneDeviceInputPayload::Tap { x, y } => PhoneRelayInput::Tap { x, y },
                PhoneDeviceInputPayload::Swipe {
                    x1,
                    y1,
                    x2,
                    y2,
                    duration_ms,
                } => PhoneRelayInput::Swipe {
                    x1,
                    y1,
                    x2,
                    y2,
                    duration_ms,
                },
                PhoneDeviceInputPayload::PressKey { key } => PhoneRelayInput::PressKey { key },
                PhoneDeviceInputPayload::Button { name } => {
                    PhoneRelayInput::Button { name: name.into() }
                }
                PhoneDeviceInputPayload::ReleaseHid => PhoneRelayInput::ReleaseHid,
                PhoneDeviceInputPayload::Rotate { .. } => unreachable!(),
            };
            if !relay_input.is_valid() {
                return error_json(
                    StatusCode::BAD_REQUEST,
                    "invalid_input",
                    "Points must be within 0..=10000, durations within 1..=5000ms, and keys short and printable.",
                );
            }
            if !owner_device_preview_admitted(&state.auth, &client) {
                return error_json(
                    StatusCode::FORBIDDEN,
                    "owner_phone_device_preview_required",
                    "Device preview requires a listed owner phone pairing with orchestration:operate scope.",
                );
            }
            if let Err(resp) = check_ticket(&ticket) {
                return *resp;
            }
            let req_id = format!("phone-device-input-{}", uuid::Uuid::new_v4());
            let client_request_id = req_id.clone();
            let command = Command::DeviceSettings {
                req_id,
                client_request_id,
                machine: None,
                request: DeviceSettingsRequest::PhoneInput {
                    host_id: parsed.host_id,
                    device_id: parsed.device_id,
                    input: relay_input,
                },
            };
            let reply = goat2_host_kit::live_access::REMOTE_LIVE_TICKET
                .scope(ticket.clone(), state.host.command(command))
                .await;
            // Post-execution ticket and live-pairing check: refuse if access was lowered or revoked.
            if !owner_device_preview_admitted(&state.auth, &client) {
                return error_json(
                    StatusCode::FORBIDDEN,
                    "owner_phone_device_preview_required",
                    "Device preview requires a listed owner phone pairing with orchestration:operate scope.",
                );
            }
            if let Err(resp) = check_ticket(&ticket) {
                return *resp;
            }
            match reply {
                Ok(val) => {
                    let body = val
                        .device_settings
                        .map(|v| *v)
                        .unwrap_or_else(|| json!({ "ok": true, "accepted": true }));
                    let mut resp = (StatusCode::OK, axum::Json(body)).into_response();
                    attach_security_headers(&mut resp);
                    resp
                }
                Err(err) => map_command_error(err),
            }
        }
    }
}

fn map_command_error(err: goat2_contracts::CommandError) -> Response {
    let status = if err.reason.starts_with("live_access_")
        || matches!(err.code, AgentSurfaceErrorCode::PermissionDenied)
    {
        StatusCode::FORBIDDEN
    } else if matches!(err.code, AgentSurfaceErrorCode::InvalidRequest)
        || err.reason == "invalid_input"
    {
        StatusCode::BAD_REQUEST
    } else if err.reason == "unknown_outcome" || matches!(err.code, AgentSurfaceErrorCode::Internal)
    {
        StatusCode::BAD_GATEWAY
    } else {
        // Keep unavailable / not-found errors as 503 rather than 404 so mobile clients never
        // mistake a device-level error for an unmounted `/api/device/input` route.
        StatusCode::SERVICE_UNAVAILABLE
    };
    error_json(status, &err.reason, err.message)
}
