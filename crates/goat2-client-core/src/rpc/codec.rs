//! Strict bounded JSON-RPC 2.0 & Host WS stream frame codec (`M1-B`).
//!
//! All parsing enforces byte caps BEFORE deserializing JSON and never echoes untrusted payload
//! bytes into error messages.

use crate::contracts::{RpcErrorPayload, RpcResponseEnvelope};
use crate::rpc::types::{
    JSONRPC_VERSION, MAX_RPC_CURSOR_BYTES, MAX_RPC_IDENTIFIER_BYTES, RpcError,
};
use serde_json::{Map, Value};

/// Wire method used for stream subscription activation frames.
pub const STREAM_SUBSCRIBE_METHOD: &str = "stream.subscribe";

/// Wire method used for stream subscription teardown frames.
pub const STREAM_UNSUBSCRIBE_METHOD: &str = "stream.unsubscribe";

/// Wire method used for host-pushed stream event envelopes.
pub const STREAM_EVENT_METHOD: &str = "stream.event";

/// Decoded, validated host ingress frame before correlation/subscription routing.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DecodedIngressFrame {
    Response(RpcResponseEnvelope),
    StreamEvent {
        subscription_id: String,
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

/// Encode a JSON-RPC 2.0 request frame, validating params JSON and enforcing `max_bytes`.
pub fn encode_request_frame(
    request_id: &str,
    method: &str,
    params_json: &str,
    max_bytes: usize,
) -> Result<String, RpcError> {
    validate_identifier("request_id", request_id)?;
    validate_identifier("method", method)?;
    check_size(params_json.len(), max_bytes)?;

    let params: Value =
        serde_json::from_str(params_json).map_err(|err| RpcError::InvalidRequest {
            field: "params_json".into(),
            reason: safe_json_error_reason(&err).into(),
        })?;
    if !matches!(params, Value::Object(_) | Value::Array(_)) {
        return Err(RpcError::InvalidRequest {
            field: "params_json".into(),
            reason: "JSON-RPC params must be a JSON object or array".into(),
        });
    }

    let mut frame = Map::with_capacity(4);
    frame.insert("jsonrpc".into(), Value::String(JSONRPC_VERSION.into()));
    frame.insert("id".into(), Value::String(request_id.to_owned()));
    frame.insert("method".into(), Value::String(method.to_owned()));
    frame.insert("params".into(), params);

    let encoded =
        serde_json::to_string(&Value::Object(frame)).map_err(|_| RpcError::MalformedFrame {
            reason: "failed to serialize RPC request frame".into(),
        })?;
    check_size(encoded.len(), max_bytes)?;
    Ok(encoded)
}

/// Encode a bounded stream subscription activation frame.
pub fn encode_subscribe_frame(
    subscription_id: &str,
    topic: &str,
    cursor: Option<&str>,
    max_bytes: usize,
) -> Result<String, RpcError> {
    validate_identifier("subscription_id", subscription_id)?;
    validate_identifier("topic", topic)?;
    validate_cursor(cursor)?;

    let mut params = Map::with_capacity(3);
    params.insert("subId".into(), Value::String(subscription_id.to_owned()));
    params.insert("topic".into(), Value::String(topic.to_owned()));
    if let Some(c) = cursor {
        params.insert("cursor".into(), Value::String(c.to_owned()));
    }

    let mut frame = Map::with_capacity(3);
    frame.insert("jsonrpc".into(), Value::String(JSONRPC_VERSION.into()));
    frame.insert(
        "method".into(),
        Value::String(STREAM_SUBSCRIBE_METHOD.into()),
    );
    frame.insert("params".into(), Value::Object(params));

    let encoded =
        serde_json::to_string(&Value::Object(frame)).map_err(|_| RpcError::MalformedFrame {
            reason: "failed to serialize subscribe frame".into(),
        })?;
    check_size(encoded.len(), max_bytes)?;
    Ok(encoded)
}

/// Encode a bounded stream subscription teardown frame.
pub fn encode_unsubscribe_frame(
    subscription_id: &str,
    max_bytes: usize,
) -> Result<String, RpcError> {
    validate_identifier("subscription_id", subscription_id)?;

    let mut params = Map::with_capacity(1);
    params.insert("subId".into(), Value::String(subscription_id.to_owned()));

    let mut frame = Map::with_capacity(3);
    frame.insert("jsonrpc".into(), Value::String(JSONRPC_VERSION.into()));
    frame.insert(
        "method".into(),
        Value::String(STREAM_UNSUBSCRIBE_METHOD.into()),
    );
    frame.insert("params".into(), Value::Object(params));

    let encoded =
        serde_json::to_string(&Value::Object(frame)).map_err(|_| RpcError::MalformedFrame {
            reason: "failed to serialize unsubscribe frame".into(),
        })?;
    check_size(encoded.len(), max_bytes)?;
    Ok(encoded)
}

/// Strictly decode one raw UTF-8 host WebSocket frame under `max_bytes`.
pub fn decode_ingress_frame(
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

    if let Some(version) = obj.get("jsonrpc")
        && version.as_str() != Some(JSONRPC_VERSION)
    {
        return Err(RpcError::MalformedFrame {
            reason: "unsupported jsonrpc version".into(),
        });
    }

    if let Some(id_val) = obj.get("id") {
        return decode_response_object(id_val, obj);
    }

    if let Some(sub_val) = obj.get("subId") {
        return decode_direct_stream_event(sub_val, obj);
    }

    if let Some(method_val) = obj.get("method") {
        return decode_notification_or_stream_event(method_val, obj);
    }

    Err(RpcError::MalformedFrame {
        reason: "frame must include `id`, `subId`, or `method`".into(),
    })
}

fn decode_response_object(
    id_val: &Value,
    obj: &Map<String, Value>,
) -> Result<DecodedIngressFrame, RpcError> {
    if obj.contains_key("method") {
        return Err(RpcError::MalformedFrame {
            reason: "response frame must not contain `method`".into(),
        });
    }
    let request_id = id_val.as_str().ok_or_else(|| RpcError::MalformedFrame {
        reason: "response `id` must be a non-empty string".into(),
    })?;
    validate_identifier("id", request_id).map_err(|_| RpcError::MalformedFrame {
        reason: "invalid response `id`".into(),
    })?;

    let result_field = obj.get("result");
    let error_field = obj.get("error");
    match (result_field, error_field) {
        (Some(_), Some(_)) => Err(RpcError::MalformedFrame {
            reason: "response must not contain both `result` and `error`".into(),
        }),
        (None, None) => Err(RpcError::MalformedFrame {
            reason: "response must contain either `result` or `error`".into(),
        }),
        (Some(result_val), None) => {
            let result_json =
                serde_json::to_string(result_val).map_err(|_| RpcError::MalformedFrame {
                    reason: "failed to serialize response result".into(),
                })?;
            Ok(DecodedIngressFrame::Response(RpcResponseEnvelope {
                request_id: request_id.to_owned(),
                result_json: Some(result_json),
                error: None,
            }))
        }
        (None, Some(error_val)) => {
            let payload = decode_error_payload(error_val)?;
            Ok(DecodedIngressFrame::Response(RpcResponseEnvelope {
                request_id: request_id.to_owned(),
                result_json: None,
                error: Some(payload),
            }))
        }
    }
}

fn decode_error_payload(value: &Value) -> Result<RpcErrorPayload, RpcError> {
    let err_obj = value.as_object().ok_or_else(|| RpcError::MalformedFrame {
        reason: "response `error` must be a JSON object".into(),
    })?;
    let code =
        err_obj
            .get("code")
            .and_then(Value::as_i64)
            .ok_or_else(|| RpcError::MalformedFrame {
                reason: "response `error.code` must be an integer".into(),
            })?;
    let message = err_obj
        .get("message")
        .and_then(Value::as_str)
        .ok_or_else(|| RpcError::MalformedFrame {
            reason: "response `error.message` must be a string".into(),
        })?;
    let data_json = match err_obj.get("data") {
        None | Some(Value::Null) => None,
        Some(data) => Some(
            serde_json::to_string(data).map_err(|_| RpcError::MalformedFrame {
                reason: "failed to serialize response `error.data`".into(),
            })?,
        ),
    };
    Ok(RpcErrorPayload {
        code,
        message: message.to_owned(),
        data_json,
    })
}

fn decode_direct_stream_event(
    sub_val: &Value,
    obj: &Map<String, Value>,
) -> Result<DecodedIngressFrame, RpcError> {
    let subscription_id = sub_val.as_str().ok_or_else(|| RpcError::MalformedFrame {
        reason: "`subId` must be a string".into(),
    })?;
    validate_identifier("subId", subscription_id).map_err(|_| RpcError::MalformedFrame {
        reason: "invalid `subId`".into(),
    })?;
    let cursor = extract_optional_cursor(obj.get("cursor"))?;
    let payload_val = obj.get("payload").or_else(|| obj.get("data"));
    let payload_json = match payload_val {
        Some(val) => serde_json::to_string(val),
        None => serde_json::to_string(obj),
    }
    .map_err(|_| RpcError::MalformedFrame {
        reason: "failed to serialize stream event payload".into(),
    })?;
    Ok(DecodedIngressFrame::StreamEvent {
        subscription_id: subscription_id.to_owned(),
        cursor,
        payload_json,
    })
}

fn decode_notification_or_stream_event(
    method_val: &Value,
    obj: &Map<String, Value>,
) -> Result<DecodedIngressFrame, RpcError> {
    let method = method_val
        .as_str()
        .ok_or_else(|| RpcError::MalformedFrame {
            reason: "`method` must be a string".into(),
        })?;
    validate_identifier("method", method).map_err(|_| RpcError::MalformedFrame {
        reason: "invalid `method`".into(),
    })?;

    if method == STREAM_EVENT_METHOD {
        let params = obj
            .get("params")
            .and_then(Value::as_object)
            .ok_or_else(|| RpcError::MalformedFrame {
                reason: "`stream.event` requires an object `params`".into(),
            })?;
        let sub_val = params
            .get("subId")
            .ok_or_else(|| RpcError::MalformedFrame {
                reason: "`stream.event` requires `params.subId`".into(),
            })?;
        return decode_direct_stream_event(sub_val, params);
    }

    let params_json = match obj.get("params") {
        None => "{}".into(),
        Some(val @ (Value::Object(_) | Value::Array(_))) => {
            serde_json::to_string(val).map_err(|_| RpcError::MalformedFrame {
                reason: "failed to serialize notification params".into(),
            })?
        }
        Some(_) => {
            return Err(RpcError::MalformedFrame {
                reason: "notification `params` must be an object or array".into(),
            });
        }
    };
    Ok(DecodedIngressFrame::Notification {
        method: method.to_owned(),
        params_json,
    })
}

fn extract_optional_cursor(value: Option<&Value>) -> Result<Option<String>, RpcError> {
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
