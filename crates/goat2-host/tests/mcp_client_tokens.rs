//! End-to-end HTTP `/mcp` integration tests for lane N16 (persistent external MCP client
//! bearer tokens).

// Links goat2-host-testkit: its pre-main constructor runs every git of this binary with the test config.
use goat2_host_testkit as _;

use std::ffi::OsString;
use std::path::Path;
use std::sync::Arc;
use std::time::{Duration, Instant};

use goat2_contracts::{
    ClientFrame, ModelSelection, ProjectId, ProjectText, RuntimeMode, ThreadId, ThreadKind,
};
use goat2_host::api::WsHost;
use goat2_host::auth::{CLIENT_TOKEN_PREFIX, CLIENT_TOKENS_FILE};
use goat2_host::cli::args::{CliCommand, parse};
use goat2_host::cli::domains::auth_cmd::execute_with_env;
use goat2_host::cli::{CliOutput, EXIT_OK};
use goat2_host::config::{EngineChoice, HostConfig};
use goat2_host::core::Host;
use goat2_host::diagnostics::HostLogLevel;
use goat2_host::engine::fake::{FakeCall, FakeEngine, FakeScript};
use goat2_host::server::Running;
use serde_json::{Value, json};

const UI_TOKEN: &str = "ui-secret-token";

fn cfg(dir: &Path) -> HostConfig {
    HostConfig {
        data_dir: dir.to_path_buf(),
        port: 0,
        ui_token: Some(UI_TOKEN.into()),
        engine: EngineChoice::Fake,
        codex_bin: None,
        claude_bin: None,
        grok_bin: None,
        fx_bin: None,
        antigravity_bin: None,
        exit_on_stdin_close: false,
        owner: Default::default(),
        owner_id: Some("install-mcp-client-tokens".into()),
    }
}

fn no_env(_: &str) -> Option<OsString> {
    None
}

fn run_auth_cli(data_dir: &Path, args: &[&str]) -> CliOutput {
    let parsed = parse(args.iter().copied()).expect("valid auth CLI args");
    let CliCommand::Auth(auth_cmd) = parsed.command else {
        panic!("expected Auth CLI command for {args:?}");
    };
    execute_with_env(data_dir, &auth_cmd, parsed.json, no_env)
}

fn create_client_token_cli(
    data_dir: &Path,
    label: &str,
    mode: Option<&str>,
) -> (String, String, Value) {
    let mut args = vec!["auth", "client", "create", "--label", label];
    if let Some(mode) = mode {
        args.extend(["--mode", mode]);
    }
    args.push("--json");
    let out = run_auth_cli(data_dir, &args);
    assert_eq!(
        out.exit_code, EXIT_OK,
        "auth CLI create failed: stdout={} stderr={}",
        out.stdout, out.stderr
    );
    assert!(out.stderr.is_empty(), "unexpected stderr: {}", out.stderr);
    let parsed: Value = serde_json::from_str(&out.stdout).expect("valid JSON output");
    assert_eq!(parsed["status"], "ok", "{parsed}");
    let id = parsed["id"].as_str().expect("token id").to_owned();
    let token = parsed["token"].as_str().expect("raw token").to_owned();
    assert!(
        token.starts_with(CLIENT_TOKEN_PREFIX),
        "issued token must start with {CLIENT_TOKEN_PREFIX}"
    );
    (id, token, parsed)
}

fn initialize_params() -> Value {
    json!({
        "protocolVersion": "2025-03-26",
        "capabilities": {},
        "clientInfo": {
            "name": "Aside",
            "version": "1.0.0"
        }
    })
}

#[derive(Clone)]
struct Mcp {
    client: reqwest::Client,
    url: String,
}

impl Mcp {
    fn new(url: String) -> Self {
        Self {
            client: reqwest::Client::new(),
            url,
        }
    }

    async fn assert_unauthorized(&self, token: Option<&str>) {
        let (status, _) = self
            .post_raw(token, "initialize", initialize_params())
            .await;
        assert_eq!(status, 401);
        let (status, _) = self
            .post_raw(
                token,
                "tools/call",
                json!({ "name": "goat_call", "arguments": { "path": "thread.list", "args": {} } }),
            )
            .await;
        assert_eq!(status, 401);
    }

    async fn post_raw(&self, token: Option<&str>, method: &str, params: Value) -> (u16, String) {
        let mut req = self
            .client
            .post(self.url.as_str())
            .header("accept", "application/json, text/event-stream")
            .json(&json!({
                "jsonrpc": "2.0",
                "id": 1,
                "method": method,
                "params": params,
            }));
        if let Some(tok) = token {
            req = req.bearer_auth(tok);
        }
        let resp = req.send().await.expect("HTTP POST /mcp");
        let status = resp.status().as_u16();
        let body = resp.text().await.expect("response text");
        (status, body)
    }

    async fn rpc(&self, token: &str, method: &str, params: Value) -> Value {
        let (status, body) = self.post_raw(Some(token), method, params).await;
        assert_eq!(status, 200, "MCP {method} failed with {status}: {body}");
        serde_json::from_str(&body).expect("valid JSON-RPC response")
    }

    async fn tool_call_with_raw(
        &self,
        token: &str,
        tool_name: &str,
        arguments: Value,
    ) -> (String, Value) {
        let (status, raw_body) = self
            .post_raw(
                Some(token),
                "tools/call",
                json!({
                    "name": tool_name,
                    "arguments": arguments,
                }),
            )
            .await;
        assert_eq!(
            status, 200,
            "MCP tools/call {tool_name} failed with {status}: {raw_body}"
        );
        let rpc_resp: Value = serde_json::from_str(&raw_body).expect("valid JSON-RPC body");
        let result = &rpc_resp["result"];
        let text = result["content"][0]["text"]
            .as_str()
            .expect("MCP content[0].text");
        let envelope: Value =
            serde_json::from_str(goat2_contracts::untrusted::untrusted_tool_json_text(text))
                .expect("valid surface envelope JSON");
        assert_eq!(
            result["isError"],
            envelope["status"] == "error",
            "isError mismatch for {tool_name}: {rpc_resp}"
        );
        (raw_body, envelope)
    }

    async fn describe(&self, token: &str, arguments: Value) -> Value {
        self.tool_call_with_raw(token, "goat_describe", arguments)
            .await
            .1
    }

    async fn call(&self, token: &str, path: &str, args: Value) -> Value {
        self.tool_call_with_raw(token, "goat_call", json!({ "path": path, "args": args }))
            .await
            .1
    }

    async fn listen_replies(&self, token: &str, uris: &[String]) -> SseMessages {
        let response = self
            .client
            .post(self.url.as_str())
            .bearer_auth(token)
            .header("accept", "application/json, text/event-stream")
            .header("mcp-protocol-version", "2026-07-28")
            .header("mcp-method", "subscriptions/listen")
            .json(&json!({
                "jsonrpc": "2.0",
                "id": 7,
                "method": "subscriptions/listen",
                "params": {
                    "_meta": {
                        "io.modelcontextprotocol/protocolVersion": "2026-07-28",
                        "io.modelcontextprotocol/clientCapabilities": {}
                    },
                    "notifications": {"resourceSubscriptions": uris}
                }
            }))
            .send()
            .await
            .expect("POST subscriptions/listen");
        if response.status().as_u16() != 200 {
            let status = response.status().as_u16();
            panic!(
                "listen refused with {status}: {}",
                response.text().await.unwrap_or_default()
            );
        }
        let content_type = response
            .headers()
            .get("content-type")
            .and_then(|v| v.to_str().ok())
            .unwrap_or("")
            .to_owned();
        assert!(
            content_type.starts_with("text/event-stream"),
            "{content_type}"
        );
        SseMessages {
            response,
            buffer: String::new(),
        }
    }

    /// Polls `thread.replies_inbox` (from `after`) until it holds a delivery.
    async fn inbox_until_delivered(&self, token: &str, after: Option<&Value>) -> Value {
        let args = after.map_or(json!({}), |a| json!({"afterDeliveryId": a}));
        let deadline = Instant::now() + Duration::from_secs(15);
        loop {
            let inbox = self
                .call_ok(token, "thread.replies_inbox", args.clone())
                .await;
            if inbox["value"]["deliveries"]
                .as_array()
                .is_some_and(|d| !d.is_empty())
            {
                return inbox["value"].clone();
            }
            // discipline-allow: test-wall-clock bound the wait for the running host to file a delivery
            assert!(Instant::now() < deadline, "no delivery filed: {inbox}");
            // discipline-allow: test-fixed-sleep pace HTTP retries until a delivery arrives
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    }

    async fn call_ok(&self, token: &str, path: &str, args: Value) -> Value {
        let response = self.call(token, path, args).await;
        assert_eq!(response["status"], "ok", "{path}: {response}");
        response
    }

    async fn call_and_retry(&self, token: &str, path: &str, args: Value) -> (Value, Value) {
        let first = self.call_ok(token, path, args.clone()).await;
        let retry = self.call_ok(token, path, args).await;
        (first, retry)
    }
}

#[track_caller]
fn assert_origin_unavailable(desc: &Value) {
    assert_eq!(desc["status"], "ok", "{desc}");
    assert_eq!(desc["value"]["entry"]["available"]["now"], false);
    assert_eq!(
        desc["value"]["entry"]["available"]["reason"],
        "Needs an agent running inside a GOAT thread."
    );
}

#[track_caller]
fn assert_thread_listed(list: &Value, thread_id: &ThreadId, context: &str) {
    assert!(
        list["value"]["threads"]
            .as_array()
            .expect("threads array")
            .iter()
            .any(|t| t["threadId"] == thread_id.as_str()),
        "{context}: {list}"
    );
}

#[track_caller]
fn assert_launched_mode(host: &Host, launch: &Value, mode: RuntimeMode, message: &str) {
    let id = ThreadId::from(launch["value"]["threadId"].as_str().unwrap());
    assert_eq!(
        host.store().card(&id).expect(message).engine.runtime_mode,
        mode
    );
}

#[track_caller]
fn assert_escalation_denied(response: &Value) {
    assert_eq!(response["status"], "error", "{response}");
    assert_eq!(response["error"]["code"], "permission_denied");
    assert_eq!(
        response["error"]["reason"],
        "runtime_mode_escalation_denied"
    );
}

fn workspace() -> (tempfile::TempDir, std::path::PathBuf) {
    let dir = tempfile::tempdir().unwrap();
    let work_dir = dir.path().join("workspace");
    std::fs::create_dir_all(&work_dir).unwrap();
    (dir, work_dir)
}

async fn start_with_active_engine(dir: &Path) -> (FakeEngine, Running) {
    let fake = FakeEngine::new(FakeScript {
        auto_finish: false,
        ..FakeScript::default()
    });
    let running = goat2_host::server::start_with_engine(cfg(dir), Some(Arc::new(fake.clone())))
        .await
        .unwrap();
    (fake, running)
}

async fn wait_for_turn(fake: &FakeEngine, thread: &ThreadId, message: &str) {
    let deadline = Instant::now() + Duration::from_secs(15);
    while fake.active_turn(thread).is_none() {
        // discipline-allow: test-wall-clock bound the wait for the fake engine to start the turn
        assert!(Instant::now() < deadline, "{message}");
        // discipline-allow: test-fixed-sleep poll the engine's active turn
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
}

async fn create_project(host: &Host, key: &str, title: &str, root: &Path) -> ProjectId {
    std::fs::create_dir_all(root).expect("create project root");
    let created = host
        .command(ClientFrame::CreateProject {
            req_id: format!("req-{key}"),
            client_request_id: format!("cid-{key}"),
            title: ProjectText::parse(title).expect("valid project title"),
            workspace_root: Some(
                ProjectText::parse(&root.display().to_string()).expect("valid project root"),
            ),
            create_workspace_root_if_missing: Some(false),
            default_model_selection: None,
            scripts: None,
            machine: None,
        })
        .await
        .expect("CreateProject succeeded");
    let project_id = created
        .project_created
        .expect("project_created present")
        .project
        .id;
    host.command(ClientFrame::UpdateProject {
        req_id: format!("req-{key}-update"),
        client_request_id: format!("cid-{key}-update"),
        project_id: project_id.clone(),
        title: None,
        workspace_root: None,
        default_model_selection: Some(Some(ModelSelection {
            instance_id: "codex".into(),
            model: "test-model".into(),
            options: None,
        })),
        auto_pull: None,
        repository_actions_enabled: None,
        project_icon: None,
        favicon_path: None,
        default_thread_env_mode: None,
        scripts: None,
        member_roots: None,
        secrets: None,
        pinned: None,
        archived: None,
    })
    .await
    .expect("UpdateProject succeeded");
    project_id
}

async fn create_thread(
    host: &Host,
    key: &str,
    title: &str,
    project_id: Option<ProjectId>,
    cwd: &Path,
    runtime_mode: Option<RuntimeMode>,
    text: Option<&str>,
) -> ThreadId {
    host.command(ClientFrame::StartThread {
        additional_workspace_roots: None,
        context_records: None,
        interaction_mode: None,
        attachments: None,
        machine: None,
        req_id: format!("req-{key}"),
        client_request_id: format!("cid-{key}"),
        kind: ThreadKind::User,
        title: Some(title.into()),
        bot_id: None,
        parent: None,
        side_chat_of: None,
        model_selection: Some(ModelSelection {
            instance_id: "codex".into(),
            model: "test-model".into(),
            options: None,
        }),
        runtime_mode,
        cwd: Some(cwd.display().to_string()),
        text: text.map(str::to_owned),
        mode: None,
        workspace_strategy: None,
        project_id,
    })
    .await
    .expect("StartThread succeeded")
    .thread_id
    .expect("thread_id present")
}

async fn approval_thread(host: &Host, key: &str, title: &str, cwd: &Path) -> ThreadId {
    create_thread(
        host,
        key,
        title,
        None,
        cwd,
        Some(RuntimeMode::ApprovalRequired),
        None,
    )
    .await
}

async fn project_threads(
    host: &Host,
    project: &ProjectId,
    cwd: &Path,
    approval: (&str, &str),
    full: (&str, &str),
) -> (ThreadId, ThreadId) {
    let create = async |(key, title): (&str, &str), mode| {
        create_thread(
            host,
            key,
            title,
            Some(project.clone()),
            cwd,
            Some(mode),
            None,
        )
        .await
    };
    let approval_id = create(approval, RuntimeMode::ApprovalRequired).await;
    let full_id = create(full, RuntimeMode::FullAccess).await;
    (approval_id, full_id)
}

async fn start_thread_and_get_mcp_token(
    host: &Host,
    fake: &FakeEngine,
    key: &str,
    cwd: &Path,
) -> (ThreadId, String) {
    let thread_id = create_thread(host, key, key, None, cwd, None, Some("go")).await;

    let deadline = Instant::now() + Duration::from_secs(15);
    let token = loop {
        assert!(
            Instant::now() < deadline,
            "fake engine never started active turn for {key}"
        );
        if let Some(tok) = fake.calls().into_iter().find_map(|c| match c {
            FakeCall::Start {
                thread_id: tid,
                mcp_token,
                ..
            } if tid == thread_id => Some(mcp_token),
            _ => None,
        }) && fake.active_turn(&thread_id).is_some()
        {
            break tok;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    };
    (thread_id, token)
}

#[tokio::test]
async fn client_token_http_401_without_or_invalid_and_200_with_valid_token() {
    let dir = tempfile::tempdir().unwrap();
    let running = goat2_host::server::start(cfg(dir.path())).await.unwrap();
    let mcp = Mcp::new(running.ready.mcp_url.clone());

    let project_root = dir.path().join("project-alpha");
    let project_id = create_project(&running.host, "alpha", "Project Alpha", &project_root).await;
    let thread_title = "Aside Integration Search Target";
    let thread_id = create_thread(
        &running.host,
        "aside-thread",
        thread_title,
        Some(project_id.clone()),
        &project_root,
        Some(RuntimeMode::ApprovalRequired),
        None,
    )
    .await;

    // 1. Unauthenticated POST /mcp returns HTTP 401 for both initialize and tools/call.
    mcp.assert_unauthorized(None).await;

    // 2. Bogus Bearer token returns HTTP 401.
    let bogus = "goat_mcp_invalid00000000000000000000000000000000000";
    mcp.assert_unauthorized(Some(bogus)).await;

    // 3. Create client token via real CLI handler -> disk -> live host reload.
    let (token_id, raw_token, created_json) = create_client_token_cli(dir.path(), "Aside", None);
    assert_eq!(created_json["label"], "Aside");
    assert!(created_json["lastUsedAt"].is_null());

    // 4. initialize succeeds with HTTP 200.
    let init = mcp.rpc(&raw_token, "initialize", initialize_params()).await;
    assert!(init.get("result").is_some(), "expected init result: {init}");

    // 5. tools/list returns goat_describe and goat_call ONLY (no goat_screen_run, no goat_run).
    let listed = mcp.rpc(&raw_token, "tools/list", json!({})).await;
    let tool_names: Vec<&str> = listed["result"]["tools"]
        .as_array()
        .expect("tools array")
        .iter()
        .map(|t| t["name"].as_str().expect("tool name"))
        .collect();
    assert_eq!(tool_names, vec!["goat_describe", "goat_call"]);
    assert!(!tool_names.contains(&"goat_screen_run"));
    assert!(!tool_names.contains(&"goat_run"));

    // 6. goat_describe reports thread-only unavailability and allowed availability accurately.
    let desc_origin = mcp
        .describe(&raw_token, json!({ "path": "origin.report" }))
        .await;
    assert_origin_unavailable(&desc_origin);

    let desc_list = mcp
        .describe(&raw_token, json!({ "path": "thread.list" }))
        .await;
    assert_eq!(desc_list["status"], "ok", "{desc_list}");
    assert_eq!(desc_list["value"]["entry"]["available"]["now"], true);

    // 7. All core read tools succeed with expected data.
    let thread_list = mcp.call_ok(&raw_token, "thread.list", json!({})).await;
    assert_thread_listed(
        &thread_list,
        &thread_id,
        "thread.list did not include created thread",
    );

    let thread_read = mcp
        .call_ok(&raw_token, "thread.read", json!({ "threadId": thread_id }))
        .await;
    assert_eq!(thread_read["value"]["card"]["threadId"], thread_id.as_str());

    let thread_status = mcp
        .call_ok(
            &raw_token,
            "thread.status",
            json!({ "threadId": thread_id }),
        )
        .await;
    assert_eq!(thread_status["value"]["threadId"], thread_id.as_str());
    assert_eq!(thread_status["value"]["title"], thread_title);

    let thread_search = mcp
        .call_ok(
            &raw_token,
            "thread.search",
            json!({ "query": thread_title }),
        )
        .await;
    assert!(
        thread_search["value"]["hits"]
            .as_array()
            .expect("hits array")
            .iter()
            .any(|h| h["threadId"] == thread_id.as_str()),
        "thread.search did not find created thread: {thread_search}"
    );

    let project_list = mcp.call_ok(&raw_token, "project.list", json!({})).await;
    assert!(
        project_list["value"]["projects"]
            .as_array()
            .expect("projects array")
            .iter()
            .any(|p| p["id"] == project_id.as_str()),
        "project.list did not include created project: {project_list}"
    );

    let project_read = mcp
        .call_ok(
            &raw_token,
            "project.read",
            json!({ "projectId": project_id }),
        )
        .await;
    assert_eq!(project_read["value"]["id"], project_id.as_str());
    assert_eq!(project_read["value"]["title"], "Project Alpha");

    let host_status = mcp.call_ok(&raw_token, "host.status", json!({})).await;
    assert!(
        !host_status["value"]["hosts"]
            .as_array()
            .expect("hosts array")
            .is_empty(),
        "host.status returned empty hosts: {host_status}"
    );

    let machine_status = mcp.call_ok(&raw_token, "machine.status", json!({})).await;
    assert!(machine_status["value"]["machines"].is_array());
    assert!(machine_status["value"]["alerts"].is_array());

    // 8. CLI list reflects non-null lastUsedAt and never exposes the raw token.
    let list_out = run_auth_cli(dir.path(), &["auth", "client", "list", "--json"]);
    assert_eq!(list_out.exit_code, EXIT_OK);
    assert!(
        !list_out.stdout.contains(&raw_token),
        "auth client list must never expose raw token"
    );
    let list_json: Value = serde_json::from_str(&list_out.stdout).expect("valid list JSON");
    assert_eq!(list_json["status"], "ok");
    let tokens = list_json["tokens"].as_array().expect("tokens array");
    assert_eq!(tokens.len(), 1);
    assert_eq!(tokens[0]["id"], token_id);
    assert_eq!(tokens[0]["label"], "Aside");
    assert!(
        tokens[0]["lastUsedAt"].is_string(),
        "expected non-null lastUsedAt after MCP usage: {list_json}"
    );

    running.shutdown().await;
}

#[tokio::test]
async fn revoked_client_token_immediately_returns_401_on_running_host() {
    let dir = tempfile::tempdir().unwrap();
    let running = goat2_host::server::start(cfg(dir.path())).await.unwrap();
    let mcp = Mcp::new(running.ready.mcp_url.clone());

    let (token_id, raw_token, _) = create_client_token_cli(dir.path(), "RevokeMe", None);

    // Token works before revocation.
    mcp.call_ok(&raw_token, "thread.list", json!({})).await;

    // Revoke via CLI while host is still running.
    let revoke_out = run_auth_cli(
        dir.path(),
        &["auth", "client", "revoke", &token_id, "--json"],
    );
    assert_eq!(revoke_out.exit_code, EXIT_OK);
    let revoke_json: Value = serde_json::from_str(&revoke_out.stdout).expect("valid revoke JSON");
    assert_eq!(revoke_json["status"], "ok");
    assert_eq!(revoke_json["id"], token_id);
    assert_eq!(revoke_json["revoked"], true);

    // Immediately returns HTTP 401 on the running host (no restart, no sleep).
    mcp.assert_unauthorized(Some(&raw_token)).await;

    // CLI list no longer lists the revoked token.
    let list_out = run_auth_cli(dir.path(), &["auth", "client", "list", "--json"]);
    assert_eq!(list_out.exit_code, EXIT_OK);
    let list_json: Value = serde_json::from_str(&list_out.stdout).expect("valid list JSON");
    assert_eq!(list_json["tokens"].as_array().unwrap().len(), 0);

    running.shutdown().await;
}

#[tokio::test]
async fn client_token_survives_host_restart_while_thread_grant_does_not() {
    let (dir, work_dir) = workspace();
    let client = reqwest::Client::new();

    // Host #1 with FakeEngine kept in an active turn so we can capture a real thread MCP token.
    let (fake1, running1) = start_with_active_engine(dir.path()).await;
    let gen1 = running1.ready.generation;
    let mcp = Mcp {
        client,
        url: running1.ready.mcp_url.clone(),
    };

    let (_client_id, client_token, _) =
        create_client_token_cli(dir.path(), "SurvivesRestart", None);

    let (thread_id, thread_token) =
        start_thread_and_get_mcp_token(&running1.host, &fake1, "gen1-thread", &work_dir).await;

    // Both tokens authenticate on host #1.
    mcp.call_ok(&client_token, "thread.list", json!({})).await;

    let thread_res1 = mcp.rpc(&thread_token, "tools/list", json!({})).await;
    assert!(thread_res1["result"]["tools"].is_array());

    // Shut down host #1 cleanly.
    running1.shutdown().await;

    // Start host #2 on the exact same data_dir (new host generation).
    let running2 = goat2_host::server::start(cfg(dir.path())).await.unwrap();
    assert!(
        running2.ready.generation > gen1,
        "expected new host generation: gen1={gen1}, gen2={}",
        running2.ready.generation
    );
    let mcp = Mcp {
        url: running2.ready.mcp_url.clone(),
        ..mcp
    };

    // Persistent client token STILL succeeds on host #2 and sees the persisted thread.
    let client_res2 = mcp.call_ok(&client_token, "thread.list", json!({})).await;
    assert_thread_listed(
        &client_res2,
        &thread_id,
        "persisted thread missing after restart",
    );

    // Ephemeral thread grant from host #1 is rejected with HTTP 401 on host #2.
    let (stale_status, _) = mcp
        .post_raw(Some(&thread_token), "tools/list", json!({}))
        .await;
    assert_eq!(stale_status, 401);

    running2.shutdown().await;
}

#[tokio::test]
async fn outside_client_refuses_thread_only_tools_and_enforces_permission_modes() {
    let dir = tempfile::tempdir().unwrap();
    let running = goat2_host::server::start(cfg(dir.path())).await.unwrap();
    let mcp = Mcp::new(running.ready.mcp_url.clone());

    let project_root = dir.path().join("project-modes");
    let project_id = create_project(&running.host, "modes", "Modes Project", &project_root).await;

    let (approval_thread_id, full_access_thread_id) = project_threads(
        &running.host,
        &project_id,
        &project_root,
        ("thr-approval", "Approval Thread"),
        ("thr-full", "Full Access Thread"),
    )
    .await;

    for (thread, expected) in [
        (&approval_thread_id, RuntimeMode::ApprovalRequired),
        (&full_access_thread_id, RuntimeMode::FullAccess),
    ] {
        assert_eq!(
            running
                .host
                .store()
                .card(thread)
                .unwrap()
                .engine
                .runtime_mode,
            expected
        );
    }

    let (_, ro_token, ro_json) =
        create_client_token_cli(dir.path(), "RO Client", Some("read-only"));
    assert_eq!(ro_json["mode"], "read-only");

    let (_, default_token, default_json) =
        create_client_token_cli(dir.path(), "Default Client", None);
    assert_eq!(default_json["mode"], "approval-required");

    let (_, full_token, full_json) =
        create_client_token_cli(dir.path(), "Full Access Client", Some("full-access"));
    assert_eq!(full_json["mode"], "full-access");

    // 1. Thread-only tools are refused for ALL three client tokens.
    let thread_only_calls = [
        (
            "origin.report",
            json!({ "status": "progress", "summary": "external attempt" }),
        ),
        (
            "thread.report_result",
            json!({ "outcome": "succeeded", "summary": "external attempt" }),
        ),
        ("task.create", json!({ "task": "external task" })),
        ("screen.run", json!({ "code": "1 + 1" })),
        ("code.run", json!({ "code": "1 + 1" })),
        ("terminal.list", json!({})),
    ];
    for (mode_name, token) in [
        ("read-only", ro_token.as_str()),
        ("approval-required", default_token.as_str()),
        ("full-access", full_token.as_str()),
    ] {
        for (path, args) in &thread_only_calls {
            let res = mcp.call(token, path, args.clone()).await;
            assert_eq!(
                res["status"], "error",
                "mode={mode_name} path={path} must fail: {res}"
            );
            assert_eq!(
                res["error"]["code"], "unauthenticated",
                "mode={mode_name} path={path}: {res}"
            );
            assert_eq!(
                res["error"]["reason"], "thread_credential_required",
                "mode={mode_name} path={path}: {res}"
            );
        }
    }

    // 2. read-only token: reads succeed, mutations and SSH are refused, describe explains why.
    for (path, args) in [
        ("thread.list", json!({})),
        ("thread.read", json!({ "threadId": approval_thread_id })),
        ("project.list", json!({})),
        ("host.status", json!({})),
    ] {
        let res = mcp.call(&ro_token, path, args).await;
        assert_eq!(res["status"], "ok", "read-only {path} failed: {res}");
    }

    for (path, args) in [
        (
            "thread.send",
            json!({ "threadId": approval_thread_id, "text": "denied" }),
        ),
        (
            "thread.launch",
            json!({ "title": "Denied Launch", "projectId": project_id }),
        ),
        ("ssh.host_list", json!({})),
    ] {
        let res = mcp.call(&ro_token, path, args).await;
        assert_eq!(res["status"], "error", "read-only {path}: {res}");
        assert_eq!(
            res["error"]["code"], "permission_denied",
            "read-only {path}: {res}"
        );
        assert_eq!(
            res["error"]["reason"], "capability_denied",
            "read-only {path}: {res}"
        );
    }

    let ro_desc_send = mcp
        .describe(&ro_token, json!({ "path": "thread.send" }))
        .await;
    assert_eq!(ro_desc_send["status"], "ok", "{ro_desc_send}");
    assert_eq!(ro_desc_send["value"]["entry"]["available"]["now"], false);
    let ro_reason = ro_desc_send["value"]["entry"]["available"]["reason"]
        .as_str()
        .expect("read-only unavailability reason");
    assert!(
        ro_reason
            .to_ascii_lowercase()
            .contains("this mcp client was approved for read-only access."),
        "unexpected read-only describe reason: {ro_reason}"
    );

    // 3. Default (approval-required) token: can operate within ceiling, blocked from escalation
    //    and targetless launch.
    mcp.call_ok(
        &default_token,
        "thread.send",
        json!({ "threadId": approval_thread_id, "text": "hello approval thread" }),
    )
    .await;

    let send_full_denied = mcp
        .call(
            &default_token,
            "thread.send",
            json!({ "threadId": full_access_thread_id, "text": "should not escalate" }),
        )
        .await;
    assert_escalation_denied(&send_full_denied);

    let launch_default = mcp
        .call_ok(
            &default_token,
            "thread.launch",
            json!({ "title": "Default Mode Launch", "projectId": project_id }),
        )
        .await;
    assert_launched_mode(
        &running.host,
        &launch_default,
        RuntimeMode::ApprovalRequired,
        "launched thread card",
    );

    let launch_escalated = mcp
        .call(
            &default_token,
            "thread.launch",
            json!({
                "title": "Escalated Launch",
                "projectId": project_id,
                "runtimeMode": "full-access"
            }),
        )
        .await;
    assert_escalation_denied(&launch_escalated);

    let launch_targetless = mcp
        .call(
            &default_token,
            "thread.launch",
            json!({ "title": "Targetless Launch" }),
        )
        .await;
    assert_eq!(launch_targetless["status"], "error", "{launch_targetless}");
    assert_eq!(launch_targetless["error"]["code"], "invalid_request");
    assert_eq!(launch_targetless["error"]["reason"], "target_required");

    // 4. full-access token: can send to full-access thread and launch full-access threads.
    mcp.call_ok(
        &full_token,
        "thread.send",
        json!({ "threadId": full_access_thread_id, "text": "hello full access" }),
    )
    .await;

    let launch_full_ok = mcp
        .call_ok(
            &full_token,
            "thread.launch",
            json!({
                "title": "Full Access Launch",
                "projectId": project_id,
                "runtimeMode": "full-access"
            }),
        )
        .await;
    assert_launched_mode(
        &running.host,
        &launch_full_ok,
        RuntimeMode::FullAccess,
        "launched full-access thread card",
    );

    running.shutdown().await;
}

#[tokio::test]
async fn client_token_redacted_everywhere_in_logs_diagnostics_store_and_errors() {
    let dir = tempfile::tempdir().unwrap();
    let running = goat2_host::server::start(cfg(dir.path())).await.unwrap();
    let port = running.ready.port;
    let mcp = Mcp::new(running.ready.mcp_url.clone());

    let (token_id, raw_token, _) = create_client_token_cli(dir.path(), "RedactionAudit", None);

    // Valid MCP call succeeds.
    mcp.call_ok(&raw_token, "thread.list", json!({})).await;

    // Invalid MCP calls (echoing the raw token inside bogus tool arguments and auth failures)
    // must NEVER leak the raw token in any HTTP error response body.
    let mut error_bodies = Vec::new();

    let bad_token = "goat_mcp_bad_token_for_redaction_check_00000000000000";
    let (bad_auth_status, bad_auth_body) = mcp
        .post_raw(Some(bad_token), "initialize", initialize_params())
        .await;
    assert_eq!(bad_auth_status, 401);
    assert!(
        !bad_auth_body.contains(bad_token),
        "401 response echoed invalid client token: {bad_auth_body}"
    );
    error_bodies.push(bad_auth_body);

    let (read_err_raw, read_err_env) = mcp
        .tool_call_with_raw(
            &raw_token,
            "goat_call",
            json!({
                "path": "thread.read",
                "args": { "threadId": format!("missing-{raw_token}") }
            }),
        )
        .await;
    assert_eq!(read_err_env["status"], "error");
    error_bodies.push(read_err_raw);

    let (desc_err_raw, desc_err_env) = mcp
        .tool_call_with_raw(
            &raw_token,
            "goat_describe",
            json!({ "path": format!("nonexistent.{raw_token}") }),
        )
        .await;
    // An unknown name is searched (MCP-T3 S4); the answer echoes the query and must stay redacted.
    assert_eq!(desc_err_env["status"], "ok", "{desc_err_env}");
    error_bodies.push(desc_err_raw);

    let (bad_arg_raw, bad_arg_env) = mcp
        .tool_call_with_raw(
            &raw_token,
            "goat_call",
            json!({
                "path": "thread.list",
                format!("bogus_{raw_token}"): "x"
            }),
        )
        .await;
    assert_eq!(bad_arg_env["status"], "error");
    error_bodies.push(bad_arg_raw);

    // A search that matches still never returns the token, whole or split into words (MCP-T3 S4).
    for arguments in [
        json!({ "path": format!("thread.{raw_token}") }),
        json!({ "query": format!("thread {raw_token}") }),
    ] {
        let (raw, envelope) = mcp
            .tool_call_with_raw(&raw_token, "goat_describe", arguments)
            .await;
        assert_eq!(envelope["value"]["depth"], "search", "{envelope}");
        assert!(envelope["value"]["total"].as_u64() > Some(0), "{envelope}");
        error_bodies.push(raw);
    }
    // Search lowercases its words, so look for the token's random part in any case.
    let suffix = raw_token.trim_start_matches("goat_mcp_").to_lowercase();
    for body in &error_bodies {
        assert!(
            !body.contains(&raw_token) && !body.to_lowercase().contains(&suffix),
            "HTTP /mcp error response leaked raw client token: {body}"
        );
    }

    // Record a HostLogWriter entry containing the raw token (simulating accidental logging).
    let diag = running.host.diagnostics().expect("host diagnostics");
    diag.host_log().record(
        HostLogLevel::Warn,
        format!("mcp.audit.{raw_token}"),
        format!("accidental token log: Authorization: Bearer {raw_token}"),
        Some(json!({
            "token": raw_token,
            "nested": { "header": format!("Bearer {raw_token}") }
        })),
    );

    // 1. <data_dir>/client-tokens.json never stores the raw token and has 0600 permissions.
    let tokens_path = dir.path().join(CLIENT_TOKENS_FILE);
    let store_raw = std::fs::read_to_string(&tokens_path).expect("read client-tokens.json");
    assert!(
        !store_raw.contains(&raw_token),
        "client-tokens.json must never store raw token"
    );
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = std::fs::metadata(&tokens_path)
            .expect("stat client-tokens.json")
            .permissions()
            .mode()
            & 0o777;
        assert_eq!(
            mode, 0o600,
            "client-tokens.json must have mode 0600, got {mode:o}"
        );
    }

    // 2. GET /diagnostics with UI token never contains the raw token (while containing our log).
    let diag_resp = mcp
        .client
        .get(format!("http://127.0.0.1:{port}/diagnostics"))
        .bearer_auth(UI_TOKEN)
        .send()
        .await
        .expect("GET /diagnostics");
    assert_eq!(diag_resp.status(), 200);
    let diag_body = diag_resp.text().await.expect("diagnostics body");
    assert!(
        diag_body.contains("accidental token log"),
        "expected recorded log entry in /diagnostics"
    );
    assert!(
        !diag_body.contains(&raw_token),
        "GET /diagnostics leaked raw client token"
    );

    // 3. <data_dir>/logs/host.jsonl never contains the raw token.
    let host_log_path = dir.path().join("logs").join("host.jsonl");
    assert!(
        host_log_path.exists(),
        "expected host.jsonl at {}",
        host_log_path.display()
    );
    let host_log_raw = std::fs::read_to_string(&host_log_path).expect("read host.jsonl");
    assert!(host_log_raw.contains("accidental token log"));
    assert!(
        !host_log_raw.contains(&raw_token),
        "host.jsonl leaked raw client token"
    );

    // 4. CLI auth client list (human & JSON) and auth client revoke (human & JSON) never leak.
    let check_cli = |args: &[&str]| {
        let output = run_auth_cli(dir.path(), args);
        assert_eq!(output.exit_code, EXIT_OK);
        assert!(!output.stdout.contains(&raw_token));
        assert!(!output.stderr.contains(&raw_token));
    };
    check_cli(&["auth", "client", "list"]);
    check_cli(&["auth", "client", "list", "--json"]);

    // Even if someone accidentally passes the raw token as the revoke ID, output is redacted.
    check_cli(&["auth", "client", "revoke", &raw_token]);
    check_cli(&["auth", "client", "revoke", &raw_token, "--json"]);
    check_cli(&["auth", "client", "revoke", &token_id]);

    running.shutdown().await;
}

#[tokio::test]
async fn thread_grant_still_works_unchanged_alongside_client_tokens() {
    let (dir, work_dir) = workspace();

    let (fake, running) = start_with_active_engine(dir.path()).await;
    let mcp = Mcp::new(running.ready.mcp_url.clone());

    // Active thread with its normal per-thread MCP grant.
    let (thread_id, thread_token) =
        start_thread_and_get_mcp_token(&running.host, &fake, "coexist-thread", &work_dir).await;

    // Persistent external MCP client token on the exact same running server.
    let (_, client_token, _) = create_client_token_cli(dir.path(), "CoexistingClient", None);

    // Run thread-grant calls and client-token calls concurrently against the same /mcp endpoint.
    let (
        thread_init,
        client_init,
        thread_desc_origin,
        client_desc_origin,
        thread_list_via_thread,
        thread_list_via_client,
    ) = tokio::join!(
        mcp.rpc(&thread_token, "initialize", initialize_params()),
        mcp.rpc(&client_token, "initialize", initialize_params()),
        mcp.describe(&thread_token, json!({ "path": "origin.report" })),
        mcp.describe(&client_token, json!({ "path": "origin.report" })),
        mcp.call(&thread_token, "thread.list", json!({ "allProjects": true })),
        mcp.call(&client_token, "thread.list", json!({})),
    );

    assert!(thread_init.get("result").is_some(), "{thread_init}");
    assert!(client_init.get("result").is_some(), "{client_init}");

    // Thread caller sees origin.report available == true; client token sees available == false.
    assert_eq!(thread_desc_origin["status"], "ok", "{thread_desc_origin}");
    assert_eq!(
        thread_desc_origin["value"]["entry"]["available"]["now"],
        true
    );

    assert_origin_unavailable(&client_desc_origin);

    // Both thread.list calls succeed and observe the active thread.
    for list in [&thread_list_via_thread, &thread_list_via_client] {
        assert_eq!(list["status"], "ok", "{list}");
        assert_thread_listed(list, &thread_id, "active thread missing");
    }

    running.shutdown().await;
}

#[tokio::test]
async fn keyed_outside_client_calls_preserve_grant_mode_caps_and_deduplicate() {
    let dir = tempfile::tempdir().expect("tempdir");
    let running = goat2_host::server::start(cfg(dir.path()))
        .await
        .expect("start host");
    let mcp = Mcp::new(format!("http://127.0.0.1:{}/mcp", running.ready.port));

    let project_root = dir.path().join("keyed-proj");
    let project_id = create_project(&running.host, "keyed", "Keyed Project", &project_root).await;

    let (approval_thread, full_thread) = project_threads(
        &running.host,
        &project_id,
        &project_root,
        ("keyed-approval", "Keyed Approval Thread"),
        ("keyed-full", "Keyed Full Thread"),
    )
    .await;

    let (_, default_token, _) = create_client_token_cli(dir.path(), "KeyedDefault", None);
    let (_, full_token, _) = create_client_token_cli(dir.path(), "KeyedFull", Some("full-access"));

    // 1. Keyed thread.send succeeds with clientRequestId and deduplicates on retry.
    let (send_1, send_1_retry) = mcp
        .call_and_retry(
            &default_token,
            "thread.send",
            json!({
                "threadId": approval_thread,
                "text": "keyed outside message",
                "clientRequestId": "keyed-send-1",
            }),
        )
        .await;
    assert_eq!(
        send_1_retry["value"]["inputId"], send_1["value"]["inputId"],
        "keyed retry must replay the original outcome"
    );

    // 2. Keyed thread.send to a higher-mode thread is refused with runtime_mode_escalation_denied.
    let send_escalate = mcp
        .call(
            &default_token,
            "thread.send",
            json!({
                "threadId": full_thread,
                "text": "should not escalate",
                "clientRequestId": "keyed-send-escalate-1",
            }),
        )
        .await;
    assert_escalation_denied(&send_escalate);

    // 3. Keyed thread.launch succeeds and deduplicates on retry.
    let (launch_1, launch_1_retry) = mcp
        .call_and_retry(
            &full_token,
            "thread.launch",
            json!({
                "title": "Keyed Launched Thread",
                "projectId": project_id,
                "runtimeMode": "full-access",
                "clientRequestId": "keyed-launch-1",
            }),
        )
        .await;
    assert_eq!(
        launch_1_retry["value"]["threadId"], launch_1["value"]["threadId"],
        "keyed launch retry must return the same threadId"
    );

    // 4. Keyed thread.organize succeeds on an allowed thread and refuses mode escalation.
    mcp.call_ok(
        &default_token,
        "thread.organize",
        json!({
            "action": "pin",
            "threadId": approval_thread,
            "clientRequestId": "keyed-org-1",
        }),
    )
    .await;

    let org_escalate = mcp
        .call(
            &default_token,
            "thread.organize",
            json!({
                "action": "pin",
                "threadId": full_thread,
                "clientRequestId": "keyed-org-escalate-1",
            }),
        )
        .await;
    assert_escalation_denied(&org_escalate);

    // An agent's send never reaches an archived thread (docs/lanes/MCP-T3.md section 1): the
    // target's actor refuses it under the card lock, with no check before it on this path.
    running
        .host
        .command(ClientFrame::ArchiveThread {
            req_id: "r-archive".into(),
            client_request_id: "archive-approval".into(),
            thread_id: approval_thread.clone(),
            archived: true,
            machine: None,
        })
        .await
        .expect("archive");
    let to_archived = mcp
        .call(
            &default_token,
            "thread.send",
            json!({ "threadId": approval_thread, "text": "anyone there" }),
        )
        .await;
    assert_eq!(to_archived["status"], "error", "{to_archived}");
    assert_eq!(
        to_archived["error"]["reason"], "thread_not_sendable",
        "{to_archived}"
    );

    running.shutdown().await;
}

#[tokio::test]
async fn describe_shows_nested_argument_shapes_and_errors_name_the_misfit() {
    let dir = tempfile::tempdir().expect("tempdir");
    let running = goat2_host::server::start(cfg(dir.path()))
        .await
        .expect("start host");
    let mcp = Mcp::new(format!("http://127.0.0.1:{}/mcp", running.ready.port));
    let (_, token, _) = create_client_token_cli(dir.path(), "Shapes", Some("full-access"));

    // Path detail spells the nested model choice (docs/lanes/MCP-T3.md S3).
    let launch = mcp
        .describe(&token, json!({ "path": "thread.launch" }))
        .await;
    let selection = launch["value"]["entry"]["argumentShapes"]["modelSelection"]
        .as_str()
        .unwrap_or_default()
        .to_owned();
    assert!(selection.contains("options?: [{id, value}]"), "{launch}");

    // A wrong nested shape names the argument and the shape it needs.
    let wrong = mcp
        .call(
            &token,
            "thread.launch",
            json!({
                "title": "shape",
                "modelSelection": {"instanceId": "codex", "model": "m", "options": "xhigh"},
            }),
        )
        .await;
    assert_eq!(wrong["error"]["reason"], "invalid_params", "{wrong}");
    assert_eq!(
        wrong["error"]["details"]["argument"], "modelSelection.options",
        "{wrong}"
    );
    assert_eq!(
        wrong["error"]["details"]["expectedShape"], "[{id, value}] | {id: string|boolean}",
        "{wrong}"
    );

    // An unknown detail says which ones exist.
    let detail = mcp
        .describe(&token, json!({ "path": "thread.read", "detail": "deep" }))
        .await;
    let message = detail["error"]["message"].as_str().unwrap_or_default();
    assert!(message.contains("names, summary or full"), "{detail}");

    // MCP-T3 S4: an outside client gets full path detail by default (GOAT 1 describe.ts:264).
    let full = mcp.describe(&token, json!({ "path": "thread.read" })).await;
    assert!(full["value"]["entry"]["inputSchema"].is_object(), "{full}");
    // A name that is no path or resource is searched.
    let searched = mcp
        .describe(&token, json!({ "path": "launch thread", "detail": "full" }))
        .await;
    assert_eq!(searched["value"]["depth"], "search", "{searched}");
    // detail full describes paths, so the search it becomes uses summary (no input schemas).
    assert!(
        (searched["value"]["entries"]
            .as_array()
            .into_iter()
            .flatten())
        .all(|e| e.get("inputSchema").is_none()),
        "{searched}"
    );
    assert!(
        searched["value"]["entries"]
            .as_array()
            .is_some_and(|e| e.iter().any(|e| e["path"] == "thread.launch")),
        "{searched}"
    );
    // goat_call on an unknown path names it and points at search (GOAT 1 handlers.ts:39-49).
    let unknown = mcp.call(&token, "thread.lunch", json!({})).await;
    assert_eq!(unknown["error"]["code"], "not_found", "{unknown}");
    assert_eq!(unknown["error"]["reason"], "unknown_path", "{unknown}");
    let message = unknown["error"]["message"].as_str().unwrap_or_default();
    assert!(
        message.contains("thread.lunch") && message.contains("goat_describe"),
        "{unknown}"
    );

    running.shutdown().await;
}

/// Lane goat2_mcp_reply_delivery S1: an outside MCP client sends with `waitForReply` and gets the
/// reply to its own message in the same call, then waits for replies with `thread.wait` in reply
/// mode under the read scope `thread.read` uses; a plain `thread.wait` (a child's waiter) stays
/// thread-only, and a wait above 60 s is refused at the edge.
#[tokio::test]
async fn outside_client_gets_the_reply_to_its_own_send_without_polling() {
    let (dir, work_dir) = workspace();
    let (fake, running) = start_with_active_engine(dir.path()).await;
    let mcp = Mcp::new(running.ready.mcp_url.clone());
    let target = approval_thread(&running.host, "reply-target", "Reply Target", &work_dir).await;
    let (_, full_token, _) =
        create_client_token_cli(dir.path(), "Reply Client", Some("full-access"));
    let (_, ro_token, _) = create_client_token_cli(dir.path(), "Reply Reader", Some("read-only"));

    let too_long = mcp
        .call(
            &full_token,
            "thread.send",
            json!({
                "threadId": target,
                "text": "never",
                "waitForReply": true,
                "waitTimeoutMs": 60001
            }),
        )
        .await;
    assert_eq!(too_long["status"], "error", "{too_long}");
    assert_eq!(too_long["error"]["reason"], "invalid_params", "{too_long}");

    let sending = {
        let (mcp, token, target) = (mcp.clone(), full_token.clone(), target.clone());
        tokio::spawn(async move {
            mcp.call(
                &token,
                "thread.send",
                json!({"threadId": target, "text": "outside question", "waitForReply": true,
                    "waitTimeoutMs": 30000}),
            )
            .await
        })
    };
    wait_for_turn(&fake, &target, "the sent message never started a run").await;
    assert!(fake.finish_turn(&target, "outside answer"));
    let sent = sending.await.unwrap();
    assert_eq!(sent["status"], "ok", "{sent}");
    let value = &sent["value"];
    assert_eq!(value["reply"]["outcome"], "replied", "{sent}");
    assert_eq!(value["reply"]["replyText"], "outside answer", "{sent}");
    assert_eq!(value["reply"]["inputId"], value["inputId"], "{sent}");
    let baseline = value["baselineSeq"].as_u64().expect("baselineSeq");

    // A read-only client waits for that reply the way thread.read lets it read it.
    let waited = mcp
        .call_ok(
            &ro_token,
            "thread.wait",
            json!({"threadId": target, "afterSeq": baseline, "inputId": value["inputId"],
            "returnReply": true, "timeoutMs": 1000}),
        )
        .await;
    assert_eq!(waited["value"]["outcome"], "replied", "{waited}");
    assert_eq!(waited["value"]["replyText"], "outside answer", "{waited}");

    let plain = mcp
        .call(
            &ro_token,
            "thread.wait",
            json!({"threadId": target, "timeoutMs": 10}),
        )
        .await;
    assert_eq!(plain["status"], "error", "{plain}");
    assert_eq!(
        plain["error"]["reason"], "thread_credential_required",
        "{plain}"
    );
    assert!(
        plain["error"]["message"]
            .as_str()
            .unwrap()
            .contains("afterSeq"),
        "{plain}"
    );
}

/// Reads JSON-RPC messages from an SSE response as they arrive.
struct SseMessages {
    response: reqwest::Response,
    buffer: String,
}

impl SseMessages {
    async fn next(&mut self) -> Value {
        tokio::time::timeout(Duration::from_secs(15), async {
            loop {
                if let Some(end) = self.buffer.find("\n\n") {
                    let event: String = self.buffer.drain(..end + 2).collect();
                    let data: Vec<&str> = event
                        .lines()
                        .filter_map(|l| l.strip_prefix("data:").map(str::trim_start))
                        .collect();
                    if !data.is_empty() && !data.join("").trim().is_empty() {
                        return serde_json::from_str(&data.join("\n")).expect("SSE data is JSON");
                    }
                    continue;
                }
                let chunk = self
                    .response
                    .chunk()
                    .await
                    .expect("SSE chunk")
                    .expect("SSE stream ended before the next message");
                self.buffer
                    .push_str(&String::from_utf8_lossy(&chunk).replace("\r\n", "\n"));
            }
        })
        .await
        .expect("an SSE message in time")
    }
}

/// Lane goat2_mcp_reply_delivery S2: a thread's replies are an MCP resource,
/// `goat://threads/<threadId>/replies`, on the stateless `/mcp`: `resources/read` gives where they
/// stand, and an MCP 2026-07-28 `subscriptions/listen` streams `notifications/resources/updated`
/// when a run ends, under `thread.read`'s authorization (a read-only client token may listen).
#[tokio::test]
async fn outside_client_listens_to_a_threads_replies_resource() {
    let (dir, work_dir) = workspace();
    let (fake, running) = start_with_active_engine(dir.path()).await;
    let mcp = Mcp::new(running.ready.mcp_url.clone());
    let target =
        approval_thread(&running.host, "replies-target", "Replies Target", &work_dir).await;
    let uri = format!("goat://threads/{target}/replies");
    let (_, full_token, _) =
        create_client_token_cli(dir.path(), "Replies Writer", Some("full-access"));
    let (_, ro_token, _) = create_client_token_cli(dir.path(), "Replies Reader", Some("read-only"));

    let init = mcp.rpc(&ro_token, "initialize", initialize_params()).await;
    assert_eq!(
        init["result"]["capabilities"]["resources"]["subscribe"], true,
        "{init}"
    );
    let templates = mcp
        .rpc(&ro_token, "resources/templates/list", json!({}))
        .await;
    assert_eq!(
        templates["result"]["resourceTemplates"][0]["uriTemplate"],
        "goat://threads/{threadId}/replies",
        "{templates}"
    );
    let read = |token: String| {
        let (mcp, uri) = (mcp.clone(), uri.clone());
        async move {
            let res = mcp.rpc(&token, "resources/read", json!({"uri": uri})).await;
            let text = res["result"]["contents"][0]["text"]
                .as_str()
                .expect("text contents")
                .to_owned();
            serde_json::from_str::<Value>(&text).expect("snapshot JSON")
        }
    };
    let before = read(ro_token.clone()).await;
    assert_eq!(before["threadId"], target.as_str(), "{before}");
    assert_eq!(before["running"], false);
    assert!(before.get("lastReply").is_none(), "{before}");

    let mut stream = mcp
        .listen_replies(&ro_token, &[uri.clone(), "file:///etc/passwd".into()])
        .await;
    let ack = stream.next().await;
    assert_eq!(
        ack["method"], "notifications/subscriptions/acknowledged",
        "{ack}"
    );
    let ack_text = ack.to_string();
    assert!(
        ack_text.contains(&uri) && !ack_text.contains("passwd"),
        "{ack}"
    );
    // Once its watches are in place the listen invalidates each uri once, so a run that ended
    // between the acknowledgment and the watch is never lost (review round 1 P1): the client
    // rereads.
    let initial = stream.next().await;
    assert_eq!(
        initial["method"], "notifications/resources/updated",
        "{initial}"
    );
    assert_eq!(initial["params"]["uri"], uri.as_str(), "{initial}");

    mcp.call_ok(
        &full_token,
        "thread.send",
        json!({"threadId": target, "text": "hello"}),
    )
    .await;
    wait_for_turn(&fake, &target, "the message never started a run").await;
    // The run's start changed "running": that is an update too (review round 1 P2).
    let started = stream.next().await;
    assert_eq!(
        started["method"], "notifications/resources/updated",
        "{started}"
    );
    assert_eq!(read(ro_token.clone()).await["running"], true);
    assert!(fake.finish_turn(&target, "listened answer"));
    let updated = stream.next().await;
    assert_eq!(
        updated["method"], "notifications/resources/updated",
        "{updated}"
    );
    assert_eq!(updated["params"]["uri"], uri.as_str(), "{updated}");
    let after = read(ro_token.clone()).await;
    assert_eq!(after["lastReply"]["outcome"], "replied", "{after}");
    assert_eq!(
        after["lastReply"]["replyText"], "listened answer",
        "{after}"
    );
    drop(stream);

    // A thread this machine does not have ends the listen with an error.
    let mut missing = mcp
        .listen_replies(&ro_token, &["goat://threads/thr_missing/replies".into()])
        .await;
    let first = missing.next().await;
    let end = if first.get("error").is_some() {
        first
    } else {
        missing.next().await
    };
    assert!(end.get("error").is_some(), "{end}");
    assert_eq!(end["id"], 7, "{end}");
}

/// Lane goat2_mcp_reply_delivery S3: an outside MCP client that sends and goes away fetches the
/// reply it missed from its own inbox (`thread.replies_inbox`), keyed by its token: another client
/// never sees it, reading by cursor changes nothing, and a thread (which gets wakes) is refused.
#[tokio::test]
async fn outside_client_fetches_missed_replies_from_its_inbox() {
    let (dir, work_dir) = workspace();
    let (fake, running) = start_with_active_engine(dir.path()).await;
    let mcp = Mcp::new(running.ready.mcp_url.clone());
    let target = approval_thread(&running.host, "inbox-target", "Inbox Target", &work_dir).await;
    let a = create_client_token_cli(dir.path(), "Inbox A", Some("full-access")).1;
    let b = create_client_token_cli(dir.path(), "Inbox B", Some("full-access")).1;
    let ro = create_client_token_cli(dir.path(), "Inbox Reader", Some("read-only")).1;

    let sent = mcp
        .call_ok(
            &a,
            "thread.send",
            json!({"threadId": target, "text": "while you were away"}),
        )
        .await;
    assert_eq!(sent["value"]["inbox"], "watching", "{sent}");
    let input = sent["value"]["inputId"].as_str().unwrap().to_owned();
    wait_for_turn(&fake, &target, "the message never started a run").await;
    assert!(fake.finish_turn(&target, "the answer you missed"));

    // A comes back later and reads its inbox from the start.
    let inbox = mcp.inbox_until_delivered(&a, None).await;
    let delivery = &inbox["deliveries"][0];
    assert_eq!(delivery["inReplyToInputId"], input.as_str(), "{inbox}");
    assert_eq!(delivery["threadId"], target.as_str(), "{inbox}");
    assert_eq!(delivery["outcome"], "replied", "{inbox}");
    assert_eq!(delivery["summary"], "the answer you missed", "{inbox}");
    assert!(delivery["replySeq"].is_u64(), "{inbox}");
    assert_eq!(
        inbox["nextAfterDeliveryId"], delivery["deliveryId"],
        "{inbox}"
    );
    assert_eq!(inbox["pending"], 0, "{inbox}");

    // After the cursor nothing is new, and the read removed nothing.
    let after = mcp
        .call(
            &a,
            "thread.replies_inbox",
            json!({"afterDeliveryId": inbox["nextAfterDeliveryId"]}),
        )
        .await;
    assert_eq!(after["value"]["deliveries"], json!([]), "{after}");
    let again = mcp.call(&a, "thread.replies_inbox", json!({})).await;
    assert_eq!(
        again["value"]["deliveries"].as_array().map(Vec::len),
        Some(1),
        "{again}"
    );

    // Other clients' inboxes do not hold A's reply.
    for other in [&b, &ro] {
        let theirs = mcp.call_ok(other, "thread.replies_inbox", json!({})).await;
        assert_eq!(theirs["value"]["deliveries"], json!([]), "{theirs}");
    }

    // A thread gets its children's results as wakes: the inbox is for outside clients.
    let (_, thread_token) =
        start_thread_and_get_mcp_token(&running.host, &fake, "inbox-agent", &work_dir).await;
    let refused = mcp
        .call(&thread_token, "thread.replies_inbox", json!({}))
        .await;
    assert_eq!(refused["status"], "error", "{refused}");
    assert_eq!(refused["error"]["reason"], "not_allowed", "{refused}");
}

/// S3 round 1: a host restart drops the inbox. A cursor from before it is not compared with the new
/// run's ids (the read says missed), a keyed retry of the send watches the message again and files
/// its reply once (a later retry says delivered), a malformed cursor is refused, and a thread
/// deleted before it answered files a failed delivery instead of leaving the watch to expire.
#[tokio::test]
async fn outside_client_inbox_recovers_after_a_host_restart() {
    let (dir, work_dir) = workspace();
    let client = reqwest::Client::new();
    let (fake1, running1) = start_with_active_engine(dir.path()).await;
    let target = approval_thread(&running1.host, "inbox-restart", "Inbox Restart", &work_dir).await;
    let (_, a, _) = create_client_token_cli(dir.path(), "Inbox Restart", Some("full-access"));
    let mcp = Mcp {
        client,
        url: running1.ready.mcp_url.clone(),
    };
    let keyed =
        json!({"threadId": target, "text": "answer me", "clientRequestId": "inbox-restart"});
    let sent = mcp.call(&a, "thread.send", keyed.clone()).await;
    assert_eq!(sent["value"]["inbox"], "watching", "{sent}");
    let input = sent["value"]["inputId"].clone();
    // A retry while the reply is pending (the edge replays the keyed answer) watches nothing twice.
    let retry = mcp.call(&a, "thread.send", keyed.clone()).await;
    assert_eq!(
        (&retry["value"]["inputId"], &retry["value"]["inbox"]),
        (&input, &json!("watching")),
        "{retry}"
    );
    wait_for_turn(&fake1, &target, "the message never started a run").await;
    assert!(fake1.finish_turn(&target, "answered before the restart"));
    let before = mcp.inbox_until_delivered(&a, None).await;
    assert_eq!(
        before["deliveries"].as_array().map(Vec::len),
        Some(1),
        "{before}"
    );
    let old_cursor = before["nextAfterDeliveryId"].clone();
    running1.shutdown().await;

    let (fake2, running2) = start_with_active_engine(dir.path()).await;
    let mcp = Mcp {
        url: running2.ready.mcp_url.clone(),
        ..mcp
    };
    let after_restart = mcp
        .call_ok(
            &a,
            "thread.replies_inbox",
            json!({"afterDeliveryId": old_cursor}),
        )
        .await;
    assert_eq!(
        after_restart["value"]["deliveries"],
        json!([]),
        "{after_restart}"
    );
    assert_eq!(after_restart["value"]["missed"], true, "{after_restart}");
    assert_ne!(
        after_restart["value"]["nextAfterDeliveryId"], old_cursor,
        "a cursor of the new run: {after_restart}"
    );

    // The keyed retry (replayed from the durable key store) watches its message again and files
    // the reply it already got.
    let retry = mcp.call(&a, "thread.send", keyed.clone()).await;
    assert_eq!(retry["value"]["inputId"], input, "{retry}");
    assert_eq!(retry["value"]["inbox"], "watching", "{retry}");
    let refiled = mcp.inbox_until_delivered(&a, None).await;
    let delivery = &refiled["deliveries"][0];
    assert_eq!(delivery["inReplyToInputId"], input, "{refiled}");
    assert_eq!(delivery["outcome"], "replied", "{refiled}");
    assert_eq!(
        delivery["summary"], "answered before the restart",
        "{refiled}"
    );
    let cursor = refiled["nextAfterDeliveryId"].clone();
    let again = mcp.call(&a, "thread.send", keyed).await;
    assert_eq!(again["value"]["inbox"], "delivered", "{again}");
    let all = mcp.call(&a, "thread.replies_inbox", json!({})).await;
    assert_eq!(
        all["value"]["deliveries"].as_array().map(Vec::len),
        Some(1),
        "{all}"
    );

    let bad = mcp
        .call(&a, "thread.replies_inbox", json!({"afterDeliveryId": "12"}))
        .await;
    assert_eq!(bad["status"], "error", "{bad}");
    assert_eq!(bad["error"]["reason"], "invalid_params", "{bad}");

    // A thread deleted before it answered: each watch ends with a failed delivery saying so, the
    // running message's with the run deletion ended, and the message queued behind it (no run
    // ever takes it; its watch only sees the thread's feed close) without one.
    let doomed = approval_thread(&running2.host, "inbox-deleted", "Inbox Deleted", &work_dir).await;
    let sent = mcp
        .call(
            &a,
            "thread.send",
            json!({"threadId": doomed, "text": "you will be deleted"}),
        )
        .await;
    assert_eq!(sent["value"]["inbox"], "watching", "{sent}");
    wait_for_turn(&fake2, &doomed, "the message never started a run").await;
    let queued = mcp
        .call(
            &a,
            "thread.send",
            json!({"threadId": doomed, "text": "after that", "mode": "followup"}),
        )
        .await;
    assert_eq!(queued["value"]["inbox"], "watching", "{queued}");
    running2.host.delete_thread(&doomed).await.unwrap();
    let deadline = Instant::now() + Duration::from_secs(15);
    let failed = loop {
        let inbox = mcp
            .call(
                &a,
                "thread.replies_inbox",
                json!({"afterDeliveryId": cursor}),
            )
            .await;
        if inbox["value"]["deliveries"]
            .as_array()
            .is_some_and(|d| d.len() == 2)
        {
            break inbox["value"].clone();
        }
        assert!(Instant::now() < deadline, "not both failed: {inbox}");
        tokio::time::sleep(Duration::from_millis(20)).await;
    };
    let of = |input: &Value| {
        failed["deliveries"]
            .as_array()
            .unwrap()
            .iter()
            .find(|d| &d["inReplyToInputId"] == input)
            .cloned()
            .unwrap_or_else(|| panic!("no delivery for {input}: {failed}"))
    };
    let (ran, waited) = (
        of(&sent["value"]["inputId"]),
        of(&queued["value"]["inputId"]),
    );
    for d in [&ran, &waited] {
        assert_eq!(d["threadId"], doomed.as_str(), "{failed}");
        assert_eq!(d["outcome"], "failed", "{failed}");
        assert!(
            d["summary"].as_str().is_some_and(|s| s.contains("deleted")),
            "{failed}"
        );
    }
    assert!(ran["runId"].is_string(), "{failed}");
    assert!(waited.get("runId").is_none(), "{failed}");
    assert_eq!(failed["pending"], 0, "{failed}");
    running2.shutdown().await;
}

#[tokio::test]
async fn display_parent_http_replay_is_caller_scoped_and_rechecks_the_destination() {
    let dir = tempfile::tempdir().unwrap();
    let (fake, running) = start_with_active_engine(dir.path()).await;
    let mcp = Mcp::new(running.ready.mcp_url.clone());
    let (id, thread_token) =
        start_thread_and_get_mcp_token(&running.host, &fake, "owner", dir.path()).await;
    let (_, token, _) = create_client_token_cli(dir.path(), "Organizer", None);
    let child = approval_thread(&running.host, "child", "Child", dir.path()).await;
    let parent = approval_thread(&running.host, "parent", "Parent", dir.path()).await;
    let other = approval_thread(&running.host, "other", "Other", dir.path()).await;
    let call = async |grant: &str, args: Value| mcp.call(grant, "thread.organize", args).await;
    let read_parent = async |grant: &str, source: &ThreadId| {
        let read = mcp
            .call_ok(
                grant,
                "thread.read",
                json!({"threadId":source,"view":"summary"}),
            )
            .await;
        read["value"]["card"]
            .get("organizedParentThreadId")
            .cloned()
    };
    assert_eq!(read_parent(&token, &child).await, None);
    let move_to = |target: &ThreadId| {
        json!({
            "action":"reparent", "threadId":child, "parentThreadId":target, "clientRequestId":"move"
        })
    };
    let own = json!({"action":"reparent","parentThreadId":parent,"clientRequestId":"move"});
    let denied = call(&token, own.clone()).await;
    assert_eq!(denied["error"]["reason"], "target_required", "{denied}");
    let thread_move = call(&thread_token, own.clone()).await;
    assert_eq!(thread_move["status"], "ok", "{thread_move}");
    assert_eq!(read_parent(&thread_token, &id).await, Some(json!(parent)));
    let denied = call(&thread_token, move_to(&other)).await;
    assert_eq!(denied["error"]["reason"], "not_your_child", "{denied}");

    // Same key, distinct caller. A later unparent must survive a replay of the first move.
    let first = call(&token, move_to(&parent)).await;
    assert_eq!(first["status"], "ok", "{first}");
    assert_eq!(read_parent(&token, &child).await, Some(json!(parent)));
    let mismatch = call(&token, move_to(&other)).await;
    assert_eq!(
        mismatch["error"]["reason"], "idempotency_mismatch",
        "{mismatch}"
    );
    let clear =
        |id: &ThreadId| json!({"action":"unparent","threadId":id,"clientRequestId":"clear"});
    for (grant, source, args, original) in [
        (&token, &child, move_to(&parent), first),
        (&thread_token, &id, own, thread_move),
    ] {
        let cleared = call(grant, clear(source)).await;
        assert_eq!(cleared["status"], "ok", "{cleared}");
        let replay = call(grant, args).await;
        assert_eq!(
            replay["value"]["sequence"], original["value"]["sequence"],
            "{replay}"
        );
        assert_eq!(read_parent(grant, source).await, Some(Value::Null));
    }
    running
        .host
        .command(ClientFrame::ChangeThread {
            machine: None,
            interaction_mode: None,
            req_id: "raise".into(),
            client_request_id: "raise".into(),
            thread_id: parent.clone(),
            model_selection: None,
            runtime_mode: Some(RuntimeMode::FullAccess),
            follow_up_mode: None,
        })
        .await
        .unwrap();
    for args in [move_to(&parent), clear(&parent)] {
        let denied = call(&token, args).await;
        assert_eq!(
            denied["error"]["reason"], "runtime_mode_escalation_denied",
            "{denied}"
        );
    }
    running.shutdown().await;
}
