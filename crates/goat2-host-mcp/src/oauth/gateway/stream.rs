//! Bounded response reading, UTF-8-safe streaming secret redaction, whole/SSE response
//! forwarding, and `goat_describe_tools` response assembly.

use axum::body::{Body, Bytes};
use axum::http::{HeaderMap, HeaderName, HeaderValue, StatusCode, header};
use axum::response::Response;
use serde_json::{Value, json};

use goat2_acp_mcp_bridge::tool_catalog::DescribeCall;

use super::super::gateway_transfer::WorkspaceCall;
use super::super::host_call::HostCall;
use super::super::message_filter::{EventReader, MessageFilter, event_data};
use super::super::tool_lists::LostCall;
use super::errors::refusal;

/// Largest upstream response body streamed back through the gateway (16 MiB).
pub(in crate::oauth) const MAX_GATEWAY_RESPONSE_BYTES: usize = 16 * 1024 * 1024;
/// Longest the gateway reads an answer that is no event stream when the engine sent no request.
const UNAWAITED_ANSWER_TIME: std::time::Duration = std::time::Duration::from_secs(30);
/// Largest auxiliary host-initiated MCP response body (`tools/list`, `get_draft`, approved send: 1 MiB).
pub(super) const MAX_MCP_AUX_RESPONSE_BYTES: usize = 1024 * 1024;

/// Response headers passed back.
const FORWARD_RESPONSE_HEADERS: [&str; 3] =
    ["mcp-session-id", "mcp-protocol-version", "cache-control"];

/// Reads a `reqwest::Response` body up to `max_bytes`, failing closed if the upstream exceeds cap.
pub(super) async fn read_bounded_bytes(
    mut resp: reqwest::Response,
    max_bytes: usize,
) -> Result<Vec<u8>, String> {
    let mut out = Vec::new();
    while let Some(chunk) = resp
        .chunk()
        .await
        .map_err(|_| "Failed reading upstream MCP response stream.".to_owned())?
    {
        if out.len().saturating_add(chunk.len()) > max_bytes {
            return Err(format!(
                "Upstream MCP response exceeded {max_bytes}-byte cap."
            ));
        }
        out.extend_from_slice(&chunk);
    }
    Ok(out)
}

/// Decodes as much valid UTF-8 prefix as possible from `pending`, leaving any incomplete trailing
/// UTF-8 sequence (1-3 bytes) in `pending` for the next chunk and replacing truly invalid bytes
/// lossily so secret redaction NEVER skips a chunk containing split multi-byte UTF-8.
pub(in crate::oauth) fn drain_utf8_for_redaction(pending: &mut Vec<u8>) -> String {
    let mut out = String::new();
    loop {
        match std::str::from_utf8(pending) {
            Ok(s) => {
                out.push_str(s);
                pending.clear();
                break;
            }
            Err(err) => {
                let valid_len = err.valid_up_to();
                if valid_len > 0 {
                    out.push_str(std::str::from_utf8(&pending[..valid_len]).unwrap_or_default());
                    pending.drain(..valid_len);
                }
                match err.error_len() {
                    Some(invalid_len) => {
                        out.push('\u{FFFD}');
                        pending.drain(..invalid_len);
                    }
                    None => {
                        // Incomplete multi-byte UTF-8 sequence at end of chunk: hold for next chunk.
                        break;
                    }
                }
            }
        }
    }
    out
}

/// The answer without secrets, at most [MAX_GATEWAY_RESPONSE_BYTES], and why it ends early when it does.
pub(super) async fn redacted_whole(resp: &mut reqwest::Response) -> (String, Option<String>) {
    let mut out = String::new();
    let mut utf8_carry = Vec::new();
    let mut redactor = goat2_secret_redaction::StreamingRedactor::new(256);
    let mut total = 0usize;
    let broken = loop {
        match resp.chunk().await {
            Ok(Some(chunk)) => {
                total = total.saturating_add(chunk.len());
                if total > MAX_GATEWAY_RESPONSE_BYTES {
                    break Some("Upstream response exceeded 16 MiB cap.".to_owned());
                }
                utf8_carry.extend_from_slice(&chunk);
                let decoded = drain_utf8_for_redaction(&mut utf8_carry);
                out.push_str(&redactor.push(&decoded));
            }
            Ok(None) => break None,
            Err(_) => break Some("Failed reading upstream peer proxy stream.".to_owned()),
        }
    };
    out.push_str(&redactor.push(&String::from_utf8_lossy(&utf8_carry)));
    out.push_str(&redactor.finish());
    (out, broken)
}

fn content_type_is(resp: &reqwest::Response, kind: &str) -> bool {
    resp.headers()
        .get(header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.split(';').next())
        .is_some_and(|v| v.trim().eq_ignore_ascii_case(kind))
}

pub(super) fn is_event_stream(resp: &reqwest::Response) -> bool {
    content_type_is(resp, "text/event-stream")
}

/// The status and headers of an upstream answer that go back, without its content type: the gateway names the kind it read,
/// since clients accept other spellings than it does. A redirect is never followed or passed on: its Location could
/// point the engine elsewhere.
pub(in crate::oauth) fn answer_head(resp: &reqwest::Response) -> (StatusCode, HeaderMap) {
    let status = StatusCode::from_u16(resp.status().as_u16()).unwrap_or(StatusCode::BAD_GATEWAY);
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
    (status, headers)
}

pub(in crate::oauth) fn with_head(
    (status, headers): (StatusCode, HeaderMap),
    body: Body,
) -> Response {
    let mut out = Response::new(body);
    *out.status_mut() = status;
    *out.headers_mut() = headers;
    out
}

/// An answer that is no event stream, read whole (same cap) because its messages are checked before the engine gets one.
/// JSON goes back as JSON whatever the server called it. The text of an error goes back as text.
/// Google Workspace data is checked once more before any of it is read for the engine or the person.
pub(super) async fn whole_back(
    resp: reqwest::Response,
    filter: MessageFilter,
    workspace: Option<WorkspaceCall>,
    lost: Option<&LostCall>,
) -> Response {
    let (status, mut headers) = answer_head(&resp);
    if matches!(status, StatusCode::ACCEPTED | StatusCode::NO_CONTENT) {
        // The status is the whole answer. Some servers add a word to it.
        return with_head((status, headers), Body::empty());
    }
    let awaited = filter.is_awaited();
    let read = read_bounded_bytes(resp, MAX_GATEWAY_RESPONSE_BYTES);
    let bytes = if awaited {
        read.await.ok()
    } else {
        // Nothing the engine asked for takes this long.
        let read = tokio::time::timeout(UNAWAITED_ANSWER_TIME, read).await;
        read.ok().and_then(Result::ok)
    };
    let Some(bytes) = bytes else {
        if let Some(lost) = lost {
            return lost.response();
        }
        return refusal(
            StatusCode::BAD_GATEWAY,
            "mcp_gateway_upstream_unreachable",
            "The MCP server's answer could not be read.".to_owned(),
        );
    };
    let raw = String::from_utf8_lossy(&bytes).into_owned();
    if let Some(call) = &workspace {
        if let Err(denied) = call.check() {
            return denied;
        }
        if status == StatusCode::TOO_MANY_REQUESTS {
            return call.quota_answer(&raw);
        }
    }
    let (kind, text) = match filter.body(raw.clone()) {
        Some(text) => (
            "application/json",
            match &workspace {
                Some(call) => call.plain_quota(text),
                None => text,
            },
        ),
        None if !status.is_success() => ("text/plain; charset=utf-8", raw),
        // The engine sent no request, so it needs the status only.
        None if !awaited => ("text/plain; charset=utf-8", String::new()),
        // The call may have run all the same.
        None if let Some(lost) = lost => return lost.response(),
        None => {
            return refusal(
                StatusCode::BAD_GATEWAY,
                "mcp_gateway_unreadable_answer",
                "The MCP server's answer is neither JSON nor an event stream.".to_owned(),
            );
        }
    };
    let text = match lost
        .filter(|_| status.is_success())
        .map(|lost| lost.complete(&text))
    {
        Some(Ok(Some(body))) => body.to_string(),
        _ => text,
    };
    if !text.is_empty() {
        headers.insert(header::CONTENT_TYPE, HeaderValue::from_static(kind));
    }
    let mut redactor = goat2_secret_redaction::StreamingRedactor::new(64);
    let mut body = redactor.push(&text);
    body.push_str(&redactor.finish());
    with_head((status, headers), Body::from(body))
}

/// The JSON-RPC answer with this id in an upstream response, as JSON or as an event stream.
pub(in crate::oauth) async fn read_answer(
    mut resp: reqwest::Response,
    id: &Value,
) -> Option<Value> {
    let with_id = |text: &str| {
        serde_json::from_str::<Value>(text)
            .ok()
            .filter(|m| m.get("id") == Some(id) && m.get("method").is_none())
    };
    if !is_event_stream(&resp) {
        let bytes = read_bounded_bytes(resp, MAX_GATEWAY_RESPONSE_BYTES).await;
        return with_id(&String::from_utf8_lossy(&bytes.ok()?));
    }
    let (mut events, mut carry, mut total) = (EventReader::default(), Vec::new(), 0);
    while let Ok(Some(chunk)) = resp.chunk().await {
        total += chunk.len();
        if total > MAX_GATEWAY_RESPONSE_BYTES {
            return None;
        }
        carry.extend_from_slice(&chunk);
        events.push(&drain_utf8_for_redaction(&mut carry));
        while let Some(event) = events.next_event() {
            if let Some(answer) = event_data(&event).and_then(|data| with_id(&data)) {
                return Some(answer);
            }
        }
    }
    event_data(&events.rest()).and_then(|data| with_id(&data))
}

/// Answers a goat_describe_tools call from the server's tool list. resp is the first page.
pub(super) async fn describe_answer(
    mut resp: reqwest::Response,
    call: &HostCall,
    id: Value,
    mut describe: DescribeCall,
    blocked: &[String],
) -> Response {
    let unreadable = || {
        refusal(
            StatusCode::BAD_GATEWAY,
            "mcp_gateway_upstream_unreachable",
            "The MCP server's tool list could not be read.".to_owned(),
        )
    };
    let head = answer_head(&resp);
    let mut first_page = true;
    loop {
        let Some(answer) = read_answer(resp, &id).await else {
            return unreadable();
        };
        let text = goat2_host_ports::connectors::scope::strip_blocked_tools_from_body(
            &answer.to_string(),
            blocked,
        );
        let Ok(mut answer) = serde_json::from_str::<Value>(&text) else {
            return unreadable();
        };
        let Some(result) = answer.get_mut("result") else {
            // The server's own error, as the engine would have got it.
            return json_answer(head, &answer);
        };
        call.broker()
            .ingest_tools(call.list_of(), result, std::mem::take(&mut first_page));
        let Some(cursor) = describe.add_page(result) else {
            break;
        };
        let next = json!({"jsonrpc": "2.0", "id": id, "method": "tools/list", "params": {"cursor": cursor}});
        match call.post(&next).await {
            Some(page) if page.status().is_success() => resp = page,
            _ => return unreadable(),
        }
    }
    json_answer(
        head,
        &json!({"jsonrpc": "2.0", "id": id, "result": describe.finish()}),
    )
}

fn json_answer((status, mut headers): (StatusCode, HeaderMap), message: &Value) -> Response {
    headers.insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("application/json"),
    );
    let text = goat2_secret_redaction::redact_text(&message.to_string());
    with_head((status, headers), Body::from(text))
}

/// The last events of a stream that broke off, None when the engine gets it broken.
fn last_words(
    filter: Option<&mut MessageFilter>,
    redactor: Option<goat2_secret_redaction::StreamingRedactor>,
) -> Option<String> {
    let last = filter
        .map(MessageFilter::broken)
        .filter(|text| !text.is_empty())?;
    let Some(mut redactor) = redactor else {
        return Some(last);
    };
    let mut out = redactor.push(&last);
    out.push_str(&redactor.finish());
    Some(out)
}

/// Flushes any trailing UTF-8 carry bytes, pending filter events, and streaming redactor tail.
fn flush_stream_tail(
    utf8_carry: &mut Vec<u8>,
    filter: &mut Option<MessageFilter>,
    redactor: &mut Option<goat2_secret_redaction::StreamingRedactor>,
) -> String {
    let mut tail = String::new();
    if !utf8_carry.is_empty() {
        let lossy = String::from_utf8_lossy(utf8_carry).into_owned();
        let lossy = match filter.as_mut() {
            Some(f) => f.push(&lossy),
            None => lossy,
        };
        if let Some(r) = redactor.as_mut() {
            tail.push_str(&r.push(&lossy));
        } else {
            tail.push_str(&lossy);
        }
        utf8_carry.clear();
    }
    if let Some(f) = filter.take() {
        let rest = f.finish();
        if let Some(r) = redactor.as_mut() {
            tail.push_str(&r.push(&rest));
        } else {
            tail.push_str(&rest);
        }
    }
    if let Some(r) = redactor.take() {
        tail.push_str(&r.finish());
    }
    tail
}

/// Streams an event stream back, redacted, after filter read it event by event.
pub(super) fn stream_back(resp: reqwest::Response, filter: MessageFilter) -> Response {
    let (status, mut headers) = answer_head(&resp);
    headers.insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("text/event-stream"),
    );
    let stream = futures_util::stream::unfold(
        (
            Some(resp),
            0usize,
            Vec::<u8>::new(),
            Some(goat2_secret_redaction::StreamingRedactor::new(64)),
            Some(filter),
        ),
        |(state, mut total_bytes, mut utf8_carry, mut redactor, mut filter)| async move {
            let Some(mut resp) = state else {
                let tail = flush_stream_tail(&mut utf8_carry, &mut filter, &mut redactor);
                return if tail.is_empty() {
                    None
                } else {
                    Some((
                        Ok::<Bytes, std::io::Error>(Bytes::from(tail)),
                        (None, total_bytes, utf8_carry, None, None),
                    ))
                };
            };
            match resp.chunk().await {
                Ok(Some(chunk)) => {
                    total_bytes = total_bytes.saturating_add(chunk.len());
                    if total_bytes > MAX_GATEWAY_RESPONSE_BYTES {
                        if let Some(last) = last_words(filter.as_mut(), redactor.take()) {
                            return Some((
                                Ok(Bytes::from(last)),
                                (None, total_bytes, Vec::new(), None, None),
                            ));
                        }
                        return Some((
                            Err(std::io::Error::other(
                                "upstream response exceeded 16 MiB cap",
                            )),
                            (None, total_bytes, Vec::new(), None, None),
                        ));
                    }
                    utf8_carry.extend_from_slice(&chunk);
                    let decoded = drain_utf8_for_redaction(&mut utf8_carry);
                    let decoded = match filter.as_mut() {
                        Some(f) => f.push(&decoded),
                        None => decoded,
                    };
                    let emitted = if decoded.is_empty() {
                        String::new()
                    } else {
                        redactor
                            .as_mut()
                            .map(|r| r.push(&decoded))
                            .unwrap_or(decoded)
                    };
                    Some((
                        Ok(Bytes::from(emitted)),
                        (Some(resp), total_bytes, utf8_carry, redactor, filter),
                    ))
                }
                Ok(None) => {
                    let tail = flush_stream_tail(&mut utf8_carry, &mut filter, &mut redactor);
                    if tail.is_empty() {
                        None
                    } else {
                        Some((
                            Ok(Bytes::from(tail)),
                            (None, total_bytes, utf8_carry, None, None),
                        ))
                    }
                }
                Err(_) => {
                    if let Some(last) = last_words(filter.as_mut(), redactor.take()) {
                        return Some((
                            Ok(Bytes::from(last)),
                            (None, total_bytes, Vec::new(), None, None),
                        ));
                    }
                    Some((
                        Err(std::io::Error::other("upstream stream ended")),
                        (None, total_bytes, Vec::new(), None, None),
                    ))
                }
            }
        },
    );
    with_head((status, headers), Body::from_stream(stream))
}
