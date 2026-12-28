//! End-to-end HTTP MCP integration tests for the extended host control-plane surface:
//! - `goat_describe` discovery across all 19 extended paths, resources, and queries
//! - `environment.settings_schema`
//! - `mcp_server.list` & `mcp_server.status` (including secret canary redaction)
//! - `secret.list` (including MCP & provider secret canary redaction)
//! - `secret.fetch` (reaches the request rules, and stops at a secret without a site)
//! - `bot.list`, `bot.read`, `bot.create`, `bot.update` (and Main Bot invariants)
//! - `skill.list` & `skill.set_enabled` (global + built-in persistence and idempotency)
//! - `channel.list` & `channel.status`
//! - `settings.write` approval gate outside `full-access` vs direct execution inside `full-access`

// Links goat2-host-testkit: its pre-main constructor runs every git of this binary with the test config.
use goat2_host_mcp_dispatch::HostMcp as _;
use goat2_host_testkit as _;

use std::collections::{BTreeMap, HashSet};
use std::sync::Arc;
use std::time::{Duration, Instant};

use goat2_contracts::{
    ApprovalDecision, ClientFrame, LogEvent, MachineRef, McpSecretInput, McpServerInput,
    ModelSelection, ProviderConfigPatch, ProviderEnvironmentPatch, ProviderInstanceId,
    ProviderProbeResult, RequestKind, RequestOpened, RequestOrigin, RequestOutcome, RuntimeMode,
    ServerProviderAuth, ServerProviderAuthStatus, ServerProviderModel, ServerProviderState,
    ThreadId, ThreadKind, TurnItemBody,
};
use goat2_host::api::{McpHost, WsHost};
use goat2_host::core::{Host, HostOptions};
use goat2_host::engine::EngineFactory;
use goat2_host::engine::fake::{FakeCall, FakeEngine, FakeScript};
use goat2_host::http_guard::McpChallengeStore;
use goat2_host::stall::StallRecorder;
use goat2_host::store::LaneAStore;
use serde_json::{Value, json};
use tokio::net::TcpListener;

const EXTENDED_PATHS: [&str; 19] = [
    "environment.settings_schema",
    "bot.list",
    "bot.read",
    "bot.create",
    "bot.update",
    "mcp_server.list",
    "mcp_server.status",
    "skill.list",
    "skill.set_enabled",
    "secret.list",
    "secret.fetch",
    "secret.locate_peer_vault",
    "channel.list",
    "channel.status",
    "control.find",
    "control.plan",
    "control.run",
    "control.status",
    "control.undo",
];

// Security-critical keys pinned explicitly; full expected lists & counts are derived from
// goat2_host_ports::mcp::control_extended::SETTINGS_SCHEMA so adding a new HostSettings field
// cannot leave a second hardcoded count drifting in this test binary (#6675).
const CRITICAL_AGENT_WRITABLE_SETTINGS: &[&str] = &[
    "computerUseEnabled",
    "promptSuggestions",
    "mcpLazyStartServers",
    "mcpEagerServers",
    "automaticGitFetchInterval",
];

const CRITICAL_PERSON_ONLY_SETTINGS: &[&str] = &[
    "mcpServers",
    "cuaStrictInputGuards",
    "finalConfirm",
    "vaultFenceEnabled",
    "enforceWorkspaceTransferInFullAccess",
    "enableAgentBrowserAccess",
    "blockedBrowserHosts",
    "memoryEnabled",
    "memorySyncEnabled",
    "remoteLiveAccess",
];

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
        checked_at: "2026-12-01T00:00:00Z".to_owned(),
        message: None,
    }
}

fn sample_model(slug: &str, is_default: bool) -> ServerProviderModel {
    ServerProviderModel {
        slug: slug.to_owned(),
        name: slug.to_owned(),
        short_name: None,
        sub_provider: None,
        aliases: None,
        badge: None,
        is_custom: false,
        is_default: Some(is_default),
        is_legacy: Some(false),
        supports_text_generation: Some(true),
        capabilities: None,
    }
}

struct TestEnv {
    _dir: tempfile::TempDir,
    data_dir: std::path::PathBuf,
    workspace_dir: std::path::PathBuf,
    host: Host,
    codex: FakeEngine,
    mcp_url: String,
    server_task: tokio::task::JoinHandle<()>,
}

impl TestEnv {
    async fn start() -> Self {
        Self::start_with_bot(None).await
    }

    async fn start_with_bot(bot: Option<Value>) -> Self {
        Self::start_configured(bot, None).await
    }

    async fn start_configured(bot: Option<Value>, channels: Option<bool>) -> Self {
        let dir = tempfile::tempdir().unwrap();
        let data_dir = dir.path().join("data");
        let home_dir = dir.path().join("home");
        let workspace_dir = dir.path().join("workspace");
        std::fs::create_dir_all(&data_dir).unwrap();
        std::fs::create_dir_all(&home_dir).unwrap();
        std::fs::create_dir_all(&workspace_dir).unwrap();
        if let Some(bot) = bot {
            let bots_dir = data_dir.join("bots");
            std::fs::create_dir_all(&bots_dir).unwrap();
            let id = bot["botId"].as_str().unwrap();
            std::fs::write(bots_dir.join(format!("{id}.json")), bot.to_string()).unwrap();
        }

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
        let opts = match channels {
            Some(enabled) => HostOptions {
                bot_channels_enabled: enabled,
                ..opts
            }
            .with_slack_runtime(Arc::new(goat2_host_slack::SlackDispatch)),
            None => opts,
        };
        let (store, _) = LaneAStore::open(&data_dir).unwrap();
        let stall = StallRecorder::open(&data_dir).unwrap();

        let codex = FakeEngine::new(FakeScript {
            auto_finish: false,
            ..FakeScript::default()
        });
        codex.set_probe(Ok(sample_probe(vec![sample_model("gpt-6-astra", true)])));

        let grok = FakeEngine::new(FakeScript {
            auto_finish: false,
            ..FakeScript::default()
        });
        grok.set_probe(Ok(sample_probe(vec![sample_model("grok-4", true)])));

        let factories: BTreeMap<String, Arc<dyn EngineFactory>> = BTreeMap::from([
            (
                "codex".to_owned(),
                Arc::new(codex.clone()) as Arc<dyn EngineFactory>,
            ),
            ("grok".to_owned(), Arc::new(grok) as Arc<dyn EngineFactory>),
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
            mcp_url,
            server_task,
        }
    }

    async fn start_thread(&self, key: &str, mode: RuntimeMode) -> (ThreadId, String) {
        let resp = self
            .host
            .command(ClientFrame::StartThread {
                additional_workspace_roots: None,
                context_records: None,
                interaction_mode: None,
                attachments: None,
                machine: None,
                req_id: key.into(),
                client_request_id: format!("start-{key}"),
                kind: ThreadKind::User,
                title: Some(format!("thread-{key}")),
                bot_id: None,
                parent: None,
                side_chat_of: None,
                model_selection: Some(ModelSelection {
                    instance_id: "codex".into(),
                    model: "gpt-6-astra".into(),
                    options: None,
                }),
                runtime_mode: Some(mode),
                cwd: Some(self.workspace_dir.display().to_string()),
                text: Some("boot".into()),
                mode: None,
                workspace_strategy: None,
                project_id: None,
            })
            .await
            .unwrap();
        let tid = resp.thread_id.expect("threadId");

        let start = Instant::now();
        let token = loop {
            if let Some(token) = self.codex.calls().into_iter().rev().find_map(|c| match c {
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
            tokio::time::sleep(Duration::from_millis(10)).await;
        };
        (tid, token)
    }

    async fn shutdown(self) {
        let Self {
            _dir,
            data_dir: _,
            workspace_dir: _,
            host,
            codex: _,
            mcp_url: _,
            server_task,
        } = self;
        server_task.abort();
        let _ = server_task.await;
        host.shutdown().await;
        drop(host);
    }
}

#[tokio::test]
async fn bot_mcp_response_preserves_collision_ids_and_redacts_free_form_worktree() {
    // This valid generated bot ID contains a Luhn-valid card number as a substring.
    let bot_id = "bot_aaaa4111111111111111aaaaaaaaaaaa";
    let missing_id = "bot_bbbb4111111111111111bbbbbbbbbbbb";
    let worktree = "goat/aaaaaaaa-4111111111111111";
    let env = TestEnv::start_with_bot(Some(json!({
        "botId": bot_id,
        "name": "Collision bot",
        "purpose": "test",
        "face": { "shape": "squircle", "color": "zinc", "goat": false },
        "role": "member",
        "sessionThreadId": "collision-session",
        "defaultModelSelection": { "instanceId": "codex", "model": "gpt-6-astra" },
        "instructions": format!("checkout {worktree}")
    })))
    .await;
    let (_, token) = env
        .start_thread("collision-response", RuntimeMode::FullAccess)
        .await;

    let read = goat_call(&env.mcp_url, &token, "bot.read", json!({"botId": bot_id})).await;
    assert_eq!(read["status"], "ok", "{read}");
    assert_eq!(read["value"]["bot"]["botId"], bot_id);
    assert_eq!(
        read["value"]["bot"]["instructions"],
        "checkout goat/aaaaaaaa-[REDACTED]"
    );
    assert!(!read.to_string().contains(worktree), "{read}");

    let missing = goat_call(
        &env.mcp_url,
        &token,
        "bot.read",
        json!({"botId": missing_id}),
    )
    .await;
    assert_eq!(missing["status"], "error", "{missing}");
    assert_eq!(missing["error"]["reason"], "bot_not_found");
    assert_eq!(
        missing["error"]["message"],
        format!("Bot '{missing_id}' was not found.")
    );

    let sensitive = goat_call(
        &env.mcp_url,
        &token,
        "bot.read",
        json!({"botId": "4111111111111111"}),
    )
    .await;
    assert_eq!(sensitive["status"], "error", "{sensitive}");
    assert_eq!(
        sensitive["error"]["message"],
        "Bot '[REDACTED]' was not found."
    );
    env.shutdown().await;
}

async fn mcp_rpc(url: &str, token: &str, method: &str, params: Value) -> Value {
    let res = reqwest::Client::new()
        .post(url)
        .bearer_auth(token)
        .header("accept", "application/json, text/event-stream")
        .json(&json!({
            "jsonrpc": "2.0",
            "id": 1,
            "method": method,
            "params": params
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(res.status().as_u16(), 200);
    let body: Value = res.json().await.unwrap();
    assert!(body.get("error").is_none(), "JSON-RPC error: {body}");
    body["result"].clone()
}

async fn mcp_tool(url: &str, token: &str, name: &str, arguments: Value) -> Value {
    let result = mcp_rpc(
        url,
        token,
        "tools/call",
        json!({ "name": name, "arguments": arguments }),
    )
    .await;
    let text = result["content"][0]["text"]
        .as_str()
        .expect("MCP tool text response");
    serde_json::from_str(goat2_contracts::untrusted::untrusted_tool_json_text(text))
        .expect("JSON surface envelope")
}

async fn goat_call(url: &str, token: &str, path: &str, args: Value) -> Value {
    mcp_tool(
        url,
        token,
        "goat_call",
        json!({ "path": path, "args": args }),
    )
    .await
}

async fn goat_describe(url: &str, token: &str, args: Value) -> Value {
    mcp_tool(url, token, "goat_describe", args).await
}

async fn approve_handoff(host: &Host, tid: &ThreadId, handoff_id: &str, outcome: RequestOutcome) {
    host.command(ClientFrame::ResolveRequest {
        machine: None,
        req_id: format!("resolve-{handoff_id}"),
        client_request_id: format!("resolve-{handoff_id}-{outcome:?}"),
        thread_id: tid.clone(),
        request_id: handoff_id.into(),
        outcome,
        text: None,
        answers: None,
        option_id: None,
    })
    .await
    .unwrap();
}

fn opened_approval_requests(host: &Host, tid: &ThreadId) -> Vec<RequestOpened> {
    host.store()
        .read_after(tid, 0)
        .unwrap()
        .into_iter()
        .filter_map(|line| match line.event {
            LogEvent::RequestOpened(opened)
                if opened.kind == RequestKind::Approval
                    && opened.origin == Some(RequestOrigin::Engine) =>
            {
                Some(opened)
            }
            _ => None,
        })
        .collect()
}

fn find_opened_approval(host: &Host, tid: &ThreadId, handoff_id: &str) -> RequestOpened {
    opened_approval_requests(host, tid)
        .into_iter()
        .find(|opened| opened.request_id.as_str() == handoff_id)
        .unwrap_or_else(|| panic!("missing RequestOpened for handoffId '{handoff_id}'"))
}

fn assert_accept_decline_only(opened: &RequestOpened) {
    let item = opened
        .item
        .as_ref()
        .expect("approval RequestOpened must include TurnItem");
    match &item.body {
        TurnItemBody::ApprovalRequest { options, .. } => {
            let decisions: Vec<ApprovalDecision> = options
                .as_ref()
                .expect("approval options present")
                .iter()
                .map(|o| o.decision.clone())
                .collect();
            assert_eq!(
                decisions,
                vec![ApprovalDecision::Accept, ApprovalDecision::Decline],
                "bot.write approval must offer Accept/Decline only (never AcceptForSession)"
            );
        }
        other => panic!("expected ApprovalRequest item, got {other:?}"),
    }
}

async fn goat_call_with_bot_write_approval(
    env: &TestEnv,
    tid: &ThreadId,
    token: &str,
    path: &str,
    args: Value,
) -> (String, Value) {
    // In full-access, bot.create and bot.update run directly with no approval card.
    if env
        .host
        .store()
        .card(tid)
        .is_some_and(|card| card.engine.runtime_mode == RuntimeMode::FullAccess)
    {
        let approvals_before = opened_approval_requests(&env.host, tid).len();
        let first = goat_call(&env.mcp_url, token, path, args).await;
        assert_ne!(
            first["status"], "needs_human",
            "{path} must not ask for bot.write approval in full-access: {first}"
        );
        assert_eq!(
            opened_approval_requests(&env.host, tid).len(),
            approvals_before,
            "{path} must not open an approval card in full-access"
        );
        return (String::new(), first);
    }
    let first = goat_call(&env.mcp_url, token, path, args.clone()).await;
    assert_eq!(
        first["status"], "needs_human",
        "{path} must require explicit bot.write approval outside full-access: {first}"
    );
    assert_eq!(first["handoff"]["kind"], "approval");
    assert_eq!(first["handoff"]["targetPath"], path);
    let handoff_id = first["handoff"]["handoffId"]
        .as_str()
        .expect("handoffId present")
        .to_owned();
    let opened = find_opened_approval(&env.host, tid, &handoff_id);
    assert_accept_decline_only(&opened);
    if path == "bot.update"
        && let Some(bot_id) = args.get("botId").and_then(Value::as_str)
    {
        let context = opened.context.as_deref().unwrap_or("");
        assert!(
            context.contains(bot_id),
            "bot.update approval prompt must name target botId '{bot_id}': {context}"
        );
    }
    if let Some(machine) = args.get("defaultWorkMachineId") {
        let context = opened.context.as_deref().unwrap_or("");
        assert!(
            context.contains(
                machine
                    .as_str()
                    .unwrap_or("clears the bot's default work machine")
            ),
            "{context}"
        );
    }
    approve_handoff(&env.host, tid, &handoff_id, RequestOutcome::Accept).await;
    let second = goat_call(&env.mcp_url, token, path, args).await;
    (handoff_id, second)
}

#[tokio::test]
async fn describe_discovers_all_twelve_extended_control_paths() {
    let env = TestEnv::start().await;
    let (_, token) = env.start_thread("describe", RuntimeMode::FullAccess).await;

    // 1. Direct path lookup with full detail verifies schema and guide presence.
    for path in EXTENDED_PATHS {
        let res = goat_describe(
            &env.mcp_url,
            &token,
            json!({ "path": path, "detail": "full" }),
        )
        .await;
        assert_eq!(res["status"], "ok", "describe failed for {path}: {res}");
        assert_eq!(res["value"]["depth"], "path", "{path}: {res}");
        let entry = &res["value"]["entry"];
        assert_eq!(entry["path"], path, "{res}");
        assert_eq!(
            entry["inputSchema"]["type"], "object",
            "{path} should expose an object inputSchema: {entry}"
        );
        assert!(
            entry["summary"].as_str().is_some_and(|s| !s.is_empty()),
            "{path} should have a summary: {entry}"
        );
        assert!(
            entry["guide"].as_str().is_some_and(|s| !s.is_empty()),
            "{path} should have a guide: {entry}"
        );
    }

    // 2. Resource lookup discovers all paths under each resource.
    for (resource, expected) in [
        (
            "bot",
            vec!["bot.list", "bot.read", "bot.create", "bot.update"],
        ),
        ("mcp_server", vec!["mcp_server.list", "mcp_server.status"]),
        ("skill", vec!["skill.list", "skill.set_enabled"]),
        (
            "secret",
            vec!["secret.list", "secret.fetch", "secret.locate_peer_vault"],
        ),
        ("channel", vec!["channel.list", "channel.status"]),
        ("environment", vec!["environment.settings_schema"]),
        (
            "control",
            vec![
                "control.find",
                "control.plan",
                "control.run",
                "control.status",
                "control.undo",
            ],
        ),
    ] {
        let res = goat_describe(&env.mcp_url, &token, json!({ "path": resource })).await;
        assert_eq!(
            res["status"], "ok",
            "resource describe failed for {resource}: {res}"
        );
        assert_eq!(res["value"]["depth"], "resource");
        let found: HashSet<&str> = res["value"]["entries"]
            .as_array()
            .unwrap()
            .iter()
            .filter_map(|e| e["path"].as_str())
            .collect();
        for path in expected {
            assert!(
                found.contains(path),
                "resource '{resource}' missing '{path}' in {found:?}"
            );
        }
    }

    // 3. Query search finds each extended domain.
    for (query, expected_path) in [
        ("settings schema", "environment.settings_schema"),
        ("bot", "bot.create"),
        ("mcp_server", "mcp_server.status"),
        ("skill", "skill.set_enabled"),
        ("secret", "secret.list"),
        ("channel", "channel.status"),
    ] {
        let res = goat_describe(&env.mcp_url, &token, json!({ "query": query, "limit": 50 })).await;
        assert_eq!(res["status"], "ok", "query '{query}' failed: {res}");
        assert_eq!(res["value"]["depth"], "search");
        let paths: Vec<&str> = res["value"]["entries"]
            .as_array()
            .unwrap()
            .iter()
            .filter_map(|e| e["path"].as_str())
            .collect();
        assert!(
            paths.contains(&expected_path),
            "query '{query}' did not return '{expected_path}': {paths:?}"
        );
    }

    env.shutdown().await;
}

#[tokio::test]
async fn environment_settings_schema_covers_all_host_settings_and_filters() {
    let env = TestEnv::start().await;
    let (_, token) = env.start_thread("schema", RuntimeMode::FullAccess).await;

    let all = goat_call(
        &env.mcp_url,
        &token,
        "environment.settings_schema",
        json!({}),
    )
    .await;
    assert_eq!(all["status"], "ok", "{all}");
    let schema = &goat2_host_ports::mcp::control_extended::SETTINGS_SCHEMA;
    let agent_writable_keys: Vec<&str> = schema
        .iter()
        .filter(|spec| spec.writable_by == "agent")
        .map(|spec| spec.key)
        .collect();
    let person_only_keys: Vec<&str> = schema
        .iter()
        .filter(|spec| spec.writable_by == "person_only")
        .map(|spec| spec.key)
        .collect();
    assert_eq!(
        agent_writable_keys.len() + person_only_keys.len(),
        schema.len(),
        "every SETTINGS_SCHEMA entry must be either agent or person_only"
    );
    for key in CRITICAL_AGENT_WRITABLE_SETTINGS {
        assert!(
            agent_writable_keys.contains(key),
            "critical agent-writable key '{key}' missing from SETTINGS_SCHEMA"
        );
    }
    for key in CRITICAL_PERSON_ONLY_SETTINGS {
        assert!(
            person_only_keys.contains(key),
            "critical person-only key '{key}' missing from SETTINGS_SCHEMA"
        );
    }

    assert_eq!(all["value"]["total"], schema.len());
    assert_eq!(
        all["value"]["agentWritableCount"],
        agent_writable_keys.len()
    );
    assert_eq!(all["value"]["personOnlyCount"], person_only_keys.len());

    let entries = all["value"]["settings"].as_array().unwrap();
    let by_key: BTreeMap<&str, &Value> = entries
        .iter()
        .map(|entry| (entry["key"].as_str().unwrap(), entry))
        .collect();

    for key in &agent_writable_keys {
        let entry = by_key
            .get(key)
            .unwrap_or_else(|| panic!("missing agent-writable setting '{key}'"));
        assert_eq!(entry["writableBy"], "agent", "{key}: {entry}");
        assert_eq!(entry["readableByAgent"], true, "{key}: {entry}");
        assert!(entry["type"].as_str().is_some_and(|s| !s.is_empty()));
        assert!(entry["description"].as_str().is_some_and(|s| !s.is_empty()));
    }

    for key in &person_only_keys {
        let entry = by_key
            .get(key)
            .unwrap_or_else(|| panic!("missing person-only setting '{key}'"));
        assert_eq!(entry["writableBy"], "person_only", "{key}: {entry}");
        assert_eq!(entry["readableByAgent"], false, "{key}: {entry}");
        assert!(
            entry["reason"].as_str().is_some_and(|s| !s.is_empty()),
            "person-only key '{key}' must explain why: {entry}"
        );
    }

    // Filter by writableBy: "agent"
    let agent_only = goat_call(
        &env.mcp_url,
        &token,
        "environment.settings_schema",
        json!({ "writableBy": "agent" }),
    )
    .await;
    assert_eq!(agent_only["status"], "ok");
    assert_eq!(agent_only["value"]["total"], agent_writable_keys.len());
    assert_eq!(
        agent_only["value"]["agentWritableCount"],
        agent_writable_keys.len()
    );
    assert_eq!(agent_only["value"]["personOnlyCount"], 0);

    // Filter by writableBy: "person_only"
    let person_only = goat_call(
        &env.mcp_url,
        &token,
        "environment.settings_schema",
        json!({ "writableBy": "person_only" }),
    )
    .await;
    assert_eq!(person_only["status"], "ok");
    assert_eq!(person_only["value"]["total"], person_only_keys.len());
    assert_eq!(person_only["value"]["agentWritableCount"], 0);
    assert_eq!(
        person_only["value"]["personOnlyCount"],
        person_only_keys.len()
    );

    // Filter by explicit keys
    let subset = goat_call(
        &env.mcp_url,
        &token,
        "environment.settings_schema",
        json!({ "keys": ["computerUseEnabled", "mcpServers", "memoryEnabled"] }),
    )
    .await;
    assert_eq!(subset["status"], "ok");
    assert_eq!(subset["value"]["total"], 3);
    assert_eq!(subset["value"]["agentWritableCount"], 1);
    assert_eq!(subset["value"]["personOnlyCount"], 2);

    // Reject unknown keys
    let bad_key = goat_call(
        &env.mcp_url,
        &token,
        "environment.settings_schema",
        json!({ "keys": ["noSuchSettingKey"] }),
    )
    .await;
    assert_eq!(bad_key["status"], "error", "{bad_key}");
    assert_eq!(bad_key["error"]["reason"], "unknown_setting");

    // Reject invalid writableBy enum
    let bad_filter = goat_call(
        &env.mcp_url,
        &token,
        "environment.settings_schema",
        json!({ "writableBy": "root" }),
    )
    .await;
    assert_eq!(bad_filter["status"], "error", "{bad_filter}");
    assert_eq!(bad_filter["error"]["reason"], "invalid_params");

    env.shutdown().await;
}

#[tokio::test]
async fn mcp_server_list_and_status_security_canary_never_leaks_secrets() {
    const CANARY: &str = "sk-canary-super-secret-999";
    const CANARY_PG_PASS: &str = "S3cr3tPassw0rd";
    const CANARY_HEADER_ARG: &str = "xapi_canary_777";
    const CANARY_ENV_ARG: &str = "plain_env_arg_canary_666";
    const CANARY_PATH_TOKEN: &str = "path_token_canary_555";
    const CANARY_QUERY_TOKEN: &str = "query_canary_444";
    const ALL_CANARIES: [&str; 6] = [
        CANARY,
        CANARY_PG_PASS,
        CANARY_HEADER_ARG,
        CANARY_ENV_ARG,
        CANARY_PATH_TOKEN,
        CANARY_QUERY_TOKEN,
    ];
    let assert_no_canaries = |label: &str, payload: &Value| {
        let serialized = payload.to_string();
        for secret in ALL_CANARIES {
            assert!(
                !serialized.contains(secret),
                "canary secret '{secret}' leaked in {label}: {payload}"
            );
        }
    };

    let env = TestEnv::start().await;
    let (_, token) = env
        .start_thread("mcp-servers", RuntimeMode::FullAccess)
        .await;

    // Configure both stdio and http external MCP servers carrying both generic and non-generic
    // credential canaries (Postgres URI, -H header arg, KEY=value arg, URL path token & query).
    env.host
        .command(ClientFrame::UpsertMcpServer {
            machine: None,
            req_id: "mcp-1".into(),
            client_request_id: "upsert-stdio".into(),
            name: "alpha-stdio".into(),
            server: McpServerInput::Stdio {
                enabled: true,
                command: "/usr/bin/env".into(),
                args: vec![
                    "mcp-runner".into(),
                    format!("postgres://admin:{CANARY_PG_PASS}@db.internal/app"),
                    format!("https://h.example/sse?key={CANARY_QUERY_TOKEN}"),
                    "-H".into(),
                    format!("X-Api-Key: {CANARY_HEADER_ARG}"),
                    format!("API_KEY={CANARY_ENV_ARG}"),
                    format!("--token={CANARY}"),
                    "--api-key".into(),
                    CANARY.to_owned(),
                ],
                env: BTreeMap::from([(
                    "API_KEY".to_owned(),
                    McpSecretInput::Value {
                        value: CANARY.to_owned(),
                    },
                )]),
            },
        })
        .await
        .unwrap();

    env.host
        .command(ClientFrame::UpsertMcpServer {
            machine: None,
            req_id: "mcp-2".into(),
            client_request_id: "upsert-http".into(),
            name: "beta-http".into(),
            server: McpServerInput::Http {
                enabled: true,
                url: format!("https://mcp.example.com:8443/api/mcp/s/{CANARY_PATH_TOKEN}/mcp"),
                headers: BTreeMap::from([(
                    "Authorization".to_owned(),
                    McpSecretInput::Value {
                        value: format!("Bearer {CANARY}"),
                    },
                )]),
            },
        })
        .await
        .unwrap();

    env.host
        .command(ClientFrame::UpsertMcpServer {
            machine: None,
            req_id: "mcp-3".into(),
            client_request_id: "upsert-disabled".into(),
            name: "gamma-disabled".into(),
            server: McpServerInput::Stdio {
                enabled: false,
                command: "/bin/echo".into(),
                args: vec![],
                env: BTreeMap::new(),
            },
        })
        .await
        .unwrap();

    // 1. mcp_server.list (all & enabledOnly)
    let list_all = goat_call(&env.mcp_url, &token, "mcp_server.list", json!({})).await;
    assert_eq!(list_all["status"], "ok", "{list_all}");
    assert_no_canaries("mcp_server.list", &list_all);
    assert_eq!(list_all["value"]["total"], 3);

    let list_enabled = goat_call(
        &env.mcp_url,
        &token,
        "mcp_server.list",
        json!({ "enabledOnly": true }),
    )
    .await;
    assert_eq!(list_enabled["status"], "ok", "{list_enabled}");
    assert_eq!(list_enabled["value"]["total"], 2);
    assert_no_canaries("filtered mcp_server.list", &list_enabled);

    let servers = list_enabled["value"]["servers"].as_array().unwrap();
    let stdio_srv = servers
        .iter()
        .find(|s| s["name"] == "alpha-stdio")
        .expect("alpha-stdio present");
    assert_eq!(stdio_srv["transport"], "stdio");
    assert_eq!(stdio_srv["enabled"], true);
    assert_eq!(stdio_srv["command"], "env");
    assert!(
        stdio_srv.get("args").is_none(),
        "raw stdio args must never be returned: {stdio_srv}"
    );
    assert_eq!(stdio_srv["argsCount"], 9);
    assert_eq!(stdio_srv["envKeys"][0]["key"], "API_KEY");
    assert_eq!(stdio_srv["envKeys"][0]["hasValue"], true);
    assert_eq!(stdio_srv["envKeys"][0]["source"], "stored");
    assert!(
        stdio_srv["engineCompatibility"]
            .as_array()
            .is_some_and(|arr| !arr.is_empty()),
        "expected engineCompatibility entries: {stdio_srv}"
    );

    let http_srv = servers
        .iter()
        .find(|s| s["name"] == "beta-http")
        .expect("beta-http present");
    assert_eq!(http_srv["transport"], "http");
    assert_eq!(http_srv["url"], "https://mcp.example.com:8443");
    assert_eq!(http_srv["headerKeys"][0]["key"], "Authorization");
    assert_eq!(http_srv["headerKeys"][0]["hasValue"], true);
    let grok_compat = http_srv["engineCompatibility"]
        .as_array()
        .unwrap()
        .iter()
        .find(|c| c["driver"] == "grok")
        .expect("grok compatibility entry");
    assert_eq!(grok_compat["supported"], false);
    let codex_compat = http_srv["engineCompatibility"]
        .as_array()
        .unwrap()
        .iter()
        .find(|c| c["driver"] == "codex")
        .expect("codex compatibility entry");
    assert_eq!(codex_compat["supported"], true);

    // 2. mcp_server.status (all)
    let status_all = goat_call(&env.mcp_url, &token, "mcp_server.status", json!({})).await;
    assert_eq!(status_all["status"], "ok", "{status_all}");
    assert_no_canaries("mcp_server.status", &status_all);
    assert_eq!(status_all["value"]["total"], 3);
    assert_eq!(status_all["value"]["readyCount"], 2);
    assert_eq!(status_all["value"]["disabledCount"], 1);
    assert_eq!(status_all["value"]["missingSecretsCount"], 0);
    assert_eq!(status_all["value"]["secretStoreReady"], true);

    // 3. mcp_server.status (single server)
    let status_one = goat_call(
        &env.mcp_url,
        &token,
        "mcp_server.status",
        json!({ "name": "beta-http" }),
    )
    .await;
    assert_eq!(status_one["status"], "ok", "{status_one}");
    assert_no_canaries("single mcp_server.status", &status_one);
    assert_eq!(status_one["value"]["server"]["status"], "ready");
    assert_eq!(
        status_one["value"]["server"]["url"],
        "https://mcp.example.com:8443"
    );
    assert_eq!(status_one["value"]["server"]["presentSecretCount"], 1);
    assert_eq!(
        status_one["value"]["server"]["missingSecretKeys"],
        json!([])
    );

    // 4. Unknown server returns not_found / mcp_server_not_found
    let missing = goat_call(
        &env.mcp_url,
        &token,
        "mcp_server.status",
        json!({ "name": "does-not-exist" }),
    )
    .await;
    assert_eq!(missing["status"], "error", "{missing}");
    assert_eq!(missing["error"]["code"], "not_found");
    assert_eq!(missing["error"]["reason"], "mcp_server_not_found");

    env.shutdown().await;
}

#[tokio::test]
async fn secret_list_security_canary_returns_metadata_only() {
    const MCP_CANARY: &str = "sk-canary-super-secret-999";
    const PROVIDER_CANARY: &str = "sk-canary-provider-secret-888";

    let env = TestEnv::start().await;
    let (_, token) = env.start_thread("secrets", RuntimeMode::FullAccess).await;

    // Seed an external MCP server secret.
    env.host
        .command(ClientFrame::UpsertMcpServer {
            machine: None,
            req_id: "sec-1".into(),
            client_request_id: "sec-upsert-mcp".into(),
            name: "vault-mcp".into(),
            server: McpServerInput::Stdio {
                enabled: true,
                command: "/bin/true".into(),
                args: vec![],
                env: BTreeMap::from([(
                    "API_KEY".to_owned(),
                    McpSecretInput::Value {
                        value: MCP_CANARY.to_owned(),
                    },
                )]),
            },
        })
        .await
        .unwrap();

    // Seed a provider environment secret.
    env.host
        .command(ClientFrame::SetProviderInstance {
            req_id: "sec-2".into(),
            client_request_id: "sec-set-provider".into(),
            instance_id: ProviderInstanceId::new("codex"),
            driver: "codex".to_owned(),
            acp_agent_id: None,
            enabled: true,
            display_name: None,
            config: ProviderConfigPatch::default(),
            environment: vec![ProviderEnvironmentPatch {
                name: "CANARY_PROVIDER_TOKEN".to_owned(),
                value: Some(PROVIDER_CANARY.to_owned()),
                sensitive: Some(true),
            }],
            create_only: false,
            machine: None,
        })
        .await
        .unwrap();

    // All scopes
    let all = goat_call(&env.mcp_url, &token, "secret.list", json!({})).await;
    assert_eq!(all["status"], "ok", "{all}");
    let serialized = all.to_string();
    assert!(
        !serialized.contains(MCP_CANARY),
        "MCP canary secret leaked in secret.list: {serialized}"
    );
    assert!(
        !serialized.contains(PROVIDER_CANARY),
        "provider canary secret leaked in secret.list: {serialized}"
    );
    assert_eq!(all["value"]["secretStoreAvailable"], true);
    assert!(
        all["value"]["guidance"]
            .as_str()
            .is_some_and(|g| g.contains("handoff.create")),
        "guidance should reference handoff.create: {all}"
    );

    let items = all["value"]["secrets"].as_array().unwrap();
    assert!(items.iter().any(|s| {
        s["scope"] == "mcp_server"
            && s["owner"] == "vault-mcp"
            && s["name"] == "API_KEY"
            && s["present"] == true
    }));
    assert!(items.iter().any(|s| {
        s["scope"] == "provider"
            && s["owner"] == "codex"
            && s["name"] == "CANARY_PROVIDER_TOKEN"
            && s["present"] == true
    }));

    // Scoped: mcp_server only
    let mcp_only = goat_call(
        &env.mcp_url,
        &token,
        "secret.list",
        json!({ "scope": "mcp_server" }),
    )
    .await;
    assert_eq!(mcp_only["status"], "ok");
    assert!(!mcp_only.to_string().contains(MCP_CANARY));
    assert!(!mcp_only.to_string().contains(PROVIDER_CANARY));
    assert!(
        mcp_only["value"]["secrets"]
            .as_array()
            .unwrap()
            .iter()
            .all(|s| s["scope"] == "mcp_server")
    );

    // Scoped: provider only
    let provider_only = goat_call(
        &env.mcp_url,
        &token,
        "secret.list",
        json!({ "scope": "provider" }),
    )
    .await;
    assert_eq!(provider_only["status"], "ok");
    assert!(!provider_only.to_string().contains(MCP_CANARY));
    assert!(!provider_only.to_string().contains(PROVIDER_CANARY));
    assert!(
        provider_only["value"]["secrets"]
            .as_array()
            .unwrap()
            .iter()
            .all(|s| s["scope"] == "provider")
    );

    env.shutdown().await;
}

#[tokio::test]
async fn secret_fetch_runs_through_mcp_and_stops_at_a_secret_without_a_site() {
    const CANARY: &str = "shop-canary-value-123456";
    let env = TestEnv::start().await;
    let (tid, token) = env.start_thread("fetch", RuntimeMode::FullAccess).await;
    env.host
        .command(ClientFrame::CreateSecret {
            req_id: "fetch-1".into(),
            client_request_id: "fetch-create".into(),
            name: "SHOP_KEY".into(),
            scope: goat2_contracts::SecretScope::Global,
            domain: None,
            description: None,
            value: goat2_contracts::SecretPlaintext::new(CANARY),
            machine: None,
        })
        .await
        .unwrap();

    // .invalid never resolves, so a call that went past the site check would answer dns_failed.
    let call = json!({
        "secret": "SHOP_KEY",
        "url": "https://api.example.invalid/v1",
        "headers": {"Authorization": "Bearer {{secret}}"},
        "clientRequestId": "fetch-call-1",
    });
    // Full access asks too. The card does not use up the clientRequestId.
    let asked = goat_call(&env.mcp_url, &token, "secret.fetch", call.clone()).await;
    assert_eq!(asked["status"], "needs_human", "{asked}");
    let handoff_id = asked["handoff"]["handoffId"].as_str().unwrap();
    approve_handoff(&env.host, &tid, handoff_id, RequestOutcome::Accept).await;
    let refused = goat_call(&env.mcp_url, &token, "secret.fetch", call.clone()).await;
    assert_eq!(refused["status"], "error", "{refused}");
    assert_eq!(refused["error"]["reason"], "host_not_allowed", "{refused}");
    assert!(!refused.to_string().contains(CANARY), "{refused}");

    for (field, value) in [("host", json!("other-machine")), ("extra", json!(true))] {
        let mut bad = call.clone();
        bad[field] = value;
        let refused = goat_call(&env.mcp_url, &token, "secret.fetch", bad).await;
        assert_eq!(
            refused["error"]["reason"], "invalid_params",
            "{field}: {refused}"
        );
    }

    env.shutdown().await;
}

#[tokio::test]
async fn bot_crud_and_main_bot_invariants() {
    let env = TestEnv::start().await;
    // Auto: outside full-access every bot.write call goes through the person's approval card
    // (full-access runs them directly; see extended_write_paths_require_settings_write_approval_outside_full_access).
    let (tid, token) = env.start_thread("bots", RuntimeMode::Auto).await;

    // Disable `grok` so we can verify disabled-provider rejection.
    env.host
        .command(ClientFrame::SetProviderInstance {
            req_id: "disable-grok".into(),
            client_request_id: "disable-grok".into(),
            instance_id: ProviderInstanceId::new("grok"),
            driver: "grok".to_owned(),
            acp_agent_id: None,
            enabled: false,
            display_name: None,
            config: ProviderConfigPatch::default(),
            environment: vec![],
            create_only: false,
            machine: None,
        })
        .await
        .unwrap();

    // 1. bot.list includes the Main Bot.
    let list = goat_call(&env.mcp_url, &token, "bot.list", json!({})).await;
    assert_eq!(list["status"], "ok", "{list}");
    let main_bot = list["value"]["bots"]
        .as_array()
        .unwrap()
        .iter()
        .find(|b| b["role"] == "main")
        .expect("main bot must exist");
    let main_bot_id = main_bot["botId"].as_str().unwrap().to_owned();
    let original_main_instructions = main_bot.get("instructions").cloned().unwrap_or(Value::Null);

    // 2. bot.read reads Main Bot and rejects unknown botId.
    let read_main = goat_call(
        &env.mcp_url,
        &token,
        "bot.read",
        json!({ "botId": main_bot_id }),
    )
    .await;
    assert_eq!(read_main["status"], "ok", "{read_main}");
    assert_eq!(read_main["value"]["bot"]["role"], "main");

    let missing_bot = goat_call(
        &env.mcp_url,
        &token,
        "bot.read",
        json!({ "botId": "bot_does_not_exist" }),
    )
    .await;
    assert_eq!(missing_bot["status"], "error", "{missing_bot}");
    assert_eq!(missing_bot["error"]["code"], "not_found");
    assert_eq!(missing_bot["error"]["reason"], "bot_not_found");

    // 3. Outside FullAccess, bot.create requires explicit Accept/Decline bot.write approval, then
    //    creates a member bot cleanly and persists it (using DEFAULT_FACE squircle/zinc).
    let create_payload = json!({
        "name": "Ops Helper",
        "purpose": "Monitors builds and alerts",
        "defaultModelSelection": { "instanceId": "codex", "model": "gpt-6-astra" },
        "instructions": "Keep updates concise.",
        "clientRequestId": "create-ops-1"
    });
    let (_create_handoff_id, created) =
        goat_call_with_bot_write_approval(&env, &tid, &token, "bot.create", create_payload.clone())
            .await;
    assert_eq!(created["status"], "ok", "{created}");
    let member_id = created["value"]["bot"]["botId"]
        .as_str()
        .unwrap()
        .to_owned();
    assert_eq!(created["value"]["bot"]["role"], "member");
    assert_eq!(created["value"]["bot"]["name"], "Ops Helper");
    assert_eq!(
        created["value"]["bot"]["face"],
        json!({ "shape": "squircle", "color": "zinc", "goat": false })
    );
    assert_eq!(created["value"]["instructionsApplied"], true);
    assert_eq!(
        created["value"]["bot"]["instructions"],
        "Keep updates concise."
    );

    // Replaying bot.create with the same clientRequestId must return the exact same bot and
    // never create a duplicate.
    let replayed_create = goat_call(&env.mcp_url, &token, "bot.create", create_payload).await;
    assert_eq!(replayed_create["status"], "ok", "{replayed_create}");
    assert_eq!(replayed_create["value"]["bot"]["botId"], member_id);

    // Filter bot.list by role.
    let members = goat_call(
        &env.mcp_url,
        &token,
        "bot.list",
        json!({ "role": "member" }),
    )
    .await;
    assert_eq!(members["status"], "ok");
    assert_eq!(members["value"]["total"], 1);
    assert_eq!(members["value"]["bots"][0]["botId"], member_id);

    // 4. bot.create pre-auth validation & invariant rejections fail immediately and open ZERO
    //    approval cards.
    let approvals_before_create_checks = opened_approval_requests(&env.host, &tid).len();

    let blank_name = goat_call(
        &env.mcp_url,
        &token,
        "bot.create",
        json!({ "name": "   ", "clientRequestId": "bad-name" }),
    )
    .await;
    assert_eq!(blank_name["status"], "error");
    assert_eq!(blank_name["error"]["reason"], "invalid_params");

    let invalid_face = goat_call(
        &env.mcp_url,
        &token,
        "bot.create",
        json!({
            "name": "Bad Face",
            "face": { "shape": "circle", "color": "#4f46e5", "goat": false },
            "clientRequestId": "bad-face-enum"
        }),
    )
    .await;
    assert_eq!(invalid_face["status"], "error", "{invalid_face}");
    assert_eq!(invalid_face["error"]["reason"], "invalid_params");

    let goat_mark = goat_call(
        &env.mcp_url,
        &token,
        "bot.create",
        json!({
            "name": "Impostor",
            "face": { "shape": "round", "color": "ember", "goat": true },
            "clientRequestId": "bad-face-goat"
        }),
    )
    .await;
    assert_eq!(goat_mark["status"], "error", "{goat_mark}");
    assert_eq!(goat_mark["error"]["code"], "permission_denied");
    assert_eq!(goat_mark["error"]["reason"], "not_allowed");

    let unknown_provider = goat_call(
        &env.mcp_url,
        &token,
        "bot.create",
        json!({
            "name": "Unknown Provider Bot",
            "defaultModelSelection": { "instanceId": "missingProvider", "model": "some-model" },
            "clientRequestId": "bad-provider-1"
        }),
    )
    .await;
    assert_eq!(unknown_provider["status"], "error", "{unknown_provider}");
    assert_eq!(
        unknown_provider["error"]["reason"],
        "invalid_model_selection"
    );

    let disabled_provider = goat_call(
        &env.mcp_url,
        &token,
        "bot.create",
        json!({
            "name": "Disabled Provider Bot",
            "defaultModelSelection": { "instanceId": "grok", "model": "grok-4" },
            "clientRequestId": "bad-provider-2"
        }),
    )
    .await;
    assert_eq!(disabled_provider["status"], "error", "{disabled_provider}");
    assert_eq!(
        disabled_provider["error"]["reason"],
        "invalid_model_selection"
    );

    assert_eq!(
        opened_approval_requests(&env.host, &tid).len(),
        approvals_before_create_checks,
        "invalid bot.create calls must fail pre-auth validation without opening any approval cards"
    );

    // 5. bot.update succeeds on valid member updates after explicit bot.write approval, and
    //    replays cleanly with the same clientRequestId.
    let update_payload = json!({
        "botId": member_id,
        "name": "Release Helper",
        "purpose": "Tracks release checklists",
        "instructions": "Always report verification status.",
        "clientRequestId": "update-ops-1"
    });
    let (member_update_handoff_id, updated) =
        goat_call_with_bot_write_approval(&env, &tid, &token, "bot.update", update_payload.clone())
            .await;
    assert_eq!(updated["status"], "ok", "{updated}");
    assert_eq!(updated["value"]["bot"]["name"], "Release Helper");
    assert_eq!(
        updated["value"]["bot"]["purpose"],
        "Tracks release checklists"
    );
    assert_eq!(
        updated["value"]["bot"]["instructions"],
        "Always report verification status."
    );

    let replayed_update = goat_call(&env.mcp_url, &token, "bot.update", update_payload).await;
    assert_eq!(replayed_update["status"], "ok", "{replayed_update}");
    assert_eq!(replayed_update["value"]["bot"]["name"], "Release Helper");

    let machine_patch = |id: Value, key: &str| json!({"botId":member_id,"defaultWorkMachineId":id,"clientRequestId":key});
    let (_, set) = goat_call_with_bot_write_approval(
        &env,
        &tid,
        &token,
        "bot.update",
        machine_patch(json!("desk-a"), "machine-set"),
    )
    .await;
    assert_eq!(
        set["value"]["bot"]["defaultWorkMachineId"], "desk-a",
        "{set}"
    );
    let read = goat_call(&env.mcp_url, &token, "bot.read", json!({"botId":member_id})).await;
    assert_eq!(read["value"]["bot"]["defaultWorkMachineId"], "desk-a");
    let list = goat_call(&env.mcp_url, &token, "bot.list", json!({})).await;
    assert!(
        list["value"]["bots"]
            .as_array()
            .unwrap()
            .iter()
            .any(|bot| bot["botId"] == member_id && bot["defaultWorkMachineId"] == "desk-a")
    );
    let (_, cleared) = goat_call_with_bot_write_approval(
        &env,
        &tid,
        &token,
        "bot.update",
        machine_patch(Value::Null, "machine-clear"),
    )
    .await;
    assert_eq!(cleared["status"], "ok", "{cleared}");
    assert!(
        cleared["value"]["bot"]
            .get("defaultWorkMachineId")
            .is_none()
    );

    // 5b. Outside FullAccess and immediately after approving a member bot update in the same run,
    //     attempting to overwrite Main Bot's instructions MUST return needs_human with
    //     Accept/Decline-only options naming Main Bot's botId, and MUST NOT modify Main Bot.
    let main_instructions_gated = goat_call(
        &env.mcp_url,
        &token,
        "bot.update",
        json!({
            "botId": main_bot_id,
            "instructions": "Overwrite main bot instructions without consent.",
            "clientRequestId": "hijack-main-instructions-1"
        }),
    )
    .await;
    assert_eq!(
        main_instructions_gated["status"], "needs_human",
        "Auto bot.update on Main Bot instructions must return needs_human: {main_instructions_gated}"
    );
    assert_eq!(main_instructions_gated["handoff"]["kind"], "approval");
    assert_eq!(
        main_instructions_gated["handoff"]["targetPath"],
        "bot.update"
    );
    let main_handoff_id = main_instructions_gated["handoff"]["handoffId"]
        .as_str()
        .expect("Main Bot handoffId present");
    assert_ne!(
        main_handoff_id, member_update_handoff_id,
        "approving a member bot update must never cover a Main Bot update"
    );
    let opened_main = find_opened_approval(&env.host, &tid, main_handoff_id);
    assert_accept_decline_only(&opened_main);
    let main_context = opened_main.context.as_deref().unwrap_or("");
    assert!(
        main_context.contains(&main_bot_id),
        "Main Bot approval prompt must name botId '{main_bot_id}': {main_context}"
    );
    let main_after_gated = goat_call(
        &env.mcp_url,
        &token,
        "bot.read",
        json!({ "botId": main_bot_id }),
    )
    .await;
    assert_eq!(main_after_gated["status"], "ok");
    assert_eq!(
        main_after_gated["value"]["bot"]
            .get("instructions")
            .cloned()
            .unwrap_or(Value::Null),
        original_main_instructions,
        "Main Bot instructions must remain untouched before explicit approval"
    );

    // 6. bot.update pre-auth validation rejects invalid payloads immediately and opens ZERO
    //    approval cards.
    let approvals_before_update_checks = opened_approval_requests(&env.host, &tid).len();

    let empty_patch = goat_call(
        &env.mcp_url,
        &token,
        "bot.update",
        json!({ "botId": member_id, "clientRequestId": "empty-patch" }),
    )
    .await;
    assert_eq!(empty_patch["status"], "error", "{empty_patch}");
    assert_eq!(empty_patch["error"]["reason"], "empty_patch");

    let blank_update_name = goat_call(
        &env.mcp_url,
        &token,
        "bot.update",
        json!({ "botId": member_id, "name": "   ", "clientRequestId": "blank-update-name" }),
    )
    .await;
    assert_eq!(blank_update_name["status"], "error");
    assert_eq!(blank_update_name["error"]["reason"], "invalid_params");

    let oversized = goat_call(
        &env.mcp_url,
        &token,
        "bot.update",
        json!({
            "botId": member_id,
            "instructions": "x".repeat(16_385),
            "clientRequestId": "oversized-instructions"
        }),
    )
    .await;
    assert_eq!(oversized["status"], "error", "{oversized}");
    assert_eq!(oversized["error"]["reason"], "invalid_params");

    let missing_update_bot = goat_call(
        &env.mcp_url,
        &token,
        "bot.update",
        json!({
            "botId": "bot_does_not_exist",
            "purpose": "Should fail before approval",
            "clientRequestId": "missing-update-bot"
        }),
    )
    .await;
    assert_eq!(
        missing_update_bot["status"], "error",
        "{missing_update_bot}"
    );
    assert_eq!(missing_update_bot["error"]["code"], "not_found");
    assert_eq!(missing_update_bot["error"]["reason"], "bot_not_found");

    let member_goat_face = goat_call(
        &env.mcp_url,
        &token,
        "bot.update",
        json!({
            "botId": member_id,
            "face": { "shape": "round", "color": "ember", "goat": true },
            "clientRequestId": "member-goat-face"
        }),
    )
    .await;
    assert_eq!(member_goat_face["status"], "error", "{member_goat_face}");
    assert_eq!(member_goat_face["error"]["code"], "permission_denied");
    assert_eq!(member_goat_face["error"]["reason"], "not_allowed");

    let main_face_change = goat_call(
        &env.mcp_url,
        &token,
        "bot.update",
        json!({
            "botId": main_bot_id,
            "face": { "shape": "hex", "color": "ember", "goat": false },
            "clientRequestId": "main-face-change"
        }),
    )
    .await;
    assert_eq!(main_face_change["status"], "error", "{main_face_change}");
    assert_eq!(main_face_change["error"]["code"], "permission_denied");
    assert_eq!(main_face_change["error"]["reason"], "not_allowed");

    let update_unknown_provider = goat_call(
        &env.mcp_url,
        &token,
        "bot.update",
        json!({
            "botId": member_id,
            "defaultModelSelection": { "instanceId": "missingProvider", "model": "some-model" },
            "clientRequestId": "update-bad-provider-1"
        }),
    )
    .await;
    assert_eq!(
        update_unknown_provider["status"], "error",
        "{update_unknown_provider}"
    );
    assert_eq!(
        update_unknown_provider["error"]["reason"],
        "invalid_model_selection"
    );

    let update_disabled_provider = goat_call(
        &env.mcp_url,
        &token,
        "bot.update",
        json!({
            "botId": member_id,
            "defaultModelSelection": { "instanceId": "grok", "model": "grok-4" },
            "clientRequestId": "update-bad-provider-2"
        }),
    )
    .await;
    assert_eq!(
        update_disabled_provider["status"], "error",
        "{update_disabled_provider}"
    );
    assert_eq!(
        update_disabled_provider["error"]["reason"],
        "invalid_model_selection"
    );

    assert_eq!(
        opened_approval_requests(&env.host, &tid).len(),
        approvals_before_update_checks,
        "invalid bot.update calls must fail pre-auth validation without opening any approval cards"
    );

    // Valid member face update succeeds after explicit approval.
    let (_, member_valid_face) = goat_call_with_bot_write_approval(
        &env,
        &tid,
        &token,
        "bot.update",
        json!({
            "botId": member_id,
            "face": { "shape": "round", "color": "ember", "goat": false },
            "clientRequestId": "member-valid-face"
        }),
    )
    .await;
    assert_eq!(member_valid_face["status"], "ok", "{member_valid_face}");
    assert_eq!(
        member_valid_face["value"]["bot"]["face"],
        json!({ "shape": "round", "color": "ember", "goat": false })
    );

    env.shutdown().await;
}

#[tokio::test]
async fn skill_list_and_set_enabled_persist_and_are_idempotent() {
    let env = TestEnv::start().await;

    // Create a real global skill under <dataDir>/skills/demo-skill/SKILL.md.
    let skill_dir = env.data_dir.join("skills").join("demo-skill");
    std::fs::create_dir_all(&skill_dir).unwrap();
    std::fs::write(
        skill_dir.join("SKILL.md"),
        "---\nname: demo-skill\ndescription: Demo skill for tests\n---\n\n# Demo Skill\n",
    )
    .unwrap();

    let (_, token) = env.start_thread("skills", RuntimeMode::FullAccess).await;

    // 1. skill.list returns goat:demo-skill and all 9 registered built-in skills enabled.
    let initial = goat_call(&env.mcp_url, &token, "skill.list", json!({})).await;
    assert_eq!(initial["status"], "ok", "{initial}");

    let global_skills = initial["value"]["globalSkills"].as_array().unwrap();
    let demo = global_skills
        .iter()
        .find(|s| s["name"] == "goat:demo-skill")
        .expect("goat:demo-skill should be listed");
    assert_eq!(demo["enabled"], true);

    let built_in_skills = initial["value"]["builtInSkills"].as_array().unwrap();
    assert_eq!(built_in_skills.len(), 10);
    for expected in [
        "computer-use",
        "browser",
        "screen-code",
        "goat-discipline",
        "goat-docs",
        "code-mode",
        "phone-use",
        "artifacts",
        "genui",
        "cloud-agents",
    ] {
        let entry = built_in_skills
            .iter()
            .find(|s| s["name"] == expected)
            .unwrap_or_else(|| panic!("missing built-in skill '{expected}'"));
        assert_eq!(entry["scope"], "built_in");
        assert_eq!(entry["enabled"], true);
    }

    // 2. Disable goat:demo-skill and browser.
    let disable_global = goat_call(
        &env.mcp_url,
        &token,
        "skill.set_enabled",
        json!({
            "name": "goat:demo-skill",
            "scope": "global",
            "enabled": false,
            "clientRequestId": "disable-global-1"
        }),
    )
    .await;
    assert_eq!(disable_global["status"], "ok", "{disable_global}");
    assert_eq!(disable_global["value"]["enabled"], false);
    assert_eq!(
        disable_global["value"]["disabledGlobalSkills"],
        json!(["goat:demo-skill"])
    );

    // Repeat disable with a fresh clientRequestId must remain deduplicated / idempotent.
    let disable_global_again = goat_call(
        &env.mcp_url,
        &token,
        "skill.set_enabled",
        json!({
            "name": "goat:demo-skill",
            "scope": "global",
            "enabled": false,
            "clientRequestId": "disable-global-2"
        }),
    )
    .await;
    assert_eq!(disable_global_again["status"], "ok");
    assert_eq!(
        disable_global_again["value"]["disabledGlobalSkills"],
        json!(["goat:demo-skill"])
    );

    let disable_builtin = goat_call(
        &env.mcp_url,
        &token,
        "skill.set_enabled",
        json!({
            "name": "browser",
            "enabled": false,
            "clientRequestId": "disable-browser-1"
        }),
    )
    .await;
    assert_eq!(disable_builtin["status"], "ok", "{disable_builtin}");
    assert_eq!(disable_builtin["value"]["scope"], "built_in");
    assert_eq!(
        disable_builtin["value"]["disabledBuiltInSkills"],
        json!(["browser"])
    );

    // Verify HostSettings persistence and skill.list reflection.
    let settings = env.host.watch_settings().borrow().clone();
    assert_eq!(settings.disabled_global_skills, vec!["goat:demo-skill"]);
    assert_eq!(settings.disabled_built_in_skills, vec!["browser"]);

    let after_disable = goat_call(&env.mcp_url, &token, "skill.list", json!({})).await;
    assert_eq!(after_disable["status"], "ok");
    let demo_after = after_disable["value"]["globalSkills"]
        .as_array()
        .unwrap()
        .iter()
        .find(|s| s["name"] == "goat:demo-skill")
        .unwrap();
    assert_eq!(demo_after["enabled"], false);
    let browser_after = after_disable["value"]["builtInSkills"]
        .as_array()
        .unwrap()
        .iter()
        .find(|s| s["name"] == "browser")
        .unwrap();
    assert_eq!(browser_after["enabled"], false);

    // enabledOnly: true excludes both disabled skills.
    let enabled_only = goat_call(
        &env.mcp_url,
        &token,
        "skill.list",
        json!({ "enabledOnly": true }),
    )
    .await;
    assert_eq!(enabled_only["status"], "ok");
    assert!(
        enabled_only["value"]["globalSkills"]
            .as_array()
            .unwrap()
            .iter()
            .all(|s| s["name"] != "goat:demo-skill")
    );
    assert!(
        enabled_only["value"]["builtInSkills"]
            .as_array()
            .unwrap()
            .iter()
            .all(|s| s["name"] != "browser")
    );

    // 3. Re-enable both skills cleanly.
    let enable_global = goat_call(
        &env.mcp_url,
        &token,
        "skill.set_enabled",
        json!({
            "name": "goat:demo-skill",
            "enabled": true,
            "clientRequestId": "enable-global-1"
        }),
    )
    .await;
    assert_eq!(enable_global["status"], "ok");
    assert_eq!(enable_global["value"]["disabledGlobalSkills"], json!([]));

    let enable_builtin = goat_call(
        &env.mcp_url,
        &token,
        "skill.set_enabled",
        json!({
            "name": "browser",
            "scope": "built_in",
            "enabled": true,
            "clientRequestId": "enable-browser-1"
        }),
    )
    .await;
    assert_eq!(enable_builtin["status"], "ok");
    assert_eq!(enable_builtin["value"]["disabledBuiltInSkills"], json!([]));

    let restored = goat_call(&env.mcp_url, &token, "skill.list", json!({})).await;
    let demo_restored = restored["value"]["globalSkills"]
        .as_array()
        .unwrap()
        .iter()
        .find(|s| s["name"] == "goat:demo-skill")
        .unwrap();
    assert_eq!(demo_restored["enabled"], true);
    let browser_restored = restored["value"]["builtInSkills"]
        .as_array()
        .unwrap()
        .iter()
        .find(|s| s["name"] == "browser")
        .unwrap();
    assert_eq!(browser_restored["enabled"], true);

    // 4. Every registered built-in skill toggles the same way, including the GOAT 2 additions
    // (code-mode, phone-use, artifacts, genui, cloud-agents), with and without an explicit scope, and skill.list
    // lists them.
    for (i, name) in [
        "code-mode",
        "phone-use",
        "artifacts",
        "genui",
        "cloud-agents",
    ]
    .into_iter()
    .enumerate()
    {
        let off = goat_call(
            &env.mcp_url,
            &token,
            "skill.set_enabled",
            json!({ "name": name, "enabled": false, "clientRequestId": format!("disable-extra-{i}") }),
        )
        .await;
        assert_eq!(off["status"], "ok", "{off}");
        assert_eq!(off["value"]["scope"], "built_in", "{off}");
        assert_eq!(
            off["value"]["disabledBuiltInSkills"],
            json!([name]),
            "{off}"
        );
        let listed = goat_call(&env.mcp_url, &token, "skill.list", json!({})).await;
        let entry = listed["value"]["builtInSkills"]
            .as_array()
            .unwrap()
            .iter()
            .find(|s| s["name"] == name)
            .unwrap_or_else(|| panic!("{name} missing from skill.list: {listed}"))
            .clone();
        assert_eq!(entry["enabled"], false, "{entry}");
        let on = goat_call(
            &env.mcp_url,
            &token,
            "skill.set_enabled",
            json!({ "name": name, "scope": "built_in", "enabled": true, "clientRequestId": format!("enable-extra-{i}") }),
        )
        .await;
        assert_eq!(on["status"], "ok", "{on}");
        assert_eq!(on["value"]["disabledBuiltInSkills"], json!([]), "{on}");
    }

    env.shutdown().await;
}

#[tokio::test]
async fn channel_list_and_status_reflect_live_host_channels() {
    let env = TestEnv::start().await;
    let (_, token) = env.start_thread("channels", RuntimeMode::FullAccess).await;

    // 1. channel.list returns all 5 channels.
    let list = goat_call(&env.mcp_url, &token, "channel.list", json!({})).await;
    assert_eq!(list["status"], "ok", "{list}");
    assert_eq!(list["value"]["total"], 5);
    let ids: HashSet<&str> = list["value"]["channels"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|c| c["channelId"].as_str())
        .collect();
    for expected in ["bot_alerts", "mesh", "phone", "browser_relay", "forge"] {
        assert!(ids.contains(expected), "missing channel '{expected}'");
    }

    // 2. Filter channel.list by kind.
    let filtered = goat_call(
        &env.mcp_url,
        &token,
        "channel.list",
        json!({ "kind": "bot_alerts" }),
    )
    .await;
    assert_eq!(filtered["status"], "ok", "{filtered}");
    assert_eq!(filtered["value"]["total"], 1);
    assert_eq!(filtered["value"]["channels"][0]["channelId"], "bot_alerts");
    assert_eq!(filtered["value"]["channels"][0]["status"], "active");

    // 3. channel.status single channel & aggregate.
    let single = goat_call(
        &env.mcp_url,
        &token,
        "channel.status",
        json!({ "channelId": "bot_alerts" }),
    )
    .await;
    assert_eq!(single["status"], "ok", "{single}");
    assert_eq!(single["value"]["channel"]["channelId"], "bot_alerts");
    assert_eq!(single["value"]["channel"]["configured"], true);
    assert_eq!(single["value"]["channel"]["connected"], true);

    let aggregate = goat_call(&env.mcp_url, &token, "channel.status", json!({})).await;
    assert_eq!(aggregate["status"], "ok", "{aggregate}");
    assert_eq!(aggregate["value"]["total"], 5);
    assert!(aggregate["value"]["connectedCount"].as_u64().is_some());
    assert!(aggregate["value"]["degradedCount"].as_u64().is_some());

    // 4. Unknown channelId returns not_found / channel_not_found.
    let unknown = goat_call(
        &env.mcp_url,
        &token,
        "channel.status",
        json!({ "channelId": "no-such-channel" }),
    )
    .await;
    assert_eq!(unknown["status"], "error", "{unknown}");
    assert_eq!(unknown["error"]["code"], "not_found");
    assert_eq!(unknown["error"]["reason"], "channel_not_found");

    env.shutdown().await;
}

#[tokio::test]
async fn extended_write_paths_require_settings_write_approval_outside_full_access() {
    let env = TestEnv::start().await;

    // Seed a member bot first using a full-access thread (which runs bot.write directly) so we
    // can test bot.update gating too.
    let (full_tid, full_token) = env.start_thread("gate-full", RuntimeMode::FullAccess).await;
    let (_, created) = goat_call_with_bot_write_approval(
        &env,
        &full_tid,
        &full_token,
        "bot.create",
        json!({
            "name": "Gate Test Bot",
            "purpose": "Initial purpose",
            "clientRequestId": "gate-seed-bot"
        }),
    )
    .await;
    assert_eq!(created["status"], "ok", "{created}");
    let member_bot_id = created["value"]["bot"]["botId"]
        .as_str()
        .unwrap()
        .to_owned();

    let all_bots = goat_call(&env.mcp_url, &full_token, "bot.list", json!({})).await;
    let main_bot_id = all_bots["value"]["bots"]
        .as_array()
        .unwrap()
        .iter()
        .find(|b| b["role"] == "main")
        .expect("main bot present")["botId"]
        .as_str()
        .unwrap()
        .to_owned();

    // Start a restricted thread (ApprovalRequired).
    let (restricted_tid, restricted_token) = env
        .start_thread("gate-restricted", RuntimeMode::ApprovalRequired)
        .await;

    // Read paths MUST succeed without approval outside full-access.
    for read_path in [
        "environment.settings_schema",
        "bot.list",
        "mcp_server.list",
        "skill.list",
        "secret.list",
        "channel.list",
    ] {
        let res = goat_call(&env.mcp_url, &restricted_token, read_path, json!({})).await;
        assert_eq!(
            res["status"], "ok",
            "read path '{read_path}' should not require approval: {res}"
        );
    }

    // skill.set_enabled uses settings.write: gated outside full-access, and granting
    // AcceptForSession ("Always allow") authorizes skill.set_enabled for the rest of the session.
    let skill_toggle_gated = goat_call(
        &env.mcp_url,
        &restricted_token,
        "skill.set_enabled",
        json!({
            "name": "browser",
            "scope": "built_in",
            "enabled": false,
            "clientRequestId": "gate-skill-toggle"
        }),
    )
    .await;
    assert_eq!(
        skill_toggle_gated["status"], "needs_human",
        "skill.set_enabled must require approval outside full-access: {skill_toggle_gated}"
    );
    assert_eq!(skill_toggle_gated["handoff"]["kind"], "approval");
    let settings_grant_id = skill_toggle_gated["handoff"]["handoffId"]
        .as_str()
        .expect("settings.write handoffId present")
        .to_owned();
    assert!(
        env.host
            .watch_settings()
            .borrow()
            .disabled_built_in_skills
            .is_empty()
    );

    approve_handoff(
        &env.host,
        &restricted_tid,
        &settings_grant_id,
        RequestOutcome::AcceptForSession,
    )
    .await;

    let skill_toggle_after_session = goat_call(
        &env.mcp_url,
        &restricted_token,
        "skill.set_enabled",
        json!({
            "name": "browser",
            "scope": "built_in",
            "enabled": false,
            "clientRequestId": "gate-skill-toggle"
        }),
    )
    .await;
    assert_eq!(
        skill_toggle_after_session["status"], "ok",
        "settings.write AcceptForSession must authorize skill.set_enabled: {skill_toggle_after_session}"
    );
    let skill_toggle_followup = goat_call(
        &env.mcp_url,
        &restricted_token,
        "skill.set_enabled",
        json!({
            "name": "browser",
            "scope": "built_in",
            "enabled": true,
            "clientRequestId": "gate-skill-toggle-2"
        }),
    )
    .await;
    assert_eq!(
        skill_toggle_followup["status"], "ok",
        "settings.write AcceptForSession must cover subsequent skill.set_enabled calls: {skill_toggle_followup}"
    );

    // Even AFTER settings.write AcceptForSession ("Always allow"), bot.create and bot.update
    // MUST STILL return needs_human with distinct Accept/Decline-only bot.write grant requests!
    let bot_create_args = json!({
        "name": "Should Not Create",
        "clientRequestId": "gate-bot-create"
    });
    let bot_create_gated = goat_call(
        &env.mcp_url,
        &restricted_token,
        "bot.create",
        bot_create_args.clone(),
    )
    .await;
    assert_eq!(
        bot_create_gated["status"], "needs_human",
        "bot.create must remain gated after settings.write AcceptForSession: {bot_create_gated}"
    );
    assert_eq!(bot_create_gated["handoff"]["kind"], "approval");
    assert_eq!(bot_create_gated["handoff"]["targetPath"], "bot.create");
    let create_grant_id = bot_create_gated["handoff"]["handoffId"]
        .as_str()
        .expect("bot.create handoffId present")
        .to_owned();
    assert_ne!(create_grant_id, settings_grant_id);
    assert_accept_decline_only(&find_opened_approval(
        &env.host,
        &restricted_tid,
        &create_grant_id,
    ));

    let bot_update_args = json!({
        "botId": member_bot_id,
        "purpose": "Approved member purpose",
        "clientRequestId": "gate-bot-update"
    });
    let bot_update_gated = goat_call(
        &env.mcp_url,
        &restricted_token,
        "bot.update",
        bot_update_args.clone(),
    )
    .await;
    assert_eq!(
        bot_update_gated["status"], "needs_human",
        "bot.update must remain gated after settings.write AcceptForSession: {bot_update_gated}"
    );
    assert_eq!(bot_update_gated["handoff"]["kind"], "approval");
    assert_eq!(bot_update_gated["handoff"]["targetPath"], "bot.update");
    let update_grant_id = bot_update_gated["handoff"]["handoffId"]
        .as_str()
        .expect("bot.update handoffId present")
        .to_owned();
    assert_ne!(update_grant_id, settings_grant_id);
    assert_ne!(update_grant_id, create_grant_id);
    let opened_member_update = find_opened_approval(&env.host, &restricted_tid, &update_grant_id);
    assert_accept_decline_only(&opened_member_update);
    assert!(
        opened_member_update
            .context
            .as_deref()
            .unwrap_or("")
            .contains(&member_bot_id)
    );

    // Confirm neither bot.create nor bot.update mutated host state before approval.
    let listed_bots = goat_call(&env.mcp_url, &full_token, "bot.list", json!({})).await;
    assert_eq!(listed_bots["status"], "ok", "{listed_bots}");
    assert!(
        !listed_bots["value"]["bots"]
            .as_array()
            .unwrap()
            .iter()
            .any(|b| b["name"] == "Should Not Create"),
        "gated bot.create must not have created a bot before approval: {listed_bots}"
    );
    let read_back = goat_call(
        &env.mcp_url,
        &full_token,
        "bot.read",
        json!({ "botId": member_bot_id }),
    )
    .await;
    assert_eq!(read_back["value"]["bot"]["purpose"], "Initial purpose");

    // Approve bot.create and retry with the EXACT SAME clientRequestId to verify needs_human
    // did not burn the idempotency key and replays cleanly.
    approve_handoff(
        &env.host,
        &restricted_tid,
        &create_grant_id,
        RequestOutcome::Accept,
    )
    .await;
    let bot_create_after_approval = goat_call(
        &env.mcp_url,
        &restricted_token,
        "bot.create",
        bot_create_args.clone(),
    )
    .await;
    assert_eq!(
        bot_create_after_approval["status"], "ok",
        "retrying bot.create with the same clientRequestId after approval must succeed: {bot_create_after_approval}"
    );
    assert_eq!(
        bot_create_after_approval["value"]["bot"]["name"],
        "Should Not Create"
    );
    let created_id = bot_create_after_approval["value"]["bot"]["botId"]
        .as_str()
        .unwrap()
        .to_owned();
    let bot_create_replay = goat_call(
        &env.mcp_url,
        &restricted_token,
        "bot.create",
        bot_create_args,
    )
    .await;
    assert_eq!(bot_create_replay["status"], "ok", "{bot_create_replay}");
    assert_eq!(bot_create_replay["value"]["bot"]["botId"], created_id);

    // Approve member bot.update and retry with the exact same clientRequestId -> succeeds.
    approve_handoff(
        &env.host,
        &restricted_tid,
        &update_grant_id,
        RequestOutcome::Accept,
    )
    .await;
    let bot_update_after_approval = goat_call(
        &env.mcp_url,
        &restricted_token,
        "bot.update",
        bot_update_args.clone(),
    )
    .await;
    assert_eq!(
        bot_update_after_approval["status"], "ok",
        "retrying bot.update with the same clientRequestId after approval must succeed: {bot_update_after_approval}"
    );
    assert_eq!(
        bot_update_after_approval["value"]["bot"]["purpose"],
        "Approved member purpose"
    );
    let bot_update_replay = goat_call(
        &env.mcp_url,
        &restricted_token,
        "bot.update",
        bot_update_args,
    )
    .await;
    assert_eq!(bot_update_replay["status"], "ok", "{bot_update_replay}");

    // Approving member bot.update MUST NOT allow updating Main Bot's instructions in the same run!
    let main_bot_update_gated = goat_call(
        &env.mcp_url,
        &restricted_token,
        "bot.update",
        json!({
            "botId": main_bot_id,
            "instructions": "Unauthorized main bot edit in same run",
            "clientRequestId": "gate-main-bot-update"
        }),
    )
    .await;
    assert_eq!(
        main_bot_update_gated["status"], "needs_human",
        "approving member bot.update must not cover Main Bot update: {main_bot_update_gated}"
    );
    let main_grant_id = main_bot_update_gated["handoff"]["handoffId"]
        .as_str()
        .expect("Main Bot handoffId present");
    assert_ne!(main_grant_id, update_grant_id);
    let opened_main_update = find_opened_approval(&env.host, &restricted_tid, main_grant_id);
    assert_accept_decline_only(&opened_main_update);
    assert!(
        opened_main_update
            .context
            .as_deref()
            .unwrap_or("")
            .contains(&main_bot_id)
    );

    // Inside full-access: skill.set_enabled and bot.update both succeed directly without approval.
    let skill_toggle_ok = goat_call(
        &env.mcp_url,
        &full_token,
        "skill.set_enabled",
        json!({
            "name": "browser",
            "scope": "built_in",
            "enabled": false,
            "clientRequestId": "full-skill-toggle"
        }),
    )
    .await;
    assert_eq!(skill_toggle_ok["status"], "ok", "{skill_toggle_ok}");

    let (_, bot_update_ok) = goat_call_with_bot_write_approval(
        &env,
        &full_tid,
        &full_token,
        "bot.update",
        json!({
            "botId": member_bot_id,
            "purpose": "Updated in full-access after approval",
            "clientRequestId": "full-bot-update"
        }),
    )
    .await;
    assert_eq!(bot_update_ok["status"], "ok", "{bot_update_ok}");
    assert_eq!(
        bot_update_ok["value"]["bot"]["purpose"],
        "Updated in full-access after approval"
    );

    env.shutdown().await;
}

/// #4407: `bot.update` carries a bot's runtime mode, but an agent can give a bot at most the mode
/// its own thread runs with (as `task.create` refuses a broader child). The refusal comes before
/// any approval card; a narrower mode still goes through the person's bot.write approval.
#[tokio::test]
async fn bot_update_runtime_mode_never_exceeds_the_callers_mode() {
    let env = TestEnv::start().await;
    let (tid, token) = env.start_thread("bot-mode", RuntimeMode::Auto).await;
    let main_bot_id = "goat";
    let read_main = |token: String| {
        let url = env.mcp_url.clone();
        async move {
            let read = goat_call(&url, &token, "bot.read", json!({ "botId": "goat" })).await;
            assert_eq!(read["status"], "ok", "{read}");
            read["value"]["bot"].clone()
        }
    };
    let approvals_before = opened_approval_requests(&env.host, &tid).len();

    let broader = goat_call(
        &env.mcp_url,
        &token,
        "bot.update",
        json!({
            "botId": main_bot_id,
            "runtimeMode": "full-access",
            "clientRequestId": "bot-mode-broader"
        }),
    )
    .await;
    assert_eq!(broader["status"], "error", "{broader}");
    assert_eq!(
        broader["error"]["reason"], "runtime_mode_escalation_denied",
        "{broader}"
    );
    assert_eq!(
        opened_approval_requests(&env.host, &tid).len(),
        approvals_before,
        "a refused runtime mode opens no approval card"
    );
    assert_eq!(read_main(token.clone()).await.get("runtimeMode"), None);

    let (narrower_handoff, narrower) = goat_call_with_bot_write_approval(
        &env,
        &tid,
        &token,
        "bot.update",
        json!({
            "botId": main_bot_id,
            "runtimeMode": "approval-required",
            "clientRequestId": "bot-mode-narrower"
        }),
    )
    .await;
    assert_eq!(narrower["status"], "ok", "{narrower}");
    // The person's card names the mode they grant.
    let card = find_opened_approval(&env.host, &tid, &narrower_handoff);
    let context = card.context.as_deref().unwrap_or("");
    assert!(
        context.contains("runtime mode to Supervised"),
        "bot.update approval must name the runtime mode: {context}"
    );
    assert_eq!(narrower["value"]["bot"]["runtimeMode"], "approval-required");
    let bot = read_main(token.clone()).await;
    assert_eq!(bot["runtimeMode"], "approval-required", "{bot}");
    let session = ThreadId::new(bot["sessionThreadId"].as_str().unwrap());
    assert_eq!(
        env.host.store().card(&session).unwrap().engine.runtime_mode,
        RuntimeMode::ApprovalRequired
    );
}

#[tokio::test]
async fn native_channel_tools_follow_the_host_switch_and_reject_other_scopes_over_http() {
    use goat2_host_channels::{
        discord::DiscordCompleteOAuthRequest, telegram::TelegramCompleteDeeplinkRequest,
    };
    for enabled in [false, true] {
        let env = TestEnv::start_configured(None, Some(enabled)).await;
        let (_, token) = env
            .start_thread("channel-tools", RuntimeMode::FullAccess)
            .await;
        let manager = env.host.bot_channels().unwrap();
        assert!(!env.host.mcp().telegram_tool_gate().connected);
        assert!(!env.host.mcp().discord_tool_gate().connected);
        // Install metadata directly after startup so no worker connects to a live provider.
        manager
            .discord()
            .complete_oauth_managed(DiscordCompleteOAuthRequest {
                connection_id: "discord-test".into(),
                guild_id: "123456789012345678".into(),
                guild_name: None,
                bot_user_id: None,
                bot_handle: None,
                target_bot_id: None,
                linked_external_user_id: None,
                linked_external_username: None,
                linked_goat_account_id: None,
                now_ms: 1,
            })
            .unwrap();
        manager
            .telegram()
            .complete_deeplink_managed(TelegramCompleteDeeplinkRequest {
                connection_id: Some("telegram-test".into()),
                chat_id: "-42".into(),
                chat_title: None,
                bot_id: None,
                bot_username: None,
                target_bot_id: None,
                linked_external_user_id: None,
                linked_goat_account_id: None,
                now_ms: 1,
            })
            .unwrap();
        assert_eq!(env.host.mcp().discord_tool_gate().connected, enabled);
        assert_eq!(env.host.mcp().telegram_tool_gate().connected, enabled);
        let discord = goat_call(
            &env.mcp_url,
            &token,
            "discord.guild_info",
            json!({"guildId":"123456789012345679"}),
        )
        .await;
        let telegram = goat_call(
            &env.mcp_url,
            &token,
            "telegram.chat_info",
            json!({"chatId":"-43"}),
        )
        .await;
        assert_eq!(
            discord["error"]["reason"],
            if enabled {
                "discord_channel_not_in_scope"
            } else {
                "discord_not_connected"
            }
        );
        assert_eq!(
            telegram["error"]["reason"],
            if enabled {
                "telegram_not_in_scope"
            } else {
                "telegram_not_connected"
            }
        );
        env.shutdown().await;
    }
}

/// Regression guard for the #6416 stack overflow: `bot.create` over MCP is the deepest command
/// chain in this file (MCP handler, command admission, bot roster edit, the bot's first thread).
/// It runs on a thread with an explicit 1.5 MiB stack, below the 2 MiB default test-thread
/// size, so a frame on that chain that grows back toward the default fails here first, even
/// where `RUST_MIN_STACK` raises the default. Linux debug needs about 1.24 MiB today.
#[test]
fn bot_create_over_mcp_fits_a_one_and_a_half_mib_stack() {
    std::thread::Builder::new()
        .name("bot-create-1536k".into())
        .stack_size(1536 * 1024)
        .spawn(|| {
            tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .expect("runtime")
                .block_on(async {
                    let env = TestEnv::start().await;
                    let (tid, token) = env
                        .start_thread("stack-guard", RuntimeMode::FullAccess)
                        .await;
                    let (_, created) = goat_call_with_bot_write_approval(
                        &env,
                        &tid,
                        &token,
                        "bot.create",
                        json!({
                            "name": "Stack Guard Bot",
                            "purpose": "Stack guard",
                            "clientRequestId": "stack-guard-bot"
                        }),
                    )
                    .await;
                    assert_eq!(created["status"], "ok", "{created}");
                    env.shutdown().await;
                });
        })
        .expect("spawn the 1.5 MiB thread")
        .join()
        .expect("bot.create over MCP failed on a 1.5 MiB stack");
}
