//! Google Workspace data at the gateway: may the running model receive it, asked before the call
//! leaves, before a retry and before each part of the answer goes back. Also turns Google's quota
//! errors into a plain message.

use std::collections::BTreeSet;
use std::sync::Arc;

use axum::body::{Body, Bytes};
use axum::http::{HeaderValue, Method, StatusCode, header};
use axum::response::{IntoResponse, Response};
use goat2_host_ports::connectors::google_ai_transfer::workspace_connectors_of;
use serde_json::{Value, json};

use super::McpOAuthBroker;
use super::gateway::{
    GatewayGrant, MAX_GATEWAY_RESPONSE_BYTES, answer_head, drain_utf8_for_redaction, refusal,
    with_head,
};
use super::message_filter::{EventReader, MessageFilter, escape_line_ends, event_data};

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

    /// A streamed answer, one whole event at a time. The transfer is checked before each event is read, so the filter
    /// opens no card and answers no request with data that may no longer go out. The stream ends there.
    pub(super) fn stream_back(self, resp: reqwest::Response, filter: MessageFilter) -> Response {
        let (status, mut headers) = answer_head(&resp);
        headers.insert(
            header::CONTENT_TYPE,
            HeaderValue::from_static("text/event-stream"),
        );
        let stream = WorkspaceStream {
            call: self,
            resp: Some(resp),
            filter,
            events: EventReader::default(),
            carry: Vec::new(),
            total: 0,
        };
        let body = futures_util::stream::unfold(Some(stream), |stream| async move {
            stream?.next_part().await
        });
        with_head((status, headers), Body::from_stream(body))
    }

    /// The answer to a request that Google refused with 429, whatever its body looks like.
    pub(super) fn quota_answer(&self, upstream: &str) -> Response {
        let message = self.quota_message(upstream);
        if self.ids.is_empty() {
            return refusal(StatusCode::TOO_MANY_REQUESTS, QUOTA_REASON, message);
        }
        let mut out = axum::Json(self.error_body(QUOTA_REASON, &message, None)).into_response();
        out.headers_mut()
            .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
        out
    }

    /// The JSON-RPC text with quota errors in plain words.
    pub(super) fn plain_quota(&self, text: String) -> String {
        let Ok(mut body) = serde_json::from_str::<Value>(&text) else {
            return text;
        };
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
        if changed { body.to_string() } else { text }
    }

    /// [Self::plain_quota] for an event the filter let through.
    fn plain_quota_event(&self, event: String) -> String {
        let Some(data) = event_data(&event) else {
            return event;
        };
        let changed = self.plain_quota(data.clone());
        if changed == data {
            return event;
        }
        let mut out: String = event
            .split(['\r', '\n'])
            .filter(|line| !line.is_empty() && line.split(':').next() != Some("data"))
            .flat_map(|line| [line, "\n"])
            .collect();
        out.push_str(&format!("data: {}\n\n", escape_line_ends(&changed)));
        out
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

/// An event stream of a Workspace server on its way to the engine.
struct WorkspaceStream {
    call: WorkspaceCall,
    /// None once the server ended it.
    resp: Option<reqwest::Response>,
    filter: MessageFilter,
    events: EventReader,
    /// The start of a character whose other bytes are not here yet.
    carry: Vec<u8>,
    total: usize,
}

type StreamPart = (std::io::Result<Bytes>, Option<WorkspaceStream>);

impl WorkspaceStream {
    async fn next_part(mut self) -> Option<StreamPart> {
        loop {
            if let Some(event) = self.events.next_event() {
                match self.hand_on(event) {
                    Ok(text) if text.is_empty() => continue,
                    Ok(text) => return Some((Ok(text.into()), Some(self))),
                    Err(last) => return Some((Ok(last.into()), None)),
                }
            }
            let Some(resp) = self.resp.as_mut() else {
                return self.last_part();
            };
            match resp.chunk().await {
                Ok(Some(chunk)) => {
                    self.total = self.total.saturating_add(chunk.len());
                    if self.total > MAX_GATEWAY_RESPONSE_BYTES {
                        return self.broken("upstream response exceeded 16 MiB cap");
                    }
                    self.carry.extend_from_slice(&chunk);
                    self.events.push(&drain_utf8_for_redaction(&mut self.carry));
                }
                Ok(None) => {
                    let rest = std::mem::take(&mut self.carry);
                    self.events.push(&String::from_utf8_lossy(&rest));
                    self.resp = None;
                }
                Err(_) => return self.broken("upstream stream ended"),
            }
        }
    }

    /// The error is the last event of the stream: the data may no longer go out.
    fn hand_on(&mut self, event: String) -> Result<String, String> {
        if let Err(denial) = self.call.ask(false) {
            let body = self
                .call
                .error_body(denial.code, &denial.message, denial.reason.as_deref());
            return Err(format!("event: message\ndata: {body}\n\n"));
        }
        let event = self.filter.event(event);
        Ok(redact(&self.call.plain_quota_event(event)))
    }

    /// What the server left without a closing blank line, and the filter's own last words.
    fn last_part(mut self) -> Option<StreamPart> {
        let rest = self.events.rest();
        let mut text = String::new();
        if !rest.is_empty() {
            match self.hand_on(rest) {
                Ok(event) => text = event,
                Err(last) => return Some((Ok(last.into()), None)),
            }
        }
        text.push_str(&self.filter.finish());
        (!text.is_empty()).then(|| (Ok(text.into()), None))
    }

    /// The server's side broke off, so the cards it opened stay.
    fn broken(mut self, why: &'static str) -> Option<StreamPart> {
        let last = self.filter.broken();
        let part = if last.is_empty() {
            Err(std::io::Error::other(why))
        } else {
            Ok(redact(&last).into())
        };
        Some((part, None))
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
            TransferRefusal::Blocked { reason, .. } => Self {
                status: axum::http::StatusCode::FORBIDDEN,
                code,
                message,
                reason,
            },
        }
    }
}
