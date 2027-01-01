//! Native GOAT 2 Host WS (`ClientFrame`/`HostFrame`) wire encoder and ingress decoder (`M1-B`).

use crate::contracts::{RpcErrorPayload, RpcResponseEnvelope};
use crate::rpc::codec::{
    DecodedIngressFrame, HOST_WS_GIT_ACTION_PROGRESS_TYPE, HOST_WS_UNSUBSCRIBE_TYPE, check_size,
    safe_json_error_reason, validate_cursor, validate_identifier,
};
use crate::rpc::types::RpcError;
use serde_json::{Map, Value};
use std::fmt;

/// Build a native GOAT 2 `ClientFrame` command/read object (`type`, `reqId`, optional `clientRequestId`).
pub(crate) fn build_request_value(
    request_id: &str,
    client_request_id: Option<&str>,
    method: &str,
    params: Value,
) -> Result<Value, RpcError> {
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
    Ok(Value::Object(obj))
}

/// Build a native GOAT 2 `ClientFrame::Subscribe*` object with typed `after` cursors for
/// `subscribe_cards`, `subscribe_thread`, and `subscribe_terminal`.
pub(crate) fn build_subscribe_value(
    subscription_id: &str,
    topic: &str,
    cursor: Option<&str>,
    params_json: Option<&str>,
    max_bytes: usize,
) -> Result<Value, RpcError> {
    let mut obj = match params_json {
        Some(raw) => {
            check_size(raw.len(), max_bytes)?;
            match serde_json::from_str::<Value>(raw).map_err(|err| RpcError::InvalidRequest {
                field: "params_json".into(),
                reason: safe_json_error_reason(&err).into(),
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
        None => Map::with_capacity(4),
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

    match topic {
        "subscribe_cards" | "subscribe_thread" => {
            if !obj.contains_key("after") {
                match cursor {
                    Some(raw) => {
                        let mut after_map = parse_structured_cursor_map(raw)?;
                        if let Some(Value::String(event_log_id)) = after_map.remove("eventLogId") {
                            let trimmed = event_log_id.trim();
                            if !trimmed.is_empty() && !obj.contains_key("eventLogId") {
                                obj.insert(
                                    "eventLogId".into(),
                                    Value::String(trimmed.to_owned()),
                                );
                            }
                        }
                        obj.insert("after".into(), Value::Object(after_map));
                    }
                    None => {
                        obj.insert("after".into(), Value::Null);
                    }
                }
            }
        }
        "subscribe_terminal" => {
            if !obj.contains_key("after")
                && let Some(raw) = cursor
            {
                obj.insert(
                    "after".into(),
                    Value::Object(parse_structured_cursor_map(raw)?),
                );
            }
        }
        _ => {
            if let Some(raw) = cursor {
                obj.entry("cursor".to_owned())
                    .or_insert_with(|| Value::String(raw.to_owned()));
            }
        }
    }
    Ok(Value::Object(obj))
}

fn parse_structured_cursor_map(raw: &str) -> Result<Map<String, Value>, RpcError> {
    let parsed: Value = serde_json::from_str(raw).map_err(|_| RpcError::InvalidRequest {
        field: "cursor".into(),
        reason: "HostWs `after` cursor must be a valid JSON object".into(),
    })?;
    match parsed {
        Value::Object(map) => Ok(map),
        _ => Err(RpcError::InvalidRequest {
            field: "cursor".into(),
            reason: "HostWs `after` cursor must be a JSON object".into(),
        }),
    }
}

/// Build a native GOAT 2 `ClientFrame::Unsubscribe` object.
pub(crate) fn build_unsubscribe_value(subscription_id: &str) -> Value {
    let mut obj = Map::with_capacity(2);
    obj.insert(
        "type".into(),
        Value::String(HOST_WS_UNSUBSCRIBE_TYPE.into()),
    );
    obj.insert("subId".into(), Value::String(subscription_id.to_owned()));
    Value::Object(obj)
}

/// Strictly decode one native GOAT 2 `HostFrame` object, preserving full payloads and structured cursors.
pub(crate) fn decode_frame(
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
        "command_result" => decode_command_result(obj),
        "error" => decode_error_frame(raw_json, obj),
        HOST_WS_GIT_ACTION_PROGRESS_TYPE => {
            let req_id = obj.get("reqId").and_then(Value::as_str).ok_or_else(|| {
                RpcError::MalformedFrame {
                    reason: "`git_action_progress` requires string `reqId`".into(),
                }
            })?;
            validate_identifier("reqId", req_id).map_err(|_| RpcError::MalformedFrame {
                reason: "invalid `git_action_progress.reqId`".into(),
            })?;
            Ok(DecodedIngressFrame::Progress {
                request_id: req_id.to_owned(),
                frame_type: frame_type.to_owned(),
                payload_json: raw_json.to_owned(),
            })
        }
        _ => {
            if let Some(req_val) = obj.get("reqId") {
                let req_id = req_val.as_str().ok_or_else(|| RpcError::MalformedFrame {
                    reason: "HostWs `reqId` must be a string".into(),
                })?;
                validate_identifier("reqId", req_id).map_err(|_| RpcError::MalformedFrame {
                    reason: "invalid HostWs `reqId`".into(),
                })?;
                return Ok(DecodedIngressFrame::Response {
                    frame_type: Some(frame_type.to_owned()),
                    envelope: RpcResponseEnvelope {
                        request_id: req_id.to_owned(),
                        result_json: Some(raw_json.to_owned()),
                        error: None,
                    },
                });
            }
            if let Some(sub_val) = obj.get("subId") {
                let sub_id = sub_val.as_str().ok_or_else(|| RpcError::MalformedFrame {
                    reason: "HostWs `subId` must be a string".into(),
                })?;
                validate_identifier("subId", sub_id).map_err(|_| RpcError::MalformedFrame {
                    reason: "invalid HostWs `subId`".into(),
                })?;
                let cursor = extract_host_ws_cursor_with_event_log(
                    frame_type,
                    obj.get("cursor"),
                    obj.get("eventLogId").and_then(Value::as_str),
                )?;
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

fn decode_command_result(obj: &Map<String, Value>) -> Result<DecodedIngressFrame, RpcError> {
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
        Ok(DecodedIngressFrame::Response {
            frame_type: Some("command_result".into()),
            envelope: RpcResponseEnvelope {
                request_id: req_id.to_owned(),
                result_json: Some(result_json),
                error: None,
            },
        })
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
        Ok(DecodedIngressFrame::Response {
            frame_type: Some("command_result".into()),
            envelope: RpcResponseEnvelope {
                request_id: req_id.to_owned(),
                result_json: None,
                error: Some(RpcErrorPayload {
                    code: map_host_error_code(code_str),
                    message: message.to_owned(),
                    data_json: Some(data_json),
                }),
            },
        })
    }
}

fn decode_error_frame(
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
        return Ok(DecodedIngressFrame::Response {
            frame_type: Some("error".into()),
            envelope: RpcResponseEnvelope {
                request_id: req_id.to_owned(),
                result_json: None,
                error: Some(RpcErrorPayload {
                    code: map_host_error_code(code_str),
                    message: message.to_owned(),
                    data_json: Some(raw_json.to_owned()),
                }),
            },
        });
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

/// Structured host rejection details extracted from a [`RpcErrorPayload`] produced by
/// `HostFrame::CommandResult { ok: false, error }` or `HostFrame::Error`.
///
/// `Debug` redacts all untrusted host strings so sensitive payloads never leak into logs.
#[derive(Clone, PartialEq, Eq)]
pub struct HostErrorDetails {
    pub error_code: Option<String>,
    pub error_reason: Option<String>,
    pub error_message: Option<String>,
}

impl fmt::Debug for HostErrorDetails {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("HostErrorDetails")
            .field("has_error_code", &self.error_code.is_some())
            .field("has_error_reason", &self.error_reason.is_some())
            .field("has_error_message", &self.error_message.is_some())
            .finish()
    }
}

/// Extract structured `error_code`, `error_reason`, and `error_message` from an [`RpcErrorPayload`]
/// without leaking or losing host `CommandError` fields.
pub fn extract_host_error_details(payload: &RpcErrorPayload) -> HostErrorDetails {
    let mut error_code = None;
    let mut error_reason = None;
    if let Some(raw) = payload.data_json.as_deref()
        && let Ok(Value::Object(obj)) = serde_json::from_str::<Value>(raw)
    {
        error_code = obj
            .get("code")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_owned);
        error_reason = obj
            .get("reason")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_owned);
    }
    let error_message = Some(payload.message.trim())
        .filter(|s| !s.is_empty())
        .map(str::to_owned);
    HostErrorDetails {
        error_code,
        error_reason,
        error_message,
    }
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

fn extract_host_ws_cursor_with_event_log(
    frame_type: &str,
    value: Option<&Value>,
    event_log_id: Option<&str>,
) -> Result<Option<String>, RpcError> {
    if matches!(frame_type, "cards_caught_up" | "thread_caught_up")
        && let Some(Value::Object(map)) = value
        && let Some(id) = event_log_id.map(str::trim).filter(|s| !s.is_empty())
    {
        let mut combined = map.clone();
        combined.insert("eventLogId".to_owned(), Value::String(id.to_owned()));
        let encoded = serde_json::to_string(&Value::Object(combined)).map_err(|_| {
            RpcError::MalformedFrame {
                reason: "failed to encode structured stream `cursor`".into(),
            }
        })?;
        validate_cursor(Some(encoded.as_str())).map_err(|_| RpcError::MalformedFrame {
            reason: "structured stream `cursor` exceeds bounds".into(),
        })?;
        return Ok(Some(encoded));
    }
    extract_host_ws_cursor(value)
}

fn extract_host_ws_cursor(value: Option<&Value>) -> Result<Option<String>, RpcError> {
    match value {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(s)) => {
            validate_cursor(Some(s.as_str())).map_err(|_| RpcError::MalformedFrame {
                reason: "invalid stream `cursor`".into(),
            })?;
            Ok(Some(s.clone()))
        }
        Some(obj @ Value::Object(_)) => {
            let encoded = serde_json::to_string(obj).map_err(|_| RpcError::MalformedFrame {
                reason: "failed to encode structured stream `cursor`".into(),
            })?;
            validate_cursor(Some(encoded.as_str())).map_err(|_| RpcError::MalformedFrame {
                reason: "structured stream `cursor` exceeds bounds".into(),
            })?;
            Ok(Some(encoded))
        }
        Some(_) => Err(RpcError::MalformedFrame {
            reason: "HostWs stream `cursor` must be an object, string, or null".into(),
        }),
    }
}

#[cfg(test)]
mod tests {
    use super::Value;
    use crate::rpc::{RpcMultiplexer, StreamTopic};

    #[test]
    fn event_log_id_persists_with_cursor_across_reconnect_and_clears_on_reset() {
        let mut mux = RpcMultiplexer::with_defaults();
        let a1 = mux.attach_socket("env-1", "s1").unwrap();
        let c_id = mux
            .subscribe("sc-c", "s1", a1.attachment_epoch, StreamTopic { environment_id: "env-1".into(), topic: "subscribe_cards".into(), cursor: None }, None)
            .unwrap().subscription_id.unwrap();
        let t_id = mux
            .subscribe("sc-t", "s1", a1.attachment_epoch, StreamTopic { environment_id: "env-1".into(), topic: "subscribe_thread".into(), cursor: None }, Some(r#"{"threadId":"t-1"}"#))
            .unwrap().subscription_id.unwrap();

        mux.handle_ingress_frame("env-1", "s1", a1.attachment_epoch, &format!(r#"{{"type":"cards_caught_up","subId":"{c_id}","cursor":{{"epoch":"ep-1","cardSeq":12}},"eventLogId":"0123456789abcdef"}}"#)).unwrap();
        mux.handle_ingress_frame("env-1", "s1", a1.attachment_epoch, &format!(r#"{{"type":"thread_caught_up","subId":"{t_id}","threadId":"t-1","cursor":{{"epoch":"ep-t","seq":5}},"eventLogId":"0123456789abcdef"}}"#)).unwrap();

        mux.on_socket_closed("env-1", "s1", a1.attachment_epoch, None).unwrap();
        let a2 = mux.attach_socket("env-1", "s2").unwrap();
        let replayed = mux.replay_subscriptions_for_environment("env-1", "s2", a2.attachment_epoch).unwrap();
        assert_eq!(replayed.len(), 2);
        let (mut c2, mut t2) = (String::new(), String::new());
        for frame in &replayed {
            let v: Value = serde_json::from_str(&frame.payload_json).unwrap();
            assert_eq!(v["eventLogId"], "0123456789abcdef");
            if v["type"] == "subscribe_cards" { assert_eq!(v["after"]["cardSeq"], 12); c2 = frame.subscription_id.clone().unwrap(); }
            if v["type"] == "subscribe_thread" { assert_eq!(v["after"]["seq"], 5); t2 = frame.subscription_id.clone().unwrap(); }
        }
        assert!(!c2.is_empty() && !t2.is_empty());

        mux.handle_ingress_frame("env-1", "s2", a2.attachment_epoch, &format!(r#"{{"type":"thread_reset","subId":"{t2}","threadId":"t-1","reason":"epoch_changed"}}"#)).unwrap();
        mux.handle_ingress_frame("env-1", "s2", a2.attachment_epoch, &format!(r#"{{"type":"cards_reset","subId":"{c2}","reason":"epoch_changed"}}"#)).unwrap();
        mux.on_socket_closed("env-1", "s2", a2.attachment_epoch, None).unwrap();
        let a3 = mux.attach_socket("env-1", "s3").unwrap();
        let after_reset = mux.replay_subscriptions_for_environment("env-1", "s3", a3.attachment_epoch).unwrap();
        assert_eq!(after_reset.len(), 2);
        for frame in &after_reset {
            let v: Value = serde_json::from_str(&frame.payload_json).unwrap();
            assert!(v["after"].is_null());
            assert!(v.get("eventLogId").is_none());
        }
    }
}
