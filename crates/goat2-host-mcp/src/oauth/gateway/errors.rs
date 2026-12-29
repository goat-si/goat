//! Gateway refusal responses, JSON-RPC `-32001` sign-in errors, and `Cache-Control: no-store`
//! helpers.

use axum::http::{HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use serde_json::{Value, json};

use super::super::McpOAuthBroker;
use super::super::challenge::{McpOAuthChallenge, McpOAuthReauthAction};
use super::super::refusal_text::{self, server_label};

/// JSON-RPC error code the gateway answers with when the server needs a new sign-in.
pub const GATEWAY_SIGN_IN_ERROR: i64 = -32001;

/// Largest message of a sign-in error, which leaves room for the action beside it.
const MAX_SIGN_IN_MESSAGE_BYTES: usize = 256;
/// Largest request id that counts for the size of the answer. A longer one is the caller's own and goes back as it came.
const MAX_COUNTED_ID_BYTES: usize = 64;

/// The fields a sign-in error can do without, the most dispensable first. Settings reads the whole challenge from the
/// broker, and the hint follows from the error code.
const OPTIONAL_CHALLENGE_FIELDS: [&str; 5] = [
    "errorDescription",
    "realm",
    "resourceMetadata",
    "scopes",
    "error",
];
const OPTIONAL_ACTION_FIELDS: [&str; 3] = ["resourceMetadata", "requiredScopes", "error"];

/// Marks an answer that asks for a sign-in, so the thread shows the card for it.
#[derive(Clone)]
pub(super) struct AsksSignIn {
    pub(super) account_id: Option<String>,
    pub(super) missing_scope: bool,
}

/// Builds a JSON HTTP response with `Cache-Control: no-store`.
pub(super) fn no_store_json(status: StatusCode, body: Value) -> Response {
    let mut resp = (status, axum::Json(body)).into_response();
    resp.headers_mut()
        .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    resp
}

pub(in crate::oauth) fn refusal(
    status: StatusCode,
    error: &'static str,
    message: String,
) -> Response {
    no_store_json(
        status,
        refusal_text::with_message(json!({"error": error}), &message),
    )
}

pub(super) fn sign_in_message(server: &str) -> String {
    let server = server_label(server);
    format!(
        "The MCP server '{server}' needs you to sign in again: open GOAT Settings > Skills & MCP and choose Sign in for '{server}'."
    )
}

/// A JSON-RPC error for the request's id (or every id in a batch) when present, else 401.
pub(super) fn sign_in_required_with_challenge(
    server: &str,
    account_id: Option<&str>,
    body: &[u8],
    reason: &'static str,
    message: String,
    challenge: Option<&McpOAuthChallenge>,
) -> Response {
    let shown = server_label(server);
    let server = &*shown;
    let action = challenge
        .map(|c| c.reauth_action(server, account_id))
        .unwrap_or_else(|| McpOAuthReauthAction::sign_in(server, account_id));
    let mut resp =
        gateway_auth_error_response(server, body, reason, message, Some(action), challenge);
    resp.extensions_mut().insert(AsksSignIn {
        account_id: account_id.map(str::to_owned),
        missing_scope: challenge.is_some_and(|c| c.is_insufficient_scope()),
    });
    resp
}

/// `body` within the size limit, with the sign-in fields at `data` and the message in `message_in`.
fn bounded_sign_in_error(body: Value, message_in: &str, data: &str) -> Value {
    let (challenge, action) = (format!("{data}/challenge"), format!("{data}/action"));
    let mut optional: Vec<(&str, &str)> = OPTIONAL_CHALLENGE_FIELDS
        .iter()
        .map(|key| (challenge.as_str(), *key))
        .collect();
    optional.push((data, "hint"));
    optional.extend(OPTIONAL_ACTION_FIELDS.map(|key| (action.as_str(), key)));
    optional.push((data, "challenge"));
    refusal_text::within_limit(body, message_in, &optional)
}

fn gateway_auth_error_response(
    server: &str,
    body: &[u8],
    reason: &'static str,
    message: String,
    action: Option<McpOAuthReauthAction>,
    challenge: Option<&McpOAuthChallenge>,
) -> Response {
    let server = &*server_label(server);
    let message = refusal_text::plain(&message, MAX_SIGN_IN_MESSAGE_BYTES);
    let hint = goat2_host_ports::connectors::health::ConnectorHintEngine::classify_error_message(
        server,
        Some(GATEWAY_SIGN_IN_ERROR),
        &message,
    );
    let mut data = json!({
        "reason": reason,
        "server": server,
        "hint": hint,
    });
    if let Some(obj) = data.as_object_mut() {
        if let Some(ref action) = action {
            obj.insert("action".into(), json!(action));
        }
        if let Some(challenge) = challenge {
            obj.insert("challenge".into(), json!(challenge));
        }
    }
    let make_err = |id: Value| {
        let counted = id.to_string().len() <= MAX_COUNTED_ID_BYTES;
        let mut answer = bounded_sign_in_error(
            json!({
                "jsonrpc": "2.0",
                "id": if counted { id.clone() } else { Value::Null },
                "error": {
                    "code": GATEWAY_SIGN_IN_ERROR,
                    "message": message,
                    "data": data,
                }
            }),
            "/error",
            "/error/data",
        );
        answer["id"] = id;
        answer
    };
    if let Ok(parsed) = serde_json::from_slice::<Value>(body) {
        if let Some(arr) = parsed.as_array() {
            let responses: Vec<Value> = arr
                .iter()
                .filter_map(|item| item.get("id").filter(|id| !id.is_null()).cloned())
                .map(make_err)
                .collect();
            if !responses.is_empty() {
                return no_store_json(StatusCode::OK, Value::Array(responses));
            }
        } else if let Some(id) = parsed.get("id").filter(|id| !id.is_null()).cloned() {
            return no_store_json(StatusCode::OK, make_err(id));
        }
    }
    let mut body_json = json!({
        "error": reason,
        "message": message,
    });
    if let Some(obj) = body_json.as_object_mut() {
        if let Some(action) = action {
            obj.insert("action".into(), json!(action));
        }
        if let Some(challenge) = challenge {
            obj.insert("challenge".into(), json!(challenge));
        }
    }
    let body_json = bounded_sign_in_error(body_json, "", "");
    no_store_json(StatusCode::UNAUTHORIZED, body_json)
}

pub(super) fn sign_in_required_with_reason(
    server: &str,
    body: &[u8],
    reason: &'static str,
    message: String,
) -> Response {
    gateway_auth_error_response(server, body, reason, message, None, None)
}

/// What to do comes before the scopes, because a long list of them is cut.
pub(super) fn insufficient_scope_message(server: &str, scopes: &[String]) -> String {
    let server = server_label(server);
    let todo = format!(
        "The MCP server '{server}' needs more OAuth permissions for this tool. Sign in again for '{server}' in GOAT Settings > Skills & MCP, then retry."
    );
    if scopes.is_empty() {
        todo
    } else {
        format!("{todo} Scopes: {}", scopes.join(" "))
    }
}

pub(super) fn sign_in_required(server: &str, account_id: Option<&str>, body: &[u8]) -> Response {
    sign_in_required_with_challenge(
        server,
        account_id,
        body,
        "mcp_oauth_sign_in_required",
        sign_in_message(server),
        None,
    )
}

/// Records an `insufficient_scope` challenge on `broker`, notifies listeners, and returns the
/// step-up sign-in response.
pub(super) fn record_and_insufficient_scope(
    broker: &McpOAuthBroker,
    server: &str,
    account_id: Option<&str>,
    upstream_url: &str,
    body: &[u8],
    challenge: &McpOAuthChallenge,
) -> Response {
    broker.record_challenge(server, account_id, upstream_url, challenge.clone());
    broker.note_change();
    sign_in_required_with_challenge(
        server,
        account_id,
        body,
        "mcp_oauth_insufficient_scope",
        insufficient_scope_message(server, &challenge.scopes),
        Some(challenge),
    )
}

pub(in crate::oauth) fn access_not_recorded(server: &str, error: &str) -> Response {
    tracing::warn!(%server, %error, "a connector request was refused: its access entry failed");
    refusal(
        StatusCode::SERVICE_UNAVAILABLE,
        "connector_access_not_recorded",
        "GOAT could not record this connector request, so it was not sent. Try again.".into(),
    )
}

/// The sign-in could not be renewed for now. It is kept, so this asks to try again and not to sign in.
pub(super) fn refresh_unavailable(server: &str) -> Response {
    refusal(
        StatusCode::SERVICE_UNAVAILABLE,
        "mcp_oauth_refresh_unavailable",
        format!(
            "The access to the MCP server '{}' could not be renewed right now. Try again in a moment.",
            server_label(server)
        ),
    )
}
