//! End-to-end security & wiring integration tests for PRD Part 2 (`03-prompt-diet-and-mcp-governance`):
//! 1. `allowed_model_providers` fail-closed policy enforcement + `SETTINGS_ACCESS` person-only gate
//! 2. `mcp.events` Push (`subscriptions/listen` on `goat://mcp/events*`) & Poll/Long-Poll + spool ingestion
//! 3. `H-28` dynamic workflow real OS sandbox confinement (`goat2-sandbox-exec`) + SHA-256 TOCTOU
//!    script verification + hard 1 MiB input payload & streaming output cap (`workflow.run`).

use goat2_host_testkit as _;

use std::collections::BTreeMap;
#[cfg(unix)]
use std::path::Path;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

use goat2_contracts::{
    ClientFrame, MachineRef, ModelSelection, ProviderInstanceId, ProviderProbeResult, RuntimeMode,
    ServerProviderAuth, ServerProviderAuthStatus, ServerProviderModel, ServerProviderState,
    ThreadId, ThreadKind,
};
use goat2_host::api::{McpHost, WsHost};
use goat2_host::core::{Host, HostOptions};
use goat2_host::engine::EngineFactory;
use goat2_host::engine::fake::{FakeCall, FakeEngine, FakeScript};
use goat2_host::http_guard::McpChallengeStore;
use goat2_host::mcp::events::{McpEventInput, McpEventKind, global_mcp_event_bus};
#[cfg(unix)]
use goat2_host::sandbox::workflow_sandbox::{
    ERR_WORKFLOW_OUTPUT_CAP_EXCEEDED, ERR_WORKFLOW_PAYLOAD_TOO_LARGE,
    ERR_WORKFLOW_SCRIPT_HASH_MISMATCH, ERR_WORKFLOW_SYMLINK_REJECTED, WORKFLOW_MAX_OUTPUT_BYTES,
    WORKFLOW_MAX_PAYLOAD_BYTES, sha256_hex,
};
use goat2_host::sandbox::workflow_sandbox::{
    ERR_WORKFLOW_SANDBOX_REQUIRED, WorkflowNetworkMode, WorkflowResourceLimits, WorkflowRunRequest,
    WorkflowScriptSource, run_sandboxed_workflow,
};
use goat2_host::stall::StallRecorder;
use goat2_host::store::LaneAStore;
use goat2_host_mcp_dispatch::HostMcp as _;
use serde_json::{Value, json};
use tokio::net::TcpListener;

fn sample_model(slug: &str) -> ServerProviderModel {
    ServerProviderModel {
        slug: slug.to_owned(),
        name: slug.to_owned(),
        short_name: None,
        sub_provider: None,
        aliases: None,
        badge: None,
        is_custom: false,
        is_default: Some(true),
        is_legacy: Some(false),
        supports_text_generation: Some(true),
        capabilities: None,
    }
}

fn sample_probe(models: Vec<ServerProviderModel>) -> ProviderProbeResult {
    ProviderProbeResult {
        slash_commands: None,
        skills: None,
        installed: true,
        version: Some("1.0.0".to_owned()),
        installed_version: None,
        cli: None,
        binary_path: None,
        status: ServerProviderState::Ready,
        auth: ServerProviderAuth::with_status(ServerProviderAuthStatus::Authenticated),
        provider_sources: None,
        models,
        catalog_freshness: None,
        catalog_fetched_at: None,
        checked_at: "2026-12-13T00:00:00Z".to_owned(),
        message: None,
    }
}

struct TestEnv {
    _dir: tempfile::TempDir,
    data_dir: PathBuf,
    workspace_dir: PathBuf,
    host: Host,
    codex: FakeEngine,
    grok: FakeEngine,
    mcp_url: String,
    server_task: tokio::task::JoinHandle<()>,
}

impl Drop for TestEnv {
    fn drop(&mut self) {
        self.server_task.abort();
    }
}

impl TestEnv {
    async fn start() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let data_dir = dir.path().join("data");
        let home_dir = dir.path().join("home");
        let workspace_dir = dir.path().join("workspace");
        std::fs::create_dir_all(&data_dir).unwrap();
        std::fs::create_dir_all(&home_dir).unwrap();
        std::fs::create_dir_all(&workspace_dir).unwrap();

        let opts = HostOptions {
            bot_runtime: Some(goat2_host::bot::runtime::BotService::FACTORY),
            memory_sample: Duration::from_secs(3600),
            grant_wait: Duration::ZERO,
            skills_home_dir: Some(home_dir),
            ..HostOptions::new(
                data_dir.clone(),
                1,
                "ui-token".into(),
                workspace_dir.display().to_string(),
            )
        };
        let (store, _) = LaneAStore::open(&data_dir).unwrap();
        let stall = StallRecorder::open(&data_dir).unwrap();

        let codex = FakeEngine::new(FakeScript {
            auto_finish: false,
            ..FakeScript::default()
        });
        codex.set_probe(Ok(sample_probe(vec![sample_model("gpt-6-astra")])));

        let grok = FakeEngine::new(FakeScript {
            auto_finish: false,
            ..FakeScript::default()
        });
        grok.set_probe(Ok(sample_probe(vec![sample_model("grok-4")])));

        let factories: BTreeMap<String, Arc<dyn EngineFactory>> = BTreeMap::from([
            (
                "codex".to_owned(),
                Arc::new(codex.clone()) as Arc<dyn EngineFactory>,
            ),
            (
                "grok".to_owned(),
                Arc::new(grok.clone()) as Arc<dyn EngineFactory>,
            ),
        ]);

        let host = Host::open_with_factories(opts, Arc::new(store), factories, stall).unwrap();
        host.set_machine(MachineRef {
            node_id: "local-test".to_owned(),
            name: "Local Test".to_owned(),
        });
        let router = goat2_host::mcp::router_with_challenge_store(
            Arc::new(goat2_host_mcp_dispatch::McpSurface(host.clone())),
            Arc::new(McpChallengeStore::new()),
            false,
        );
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let mcp_url = format!("http://{addr}/mcp");
        host.set_mcp_url(mcp_url.clone());
        let server_task = tokio::spawn(async move {
            let _ = axum::serve(listener, router).await;
        });

        host.start(&[]).await.unwrap();
        host.command(ClientFrame::RefreshProviders {
            cwd: None,
            req_id: "init".to_owned(),
            client_request_id: "init-refresh".to_owned(),
            instance_id: None,
            refresh_models: Some(true),
            machine: None,
        })
        .await
        .unwrap();

        Self {
            _dir: dir,
            data_dir,
            workspace_dir,
            host,
            codex,
            grok,
            mcp_url,
            server_task,
        }
    }

    async fn start_thread(&self, key: &str, provider: &str, model: &str) -> (ThreadId, String) {
        let resp = self
            .host
            .command(ClientFrame::StartThread {
                additional_workspace_roots: None,
                context_records: None,
                interaction_mode: None,
                attachments: None,
                machine: None,
                req_id: format!("req-{key}"),
                client_request_id: format!("crid-{key}"),
                project_id: None,
                cwd: Some(self.workspace_dir.display().to_string()),
                title: Some(format!("Thread {key}")),
                kind: ThreadKind::User,
                bot_id: None,
                parent: None,
                side_chat_of: None,
                model_selection: Some(ModelSelection {
                    instance_id: ProviderInstanceId::new(provider),
                    model: model.to_owned(),
                    options: None,
                }),
                runtime_mode: Some(RuntimeMode::FullAccess),
                text: Some("hello".to_owned()),
                mode: None,
                workspace_strategy: None,
            })
            .await
            .expect("start_thread");
        let tid = resp.thread_id.expect("thread_id");
        let engine = if provider == "grok" {
            &self.grok
        } else {
            &self.codex
        };
        let start = Instant::now();
        let token = loop {
            if let Some(token) = engine.calls().into_iter().rev().find_map(|c| match c {
                FakeCall::Start {
                    thread_id,
                    mcp_token,
                    ..
                } if thread_id == tid => Some(mcp_token),
                _ => None,
            }) && let Some(grant) = self.host.mcp().grant(&token)
                && self.host.mcp().caller(&grant).await.is_ok()
            {
                break token;
            }
            assert!(
                start.elapsed() < Duration::from_secs(15),
                "timed out waiting for live MCP token"
            );
            // discipline-allow: test-fixed-sleep bounded 15s poll interval waiting for in-process FakeEngine token
            tokio::time::sleep(Duration::from_millis(10)).await;
        };
        (tid, token)
    }
}

async fn mcp_rpc(url: &str, token: &str, body: Value) -> Value {
    let resp = reqwest::Client::new()
        .post(url)
        .header("Authorization", format!("Bearer {token}"))
        .header("Accept", "application/json, text/event-stream")
        .json(&body)
        .send()
        .await
        .expect("mcp HTTP post");
    assert!(resp.status().is_success(), "status={}", resp.status());
    resp.json().await.expect("json body")
}

fn parse_tool_json(text: &str) -> Value {
    if let Ok(v) = serde_json::from_str(text) {
        return v;
    }
    // Untrusted tool outputs are wrapped in boundary markers (`UNTRUSTED_OUTPUT_PATHS`).
    for line in text.lines() {
        let trimmed = line.trim();
        if trimmed.starts_with('{')
            && trimmed.ends_with('}')
            && let Ok(v) = serde_json::from_str::<Value>(trimmed)
        {
            return v;
        }
    }
    if let (Some(start), Some(end)) = (text.find('{'), text.rfind('}'))
        && start < end
        && let Ok(v) = serde_json::from_str::<Value>(&text[start..=end])
    {
        return v;
    }
    panic!("structured tool json not found in: {text}");
}

async fn goat_call(url: &str, token: &str, path: &str, args: Value) -> Value {
    let rpc = mcp_rpc(
        url,
        token,
        json!({
            "jsonrpc": "2.0",
            "id": 1,
            "method": "tools/call",
            "params": {
                "name": "goat_call",
                "arguments": { "path": path, "args": args }
            }
        }),
    )
    .await;
    let text = rpc["result"]["content"][0]["text"]
        .as_str()
        .unwrap_or_else(|| panic!("expected tool text in {rpc}"));
    parse_tool_json(text)
}

#[cfg(unix)]
fn find_sandbox_exec_bin() -> Option<PathBuf> {
    let exe = std::env::current_exe().ok()?;
    let target_debug = exe.parent()?.parent()?;
    let bin = target_debug.join("goat2-sandbox-exec");
    bin.is_file().then_some(bin)
}

#[tokio::test]
async fn allowed_model_providers_enforced_across_settings_host_and_mcp() {
    let env = TestEnv::start().await;
    let (grok_tid, grok_token) = env.start_thread("grok-main", "grok", "grok-4").await;

    // 1. environment.settings_schema exposes allowedModelProviders as person_only.
    let schema = goat_call(
        &env.mcp_url,
        &grok_token,
        "environment.settings_schema",
        json!({ "keys": ["allowedModelProviders"] }),
    )
    .await;
    assert_eq!(schema["status"], "ok", "{schema}");
    assert_eq!(schema["value"]["settings"][0]["writableBy"], "person_only");
    assert_eq!(schema["value"]["settings"][0]["readableByAgent"], false);

    // 2. Agent environment.settings_update MUST refuse writing allowedModelProviders.
    let agent_write = goat_call(
        &env.mcp_url,
        &grok_token,
        "environment.settings_update",
        json!({
            "clientRequestId": "agent-allowlist-attempt-1",
            "patch": { "allowedModelProviders": ["codex"] }
        }),
    )
    .await;
    assert_eq!(agent_write["status"], "error", "{agent_write}");
    assert_eq!(agent_write["error"]["code"], "permission_denied");

    // 3. Human UpdateSettings restricts allowedModelProviders to ["grok"] only.
    let human_patch: ClientFrame = serde_json::from_value(json!({
        "type": "update_settings",
        "reqId": "req-allowlist",
        "clientRequestId": "crid-allowlist-1",
        "allowedModelProviders": ["grok"]
    }))
    .expect("deserialize human update_settings");
    env.host
        .command(human_patch)
        .await
        .expect("human update ok");
    assert_eq!(
        env.host.settings_store().get().allowed_model_providers,
        vec!["grok".to_owned()]
    );

    // 4. Providers::factory_for_start refuses codex fail-closed.
    assert!(
        env.host
            .provider_registry()
            .factory_for_start("grok")
            .is_ok()
    );
    let factory_err = env
        .host
        .provider_registry()
        .factory_for_start("codex")
        .err()
        .expect("codex factory_for_start must fail closed");
    assert!(
        factory_err.contains("allowedModelProviders"),
        "unexpected error: {factory_err}"
    );

    // 5. StartThread targeting codex fails closed eagerly.
    let start_codex = env
        .host
        .command(ClientFrame::StartThread {
            additional_workspace_roots: None,
            context_records: None,
            interaction_mode: None,
            attachments: None,
            machine: None,
            req_id: "req-codex-blocked".into(),
            client_request_id: "crid-codex-blocked".into(),
            project_id: None,
            cwd: Some(env.workspace_dir.display().to_string()),
            title: Some("Blocked".into()),
            kind: ThreadKind::User,
            bot_id: None,
            parent: None,
            side_chat_of: None,
            model_selection: Some(ModelSelection {
                instance_id: ProviderInstanceId::new("codex"),
                model: "gpt-6-astra".into(),
                options: None,
            }),
            runtime_mode: Some(RuntimeMode::FullAccess),
            text: Some("hi".into()),
            mode: None,
            workspace_strategy: None,
        })
        .await;
    assert!(
        start_codex.is_err(),
        "StartThread on disallowed provider must fail"
    );

    // 6. thread.start / task.create targeting codex fails closed with model_provider_not_allowed.
    let child_codex = goat_call(
        &env.mcp_url,
        &grok_token,
        "thread.start",
        json!({
            "task": "disallowed provider child",
            "target": { "providerInstanceId": "codex", "model": "gpt-6-astra" },
            "clientRequestId": "child-codex-1"
        }),
    )
    .await;
    assert_eq!(child_codex["status"], "error", "{child_codex}");
    assert_eq!(child_codex["error"]["code"], "permission_denied");
    assert_eq!(child_codex["error"]["reason"], "model_provider_not_allowed");

    // 7. thread.set_model switching to codex fails closed with model_provider_not_allowed.
    let set_model = goat_call(
        &env.mcp_url,
        &grok_token,
        "thread.set_model",
        json!({
            "threadId": grok_tid.as_str(),
            "clientRequestId": "set-model-codex-1",
            "modelSelection": {
                "instanceId": "codex",
                "model": "gpt-6-astra"
            }
        }),
    )
    .await;
    assert_eq!(set_model["status"], "error", "{set_model}");
    assert_eq!(set_model["error"]["code"], "permission_denied");
    assert_eq!(set_model["error"]["reason"], "model_provider_not_allowed");

    // 8. bot.create with codex fails closed with model_provider_not_allowed.
    let bot_create = goat_call(
        &env.mcp_url,
        &grok_token,
        "bot.create",
        json!({
            "name": "Blocked Bot",
            "defaultModelSelection": { "instanceId": "codex", "model": "gpt-6-astra" },
            "clientRequestId": "bot-codex-1"
        }),
    )
    .await;
    assert_eq!(bot_create["status"], "error", "{bot_create}");
    assert_eq!(bot_create["error"]["reason"], "model_provider_not_allowed");

    // 8b. WS CreateBot targeting codex fails closed eagerly.
    let ws_bot_create = ClientFrame::CreateBot {
        req_id: "req-ws-bot-codex".into(),
        client_request_id: "crid-ws-bot-codex".into(),
        name: "WS Blocked Bot".into(),
        purpose: "test".into(),
        face: goat2_contracts::BotFace {
            shape: "circle".into(),
            color: "blue".into(),
            goat: false,
            image_url: None,
            image_crop: None,
        },
        model_selection: ModelSelection {
            instance_id: ProviderInstanceId::new("codex"),
            model: "gpt-6-astra".into(),
            options: None,
        },
        approved_fallbacks: None,
        runtime_mode: None,
        final_confirm: None,
        machine: None,
    };
    let ws_bot_err = env
        .host
        .command(ws_bot_create)
        .await
        .expect_err("WS CreateBot targeting disallowed codex must fail closed");
    assert!(
        ws_bot_err.message.contains("allowedModelProviders"),
        "expected allowedModelProviders refusal, got: {ws_bot_err:?}"
    );

    // 9. provider.list surfaces canRunChildTask: false + policy constraint for codex.
    let plist = goat_call(&env.mcp_url, &grok_token, "provider.list", json!({})).await;
    assert_eq!(plist["status"], "ok", "{plist}");
    let codex_row = plist["value"]["providers"]
        .as_array()
        .unwrap()
        .iter()
        .find(|p| p["providerInstanceId"] == "codex")
        .expect("codex row present");
    assert_eq!(codex_row["canRunChildTask"], false, "{codex_row}");
    assert_eq!(
        codex_row["canRunCrossProviderChildTask"], false,
        "{codex_row}"
    );
    assert!(
        codex_row["constraints"]
            .to_string()
            .contains("allowedModelProviders"),
        "expected policy constraint in {codex_row}"
    );
}

#[tokio::test]
async fn mcp_events_poll_spool_and_push_resource_read_work_end_to_end() {
    let env = TestEnv::start().await;
    let (_, token) = env
        .start_thread("events-main", "codex", "gpt-6-astra")
        .await;

    // 1. Seed a baseline poll cursor.
    let baseline = goat_call(&env.mcp_url, &token, "mcp.events", json!({})).await;
    assert_eq!(baseline["status"], "ok", "{baseline}");
    assert_eq!(baseline["value"]["pushUri"], "goat://mcp/events");
    assert_eq!(baseline["value"]["pushSupported"], true);
    let cursor = baseline["value"]["nextAfterSeq"].as_u64().unwrap();

    // 2. Append an event via the out-of-process spool file AND publish directly with a secret canary.
    let spool_dir = env.data_dir.join("cache").join("mcp-lazy");
    std::fs::create_dir_all(&spool_dir).unwrap();
    let spool_path = spool_dir.join("mcp-events.jsonl");
    let canary = "sk-ant-api03-1234567890abcdefghijklmnopqrstuvwxyz1234567890";
    let line = json!({
        "serverName": "docs-e2e",
        "kind": "tools_list_changed",
        "method": "notifications/tools/list_changed",
        "payload": { "note": canary }
    });
    std::fs::write(&spool_path, format!("{line}\n")).unwrap();

    global_mcp_event_bus().publish(McpEventInput {
        server_name: "docs-e2e".into(),
        kind: McpEventKind::ServerStateChanged,
        method: None,
        uri: None,
        payload: json!({ "state": "quarantined" }),
        at_ms: None,
    });

    // 3. Poll with server filter & cursor: both events returned, secret canary redacted!
    let polled = goat_call(
        &env.mcp_url,
        &token,
        "mcp.events",
        json!({ "afterSeq": cursor, "server": "docs-e2e", "limit": 20 }),
    )
    .await;
    assert_eq!(polled["status"], "ok", "{polled}");
    let events = polled["value"]["events"].as_array().unwrap();
    assert!(events.len() >= 2, "expected >= 2 events, got {polled}");
    assert!(
        !polled.to_string().contains(canary),
        "secret canary must be redacted in mcp.events output"
    );
    assert_eq!(polled["value"]["pushUri"], "goat://mcp/events/docs-e2e");

    // 4. Push resource template & read_resource on goat://mcp/events/docs-e2e.
    let templates = mcp_rpc(
        &env.mcp_url,
        &token,
        json!({ "jsonrpc": "2.0", "id": 2, "method": "resources/templates/list", "params": {} }),
    )
    .await;
    let template_uris: Vec<&str> = templates["result"]["resourceTemplates"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|t| t["uriTemplate"].as_str())
        .collect();
    assert!(template_uris.contains(&"goat://mcp/events"));
    assert!(template_uris.contains(&"goat://mcp/events/{serverName}"));

    let read_res = mcp_rpc(
        &env.mcp_url,
        &token,
        json!({
            "jsonrpc": "2.0",
            "id": 3,
            "method": "resources/read",
            "params": { "uri": "goat://mcp/events/docs-e2e" }
        }),
    )
    .await;
    let text = read_res["result"]["contents"][0]["text"]
        .as_str()
        .expect("resource json text");
    assert!(!text.contains(canary));
    let parsed: Value = serde_json::from_str(text).expect("valid json page");
    assert!(
        parsed["events"]
            .as_array()
            .unwrap()
            .iter()
            .any(|e| e["serverName"] == "docs-e2e"),
        "expected docs-e2e event in read_resource: {parsed}"
    );

    // 5. Real MCP 2026-07-28 `subscriptions/listen` push delivery over SSE for goat://mcp/events/docs-e2e.
    let client = reqwest::Client::new();
    let mut sse_resp = client
        .post(&env.mcp_url)
        .bearer_auth(&token)
        .header("accept", "application/json, text/event-stream")
        .header("mcp-protocol-version", "2026-07-28")
        .header("mcp-method", "subscriptions/listen")
        .json(&json!({
            "jsonrpc": "2.0",
            "id": 77,
            "method": "subscriptions/listen",
            "params": {
                "_meta": {
                    "io.modelcontextprotocol/protocolVersion": "2026-07-28",
                    "io.modelcontextprotocol/clientCapabilities": {}
                },
                "notifications": {
                    "resourceSubscriptions": ["goat://mcp/events/docs-e2e"]
                }
            }
        }))
        .send()
        .await
        .expect("POST subscriptions/listen");
    assert_eq!(sse_resp.status().as_u16(), 200);
    let mut sse_buf = String::new();
    async fn read_sse_msg(resp: &mut reqwest::Response, buf: &mut String) -> Value {
        tokio::time::timeout(Duration::from_secs(10), async {
            loop {
                if let Some(end) = buf.find("\n\n") {
                    let event: String = buf.drain(..end + 2).collect();
                    let data: Vec<&str> = event
                        .lines()
                        .filter_map(|l| l.strip_prefix("data:").map(str::trim_start))
                        .collect();
                    if !data.is_empty() && !data.join("").trim().is_empty() {
                        return serde_json::from_str::<Value>(&data.join("\n"))
                            .expect("SSE JSON frame");
                    }
                    continue;
                }
                let chunk = resp
                    .chunk()
                    .await
                    .expect("SSE chunk")
                    .expect("SSE stream ended early");
                buf.push_str(&String::from_utf8_lossy(&chunk).replace("\r\n", "\n"));
            }
        })
        .await
        .expect("SSE push notification in time")
    }
    let ack = read_sse_msg(&mut sse_resp, &mut sse_buf).await;
    assert_eq!(
        ack["method"], "notifications/subscriptions/acknowledged",
        "{ack}"
    );
    let initial = read_sse_msg(&mut sse_resp, &mut sse_buf).await;
    assert_eq!(
        initial["method"], "notifications/resources/updated",
        "{initial}"
    );
    assert_eq!(initial["params"]["uri"], "goat://mcp/events/docs-e2e");

    // Publish another event for docs-e2e and confirm live push delivery arrives immediately.
    global_mcp_event_bus().publish(McpEventInput {
        server_name: "docs-e2e".into(),
        kind: McpEventKind::ResourcesUpdated,
        method: Some("notifications/resources/updated".into()),
        uri: Some("docs://page/1".into()),
        payload: json!({ "rev": 2 }),
        at_ms: None,
    });
    let live_push = read_sse_msg(&mut sse_resp, &mut sse_buf).await;
    assert_eq!(
        live_push["method"], "notifications/resources/updated",
        "{live_push}"
    );
    assert_eq!(live_push["params"]["uri"], "goat://mcp/events/docs-e2e");
    drop(sse_resp);

    // 6. Bounded long-poll `mcp.events` (`waitMs: 5000`) wakes promptly when a matching event arrives.
    let after_push_cursor = goat_call(&env.mcp_url, &token, "mcp.events", json!({})).await["value"]
        ["nextAfterSeq"]
        .as_u64()
        .unwrap();
    let publisher = tokio::spawn(async move {
        // discipline-allow: test-fixed-sleep delays in-process publish so waitMs=5000 long-poll parks before wakeup
        tokio::time::sleep(Duration::from_millis(80)).await;
        global_mcp_event_bus().publish(McpEventInput {
            server_name: "docs-e2e".into(),
            kind: McpEventKind::PromptsListChanged,
            method: Some("notifications/prompts/list_changed".into()),
            uri: None,
            payload: json!({ "rev": 3 }),
            at_ms: None,
        });
    });
    let waited = goat_call(
        &env.mcp_url,
        &token,
        "mcp.events",
        json!({ "afterSeq": after_push_cursor, "server": "docs-e2e", "waitMs": 5000 }),
    )
    .await;
    publisher.await.unwrap();
    assert_eq!(waited["status"], "ok", "{waited}");
    assert!(
        waited["value"]["events"]
            .as_array()
            .unwrap()
            .iter()
            .any(|e| e["kind"] == "prompts_list_changed"),
        "long-poll must wake on matching event: {waited}"
    );
}

#[cfg(unix)]
#[tokio::test]
async fn workflow_run_mcp_tool_enforces_workspace_sha256_and_sandbox() {
    let env = TestEnv::start().await;
    let (_, token) = env.start_thread("wf-main", "codex", "gpt-6-astra").await;

    // 1. Parent-directory traversal in scriptPath fails closed.
    let traversal = goat_call(
        &env.mcp_url,
        &token,
        "workflow.run",
        json!({
            "clientRequestId": "wf-traversal-1",
            "interpreter": "sh",
            "scriptPath": "../outside.sh",
            "expectedSha256": "0".repeat(64)
        }),
    )
    .await;
    assert_eq!(traversal["status"], "error", "{traversal}");
    assert_eq!(traversal["error"]["reason"], "workflow_invalid_input");

    // 2. scriptPath without expectedSha256 fails closed.
    let script_path = env.workspace_dir.join("wf.sh");
    let script_body = "echo \"wf_ok=$(cat \"$GOAT_WORKFLOW_INPUT_PATH\")\"\n";
    std::fs::write(&script_path, script_body).unwrap();
    let missing_hash = goat_call(
        &env.mcp_url,
        &token,
        "workflow.run",
        json!({
            "clientRequestId": "wf-missing-hash-1",
            "interpreter": "sh",
            "scriptPath": "wf.sh"
        }),
    )
    .await;
    assert_eq!(missing_hash["status"], "error", "{missing_hash}");
    assert_eq!(missing_hash["error"]["reason"], "invalid_params");

    // 3. Mismatched SHA-256 on workspace script fails closed before spawn.
    let bad_hash = goat_call(
        &env.mcp_url,
        &token,
        "workflow.run",
        json!({
            "clientRequestId": "wf-bad-hash-1",
            "interpreter": "sh",
            "scriptPath": "wf.sh",
            "expectedSha256": "a".repeat(64)
        }),
    )
    .await;
    assert_eq!(bad_hash["status"], "error", "{bad_hash}");
    assert_eq!(bad_hash["error"]["reason"], "workflow_script_hash_mismatch");

    // 3b. Intermediate symlink directory escape in scriptPath fails closed with workflow_symlink_rejected.
    let outside_dir = tempfile::tempdir().unwrap();
    let outside_script = outside_dir.path().join("escape.sh");
    std::fs::write(&outside_script, "echo ESCAPE\n").unwrap();
    let sub_link = env.workspace_dir.join("sub_escape");
    std::os::unix::fs::symlink(outside_dir.path(), &sub_link).unwrap();
    let sym_escape = goat_call(
        &env.mcp_url,
        &token,
        "workflow.run",
        json!({
            "clientRequestId": "wf-sym-escape-1",
            "interpreter": "sh",
            "scriptPath": "sub_escape/escape.sh",
            "expectedSha256": sha256_hex(b"echo ESCAPE\n")
        }),
    )
    .await;
    assert_eq!(sym_escape["status"], "error", "{sym_escape}");
    assert_eq!(sym_escape["error"]["reason"], "workflow_symlink_rejected");

    // 4. Valid scriptPath + matching SHA-256 executes cleanly inside real OS sandbox when launcher is on PATH.
    if let Some(launcher) = find_sandbox_exec_bin() {
        let launcher_dir = launcher.parent().unwrap();
        let orig_path = std::env::var_os("PATH").unwrap_or_default();
        let joined = std::env::join_paths(
            std::iter::once(launcher_dir.to_path_buf()).chain(std::env::split_paths(&orig_path)),
        )
        .unwrap();
        // SAFETY: test-scoped PATH prepend so resolve_launcher_binary finds target/debug/goat2-sandbox-exec.
        unsafe { std::env::set_var("PATH", &joined) };
        let good = goat_call(
            &env.mcp_url,
            &token,
            "workflow.run",
            json!({
                "interpreter": "sh",
                "scriptPath": "wf.sh",
                "expectedSha256": sha256_hex(script_body.as_bytes()),
                "payload": { "step": 1 },
                "clientRequestId": "wf-run-ok-1"
            }),
        )
        .await;
        assert_eq!(good["status"], "ok", "{good}");
        assert_eq!(good["value"]["sandboxed"], true);
        assert_eq!(good["value"]["exitCode"], 0);
        assert!(
            good["value"]["stdout"]
                .as_str()
                .unwrap_or("")
                .contains(r#"wf_ok={"step":1}"#),
            "{good}"
        );
    }
}

#[cfg(unix)]
#[tokio::test]
async fn h28_dynamic_workflow_real_os_sandbox_toctou_and_1mib_cap() {
    let Some(launcher) = find_sandbox_exec_bin() else {
        panic!(
            "goat2-sandbox-exec binary not found; run `cargo build -p goat2-sandbox --bin goat2-sandbox-exec` before this test"
        );
    };

    let ws = tempfile::tempdir().unwrap();
    let outside = tempfile::tempdir().unwrap();
    let escape_target = outside.path().join("escaped.txt");

    // 1. Verified script executes inside real OS sandbox, reads payload, scrubs host secrets,
    //    and fails to escape Landlock filesystem confinement.
    let script_body = format!(
        "#!/bin/sh\n\
         echo \"payload=$(cat \"$GOAT_WORKFLOW_INPUT_PATH\")\"\n\
         echo \"secret=${{GOAT2_TEST_H28_CANARY:-<scrubbed>}}\"\n\
         if touch '{}' 2>/dev/null; then echo ESCAPED; else echo CONFINED; fi\n",
        escape_target.display()
    );
    let script_path = ws.path().join("ok.sh");
    std::fs::write(&script_path, &script_body).unwrap();
    let expected_sha256 = sha256_hex(script_body.as_bytes());

    // Set a host secret env var in-process to verify double scrubbing.
    // SAFETY: test-scoped env var with unique name.
    unsafe { std::env::set_var("GOAT2_TEST_H28_CANARY", "super-secret-token-value") };

    let res = run_sandboxed_workflow(&WorkflowRunRequest {
        interpreter: PathBuf::from("/bin/sh"),
        interpreter_args: Vec::new(),
        script: WorkflowScriptSource::File {
            path: script_path.clone(),
            expected_sha256: expected_sha256.clone(),
        },
        payload: json!({ "hello": "world" }),
        workspace_root: ws.path().to_path_buf(),
        allow_workspace_write: false,
        network: WorkflowNetworkMode::Deny,
        extra_access: Default::default(),
        timeout: Duration::from_secs(10),
        limits: WorkflowResourceLimits::default(),
        launcher_bin: Some(launcher.clone()),
        env_overrides: Vec::new(),
    })
    .await
    .expect("verified workflow should succeed in real OS sandbox");

    assert_eq!(res.exit_code, 0, "stderr={}", res.stderr);
    assert!(res.sandboxed);
    assert_eq!(res.script_sha256, expected_sha256);
    assert!(
        res.stdout.contains(r#"payload={"hello":"world"}"#),
        "stdout={}",
        res.stdout
    );
    assert!(
        res.stdout.contains("secret=<scrubbed>"),
        "stdout={}",
        res.stdout
    );
    assert!(!res.stdout.contains("super-secret-token-value"));
    assert!(res.stdout.contains("CONFINED"), "stdout={}", res.stdout);
    assert!(
        !escape_target.exists(),
        "sandbox must block writes outside scratch dir"
    );

    // 2. SHA-256 mismatch fails closed BEFORE spawning.
    let err = run_sandboxed_workflow(&WorkflowRunRequest {
        interpreter: PathBuf::from("/bin/sh"),
        interpreter_args: Vec::new(),
        script: WorkflowScriptSource::File {
            path: script_path.clone(),
            expected_sha256: "f".repeat(64),
        },
        payload: json!({}),
        workspace_root: ws.path().to_path_buf(),
        allow_workspace_write: false,
        network: WorkflowNetworkMode::Deny,
        extra_access: Default::default(),
        timeout: Duration::from_secs(5),
        limits: WorkflowResourceLimits::default(),
        launcher_bin: Some(launcher.clone()),
        env_overrides: Vec::new(),
    })
    .await
    .expect_err("hash mismatch must fail closed");
    assert_eq!(err.code(), ERR_WORKFLOW_SCRIPT_HASH_MISMATCH);

    // 3. Symlink script target fails closed BEFORE spawning.
    let link_path = ws.path().join("link.sh");
    std::os::unix::fs::symlink(&script_path, &link_path).unwrap();
    let err = run_sandboxed_workflow(&WorkflowRunRequest {
        interpreter: PathBuf::from("/bin/sh"),
        interpreter_args: Vec::new(),
        script: WorkflowScriptSource::File {
            path: link_path,
            expected_sha256: expected_sha256.clone(),
        },
        payload: json!({}),
        workspace_root: ws.path().to_path_buf(),
        allow_workspace_write: false,
        network: WorkflowNetworkMode::Deny,
        extra_access: Default::default(),
        timeout: Duration::from_secs(5),
        limits: WorkflowResourceLimits::default(),
        launcher_bin: Some(launcher.clone()),
        env_overrides: Vec::new(),
    })
    .await
    .expect_err("symlink script must fail closed");
    assert_eq!(err.code(), ERR_WORKFLOW_SYMLINK_REJECTED);

    // 4. Missing launcher binary fails closed (NEVER runs unsandboxed).
    let err = run_sandboxed_workflow(&WorkflowRunRequest {
        interpreter: PathBuf::from("/bin/sh"),
        interpreter_args: Vec::new(),
        script: WorkflowScriptSource::Inline {
            content: "echo MUST_NOT_RUN".into(),
            expected_sha256: None,
            extension: Some("sh".into()),
        },
        payload: json!({}),
        workspace_root: ws.path().to_path_buf(),
        allow_workspace_write: false,
        network: WorkflowNetworkMode::Deny,
        extra_access: Default::default(),
        timeout: Duration::from_secs(5),
        limits: WorkflowResourceLimits::default(),
        launcher_bin: Some(Path::new("/nonexistent/goat2-sandbox-exec").to_path_buf()),
        env_overrides: Vec::new(),
    })
    .await
    .expect_err("missing launcher must fail closed");
    assert_eq!(err.code(), ERR_WORKFLOW_SANDBOX_REQUIRED);

    // 5. Input payload > 1 MiB fails closed BEFORE spawning.
    let err = run_sandboxed_workflow(&WorkflowRunRequest {
        interpreter: PathBuf::from("/bin/sh"),
        interpreter_args: Vec::new(),
        script: WorkflowScriptSource::Inline {
            content: "echo ok".into(),
            expected_sha256: None,
            extension: Some("sh".into()),
        },
        payload: json!({ "big": "A".repeat(WORKFLOW_MAX_PAYLOAD_BYTES + 128) }),
        workspace_root: ws.path().to_path_buf(),
        allow_workspace_write: false,
        network: WorkflowNetworkMode::Deny,
        extra_access: Default::default(),
        timeout: Duration::from_secs(5),
        limits: WorkflowResourceLimits::default(),
        launcher_bin: Some(launcher.clone()),
        env_overrides: Vec::new(),
    })
    .await
    .expect_err("payload > 1 MiB must fail closed");
    assert_eq!(err.code(), ERR_WORKFLOW_PAYLOAD_TOO_LARGE);

    // 6. Runaway output flood (> 1 MiB) kills child promptly and fails closed with OutputLimitExceeded.
    let err = run_sandboxed_workflow(&WorkflowRunRequest {
        interpreter: PathBuf::from("/bin/sh"),
        interpreter_args: Vec::new(),
        script: WorkflowScriptSource::Inline {
            content: "dd if=/dev/zero bs=65536 count=32 | tr '\\0' 'A'".into(),
            expected_sha256: None,
            extension: Some("sh".into()),
        },
        payload: json!({}),
        workspace_root: ws.path().to_path_buf(),
        allow_workspace_write: false,
        network: WorkflowNetworkMode::Deny,
        extra_access: Default::default(),
        timeout: Duration::from_secs(10),
        limits: WorkflowResourceLimits::default(),
        launcher_bin: Some(launcher),
        env_overrides: Vec::new(),
    })
    .await
    .expect_err("output > 1 MiB must fail closed");
    assert_eq!(err.code(), ERR_WORKFLOW_OUTPUT_CAP_EXCEEDED);
    assert_eq!(WORKFLOW_MAX_OUTPUT_BYTES, 1024 * 1024);

    // 7. NetworkPolicy::Deny blocks socket creation/connect inside real OS sandbox.
    if let Ok(listener) = TcpListener::bind("127.0.0.1:0").await {
        let port = listener.local_addr().unwrap().port();
        let py = Path::new("/usr/bin").join("python3");
        if py.is_file() {
            let net_script = format!(
                "import socket\ntry:\n    s = socket.create_connection(('127.0.0.1', {port}), timeout=2)\n    s.close()\n    print('CONNECTED')\nexcept OSError as e:\n    print('NET_BLOCKED', e.errno)\n"
            );
            let net_res = run_sandboxed_workflow(&WorkflowRunRequest {
                interpreter: py,
                interpreter_args: Vec::new(),
                script: WorkflowScriptSource::Inline {
                    content: net_script,
                    expected_sha256: None,
                    extension: Some("py".into()),
                },
                payload: json!({}),
                workspace_root: ws.path().to_path_buf(),
                allow_workspace_write: false,
                network: WorkflowNetworkMode::Deny,
                extra_access: Default::default(),
                timeout: Duration::from_secs(10),
                limits: WorkflowResourceLimits::default(),
                launcher_bin: Some(find_sandbox_exec_bin().unwrap()),
                env_overrides: Vec::new(),
            })
            .await
            .expect("network-deny probe script should run");
            assert!(
                net_res.stdout.contains("NET_BLOCKED"),
                "NetworkPolicy::Deny must block TCP connect; stdout={} stderr={}",
                net_res.stdout,
                net_res.stderr
            );
            assert!(!net_res.stdout.contains("CONNECTED"));
        }
    }

    // 8. A detached grandchild holding stdout open cannot hang `run_sandboxed_workflow` past timeout.
    let start_detach = Instant::now();
    let detach_err = run_sandboxed_workflow(&WorkflowRunRequest {
        interpreter: PathBuf::from("/bin/sh"),
        interpreter_args: Vec::new(),
        script: WorkflowScriptSource::Inline {
            content: "(sleep 30) &\necho parent_exiting\n".into(),
            expected_sha256: None,
            extension: Some("sh".into()),
        },
        payload: json!({}),
        workspace_root: ws.path().to_path_buf(),
        allow_workspace_write: false,
        network: WorkflowNetworkMode::Deny,
        extra_access: Default::default(),
        timeout: Duration::from_millis(600),
        limits: WorkflowResourceLimits::default(),
        launcher_bin: Some(find_sandbox_exec_bin().unwrap()),
        env_overrides: Vec::new(),
    })
    .await
    .expect_err("detached background sleep holding stdout open must time out promptly");
    assert_eq!(detach_err.code(), "workflow_timeout");
    assert!(
        start_detach.elapsed() < Duration::from_secs(5),
        "must not hang waiting on detached grandchild; elapsed={:?}",
        start_detach.elapsed()
    );
}

#[cfg(windows)]
#[tokio::test]
async fn h28_dynamic_workflow_fails_closed_on_windows() {
    let ws = tempfile::tempdir().unwrap();
    let err = run_sandboxed_workflow(&WorkflowRunRequest {
        interpreter: std::env::current_exe().unwrap(),
        interpreter_args: Vec::new(),
        script: WorkflowScriptSource::Inline {
            content: "echo hi".into(),
            expected_sha256: None,
            extension: Some("sh".into()),
        },
        payload: json!({}),
        workspace_root: ws.path().to_path_buf(),
        allow_workspace_write: false,
        network: WorkflowNetworkMode::Deny,
        extra_access: Default::default(),
        timeout: Duration::from_secs(5),
        limits: WorkflowResourceLimits::default(),
        launcher_bin: None,
        env_overrides: Vec::new(),
    })
    .await
    .expect_err("Windows must fail closed with ERR_WORKFLOW_SANDBOX_REQUIRED");
    assert_eq!(err.code(), ERR_WORKFLOW_SANDBOX_REQUIRED);
}

/// Paths outside the workspace need a person for every single call, also in a full-access thread.
#[cfg(unix)]
#[tokio::test]
async fn workflow_run_asks_a_person_for_each_path_outside_the_workspace() {
    use goat2_contracts::{LogEvent, RequestOutcome};

    let launcher = find_sandbox_exec_bin().expect("run `cargo build -p goat2-sandbox` first");
    let env = TestEnv::start().await;
    let (thread_id, token) = env.start_thread("wf-ask", "codex", "gpt-6-astra").await;
    let outside = tempfile::tempdir().unwrap();
    let folder = std::fs::canonicalize(outside.path()).unwrap();
    std::fs::write(folder.join("note"), "from outside").unwrap();
    std::fs::create_dir_all(env.workspace_dir.join(".git/hooks")).unwrap();
    let call = async |id: &str, asks: Value| {
        let args = json!({
            "clientRequestId": id,
            "interpreter": "sh",
            "script": format!("cat '{}/note' || echo unreadable", folder.display()),
            "filesystemAsk": asks,
        });
        goat_call(&env.mcp_url, &token, "workflow.run", args).await
    };
    let requests = || {
        let lines = env.host.store().read_after(&thread_id, 0).unwrap();
        lines
            .into_iter()
            .filter_map(|line| match line.event {
                LogEvent::RequestOpened(request) => Some(request),
                _ => None,
            })
            .collect::<Vec<_>>()
    };
    let answer = async |id: &str, outcome| {
        let frame = ClientFrame::ResolveRequest {
            machine: None,
            req_id: format!("answer-{id}"),
            client_request_id: format!("answer-cm-{id}"),
            thread_id: thread_id.clone(),
            request_id: goat2_contracts::RequestId::new(id.to_owned()),
            outcome,
            option_id: None,
            text: None,
            answers: None,
        };
        env.host.command(frame).await.expect("answer the request");
    };
    let read_folder = json!([{ "path": folder, "access": "read", "recursive": true }]);

    // Nobody is asked about a path that can never be granted.
    for (path, access) in [
        (env.workspace_dir.join(".git/hooks"), "write"),
        (folder.join("missing"), "read"),
    ] {
        let refused = call("wf-ask-never", json!([{ "path": path, "access": access }])).await;
        assert_eq!(
            refused["error"]["reason"], "filesystem_ask_denied",
            "{refused}"
        );
    }
    assert!(requests().is_empty());

    let first = call("wf-ask-1", read_folder.clone()).await;
    assert_eq!(first["status"], "needs_human", "{first}");
    let request = requests().pop().unwrap();
    let shown = request.context.clone().unwrap();
    assert!(
        shown.contains(&format!("read {folder:?} and everything in it")),
        "{shown}"
    );
    assert!(!format!("{:?}", request.item).contains("AcceptForSession"));

    // The launcher is found next to the host binary in the app and through PATH here.
    // SAFETY: this test binary reads PATH only to find programs.
    unsafe {
        std::env::set_var(
            "PATH",
            format!("{}:/usr/bin:/bin", launcher.parent().unwrap().display()),
        );
    }
    answer(request.request_id.as_str(), RequestOutcome::Accept).await;
    let approved = call("wf-ask-1", read_folder.clone()).await;
    assert_eq!(approved["status"], "ok", "{approved}");
    assert_eq!(approved["value"]["stdout"], "from outside", "{approved}");

    // The approval was for that call only.
    let second = call("wf-ask-2", read_folder).await;
    assert_eq!(second["status"], "needs_human", "{second}");
    let request = requests().pop().unwrap();
    answer(request.request_id.as_str(), RequestOutcome::Decline).await;
    let declined = call(
        "wf-ask-2",
        json!([{ "path": folder, "access": "read", "recursive": true }]),
    )
    .await;
    assert_eq!(
        declined["error"]["reason"], "capability_denied",
        "{declined}"
    );
}

#[cfg(target_os = "linux")]
#[tokio::test]
async fn a_workflow_that_may_write_its_workspace_cannot_plant_a_git_hook() {
    let launcher = find_sandbox_exec_bin().expect("run `cargo build -p goat2-sandbox` first");
    let ws = tempfile::tempdir().unwrap();
    let git = ws.path().join(".git");
    for name in ["hooks", "objects", "refs"] {
        std::fs::create_dir_all(git.join(name)).unwrap();
    }
    std::fs::write(git.join("HEAD"), "ref: refs/heads/trunk\n").unwrap();
    let result = run_sandboxed_workflow(&WorkflowRunRequest {
        interpreter: PathBuf::from("/bin/sh"),
        interpreter_args: Vec::new(),
        script: WorkflowScriptSource::Inline {
            content: "echo x > made; echo x > .git/index; echo x > .git/hooks/pre-commit".into(),
            expected_sha256: None,
            extension: Some("sh".into()),
        },
        payload: json!({}),
        workspace_root: ws.path().to_path_buf(),
        allow_workspace_write: true,
        network: WorkflowNetworkMode::Deny,
        extra_access: Default::default(),
        timeout: Duration::from_secs(10),
        limits: WorkflowResourceLimits::default(),
        launcher_bin: Some(launcher),
        env_overrides: Vec::new(),
    })
    .await;
    assert!(!git.join("hooks/pre-commit").exists());
    match result {
        Ok(run) => {
            assert!(
                run.stderr.contains("Read-only file system"),
                "{}",
                run.stderr
            );
            assert!(ws.path().join("made").exists() && git.join("index").exists());
        }
        // A kernel that blocks user namespaces: goat2-sandbox tests/workspace_protect.rs checks when.
        Err(err) => {
            assert!(err.to_string().contains("linux_workspace_protect"), "{err}");
            assert!(!ws.path().join("made").exists());
        }
    }
}
