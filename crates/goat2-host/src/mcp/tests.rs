use super::*;
use async_trait::async_trait;
use goat2_contracts::{RunId, ThreadId, ThreadKind};
use std::sync::atomic::{AtomicUsize, Ordering};

#[derive(Default)]
struct Fake {
    calls: AtomicUsize,
    screen_calls: std::sync::Mutex<Vec<(api::Caller, goat2_contracts::ScreenRunRequest)>>,
    /// Some: keyed outcomes are kept under this dir (as the host's data dir).
    dir: Option<std::path::PathBuf>,
    /// Some: the host's own keyed store, asked on every keyed call (as Host::keys).
    keys: std::sync::Mutex<Option<keys::KeysHandle>>,
    /// thread.start settles its own key (as a P5-M operation producer would).
    settles_own: bool,
}
#[async_trait]
impl McpHost for Fake {
    fn data_dir(&self) -> Option<std::path::PathBuf> {
        self.dir.clone()
    }
    fn keys(&self) -> Option<keys::KeysHandle> {
        self.keys.lock().unwrap().clone()
    }
    fn settles_own_key(&self, path: &str) -> bool {
        self.settles_own && path == "thread.start"
    }
    fn grant(&self, token: &str) -> Option<McpGrant> {
        match token {
            "good" | "untrusted" | "inactive" | "stale-host" | "stale-process" => Some(McpGrant {
                thread_id: ThreadId::from(token),
                process_generation: 1,
                host_generation: 1,
                screen_capable: token != "untrusted",
            }),
            _ => None,
        }
    }
    async fn caller(&self, g: &McpGrant) -> Result<api::Caller, api::SurfaceError> {
        if let Some(reason) = match g.thread_id.as_str() {
            "stale-host" => Some("stale_host_generation"),
            "stale-process" => Some("stale_process_generation"),
            _ => None,
        } {
            return Err(api::SurfaceError::new(
                ErrorCode::Unauthenticated,
                reason,
                "Stale token",
                false,
            ));
        }
        if g.thread_id.as_str() == "inactive" {
            return Err(api::SurfaceError::new(
                ErrorCode::FailedPrecondition,
                "no_active_run",
                "No run",
                false,
            ));
        }
        Ok(api::Caller {
            thread_id: g.thread_id.clone(),
            run_id: RunId::from("run"),
            kind: ThreadKind::Worker,
            screen_capable: g.screen_capable,
        })
    }
    async fn screen_run(
        &self,
        caller: &api::Caller,
        args: goat2_contracts::ScreenRunRequest,
    ) -> SurfaceResult {
        self.screen_calls
            .lock()
            .unwrap()
            .push((caller.clone(), args));
        let mut error = api::SurfaceError::new(
            ErrorCode::Unavailable,
            "screen_runtime_not_ready",
            "No cell was created or run",
            false,
        );
        error.details = Some(json!({"nextStep":"Wait for the screen runtime"}));
        error.into()
    }
    async fn thread_start(&self, c: &api::Caller, a: api::ThreadStartArgs) -> SurfaceResult {
        if self.settles_own {
            if a.task == "parallel" {
                tokio::time::sleep(std::time::Duration::from_millis(100)).await;
            }
            return self.domain_thread_start(c, a);
        }
        let count = self.calls.fetch_add(1, Ordering::SeqCst);
        if a.task == "parallel" {
            tokio::time::sleep(std::time::Duration::from_millis(100)).await;
        }
        if a.task == "uncertain" {
            return SurfaceResult::err(ErrorCode::Internal, "append_failed", "Partly done", false);
        }
        if a.task == "refused" {
            return SurfaceResult::err(
                ErrorCode::FailedPrecondition,
                "not_empty",
                "Not empty",
                false,
            );
        }
        if a.task == "retry" && count == 0 {
            // A v1 reason that proves nothing ran (FAILURE_CLASSES provider_unavailable).
            return SurfaceResult::err(
                ErrorCode::Unavailable,
                "provider_unavailable",
                "No effect ran",
                true,
            );
        }
        SurfaceResult::ok(json!({"threadId":c.thread_id,"task":a.task}))
    }
    async fn thread_send(&self, _: &api::Caller, _: api::ThreadSendArgs) -> SurfaceResult {
        SurfaceResult::ok(json!({}))
    }
    async fn thread_read(&self, _: &api::Caller, _: api::ThreadReadArgs) -> SurfaceResult {
        SurfaceResult::ok(json!({}))
    }
    async fn thread_list(&self, _: &api::Caller, _: api::ThreadListArgs) -> SurfaceResult {
        SurfaceResult::ok(json!({}))
    }
    async fn thread_wait(&self, _: &api::Caller, _: api::ThreadWaitArgs) -> SurfaceResult {
        SurfaceResult::ok(json!({}))
    }
    async fn thread_stop(&self, _: &api::Caller, _: api::ThreadStopArgs) -> SurfaceResult {
        SurfaceResult::ok(json!({}))
    }
    async fn report_result(&self, _: &api::Caller, _: api::ReportResultArgs) -> SurfaceResult {
        SurfaceResult::ok(json!({}))
    }
    async fn user_send(&self, _: &api::Caller, _: api::UserSendArgs) -> SurfaceResult {
        SurfaceResult::ok(json!({}))
    }
    async fn request_ask(&self, _: &api::Caller, _: api::RequestAskArgs) -> SurfaceResult {
        SurfaceResult::ok(json!({}))
    }
    async fn html_render(&self, _: &api::Caller, a: api::HtmlRenderArgs) -> SurfaceResult {
        let n = self.calls.fetch_add(1, Ordering::SeqCst);
        SurfaceResult::ok(
            json!({"htmlRender":{"attachmentId":format!("html-{n}"),"title":a.title}}),
        )
    }
    async fn thread_organize(
        &self,
        _: &api::Caller,
        _: goat2_contracts::ThreadOrganizeInput,
    ) -> SurfaceResult {
        SurfaceResult::ok(json!({}))
    }
    async fn handoff_create(
        &self,
        _: &api::Caller,
        a: goat2_contracts::RequestSecretInput,
    ) -> SurfaceResult {
        self.calls.fetch_add(1, Ordering::SeqCst);
        SurfaceResult::NeedsHuman {
            handoff: api::Handoff {
                handoff_id: format!("sec_{}", a.client_request_id.as_deref().unwrap_or("1")),
                kind: "secret".into(),
                title: a.label,
                state: "open".into(),
                expires_at: None,
                target_path: "handoff.create".into(),
            },
            next: Some(api::NextCall {
                after: "input".into(),
                path: "handoff.create".into(),
                args: None,
            }),
        }
    }
    async fn handoff_withdraw(
        &self,
        _: &api::Caller,
        a: api::HandoffWithdrawArgs,
    ) -> SurfaceResult {
        self.calls.fetch_add(1, Ordering::SeqCst);
        SurfaceResult::ok(json!({
            "handoff": {
                "handoffId": a.handoff_id,
                "kind": "secret",
                "title": "secret",
                "state": "cancelled",
                "targetPath": "handoff.create",
            }
        }))
    }
}
impl Fake {
    /// thread.start as a domain that settles its own key: the first call is refused and
    /// released; later ones admit their accepted answer in the store (as P5-M's producers).
    fn domain_thread_start(&self, c: &api::Caller, a: api::ThreadStartArgs) -> SurfaceResult {
        let count = self.calls.fetch_add(1, Ordering::SeqCst);
        if a.task == "early" {
            // Refused before the domain touched the key (as a check that fails first).
            return SurfaceResult::err(
                ErrorCode::FailedPrecondition,
                "not_empty",
                "Refused before admission",
                false,
            );
        }
        let store = self.keys().unwrap().durable().unwrap().clone();
        let key = keys::key_for(
            c.thread_id.as_str(),
            "thread.start",
            a.client_request_id.as_deref().unwrap(),
        );
        if count == 0 {
            store.with_db(|db| store.release_in(db, &key)).unwrap();
            return SurfaceResult::err(
                ErrorCode::Unavailable,
                "provider_unavailable",
                "No effect ran",
                true,
            );
        }
        let accepted = SurfaceResult::ok(json!({"accepted": a.task}));
        store
            .with_db(|db| {
                let tx = db.transaction()?;
                let state = store.state_in(&tx, &key)?.expect("reserved by the router");
                assert_eq!((state.state.as_str(), state.this_boot), ("running", true));
                store.admit_in(&tx, &key, &accepted)?;
                tx.commit()
            })
            .unwrap();
        accepted
    }
}

async fn serve() -> (String, Arc<Fake>) {
    serve_with(None).await
}
async fn serve_with(dir: Option<std::path::PathBuf>) -> (String, Arc<Fake>) {
    let host = Arc::new(Fake {
        dir,
        ..Fake::default()
    });
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(axum::serve(listener, router(host.clone())).into_future());
    (format!("http://{addr}/mcp"), host)
}
async fn rpc(url: &str, token: &str, method: &str, params: Value) -> Value {
    let res = reqwest::Client::new()
        .post(url)
        .bearer_auth(token)
        .header("accept", "application/json, text/event-stream")
        .json(&json!({"jsonrpc":"2.0","id":1,"method":method,"params":params}))
        .send()
        .await
        .unwrap();
    let status = res.status();
    let text = res.text().await.unwrap();
    assert!(status.is_success(), "{status}: {text}");
    serde_json::from_str(&text).unwrap()
}
async fn call(url: &str, token: &str, name: &str, args: Value) -> Value {
    let r = rpc(
        url,
        token,
        "tools/call",
        json!({"name":name,"arguments":args}),
    )
    .await;
    let result = &r["result"];
    let value = result["structuredContent"].clone();
    assert_eq!(
        serde_json::from_str::<Value>(result["content"][0]["text"].as_str().unwrap()).unwrap(),
        value
    );
    assert_eq!(result["isError"], value["status"] == "error");
    value
}
#[tokio::test]
async fn http_surface_auth_and_dispatch() {
    let (url, host) = serve().await;
    let res = reqwest::Client::new()
        .post(&url)
        .bearer_auth("bad")
        .send()
        .await
        .unwrap();
    assert_eq!(res.status(), 401);
    let init=rpc(&url,"good","initialize",json!({"protocolVersion":"2025-03-26","capabilities":{},"clientInfo":{"name":"test","version":"1"}})).await;
    assert!(init.get("result").is_some(), "{init}");
    let list = rpc(&url, "good", "tools/list", json!({})).await;
    let names: Vec<_> = list["result"]["tools"]
        .as_array()
        .unwrap()
        .iter()
        .map(|t| t["name"].as_str().unwrap())
        .collect();
    assert_eq!(names, vec!["goat_describe", "goat_call", "goat_screen_run"]);
    assert_eq!(
        call(&url, "good", "goat_describe", json!({})).await["value"]["depth"],
        "surface"
    );
    assert_eq!(
        call(
            &url,
            "good",
            "goat_describe",
            json!({"path":"thread.start"})
        )
        .await["value"]["entry"]["name"],
        "goat_thread_start"
    );
    assert_eq!(
        call(
            &url,
            "good",
            "goat_describe",
            json!({"query":"thread.start"})
        )
        .await["value"]["mode"],
        "exact"
    );
    let bad = call(
        &url,
        "good",
        "goat_call",
        json!({"path":"thread.start","args":{}}),
    )
    .await;
    assert_eq!(bad["error"]["reason"], "invalid_params");
    assert!(
        bad["error"]["details"]["expectedSignature"]
            .as_str()
            .unwrap()
            .contains(":task")
    );
    let args = json!({"path":"thread.start","args":{"task":"one","clientRequestId":"x"}});
    let first = call(&url, "good", "goat_call", args.clone()).await;
    assert_eq!(first["value"]["threadId"], "good");
    assert_eq!(first, call(&url, "good", "goat_call", args).await);
    assert_eq!(host.calls.load(Ordering::SeqCst), 1);
    let conflict = call(
        &url,
        "good",
        "goat_call",
        json!({"path":"goat_thread_start","args":{"task":"two","clientRequestId":"x"}}),
    )
    .await;
    assert_eq!(conflict["error"]["reason"], "idempotency_mismatch");
    let refused = call(
        &url,
        "inactive",
        "goat_call",
        json!({"path":"thread.start","args":{"task":"one"}}),
    )
    .await;
    assert_eq!(refused["error"]["reason"], "no_active_run");
    assert_eq!(host.calls.load(Ordering::SeqCst), 1);
}

#[tokio::test]
async fn untrusted_engine_cannot_discover_or_call_screen_run() {
    let (url, host) = serve().await;
    let list = rpc(&url, "untrusted", "tools/list", json!({})).await;
    let names: Vec<_> = list["result"]["tools"]
        .as_array()
        .unwrap()
        .iter()
        .map(|t| t["name"].as_str().unwrap())
        .collect();
    assert_eq!(names, ["goat_describe", "goat_call"]);
    let search = call(
        &url,
        "untrusted",
        "goat_describe",
        json!({"query":"screen.run"}),
    )
    .await;
    assert!(
        search["value"]["entries"]
            .as_array()
            .unwrap()
            .iter()
            .all(|e| e["path"] != "screen.run")
    );
    for (name, args) in [
        ("goat_describe", json!({"paths":["screen.run"]})),
        (
            "goat_call",
            json!({"path":"surface.describe", "args":{"query":"screen.run"}}),
        ),
    ] {
        let result = call(&url, "untrusted", name, args).await;
        assert!(
            result["value"]["entries"]
                .as_array()
                .unwrap()
                .iter()
                .all(|e| e["path"] != "screen.run")
        );
    }
    for (name, args) in [
        ("goat_screen_run", json!({"code":"return 1"})),
        (
            "goat_screen_run",
            json!({"code":"SOURCE_CANARY", "invocationToken":"invalid"}),
        ),
        (
            "goat_call",
            json!({"path":"screen.run", "args":{"code":"return 1"}}),
        ),
        (
            "goat_call",
            json!({"path":"surface.call", "args":{"path":"screen.run", "args":{"code":"return 1"}}}),
        ),
    ] {
        let result = call(&url, "untrusted", name, args).await;
        assert_eq!(result["error"]["reason"], "screen_engine_not_ready");
    }
    assert!(host.screen_calls.lock().unwrap().is_empty());
}

#[tokio::test]
async fn screen_direct_and_nested_calls_share_admission_without_a_surface() {
    let (url, host) = serve().await;
    let args = json!({
        "code": "return 1",
        "reset": true,
        "title": "Inspect the page",
        "limits": {"callsPerCell": 3, "cellWallMs": 1000},
        "invocationToken": format!("scrnv1_{}", "A".repeat(43)),
    });
    let direct = call(&url, "good", "goat_screen_run", args.clone()).await;
    let nested = call(
        &url,
        "good",
        "goat_call",
        json!({"path":"screen.run", "args":args}),
    )
    .await;
    assert_eq!(direct, nested);
    assert_eq!(direct["error"]["code"], "unavailable");
    assert_eq!(direct["error"]["reason"], "screen_runtime_not_ready");
    assert!(direct["error"]["details"]["nextStep"].as_str().is_some());
    {
        let seen = host.screen_calls.lock().unwrap();
        assert_eq!(seen.len(), 2);
        assert_eq!(seen[0], seen[1]);
    }

    for bad in [
        json!({}),
        json!({"code":"x", "clientRequestId":"id"}),
        json!({"code":"x", "limits":{"callsPerCell":17}}),
        json!({"code":"x", "limits":{"unknown":1}}),
        json!({"code":"x", "invocationToken":"wrong"}),
        json!({"code":"a".repeat(65537)}),
        json!({"code":"x", "UNKNOWN_CANARY":true}),
        json!({"code":"SOURCE_CANARY", "title":"TITLE_CANARY\n", "invocationToken":"TOKEN_CANARY"}),
    ] {
        for direct in [true, false] {
            let (name, payload) = if direct {
                ("goat_screen_run", bad.clone())
            } else {
                ("goat_call", json!({"path":"screen.run", "args":bad}))
            };
            let answer = call(&url, "good", name, payload).await;
            assert_eq!(answer["error"]["reason"], "invalid_params");
            assert_eq!(answer["error"]["message"], "invalid screen run arguments");
            for canary in [
                "UNKNOWN_CANARY",
                "SOURCE_CANARY",
                "TITLE_CANARY",
                "TOKEN_CANARY",
            ] {
                assert!(!answer.to_string().contains(canary));
            }
        }
    }
    for (token, reason) in [
        ("inactive", "no_active_run"),
        ("stale-host", "stale_host_generation"),
        ("stale-process", "stale_process_generation"),
    ] {
        for direct in [true, false] {
            let (name, payload) = if direct {
                ("goat_screen_run", json!({"code":"return 1"}))
            } else {
                (
                    "goat_call",
                    json!({"path":"screen.run", "args":{"code":"return 1"}}),
                )
            };
            assert_eq!(
                call(&url, token, name, payload).await["error"]["reason"],
                reason
            );
        }
    }
    for auth in [None, Some("wrong")] {
        let mut request = reqwest::Client::new().post(&url).json(&json!({
            "jsonrpc":"2.0", "id":1, "method":"tools/call",
            "params":{"name":"goat_screen_run", "arguments":{"code":"return 1"}}
        }));
        if let Some(token) = auth {
            request = request.bearer_auth(token);
        }
        assert_eq!(request.send().await.unwrap().status(), 401);
    }
    assert_eq!(host.screen_calls.lock().unwrap().len(), 2);
}

#[tokio::test]
async fn real_host_screen_not_ready_does_not_record_a_cell_or_key() {
    use crate::{
        core::{Host, HostOptions},
        engine::fake::{FakeEngine, FakeScript},
        stall::StallRecorder,
        store::LaneAStore,
    };
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path();
    let (store, _) = LaneAStore::open(path).unwrap();
    let host = Arc::new(
        Host::open(
            HostOptions::new(path.to_path_buf(), 7, "ui".into(), "/tmp".into()),
            Arc::new(store),
            Arc::new(FakeEngine::new(FakeScript::default())),
            StallRecorder::open(path).unwrap(),
        )
        .unwrap(),
    );
    let thread = ThreadId::from("screen-test-thread");
    let run = RunId::from("screen-test-run");
    host.runtime_update(&thread, |rt| {
        rt.kind = Some(ThreadKind::User);
        rt.process_generation = 3;
        rt.session_alive = true;
        rt.active_run = Some(run.clone());
    });
    let bearer = host.issue_token(&thread, 3, true);
    let grant = host.grant(&bearer).unwrap();
    let caller = host.caller(&grant).await.unwrap();
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    tokio::spawn(axum::serve(listener, router(host.clone())).into_future());
    let url = format!("http://{address}/mcp");
    let args = json!({"code":"CELL_CANARY", "title":"TITLE_CANARY", "invocationToken":format!("scrnv1_{}", "A".repeat(43))});
    let direct = call(&url, &bearer, "goat_screen_run", args.clone()).await;
    let nested = call(
        &url,
        &bearer,
        "goat_call",
        json!({"path":"screen.run", "args":args.clone()}),
    )
    .await;
    assert_eq!(direct, nested);
    assert_eq!(direct["error"]["code"], "unavailable");
    assert_eq!(direct["error"]["reason"], "screen_runtime_not_ready");
    assert_eq!(direct["error"]["retryable"], false);
    assert!(direct["error"]["details"]["nextStep"].as_str().is_some());
    assert!(!direct.to_string().contains("CANARY"));
    assert!(!path.join("threads").join(thread.as_str()).exists());
    let db_path = path.join("mcp-keys/mcp-keys.sqlite");
    let db = rusqlite::Connection::open(&db_path).unwrap();
    let rows: i64 = db
        .query_row("SELECT count(*) FROM mcp_keys", [], |row| row.get(0))
        .unwrap();
    assert_eq!(rows, 0);
    for file in [
        db_path.clone(),
        db_path.with_file_name("mcp-keys.sqlite-wal"),
    ] {
        if file.exists() {
            let bytes = std::fs::read(file).unwrap();
            for canary in [
                "CELL_CANARY",
                "TITLE_CANARY",
                args["invocationToken"].as_str().unwrap(),
            ] {
                assert!(
                    !bytes
                        .windows(canary.len())
                        .any(|part| part == canary.as_bytes())
                );
            }
        }
    }
    host.runtime_update(&thread, |rt| rt.active_run = None);
    let result = host
        .screen_run(&caller, serde_json::from_value(args).unwrap())
        .await;
    let value = serde_json::to_value(result).unwrap();
    assert_eq!(value["error"]["reason"], "no_active_run");
    assert_eq!(
        call(&url, &bearer, "goat_screen_run", json!({"code":"x"})).await["error"]["reason"],
        "no_active_run"
    );
    host.runtime_update(&thread, |rt| rt.process_generation = 4);
    assert_eq!(
        call(&url, &bearer, "goat_screen_run", json!({"code":"x"})).await["error"]["reason"],
        "stale_process_generation"
    );
}
#[test]
fn registry_rules_and_examples() {
    for e in registry() {
        assert!(e["description"].as_str().unwrap().chars().count() <= 400);
        if e["effect"] != "read" {
            assert!(e.get("idempotency").is_some() || e.get("idempotencyReason").is_some())
        }
        for example in e["examples"].as_array().unwrap() {
            let a = example["args"].clone();
            let decoded: Result<(), _> = match e["path"].as_str().unwrap() {
                "thread.start" => serde_json::from_value::<api::ThreadStartArgs>(a).map(|_| ()),
                "thread.send" => serde_json::from_value::<api::ThreadSendArgs>(a).map(|_| ()),
                "thread.read" => serde_json::from_value::<api::ThreadReadArgs>(a).map(|_| ()),
                "thread.list" => serde_json::from_value::<api::ThreadListArgs>(a).map(|_| ()),
                "thread.wait" => serde_json::from_value::<api::ThreadWaitArgs>(a).map(|_| ()),
                "thread.stop" => serde_json::from_value::<api::ThreadStopArgs>(a).map(|_| ()),
                "thread.report_result" => {
                    serde_json::from_value::<api::ReportResultArgs>(a).map(|_| ())
                }
                "user.send" => serde_json::from_value::<api::UserSendArgs>(a).map(|_| ()),
                "request.ask" => serde_json::from_value::<api::RequestAskArgs>(a).map(|_| ()),
                "screen.run" => {
                    serde_json::from_value::<goat2_contracts::ScreenRunRequest>(a).map(|_| ())
                }
                "html.render" => serde_json::from_value::<api::HtmlRenderArgs>(a)
                    .map(|a| assert_eq!(a.check(), Ok(()))),
                "handoff.create" => {
                    serde_json::from_value::<goat2_contracts::RequestSecretInput>(a).map(|_| ())
                }
                "handoff.withdraw" => {
                    serde_json::from_value::<api::HandoffWithdrawArgs>(a).map(|_| ())
                }
                _ => Ok(()),
            };
            assert!(decoded.is_ok(), "{}: {decoded:?}", e["path"]);
        }
    }
}

#[test]
fn registry_schema_fields_match_structs() {
    fn fields<T: serde::de::DeserializeOwned + serde::Serialize>(e: &Value) {
        let value: T = serde_json::from_value(e["examples"][0]["args"].clone()).unwrap();
        let serialized = serde_json::to_value(value).unwrap();
        let actual: std::collections::BTreeSet<_> =
            serialized.as_object().unwrap().keys().cloned().collect();
        let expected: std::collections::BTreeSet<_> = e["inputSchema"]["properties"]
            .as_object()
            .unwrap()
            .keys()
            .cloned()
            .collect();
        assert_eq!(actual, expected, "{}", e["path"]);
    }
    for e in registry() {
        match e["path"].as_str().unwrap() {
            "thread.start" => fields::<api::ThreadStartArgs>(e),
            "thread.send" => fields::<api::ThreadSendArgs>(e),
            "thread.read" => fields::<api::ThreadReadArgs>(e),
            "thread.list" => fields::<api::ThreadListArgs>(e),
            "thread.wait" => fields::<api::ThreadWaitArgs>(e),
            "thread.stop" => fields::<api::ThreadStopArgs>(e),
            "thread.report_result" => fields::<api::ReportResultArgs>(e),
            "user.send" => fields::<api::UserSendArgs>(e),
            "request.ask" => fields::<api::RequestAskArgs>(e),
            "html.render" => fields::<api::HtmlRenderArgs>(e),
            "handoff.withdraw" => fields::<api::HandoffWithdrawArgs>(e),
            "handoff.create" => {
                let full = json!({
                    "kind": "login",
                    "label": "GitHub",
                    "reason": "Sign in",
                    "placeholder": "ghp_...",
                    "delivery": "secretRef",
                    "origin": "https://github.com",
                    "timeoutMs": 60000,
                    "clientRequestId": "k1",
                    "wait": false
                });
                let value: goat2_contracts::RequestSecretInput =
                    serde_json::from_value(full).unwrap();
                let serialized = serde_json::to_value(value).unwrap();
                let actual: std::collections::BTreeSet<_> =
                    serialized.as_object().unwrap().keys().cloned().collect();
                let expected: std::collections::BTreeSet<_> = e["inputSchema"]["properties"]
                    .as_object()
                    .unwrap()
                    .keys()
                    .cloned()
                    .collect();
                assert_eq!(actual, expected, "handoff.create");
            }
            _ => (),
        }
    }
}

#[tokio::test]
async fn concurrent_reservations_and_retryable_release() {
    let (url, host) = serve().await;
    let args = json!({"path":"thread.start","args":{"task":"parallel","clientRequestId":"same"}});
    let (a, b) = tokio::join!(
        call(&url, "good", "goat_call", args.clone()),
        call(&url, "good", "goat_call", args)
    );
    assert_eq!(a, b);
    assert_eq!(a["status"], "ok");
    assert_eq!(host.calls.load(Ordering::SeqCst), 1);
    let (url, host) = serve().await;
    let args = json!({"path":"thread.start","args":{"task":"retry","clientRequestId":"again"}});
    assert_eq!(
        call(&url, "good", "goat_call", args.clone()).await["error"]["retryable"],
        true
    );
    assert_eq!(call(&url, "good", "goat_call", args).await["status"], "ok");
    assert_eq!(host.calls.load(Ordering::SeqCst), 2);
}

#[tokio::test]
async fn discovery_pages_and_method_authentication() {
    let (url, _) = serve().await;
    let client = reqwest::Client::new();
    for response in [
        client.get(&url).bearer_auth("bad").send().await.unwrap(),
        client.delete(&url).bearer_auth("bad").send().await.unwrap(),
    ] {
        assert_eq!(response.status(), 401);
    }
    let first = call(
        &url,
        "good",
        "goat_describe",
        json!({"query":"thread","limit":1}),
    )
    .await;
    assert_eq!(first["value"]["truncated"], true);
    let cursor = first["value"]["nextCursor"].as_str().unwrap();
    let second = call(
        &url,
        "good",
        "goat_describe",
        json!({"query":"thread","limit":1,"cursor":cursor}),
    )
    .await;
    assert_ne!(
        first["value"]["entries"][0]["path"],
        second["value"]["entries"][0]["path"]
    );
    let stale = call(
        &url,
        "good",
        "goat_describe",
        json!({"query":"other","cursor":cursor}),
    )
    .await;
    assert_eq!(stale["error"]["reason"], "invalid_params");
    let paths = call(
        &url,
        "good",
        "goat_describe",
        json!({"paths":["thread.start","thread.missing"]}),
    )
    .await;
    assert_eq!(paths["value"]["entries"][0]["path"], "thread.start");
    assert_eq!(paths["value"]["missing"][0]["path"], "thread.missing");
    assert!(
        !paths["value"]["missing"][0]["nearest"]
            .as_array()
            .unwrap()
            .is_empty()
    );
}

/// Lane E item from P5-P's review (v1 ToolAdmission.ts): a keyed call's outcome, a refusal too,
/// is replayed after a host restart instead of running again; other arguments under the key are
/// a conflict; a retryable error releases the key durably as well.
#[cfg(not(windows))] // keyed outcomes are memory-only on Windows (lane E)
#[tokio::test]
async fn keyed_outcomes_survive_a_restart() {
    let dir = tempfile::tempdir().unwrap();
    let (url, first) = serve_with(Some(dir.path().to_path_buf())).await;
    // This fake's "retry" fails (retryable, nothing ran) only on its first call.
    let released = json!({"path":"thread.start","args":{"task":"retry","clientRequestId":"k2"}});
    let r = call(&url, "good", "goat_call", released.clone()).await;
    assert_eq!(r["error"]["reason"], "provider_unavailable");
    let refused = json!({"path":"thread.start","args":{"task":"refused","clientRequestId":"k1"}});
    let r = call(&url, "good", "goat_call", refused.clone()).await;
    assert_eq!(r["error"]["reason"], "not_empty");
    assert_eq!(first.calls.load(Ordering::SeqCst), 2);

    // A restarted host: a new router (new start) on the same data dir.
    let (url, second) = serve_with(Some(dir.path().to_path_buf())).await;
    let r = call(&url, "good", "goat_call", refused).await;
    assert_eq!(r["error"]["reason"], "not_empty", "{r}");
    assert_eq!(
        second.calls.load(Ordering::SeqCst),
        0,
        "replayed, not run again"
    );
    let other = json!({"path":"thread.start","args":{"task":"else","clientRequestId":"k1"}});
    let r = call(&url, "good", "goat_call", other).await;
    assert_eq!(r["error"]["reason"], "idempotency_mismatch", "{r}");
    // The released key runs again (this fake succeeds from its second call on).
    second.calls.store(1, Ordering::SeqCst);
    let r = call(&url, "good", "goat_call", released).await;
    assert_eq!(r["status"], "ok", "{r}");
}

/// Review P1: a host with a data dir whose store cannot be opened refuses keyed calls (nothing
/// runs) instead of running them unrecorded.
#[cfg(not(windows))] // keyed outcomes are memory-only on Windows (lane E)
#[tokio::test]
async fn an_unavailable_keyed_store_refuses_keyed_calls() {
    let dir = tempfile::tempdir().unwrap();
    // A file where the data dir should be: the store cannot be created under it.
    let not_a_dir = dir.path().join("file");
    std::fs::write(&not_a_dir, b"x").unwrap();
    let (url, host) = serve_with(Some(not_a_dir)).await;
    let keyed = json!({"path":"thread.start","args":{"task":"one","clientRequestId":"k"}});
    let r = call(&url, "good", "goat_call", keyed).await;
    assert_eq!(r["error"]["reason"], "storage_failed", "{r}");
    assert_eq!(r["error"]["retryable"], true);
    assert_eq!(host.calls.load(Ordering::SeqCst), 0, "nothing ran");
}

/// A path whose handler settles its own key: the router reserves it but writes no settlement
/// (the row stays as the domain left it); retries read the store (the admitted answer, then the
/// domain's final settlement), and a refusal before the domain took the key is settled by the
/// router.
#[cfg(not(windows))] // keyed outcomes are memory-only on Windows (lane E)
#[tokio::test]
async fn a_path_that_settles_its_own_key_is_not_settled_by_the_router() {
    let dir = tempfile::tempdir().unwrap();
    let host = Arc::new(Fake {
        settles_own: true,
        ..Fake::default()
    });
    *host.keys.lock().unwrap() = Some(keys::open_handle(Some(dir.path().to_path_buf())));
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}/mcp", listener.local_addr().unwrap());
    tokio::spawn(axum::serve(listener, router(host.clone())).into_future());
    let keyed = |task: &str, id: &str| json!({"path":"thread.start","args":{"task":task,"clientRequestId":id}});
    let store = host.keys().unwrap().durable().unwrap().clone();
    // Refused and released by the domain: the key runs again.
    let failed = call(&url, "good", "goat_call", keyed("op", "r")).await;
    assert_eq!(
        failed["error"]["reason"], "provider_unavailable",
        "{failed}"
    );
    let retried = call(&url, "good", "goat_call", keyed("op", "r")).await;
    assert_eq!(retried["status"], "ok", "ran again: {retried}");
    // Admitted: the router settled nothing, and a retry replays the accepted answer from the store.
    let k = keys::key_for("good", "thread.start", "r");
    let row = store.with_db(|db| store.state_in(db, &k)).unwrap().unwrap();
    assert_eq!(
        row.state, "admitted",
        "the domain's admission, not a router settlement"
    );
    let again = call(&url, "good", "goat_call", keyed("op", "r")).await;
    assert_eq!(again, retried, "replayed from the store");
    assert_eq!(host.calls.load(Ordering::SeqCst), 2);
    // The domain completes later: retries now read the final answer, never the accepted one.
    store
        .with_db(|db| {
            store.complete_in(
                db,
                &k,
                &SurfaceResult::ok(json!({"final": true})),
                keys::now_ms(),
            )
        })
        .unwrap();
    let done = call(&url, "good", "goat_call", keyed("op", "r")).await;
    assert_eq!(done["value"]["final"], true, "{done}");
    // Or settles it unknown: retries read outcome_unknown.
    let u = call(&url, "good", "goat_call", keyed("op", "u")).await;
    assert_eq!(u["status"], "ok");
    store
        .with_db(|db| store.unknown_in(db, &keys::key_for("good", "thread.start", "u")))
        .unwrap();
    let unknown = call(&url, "good", "goat_call", keyed("op", "u")).await;
    assert_eq!(unknown["error"]["reason"], "outcome_unknown", "{unknown}");
    // Refused before the domain took the key: the router settles the row it reserved (a
    // non-retryable refusal is kept), so nothing is left running (review P2).
    let refused = call(&url, "good", "goat_call", keyed("early", "early")).await;
    assert_eq!(refused["error"]["reason"], "not_empty", "{refused}");
    let row = store
        .with_db(|db| store.state_in(db, &keys::key_for("good", "thread.start", "early")))
        .unwrap()
        .expect("kept");
    assert_eq!(row.state, "completed");
    let replayed = call(&url, "good", "goat_call", keyed("early", "early")).await;
    assert_eq!(replayed, refused, "the refusal replays");
}

/// P5-M review: when the router cannot confirm the key's state after a self-settling handler
/// (the store fails), every waiter gets outcome_unknown, never the handler's accepted answer,
/// and the key is not run again.
#[cfg(not(windows))] // keyed outcomes are memory-only on Windows (lane E)
#[tokio::test]
async fn an_unconfirmed_self_settled_key_answers_unknown_to_every_waiter() {
    let dir = tempfile::tempdir().unwrap();
    let host = Arc::new(Fake {
        settles_own: true,
        ..Fake::default()
    });
    *host.keys.lock().unwrap() = Some(keys::open_handle(Some(dir.path().to_path_buf())));
    // The fake fails its first call: spend it on another key first.
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}/mcp", listener.local_addr().unwrap());
    tokio::spawn(axum::serve(listener, router(host.clone())).into_future());
    let keyed = |task: &str, id: &str| json!({"path":"thread.start","args":{"task":task,"clientRequestId":id}});
    let _ = call(&url, "good", "goat_call", keyed("warm", "warm")).await;
    let store = host.keys().unwrap().durable().unwrap().clone();
    // The handler's admission (1st with_db) commits; the router's confirmation (2nd) fails.
    store
        .fail_with_db
        .store(2, std::sync::atomic::Ordering::SeqCst);
    let (a, b) = tokio::join!(
        call(&url, "good", "goat_call", keyed("parallel", "p")),
        call(&url, "good", "goat_call", keyed("parallel", "p")),
    );
    assert_eq!(a["error"]["reason"], "outcome_unknown", "{a}");
    assert_eq!(b["error"]["reason"], "outcome_unknown", "{b}");
    let calls = host.calls.load(Ordering::SeqCst);
    // A retry never runs it again (the admitted row replays its answer in this start).
    let retry = call(&url, "good", "goat_call", keyed("parallel", "p")).await;
    assert_eq!(
        host.calls.load(Ordering::SeqCst),
        calls,
        "not run again: {retry}"
    );
}

/// Keys-domains review P2: the router asks the host for its store on every keyed call, so a
/// store that opens after the router was built is used (the host reopens an unavailable one).
#[cfg(not(windows))] // keyed outcomes are memory-only on Windows (lane E)
#[tokio::test]
async fn the_router_uses_the_hosts_store_once_it_opens() {
    let (url, host) = serve().await;
    *host.keys.lock().unwrap() = Some(keys::KeysHandle(keys::Keys::Unavailable));
    let keyed =
        |id: &str| json!({"path":"thread.start","args":{"task":"one","clientRequestId":id}});
    let r = call(&url, "good", "goat_call", keyed("k")).await;
    assert_eq!(r["error"]["reason"], "storage_failed", "{r}");
    assert_eq!(host.calls.load(Ordering::SeqCst), 0, "nothing ran");
    let dir = tempfile::tempdir().unwrap();
    *host.keys.lock().unwrap() = Some(keys::open_handle(Some(dir.path().to_path_buf())));
    let r = call(&url, "good", "goat_call", keyed("k")).await;
    assert_eq!(r["status"], "ok", "{r}");
    assert_eq!(host.calls.load(Ordering::SeqCst), 1);
    assert!(
        dir.path().join("mcp-keys").join("mcp-keys.sqlite").exists(),
        "kept durably"
    );
}

/// Review r2 P1 (v1 settlementOf): an internal failure that may have had effects keeps its key
/// as unknown, never as a replayable or expiring outcome.
#[cfg(not(windows))] // keyed outcomes are memory-only on Windows (lane E)
#[tokio::test]
async fn an_uncertain_failure_keeps_its_key_as_unknown() {
    let dir = tempfile::tempdir().unwrap();
    let (url, _first) = serve_with(Some(dir.path().to_path_buf())).await;
    let uncertain =
        json!({"path":"thread.start","args":{"task":"uncertain","clientRequestId":"u"}});
    let r = call(&url, "good", "goat_call", uncertain.clone()).await;
    assert_eq!(
        r["error"]["reason"], "append_failed",
        "the caller hears the outcome"
    );
    let (url, second) = serve_with(Some(dir.path().to_path_buf())).await;
    let r = call(&url, "good", "goat_call", uncertain).await;
    assert_eq!(r["error"]["reason"], "outcome_unknown", "{r}");
    assert_eq!(second.calls.load(Ordering::SeqCst), 0);
}

/// Owner (gaps row E2-MCPKEYS): settlement follows v1 nothingRan, not `retryable`.
#[test]
fn settlement_follows_v1_failure_classes() {
    let err = |code, reason: &str, retryable| SurfaceResult::err(code, reason, "x", retryable);
    let cases = [
        // v1 rows
        (
            err(ErrorCode::Unavailable, "provider_unavailable", true),
            Settle::Release,
        ),
        (
            err(ErrorCode::Unavailable, "host_unavailable", true),
            Settle::Unknown,
        ),
        (
            err(ErrorCode::FailedPrecondition, "provider_cli_missing", false),
            Settle::Release,
        ),
        (
            err(ErrorCode::NotFound, "thread_not_found", false),
            Settle::Complete,
        ),
        (
            err(ErrorCode::UnknownOutcome, "outcome_unknown", false),
            Settle::Unknown,
        ),
        // GOAT 2 rows
        // html.render gave up before anything was kept: a keyed retry runs again.
        (
            err(ErrorCode::Timeout, "render_timeout", true),
            Settle::Release,
        ),
        (
            err(ErrorCode::ResourceExhausted, "child_budget", true),
            Settle::Release,
        ),
        (
            err(ErrorCode::Unavailable, "log_unreadable", true),
            Settle::Release,
        ),
        // Unknown reasons: the code alone proves nothing ran for no failure, whatever retryable says.
        (
            err(ErrorCode::Internal, "append_failed", false),
            Settle::Unknown,
        ),
        (
            err(ErrorCode::Unavailable, "something_new", true),
            Settle::Unknown,
        ),
        (
            err(ErrorCode::FailedPrecondition, "not_empty", false),
            Settle::Complete,
        ),
        (SurfaceResult::ok(json!({})), Settle::Complete),
    ];
    for (result, want) in cases {
        assert!(settlement(&result) == want, "{result:?}");
    }
}

/// Final review P2: without a durable store (Windows, or a failed write), an uncertain outcome
/// still answers outcome_unknown to later retries in this start; the first caller hears it.
#[tokio::test]
async fn an_uncertain_failure_replays_as_unknown_in_memory_too() {
    let (url, host) = serve().await;
    let uncertain =
        json!({"path":"thread.start","args":{"task":"uncertain","clientRequestId":"m"}});
    let r = call(&url, "good", "goat_call", uncertain.clone()).await;
    assert_eq!(r["error"]["reason"], "append_failed");
    let r = call(&url, "good", "goat_call", uncertain).await;
    assert_eq!(r["error"]["reason"], "outcome_unknown", "{r}");
    assert_eq!(host.calls.load(Ordering::SeqCst), 1);
}

#[tokio::test]
async fn handoff_create_and_withdraw_describe_and_dispatch() {
    let (url, host) = serve().await;
    // goat_describe resolves path, canonical v1 name, and the goat_handoff_create alias
    // referenced by secrets/requests.rs.
    for target in ["handoff.create", "request_secret", "goat_handoff_create"] {
        let described = call(&url, "good", "goat_describe", json!({"path": target})).await;
        assert_eq!(described["status"], "ok", "{target}: {described}");
        assert_eq!(described["value"]["entry"]["path"], "handoff.create");
        assert_eq!(described["value"]["entry"]["name"], "request_secret");
    }
    let query = call(
        &url,
        "good",
        "goat_describe",
        json!({"query": "goat_handoff_create"}),
    )
    .await;
    assert_eq!(query["value"]["mode"], "exact", "{query}");
    assert_eq!(query["value"]["entries"][0]["path"], "handoff.create");

    for target in ["handoff.withdraw", "goat_handoff_withdraw"] {
        let described = call(&url, "good", "goat_describe", json!({"path": target})).await;
        assert_eq!(described["status"], "ok", "{target}: {described}");
        assert_eq!(described["value"]["entry"]["path"], "handoff.withdraw");
        assert_eq!(described["value"]["entry"]["name"], "goat_handoff_withdraw");
    }

    // Invalid params are refused with expectedSignature before dispatch.
    let bad = call(
        &url,
        "good",
        "goat_call",
        json!({"path": "goat_handoff_create", "args": {"label": "Only label"}}),
    )
    .await;
    assert_eq!(bad["error"]["reason"], "invalid_params");
    assert!(
        bad["error"]["details"]["expectedSignature"]
            .as_str()
            .unwrap()
            .contains(":reason")
    );
    assert_eq!(host.calls.load(Ordering::SeqCst), 0);

    // Calling via alias dispatches to handoff_create and returns needs_human.
    let created = call(
        &url,
        "good",
        "goat_call",
        json!({
            "path": "goat_handoff_create",
            "args": {
                "label": "GitHub webhook secret",
                "reason": "Signs webhook payloads.",
                "clientRequestId": "wh-1",
                "wait": false
            }
        }),
    )
    .await;
    assert_eq!(created["status"], "needs_human", "{created}");
    assert_eq!(created["handoff"]["handoffId"], "sec_wh-1");
    assert_eq!(created["handoff"]["kind"], "secret");
    assert_eq!(created["handoff"]["targetPath"], "handoff.create");

    // Domain idempotency: a repeat with the same clientRequestId reaches the host again
    // (rather than being frozen in the key cache) so it can collect a resolved answer.
    let repeat = call(
        &url,
        "good",
        "goat_call",
        json!({
            "path": "handoff.create",
            "args": {
                "label": "GitHub webhook secret",
                "reason": "Signs webhook payloads.",
                "clientRequestId": "wh-1",
                "wait": false
            }
        }),
    )
    .await;
    assert_eq!(repeat["status"], "needs_human", "{repeat}");
    assert_eq!(host.calls.load(Ordering::SeqCst), 2);

    // Withdraw dispatches cleanly.
    let withdrawn = call(
        &url,
        "good",
        "goat_call",
        json!({"path": "handoff.withdraw", "args": {"handoffId": "sec_wh-1"}}),
    )
    .await;
    assert_eq!(withdrawn["status"], "ok", "{withdrawn}");
    assert_eq!(withdrawn["value"]["handoff"]["handoffId"], "sec_wh-1");
    assert_eq!(withdrawn["value"]["handoff"]["state"], "cancelled");
    assert_eq!(host.calls.load(Ordering::SeqCst), 3);
}
