//! The opt-in that lets Aside's one registered goat2 MCP server act as the running Aside thread: whole host, real HTTP
//! `/mcp`, a client token as Aside has it.

// Links goat2-host-testkit: its pre-main constructor runs every git of this binary with the test config.
use goat2_host_testkit as _;

use std::collections::BTreeMap;
use std::sync::Arc;
use std::time::{Duration, Instant};

use goat2_contracts::{
    ClientFrame, ContentStreamKind, EngineDriver, InputMode, ItemId, ModelSelection,
    ProviderConfigPatch, RuntimeMode, ThreadId, ThreadKind,
};
use goat2_host::api::{McpHost, WsHost};
use goat2_host::auth::{
    ClientTokenMode, CreateClientTokenRequest, SCOPE_ORCHESTRATION_OPERATE,
    SCOPE_ORCHESTRATION_READ,
};
use goat2_host::core::{Host, HostOptions};
use goat2_host::engine::EngineFactory;
use goat2_host::engine::fake::{FakeCall, FakeEngine, FakeScript};
use goat2_host::stall::StallRecorder;
use goat2_host::store::LaneAStore;
use goat2_host_mcp_dispatch::{McpDispatch, McpSurface};
use serde_json::{Value, json};

struct Rig {
    host: Host,
    aside: FakeEngine,
    codex: FakeEngine,
    url: String,
    http: reqwest::Client,
    dir: tempfile::TempDir,
}

async fn eventually(what: &str, f: impl Fn() -> bool) {
    let start = Instant::now();
    while !f() {
        assert!(
            start.elapsed() < Duration::from_secs(15),
            "timed out: {what}"
        );
        // discipline-allow: test-fixed-sleep bounded poll (15 s cap) of host state; no fake child or deadline under test
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
}

fn engine(driver: EngineDriver) -> FakeEngine {
    let fake = FakeEngine::new(FakeScript {
        auto_finish: false,
        ..FakeScript::default()
    });
    fake.set_driver(driver);
    fake
}

impl Rig {
    async fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().to_path_buf();
        let cwd = path.join("work");
        std::fs::create_dir_all(&cwd).unwrap();
        let options = HostOptions::new(
            path.clone(),
            1,
            "ui-token".into(),
            cwd.display().to_string(),
        )
        .with_peer_tools(Arc::new(McpDispatch));
        let (store, _) = LaneAStore::open(&path).unwrap();
        let (aside, codex) = (engine(EngineDriver::Aside), engine(EngineDriver::Codex));
        let factories = BTreeMap::from([
            (
                "aside".to_owned(),
                Arc::new(aside.clone()) as Arc<dyn EngineFactory>,
            ),
            (
                "codex".to_owned(),
                Arc::new(codex.clone()) as Arc<dyn EngineFactory>,
            ),
        ]);
        let stall = StallRecorder::open(&path).unwrap();
        let host = Host::open_with_factories(options, Arc::new(store), factories, stall).unwrap();
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}/mcp", listener.local_addr().unwrap());
        host.set_mcp_url(url.clone());
        host.start(&[]).await.unwrap();
        let app = goat2_host::mcp::router(Arc::new(McpSurface(host.clone())));
        tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        Self {
            host,
            aside,
            codex,
            url,
            http: reqwest::Client::new(),
            dir,
        }
    }

    fn token(&self, mode: ClientTokenMode, scopes: Option<Vec<String>>) -> (String, String) {
        let made = (self.host.client_tokens())
            .create(CreateClientTokenRequest {
                label: "Aside".into(),
                mode: Some(mode),
                scopes,
                ttl_secs: Some(3600),
            })
            .unwrap();
        let id = self
            .host
            .client_tokens()
            .verify(&made.token)
            .unwrap()
            .token_id;
        (made.token, id)
    }

    /// Saves the setting as Settings > Providers > Aside does.
    async fn share(&self, value: Option<&str>) {
        let config =
            BTreeMap::from([("shareActiveThreadMcp".to_owned(), value.map(str::to_owned))]);
        self.host
            .command(ClientFrame::SetProviderInstance {
                req_id: "r".into(),
                client_request_id: goat2_host::util::new_token(),
                instance_id: "aside".into(),
                driver: "aside".into(),
                acp_agent_id: None,
                enabled: true,
                display_name: None,
                config: ProviderConfigPatch(config),
                environment: Vec::new(),
                create_only: false,
                machine: None,
            })
            .await
            .unwrap();
    }

    async fn start(&self, instance: &str, key: &str) -> ThreadId {
        let id = self
            .host
            .command(ClientFrame::StartThread {
                additional_workspace_roots: None,
                context_records: None,
                interaction_mode: None,
                attachments: None,
                machine: None,
                project_id: None,
                req_id: "r".into(),
                client_request_id: format!("start-{key}"),
                kind: ThreadKind::User,
                title: Some(key.into()),
                bot_id: None,
                parent: None,
                side_chat_of: None,
                model_selection: Some(ModelSelection {
                    instance_id: instance.into(),
                    model: "test-model".into(),
                    options: None,
                }),
                runtime_mode: Some(RuntimeMode::FullAccess),
                cwd: Some(self.dir.path().join("work").display().to_string()),
                text: Some("go".into()),
                mode: None,
                workspace_strategy: None,
            })
            .await
            .unwrap()
            .thread_id
            .unwrap();
        self.runs(&id).await;
        id
    }

    /// An Aside worker as GOAT makes one: a Codex agent dispatches it with `task.create`.
    async fn worker(&self, key: &str) -> ThreadId {
        let parent = self.start("codex", &format!("parent-{key}")).await;
        let task = json!({
            "task": "look",
            "target": { "providerInstanceId": "aside", "model": "test-model" },
            "clientRequestId": key,
        });
        let child = self
            .call(&agent_token(&self.codex, &parent), "task.create", task)
            .await;
        assert_eq!(child["status"], "ok", "{child}");
        let child = ThreadId::from(child["value"]["childThreadId"].as_str().unwrap());
        self.runs(&child).await;
        child
    }

    fn active_run(&self, id: &ThreadId) -> Option<String> {
        let runtime = self.host.runtime_of(id)?;
        runtime.active_run.map(|run| run.to_string())
    }

    async fn runs(&self, id: &ThreadId) {
        eventually("the turn runs", || self.active_run(id).is_some()).await;
    }

    async fn finish(&self, id: &ThreadId) {
        assert!(self.aside.finish_turn(id, "done"));
        eventually("the turn ended", || self.active_run(id).is_none()).await;
    }

    async fn call(&self, token: &str, path: &str, args: Value) -> Value {
        self.call_with(token, path, args, &[]).await
    }

    async fn call_with(
        &self,
        token: &str,
        path: &str,
        args: Value,
        headers: &[(&str, &str)],
    ) -> Value {
        let mut request = self
            .http
            .post(&self.url)
            .bearer_auth(token)
            .header("accept", "application/json, text/event-stream")
            .json(&json!({
                "jsonrpc": "2.0", "id": 1, "method": "tools/call",
                "params": { "name": "goat_call", "arguments": { "path": path, "args": args } },
            }));
        for (name, value) in headers {
            request = request.header(*name, *value);
        }
        let answer: Value = request.send().await.unwrap().json().await.unwrap();
        let text = answer["result"]["content"][0]["text"].as_str().unwrap();
        serde_json::from_str(goat2_contracts::untrusted::untrusted_tool_json_text(text)).unwrap()
    }

    /// Every tool that needs a thread is refused as it is for any program outside GOAT.
    async fn is_outside(&self, token: &str, when: &str) {
        for (path, args) in [
            ("thread.report_result", report("outside")),
            (
                "task.create",
                json!({ "task": "x", "clientRequestId": "outside" }),
            ),
            ("code.run", json!({ "code": "return 1" })),
            ("screen.run", json!({ "code": "1 + 1" })),
        ] {
            let refused = self.call(token, path, args).await;
            assert_eq!(
                refused["error"]["reason"], "thread_credential_required",
                "{when}: {path}: {refused}"
            );
        }
    }
}

/// The per-thread token the host gave the agent of this thread.
fn agent_token(engine: &FakeEngine, id: &ThreadId) -> String {
    let token = engine.calls().into_iter().find_map(|call| match call {
        FakeCall::Start {
            thread_id,
            mcp_token,
            ..
        } if thread_id == *id => Some(mcp_token),
        _ => None,
    });
    token.expect("the thread's engine started")
}

fn report(summary: &str) -> Value {
    json!({ "outcome": "succeeded", "summary": summary })
}

#[tokio::test]
async fn off_by_default_a_full_access_client_stays_outside_during_an_aside_turn() {
    let rig = Rig::new().await;
    let (token, _) = rig.token(ClientTokenMode::FullAccess, None);
    let _thread = rig.start("aside", "off").await;
    rig.is_outside(&token, "never turned on").await;
    rig.share(Some("false")).await;
    rig.is_outside(&token, "saved as false").await;

    // What Settings shows.
    let _list = rig.host.watch_providers();
    let shown = |on: bool| {
        let entry = rig
            .host
            .current_providers()
            .and_then(|list| list.into_iter().find(|e| e.driver == "aside"));
        entry.is_some_and(|entry| {
            let named = entry.config.iter().any(|key| key == "shareActiveThreadMcp");
            (entry.share_active_thread_mcp, named) == (on, on)
        })
    };
    eventually("false is shown as off", || shown(false)).await;
    rig.share(Some("true")).await;
    eventually("on is shown", || shown(true)).await;
}

#[tokio::test]
async fn turned_on_the_client_is_the_aside_thread_until_its_turn_ends() {
    let rig = Rig::new().await;
    let (token, _) = rig.token(ClientTokenMode::FullAccess, None);
    rig.share(Some("true")).await;
    rig.is_outside(&token, "no turn runs").await;

    let thread = rig.start("aside", "on").await;
    let listed = rig.call(&token, "provider.list", json!({})).await;
    assert_eq!(listed["status"], "ok", "{listed}");
    let task = json!({
        "task": "look",
        "target": { "providerInstanceId": "codex", "model": "test-model" },
        "clientRequestId": "child-1",
    });
    let child = rig.call(&token, "task.create", task).await;
    assert_eq!(child["status"], "ok", "{child}");
    let child = ThreadId::from(child["value"]["childThreadId"].as_str().unwrap());
    let card = rig.host.store().card(&child).unwrap();
    assert_eq!(card.parent.expect("a child").thread_id, thread);
    // Another engine's turn does not count.
    eventually("the child runs", || rig.codex.active_turn(&child).is_some()).await;
    let read = rig
        .call(&token, "task.read", json!({ "taskId": child }))
        .await;
    assert_eq!(read["status"], "ok", "{read}");

    // The thread-only cells get past the refusal of outside clients.
    for (path, args) in [
        ("code.run", json!({ "code": "return 1" })),
        ("screen.run", json!({ "code": "1 + 1" })),
    ] {
        let ran = rig.call(&token, path, args).await;
        assert_ne!(
            ran["error"]["reason"], "thread_credential_required",
            "{path}: {ran}"
        );
    }

    rig.finish(&thread).await;
    rig.is_outside(&token, "the turn ended").await;
}

#[tokio::test]
async fn an_aside_worker_reports_its_own_result() {
    let rig = Rig::new().await;
    let (token, _) = rig.token(ClientTokenMode::FullAccess, None);
    rig.share(Some("true")).await;
    let worker = rig.worker("reports").await;
    let ok = rig
        .call(&token, "thread.report_result", report("from Aside"))
        .await;
    assert_eq!(ok["status"], "ok", "{ok}");
    let runtime = rig.host.runtime_of(&worker).unwrap();
    assert_eq!(runtime.report.expect("its own report").1, "from Aside");
    rig.finish(&worker).await;
    rig.is_outside(&token, "the worker ended").await;
}

#[tokio::test]
async fn a_stopped_or_crashed_turn_ends_it_too() {
    let rig = Rig::new().await;
    let (token, _) = rig.token(ClientTokenMode::FullAccess, None);
    rig.share(Some("true")).await;

    let crashed = rig.worker("crash").await;
    let ok = rig
        .call(&token, "thread.report_result", report("before"))
        .await;
    assert_eq!(ok["status"], "ok", "{ok}");
    assert!(rig.aside.crash(&crashed, "gone"));
    eventually("the run failed", || rig.active_run(&crashed).is_none()).await;
    rig.is_outside(&token, "the engine crashed").await;

    let stopped = rig.worker("stop").await;
    rig.host
        .command(ClientFrame::StopThread {
            req_id: "r".into(),
            client_request_id: "stop".into(),
            thread_id: stopped.clone(),
            expected_run_id: None,
            machine: None,
        })
        .await
        .unwrap();
    eventually("the run stopped", || rig.active_run(&stopped).is_none()).await;
    rig.is_outside(&token, "a person stopped the turn").await;
}

#[tokio::test]
async fn weaker_tokens_proxied_requests_and_other_engines_are_never_upgraded() {
    let rig = Rig::new().await;
    rig.share(Some("true")).await;
    let (full, _) = rig.token(ClientTokenMode::FullAccess, None);
    let codex = rig.start("codex", "codex").await;
    rig.is_outside(&full, "only a Codex turn runs").await;
    assert!(rig.codex.finish_turn(&codex, "done"));

    let _worker = rig.worker("aside").await;
    for mode in [
        ClientTokenMode::ReadOnly,
        ClientTokenMode::ApprovalRequired,
        ClientTokenMode::Auto,
    ] {
        let (token, _) = rig.token(mode, None);
        rig.is_outside(&token, mode.as_str()).await;
    }
    let narrow = Some(vec![
        SCOPE_ORCHESTRATION_READ.to_owned(),
        SCOPE_ORCHESTRATION_OPERATE.to_owned(),
    ]);
    let (narrow, _) = rig.token(ClientTokenMode::FullAccess, narrow);
    rig.is_outside(&narrow, "narrowed by scope").await;

    for header in [
        ("x-forwarded-for", "203.0.113.9"),
        ("forwarded", "for=203.0.113.9"),
        ("via", "1.1 proxy"),
    ] {
        let args = report("from elsewhere");
        let refused = rig
            .call_with(&full, "thread.report_result", args, &[header])
            .await;
        assert_eq!(
            refused["error"]["reason"], "thread_credential_required",
            "{header:?}: {refused}"
        );
    }
    // A request that names another host never gets as far as a tool.
    let elsewhere = rig
        .http
        .post(&rig.url)
        .bearer_auth(&full)
        .header("accept", "application/json, text/event-stream")
        .header("host", "goat.example.com")
        .json(&json!({ "jsonrpc": "2.0", "id": 1, "method": "tools/list" }))
        .send()
        .await
        .unwrap();
    assert_eq!(elsewhere.status().as_u16(), 403);
    let local = rig
        .call(&full, "thread.report_result", report("local"))
        .await;
    assert_eq!(local["status"], "ok", "{local}");
}

#[tokio::test]
async fn a_queued_aside_turn_does_not_take_the_thread_from_the_working_one() {
    let rig = Rig::new().await;
    let (token, _) = rig.token(ClientTokenMode::FullAccess, None);
    rig.share(Some("true")).await;
    let first = rig.worker("first").await;
    let second = rig.worker("second").await;
    rig.is_outside(&token, "nothing tells which one works")
        .await;

    let kind = ContentStreamKind::AssistantText;
    assert!(
        rig.aside
            .content_delta(&first, ItemId::from("text-1"), kind, "Looking")
    );
    let surface = McpSurface(rig.host.clone());
    let client = rig.host.client_tokens().verify(&token).unwrap();
    let working = || {
        surface
            .aside_turn_grant(&client)
            .map(|grant| grant.thread_id)
    };
    eventually("the working turn is known", || {
        working().as_ref() == Some(&first)
    })
    .await;
    let ok = rig
        .call(&token, "thread.report_result", report("first"))
        .await;
    assert_eq!(ok["status"], "ok", "{ok}");
    assert_eq!(
        rig.host.runtime_of(&first).unwrap().report.unwrap().1,
        "first"
    );

    rig.finish(&first).await;
    let ok = rig
        .call(&token, "thread.report_result", report("second"))
        .await;
    assert_eq!(ok["status"], "ok", "{ok}");
    let runtime = rig.host.runtime_of(&second).unwrap();
    assert_eq!(runtime.report.unwrap().1, "second");
}

/// A code cell or a subscription holds its grant for longer than one request.
#[tokio::test]
async fn a_kept_grant_ends_with_the_turn_the_token_and_the_setting() {
    let rig = Rig::new().await;
    let (token, token_id) = rig.token(ClientTokenMode::FullAccess, None);
    rig.share(Some("true")).await;
    let surface = McpSurface(rig.host.clone());
    let client = rig.host.client_tokens().verify(&token).unwrap();
    let reason = async |grant| surface.caller(grant).await.map_err(|e| e.reason);

    let thread = rig.start("aside", "kept").await;
    let kept = surface
        .aside_turn_grant(&client)
        .expect("the thread's grant");
    assert_eq!(reason(&kept).await.unwrap().thread_id, thread);
    rig.share(None).await;
    assert_eq!(
        reason(&kept).await.unwrap_err(),
        "thread_credential_required"
    );
    rig.share(Some("true")).await;
    assert!(reason(&kept).await.is_ok());

    // The next turn of the same process is not the one the grant was for.
    rig.finish(&thread).await;
    rig.host
        .command(ClientFrame::SendInput {
            req_id: "r".into(),
            client_request_id: "next".into(),
            thread_id: thread.clone(),
            text: "again".into(),
            mode: InputMode::Followup,
            attachments: None,
            context_records: None,
            machine: None,
            workspace_strategy: None,
            expected_pool_owner: None,
            model_override: None,
            quoted_message: None,
        })
        .await
        .unwrap();
    rig.runs(&thread).await;
    assert_eq!(reason(&kept).await.unwrap_err(), "no_active_run");

    let next = surface.aside_turn_grant(&client).expect("the next turn's");
    assert!(reason(&next).await.is_ok());
    assert!(rig.host.client_tokens().revoke(&token_id).unwrap());
    assert_eq!(reason(&next).await.unwrap_err(), "token_revoked");
}

#[tokio::test]
async fn only_a_person_turns_it_on() {
    let rig = Rig::new().await;
    let (token, _) = rig.token(ClientTokenMode::FullAccess, None);
    let set = |value: bool, key: &str| json!({ "instanceId": "aside", "shareActiveThreadMcp": value, "clientRequestId": key });
    let refused = rig.call(&token, "provider.update", set(true, "a")).await;
    assert_eq!(
        refused["error"]["reason"], "thread_credential_required",
        "{refused}"
    );

    // An agent in full access is asked about too.
    let thread = rig.start("codex", "agent").await;
    let agent = agent_token(&rig.codex, &thread);
    let asked = rig.call(&agent, "provider.update", set(true, "b")).await;
    assert_eq!(asked["status"], "needs_human", "{asked}");
    let shares = || {
        let account = rig.host.provider_registry().instance("aside").unwrap();
        account.config.contains_key("shareActiveThreadMcp")
    };
    assert!(!shares());

    rig.share(Some("true")).await;
    assert!(shares());
    let off = rig.call(&agent, "provider.update", set(false, "c")).await;
    assert_eq!(off["value"]["shareActiveThreadMcp"], false, "{off}");
    assert!(!shares());
}
