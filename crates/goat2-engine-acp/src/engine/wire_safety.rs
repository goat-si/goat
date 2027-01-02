//! ACP v2 wire safety: safe-integer JSON-RPC request IDs, ID type preservation, and
//! unknown-variant schema guards (`mcpServers` `name`, `configOptions` `currentValue`).

use serde_json::{Value, json};

/// Minimum IEEE-754 safe integer (`-(2^53 - 1)`).
pub const MIN_SAFE_INTEGER: i64 = -9_007_199_254_740_991;
/// Maximum IEEE-754 safe integer (`2^53 - 1`).
pub const MAX_SAFE_INTEGER: i64 = 9_007_199_254_740_991;

/// Result of inspecting an inbound JSON-RPC frame's `id` before handler dispatch.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum RequestIdCheck {
    /// Not an inbound request, or its `id` is valid for dispatch.
    Valid,
    /// Inbound v2 request with a numeric `id` outside IEEE-754 safe integer bounds
    /// (or non-integer numeric form such as a float).
    UnsafeNumericId,
}

/// Returns `true` when `value` is a JSON integer within `[-9007199254740991, 9007199254740991]`.
pub(crate) fn is_safe_integer_value(value: &Value) -> bool {
    let Value::Number(number) = value else {
        return false;
    };
    if let Some(signed) = number.as_i64() {
        (MIN_SAFE_INTEGER..=MAX_SAFE_INTEGER).contains(&signed)
    } else if let Some(unsigned) = number.as_u64() {
        unsigned <= MAX_SAFE_INTEGER as u64
    } else {
        false
    }
}

/// Inspect a raw JSON-RPC line received from an ACP v2 peer before handler dispatch.
///
/// Only requests (objects containing both `"method"` and `"id"`) are checked here:
/// - String IDs (including numeric-looking strings such as `"1"` or `"9007199254740992"`) are
///   always valid and remain distinct from numeric IDs.
/// - Numeric IDs must be exact integers in `[MIN_SAFE_INTEGER, MAX_SAFE_INTEGER]`; any other
///   number (out-of-range integer, float, scientific float) returns [`RequestIdCheck::UnsafeNumericId`].
pub(crate) fn check_inbound_v2_request_id(line: &str) -> RequestIdCheck {
    let Ok(Value::Object(map)) = serde_json::from_str::<Value>(line) else {
        return RequestIdCheck::Valid;
    };
    if !map.get("method").is_some_and(Value::is_string) {
        return RequestIdCheck::Valid;
    }
    let Some(id) = map.get("id") else {
        return RequestIdCheck::Valid;
    };
    match TypedJsonRpcId::from_value(id, true) {
        Some(_) => RequestIdCheck::Valid,
        None => RequestIdCheck::UnsafeNumericId,
    }
}

/// Canonical JSON-RPC `-32600` (`Invalid Request`) error response with `id: null` returned when an
/// inbound v2 request carries a numeric ID outside the IEEE-754 safe-integer range.
pub(crate) fn invalid_request_id_error_line() -> String {
    json!({
        "jsonrpc": "2.0",
        "id": null,
        "error": {
            "code": -32600,
            "message": "Invalid Request",
            "data": "JSON-RPC v2 numeric request id must be an IEEE-754 safe integer within [-9007199254740991, 9007199254740991]"
        }
    })
    .to_string()
}

/// Typed JSON-RPC ID key that preserves numeric vs string distinction (`1` != `"1"`).
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub(crate) enum TypedJsonRpcId {
    Null,
    Number(i64),
    Str(String),
}

impl TypedJsonRpcId {
    /// Parse a JSON-RPC ID value, rejecting unsafe numeric IDs on v2 when `strict_safe_int` is set.
    pub(crate) fn from_value(value: &Value, strict_safe_int: bool) -> Option<Self> {
        match value {
            Value::Null => Some(Self::Null),
            Value::String(s) => Some(Self::Str(s.clone())),
            Value::Number(_) => {
                if strict_safe_int && !is_safe_integer_value(value) {
                    return None;
                }
                value.as_i64().map(Self::Number)
            }
            _ => None,
        }
    }
}

/// Validate an MCP server entry from ACP wire payloads.
///
/// Unknown MCP transport types (anything other than `"stdio"`, `"http"`, `"sse"`, `"acp"`) MUST
/// carry a non-empty string `"name"` field.
pub(crate) fn validate_mcp_server_entry(entry: &Value) -> Result<(), &'static str> {
    let Some(obj) = entry.as_object() else {
        return Err("MCP server entry must be an object");
    };
    let kind = obj.get("type").and_then(Value::as_str);
    if matches!(kind, Some("stdio" | "http" | "sse" | "acp") | None) {
        return Ok(());
    }
    match obj.get("name").and_then(Value::as_str) {
        Some(name) if !name.trim().is_empty() => Ok(()),
        _ => Err("unknown MCP transport type requires a non-empty string `name`"),
    }
}

/// Validate a `configOptions` entry from ACP wire payloads.
///
/// Unknown `configOptions` types (anything other than `"select"`, `"boolean"`) MUST carry a
/// `"currentValue"` field (present, not omitted).
pub(crate) fn validate_config_option_entry(entry: &Value) -> Result<(), &'static str> {
    let Some(obj) = entry.as_object() else {
        return Err("config option entry must be an object");
    };
    let kind = obj.get("type").and_then(Value::as_str);
    if matches!(kind, Some("select" | "boolean") | None) {
        return Ok(());
    }
    if obj.contains_key("currentValue") {
        Ok(())
    } else {
        Err("unknown configOptions type requires `currentValue`")
    }
}

/// Retain only valid `configOptions` entries, dropping unknown types missing `currentValue`.
pub(crate) fn filter_valid_config_options(options: &[Value]) -> Vec<Value> {
    options
        .iter()
        .filter(|entry| validate_config_option_entry(entry).is_ok())
        .cloned()
        .collect()
}

/// Retain only valid MCP server entries, dropping unknown transports missing `name`.
pub(crate) fn filter_valid_mcp_servers(servers: &[Value]) -> Vec<Value> {
    servers
        .iter()
        .filter(|entry| validate_mcp_server_entry(entry).is_ok())
        .cloned()
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rejects_unsafe_numeric_ids_and_preserves_number_vs_string_distinction() {
        assert_eq!(
            check_inbound_v2_request_id(
                r#"{"jsonrpc":"2.0","id":9007199254740991,"method":"ping"}"#
            ),
            RequestIdCheck::Valid
        );
        assert_eq!(
            check_inbound_v2_request_id(
                r#"{"jsonrpc":"2.0","id":-9007199254740991,"method":"ping"}"#
            ),
            RequestIdCheck::Valid
        );
        assert_eq!(
            check_inbound_v2_request_id(
                r#"{"jsonrpc":"2.0","id":9007199254740992,"method":"ping"}"#
            ),
            RequestIdCheck::UnsafeNumericId
        );
        assert_eq!(
            check_inbound_v2_request_id(
                r#"{"jsonrpc":"2.0","id":-9007199254740992,"method":"ping"}"#
            ),
            RequestIdCheck::UnsafeNumericId
        );
        assert_eq!(
            check_inbound_v2_request_id(r#"{"jsonrpc":"2.0","id":1.5,"method":"ping"}"#),
            RequestIdCheck::UnsafeNumericId
        );
        assert_eq!(
            check_inbound_v2_request_id(
                r#"{"jsonrpc":"2.0","id":"9007199254740992","method":"ping"}"#
            ),
            RequestIdCheck::Valid
        );
        let num = TypedJsonRpcId::from_value(&json!(1), true).unwrap();
        let text = TypedJsonRpcId::from_value(&json!("1"), true).unwrap();
        assert_ne!(num, text);
        assert!(TypedJsonRpcId::from_value(&json!(9_007_199_254_740_992_i64), true).is_none());

        let err: Value = serde_json::from_str(&invalid_request_id_error_line()).unwrap();
        assert_eq!(err["id"], Value::Null);
        assert_eq!(err["error"]["code"], -32600);
    }

    #[test]
    fn unknown_mcp_transport_requires_name_and_unknown_config_option_requires_current_value() {
        assert!(validate_mcp_server_entry(&json!({"type": "_custom", "name": "x"})).is_ok());
        assert!(validate_mcp_server_entry(&json!({"type": "_custom"})).is_err());
        assert!(validate_mcp_server_entry(&json!({"type": "_custom", "name": "  "})).is_err());
        assert!(validate_mcp_server_entry(&json!({"type": "stdio", "command": "x"})).is_ok());

        assert!(
            validate_config_option_entry(&json!({"id": "v", "type": "_slider", "currentValue": 3}))
                .is_ok()
        );
        assert!(validate_config_option_entry(&json!({"id": "v", "type": "_slider"})).is_err());
        assert!(
            validate_config_option_entry(&json!({"id": "m", "type": "select", "options": []}))
                .is_ok()
        );
    }

    #[test]
    fn unknown_config_options_and_mcp_servers_filtered_in_setup_and_updates() {
        let setup = crate::wire::SessionSetup::from_value(
            &json!({
                "sessionId": "s1",
                "configOptions": [
                    {"id": "good", "type": "_slider", "currentValue": 5},
                    {"id": "missing_val", "type": "_slider"},
                    {"id": "model", "type": "select", "category": "model", "currentValue": "m1", "options": [{"value": "m1", "name": "M1"}]}
                ],
                "mcpServers": [
                    {"type": "_custom", "name": "valid-custom"},
                    {"type": "_custom"},
                    {"type": "_custom", "name": "   "},
                    {"type": "stdio", "name": "local", "command": "npx"}
                ]
            }),
            None,
        )
        .expect("setup");
        let ids: Vec<&str> = setup
            .config_options
            .iter()
            .filter_map(crate::wire::config_option_id)
            .collect();
        assert_eq!(ids, vec!["good", "model"]);
        let mcp_names: Vec<&str> = setup
            .mcp_servers
            .iter()
            .filter_map(|s| s.get("name").and_then(Value::as_str))
            .collect();
        assert_eq!(mcp_names, vec!["valid-custom", "local"]);

        let (shared, _events) = super::super::test_support::test_shared();
        shared.on_notification(
            "session/update",
            json!({"sessionId": "sess-1", "update": {"sessionUpdate": "config_option_update", "configOptions": [{"id": "bad", "type": "_custom"}, {"id": "ok", "type": "_custom", "currentValue": "x"}]}}),
        );
        let kept: Vec<String> = shared
            .state()
            .config_options
            .iter()
            .filter_map(|o| crate::wire::config_option_id(o).map(str::to_owned))
            .collect();
        assert_eq!(kept, vec!["ok"]);
    }
}
