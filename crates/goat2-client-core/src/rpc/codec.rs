//! Strict bounded wire codec for GOAT 2 Host WS (`ClientFrame`/`HostFrame`) and explicit JSON-RPC 2.0 (`M1-B`).
//!
//! All parsing enforces byte caps BEFORE deserializing JSON and never echoes untrusted payload
//! bytes into error messages.

use crate::contracts::{RpcErrorPayload, RpcResponseEnvelope};
use crate::rpc::jsonrpc2;
use crate::rpc::types::{
    MAX_RPC_CURSOR_BYTES, MAX_RPC_IDENTIFIER_BYTES, RpcError, RpcWireProtocol,
};
use serde_json::{Map, Value};

/// Wire frame type emitted on GOAT 2 host WS when unsubscribing a stream.
pub const HOST_WS_UNSUBSCRIBE_TYPE: &str = "unsubscribe";

/// JSON-RPC 2.0 wire methods used only when [`RpcWireProtocol::JsonRpc2`] is explicitly enabled.
pub const STREAM_SUBSCRIBE_METHOD: &str = "stream.subscribe";
pub const STREAM_UNSUBSCRIBE_METHOD: &str = "stream.unsubscribe";
pub const STREAM_EVENT_METHOD: &str = "stream.event";

/// Decoded, validated host ingress frame before correlation/subscription routing.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DecodedIngressFrame {
    Response(RpcResponseEnvelope),
    StreamEvent {
        subscription_id: String,
        frame_type: String,
        cursor: Option<String>,
        payload_json: String,
    },
    Notification {
        method: String,
        params_json: String,
    },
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

/// Validate an optional stream cursor token.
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

fn check_size(bytes: usize, max_bytes: usize) -> Result<(), RpcError> {
    if bytes > max_bytes {
        return Err(RpcError::PayloadTooLarge {
            bytes: bytes as u64,
            limit: max_bytes as u64,
        });
    }
    Ok(())
}

fn safe_json_error_reason(error: &serde_json::Error) -> &'static str {
    match error.classify() {
        serde_json::error::Category::Io => "unreadable JSON input",
        serde_json::error::Category::Syntax => "malformed JSON syntax",
        serde_json::error::Category::Data => "invalid JSON value shape",
        serde_json::error::Category::Eof => "truncated JSON input",
    }
}

/// Encode an outbound request frame in either GOAT 2 `HostWs` (`ClientFrame`) or explicit `JsonRpc2` wire format.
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
            let mut obj = match params {
                Value::Object(map) => map,
                _ => {
                    return Err(RpcError::InvalidRequest {
                        field: "params_json".into(),
                        reason: "HostWs request params must be a JSON object".into(),
                    });
                }
            };
            for reserved in ["type", "reqId", "clientRequestId", "subId"] {
                if obj.contains_key(reserved) {
                    return Err(RpcError::InvalidRequest {
                        field: "params_json".into(),
                        reason: "params must not override reserved wire envelope fields".into(),
                    });
                }
            }
            obj.insert("type".into(), Value::String(method.to_owned()));
            obj.insert("reqId".into(), Value::String(request_id.to_owned()));
            if let Some(cid) = client_request_id {
                obj.insert("clientRequestId".into(), Value::String(cid.to_owned()));
            }
            Value::Object(obj)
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
            let mut obj = match params_json {
                Some(raw) => {
                    check_size(raw.len(), max_bytes)?;
                    match serde_json::from_str::<Value>(raw).map_err(|err| {
                        RpcError::InvalidRequest {
                            field: "params_json".into(),
                            reason: safe_json_error_reason(&err).into(),
                        }
                    })? {
                        Value::Object(map) => map,
                        _ => {
                            return Err(RpcError::InvalidRequest {
                                field: "params_json".into(),
                                reason: "HostWs subscribe params must be a JSON object".into(),
                            });
                        }
                    }
                }
                None => Map::with_capacity(3),
            };
            for reserved in ["type", "subId", "reqId"] {
                if obj.contains_key(reserved) {
                    return Err(RpcError::InvalidRequest {
                        field: "params_json".into(),
                        reason: "subscribe params must not override reserved wire fields".into(),
                    });
                }
            }
            obj.insert("type".into(), Value::String(topic.to_owned()));
            obj.insert("subId".into(), Value::String(subscription_id.to_owned()));
            if let Some(c) = cursor {
                obj.entry("cursor".to_owned())
                    .or_insert_with(|| Value::String(c.to_owned()));
            }
            Value::Object(obj)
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

/// Encode an outbound subscription teardown frame (`{ "type": "unsubscribe", "subId": ... }` on `HostWs`).
pub fn encode_unsubscribe_frame(
    protocol: RpcWireProtocol,
    subscription_id: &str,
    max_bytes: usize,
) -> Result<String, RpcError> {
    validate_identifier("subscription_id", subscription_id)?;

    let frame = match protocol {
        RpcWireProtocol::HostWs => {
            let mut obj = Map::with_capacity(2);
            obj.insert(
                "type".into(),
                Value::String(HOST_WS_UNSUBSCRIBE_TYPE.into()),
            );
            obj.insert("subId".into(), Value::String(subscription_id.to_owned()));
            Value::Object(obj)
        }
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
        RpcWireProtocol::HostWs => decode_host_ws_frame(raw_json, obj),
        RpcWireProtocol::JsonRpc2 => jsonrpc2::decode_frame(obj),
    }
}

fn decode_host_ws_frame(
    raw_json: &str,
    obj: &Map<String, Value>,
) -> Result<DecodedIngressFrame, RpcError> {
    let frame_type =
        obj.get("type")
            .and_then(Value::as_str)
            .ok_or_else(|| RpcError::MalformedFrame {
                reason: "HostWs frame requires a string `type` tag".into(),
            })?;
    validate_identifier("type", frame_type).map_err(|_| RpcError::MalformedFrame {
        reason: "invalid HostWs `type` tag".into(),
    })?;

    match frame_type {
        "command_result" => decode_host_command_result(obj),
        "error" => decode_host_error_frame(raw_json, obj),
        _ => {
            if let Some(req_val) = obj.get("reqId") {
                let req_id = req_val.as_str().ok_or_else(|| RpcError::MalformedFrame {
                    reason: "HostWs `reqId` must be a string".into(),
                })?;
                validate_identifier("reqId", req_id).map_err(|_| RpcError::MalformedFrame {
                    reason: "invalid HostWs `reqId`".into(),
                })?;
                return Ok(DecodedIngressFrame::Response(RpcResponseEnvelope {
                    request_id: req_id.to_owned(),
                    result_json: Some(raw_json.to_owned()),
                    error: None,
                }));
            }
            if let Some(sub_val) = obj.get("subId") {
                let sub_id = sub_val.as_str().ok_or_else(|| RpcError::MalformedFrame {
                    reason: "HostWs `subId` must be a string".into(),
                })?;
                validate_identifier("subId", sub_id).map_err(|_| RpcError::MalformedFrame {
                    reason: "invalid HostWs `subId`".into(),
                })?;
                let cursor = extract_optional_cursor(obj.get("cursor"))?;
                return Ok(DecodedIngressFrame::StreamEvent {
                    subscription_id: sub_id.to_owned(),
                    frame_type: frame_type.to_owned(),
                    cursor,
                    payload_json: raw_json.to_owned(),
                });
            }
            Ok(DecodedIngressFrame::Notification {
                method: frame_type.to_owned(),
                params_json: raw_json.to_owned(),
            })
        }
    }
}

fn decode_host_command_result(obj: &Map<String, Value>) -> Result<DecodedIngressFrame, RpcError> {
    let req_id =
        obj.get("reqId")
            .and_then(Value::as_str)
            .ok_or_else(|| RpcError::MalformedFrame {
                reason: "`command_result` requires string `reqId`".into(),
            })?;
    validate_identifier("reqId", req_id).map_err(|_| RpcError::MalformedFrame {
        reason: "invalid `command_result.reqId`".into(),
    })?;
    let ok = obj
        .get("ok")
        .and_then(Value::as_bool)
        .ok_or_else(|| RpcError::MalformedFrame {
            reason: "`command_result` requires boolean `ok`".into(),
        })?;

    if ok {
        if obj.get("error").is_some_and(|v| !v.is_null()) {
            return Err(RpcError::MalformedFrame {
                reason: "`command_result` with `ok: true` must not carry `error`".into(),
            });
        }
        let result_json = match obj.get("value") {
            None | Some(Value::Null) => "{}".to_owned(),
            Some(val) => serde_json::to_string(val).map_err(|_| RpcError::MalformedFrame {
                reason: "failed to serialize `command_result.value`".into(),
            })?,
        };
        Ok(DecodedIngressFrame::Response(RpcResponseEnvelope {
            request_id: req_id.to_owned(),
            result_json: Some(result_json),
            error: None,
        }))
    } else {
        if obj.get("value").is_some_and(|v| !v.is_null()) {
            return Err(RpcError::MalformedFrame {
                reason: "`command_result` with `ok: false` must not carry `value`".into(),
            });
        }
        let err_val = obj.get("error").and_then(Value::as_object).ok_or_else(|| {
            RpcError::MalformedFrame {
                reason: "`command_result` with `ok: false` requires object `error`".into(),
            }
        })?;
        let code_str = err_val.get("code").and_then(Value::as_str).ok_or_else(|| {
            RpcError::MalformedFrame {
                reason: "`command_result.error.code` must be a string".into(),
            }
        })?;
        let message = err_val
            .get("message")
            .and_then(Value::as_str)
            .ok_or_else(|| RpcError::MalformedFrame {
                reason: "`command_result.error.message` must be a string".into(),
            })?;
        let data_json = serde_json::to_string(err_val).map_err(|_| RpcError::MalformedFrame {
            reason: "failed to serialize `command_result.error`".into(),
        })?;
        Ok(DecodedIngressFrame::Response(RpcResponseEnvelope {
            request_id: req_id.to_owned(),
            result_json: None,
            error: Some(RpcErrorPayload {
                code: map_host_error_code(code_str),
                message: message.to_owned(),
                data_json: Some(data_json),
            }),
        }))
    }
}

fn decode_host_error_frame(
    raw_json: &str,
    obj: &Map<String, Value>,
) -> Result<DecodedIngressFrame, RpcError> {
    let code_str =
        obj.get("code")
            .and_then(Value::as_str)
            .ok_or_else(|| RpcError::MalformedFrame {
                reason: "HostWs `error` frame requires string `code`".into(),
            })?;
    let message =
        obj.get("message")
            .and_then(Value::as_str)
            .ok_or_else(|| RpcError::MalformedFrame {
                reason: "HostWs `error` frame requires string `message`".into(),
            })?;

    if let Some(req_val) = obj.get("reqId").filter(|v| !v.is_null()) {
        let req_id = req_val.as_str().ok_or_else(|| RpcError::MalformedFrame {
            reason: "HostWs `error.reqId` must be a string".into(),
        })?;
        validate_identifier("reqId", req_id).map_err(|_| RpcError::MalformedFrame {
            reason: "invalid HostWs `error.reqId`".into(),
        })?;
        return Ok(DecodedIngressFrame::Response(RpcResponseEnvelope {
            request_id: req_id.to_owned(),
            result_json: None,
            error: Some(RpcErrorPayload {
                code: map_host_error_code(code_str),
                message: message.to_owned(),
                data_json: Some(raw_json.to_owned()),
            }),
        }));
    }

    if let Some(sub_val) = obj.get("subId").filter(|v| !v.is_null()) {
        let sub_id = sub_val.as_str().ok_or_else(|| RpcError::MalformedFrame {
            reason: "HostWs `error.subId` must be a string".into(),
        })?;
        validate_identifier("subId", sub_id).map_err(|_| RpcError::MalformedFrame {
            reason: "invalid HostWs `error.subId`".into(),
        })?;
        return Ok(DecodedIngressFrame::StreamEvent {
            subscription_id: sub_id.to_owned(),
            frame_type: "error".into(),
            cursor: None,
            payload_json: raw_json.to_owned(),
        });
    }

    Ok(DecodedIngressFrame::Notification {
        method: "error".into(),
        params_json: raw_json.to_owned(),
    })
}

fn map_host_error_code(code: &str) -> i64 {
    match code {
        "invalid_request" | "invalid_params" | "bad_frame" => -32602,
        "not_found" => -32004,
        "permission_denied" | "unauthorized" | "forbidden" => -32001,
        "conflict" | "idempotency_conflict" => -32009,
        "unavailable" | "not_available" | "payload_too_large" => -32003,
        _ => -32000,
    }
}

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
