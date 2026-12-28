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
    /// A second session waits for this before it opens.
    pub(super) gate: Option<Arc<tokio::sync::Notify>>,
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
    if message["params"]["name"] == "get_draft" {
        // GOAT reads a draft without a session.
        return None;
    }
    let mut gate = None;
    let (id, version) = {
        let mut sessions = s.mcp_sessions.lock().unwrap();
        let sessions = sessions.as_mut()?;
        let seen = (method.clone(), session.clone(), message.clone());
        sessions.seen.push(seen);
        if method == "initialize" {
            sessions.opened += 1;
            gate = sessions.gate.clone().filter(|_| sessions.opened > 1);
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
            if let Some(gate) = gate {
                gate.notified().await;
            }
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
    let g = session(&e, "codex", "thr-1").await.unwrap();
    open(&e, &g).await;
    (e, g)
}

/// Gives the server sessions and opens up-1.
async fn open(e: &Env, g: &Gateway) {
    *e.fake.mcp_sessions.lock().unwrap() = Some(Sessions::default());
    let init = json!({"jsonrpc": "2.0", "id": 0, "method": "initialize", "params": {
        "protocolVersion": "2025-06-18", "capabilities": {"roots": {}}, "clientInfo": {"name": "engine", "version": "3"}}});
    let (status, headers, body) = talk(g, None, init).await;
    assert_eq!(status, 200, "{body}");
    assert_eq!(headers["mcp-session-id"], "up-1");
    let ready = json!({"jsonrpc": "2.0", "method": "notifications/initialized"});
    assert_eq!(talk(g, Some("up-1"), ready).await.0, 202);
}

/// Sends body in a session the server forgot, and runs meanwhile while the new one opens.
async fn talk_and_change(
    e: &Env,
    g: &Gateway,
    body: Value,
    meanwhile: impl AsyncFnOnce(),
) -> (u16, Value) {
    let gate = Arc::new(tokio::sync::Notify::new());
    sessions(e, |s| (s.live, s.gate) = (None, Some(gate.clone())));
    let change = async {
        let waiting = async {
            while sessions(e, |s| s.opened) < 2 {
                // discipline-allow: test-fixed-sleep polls for the new session, at most 10 s
                tokio::time::sleep(std::time::Duration::from_millis(5)).await;
            }
        };
        tokio::time::timeout(std::time::Duration::from_secs(10), waiting)
            .await
            .expect("a new session is opened");
        meanwhile().await;
        gate.notify_one();
    };
    let ((status, _, body), ()) = tokio::join!(talk(g, Some("up-1"), body), change);
    (status, body)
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

#[tokio::test]
async fn a_tool_taken_from_the_bot_meanwhile_is_not_called_again() {
    use goat2_contracts::ConnectorAccessLevel::ReadWrite;
    let limits = |tools: &[&str]| {
        Some(hardening::bindings(
            ReadWrite,
            "fake",
            ReadWrite,
            Some(tools),
        ))
    };
    let (e, g) = start().await;
    let scope = Arc::new(hardening::Bound(Mutex::new(limits(&["add"]))));
    e.broker.set_scope(scope.clone());
    let add = || tool_call(1, "add", json!({}));
    let (status, body) = talk_and_change(&e, &g, add(), async || {
        // The same policy version: what the policy says counts.
        *scope.0.lock().unwrap() = limits(&["other"]);
    })
    .await;
    assert_eq!(status, 403, "{body}");
    assert_eq!(body["error"], "connector_tool_denied");
    assert_eq!(seen(&e, "initialize").len(), 2);
    assert_eq!(seen(&e, "tools/call").len(), 1);
}

#[tokio::test]
async fn an_approval_taken_back_meanwhile_does_not_carry_the_second_send() {
    use goat2_contracts::{ApprovalDecisionScope, ToolApprovalTier};
    let r = tiers::rig(None).await;
    r.e.broker.set_scope(Arc::new(tiers::BotScope));
    let ask = Some(ToolApprovalTier::NeedsApproval);
    r.svc.set_tool_tier("fake", "list_messages", ask).unwrap();
    let list = || tool_call(1, "list_messages", json!({"q": "a"}));
    let (_, held) = tiers::post(&r, &list()).await;
    tiers::approve(&r, &held, ApprovalDecisionScope::AlwaysForThisBotReadOnly);
    let g = Gateway {
        url: r.url.clone(),
        token: r.token.clone(),
    };
    open(&r.e, &g).await;
    let (status, _, body) = talk(&g, Some("up-1"), list()).await;
    assert_eq!(status, 200, "{body}");
    let (status, body) = talk_and_change(&r.e, &g, list(), async || {
        let tier = Some(ToolApprovalTier::Blocked);
        r.svc.set_tool_tier("fake", "list_messages", tier).unwrap();
    })
    .await;
    assert_eq!(status, 403, "{body}");
    // The answered call and the one the server refused.
    assert_eq!(seen(&r.e, "tools/call").len(), 2);
}

#[tokio::test]
async fn a_session_the_engine_ends_while_it_is_opened_again_stays_ended() {
    let (e, g) = start().await;
    let (status, body) = talk_and_change(&e, &g, tool_call(1, "add", json!({})), async || {
        let ended = reqwest::Client::new()
            .delete(&g.url)
            .header("authorization", format!("Bearer {}", g.token))
            .header("mcp-session-id", "up-1")
            .send();
        ended.await.unwrap();
    })
    .await;
    assert_eq!(status, 404, "{body}");
    assert_eq!(seen(&e, "tools/call").len(), 1);
    // The gateway ends the session it opened, which nobody knows.
    let ended: Vec<_> = seen(&e, "").into_iter().map(|(id, _)| id).collect();
    assert_eq!(ended, [Some("up-1".to_owned()), Some("up-2".to_owned())]);
}

#[tokio::test]
async fn an_approved_draft_is_not_sent_again_after_the_session_was_lost() {
    use goat2_contracts::ConnectorPlacement;
    use goat2_host_ports::connectors::ConnectorService;
    use goat2_host_ports::connectors::provenance::ApprovalActor;
    struct Consented;
    impl McpOAuthScope for Consented {
        fn allows(&self, _: &str, _: &str) -> bool {
            true
        }
        fn workspace_transfer(
            &self,
            _: &str,
            _: &std::collections::BTreeSet<String>,
            _: bool,
        ) -> Result<(), super::super::TransferDenial> {
            Ok(())
        }
    }
    let e = env().await;
    let url = format!("{}/mcp", base(&e.fake));
    let config = McpServerConfig::Http {
        enabled: true,
        url: url.clone(),
        headers: BTreeMap::new(),
    };
    e.settings
        .update(|s| {
            s.mcp_servers.insert("gmail".into(), config);
        })
        .unwrap();
    let svc = ConnectorService::open(e.dir.path()).unwrap();
    svc.install_from_catalog_human("gmail", ConnectorPlacement::RemoteUrl)
        .unwrap();
    e.broker.set_scope(Arc::new(Consented));
    e.broker.set_connectors_service(svc.clone());
    let started = e
        .broker
        .begin_login(login("gmail"), REDIRECT)
        .await
        .unwrap();
    let cb = browser(&started.authorization_url).await;
    e.broker.complete_login(cb).await.unwrap();
    let hash = svc.registry.get("gmail").unwrap().surface_hash;
    svc.registry.record_human_reconsent("gmail", &hash).unwrap();
    svc.mark_cached_tools_consented("gmail", &hash);
    let draft = |body: &str| json!({"sender": "me@example.com", "toRecipients": ["you@example.com"], "subject": "S", "plaintextBody": body});
    e.fake
        .drafts
        .lock()
        .unwrap()
        .insert("d-1".into(), draft("approved"));
    let addr = serve(gateway_router(e.broker.clone())).await;
    let g = Gateway {
        url: format!("http://{addr}/mcp/gateway/gmail"),
        token: e
            .broker
            .mint_gateway_token("thr-1", "gmail", &url, &Default::default()),
    };
    open(&e, &g).await;
    let send = || tool_call(1, "send_draft", json!({"draftId": "d-1"}));
    let (status, _, held) = talk(&g, Some("up-1"), send()).await;
    assert_eq!(status, 403, "{held}");
    let (id, hash) = (held["approvalId"].as_str(), held["approvalHash"].as_str());
    let now = ConnectorService::now_ms();
    // Without the stored dispatch the approval is for the engine's own retry.
    svc.take_pending_draft_dispatch(id.unwrap(), now).unwrap();
    let person = ApprovalActor::AuthenticatedHuman;
    svc.decide_approval(person, id.unwrap(), hash.unwrap(), true, now)
        .unwrap();

    sessions(&e, |s| s.live = None);
    let (status, _, body) = talk(&g, Some("up-1"), send()).await;
    assert_eq!(status, 404, "{body}");
    assert_eq!(seen(&e, "tools/call").len(), 1, "sent once");
    assert_eq!(seen(&e, "initialize").len(), 1);
}

#[tokio::test]
async fn a_stream_that_ends_before_the_result_of_a_call_has_an_unknown_outcome() {
    let e = env().await;
    signed_in(&e).await;
    let g = session(&e, "codex", "thr-1").await.unwrap();
    let progress = r#"data: {"jsonrpc":"2.0","method":"notifications/progress","params":{}}"#;
    let done = r#"data: {"jsonrpc":"2.0","id":1,"result":{"paid":1}}"#;
    let two = || {
        json!([
            tool_call(1, "pay", json!({})),
            tool_call(2, "pay", json!({}))
        ])
    };
    let lost = |body: &Value| body.as_str().unwrap().matches("unknown_outcome").count();
    for breaks in [false, true] {
        e.fake.mcp_breaks.store(breaks, Ordering::SeqCst);
        let events = |text: String| *e.fake.mcp_events.lock().unwrap() = Some((text, false));
        events(format!("{progress}\n\n"));
        let (status, _, body) = talk(&g, None, tool_call(1, "pay", json!({}))).await;
        assert_eq!((status, lost(&body)), (200, 1), "{body}");
        // The answered call of a batch keeps its answer.
        events(format!("{done}\n\n"));
        let (_, _, body) = talk(&g, None, two()).await;
        assert_eq!(lost(&body), 1, "{body}");
        assert!(body.as_str().unwrap().contains(r#""paid":1"#), "{body}");
    }

    e.fake.mcp_breaks.store(false, Ordering::SeqCst);
    let (_, _, body) = talk(&g, None, tool_call(1, "pay", json!({}))).await;
    assert_eq!(lost(&body), 0, "{body}");

    // Another machine's call reads the stream whole.
    let url = format!("{}/mcp", base(&e.fake));
    let one = || tool_call(1, "pay", json!({}));
    for (text, call, unknown) in [
        (progress, one(), 1),
        (done, one(), 0),
        (done, two(), 1),
        ("data: no JSON", two(), 2),
    ] {
        *e.fake.mcp_events.lock().unwrap() = Some((format!("{text}\n\n"), false));
        let paid = text == done;
        let sent = e
            .broker
            .forward_peer_mcp_call("fake", None, true, true, &url, &call);
        let (status, body) = sent.await.unwrap();
        let body: Value = serde_json::from_slice(&body).unwrap();
        assert_eq!(status, 200, "{body}");
        let text = body.to_string();
        assert_eq!(text.matches("unknown_outcome").count(), unknown, "{body}");
        assert_eq!(text.contains(r#""paid":1"#), paid, "{body}");
    }
}

#[tokio::test]
async fn a_broken_stream_the_engine_can_take_up_again_is_left_to_it() {
    let e = env().await;
    signed_in(&e).await;
    let g = session(&e, "codex", "thr-1").await.unwrap();
    let events = r#"{"jsonrpc":"2.0","method":"notifications/progress"}"#;
    let events = format!("id: ev-1\ndata: {events}\n\n");
    *e.fake.mcp_events.lock().unwrap() = Some((events, false));
    let (_, _, body) = talk(&g, None, tool_call(1, "pay", json!({}))).await;
    assert!(!body.to_string().contains("unknown_outcome"), "{body}");
}

#[tokio::test]
async fn a_whole_body_that_answers_no_or_another_request_has_an_unknown_outcome() {
    let e = env().await;
    signed_in(&e).await;
    let g = session(&e, "codex", "thr-1").await.unwrap();
    let says = |text: &str| {
        *e.fake.mcp_body_override.lock().unwrap() = Some((StatusCode::OK, text.to_owned()));
    };
    let one = || tool_call(1, "pay", json!({}));
    let done = r#"{"jsonrpc":"2.0","id":1,"result":{"paid":1}}"#;
    for text in ["", "{}", "OK", &done.replace("1,", "7,")] {
        says(text);
        let (status, _, body) = talk(&g, None, one()).await;
        assert_eq!((status, &body["id"]), (200, &json!(1)), "{text}: {body}");
        assert_eq!(body["error"]["data"]["reason"], "unknown_outcome", "{text}");
    }
    says(&format!("[{done}]"));
    let (_, _, body) = talk(&g, None, json!([one(), tool_call(2, "pay", json!({}))])).await;
    assert_eq!(body[0]["result"]["paid"], 1, "{body}");
    assert_eq!(
        (&body[1]["id"], &body[1]["error"]["data"]["reason"]),
        (&json!(2), &json!("unknown_outcome"))
    );
    // A server that refuses the whole request without its id did not run it.
    let refused = r#"{"jsonrpc":"2.0","id":null,"error":{"code":-32600,"message":"no"}}"#;
    says(refused);
    let (_, _, body) = talk(&g, None, one()).await;
    assert_eq!(
        (&body["id"], &body["error"]["code"]),
        (&json!(1), &json!(-32600)),
        "{body}"
    );
}

#[tokio::test]
async fn a_tool_taken_away_during_the_last_name_lookup_is_not_called_again() {
    use goat2_contracts::ConnectorAccessLevel::ReadWrite;
    let limits = |tools: &[&str]| {
        Some(hardening::bindings(
            ReadWrite,
            "fake",
            ReadWrite,
            Some(tools),
        ))
    };
    let (e, resolver) = named_env().await;
    let g = session(&e, "codex", "thr-1").await.unwrap();
    open(&e, &g).await;
    let scope = Arc::new(hardening::Bound(Mutex::new(limits(&["add"]))));
    e.broker.set_scope(scope.clone());
    sessions(&e, |s| s.live = None);
    let (fake, none) = (e.fake.clone(), limits(&["other"]));
    *resolver.1.lock().unwrap() = Some(Box::new(move || {
        let sessions = fake.mcp_sessions.lock().unwrap();
        let of = |s: &(String, Option<String>, Value)| s.0 == "notifications/initialized";
        // The new session is open: what follows is the lookup for the call itself.
        if sessions
            .as_ref()
            .unwrap()
            .seen
            .iter()
            .filter(|s| of(s))
            .count()
            == 2
        {
            *scope.0.lock().unwrap() = none.clone();
        }
    }));
    let (status, _, body) = talk(&g, Some("up-1"), tool_call(1, "add", json!({}))).await;
    assert_eq!(status, 403, "{body}");
    assert_eq!(seen(&e, "initialize").len(), 2);
    assert_eq!(seen(&e, "tools/call").len(), 1);
}
