//! Google Workspace data at the gateway: may the running model receive it, asked before the call
//! leaves, before a retry and before each part of the answer goes back. Also turns Google's quota
//! errors into a plain message.

use std::collections::BTreeSet;
use std::sync::Arc;

use axum::body::{Body, Bytes};
use axum::http::{HeaderMap, HeaderName, HeaderValue, Method, StatusCode, header};
use axum::response::{IntoResponse, Response};
use goat2_host_ports::connectors::google_ai_transfer::workspace_connectors_of;
use goat2_host_ports::connectors::scope::strip_blocked_tools_from_body;
use serde_json::{Value, json};

use super::McpOAuthBroker;
use super::gateway::{
    FORWARD_RESPONSE_HEADERS, GatewayGrant, MAX_GATEWAY_RESPONSE_BYTES, read_bounded_bytes, refusal,
};

/// JSON-RPC error code of a transfer or quota refusal inside an answer.
const TRANSFER_ERROR: i64 = -32002;
const QUOTA_REASON: &str = "google_quota_exceeded";

/// Why Google Workspace data may not go to a thread's running model now.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TransferDenial {
    pub status: StatusCode,
    pub code: &'static str,
    pub message: String,
    pub reason: Option<String>,
}

impl TransferDenial {
    /// The host could not check, so nothing is sent.
    pub fn unavailable() -> Self {
        Self {
            status: StatusCode::SERVICE_UNAVAILABLE,
            code: goat2_contracts::GOOGLE_AI_TRANSFER_UNAVAILABLE,
            message: "GOAT could not check whether Google Workspace data may go to this AI account. Send a new message to try again.".into(),
            reason: None,
        }
    }

    fn response(&self) -> Response {
        let mut body = json!({"error": self.code, "message": self.message});
        if let Some(reason) = &self.reason {
            body["reason"] = json!(reason);
        }
        let mut resp = (self.status, axum::Json(body)).into_response();
        resp.headers_mut()
            .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
        resp
    }
}

/// One gateway request to a server that stands for Google Workspace connectors.
#[derive(Clone)]
pub(super) struct WorkspaceCall {
    broker: Arc<McpOAuthBroker>,
    thread_id: String,
    server: String,
    connectors: BTreeSet<String>,
    /// Ids of the requests an answer is due for.
    ids: Vec<Value>,
    is_batch: bool,
}

impl WorkspaceCall {
    /// None when the server is no Google Workspace server or the request can carry no data. The
    /// error is the answer for a request the gateway does not take.
    #[allow(clippy::result_large_err)] // -- the error is the HTTP answer, as elsewhere in the gateway
    pub(super) fn of(
        broker: &Arc<McpOAuthBroker>,
        grant: &GatewayGrant,
        preset: Option<&str>,
        method: &Method,
        payload: Option<&Value>,
    ) -> Result<Option<Self>, Response> {
        let connectors: BTreeSet<String> =
            workspace_connectors_of(&grant.server, preset, Some(&grant.upstream_url))
                .into_iter()
                .map(str::to_owned)
                .collect();
        if connectors.is_empty() {
            return Ok(None);
        }
        // The optional side stream can replay earlier answers. Clients carry on without it, and
        // checking it instead would mark every chat that only has the server configured.
        if method == Method::GET {
            return Err(StatusCode::METHOD_NOT_ALLOWED.into_response());
        }
        let Some(payload) = payload else {
            return Ok(None);
        };
        let items: Vec<&Value> = match payload {
            Value::Array(items) => items.iter().collect(),
            item => vec![item],
        };
        if items.iter().all(|item| carries_no_data(item)) {
            return Ok(None);
        }
        Ok(Some(Self {
            broker: broker.clone(),
            thread_id: grant.thread_id.clone(),
            server: grant.server.clone(),
            connectors,
            ids: items
                .iter()
                .filter(|item| item.get("method").is_some())
                .filter_map(|item| item.get("id").filter(|id| !id.is_null()).cloned())
                .collect(),
            is_batch: payload.is_array(),
        }))
    }

    fn ask(&self, record: bool) -> Result<(), TransferDenial> {
        self.broker
            .workspace_transfer(&self.thread_id, &self.connectors, record)
    }

    /// Checks without writing anything.
    #[allow(clippy::result_large_err)] // -- the error is the HTTP answer, as elsewhere in the gateway
    pub(super) fn check(&self) -> Result<(), Response> {
        self.ask(false).map_err(|denial| denial.response())
    }

    /// Checks and durably marks the thread. Called right before the request leaves.
    #[allow(clippy::result_large_err)] // -- the error is the HTTP answer, as elsewhere in the gateway
    pub(super) fn admit(&self) -> Result<(), Response> {
        self.ask(true).map_err(|denial| denial.response())
    }

    /// The upstream answer, checked again before any of it is handed on. Tools in `blocked` are
    /// taken out of a tool list in it.
    pub(super) async fn answer(self, resp: reqwest::Response, blocked: Vec<String>) -> Response {
        let status =
            StatusCode::from_u16(resp.status().as_u16()).unwrap_or(StatusCode::BAD_GATEWAY);
        let status = if status.is_redirection() {
            StatusCode::BAD_GATEWAY
        } else {
            status
        };
        let mut headers = HeaderMap::new();
        for name in FORWARD_RESPONSE_HEADERS {
            if let Some(value) = resp.headers().get(name) {
                headers.insert(HeaderName::from_static(name), value.clone());
            }
        }
        let event_stream = headers
            .get(header::CONTENT_TYPE)
            .and_then(|v| v.to_str().ok())
            .is_some_and(|v| v.starts_with("text/event-stream"));
        if event_stream && status.is_success() {
            let mut out = Response::new(self.events(resp, blocked));
            *out.status_mut() = status;
            *out.headers_mut() = headers;
            return out;
        }
        let Ok(bytes) = read_bounded_bytes(resp, MAX_GATEWAY_RESPONSE_BYTES).await else {
            return refusal(
                StatusCode::BAD_GATEWAY,
                "mcp_gateway_upstream_unreachable",
                format!(
                    "The answer of MCP server '{}' could not be read.",
                    self.server
                ),
            );
        };
        if let Err(denied) = self.check() {
            return denied;
        }
        let text = String::from_utf8_lossy(&bytes);
        if status == StatusCode::TOO_MANY_REQUESTS {
            let message = self.quota_message(&text);
            if self.ids.is_empty() {
                return refusal(status, QUOTA_REASON, message);
            }
            let mut out = axum::Json(self.error_body(QUOTA_REASON, &message, None)).into_response();
            out.headers_mut()
                .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
            return out;
        }
        let mut out = Response::new(Body::from(redact(&self.rewrite(&text, &blocked))));
        *out.status_mut() = status;
        *out.headers_mut() = headers;
        out
    }

    /// A streamed answer, one whole event at a time. It ends when the data may no longer go out.
    fn events(self, resp: reqwest::Response, blocked: Vec<String>) -> Body {
        let state = (Some(resp), Vec::<u8>::new(), 0usize, self, blocked);
        Body::from_stream(futures_util::stream::unfold(
            state,
            |(mut resp, mut held, mut total, call, blocked)| async move {
                loop {
                    let event = match event_end(&held) {
                        Some(end) => held.drain(..end).collect::<Vec<u8>>(),
                        None => match resp.as_mut()?.chunk().await {
                            Ok(Some(chunk)) => {
                                total = total.saturating_add(chunk.len());
                                if total > MAX_GATEWAY_RESPONSE_BYTES {
                                    let error = std::io::Error::other(
                                        "upstream response exceeded 16 MiB cap",
                                    );
                                    return Some((
                                        Err(error),
                                        (None, Vec::new(), total, call, blocked),
                                    ));
                                }
                                held.extend_from_slice(&chunk);
                                continue;
                            }
                            // An event without its closing blank line is incomplete: clients drop it.
                            Ok(None) => return None,
                            Err(_) => {
                                let error = std::io::Error::other("upstream stream ended");
                                return Some((
                                    Err(error),
                                    (None, Vec::new(), total, call, blocked),
                                ));
                            }
                        },
                    };
                    if let Err(denial) = call.ask(false) {
                        let body =
                            call.error_body(denial.code, &denial.message, denial.reason.as_deref());
                        let last = Bytes::from(format!("event: message\ndata: {body}\n\n"));
                        return Some((Ok(last), (None, Vec::new(), total, call, blocked)));
                    }
                    let text = String::from_utf8_lossy(&event);
                    let out = Bytes::from(redact(&call.rewrite_event(&text, &blocked)));
                    return Some((Ok(out), (resp, held, total, call, blocked)));
                }
            },
        ))
    }

    fn rewrite_event(&self, event: &str, blocked: &[String]) -> String {
        let data: Vec<&str> = event
            .lines()
            .filter_map(|line| line.strip_prefix("data:"))
            .map(|line| line.strip_prefix(' ').unwrap_or(line))
            .collect();
        let data = data.join("\n");
        let changed = self.rewrite(&data, blocked);
        if changed == data {
            return event.to_owned();
        }
        let mut out: String = event
            .lines()
            .filter(|line| !line.is_empty() && !line.starts_with("data:"))
            .flat_map(|line| [line, "\n"])
            .collect();
        for line in changed.lines() {
            out.push_str("data: ");
            out.push_str(line);
            out.push('\n');
        }
        out.push('\n');
        out
    }

    /// The JSON-RPC text with quota errors in plain words and blocked tools removed.
    fn rewrite(&self, text: &str, blocked: &[String]) -> String {
        let mut text = text.to_owned();
        if let Ok(mut body) = serde_json::from_str::<Value>(&text) {
            let items: Vec<&mut Value> = match &mut body {
                Value::Array(items) => items.iter_mut().collect(),
                item => vec![item],
            };
            let mut changed = false;
            for item in items {
                if let Some(error) = quota_error_of(item) {
                    let message = self.quota_message(&error);
                    let id = item.get("id").cloned().unwrap_or(Value::Null);
                    *item = self.error_item(id, QUOTA_REASON, &message, None);
                    changed = true;
                }
            }
            if changed {
                text = body.to_string();
            }
        }
        if blocked.is_empty() {
            text
        } else {
            strip_blocked_tools_from_body(&text, blocked)
        }
    }

    /// Says "today" only when Google named a daily limit.
    fn quota_message(&self, upstream: &str) -> String {
        let app = match self.connectors.iter().next().map(String::as_str) {
            _ if self.connectors.len() != 1 => "Workspace",
            Some("gmail") => "Gmail",
            Some("google-calendar") => "Calendar",
            Some("google-drive") => "Drive",
            Some("google-docs") => "Docs",
            Some("google-sheets") => "Sheets",
            Some("google-slides") => "Slides",
            _ => "Workspace",
        };
        let flat = upstream.to_ascii_lowercase().replace([' ', '_', '-'], "");
        if flat.contains("perday") || flat.contains("daily") {
            format!(
                "Today's Google {app} request limit was reached. Please try again later or tomorrow."
            )
        } else {
            format!("The Google {app} request limit was reached. Please try again later.")
        }
    }

    fn error_item(&self, id: Value, code: &str, message: &str, reason: Option<&str>) -> Value {
        let mut data = json!({"reason": code, "server": self.server});
        if let Some(reason) = reason {
            data["policyReason"] = json!(reason);
        }
        json!({
            "jsonrpc": "2.0",
            "id": id,
            "error": {"code": TRANSFER_ERROR, "message": message, "data": data},
        })
    }

    fn error_body(&self, code: &str, message: &str, reason: Option<&str>) -> Value {
        let mut items: Vec<Value> = self
            .ids
            .iter()
            .map(|id| self.error_item(id.clone(), code, message, reason))
            .collect();
        if self.is_batch || items.is_empty() {
            Value::Array(items)
        } else {
            items.remove(0)
        }
    }
}

/// Setup messages and the tool list say nothing about the person's files or mail.
fn carries_no_data(item: &Value) -> bool {
    matches!(
        item.get("method").and_then(Value::as_str),
        Some(
            "initialize"
                | "ping"
                | "tools/list"
                | "prompts/list"
                | "logging/setLevel"
                | "notifications/initialized"
                | "notifications/cancelled"
        )
    )
}

/// The text of an error that says a Google quota ran out.
fn quota_error_of(item: &Value) -> Option<String> {
    let error = item.get("error").or_else(|| {
        item.get("result")
            .filter(|result| result.get("isError") == Some(&Value::Bool(true)))
    })?;
    let text = error.to_string();
    let named = [
        "RESOURCE_EXHAUSTED",
        "rateLimitExceeded",
        "userRateLimitExceeded",
        "dailyLimitExceeded",
        "quotaExceeded",
    ]
    .iter()
    .any(|name| text.contains(name));
    let coded = [
        error.get("code"),
        error.pointer("/data/code"),
        error.pointer("/data/status"),
    ]
    .into_iter()
    .flatten()
    .any(|code| code.as_i64() == Some(429));
    (named || coded).then_some(text)
}

/// Where the first whole event ends, blank line included.
fn event_end(held: &[u8]) -> Option<usize> {
    let after = |blank: &[u8]| {
        held.windows(blank.len())
            .position(|window| window == blank)
            .map(|at| at + blank.len())
    };
    [after(b"\n\n"), after(b"\r\n\r\n")]
        .into_iter()
        .flatten()
        .min()
}

fn redact(text: &str) -> String {
    let mut redactor = goat2_secret_redaction::StreamingRedactor::new(64);
    let mut out = redactor.push(text);
    out.push_str(&redactor.finish());
    out
}

impl From<goat2_host_ports::core::google_ai_transfer::TransferRefusal> for TransferDenial {
    fn from(refusal: goat2_host_ports::core::google_ai_transfer::TransferRefusal) -> Self {
        use goat2_host_ports::core::google_ai_transfer::TransferRefusal;
        let (code, message) = (refusal.code(), refusal.message());
        match refusal {
            TransferRefusal::Unavailable => Self::unavailable(),
            TransferRefusal::FingerprintStale => Self {
                status: axum::http::StatusCode::CONFLICT,
                code,
                message,
                reason: None,
            },
            TransferRefusal::ConsentRequired { .. } => Self {
                status: axum::http::StatusCode::FORBIDDEN,
                code,
                message,
                reason: None,
            },
            TransferRefusal::Blocked { reason } => Self {
                status: axum::http::StatusCode::FORBIDDEN,
                code,
                message,
                reason,
            },
        }
    }
}
