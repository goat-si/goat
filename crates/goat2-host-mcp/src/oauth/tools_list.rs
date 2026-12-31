//! Reads an HTTP MCP server's whole tool list for the host's own check after a sign-in.
//!
//! Servers on the streamable HTTP transport may answer with plain JSON or with an event stream, may
//! require a session from `initialize` first, and may split the list into pages. The request
//! therefore accepts both forms, starts a session only when the server asks for one, and follows
//! every page: the surface the person consents to must be the complete one.

use std::time::Duration;

use reqwest::header;
use serde_json::{Value, json};

/// The whole read, every page included.
pub(super) const DEADLINE: Duration = Duration::from_secs(30);
/// Most bytes read from one answer.
const MAX_BYTES: usize = 1024 * 1024;
/// Most pages followed. A longer list is refused, never cut short.
const MAX_PAGES: usize = 32;
const PROTOCOL_VERSION: &str = "2025-06-18";
const LIST_ID: &str = "goat-host-verify-tools";
const INIT_ID: &str = "goat-host-verify-init";

enum Failure {
    /// The server refused the request in a way that a missing session explains.
    NeedsSession(u16),
    /// The server ended the session it had opened.
    SessionEnded,
    /// No answer came at all.
    Unreachable,
    Other(String),
}

/// What the requests of an open session name.
#[derive(Clone)]
pub(crate) struct Session {
    pub(crate) id: Option<String>,
    version: String,
}

/// Why a server opened no session.
pub(crate) enum Unopened {
    Unreachable,
    /// It answered with this HTTP status.
    Status(u16),
    Other(String),
}

impl From<Unopened> for String {
    fn from(why: Unopened) -> Self {
        match why {
            Unopened::Unreachable => "Upstream MCP handshake failed.".to_owned(),
            Unopened::Status(status) => format!("Upstream initialize returned HTTP {status}."),
            Unopened::Other(message) => message,
        }
    }
}

/// The `tools/list` answer, with every page's tools in `result.tools`. `authorization` is the whole
/// header value, `server` the name errors show.
pub(super) async fn fetch(
    client: &reqwest::Client,
    url: &url::Url,
    server: &str,
    authorization: &str,
) -> Result<Value, String> {
    let unreachable = || format!("Could not reach upstream MCP server '{server}' for tools/list.");
    match list_all(client, url, authorization, None).await {
        Ok(value) => Ok(value),
        Err(Failure::Unreachable) => Err(unreachable()),
        Err(Failure::Other(message)) => Err(message),
        Err(Failure::NeedsSession(_) | Failure::SessionEnded) => {
            let mut listed = list_in_session(client, url, authorization).await?;
            if matches!(listed, Err(Failure::SessionEnded)) {
                // From the first page on, in one new session.
                listed = list_in_session(client, url, authorization).await?;
            }
            listed.map_err(|failure| match failure {
                Failure::Unreachable => unreachable(),
                Failure::Other(message) => message,
                Failure::SessionEnded => "Upstream tools/list returned HTTP 404.".to_owned(),
                Failure::NeedsSession(status) => {
                    format!("Upstream tools/list returned HTTP {status}.")
                }
            })
        }
    }
}

async fn list_in_session(
    client: &reqwest::Client,
    url: &url::Url,
    authorization: &str,
) -> Result<Result<Value, Failure>, String> {
    let session = initialize(client, url, authorization).await?;
    let listed = list_all(client, url, authorization, Some(&session)).await;
    if !matches!(listed, Err(Failure::SessionEnded)) {
        end_session(client, url, authorization, &session).await;
    }
    Ok(listed)
}

async fn list_all(
    client: &reqwest::Client,
    url: &url::Url,
    authorization: &str,
    session: Option<&Session>,
) -> Result<Value, Failure> {
    let mut tools = Vec::new();
    let mut cursor: Option<String> = None;
    for _ in 0..MAX_PAGES {
        let params = match &cursor {
            Some(cursor) => json!({ "cursor": cursor }),
            None => json!({}),
        };
        let body =
            json!({"jsonrpc": "2.0", "id": LIST_ID, "method": "tools/list", "params": params});
        let resp = post(client, url, authorization, session, &body)
            .await
            .map_err(|_| Failure::Unreachable)?;
        let status = resp.status().as_u16();
        if !resp.status().is_success() {
            return Err(match status {
                400 | 404 | 406 | 409 if session.is_none() => Failure::NeedsSession(status),
                404 if session.is_some_and(|s| s.id.is_some()) => Failure::SessionEnded,
                _ => Failure::Other(format!("Upstream tools/list returned HTTP {status}.")),
            });
        }
        let val = read_answer(resp, LIST_ID).await.map_err(Failure::Other)?;
        if val.get("error").is_some() || val.pointer("/result/isError") == Some(&Value::Bool(true))
        {
            return Err(if session.is_none() {
                Failure::NeedsSession(status)
            } else {
                Failure::Other("Upstream tools/list returned a JSON-RPC error.".to_owned())
            });
        }
        let Some(page) = val.pointer("/result/tools").and_then(Value::as_array) else {
            return Err(Failure::Other(
                "Upstream tools/list response missing result.tools array.".to_owned(),
            ));
        };
        tools.extend(page.iter().cloned());
        match val.pointer("/result/nextCursor").and_then(Value::as_str) {
            Some(next) if cursor.as_deref() == Some(next) => {
                // The same page again: what was read is not known to be the whole list.
                return Err(Failure::Other(
                    "Upstream tools/list repeats a page cursor.".to_owned(),
                ));
            }
            Some(next) if !next.is_empty() => cursor = Some(next.to_owned()),
            _ => {
                return Ok(json!({"jsonrpc": "2.0", "id": LIST_ID, "result": {"tools": tools}}));
            }
        }
    }
    Err(Failure::Other(format!(
        "Upstream tools/list has more than {MAX_PAGES} pages."
    )))
}

pub(crate) async fn initialize(
    client: &reqwest::Client,
    url: &url::Url,
    authorization: &str,
) -> Result<Session, Unopened> {
    let body = json!({
        "jsonrpc": "2.0",
        "id": INIT_ID,
        "method": "initialize",
        "params": {
            "protocolVersion": PROTOCOL_VERSION,
            "capabilities": {},
            "clientInfo": {"name": "GOAT", "version": env!("CARGO_PKG_VERSION")}
        }
    });
    let failed = |_| Unopened::Unreachable;
    let resp = post(client, url, authorization, None, &body)
        .await
        .map_err(failed)?;
    if !resp.status().is_success() {
        return Err(Unopened::Status(resp.status().as_u16()));
    }
    let id = resp
        .headers()
        .get("mcp-session-id")
        .and_then(|v| v.to_str().ok())
        .map(str::to_owned);
    let answer = read_answer(resp, INIT_ID).await.map_err(Unopened::Other)?;
    if answer.get("error").is_some() {
        let message = "Upstream initialize returned a JSON-RPC error.".to_owned();
        return Err(Unopened::Other(message));
    }
    let version = answer
        .pointer("/result/protocolVersion")
        .and_then(Value::as_str)
        .filter(|v| !v.is_empty() && v.chars().all(|c| c.is_ascii_graphic()))
        .unwrap_or(PROTOCOL_VERSION)
        .to_owned();
    let session = Session { id, version };
    let ready = json!({"jsonrpc": "2.0", "method": "notifications/initialized"});
    post(client, url, authorization, Some(&session), &ready)
        .await
        .map_err(failed)?;
    Ok(session)
}

/// Best effort: a server that keeps sessions may drop this one now.
async fn end_session(
    client: &reqwest::Client,
    url: &url::Url,
    authorization: &str,
    session: &Session,
) {
    if let Some(id) = &session.id {
        let mut req = client
            .delete(url.clone())
            .header("mcp-session-id", id)
            .header("mcp-protocol-version", &session.version)
            .timeout(Duration::from_secs(5));
        if !authorization.is_empty() {
            req = req.header(header::AUTHORIZATION, authorization);
        }
        let _ = req.send().await;
    }
}

pub(crate) async fn post(
    client: &reqwest::Client,
    url: &url::Url,
    authorization: &str,
    session: Option<&Session>,
    body: &Value,
) -> reqwest::Result<reqwest::Response> {
    let mut request = client
        .post(url.clone())
        .header(header::ACCEPT, "application/json, text/event-stream")
        .json(body);
    if !authorization.is_empty() {
        request = request.header(header::AUTHORIZATION, authorization);
    }
    if let Some(session) = session {
        request = request.header("mcp-protocol-version", &session.version);
        if let Some(id) = &session.id {
            request = request.header("mcp-session-id", id);
        }
    }
    request.send().await
}

/// The JSON-RPC answer to `id`. An event stream is read only until that answer arrives, since a
/// server may keep the stream open.
pub(crate) async fn read_answer(mut resp: reqwest::Response, id: &str) -> Result<Value, String> {
    let is_stream = resp
        .headers()
        .get(header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .is_some_and(|v| {
            v.trim_start()
                .to_ascii_lowercase()
                .starts_with("text/event-stream")
        });
    let mut bytes = Vec::new();
    let mut scanned = 0;
    while let Some(chunk) = resp
        .chunk()
        .await
        .map_err(|_| "Failed reading upstream MCP response stream.".to_owned())?
    {
        if bytes.len().saturating_add(chunk.len()) > MAX_BYTES {
            return Err(format!(
                "Upstream MCP response exceeded {MAX_BYTES}-byte cap."
            ));
        }
        bytes.extend_from_slice(&chunk);
        if is_stream && let Some(answer) = next_answer(&bytes, &mut scanned, id) {
            return Ok(answer);
        }
    }
    if is_stream {
        // The last event may end with the stream instead of a blank line.
        bytes.extend_from_slice(b"\n\n");
        return next_answer(&bytes, &mut scanned, id)
            .ok_or_else(|| "Upstream MCP stream ended without an answer.".to_owned());
    }
    let value: Value = serde_json::from_slice(&bytes)
        .map_err(|_| "Upstream MCP server returned non-JSON body.".to_owned())?;
    if answers(&value, id) {
        Ok(value)
    } else {
        Err("Upstream MCP response failed JSON-RPC 2.0 id check.".to_owned())
    }
}

fn answers(value: &Value, id: &str) -> bool {
    value.get("jsonrpc").and_then(Value::as_str) == Some("2.0")
        && value.get("id").and_then(Value::as_str) == Some(id)
}

/// Reads whole events (ended by a blank line) from `scanned` on, and returns the first that answers
/// `id`. Other messages on the stream are skipped.
fn next_answer(bytes: &[u8], scanned: &mut usize, id: &str) -> Option<Value> {
    loop {
        let rest = &bytes[*scanned..];
        let (len, gap) = (0..rest.len()).find_map(|i| {
            [&b"\n\n"[..], b"\r\n\r\n", b"\r\r"]
                .iter()
                .find(|end| rest[i..].starts_with(end))
                .map(|end| (i, end.len()))
        })?;
        let event = String::from_utf8_lossy(&rest[..len]).into_owned();
        *scanned += len + gap;
        let data = event
            .lines()
            .filter_map(|line| line.strip_prefix("data:"))
            .map(|line| line.strip_prefix(' ').unwrap_or(line))
            .collect::<Vec<_>>()
            .join("\n");
        if let Ok(value) = serde_json::from_str::<Value>(&data)
            && answers(&value, id)
        {
            return Some(value);
        }
    }
}

#[cfg(test)]
mod tests {
    use std::sync::{Arc, Mutex};

    use axum::extract::State;
    use axum::http::{HeaderMap, StatusCode};
    use axum::response::{IntoResponse, Response};
    use axum::routing::post;

    use super::*;

    #[derive(Clone, Copy, PartialEq)]
    enum Kind {
        /// Answers with an event stream that stays open, and refuses a client that only takes JSON.
        Stream,
        /// Refuses everything before `initialize`.
        Session,
        /// Both: wants a session and answers every request with an event stream.
        SessionStream,
        Json,
        /// Every page points to another one.
        Endless,
        /// Ends the first session after one page.
        Forgetful,
    }

    #[derive(Clone)]
    struct Fake {
        kind: Kind,
        methods: Arc<Mutex<Vec<String>>>,
    }

    fn tool(name: &str) -> Value {
        json!({"name": name, "annotations": {"readOnlyHint": true}, "inputSchema": {}})
    }

    async fn handle(State(fake): State<Fake>, headers: HeaderMap, body: String) -> Response {
        let accept = headers["accept"].to_str().unwrap();
        if headers["authorization"] != "Bearer at-1" {
            return StatusCode::UNAUTHORIZED.into_response();
        }
        if !(accept.contains("application/json") && accept.contains("text/event-stream")) {
            return StatusCode::NOT_ACCEPTABLE.into_response();
        }
        let req: Value = serde_json::from_str(&body).unwrap();
        let method = req["method"].as_str().unwrap().to_owned();
        fake.methods.lock().unwrap().push(method.clone());
        if method == "initialize" {
            let answer = json!({"jsonrpc": "2.0", "id": req["id"], "result": {"protocolVersion": "2025-06-18"}});
            if fake.kind == Kind::SessionStream {
                let head = [
                    ("content-type", "text/event-stream"),
                    ("mcp-session-id", "s-1"),
                ];
                return (
                    head,
                    format!(
                        "data: {answer}

"
                    ),
                )
                    .into_response();
            }
            return ([("mcp-session-id", "s-1")], axum::Json(answer)).into_response();
        }
        let opened = {
            let methods = fake.methods.lock().unwrap();
            methods.iter().filter(|m| *m == "initialize").count()
        };
        if fake.kind == Kind::Forgetful && opened == 1 && req.pointer("/params/cursor").is_some() {
            return StatusCode::NOT_FOUND.into_response();
        }
        if matches!(
            fake.kind,
            Kind::Session | Kind::SessionStream | Kind::Forgetful
        ) && (headers.get("mcp-session-id").is_none_or(|v| v != "s-1")
            || headers
                .get("mcp-protocol-version")
                .is_none_or(|v| v != "2025-06-18"))
        {
            return StatusCode::BAD_REQUEST.into_response();
        }
        if method == "notifications/initialized" {
            return StatusCode::ACCEPTED.into_response();
        }
        let second = req.pointer("/params/cursor").is_some();
        let result = match (fake.kind, second) {
            (Kind::Endless, _) => {
                let n = fake.methods.lock().unwrap().len();
                json!({"tools": [tool("a")], "nextCursor": format!("page-{n}")})
            }
            (_, false) => json!({"tools": [tool("a")], "nextCursor": "page-2"}),
            (_, true) => json!({"tools": [tool("b")]}),
        };
        let answer = json!({"jsonrpc": "2.0", "id": req["id"], "result": result});
        if !matches!(fake.kind, Kind::Stream | Kind::SessionStream) {
            return axum::Json(answer).into_response();
        }
        let note = json!({"jsonrpc": "2.0", "method": "notifications/message", "params": {}});
        let text =
            format!("event: message\r\ndata: {note}\r\n\r\nevent: message\ndata: {answer}\n\n");
        let (head, tail) = text.split_at(text.len() / 2);
        let parts = [head.to_owned(), tail.to_owned()].map(Ok::<_, std::io::Error>);
        // Never ends: the reader has to stop at the answer.
        let stream = futures_util::StreamExt::chain(
            futures_util::stream::iter(parts),
            futures_util::stream::pending(),
        );
        (
            [("content-type", "Text/Event-Stream; charset=utf-8")],
            axum::body::Body::from_stream(stream),
        )
            .into_response()
    }

    async fn run(kind: Kind) -> (Result<Vec<String>, String>, Vec<String>) {
        let fake = Fake {
            kind,
            methods: Arc::default(),
        };
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}/mcp", listener.local_addr().unwrap());
        let app = axum::Router::new()
            .route("/mcp", post(handle).delete(|| async { StatusCode::OK }))
            .with_state(fake.clone());
        let server = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        let listed = tokio::time::timeout(
            Duration::from_secs(20),
            fetch(
                &reqwest::Client::new(),
                &url.parse().unwrap(),
                "fake",
                "Bearer at-1",
            ),
        )
        .await
        .expect("the reader stops at the answer")
        .map(|val| {
            val["result"]["tools"]
                .as_array()
                .unwrap()
                .iter()
                .map(|t| t["name"].as_str().unwrap().to_owned())
                .collect()
        });
        server.abort();
        let methods = fake.methods.lock().unwrap().clone();
        (listed, methods)
    }

    #[tokio::test]
    async fn an_event_stream_that_stays_open_is_read_up_to_each_answer() {
        let (tools, methods) = run(Kind::Stream).await;
        assert_eq!(tools.unwrap(), ["a", "b"]);
        assert_eq!(methods, ["tools/list", "tools/list"]);
    }

    #[tokio::test]
    async fn a_server_that_wants_a_session_gets_one() {
        for kind in [Kind::Session, Kind::SessionStream] {
            let (tools, methods) = run(kind).await;
            assert_eq!(tools.unwrap(), ["a", "b"]);
            assert_eq!(
                methods,
                [
                    "tools/list",
                    "initialize",
                    "notifications/initialized",
                    "tools/list",
                    "tools/list"
                ]
            );
        }
    }

    #[tokio::test]
    async fn a_session_that_ends_between_two_pages_is_opened_again_once() {
        let (tools, methods) = run(Kind::Forgetful).await;
        assert_eq!(tools.unwrap(), ["a", "b"], "no tool twice");
        let opened = methods.iter().filter(|m| *m == "initialize").count();
        assert_eq!(opened, 2);
    }

    #[tokio::test]
    async fn plain_json_needs_no_session_and_every_page_is_read() {
        let (tools, methods) = run(Kind::Json).await;
        assert_eq!(tools.unwrap(), ["a", "b"]);
        assert_eq!(methods, ["tools/list", "tools/list"]);
    }

    #[tokio::test]
    async fn an_endless_list_is_refused_instead_of_cut_short() {
        let (tools, methods) = run(Kind::Endless).await;
        assert!(tools.unwrap_err().contains("pages"));
        assert_eq!(methods.len(), MAX_PAGES);
    }
}
