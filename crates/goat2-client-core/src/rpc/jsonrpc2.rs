//! Explicit JSON-RPC 2.0 wire encoder and ingress decoder (`M1-B`).
//!
//! Used ONLY when [`crate::rpc::RpcWireProtocol::JsonRpc2`] is explicitly configured for external
//! JSON-RPC 2.0 endpoints; GOAT 2 host WebSocket sessions use `RpcWireProtocol::HostWs`.

use crate::contracts::{RpcErrorPayload, RpcResponseEnvelope};
use crate::rpc::codec::{
    DecodedIngressFrame, STREAM_EVENT_METHOD, STREAM_SUBSCRIBE_METHOD, STREAM_UNSUBSCRIBE_METHOD,
    extract_optional_cursor, validate_identifier,
};
use crate::rpc::types::{JSONRPC_VERSION, RpcError};
use serde_json::{Map, Value};

/// Build a JSON-RPC 2.0 request object (`jsonrpc`, `id`, `method`, `params`).
pub(crate) fn build_request_value(
    request_id: &str,
    method: &str,
    params: Value,
) -> Result<Value, RpcError> {
    if !matches!(params, Value::Object(_) | Value::Array(_)) {
        return Err(RpcError::InvalidRequest {
            field: "params_json".into(),
            reason: "JSON-RPC params must be a JSON object or array".into(),
        });
    }
    let mut obj = Map::with_capacity(4);
    obj.insert("jsonrpc".into(), Value::String(JSONRPC_VERSION.into()));
    obj.insert("id".into(), Value::String(request_id.to_owned()));
    obj.insert("method".into(), Value::String(method.to_owned()));
    obj.insert("params".into(), params);
    Ok(Value::Object(obj))
}

/// Build a JSON-RPC 2.0 `stream.subscribe` notification frame.
pub(crate) fn build_subscribe_value(
    subscription_id: &str,
    topic: &str,
    cursor: Option<&str>,
) -> Value {
    let mut params = Map::with_capacity(3);
    params.insert("subId".into(), Value::String(subscription_id.to_owned()));
    params.insert("topic".into(), Value::String(topic.to_owned()));
    if let Some(c) = cursor {
        params.insert("cursor".into(), Value::String(c.to_owned()));
    }
    let mut obj = Map::with_capacity(3);
    obj.insert("jsonrpc".into(), Value::String(JSONRPC_VERSION.into()));
    obj.insert(
        "method".into(),
        Value::String(STREAM_SUBSCRIBE_METHOD.into()),
    );
    obj.insert("params".into(), Value::Object(params));
    Value::Object(obj)
}

/// Build a JSON-RPC 2.0 `stream.unsubscribe` notification frame.
pub(crate) fn build_unsubscribe_value(subscription_id: &str) -> Value {
    let mut params = Map::with_capacity(1);
    params.insert("subId".into(), Value::String(subscription_id.to_owned()));
    let mut obj = Map::with_capacity(3);
    obj.insert("jsonrpc".into(), Value::String(JSONRPC_VERSION.into()));
    obj.insert(
        "method".into(),
        Value::String(STREAM_UNSUBSCRIBE_METHOD.into()),
    );
    obj.insert("params".into(), Value::Object(params));
    Value::Object(obj)
}

/// Strictly decode one JSON-RPC 2.0 response, `stream.event`, or notification object.
pub(crate) fn decode_frame(obj: &Map<String, Value>) -> Result<DecodedIngressFrame, RpcError> {
    if obj.get("jsonrpc").and_then(Value::as_str) != Some(JSONRPC_VERSION) {
        return Err(RpcError::MalformedFrame {
            reason: "JSON-RPC 2.0 frame requires `jsonrpc: \"2.0\"`".into(),
        });
    }

    if let Some(id_val) = obj.get("id") {
        return decode_response(id_val, obj);
    }

    if let Some(method_val) = obj.get("method") {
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
            let sub_id = params.get("subId").and_then(Value::as_str).ok_or_else(|| {
                RpcError::MalformedFrame {
                    reason: "`stream.event` requires string `params.subId`".into(),
                }
            })?;
            validate_identifier("subId", sub_id).map_err(|_| RpcError::MalformedFrame {
                reason: "invalid `params.subId`".into(),
            })?;
            let cursor = extract_optional_cursor(params.get("cursor"))?;
            let payload_json =
                serde_json::to_string(params).map_err(|_| RpcError::MalformedFrame {
                    reason: "failed to serialize `stream.event` params".into(),
                })?;
            return Ok(DecodedIngressFrame::StreamEvent {
                subscription_id: sub_id.to_owned(),
                frame_type: STREAM_EVENT_METHOD.into(),
                cursor,
                payload_json,
            });
        }

        let params_json = match obj.get("params") {
            None => "{}".into(),
            Some(val @ (Value::Object(_) | Value::Array(_))) => serde_json::to_string(val)
                .map_err(|_| RpcError::MalformedFrame {
                    reason: "failed to serialize notification params".into(),
                })?,
            Some(_) => {
                return Err(RpcError::MalformedFrame {
                    reason: "notification `params` must be an object or array".into(),
                });
            }
        };
        return Ok(DecodedIngressFrame::Notification {
            method: method.to_owned(),
            params_json,
        });
    }

    Err(RpcError::MalformedFrame {
        reason: "JSON-RPC 2.0 frame must include `id` or `method`".into(),
    })
}

fn decode_response(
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

    match (obj.get("result"), obj.get("error")) {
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
            Ok(DecodedIngressFrame::Response {
                frame_type: None,
                envelope: RpcResponseEnvelope {
                    request_id: request_id.to_owned(),
                    result_json: Some(result_json),
                    error: None,
                },
            })
        }
        (None, Some(error_val)) => {
            let err_obj = error_val
                .as_object()
                .ok_or_else(|| RpcError::MalformedFrame {
                    reason: "response `error` must be a JSON object".into(),
                })?;
            let code = err_obj.get("code").and_then(Value::as_i64).ok_or_else(|| {
                RpcError::MalformedFrame {
                    reason: "response `error.code` must be an integer".into(),
                }
            })?;
            let message = err_obj
                .get("message")
                .and_then(Value::as_str)
                .ok_or_else(|| RpcError::MalformedFrame {
                    reason: "response `error.message` must be a string".into(),
                })?;
            let data_json = match err_obj.get("data") {
                None | Some(Value::Null) => None,
                Some(data) => {
                    Some(
                        serde_json::to_string(data).map_err(|_| RpcError::MalformedFrame {
                            reason: "failed to serialize response `error.data`".into(),
                        })?,
                    )
                }
            };
            Ok(DecodedIngressFrame::Response {
                frame_type: None,
                envelope: RpcResponseEnvelope {
                    request_id: request_id.to_owned(),
                    result_json: None,
                    error: Some(RpcErrorPayload {
                        code,
                        message: message.to_owned(),
                        data_json,
                    }),
                },
            })
        }
    }
}
