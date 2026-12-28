//! Phone HTTP route and `PenHttpMedia` request contract validators (`P0-13`, `P0-26`).

use super::{
    ContractValidationResult, MAX_PEN_DIRECT_ENDPOINTS, MAX_PEN_HTTP_REQUEST_JSON_BYTES,
    MAX_PEN_HTTP_TIMEOUT_MS, MAX_PEN_RELAYS, MAX_PEN_REQUEST_ID_LEN, RESERVED_ENVELOPE_KEYS, fail,
    is_single_non_empty_line, is_valid_owner_name, is_valid_pen_service, non_null, ok, opt_str,
};
use crate::indexes::decode_uri_component;
use crate::routing::{
    HostEnvironmentId, PenNodeId, is_valid_host_environment_id, is_valid_pen_node_id,
    route_supports_machine_proxy,
};
use serde_json::Value;

/// Validate a phone HTTP `(method, path)` against the exact routes mounted on
/// `phone_router_with_services_and_mode` (+ Pen pairing service routes) (`P0-13`, `P0-26`).
pub fn validate_phone_http_route(method: &str, path: &str) -> ContractValidationResult {
    let verb = method.trim().to_ascii_uppercase();
    if !matches!(
        verb.as_str(),
        "GET" | "POST" | "PUT" | "PATCH" | "DELETE" | "HEAD" | "OPTIONS"
    ) {
        return fail("invalid_method", "unsupported HTTP method");
    }
    if !path.starts_with('/')
        || path.contains("://")
        || path.chars().any(char::is_control)
        || path.contains("..")
    {
        return fail("invalid_path", "HTTP path is malformed");
    }

    let (path_only, query_opt) = match path.split_once('?') {
        Some((p, q)) => (p, Some(q.split('#').next().unwrap_or(q))),
        None => (path.split('#').next().unwrap_or(path), None),
    };
    if let Some(query) = query_opt {
        let mut machine_count = 0usize;
        for pair in query.split('&') {
            if let Some(("machine", v)) = pair.split_once('=') {
                machine_count += 1;
                if machine_count > 1 {
                    return fail(
                        "duplicate_machine_query",
                        "duplicate ?machine= query parameter is rejected",
                    );
                }
                let Some(mid) = decode_uri_component(v) else {
                    return fail(
                        "invalid_machine_query",
                        "malformed percent encoding in ?machine=",
                    );
                };
                if is_valid_pen_node_id(&mid) {
                    return fail(
                        "conflated_pen_node_id",
                        "?machine= must be host environmentId, never Pen nodeId",
                    );
                }
                if !is_valid_host_environment_id(&mid) {
                    return fail(
                        "invalid_machine_query",
                        "?machine= is not a valid host environmentId",
                    );
                }
                if !route_supports_machine_proxy(path_only) {
                    return fail(
                        "route_not_proxyable",
                        format!(
                            "'{path_only}' does not support ?machine= proxying on phone_router"
                        ),
                    );
                }
            }
        }
    }

    let segs: Vec<&str> = path_only.split('/').filter(|s| !s.is_empty()).collect();
    let matched: Option<&[&str]> = match (verb.as_str(), segs.as_slice()) {
        ("GET", ["ws"])
        | ("POST", ["api", "pen", "pair"])
        | ("GET", ["api", "pen", "pair", "result"]) => Some(&[]),
        ("GET", ["ws", "speech", _])
        | ("GET", ["ws", "speech", "live", _])
        | ("GET", ["ws", "speech", "live", "v2", _])
        | ("POST", ["api", "voice", "prewarm" | "transcribe"])
        | ("GET", ["api", "speech", "live", "capabilities"])
        | ("POST", ["api", "speech", "live", "sessions"])
        | ("POST", ["api", "speech", "live", "sessions", _, "barge-in" | "stop"])
        | ("GET", ["api", "speech", "live", "v2", "capabilities"])
        | ("POST", ["api", "speech", "live", "v2", "sessions"]) => Some(&["orchestration:operate"]),
        ("GET" | "HEAD" | "OPTIONS", ["api", "assets", _, _])
        | ("PUT" | "POST" | "OPTIONS", ["api", "attachments", "upload", _])
        | ("GET" | "HEAD", ["api", "artifacts", "render", _, _])
        | ("POST" | "OPTIONS", ["api", "artifacts", "storage", _]) => Some(&[]),
        ("GET", ["api", "bots", "avatars", _])
        | ("POST", ["api", "bots", "avatars"])
        | ("POST", ["api", "bots", "avatars", "from-media"])
        | ("GET", ["api", "media-gen", "capabilities" | "library"])
        | ("GET", ["api", "media-gen", "file", _])
        | ("PATCH", ["api", "media-gen", "providers", _])
        | ("PUT" | "DELETE", ["api", "media-gen", "providers", _, "key"])
        | ("POST", ["api", "media-gen", "providers", _, "key", "delete"])
        | (
            "POST",
            [
                "api",
                "media-gen",
                "generate-image" | "edit-image" | "generate-video" | "save-output" | "inputs",
            ],
        )
        | ("PATCH" | "DELETE", ["api", "media-gen", "library", _])
        | ("POST", ["api", "media-gen", "library", _, "delete"]) => {
            Some(&["orchestration:operate"])
        }
        // The host's phone_device_preview.rs. Every other device route is for the desktop only.
        ("GET", ["ws", "device-stream"])
        | ("GET", ["api", "device", "state"])
        | (
            "POST",
            [
                "api",
                "device",
                "list" | "action" | "input" | "close" | "shutdown",
            ],
        )
        | ("GET", ["api", "device", "physical-ios", "devices"])
        | ("GET", ["api", "device", "physical-ios", _, "screenshot"])
        | ("POST", ["api", "device", "physical-ios", _, "act"])
        | (
            "GET",
            [
                "api",
                "device-hub",
                "vendor",
                "serve-sim" | "serve-emu",
                "api",
                "screenshot",
            ],
        )
        | ("GET", ["api", "device-hub", "vendor", "serve-emu", "ws"]) => {
            Some(&["orchestration:operate"])
        }
        ("GET", ["api", "account", "status" | "room-key" | "web-sessions"])
        | ("POST", ["api", "account", "logout" | "unbind" | "delete"])
        | ("POST", ["api", "account", "phone", "bind-sign-key"])
        | ("POST", ["api", "account", "qr", "mesh-join", "inspect" | "approve"])
        | ("POST", ["api", "account", "devices", "revoke"])
        | ("POST", ["api", "account", "web-sessions", "revoke"])
        | ("GET", ["api", "connectors", "snapshot" | "bots"])
        | (
            "POST",
            [
                "api",
                "connectors",
                "bot-scope"
                | "update"
                | "tool-tiers"
                | "default-write-tier"
                | "vault-secret"
                | "google-disconnect-preview"
                | "google-disconnect-purge",
            ],
        )
        | ("POST", ["api", "connectors", "standing-grants", "revoke"])
        | ("POST", ["api", "connectors", "approvals", "approve"])
        | ("POST", ["api", "connectors", "bot-readonly-allows", "revoke"])
        | (
            "POST",
            [
                "api",
                "connectors",
                "google-ai-transfer",
                "consent" | "paid-gemini-key",
            ],
        )
        | ("GET", ["api", "connectors", "google-workspace-marks"])
        | ("POST", ["api", "connectors", "google-workspace-marks", "review"])
        | (
            "POST",
            [
                "api",
                "connectors",
                "oauth",
                "login" | "complete" | "revoke",
            ],
        ) => Some(&["settings:write", "orchestration:operate"]),
        _ => None,
    };

    match matched {
        Some(scopes) => ok(scopes),
        None => fail(
            "route_not_mounted",
            format!("{verb} '{path_only}' is not mounted on phone_router"),
        ),
    }
}

/// Validate a `PenHttpMedia` FFI request JSON (`requests.rs` rules + `P0-13` / `P0-14` / `P0-26`).
pub fn validate_pen_http_request(request_json: &str) -> ContractValidationResult {
    if request_json.len() > MAX_PEN_HTTP_REQUEST_JSON_BYTES {
        return fail(
            "request_too_large",
            format!("request exceeds {MAX_PEN_HTTP_REQUEST_JSON_BYTES} bytes"),
        );
    }
    let parsed: Value = match serde_json::from_str(request_json) {
        Ok(v) => v,
        Err(e) => {
            return fail(
                "invalid_json",
                format!("malformed Pen HTTP request JSON: {e}"),
            );
        }
    };
    let Some(obj) = parsed.as_object() else {
        return fail("invalid_request", "Pen HTTP request must be a JSON object");
    };
    for key in RESERVED_ENVELOPE_KEYS {
        if obj.contains_key(*key) {
            return fail(
                "reserved_envelope_key",
                format!("Pen HTTP request must not contain '{key}'"),
            );
        }
    }
    if !opt_str(obj, "requestId").is_some_and(|id| {
        !id.is_empty() && id.len() <= MAX_PEN_REQUEST_ID_LEN && !id.chars().any(char::is_control)
    }) {
        return fail(
            "invalid_request_id",
            "requestId must be 1..=128 printable characters",
        );
    }
    match opt_str(obj, "nodeId") {
        Some(nid) if PenNodeId::parse(nid).is_ok() => {}
        Some(nid) if HostEnvironmentId::parse(nid).is_ok() => {
            return fail(
                "conflated_host_env_id",
                "Pen HTTP nodeId must be 26-char base32 Pen nodeId, not host environmentId",
            );
        }
        _ => {
            return fail(
                "invalid_pen_node_id",
                "nodeId must be a valid 26-char lowercase base32 Pen nodeId",
            );
        }
    }
    if !opt_str(obj, "service").is_some_and(is_valid_pen_service) {
        return fail("invalid_service", "invalid Pen service name");
    }
    if !obj
        .get("timeoutMs")
        .and_then(Value::as_u64)
        .is_some_and(|ms| (1..=MAX_PEN_HTTP_TIMEOUT_MS).contains(&ms))
    {
        return fail(
            "invalid_timeout_ms",
            format!("timeoutMs must be 1..={MAX_PEN_HTTP_TIMEOUT_MS}"),
        );
    }
    let check_lines = |key: &str, max: usize, code_max: &str, code_bad: &str| match obj.get(key) {
        None => Ok(0usize),
        Some(Value::Array(arr)) => {
            if arr.len() > max {
                return Err(fail(
                    code_max,
                    format!("at most {max} {key} entries allowed"),
                ));
            }
            if !arr
                .iter()
                .all(|item| item.as_str().is_some_and(is_single_non_empty_line))
            {
                return Err(fail(
                    code_bad,
                    format!("each {key} entry must be one non-empty line"),
                ));
            }
            Ok(arr.len())
        }
        Some(_) => Err(fail(code_bad, format!("{key} must be an array"))),
    };
    let relay_count =
        match check_lines("relays", MAX_PEN_RELAYS, "too_many_relays", "invalid_relay") {
            Ok(n) => n,
            Err(e) => return e,
        };
    let direct_count = match check_lines(
        "direct",
        MAX_PEN_DIRECT_ENDPOINTS,
        "too_many_direct",
        "invalid_direct",
    ) {
        Ok(n) => n,
        Err(e) => return e,
    };
    if relay_count == 0 && direct_count == 0 {
        return fail(
            "missing_dial_endpoints",
            "at least one relay or direct address is required",
        );
    }
    match (obj.get("owner"), obj.get("ownerGen")) {
        (None, None) | (Some(Value::Null), Some(Value::Null)) => {}
        (Some(Value::String(o)), Some(g))
            if is_valid_owner_name(o) && g.as_u64().is_some_and(|n| n >= 1) => {}
        _ => {
            return fail(
                "invalid_owner_fence",
                "owner (1..=128 printable ASCII, no spaces) and ownerGen (>= 1) must be provided together",
            );
        }
    }
    if non_null(obj, "sinkPath")
        && (non_null(obj, "bodyText") || non_null(obj, "bodyBase64") || non_null(obj, "sourcePath"))
    {
        return fail(
            "fetch_drops_body",
            "fetchToSink (sinkPath) drops POST bodyText/bodyBase64/sourcePath",
        );
    }
    if let Some(path) = opt_str(obj, "path") {
        let route_check = validate_phone_http_route(opt_str(obj, "method").unwrap_or("GET"), path);
        if !route_check.valid {
            return route_check;
        }
    }
    ok(&[])
}
