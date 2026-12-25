//! Asks an MCP server for its tools. Most servers answer one plain request. A server that insists on the Streamable HTTP
//! handshake gets it: both answer types accepted, `initialize`, its session ID on every later request.

use std::time::Duration;

use axum::http::header;
use serde_json::{Value, json};

use super::gateway::{MAX_MCP_AUX_RESPONSE_BYTES, read_bounded_bytes};

const LIST_ID: &str = "goat-host-verify-tools";
const INIT_ID: &str = "goat-host-verify-init";
const PROTOCOL_VERSION: &str = "2025-06-18";
const SESSION_HEADER: &str = "mcp-session-id";
const HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(20);

/// `authorization` is the whole header value. The checked JSON-RPC answer to `tools/list`.
pub(super) async fn list_tools(
    client: &reqwest::Client,
    url: &url::Url,
    server: &str,
    authorization: &str,
) -> Result<Value, String> {
    let list = json!({ "jsonrpc": "2.0", "id": LIST_ID, "method": "tools/list", "params": {} });
    let plain = client
        .post(url.clone())
        .header(header::CONTENT_TYPE, "application/json")
        .header(header::ACCEPT, "application/json")
        .header(header::AUTHORIZATION, authorization)
        .json(&list)
        .send()
        .await
        .map_err(|_| format!("Could not reach upstream MCP server '{server}' for tools/list."))?;
    let status = plain.status().as_u16();
    let answer = if plain.status().is_success() && !is_event_stream(&plain) {
        let bytes = read_bounded_bytes(plain, MAX_MCP_AUX_RESPONSE_BYTES).await?;
        serde_json::from_slice(&bytes)
            .map_err(|_| "Upstream tools/list returned non-JSON body.".to_owned())?
    } else if plain.status().is_success() || matches!(status, 400 | 404 | 406) {
        drop(plain);
        tokio::time::timeout(
            HANDSHAKE_TIMEOUT,
            with_handshake(client, url, authorization, &list),
        )
        .await
        .map_err(|_| "Upstream tools/list did not answer in time.".to_owned())??
    } else {
        return Err(format!("Upstream tools/list returned HTTP {status}."));
    };
    check(answer)
}

fn check(answer: Value) -> Result<Value, String> {
    if answer.get("jsonrpc").and_then(Value::as_str) != Some("2.0")
        || answer.get("id").and_then(Value::as_str) != Some(LIST_ID)
    {
        return Err("Upstream tools/list response failed JSON-RPC 2.0 id check.".to_owned());
    }
    if answer.get("error").is_some()
        || answer.pointer("/result/isError") == Some(&Value::Bool(true))
    {
        return Err("Upstream tools/list returned a JSON-RPC error.".to_owned());
    }
    Ok(answer)
}

async fn with_handshake(
    client: &reqwest::Client,
    url: &url::Url,
    authorization: &str,
    list: &Value,
) -> Result<Value, String> {
    let post = |body: &Value, session: Option<&str>| {
        let mut request = client
            .post(url.clone())
            .header(header::CONTENT_TYPE, "application/json")
            .header(header::ACCEPT, "application/json, text/event-stream")
            .header(header::AUTHORIZATION, authorization)
            .json(body);
        if let Some(session) = session {
            request = request
                .header(SESSION_HEADER, session)
                .header("mcp-protocol-version", PROTOCOL_VERSION);
        }
        request.send()
    };
    let unreachable = |_| "Upstream MCP handshake failed.".to_owned();
    let init = json!({
        "jsonrpc": "2.0",
        "id": INIT_ID,
        "method": "initialize",
        "params": {
            "protocolVersion": PROTOCOL_VERSION,
            "capabilities": {},
            "clientInfo": { "name": "goat2-connector-check", "version": env!("CARGO_PKG_VERSION") },
        },
    });
    let started = post(&init, None).await.map_err(unreachable)?;
    if !started.status().is_success() {
        return Err(format!(
            "Upstream MCP handshake returned HTTP {}.",
            started.status().as_u16()
        ));
    }
    let session = started
        .headers()
        .get(SESSION_HEADER)
        .and_then(|v| v.to_str().ok())
        .map(str::to_owned);
    if read_message(started, INIT_ID)
        .await?
        .get("result")
        .is_none()
    {
        return Err("Upstream MCP handshake was refused.".to_owned());
    }
    let session = session.as_deref().unwrap_or_default();
    let session = (!session.is_empty()).then_some(session);
    let ready = json!({ "jsonrpc": "2.0", "method": "notifications/initialized" });
    post(&ready, session).await.map_err(unreachable)?;
    let listed = post(list, session).await.map_err(unreachable)?;
    if !listed.status().is_success() {
        return Err(format!(
            "Upstream tools/list returned HTTP {}.",
            listed.status().as_u16()
        ));
    }
    read_message(listed, LIST_ID).await
}

fn is_event_stream(response: &reqwest::Response) -> bool {
    response
        .headers()
        .get(header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .is_some_and(|v| v.to_ascii_lowercase().starts_with("text/event-stream"))
}

/// The message with `id`, from a JSON body or from an event stream that may stay open after it.
async fn read_message(mut response: reqwest::Response, id: &str) -> Result<Value, String> {
    let not_json = || "Upstream MCP server returned non-JSON body.".to_owned();
    if !is_event_stream(&response) {
        let bytes = read_bounded_bytes(response, MAX_MCP_AUX_RESPONSE_BYTES).await?;
        return serde_json::from_slice(&bytes).map_err(|_| not_json());
    }
    let mut buffer = Vec::new();
    while let Some(chunk) = response
        .chunk()
        .await
        .map_err(|_| "Failed reading upstream MCP response stream.".to_owned())?
    {
        if buffer.len() + chunk.len() > MAX_MCP_AUX_RESPONSE_BYTES {
            return Err("Upstream MCP response is too large.".to_owned());
        }
        buffer.extend_from_slice(&chunk);
        if let Some(message) = find_event(&buffer, id) {
            return Ok(message);
        }
    }
    // The last event may end with the stream.
    buffer.extend_from_slice(b"\n\n");
    find_event(&buffer, id).ok_or_else(not_json)
}

/// The first complete event whose data is the JSON-RPC message `id`.
fn find_event(buffer: &[u8], id: &str) -> Option<Value> {
    let text = String::from_utf8_lossy(buffer).replace("\r\n", "\n");
    let complete = &text[..text.rfind("\n\n")?];
    complete.split("\n\n").find_map(|event| {
        let data: Vec<&str> = event
            .lines()
            .filter_map(|line| line.strip_prefix("data:"))
            .map(|line| line.strip_prefix(' ').unwrap_or(line))
            .collect();
        let message: Value = serde_json::from_str(&data.join("\n")).ok()?;
        (message.get("id").and_then(Value::as_str) == Some(id)).then_some(message)
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::{Arc, Mutex};

    #[test]
    fn an_event_is_read_only_when_it_is_complete() {
        let other = "event: message\ndata: {\"id\":\"x\"}\n\n";
        let whole = format!("{other}: ping\n\ndata: {{\"id\":\r\ndata: \"a\"}}\r\n\r\n");
        assert_eq!(
            find_event(whole.as_bytes(), "a"),
            Some(json!({ "id": "a" }))
        );
        assert_eq!(find_event(&whole.as_bytes()[..whole.len() - 2], "a"), None);
    }

    /// A server that accepts only the full handshake, with both answer types and its session ID.
    async fn strict_server(log: Arc<Mutex<Vec<String>>>) -> url::Url {
        use axum::http::{HeaderMap, StatusCode};
        use axum::response::IntoResponse;
        let app = axum::Router::new().fallback(move |headers: HeaderMap, body: String| {
            let log = log.clone();
            async move {
                let request: Value = serde_json::from_str(&body).unwrap_or_default();
                let method = request["method"].as_str().unwrap_or_default().to_owned();
                log.lock().unwrap().push(method.clone());
                let accept = headers
                    .get("accept")
                    .and_then(|v| v.to_str().ok())
                    .unwrap_or_default();
                if !accept.contains("text/event-stream") {
                    return StatusCode::NOT_ACCEPTABLE.into_response();
                }
                let sse = |result: Value| {
                    let message =
                        json!({ "jsonrpc": "2.0", "id": request["id"], "result": result });
                    format!("event: message\ndata: {message}\n\n")
                };
                if method == "initialize" {
                    let head = [
                        ("content-type", "text/event-stream"),
                        ("mcp-session-id", "s1"),
                    ];
                    return (head, sse(json!({ "protocolVersion": "2025-06-18" }))).into_response();
                }
                if headers.get("mcp-session-id").is_none_or(|v| v != "s1") {
                    return StatusCode::BAD_REQUEST.into_response();
                }
                if method == "notifications/initialized" {
                    return StatusCode::ACCEPTED.into_response();
                }
                (
                    [("content-type", "text/event-stream")],
                    sse(json!({ "tools": [{ "name": "a" }] })),
                )
                    .into_response()
            }
        });
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}/", listener.local_addr().unwrap());
        tokio::spawn(async move {
            let _ = axum::serve(listener, app).await;
        });
        url.parse().unwrap()
    }

    #[tokio::test]
    async fn a_server_that_needs_the_handshake_gets_it() {
        let log = Arc::new(Mutex::new(Vec::new()));
        let url = strict_server(log.clone()).await;
        let answer = list_tools(&reqwest::Client::new(), &url, "strict", "t")
            .await
            .unwrap();
        assert_eq!(answer["result"]["tools"][0]["name"], "a");
        assert_eq!(
            *log.lock().unwrap(),
            [
                "tools/list",
                "initialize",
                "notifications/initialized",
                "tools/list"
            ]
        );
    }
}
