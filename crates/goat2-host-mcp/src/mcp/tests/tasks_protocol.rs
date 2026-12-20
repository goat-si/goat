use super::*;

async fn post_tasks_rpc(
    client: &reqwest::Client,
    url: &str,
    token: &str,
    method: &str,
    params: Option<Value>,
    declare_tasks_capability: bool,
) -> Value {
    let caps = if declare_tasks_capability {
        json!({
            "extensions": {
                "io.modelcontextprotocol/tasks": {}
            }
        })
    } else {
        json!({})
    };
    let meta = json!({
        "io.modelcontextprotocol/protocolVersion": "2026-07-28",
        "io.modelcontextprotocol/clientCapabilities": caps,
    });
    let task_name = params
        .as_ref()
        .and_then(|p| p.get("taskId"))
        .and_then(Value::as_str)
        .map(str::to_owned);
    let params_val = match params {
        Some(Value::Object(mut obj)) => {
            obj.insert("_meta".to_owned(), meta);
            Value::Object(obj)
        }
        None => json!({ "_meta": meta }),
        Some(other) => other,
    };
    let mut req = client
        .post(url)
        .bearer_auth(token)
        .header("accept", "application/json, text/event-stream")
        .header("mcp-protocol-version", "2026-07-28")
        .header("mcp-method", method);
    if let Some(name) = task_name {
        req = req.header("mcp-name", name);
    }
    req.json(&json!({
        "jsonrpc": "2.0",
        "id": 1,
        "method": method,
        "params": params_val,
    }))
    .send()
    .await
    .expect("POST /mcp")
    .json()
    .await
    .expect("JSON-RPC body")
}

async fn spawn_test_mcp_server(host: Arc<Fake>) -> (String, tokio::task::JoinHandle<()>) {
    let app = router_with_challenge_store(
        host,
        Arc::new(crate::http_guard::McpChallengeStore::new()),
        false,
    );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let srv = tokio::spawn(async move {
        let _ = axum::serve(listener, app).await;
    });
    (format!("http://{addr}/mcp"), srv)
}

#[tokio::test]
async fn tasks_protocol_advertises_capability_and_gates_undeclared_clients() {
    let host = Arc::new(Fake::default());
    let (url, srv) = spawn_test_mcp_server(host).await;
    let client = reqwest::Client::new();

    let init: Value = client
        .post(&url)
        .bearer_auth("parent")
        .header("accept", "application/json, text/event-stream")
        .json(&json!({
            "jsonrpc": "2.0",
            "id": 1,
            "method": "initialize",
            "params": {
                "protocolVersion": "2026-07-28",
                "capabilities": {
                    "extensions": { "io.modelcontextprotocol/tasks": {} }
                },
                "clientInfo": { "name": "test", "version": "1" }
            }
        }))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert!(
        init["result"]["capabilities"]["extensions"]
            .get("io.modelcontextprotocol/tasks")
            .is_some(),
        "server must advertise io.modelcontextprotocol/tasks capability: {init}"
    );

    for (method, params) in [
        ("tasks/get", Some(json!({ "taskId": "child-1" }))),
        ("tasks/list", None),
        ("tasks/cancel", Some(json!({ "taskId": "child-1" }))),
        ("tasks/result", Some(json!({ "taskId": "child-1" }))),
        (
            "tasks/update",
            Some(json!({ "taskId": "child-1", "inputResponses": {} })),
        ),
    ] {
        let res = post_tasks_rpc(&client, &url, "parent", method, params, false).await;
        assert_eq!(
            res["error"]["code"],
            json!(-32021),
            "{method} without client tasks capability must return -32021, got: {res}"
        );
    }

    // Unknown custom methods still return -32601 Method Not Found.
    let unknown = post_tasks_rpc(&client, &url, "parent", "tasks/unknown", None, true).await;
    assert_eq!(unknown["error"]["code"], json!(-32601), "{unknown}");

    // Remote external MCP allowlist continues to exclude tasks/*.
    assert!(!REMOTE_MCP_ALLOWED_METHODS.contains(&"tasks/get"));
    assert!(!REMOTE_MCP_ALLOWED_METHODS.contains(&"tasks/list"));
    assert!(!REMOTE_MCP_ALLOWED_METHODS.contains(&"tasks/cancel"));
    assert!(!REMOTE_MCP_ALLOWED_METHODS.contains(&"tasks/result"));

    srv.abort();
}

#[tokio::test]
async fn tasks_protocol_status_lookup_result_unknown_codes_and_redaction() {
    let host = Arc::new(Fake::default());
    let leaked_secret = format!("{}_{}", "goat_mcp", "TaskSecretTokenAbcdef123456789012");
    {
        let mut reads = host.task_read_responses.lock().unwrap();
        reads.insert(
            ("parent".into(), "child-working".into()),
            SurfaceResult::ok(json!({
                "taskId": "child-working",
                "threadId": "child-working",
                "status": "running",
                "running": true,
                "card": { "updatedAt": "2026-12-20T12:00:00Z", "status": "running" },
                "lines": [{ "secret": "must-never-appear-in-tasks-get" }],
                "result": null
            })),
        );
        reads.insert(
            ("parent".into(), "child-needs-you".into()),
            SurfaceResult::ok(json!({
                "taskId": "child-needs-you",
                "threadId": "child-needs-you",
                "status": "needs_you",
                "running": false,
                "card": { "updatedAt": "2026-12-20T12:01:00Z", "status": "needs_you" },
                "result": null
            })),
        );
        reads.insert(
            ("parent".into(), "child-done".into()),
            SurfaceResult::ok(json!({
                "taskId": "child-done",
                "threadId": "child-done",
                "status": "idle",
                "running": false,
                "createdAt": "2026-12-20T11:55:00Z",
                "card": { "updatedAt": "2026-12-20T12:02:00Z", "status": "idle" },
                "result": {
                    "outcome": "completed",
                    "summary": format!("done with token {leaked_secret}")
                }
            })),
        );
        reads.insert(
            ("parent".into(), "child-missing".into()),
            SurfaceResult::err(
                ErrorCode::NotFound,
                "thread_not_found",
                "no such thread",
                false,
            ),
        );
        reads.insert(
            ("parent".into(), "foreign-task".into()),
            SurfaceResult::err(
                ErrorCode::PermissionDenied,
                "not_your_child",
                "a thread may only act on its own children",
                false,
            ),
        );
    }

    let (url, srv) = spawn_test_mcp_server(host).await;
    let client = reqwest::Client::new();

    // 1. Working task lookup
    let working = post_tasks_rpc(
        &client,
        &url,
        "parent",
        "tasks/get",
        Some(json!({ "taskId": "child-working" })),
        true,
    )
    .await;
    assert_eq!(working["result"]["taskId"], "child-working", "{working}");
    assert_eq!(working["result"]["status"], "working", "{working}");
    assert_eq!(working["result"]["createdAt"], "2026-12-20T12:00:00Z");
    assert_eq!(working["result"]["pollIntervalMs"], 2000);
    assert!(
        !working
            .to_string()
            .contains("must-never-appear-in-tasks-get"),
        "raw transcript lines must never leak in tasks/get: {working}"
    );

    // 2. NeedsYou maps to working (not input_required) so DetailedTask remains valid with fail-closed tasks/update.
    let needs_you = post_tasks_rpc(
        &client,
        &url,
        "parent",
        "tasks/get",
        Some(json!({ "taskId": "child-needs-you" })),
        true,
    )
    .await;
    assert_eq!(needs_you["result"]["status"], "working", "{needs_you}");

    // 3. Non-terminal tasks/result returns -32602.
    let non_term = post_tasks_rpc(
        &client,
        &url,
        "parent",
        "tasks/result",
        Some(json!({ "taskId": "child-working" })),
        true,
    )
    .await;
    assert_eq!(non_term["error"]["code"], json!(-32602), "{non_term}");

    // 4. Completed task lookup + tasks/result redacts client token secrets.
    let done = post_tasks_rpc(
        &client,
        &url,
        "parent",
        "tasks/get",
        Some(json!({ "taskId": "child-done" })),
        true,
    )
    .await;
    assert_eq!(done["result"]["status"], "completed", "{done}");
    assert_eq!(done["result"]["createdAt"], "2026-12-20T11:55:00Z");
    assert!(
        !done.to_string().contains(&leaked_secret),
        "secret leaked in tasks/get: {done}"
    );
    assert!(done.to_string().contains("[REDACTED]"), "{done}");

    let done_res = post_tasks_rpc(
        &client,
        &url,
        "parent",
        "tasks/result",
        Some(json!({ "taskId": "child-done" })),
        true,
    )
    .await;
    assert_eq!(done_res["result"]["taskId"], "child-done", "{done_res}");
    assert!(!done_res.to_string().contains(&leaked_secret), "{done_res}");
    assert!(done_res.to_string().contains("[REDACTED]"), "{done_res}");

    // 5. Unknown and foreign tasks return identical opaque -32602 (zero existence oracle).
    let missing = post_tasks_rpc(
        &client,
        &url,
        "parent",
        "tasks/get",
        Some(json!({ "taskId": "child-missing" })),
        true,
    )
    .await;
    let foreign = post_tasks_rpc(
        &client,
        &url,
        "parent",
        "tasks/get",
        Some(json!({ "taskId": "foreign-task" })),
        true,
    )
    .await;
    assert_eq!(missing["error"]["code"], json!(-32602), "{missing}");
    assert_eq!(foreign["error"]["code"], json!(-32602), "{foreign}");
    assert_eq!(missing["error"]["message"], foreign["error"]["message"]);

    // 6. tasks/update is uniformly fail-closed with -32602 without leaking existence.
    let upd = post_tasks_rpc(
        &client,
        &url,
        "parent",
        "tasks/update",
        Some(json!({ "taskId": "child-working", "inputResponses": {} })),
        true,
    )
    .await;
    assert_eq!(upd["error"]["code"], json!(-32602), "{upd}");

    srv.abort();
}

#[tokio::test]
async fn tasks_protocol_list_scoping_and_cancel_authorization() {
    let host = Arc::new(Fake::default());
    let outside_tok = format!("{}_{}", "goat_mcp", "OutsideTasksToken1234567890abcdef");
    host.outside_tokens.lock().unwrap().insert(
        outside_tok.clone(),
        crate::auth::ClientTokenGrant {
            token_id: "tok_outside_tasks".to_owned(),
            label: "Outside".to_owned(),
            mode: crate::auth::ClientTokenMode::FullAccess,
            scopes: vec![
                crate::auth::SCOPE_ORCHESTRATION_READ.to_owned(),
                crate::auth::SCOPE_ORCHESTRATION_OPERATE.to_owned(),
            ],
        },
    );
    {
        let mut lists = host.task_list_responses.lock().unwrap();
        lists.insert(
            "parent".into(),
            SurfaceResult::ok(json!({
                "tasks": [
                    {
                        "taskId": "child-of-parent",
                        "threadId": "child-of-parent",
                        "status": "running",
                        "running": true,
                        "createdAt": "2026-12-20T12:00:00Z",
                        "updatedAt": "2026-12-20T12:01:00Z"
                    }
                ]
            })),
        );
        lists.insert(
            "worker".into(),
            SurfaceResult::ok(json!({
                "tasks": [
                    {
                        "taskId": "child-of-worker",
                        "threadId": "child-of-worker",
                        "status": "idle",
                        "running": false,
                        "createdAt": "2026-12-20T12:00:00Z",
                        "updatedAt": "2026-12-20T12:02:00Z"
                    }
                ]
            })),
        );
    }
    {
        let mut cancels = host.task_cancel_responses.lock().unwrap();
        cancels.insert(
            ("parent".into(), "child-of-parent".into()),
            SurfaceResult::ok(json!({ "taskId": "child-of-parent", "cancelled": true })),
        );
        cancels.insert(
            ("parent".into(), "child-of-worker".into()),
            SurfaceResult::err(
                ErrorCode::PermissionDenied,
                "not_your_child",
                "a thread may only act on its own children",
                false,
            ),
        );
        cancels.insert(
            ("parent".into(), "child-needs-approval".into()),
            SurfaceResult::NeedsHuman {
                handoff: api::Handoff {
                    handoff_id: "req_1".into(),
                    approval: None,
                    kind: "approval".into(),
                    title: "Approve cancel".into(),
                    state: "pending".into(),
                    expires_at: None,
                    target_path: "task.cancel".into(),
                },
                next: None,
                cell_abort: None,
            },
        );
        cancels.insert(
            ("parent".into(), "child-cap-denied".into()),
            SurfaceResult::err(
                ErrorCode::PermissionDenied,
                "capability_denied",
                "missing cancel capability",
                false,
            ),
        );
    }

    let (url, srv) = spawn_test_mcp_server(host.clone()).await;
    let client = reqwest::Client::new();

    // 1. Scoped list: parent only sees child-of-parent; worker only sees child-of-worker.
    let parent_list = post_tasks_rpc(&client, &url, "parent", "tasks/list", None, true).await;
    assert_eq!(
        parent_list["result"]["tasks"].as_array().unwrap().len(),
        1,
        "{parent_list}"
    );
    assert_eq!(
        parent_list["result"]["tasks"][0]["taskId"],
        "child-of-parent"
    );

    let worker_list =
        post_tasks_rpc(&client, &url, "worker", "tasks/list", Some(json!({})), true).await;
    assert_eq!(
        worker_list["result"]["tasks"][0]["taskId"],
        "child-of-worker"
    );

    // 2. Malformed list params fail closed with -32602.
    let bad_limit = post_tasks_rpc(
        &client,
        &url,
        "parent",
        "tasks/list",
        Some(json!({ "limit": 0 })),
        true,
    )
    .await;
    assert_eq!(bad_limit["error"]["code"], json!(-32602), "{bad_limit}");
    let bad_cursor = post_tasks_rpc(
        &client,
        &url,
        "parent",
        "tasks/list",
        Some(json!({ "cursor": "" })),
        true,
    )
    .await;
    assert_eq!(bad_cursor["error"]["code"], json!(-32602), "{bad_cursor}");

    // 3. Outside MCP client token is rejected on ALL tasks/* methods.
    for (method, params) in [
        ("tasks/get", Some(json!({ "taskId": "child-of-parent" }))),
        ("tasks/list", None),
        ("tasks/cancel", Some(json!({ "taskId": "child-of-parent" }))),
        ("tasks/result", Some(json!({ "taskId": "child-of-parent" }))),
        (
            "tasks/update",
            Some(json!({ "taskId": "child-of-parent", "inputResponses": {} })),
        ),
    ] {
        let res = post_tasks_rpc(&client, &url, &outside_tok, method, params, true).await;
        assert_eq!(
            res["error"]["code"],
            json!(-32600),
            "outside client must be rejected on {method}: {res}"
        );
    }

    // 4. Authorized cancel succeeds on own child.
    let ok_cancel = post_tasks_rpc(
        &client,
        &url,
        "parent",
        "tasks/cancel",
        Some(json!({ "taskId": "child-of-parent" })),
        true,
    )
    .await;
    assert!(ok_cancel.get("error").is_none(), "{ok_cancel}");

    // 5. Foreign task cancel returns opaque -32602.
    let foreign_cancel = post_tasks_rpc(
        &client,
        &url,
        "parent",
        "tasks/cancel",
        Some(json!({ "taskId": "child-of-worker" })),
        true,
    )
    .await;
    assert_eq!(
        foreign_cancel["error"]["code"],
        json!(-32602),
        "{foreign_cancel}"
    );

    // 6. NeedsHuman and capability_denied fail closed with -32600.
    let approval_cancel = post_tasks_rpc(
        &client,
        &url,
        "parent",
        "tasks/cancel",
        Some(json!({ "taskId": "child-needs-approval" })),
        true,
    )
    .await;
    assert_eq!(
        approval_cancel["error"]["code"],
        json!(-32600),
        "{approval_cancel}"
    );

    let cap_cancel = post_tasks_rpc(
        &client,
        &url,
        "parent",
        "tasks/cancel",
        Some(json!({ "taskId": "child-cap-denied" })),
        true,
    )
    .await;
    assert_eq!(cap_cancel["error"]["code"], json!(-32600), "{cap_cancel}");

    // 7. Plan mode (both detectors) and brain fence block cancel without invoking host.task_cancel.
    let calls_before = host.task_cancel_calls.lock().unwrap().len();
    host.plan_mode_threads
        .lock()
        .unwrap()
        .insert("parent".into());
    let plan1 = post_tasks_rpc(
        &client,
        &url,
        "parent",
        "tasks/cancel",
        Some(json!({ "taskId": "child-of-parent" })),
        true,
    )
    .await;
    assert_eq!(plan1["error"]["code"], json!(-32600), "{plan1}");
    host.plan_mode_threads.lock().unwrap().clear();

    host.caller_plan_mode_threads
        .lock()
        .unwrap()
        .insert("parent".into());
    let plan2 = post_tasks_rpc(
        &client,
        &url,
        "parent",
        "tasks/cancel",
        Some(json!({ "taskId": "child-of-parent" })),
        true,
    )
    .await;
    assert_eq!(plan2["error"]["code"], json!(-32600), "{plan2}");
    host.caller_plan_mode_threads.lock().unwrap().clear();

    host.brain_fenced.store(true, Ordering::SeqCst);
    let fenced = post_tasks_rpc(
        &client,
        &url,
        "parent",
        "tasks/cancel",
        Some(json!({ "taskId": "child-of-parent" })),
        true,
    )
    .await;
    assert_eq!(fenced["error"]["code"], json!(-32600), "{fenced}");
    assert_eq!(
        host.task_cancel_calls.lock().unwrap().len(),
        calls_before,
        "Plan mode and brain fence must block before reaching host.task_cancel"
    );

    srv.abort();
}
