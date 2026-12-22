//! Strict bounded wire codec facade dispatching between GOAT 2 `HostWs` and explicit `JsonRpc2` (`M1-B`).
//!
//! All parsing enforces byte caps BEFORE deserializing JSON and never echoes untrusted payload
//! bytes into error messages or `Debug` output.

use crate::contracts::RpcResponseEnvelope;
use crate::rpc::types::{
    MAX_RPC_CURSOR_BYTES, MAX_RPC_IDENTIFIER_BYTES, RpcError, RpcWireProtocol,
};
use crate::rpc::{host_ws, jsonrpc2};
use serde_json::Value;
use std::fmt;

/// Wire frame type emitted on GOAT 2 host WS when unsubscribing a stream.
pub const HOST_WS_UNSUBSCRIBE_TYPE: &str = "unsubscribe";

/// Non-terminal correlated progress frame type emitted during `git_run_action`.
pub const HOST_WS_GIT_ACTION_PROGRESS_TYPE: &str = "git_action_progress";

/// JSON-RPC 2.0 wire methods used only when [`RpcWireProtocol::JsonRpc2`] is explicitly enabled.
pub const STREAM_SUBSCRIBE_METHOD: &str = "stream.subscribe";
pub const STREAM_UNSUBSCRIBE_METHOD: &str = "stream.unsubscribe";
pub const STREAM_EVENT_METHOD: &str = "stream.event";

/// Decoded, validated host ingress frame before correlation/subscription routing.
///
/// `Debug` redacts payload/result/error bodies so application payloads never leak into logs.
#[derive(Clone, PartialEq, Eq)]
pub enum DecodedIngressFrame {
    /// Terminal command/read reply (`command_result`, `error` with `reqId`, or typed read reply).
    Response {
        frame_type: Option<String>,
        envelope: RpcResponseEnvelope,
    },
    /// Non-terminal correlated progress event (e.g. `git_action_progress`); does NOT settle request.
    Progress {
        request_id: String,
        frame_type: String,
        payload_json: String,
    },
    /// Typed stream event carrying `subId` and full unmodified JSON payload.
    StreamEvent {
        subscription_id: String,
        frame_type: String,
        cursor: Option<String>,
        payload_json: String,
    },
    /// Unscoped host notification.
    Notification { method: String, params_json: String },
}

impl fmt::Debug for DecodedIngressFrame {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Response {
                frame_type,
                envelope,
            } => f
                .debug_struct("Response")
                .field("frame_type", frame_type)
                .field("request_id", &envelope.request_id)
                .field("has_result", &envelope.result_json.is_some())
                .field("error_code", &envelope.error.as_ref().map(|e| e.code))
                .finish(),
            Self::Progress {
                request_id,
                frame_type,
                ..
            } => f
                .debug_struct("Progress")
                .field("request_id", request_id)
                .field("frame_type", frame_type)
                .field("payload_json", &"[REDACTED]")
                .finish(),
            Self::StreamEvent {
                subscription_id,
                frame_type,
                cursor,
                ..
            } => f
                .debug_struct("StreamEvent")
                .field("subscription_id", subscription_id)
                .field("frame_type", frame_type)
                .field("has_cursor", &cursor.is_some())
                .field("payload_json", &"[REDACTED]")
                .finish(),
            Self::Notification { method, .. } => f
                .debug_struct("Notification")
                .field("method", method)
                .field("params_json", &"[REDACTED]")
                .finish(),
        }
    }
}

/// Expected typed non-`command_result` terminal HostFrame `type` for HostWs read methods.
pub fn expected_host_ws_reply_type(method: &str) -> Option<&'static str> {
    match method {
        "read_page" => Some("page"),
        "history_backfill" => Some("history_backfill"),
        "find_in_thread" => Some("thread_find_matches"),
        "vcs_commits" => Some("vcs_commits"),
        "vcs_diff" => Some("vcs_diff"),
        "vcs_patch" => Some("vcs_patch"),
        "vcs_diff_file_contents" => Some("vcs_diff_file_contents"),
        "checkpoint_restore" => Some("checkpoint_restore"),
        "checkpoint_redo" => Some("checkpoint_redo"),
        "project_card_page" | "card_page" => Some("card_page"),
        _ => None,
    }
}

/// Validate a non-empty bounded identifier with no ASCII/Unicode control characters or surrounding whitespace.
pub fn validate_identifier(field: &str, value: &str) -> Result<(), RpcError> {
    if value.is_empty() {
        return Err(RpcError::InvalidRequest {
            field: field.into(),
            reason: "cannot be empty".into(),
        });
    }
    if value.len() > MAX_RPC_IDENTIFIER_BYTES {
        return Err(RpcError::InvalidRequest {
            field: field.into(),
            reason: format!("exceeds {MAX_RPC_IDENTIFIER_BYTES} bytes"),
        });
    }
    if value.trim() != value {
        return Err(RpcError::InvalidRequest {
            field: field.into(),
            reason: "must not contain leading or trailing whitespace".into(),
        });
    }
    if has_control_char(value) {
        return Err(RpcError::InvalidRequest {
            field: field.into(),
            reason: "must not contain control characters".into(),
        });
    }
    Ok(())
}

/// Validate an optional stream cursor (opaque string or serialized JSON cursor object).
pub fn validate_cursor(cursor: Option<&str>) -> Result<(), RpcError> {
    if let Some(value) = cursor {
        if value.is_empty() {
            return Err(RpcError::InvalidRequest {
                field: "cursor".into(),
                reason: "cursor cannot be empty when present".into(),
            });
        }
        if value.len() > MAX_RPC_CURSOR_BYTES {
            return Err(RpcError::InvalidRequest {
                field: "cursor".into(),
                reason: format!("cursor exceeds {MAX_RPC_CURSOR_BYTES} bytes"),
            });
        }
        if has_control_char(value) {
            return Err(RpcError::InvalidRequest {
                field: "cursor".into(),
                reason: "cursor must not contain control characters".into(),
            });
        }
    }
    Ok(())
}

fn has_control_char(value: &str) -> bool {
    value
        .chars()
        .any(|c| c.is_control() || c == '\u{2028}' || c == '\u{2029}')
}

pub(crate) fn check_size(bytes: usize, max_bytes: usize) -> Result<(), RpcError> {
    if bytes > max_bytes {
        return Err(RpcError::PayloadTooLarge {
            bytes: bytes as u64,
            limit: max_bytes as u64,
        });
    }
    Ok(())
}

pub(crate) fn safe_json_error_reason(error: &serde_json::Error) -> &'static str {
    match error.classify() {
        serde_json::error::Category::Io => "unreadable JSON input",
        serde_json::error::Category::Syntax => "malformed JSON syntax",
        serde_json::error::Category::Data => "invalid JSON value shape",
        serde_json::error::Category::Eof => "truncated JSON input",
    }
}

/// Encode an outbound request frame in either GOAT 2 `HostWs` or explicit `JsonRpc2` wire format.
pub fn encode_request_frame(
    protocol: RpcWireProtocol,
    request_id: &str,
    client_request_id: Option<&str>,
    method: &str,
    params_json: &str,
    max_bytes: usize,
) -> Result<String, RpcError> {
    validate_identifier("request_id", request_id)?;
    validate_identifier("method", method)?;
    if let Some(cid) = client_request_id {
        validate_identifier("client_request_id", cid)?;
    }
    check_size(params_json.len(), max_bytes)?;

    let params: Value =
        serde_json::from_str(params_json).map_err(|err| RpcError::InvalidRequest {
            field: "params_json".into(),
            reason: safe_json_error_reason(&err).into(),
        })?;

    let frame = match protocol {
        RpcWireProtocol::HostWs => {
            host_ws::build_request_value(request_id, client_request_id, method, params)?
        }
        RpcWireProtocol::JsonRpc2 => jsonrpc2::build_request_value(request_id, method, params)?,
    };

    let encoded = serde_json::to_string(&frame).map_err(|_| RpcError::MalformedFrame {
        reason: "failed to serialize RPC request frame".into(),
    })?;
    check_size(encoded.len(), max_bytes)?;
    Ok(encoded)
}

/// Encode an outbound subscription frame in either GOAT 2 `HostWs` or explicit `JsonRpc2` wire format.
pub fn encode_subscribe_frame(
    protocol: RpcWireProtocol,
    subscription_id: &str,
    topic: &str,
    cursor: Option<&str>,
    params_json: Option<&str>,
    max_bytes: usize,
) -> Result<String, RpcError> {
    validate_identifier("subscription_id", subscription_id)?;
    validate_identifier("topic", topic)?;
    validate_cursor(cursor)?;

    let frame = match protocol {
        RpcWireProtocol::HostWs => {
            host_ws::build_subscribe_value(subscription_id, topic, cursor, params_json, max_bytes)?
        }
        RpcWireProtocol::JsonRpc2 => {
            jsonrpc2::build_subscribe_value(subscription_id, topic, cursor)
        }
    };

    let encoded = serde_json::to_string(&frame).map_err(|_| RpcError::MalformedFrame {
        reason: "failed to serialize subscribe frame".into(),
    })?;
    check_size(encoded.len(), max_bytes)?;
    Ok(encoded)
}

/// Encode an outbound subscription teardown frame.
pub fn encode_unsubscribe_frame(
    protocol: RpcWireProtocol,
    subscription_id: &str,
    max_bytes: usize,
) -> Result<String, RpcError> {
    validate_identifier("subscription_id", subscription_id)?;

    let frame = match protocol {
        RpcWireProtocol::HostWs => host_ws::build_unsubscribe_value(subscription_id),
        RpcWireProtocol::JsonRpc2 => jsonrpc2::build_unsubscribe_value(subscription_id),
    };

    let encoded = serde_json::to_string(&frame).map_err(|_| RpcError::MalformedFrame {
        reason: "failed to serialize unsubscribe frame".into(),
    })?;
    check_size(encoded.len(), max_bytes)?;
    Ok(encoded)
}

/// Strictly decode one raw UTF-8 inbound frame under `max_bytes` according to `protocol`.
pub fn decode_ingress_frame(
    protocol: RpcWireProtocol,
    raw_json: &str,
    max_bytes: usize,
) -> Result<DecodedIngressFrame, RpcError> {
    check_size(raw_json.len(), max_bytes)?;
    if raw_json.trim().is_empty() {
        return Err(RpcError::MalformedFrame {
            reason: "empty frame".into(),
        });
    }

    let parsed: Value = serde_json::from_str(raw_json).map_err(|err| RpcError::MalformedFrame {
        reason: safe_json_error_reason(&err).into(),
    })?;
    let obj = parsed.as_object().ok_or_else(|| RpcError::MalformedFrame {
        reason: "top-level frame must be a JSON object".into(),
    })?;

    match protocol {
        RpcWireProtocol::HostWs => host_ws::decode_frame(raw_json, obj),
        RpcWireProtocol::JsonRpc2 => jsonrpc2::decode_frame(obj),
    }
}

/// Extract a JSON-RPC 2.0 string cursor (`stream.event` only).
pub(crate) fn extract_optional_cursor(value: Option<&Value>) -> Result<Option<String>, RpcError> {
    match value {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(s)) => {
            validate_cursor(Some(s.as_str())).map_err(|_| RpcError::MalformedFrame {
                reason: "invalid stream `cursor`".into(),
            })?;
            Ok(Some(s.clone()))
        }
        Some(_) => Err(RpcError::MalformedFrame {
            reason: "stream `cursor` must be a string or null".into(),
        }),
    }
}
