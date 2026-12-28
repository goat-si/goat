//! A Streamable-HTTP server that forgets its sessions, and one that hangs up on a call: the gateway opens the session
//! again once, sends the refused request once more, and never sends a call twice that may have run.

use super::*;

/// The sessions of the fake MCP server.
#[derive(Default)]
pub(super) struct Sessions {
    /// The only session the server knows.
    pub(super) live: Option<String>,
    pub(super) opened: usize,
    /// Opens sessions and knows none of them.
    pub(super) amnesia: bool,
    /// The version the next session is opened with.
    pub(super) version: Option<&'static str>,
    /// Hangs up on a tools/call after it arrived.
    pub(super) hang_up: bool,
    /// Method, session id and body, in the order of arrival.
    pub(super) seen: Vec<(String, Option<String>, Value)>,
}

/// The answer of a server with sessions, None without them.
pub(super) async fn answer(s: &S, headers: &HeaderMap, message: &Value) -> Option<Response> {
    let session = headers
        .get("mcp-session-id")
        .and_then(|v| v.to_str().ok())
        .map(str::to_owned);
    let method = message["method"].as_str().unwrap_or("").to_owned();
    let (id, version) = {
        let mut sessions = s.mcp_sessions.lock().unwrap();
        let sessions = sessions.as_mut()?;
        let seen = (method.clone(), session.clone(), message.clone());
        sessions.seen.push(seen);
        if method == "initialize" {
            sessions.opened += 1;
            let id = format!("up-{}", sessions.opened);
            sessions.live = (!sessions.amnesia).then(|| id.clone());
            (id, sessions.version.unwrap_or("2025-06-18"))
        } else if session.is_none() || session != sessions.live {
            return Some((StatusCode::NOT_FOUND, "Session not found").into_response());
        } else {
            let hang_up = sessions.hang_up && method == "tools/call";
            (session.unwrap(), if hang_up { "hang up" } else { "" })
        }
    };
    if version == "hang up" {
        // Ends the connection without an answer, as a crashed server does.
        std::panic::resume_unwind(Box::new(version));
    }
    let head = [("mcp-session-id", id.clone())];
    Some(match method.as_str() {
        "initialize" => {
            // discipline-allow: test-fixed-sleep the handshake takes this long, so that concurrent calls overlap
            tokio::time::sleep(std::time::Duration::from_millis(80)).await;
            let result = json!({"protocolVersion": version, "capabilities": {"tools": {}}});
            let body = json!({"jsonrpc": "2.0", "id": message["id"], "result": result});
            (head, axum::Json(body)).into_response()
        }
        "notifications/initialized" => (StatusCode::ACCEPTED, head).into_response(),
        "tools/list" => return None,
        _ => {
            let result = json!({"by": id, "got": message["params"]});
            let body = json!({"jsonrpc": "2.0", "id": message["id"], "result": result});
            (head, axum::Json(body)).into_response()
        }
    })
}

pub(super) async fn talk(
    g: &Gateway,
    session: Option<&str>,
    body: Value,
) -> (u16, HeaderMap, Value) {
    let mut request = reqwest::Client::new()
        .post(&g.url)
        .header("authorization", format!("Bearer {}", g.token))
        .header("accept", "application/json, text/event-stream")
        .json(&body);
    if let Some(session) = session {
        request = request
            .header("mcp-session-id", session)
            .header("mcp-protocol-version", "2025-06-18");
    }
    let resp = request.send().await.unwrap();
    let (status, headers) = (resp.status().as_u16(), resp.headers().clone());
    let text = resp.text().await.unwrap();
    let body = serde_json::from_str(&text).unwrap_or(Value::String(text));
    (status, headers, body)
}

pub(super) fn tool_call(id: i64, name: &str, arguments: Value) -> Value {
    json!({"jsonrpc": "2.0", "id": id, "method": "tools/call", "params": {"name": name, "arguments": arguments}})
}

/// A signed-in engine session on a server with sessions. Its session id is up-1.
async fn start() -> (Env, Gateway) {
    let e = env().await;
    signed_in(&e).await;
    *e.fake.mcp_sessions.lock().unwrap() = Some(Sessions::default());
    let g = session(&e, "codex", "thr-1").await.unwrap();
    let init = json!({"jsonrpc": "2.0", "id": 0, "method": "initialize", "params": {
        "protocolVersion": "2025-06-18", "capabilities": {"roots": {}}, "clientInfo": {"name": "engine", "version": "3"}}});
    let (status, headers, body) = talk(&g, None, init).await;
    assert_eq!(status, 200, "{body}");
    assert_eq!(headers["mcp-session-id"], "up-1");
    let ready = json!({"jsonrpc": "2.0", "method": "notifications/initialized"});
    assert_eq!(talk(&g, Some("up-1"), ready).await.0, 202);
    (e, g)
}

fn sessions<T>(e: &Env, read: impl FnOnce(&mut Sessions) -> T) -> T {
    read(e.fake.mcp_sessions.lock().unwrap().as_mut().unwrap())
}

fn seen(e: &Env, method: &str) -> Vec<(Option<String>, Value)> {
    sessions(e, |s| {
        let of = s.seen.iter().filter(|(m, _, _)| m == method);
        of.map(|(_, id, body)| (id.clone(), body.clone())).collect()
    })
}

#[tokio::test]
async fn a_forgotten_session_is_opened_again_and_the_engine_never_notices() {
    let (e, g) = start().await;
    let events = crate::mcp::events::global_mcp_event_bus();
    let mut query = crate::mcp::events::McpEventsQuery::default();
    query.after_seq = events.poll(&query).latest_seq;
    query.limit = Some(100);
    sessions(&e, |s| s.live = None);
    let (status, headers, body) =
        talk(&g, Some("up-1"), tool_call(5, "add", json!({"n": 1}))).await;
    assert_eq!(status, 200, "{body}");
    assert_eq!(body["id"], 5);
    assert_eq!(body["result"]["by"], "up-2");
    assert_eq!(
        headers["mcp-session-id"], "up-1",
        "the engine keeps the id it holds"
    );
    let opened = seen(&e, "initialize");
    assert_eq!(opened.len(), 2);
    assert_eq!(opened[1].0, None);
    assert_eq!(opened[1].1["params"], opened[0].1["params"]);
    assert_eq!(
        seen(&e, "notifications/initialized")[1].0.as_deref(),
        Some("up-2")
    );
    let calls: Vec<_> = seen(&e, "tools/call").into_iter().map(|c| c.0).collect();
    assert_eq!(calls, [Some("up-1".to_owned()), Some("up-2".to_owned())]);

    // From here on the old id goes straight to the new session.
    let (status, _, body) = talk(&g, Some("up-1"), tool_call(6, "add", json!({}))).await;
    assert_eq!((status, &body["result"]["by"]), (200, &json!("up-2")));
    assert_eq!(seen(&e, "tools/call").len(), 3);

    // Lost once more: a session opened by GOAT is no different.
    sessions(&e, |s| s.live = None);
    let (status, _, body) = talk(&g, Some("up-1"), tool_call(7, "add", json!({}))).await;
    assert_eq!((status, &body["result"]["by"]), (200, &json!("up-3")));
    let told = events.poll(&query).events;
    let recovered = |event: &crate::mcp::events::McpEventRecord| {
        event.server_name == "fake" && event.payload["state"] == "session_recovered"
    };
    assert!(told.iter().any(recovered), "{told:?}");
}

#[tokio::test]
async fn calls_that_lose_the_session_together_open_one_new_session() {
    let (e, g) = start().await;
    sessions(&e, |s| s.live = None);
    let g = Arc::new(g);
    let mut calls = Vec::new();
    for id in 10..18 {
        let g = g.clone();
        calls.push(tokio::spawn(async move {
            talk(&g, Some("up-1"), tool_call(id, "add", json!({}))).await
        }));
    }
    for call in calls {
        let (status, _, body) = call.await.unwrap();
        assert_eq!(status, 200, "{body}");
        assert_eq!(body["result"]["by"], "up-2");
    }
    assert_eq!(seen(&e, "initialize").len(), 2);
}

#[tokio::test]
async fn a_server_that_knows_no_session_gets_a_bounded_number_of_tries() {
    let (e, g) = start().await;
    sessions(&e, |s| {
        s.live = None;
        s.amnesia = true;
    });
    for id in 1..11 {
        let (status, _, body) = talk(&g, Some("up-1"), tool_call(id, "add", json!({}))).await;
        assert_eq!((status, body), (404, json!("Session not found")));
    }
    let opened = seen(&e, "initialize").len() - 1;
    assert!((1..=3).contains(&opened), "{opened} new sessions");
    let calls = seen(&e, "tools/call").len();
    assert!(
        calls <= 10 + opened,
        "each call goes out at most twice: {calls}"
    );
    // Another thread on the same server waits as well.
    let other = session(&e, "codex", "thr-2").await.unwrap();
    let init = json!({"jsonrpc": "2.0", "id": 0, "method": "initialize", "params": {"protocolVersion": "2025-06-18"}});
    let id = talk(&other, None, init).await.1["mcp-session-id"].clone();
    let before = seen(&e, "initialize").len();
    talk(&other, id.to_str().ok(), tool_call(1, "add", json!({}))).await;
    assert_eq!(seen(&e, "initialize").len(), before);
}

#[tokio::test]
async fn what_belongs_to_the_old_session_is_not_sent_to_a_new_one() {
    let (e, g) = start().await;
    sessions(&e, |s| s.live = None);
    for body in [
        json!({"jsonrpc": "2.0", "method": "notifications/cancelled", "params": {"requestId": 4}}),
        json!({"jsonrpc": "2.0", "method": "notifications/initialized"}),
    ] {
        assert_eq!(talk(&g, Some("up-1"), body).await.0, 404);
    }
    // A session this gateway never saw start: the engine opens a new one itself.
    let (status, ..) = talk(&g, Some("other"), tool_call(1, "add", json!({}))).await;
    assert_eq!(status, 404);
    assert_eq!(seen(&e, "initialize").len(), 1);

    // The new session speaks another version than the engine: not used.
    sessions(&e, |s| s.version = Some("2024-11-05"));
    let (status, ..) = talk(&g, Some("up-1"), tool_call(1, "add", json!({}))).await;
    assert_eq!(status, 404);
    assert_eq!(seen(&e, "tools/call").len(), 2);
}

#[tokio::test]
async fn a_thread_that_lost_its_access_meanwhile_sends_nothing_again() {
    let (e, g) = start().await;
    sessions(&e, |s| s.live = None);
    let scope = e.scope.clone();
    let fake = e.fake.clone();
    let watcher = tokio::spawn(async move {
        loop {
            let opened = fake.mcp_sessions.lock().unwrap().as_ref().unwrap().opened;
            if opened == 2 {
                scope
                    .0
                    .lock()
                    .unwrap()
                    .push(("thr-1".into(), "fake".into()));
                return;
            }
            tokio::task::yield_now().await;
        }
    });
    let (status, _, body) = talk(&g, Some("up-1"), tool_call(1, "add", json!({}))).await;
    watcher.abort();
    assert_eq!(seen(&e, "initialize").len(), 2);
    assert_ne!(status, 200, "{body}");
    assert_eq!(seen(&e, "tools/call").len(), 1);
}

#[tokio::test]
async fn a_call_the_server_took_and_never_answered_has_an_unknown_outcome() {
    let (e, g) = start().await;
    sessions(&e, |s| s.hang_up = true);
    let (status, _, body) = talk(&g, Some("up-1"), tool_call(9, "pay", json!({"sum": 5}))).await;
    assert_eq!(status, 200, "{body}");
    assert_eq!(body["id"], 9);
    assert_eq!(body["error"]["code"], -32603);
    assert_eq!(body["error"]["data"]["reason"], "unknown_outcome");
    assert_eq!(body["error"]["data"]["mayHaveStarted"], true);
    assert_eq!(seen(&e, "tools/call").len(), 1, "never sent again");

    // A tool that only reads can simply be called again.
    let tools = json!([{"name": "look", "annotations": {"readOnlyHint": true}, "inputSchema": {"type": "object"}}]);
    *e.fake.mcp_tools.lock().unwrap() = Some(tools);
    let list = json!({"jsonrpc": "2.0", "id": 1, "method": "tools/list"});
    assert_eq!(talk(&g, Some("up-1"), list).await.0, 200);
    let (status, _, body) = talk(&g, Some("up-1"), tool_call(10, "look", json!({}))).await;
    assert_eq!(status, 502);
    assert_eq!(body["error"], "mcp_gateway_upstream_unreachable");
}
