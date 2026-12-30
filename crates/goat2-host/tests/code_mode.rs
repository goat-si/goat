//! End-to-end integration tests for Universal Code Mode (`goat_run` / `code.run`),
//! ephemeral redacted script endpoint + `ResolveRequest` purge, 1-call-only approval cards,
//! `provider.update` MCP tool, and `goat2 provider update` CLI (`D-2026-12-01-R`).

// Links goat2-host-testkit: its pre-main constructor runs every git of this binary with the test config.
use goat2_host_mcp_dispatch::HostMcp as _;
use goat2_host_testkit as _;

use std::path::Path;
use std::sync::Arc;
use std::time::{Duration, Instant};

use goat2_contracts::{
    ApprovalDecision, ClientFrame, LogEvent, ModelSelection, RequestOutcome, RuntimeMode, ThreadId,
    ThreadKind, TurnItemBody,
};
use goat2_host::api::WsHost;
use goat2_host::config::{EngineChoice, HostConfig};
use goat2_host::engine::EngineEvent;
use goat2_host::engine::fake::{FakeCall, FakeEngine, FakeScript};
use serde_json::{Value, json};

const TEST_UI_TOKEN: &str = "code-mode-ui-token-xyz-987654";

fn private_tempdir() -> tempfile::TempDir {
    let dir = tempfile::tempdir().expect("create tempdir");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(dir.path(), std::fs::Permissions::from_mode(0o700))
            .expect("chmod 0700 tempdir");
    }
    dir
}

fn active_engine() -> FakeEngine {
    FakeEngine::new(FakeScript {
        auto_finish: false,
        ..FakeScript::default()
    })
}

fn plan_capable_engine() -> FakeEngine {
    let engine = active_engine();
    engine.set_supports_plan_mode(true);
    engine.set_probe(Ok(serde_json::from_value(json!({
        "installed": true, "version": "1.0.0", "status": "ready",
        "auth": {"status": "authenticated", "type": "chatgpt"},
        "models": [], "checkedAt": "2026-11-29T00:00:00Z"
    }))
    .unwrap()));
    engine
}

async fn wait_for_providers(
    host: &goat2_host::core::Host,
) -> tokio::sync::watch::Receiver<goat2_host::providers::ProviderList> {
    let mut prov_rx = host.watch_providers();
    tokio::time::timeout(Duration::from_secs(10), prov_rx.wait_for(Option::is_some))
        .await
        .expect("providers snapshot timeout")
        .expect("providers watch");
    prov_rx
}

async fn start_test_host(dir: &Path, engine: FakeEngine) -> goat2_host::server::Running {
    let cfg = HostConfig {
        data_dir: dir.to_path_buf(),
        port: 0,
        ui_token: Some(TEST_UI_TOKEN.into()),
        engine: EngineChoice::Fake,
        codex_bin: None,
        claude_bin: None,
        grok_bin: None,
        fx_bin: None,
        antigravity_bin: None,
        exit_on_stdin_close: false,
        owner: Default::default(),
        owner_id: None,
    };
    let started = Instant::now();
    loop {
        match goat2_host::server::start_with_engine(cfg.clone(), Some(Arc::new(engine.clone())))
            .await
        {
            Ok(running) => return running,
            Err(goat2_host::server::StartError::AlreadyRunning { .. })
                if started.elapsed() < Duration::from_secs(30) =>
            {
                tokio::time::sleep(Duration::from_millis(50)).await;
            }
            Err(err) => panic!("failed to start test host: {err}"),
        }
    }
}

struct CodeMcp<'a> {
    client: &'a reqwest::Client,
    url: &'a str,
    token: &'a str,
}

impl<'a> CodeMcp<'a> {
    fn new(client: &'a reqwest::Client, url: &'a str, token: &'a str) -> Self {
        Self { client, url, token }
    }

    async fn list(&self) -> Value {
        self.post(json!({ "jsonrpc": "2.0", "id": 1, "method": "tools/list" }))
            .await
    }

    async fn tool(&self, id: u64, name: &str, arguments: Value) -> Value {
        self.post(json!({
            "jsonrpc": "2.0",
            "id": id,
            "method": "tools/call",
            "params": { "name": name, "arguments": arguments }
        }))
        .await
    }

    async fn envelope(&self, id: u64, name: &str, arguments: Value) -> Value {
        let resp = self.tool(id, name, arguments).await;
        let text = resp["result"]["content"][0]["text"]
            .as_str()
            .expect("MCP content text");
        parse_mcp_json(text).expect("parse surface envelope")
    }

    async fn post(&self, body: Value) -> Value {
        let resp = self
            .client
            .post(self.url)
            .header("Authorization", format!("Bearer {}", self.token))
            .header("Accept", "application/json, text/event-stream")
            .json(&body)
            .send()
            .await
            .expect("POST /mcp");
        assert_eq!(resp.status(), reqwest::StatusCode::OK);
        resp.json::<Value>().await.expect("parse MCP JSON")
    }
}

fn codex_thread(
    req_id: &str,
    client_request_id: &str,
    title: &str,
    text: &str,
    runtime_mode: RuntimeMode,
    interaction_mode: Option<goat2_contracts::ProviderInteractionMode>,
) -> ClientFrame {
    ClientFrame::StartThread {
        additional_workspace_roots: None,
        context_records: None,
        interaction_mode,
        attachments: None,
        machine: None,
        req_id: req_id.into(),
        client_request_id: client_request_id.into(),
        kind: ThreadKind::User,
        title: Some(title.into()),
        bot_id: None,
        parent: None,
        side_chat_of: None,
        model_selection: Some(ModelSelection {
            instance_id: "codex".into(),
            model: "gpt-6.1-terra".into(),
            options: None,
        }),
        runtime_mode: Some(runtime_mode),
        cwd: Some("/tmp".into()),
        text: Some(text.into()),
        mode: None,
        workspace_strategy: None,
        project_id: None,
    }
}

fn resolve(
    thread_id: &ThreadId,
    request_id: &str,
    outcome: RequestOutcome,
    req_id: &str,
    client_request_id: &str,
) -> ClientFrame {
    ClientFrame::ResolveRequest {
        machine: None,
        req_id: req_id.into(),
        client_request_id: client_request_id.into(),
        thread_id: thread_id.clone(),
        request_id: goat2_contracts::RequestId::new(request_id),
        outcome,
        option_id: None,
        text: None,
        answers: None,
    }
}

async fn run_goat2(args: &[&str]) -> (i32, String, String) {
    let output = tokio::process::Command::new(env!("CARGO_BIN_EXE_goat2"))
        .args(args)
        .output()
        .await
        .expect("spawn goat2 binary");
    (
        output.status.code().unwrap_or(-1),
        String::from_utf8_lossy(&output.stdout).into_owned(),
        String::from_utf8_lossy(&output.stderr).into_owned(),
    )
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn code_mode_end_to_end_approval_ephemeral_script_purge_resume_and_cli() {
    let _helper = goat2_host::screen::test_support::ensure_helper();
    let dir = private_tempdir();
    let data_dir = dir.path().to_str().expect("utf-8 tempdir");

    let engine = active_engine();
    let running = start_test_host(dir.path(), engine.clone()).await;

    let _providers = wait_for_providers(&running.host).await;

    let (thread_id, mcp_token) =
        start_code_mode_thread(&running, &engine, "start-cm-e2e", "Code Mode E2E").await;

    let client = reqwest::Client::new();
    let mcp = CodeMcp::new(&client, &running.ready.mcp_url, &mcp_token);

    wait_for_probe_event().await;
    let listed = mcp.list().await;
    let tool_names: Vec<&str> = listed["result"]["tools"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|t| t["name"].as_str())
        .collect();
    assert!(
        tool_names.contains(&"goat_run"),
        "expected goat_run in tools/list after Layer 1 probe, got {tool_names:?}"
    );

    let secret_canary = "sk-canary9876543210abcdef9876543210";
    let script = format!(
        "// token: {secret_canary}\n\
const p = await goat.call(\"provider.list\", {{}});\n\
const u = await goat.call(\"provider.update\", {{ instanceId: \"codex\", codeMode: \"off\" }});\n\
return {{ providers: p.providers.length, updated: u }};"
    );

    let first_body = mcp.envelope(2, "goat_run", json!({ "code": script })).await;
    assert_eq!(first_body["status"], "needs_human", "{first_body}");
    let request_id = first_body["handoff"]["handoffId"]
        .as_str()
        .expect("handoffId")
        .to_owned();
    let lineage_id = first_body["cellAbort"]["lineageId"]
        .as_str()
        .expect("lineageId")
        .to_owned();
    assert!(lineage_id.starts_with("lin_"), "{first_body}");
    assert_eq!(first_body["cellAbort"]["completedCount"], 1);
    assert_eq!(
        first_body["cellAbort"]["blockedCall"]["path"],
        "provider.update"
    );
    assert_eq!(first_body["cellAbort"]["blockedCall"]["stepIndex"], 1);

    let lines = running.host.store().read_after(&thread_id, 0).unwrap();
    let full_log_json = serde_json::to_string(&lines).unwrap();
    assert!(
        !full_log_json.contains(secret_canary),
        "goat.jsonl must NEVER contain secret canary"
    );
    assert!(
        !full_log_json.contains("await goat.call(\"provider.list\""),
        "goat.jsonl must NEVER inline raw code cell script"
    );

    let opened = lines
        .iter()
        .find_map(|l| match &l.event {
            LogEvent::RequestOpened(req) if req.request_id.as_str() == request_id => Some(req),
            _ => None,
        })
        .expect("RequestOpened in log");
    let meta = opened
        .code_cell_approval
        .as_ref()
        .expect("code_cell_approval attached to RequestOpened");
    assert_eq!(meta.lineage_id, lineage_id);
    assert_eq!(meta.blocked_step, 1);
    assert_eq!(meta.blocked_path, "provider.update");
    assert_eq!(meta.completed_steps.len(), 1);
    assert_eq!(meta.completed_steps[0].path, "provider.list");
    let blob_id = meta
        .script_blob_id
        .as_deref()
        .expect("scriptBlobId present")
        .to_owned();

    if let Some(item) = &opened.item
        && let TurnItemBody::ApprovalRequest {
            options: Some(opts),
            ..
        } = &item.body
    {
        assert!(
            opts.iter()
                .all(|o| o.decision != ApprovalDecision::AcceptForSession),
            "code cell approvals must never offer AcceptForSession: {opts:?}"
        );
        assert!(
            opts.iter().any(|o| o.decision == ApprovalDecision::Accept),
            "expected Accept option"
        );
        assert!(
            opts.iter().any(|o| o.decision == ApprovalDecision::Decline),
            "expected Decline option"
        );
    } else {
        panic!("expected ApprovalRequest TurnItem on RequestOpened");
    }

    let script_url = format!(
        "http://127.0.0.1:{}/api/threads/{}/code-cell-scripts/{}",
        running.ready.port, thread_id, blob_id
    );
    let unauth = client.get(&script_url).send().await.unwrap();
    assert_eq!(unauth.status(), reqwest::StatusCode::UNAUTHORIZED);

    let authed = client
        .get(&script_url)
        .header("Authorization", format!("Bearer {TEST_UI_TOKEN}"))
        .send()
        .await
        .unwrap();
    assert_eq!(authed.status(), reqwest::StatusCode::OK);
    let script_json: Value = authed.json().await.unwrap();
    let served_script = script_json["script"].as_str().expect("script field");
    assert!(!served_script.contains(secret_canary));
    assert_eq!(
        served_script.lines().count(),
        script.lines().count(),
        "redacted script must preserve exact line count"
    );

    running
        .host
        .command(resolve(
            &thread_id,
            &request_id,
            RequestOutcome::Accept,
            "resolve-1",
            "resolve-cm-1",
        ))
        .await
        .expect("resolve approval");

    let after_purge = client
        .get(&script_url)
        .header("Authorization", format!("Bearer {TEST_UI_TOKEN}"))
        .send()
        .await
        .unwrap();
    assert_eq!(
        after_purge.status(),
        reqwest::StatusCode::NOT_FOUND,
        "ephemeral script blob must return 404 immediately after ResolveRequest"
    );

    let resume_resp = mcp
        .tool(
            3,
            "goat_run",
            json!({
                "code": script,
                "lineageId": lineage_id
            }),
        )
        .await;
    let resume_text = resume_resp["result"]["content"][0]["text"]
        .as_str()
        .expect("resume content text");
    let resume_body: Value = parse_mcp_json(resume_text).expect("parse resume body");
    assert_eq!(resume_body["status"], "ok", "{resume_body}");
    assert_eq!(resume_body["value"]["status"], "completed", "{resume_body}");
    assert_eq!(
        resume_body["value"]["value"]["updated"]["codeMode"], "off",
        "{resume_body}"
    );

    let providers_now = running.host.current_providers().expect("providers");
    let codex_entry = providers_now
        .iter()
        .find(|p| p.instance_id.as_str() == "codex")
        .expect("codex entry");
    assert_eq!(
        codex_entry.code_mode,
        Some(goat2_contracts::ProviderCodeMode::Off)
    );
    assert_eq!(codex_entry.code_mode_note, None);

    let (code, stdout, stderr) = run_goat2(&[
        "provider",
        "update",
        "codex",
        "--code-mode",
        "auto",
        "--json",
        "--data-dir",
        data_dir,
    ])
    .await;
    assert_eq!(code, 0, "stdout={stdout} stderr={stderr}");
    let cli_body: Value = serde_json::from_str(stdout.trim()).expect("cli json");
    assert_eq!(cli_body["status"], "ok", "{cli_body}");
    assert_eq!(cli_body["instanceId"], "codex");
    assert_eq!(cli_body["codeMode"], "auto");

    let (list_code, list_out, list_err) =
        run_goat2(&["provider", "list", "--json", "--data-dir", data_dir]).await;
    assert_eq!(list_code, 0, "stdout={list_out} stderr={list_err}");
    let list_json: Value = serde_json::from_str(list_out.trim()).expect("list json");
    let cli_codex = list_json["providers"]
        .as_array()
        .unwrap()
        .iter()
        .find(|p| p["instanceId"] == "codex")
        .expect("codex in cli list");
    assert_eq!(cli_codex["codeMode"], "auto");
    assert_eq!(cli_codex["codeModeNote"], "Native Code Mode active");

    running.shutdown().await;
}

async fn start_regression_thread(
    running: &goat2_host::server::Running,
    engine: &FakeEngine,
    key: &str,
) -> (ThreadId, String) {
    let _providers = wait_for_providers(&running.host).await;
    let started = start_code_mode_thread(running, engine, key, "Code Mode Regression").await;
    wait_for_probe_event().await;
    started
}

async fn wait_for_probe_event() {
    // discipline-allow: test-fixed-sleep preserve the in-process actor's probe delay after FakeEngine emits the event
    tokio::time::sleep(Duration::from_millis(50)).await;
}

async fn start_code_mode_thread(
    running: &goat2_host::server::Running,
    engine: &FakeEngine,
    client_req_id: &str,
    title: &str,
) -> (ThreadId, String) {
    let thread_id = running
        .host
        .command(codex_thread(
            "r1",
            client_req_id,
            title,
            "Run code mode",
            RuntimeMode::Auto,
            None,
        ))
        .await
        .expect("start thread")
        .thread_id
        .expect("thread_id");

    let mcp_token = wait_for_turn(
        engine,
        &thread_id,
        "engine never received mcp_token + active turn",
    )
    .await;

    assert!(
        engine.emit(
            &thread_id,
            EngineEvent::NativeCodeModeDetected {
                has_native_code_mode: false,
                source: "codex_config_read".into(),
            }
        ),
        "expected active fake engine session to accept NativeCodeModeDetected"
    );
    (thread_id, mcp_token)
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn p1_1_approval_in_code_cell_is_strictly_single_call_scoped() {
    let _helper = goat2_host::screen::test_support::ensure_helper();
    let dir = private_tempdir();
    let engine = active_engine();
    let running = start_test_host(dir.path(), engine.clone()).await;
    let (thread_id, mcp_token) = start_regression_thread(&running, &engine, "start-p1-1").await;

    let client = reqwest::Client::new();
    let mcp = CodeMcp::new(&client, &running.ready.mcp_url, &mcp_token);

    let script = r#"
const a = await goat.call("provider.update", { instanceId: "codex", enabled: true });
const b = await goat.call("environment.settings_update", { patch: { autoResumeLimitedThreads: true } });
return { a, b };
"#;

    let call1 = mcp.tool(1, "goat_run", json!({ "code": script })).await;
    let body1: Value = tool_body(&call1);
    assert_eq!(body1["status"], "needs_human", "{body1}");
    let req_step0 = body1["handoff"]["handoffId"].as_str().unwrap().to_owned();
    let lineage_id = body1["cellAbort"]["lineageId"].as_str().unwrap().to_owned();
    assert_eq!(body1["cellAbort"]["blockedCall"]["stepIndex"], 0);
    assert_eq!(body1["cellAbort"]["blockedCall"]["path"], "provider.update");

    running
        .host
        .command(resolve(
            &thread_id,
            &req_step0,
            RequestOutcome::Accept,
            "res-1",
            "resolve-p1-1-step0",
        ))
        .await
        .expect("approve step 0");

    let call2 = mcp
        .tool(
            2,
            "goat_run",
            json!({ "code": script, "lineageId": lineage_id }),
        )
        .await;
    let body2: Value = tool_body(&call2);
    assert_eq!(
        body2["status"], "needs_human",
        "step 1 in the SAME run must NOT bypass approval after step 0 was approved: {body2}"
    );
    let req_step1 = body2["handoff"]["handoffId"].as_str().unwrap().to_owned();
    assert_ne!(
        req_step1, req_step0,
        "step 1 must open a distinct single-call approval request"
    );
    assert_eq!(body2["cellAbort"]["completedCount"], 1);
    assert_eq!(body2["cellAbort"]["blockedCall"]["stepIndex"], 1);
    assert_eq!(
        body2["cellAbort"]["blockedCall"]["path"],
        "environment.settings_update"
    );

    let diff_args_call = mcp.tool(3, "goat_run", json!({
        "code": "return await goat.call(\"provider.update\", { instanceId: \"codex\", enabled: false });"
    })).await;
    let diff_body: Value = tool_body(&diff_args_call);
    assert_eq!(
        diff_body["status"], "needs_human",
        "provider.update with different args in the SAME run MUST open a fresh approval: {diff_body}"
    );
    assert_ne!(
        diff_body["handoff"]["handoffId"].as_str().unwrap(),
        req_step0
    );

    running.shutdown().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn p1_2_task_local_approval_context_isolates_reads_and_outer_calls() {
    let _helper = goat2_host::screen::test_support::ensure_helper();
    let dir = private_tempdir();
    let engine = active_engine();
    let running = start_test_host(dir.path(), engine.clone()).await;
    let (thread_id, mcp_token) = start_regression_thread(&running, &engine, "start-p1-2").await;

    let client = reqwest::Client::new();
    let mcp = CodeMcp::new(&client, &running.ready.mcp_url, &mcp_token);

    let read_script = r#"
const [p, t] = await goat.parallel([
  { path: "provider.list", args: {} },
  { path: "terminal.list", args: {} }
]);
return { p, t };
"#;
    let cell_resp = mcp
        .tool(1, "goat_run", json!({ "code": read_script }))
        .await;
    let cell_body: Value = tool_body(&cell_resp);
    assert_eq!(cell_body["status"], "needs_human", "{cell_body}");
    let term_req_id = cell_body["handoff"]["handoffId"]
        .as_str()
        .unwrap()
        .to_owned();
    let lineage_id = cell_body["cellAbort"]["lineageId"]
        .as_str()
        .unwrap()
        .to_owned();

    let lines = running.host.store().read_after(&thread_id, 0).unwrap();
    let term_opened = lines
        .iter()
        .find_map(|l| match &l.event {
            LogEvent::RequestOpened(req) if req.request_id.as_str() == term_req_id => Some(req),
            _ => None,
        })
        .expect("terminal.list RequestOpened");
    let term_meta = term_opened
        .code_cell_approval
        .as_ref()
        .expect("parallel read inside code cell must carry code_cell_approval");
    assert_eq!(term_meta.lineage_id, lineage_id);
    assert_eq!(term_meta.blocked_path, "terminal.list");
    assert_eq!(term_meta.blocked_args_summary.as_deref(), Some("{}"));
    let blob_id = term_meta
        .script_blob_id
        .as_deref()
        .expect("scriptBlobId on read grant")
        .to_owned();
    if let Some(item) = &term_opened.item
        && let TurnItemBody::ApprovalRequest {
            options: Some(opts),
            ..
        } = &item.body
    {
        assert!(
            opts.iter()
                .all(|o| o.decision != ApprovalDecision::AcceptForSession),
            "parallel read grant in code cell must NEVER offer AcceptForSession: {opts:?}"
        );
    } else {
        panic!("expected ApprovalRequest item on terminal.list grant");
    }

    let script_url = format!(
        "http://127.0.0.1:{}/api/threads/{}/code-cell-scripts/{}",
        running.ready.port, thread_id, blob_id
    );
    let evil_origin_resp = client
        .get(&script_url)
        .header("Authorization", format!("Bearer {TEST_UI_TOKEN}"))
        .header("Origin", "https://evil.example")
        .send()
        .await
        .unwrap();
    assert_eq!(evil_origin_resp.status(), reqwest::StatusCode::FORBIDDEN);
    assert!(
        evil_origin_resp
            .headers()
            .get("access-control-allow-origin")
            .is_none(),
        "untrusted Origin must NEVER be echoed in Access-Control-Allow-Origin"
    );

    let outer_future = mcp.tool(
        2,
        "goat_call",
        json!({
            "path": "provider.update",
            "args": {
                "instanceId": "codex",
                "enabled": true,
                "clientRequestId": "outer-p1-2-1"
            }
        }),
    );
    let cell_concurrent = mcp.tool(
        3,
        "goat_run",
        json!({
            "code": "return await goat.call(\"provider.list\", {});"
        }),
    );
    let (outer_resp, concurrent_cell_resp) = tokio::join!(outer_future, cell_concurrent);
    let concurrent_body: Value = tool_body(&concurrent_cell_resp);
    assert_eq!(concurrent_body["status"], "ok", "{concurrent_body}");

    let outer_body: Value = tool_body(&outer_resp);
    assert_eq!(outer_body["status"], "needs_human", "{outer_body}");
    let outer_req_id = outer_body["handoff"]["handoffId"]
        .as_str()
        .unwrap()
        .to_owned();

    let lines2 = running.host.store().read_after(&thread_id, 0).unwrap();
    let outer_opened = lines2
        .iter()
        .find_map(|l| match &l.event {
            LogEvent::RequestOpened(req) if req.request_id.as_str() == outer_req_id => Some(req),
            _ => None,
        })
        .expect("outer provider.update RequestOpened");
    assert!(
        outer_opened.code_cell_approval.is_none(),
        "outer MCP call on same thread MUST NEVER inherit code_cell_approval metadata"
    );
    if let Some(item) = &outer_opened.item
        && let TurnItemBody::ApprovalRequest {
            options: Some(opts),
            ..
        } = &item.body
    {
        assert!(
            opts.iter()
                .any(|o| o.decision == ApprovalDecision::AcceptForSession),
            "outer person-run approval must still offer AcceptForSession: {opts:?}"
        );
    } else {
        panic!("expected ApprovalRequest item on outer call");
    }

    running
        .host
        .command(resolve(
            &thread_id,
            &term_req_id,
            RequestOutcome::Accept,
            "res-term",
            "resolve-p1-2-term",
        ))
        .await
        .expect("approve terminal.list step");

    let second_term_cell = mcp
        .tool(
            4,
            "goat_run",
            json!({ "code": "return await goat.call(\"terminal.list\", {});" }),
        )
        .await;
    let second_term_body: Value = tool_body(&second_term_cell);
    assert_eq!(
        second_term_body["status"], "needs_human",
        "second terminal.list call in a different cell/lineage MUST open a fresh approval: {second_term_body}"
    );
    assert_ne!(
        second_term_body["handoff"]["handoffId"].as_str().unwrap(),
        term_req_id
    );

    running.shutdown().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn p1_6_sandbox_probe_failure_gates_exposure_and_surfaces_note() {
    let _helper = goat2_host::screen::test_support::ensure_helper();
    let dir = private_tempdir();
    let engine = active_engine();
    let (store, _report) =
        goat2_host::store::LaneAStore::open(dir.path()).expect("open LaneAStore");
    let store = Arc::new(store);
    let mut opts = goat2_host::core::HostOptions::new(
        dir.path().to_path_buf(),
        1,
        TEST_UI_TOKEN.to_owned(),
        "/tmp".to_owned(),
    );
    opts.plan_mode_enabled = true; // Plan coverage behind the host switch (off by default, owner 2026-12-05)
    let factories = std::collections::BTreeMap::from([(
        "claudeAgent".to_owned(),
        Arc::new(engine.clone()) as Arc<dyn goat2_host::engine::EngineFactory>,
    )]);
    let host = goat2_host::core::Host::open_with_factories(
        opts,
        store,
        factories,
        goat2_host::stall::StallRecorder::open(dir.path()).expect("open StallRecorder"),
    )
    .expect("open host with claudeAgent");

    // Inject a sandbox probe failure BEFORE providers snapshot & MCP calls!
    host.sandbox_probe()
        .record_failure("appcontainer_verify_failed");

    let app = goat2_host::mcp::router_with_challenge_store(
        Arc::new(goat2_host_mcp_dispatch::McpSurface(host.clone())),
        Arc::new(goat2_host::http_guard::McpChallengeStore::new()),
        false,
    );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let mcp_url = format!("http://127.0.0.1:{port}/mcp");
    host.set_mcp_url(mcp_url.clone());
    let server_handle = tokio::spawn(async move {
        let _ = axum::serve(listener, app).await;
    });

    let _providers = wait_for_providers(&host).await;
    let providers = host.current_providers().expect("current providers");
    let claude = providers
        .iter()
        .find(|p| p.instance_id.as_str() == "claudeAgent")
        .expect("claudeAgent entry");
    assert_eq!(
        claude.code_mode,
        Some(goat2_contracts::ProviderCodeMode::Auto)
    );
    assert_eq!(
        claude.code_mode_note.as_deref(),
        Some("Auto (currently Off: appcontainer_verify_failed)")
    );

    let thread_id = host
        .command(ClientFrame::StartThread {
            additional_workspace_roots: None,
            context_records: None,
            interaction_mode: None,
            attachments: None,
            machine: None,
            req_id: "r-p1-6".into(),
            client_request_id: "start-p1-6".into(),
            kind: ThreadKind::User,
            title: Some("Sandbox Gate Test".into()),
            bot_id: None,
            parent: None,
            side_chat_of: None,
            model_selection: Some(ModelSelection {
                instance_id: "claudeAgent".into(),
                model: "claude-sonnet".into(),
                options: None,
            }),
            runtime_mode: Some(RuntimeMode::Auto),
            cwd: Some("/tmp".into()),
            text: Some("Check sandbox gate".into()),
            mode: None,
            workspace_strategy: None,
            project_id: None,
        })
        .await
        .expect("start claudeAgent thread")
        .thread_id
        .expect("thread_id");

    let mcp_token = wait_for_turn(
        &engine,
        &thread_id,
        "engine never received mcp_token + active turn",
    )
    .await;

    let client = reqwest::Client::new();

    let mcp = CodeMcp::new(&client, &mcp_url, &mcp_token);
    let listed = mcp.list().await;
    let tool_names: Vec<&str> = listed["result"]["tools"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|t| t["name"].as_str())
        .collect();
    assert!(
        !tool_names.contains(&"goat_run"),
        "sandbox probe failure must hide goat_run from tools/list, got {tool_names:?}"
    );

    let call_resp = mcp
        .tool(2, "goat_run", json!({ "code": "return 1 + 1;" }))
        .await;
    let call_body: Value = tool_body(&call_resp);
    assert_eq!(call_body["status"], "error", "{call_body}");
    assert_eq!(
        call_body["error"]["reason"], "code_mode_unavailable",
        "{call_body}"
    );

    server_handle.abort();
    host.shutdown().await;
}

async fn expose_goat_run(engine: &FakeEngine, thread_id: &ThreadId) {
    assert!(engine.emit(
        thread_id,
        EngineEvent::NativeCodeModeDetected {
            has_native_code_mode: false,
            source: "codex_config_read".into(),
        }
    ));
    wait_for_probe_event().await;
}

async fn wait_for_mcp_token(engine: &FakeEngine, thread_id: &ThreadId) -> String {
    wait_for_turn(
        engine,
        thread_id,
        &format!("engine never received mcp_token + active turn for {thread_id}"),
    )
    .await
}

async fn wait_for_turn(engine: &FakeEngine, thread_id: &ThreadId, timeout_message: &str) -> String {
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        let calls = engine.calls();
        let started_turn = calls
            .iter()
            .any(|c| matches!(c, FakeCall::Turn { thread_id: tid, .. } if tid == thread_id));
        if started_turn
            && let Some(tok) = calls.into_iter().rev().find_map(|c| match c {
                FakeCall::Start {
                    thread_id: tid,
                    mcp_token,
                    ..
                } if tid == *thread_id => Some(mcp_token),
                _ => None,
            })
        {
            return tok;
        }
        // discipline-allow: test-wall-clock bounds polling an in-process FakeEngine, no child process
        assert!(Instant::now() < deadline, "{timeout_message}");
        // discipline-allow: test-fixed-sleep poll the in-process FakeEngine for a matching start and turn
        tokio::time::sleep(Duration::from_millis(15)).await;
    }
}

fn tool_body(response: &Value) -> Value {
    parse_mcp_json(response["result"]["content"][0]["text"].as_str().unwrap()).unwrap()
}

fn parse_mcp_json(text: &str) -> serde_json::Result<Value> {
    serde_json::from_str(goat2_contracts::untrusted::untrusted_tool_json_text(text))
}

fn assert_code_cell_request_single_call_only(
    host: &goat2_host::core::Host,
    thread_id: &ThreadId,
    request_id: &str,
    expected_path: &str,
    expected_step: u32,
) {
    let lines = host.store().read_after(thread_id, 0).unwrap();
    let opened = lines
        .iter()
        .find_map(|l| match &l.event {
            LogEvent::RequestOpened(req) if req.request_id.as_str() == request_id => Some(req),
            _ => None,
        })
        .unwrap_or_else(|| panic!("expected RequestOpened for {request_id}"));
    let meta = opened
        .code_cell_approval
        .as_ref()
        .unwrap_or_else(|| panic!("expected code_cell_approval on {request_id}"));
    assert_eq!(meta.blocked_path, expected_path);
    assert_eq!(meta.blocked_step, expected_step);
    let item = opened.item.as_ref().expect("ApprovalRequest item");
    let TurnItemBody::ApprovalRequest {
        options: Some(opts),
        ..
    } = &item.body
    else {
        panic!("expected ApprovalRequest TurnItem options on {request_id}");
    };
    assert!(
        opts.iter()
            .all(|o| o.decision != ApprovalDecision::AcceptForSession),
        "code cell approval {request_id} must NOT offer AcceptForSession: {opts:?}"
    );
    assert!(opts.iter().any(|o| o.decision == ApprovalDecision::Accept));
    assert!(opts.iter().any(|o| o.decision == ApprovalDecision::Decline));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn s3_02_code_cell_appearance_theme_approval_never_unlocks_provider_drain_or_honors_session_grants()
 {
    let _helper = goat2_host::screen::test_support::ensure_helper();
    let dir = private_tempdir();
    let engine = active_engine();
    let running = start_test_host(dir.path(), engine.clone()).await;

    let _providers = wait_for_providers(&running.host).await;

    // Enable agent theme writes as a person so `appearance.theme_set` reaches the approval gate.
    let enable_theme_frame: ClientFrame = serde_json::from_value(json!({
        "type": "update_settings",
        "reqId": "enable-theme-writes",
        "clientRequestId": "enable-theme-writes-1",
        "enableAgentThemeWrites": true
    }))
    .expect("UpdateSettings frame");
    running
        .host
        .command(enable_theme_frame)
        .await
        .expect("enableAgentThemeWrites");

    let thread_id = running
        .host
        .command(codex_thread(
            "r-s302-1",
            "start-s302-1",
            "S3-02 Control Single Call",
            "Test S3-02 control gate",
            RuntimeMode::Auto,
            None,
        ))
        .await
        .expect("start thread 1")
        .thread_id
        .expect("thread_id");

    let mcp_token = wait_for_mcp_token(&engine, &thread_id).await;
    expose_goat_run(&engine, &thread_id).await;

    let client = reqwest::Client::new();
    let mcp = CodeMcp::new(&client, &running.ready.mcp_url, &mcp_token);

    let outer_args = json!({
        "path": "environment.settings_update",
        "args": {
            "patch": { "snoozeLimitedThreads": true },
            "clientRequestId": "outer-settings-session-1"
        }
    });
    let outer_ask = mcp.envelope(1, "goat_call", outer_args.clone()).await;
    assert_eq!(outer_ask["status"], "needs_human", "{outer_ask}");
    let outer_req_id = outer_ask["handoff"]["handoffId"]
        .as_str()
        .expect("outer handoffId")
        .to_owned();

    running
        .host
        .command(resolve(
            &thread_id,
            &outer_req_id,
            RequestOutcome::AcceptForSession,
            "res-outer-session",
            "res-outer-session-1",
        ))
        .await
        .expect("resolve outer settings.write with AcceptForSession");

    let outer_ok = mcp.envelope(2, "goat_call", outer_args).await;
    assert_eq!(outer_ok["status"], "ok", "{outer_ok}");

    let script = r#"
const a = await goat.call("appearance.theme_set", { clear: true });
const p = await goat.call("provider.set_enabled", { instanceId: "codex", enabled: true });
const m = await goat.call("machine.drain", { nodeId: "local-dev" });
return { a, p, m };
"#;
    let step0_resp = mcp.envelope(3, "goat_run", json!({ "code": script })).await;
    assert_eq!(
        step0_resp["status"], "needs_human",
        "step 0 appearance.theme_set must NOT honor prior AcceptForSession: {step0_resp}"
    );
    let step0_req_id = step0_resp["handoff"]["handoffId"]
        .as_str()
        .expect("step0 handoffId")
        .to_owned();
    let lineage_id = step0_resp["cellAbort"]["lineageId"]
        .as_str()
        .expect("lineageId")
        .to_owned();
    assert_eq!(
        step0_resp["cellAbort"]["blockedCall"]["path"],
        "appearance.theme_set"
    );
    assert_code_cell_request_single_call_only(
        &running.host,
        &thread_id,
        &step0_req_id,
        "appearance.theme_set",
        0,
    );

    let bad_resolve = running
        .host
        .command(resolve(
            &thread_id,
            &step0_req_id,
            RequestOutcome::AcceptForSession,
            "res-step0-bad",
            "res-step0-bad-1",
        ))
        .await
        .expect_err("AcceptForSession must be rejected on code_cell_approval card");
    assert_eq!(
        bad_resolve.reason, "invalid_request",
        "expected invalid_request, got {bad_resolve:?}"
    );

    running
        .host
        .command(resolve(
            &thread_id,
            &step0_req_id,
            RequestOutcome::Accept,
            "res-step0-ok",
            "res-step0-ok-1",
        ))
        .await
        .expect("accept step 0");

    let step1_resp = mcp
        .envelope(
            4,
            "goat_run",
            json!({ "code": script, "lineageId": lineage_id }),
        )
        .await;
    assert_eq!(
        step1_resp["status"], "needs_human",
        "step 1 provider.set_enabled must ask freshly: {step1_resp}"
    );
    let step1_req_id = step1_resp["handoff"]["handoffId"]
        .as_str()
        .expect("step1 handoffId")
        .to_owned();
    assert_ne!(step1_req_id, step0_req_id);
    assert_eq!(
        step1_resp["cellAbort"]["blockedCall"]["path"],
        "provider.set_enabled"
    );
    assert_code_cell_request_single_call_only(
        &running.host,
        &thread_id,
        &step1_req_id,
        "provider.set_enabled",
        1,
    );

    running
        .host
        .command(resolve(
            &thread_id,
            &step1_req_id,
            RequestOutcome::Accept,
            "res-step1-ok",
            "res-step1-ok-1",
        ))
        .await
        .expect("accept step 1");

    let step2_resp = mcp
        .envelope(
            5,
            "goat_run",
            json!({ "code": script, "lineageId": lineage_id }),
        )
        .await;
    assert_eq!(
        step2_resp["status"], "needs_human",
        "step 2 machine.drain must ask freshly: {step2_resp}"
    );
    let step2_req_id = step2_resp["handoff"]["handoffId"]
        .as_str()
        .expect("step2 handoffId")
        .to_owned();
    assert_ne!(step2_req_id, step0_req_id);
    assert_ne!(step2_req_id, step1_req_id);
    assert_eq!(
        step2_resp["cellAbort"]["blockedCall"]["path"],
        "machine.drain"
    );
    assert_code_cell_request_single_call_only(
        &running.host,
        &thread_id,
        &step2_req_id,
        "machine.drain",
        2,
    );

    let thread2_id = running
        .host
        .command(codex_thread(
            "r-s302-2",
            "start-s302-2",
            "S3-02 Fresh Isolation",
            "Test fresh isolation",
            RuntimeMode::Auto,
            None,
        ))
        .await
        .expect("start thread 2")
        .thread_id
        .expect("thread2_id");
    let token2 = wait_for_mcp_token(&engine, &thread2_id).await;
    expose_goat_run(&engine, &thread2_id).await;

    let mcp2 = CodeMcp::new(&client, &running.ready.mcp_url, &token2);
    let single_script = r#"return await goat.call("appearance.theme_set", { clear: true });"#;
    let ask_t2 = mcp2
        .envelope(10, "goat_run", json!({ "code": single_script }))
        .await;
    assert_eq!(ask_t2["status"], "needs_human", "{ask_t2}");
    let t2_req_id = ask_t2["handoff"]["handoffId"]
        .as_str()
        .expect("t2 handoffId")
        .to_owned();
    let t2_lineage = ask_t2["cellAbort"]["lineageId"]
        .as_str()
        .expect("t2 lineage")
        .to_owned();

    running
        .host
        .command(resolve(
            &thread2_id,
            &t2_req_id,
            RequestOutcome::Accept,
            "res-t2-ok",
            "res-t2-ok-1",
        ))
        .await
        .expect("accept t2 step 0");

    let done_t2 = mcp2
        .envelope(
            11,
            "goat_run",
            json!({ "code": single_script, "lineageId": t2_lineage }),
        )
        .await;
    assert_eq!(done_t2["status"], "ok", "{done_t2}");

    let outer_after_cell = mcp2
        .envelope(
            12,
            "goat_call",
            json!({
                "path": "provider.set_enabled",
                "args": {
                    "instanceId": "codex",
                    "enabled": true,
                    "clientRequestId": "outer-after-cell-1"
                }
            }),
        )
        .await;
    assert_eq!(
        outer_after_cell["status"], "needs_human",
        "code cell approval must NOT authorize outer goat_call in same run: {outer_after_cell}"
    );

    running.shutdown().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn s3_02_code_cell_schedule_write_is_strictly_single_call_scoped_and_ignores_session_grant() {
    let _helper = goat2_host::screen::test_support::ensure_helper();
    let dir = private_tempdir();
    let engine = active_engine();
    let running = start_test_host(dir.path(), engine.clone()).await;

    let _providers = wait_for_providers(&running.host).await;

    let thread_id = running
        .host
        .command(codex_thread(
            "r-s302-sched",
            "start-s302-sched",
            "S3-02 Schedule Single Call",
            "Test S3-02 schedule gate",
            RuntimeMode::ApprovalRequired,
            None,
        ))
        .await
        .expect("start schedule thread")
        .thread_id
        .expect("thread_id");

    let mcp_token = wait_for_mcp_token(&engine, &thread_id).await;
    expose_goat_run(&engine, &thread_id).await;

    let client = reqwest::Client::new();
    let mcp = CodeMcp::new(&client, &running.ready.mcp_url, &mcp_token);

    let outer_args = json!({
        "title": "Outer task",
        "prompt": "Check status",
        "schedule": { "type": "interval", "everyMs": 300_000 },
        "clientRequestId": "outer-sched-1"
    });
    let outer_ask = mcp
        .envelope(
            1,
            "goat_call",
            json!({ "path": "schedule.create", "args": outer_args }),
        )
        .await;
    assert_eq!(outer_ask["status"], "needs_human", "{outer_ask}");
    let outer_req_id = outer_ask["handoff"]["handoffId"]
        .as_str()
        .expect("outer sched handoffId")
        .to_owned();

    running
        .host
        .command(resolve(
            &thread_id,
            &outer_req_id,
            RequestOutcome::AcceptForSession,
            "res-outer-sched",
            "res-outer-sched-1",
        ))
        .await
        .expect("resolve outer schedule.create with AcceptForSession");

    let outer_ok = mcp
        .envelope(
            2,
            "goat_call",
            json!({ "path": "schedule.create", "args": outer_args }),
        )
        .await;
    assert_eq!(outer_ok["status"], "ok", "{outer_ok}");

    let script = r#"
const first = await goat.call("schedule.create", {
  title: "Cell task 1",
  prompt: "Run cell check 1",
  schedule: { type: "interval", everyMs: 300000 }
});
const second = await goat.call("schedule.create", {
  title: "Cell task 2",
  prompt: "Run cell check 2",
  schedule: { type: "interval", everyMs: 300000 }
});
return { first: first.scheduledTaskId, second: second.scheduledTaskId };
"#;
    let step0 = mcp.envelope(3, "goat_run", json!({ "code": script })).await;
    assert_eq!(
        step0["status"], "needs_human",
        "code cell schedule.create must ignore prior AcceptForSession: {step0}"
    );
    let step0_req_id = step0["handoff"]["handoffId"]
        .as_str()
        .expect("step0 sched handoffId")
        .to_owned();
    let lineage_id = step0["cellAbort"]["lineageId"]
        .as_str()
        .expect("sched lineageId")
        .to_owned();
    assert_code_cell_request_single_call_only(
        &running.host,
        &thread_id,
        &step0_req_id,
        "schedule.create",
        0,
    );

    let bad_sched_res = running
        .host
        .command(resolve(
            &thread_id,
            &step0_req_id,
            RequestOutcome::AcceptForSession,
            "res-sched-bad",
            "res-sched-bad-1",
        ))
        .await
        .expect_err("AcceptForSession must be rejected on code-cell schedule card");
    assert_eq!(bad_sched_res.reason, "invalid_request");

    running
        .host
        .command(resolve(
            &thread_id,
            &step0_req_id,
            RequestOutcome::Accept,
            "res-sched-step0",
            "res-sched-step0-1",
        ))
        .await
        .expect("accept step 0 schedule.create");

    let step1 = mcp
        .envelope(
            4,
            "goat_run",
            json!({ "code": script, "lineageId": lineage_id }),
        )
        .await;
    assert_eq!(
        step1["status"], "needs_human",
        "step 1 schedule.create must require its own approval: {step1}"
    );
    let step1_req_id = step1["handoff"]["handoffId"]
        .as_str()
        .expect("step1 sched handoffId")
        .to_owned();
    assert_ne!(step1_req_id, step0_req_id);
    assert_code_cell_request_single_call_only(
        &running.host,
        &thread_id,
        &step1_req_id,
        "schedule.create",
        1,
    );

    running
        .host
        .command(resolve(
            &thread_id,
            &step1_req_id,
            RequestOutcome::Accept,
            "res-sched-step1",
            "res-sched-step1-1",
        ))
        .await
        .expect("accept step 1 schedule.create");

    let done = mcp
        .envelope(
            5,
            "goat_run",
            json!({ "code": script, "lineageId": lineage_id }),
        )
        .await;
    assert_eq!(done["status"], "ok", "{done}");
    assert!(done["value"]["value"]["first"].is_string(), "{done}");
    assert!(done["value"]["value"]["second"].is_string(), "{done}");

    running.shutdown().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn s3_01_production_host_refuses_plan_and_runs_default() {
    // Owner 2026-12-05: Plan mode is off in the production server. A client or agent asking for Plan is refused;
    // the explicit default every current client sends is accepted. Plan's read-only enforcement stays covered with
    // the host switch on (goat2-host-core extra_dispatch/control tests).
    let _helper = goat2_host::screen::test_support::ensure_helper();
    let dir = private_tempdir();
    let engine = plan_capable_engine();
    let running = start_test_host(dir.path(), engine.clone()).await;

    let _providers = wait_for_providers(&running.host).await;

    let start = |mode: goat2_contracts::ProviderInteractionMode, key: &str| {
        codex_thread(
            &format!("r-{key}"),
            &format!("start-{key}"),
            "S3-01 Plan off",
            "Inspect",
            RuntimeMode::FullAccess,
            Some(mode),
        )
    };
    let refused = running
        .host
        .command(start(
            goat2_contracts::ProviderInteractionMode::Plan,
            "plan",
        ))
        .await
        .expect_err("Plan start is refused while Plan mode is off");
    assert_eq!(refused.reason, "not_allowed");
    let thread_id = running
        .host
        .command(start(
            goat2_contracts::ProviderInteractionMode::Default,
            "default",
        ))
        .await
        .expect("explicit default start is accepted")
        .thread_id
        .expect("thread_id");
    assert!(!running.host.is_thread_in_plan_mode(&thread_id));

    running.shutdown().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn legacy_launch_args_plan_runs_as_default_while_plan_mode_is_off() {
    // Owner 2026-12-05: a thread that was in Plan (here through the legacy `--permission-mode plan` launch argument)
    // loads and runs as default once Plan mode is off: a code cell write that Plan refused now lands.
    use goat2_host::api::McpHost;

    let _helper = goat2_host::screen::test_support::ensure_helper();
    let dir = private_tempdir();
    let thread_id = ThreadId::new("legacy-runtime");
    let thread_dir = dir.path().join("threads").join(thread_id.as_str());
    std::fs::create_dir_all(&thread_dir).unwrap();
    let log = include_str!("fixtures/legacy_plan_runtime.jsonl").replace(
        "\"runtimeMode\":\"plan\"",
        "\"runtimeMode\":\"full-access\"",
    );
    std::fs::write(thread_dir.join("goat.jsonl"), log).unwrap();
    std::fs::write(
        dir.path().join("provider-instances.json"),
        r#"[{"instanceId":"codex","driver":"codex","enabled":true,"config":{"launchArgs":"--permission-mode plan"}}]"#,
    )
    .unwrap();

    let engine = plan_capable_engine();
    let running = start_test_host(dir.path(), engine.clone()).await;
    assert!(!running.host.is_thread_in_plan_mode(&thread_id));
    running
        .host
        .command(
            serde_json::from_value(json!({
                "type": "send_input", "reqId": "legacy-send",
                "clientRequestId": "legacy-send", "threadId": thread_id,
                "text": "inspect", "mode": "followup"
            }))
            .unwrap(),
        )
        .await
        .unwrap();
    let token = wait_for_mcp_token(&engine, &thread_id).await;
    let grant = McpHost::grant(running.host.mcp(), &token).expect("active MCP grant");
    let caller = McpHost::caller(running.host.mcp(), &grant)
        .await
        .expect("active MCP caller");
    assert!(
        !McpHost::is_plan_mode(running.host.mcp(), &caller).await,
        "legacy launch arguments no longer put a thread in Plan while Plan mode is off"
    );
    expose_goat_run(&engine, &thread_id).await;

    let client = reqwest::Client::new();
    let mcp = CodeMcp::new(&client, &running.ready.mcp_url, &token);
    let cell = mcp.envelope(1, "goat_run", json!({
        "code": "try { await goat.call('memory.remember', {scope:'user', text:'allowed', clientRequestId:'legacy-default-write'}); return {ok:true}; } catch (e) { return {ok:false, reason:e.reason}; }"
    })).await;
    assert_eq!(cell["status"], "ok", "{cell}");
    assert_eq!(cell["value"]["status"], "completed", "{cell}");
    assert_eq!(cell["value"]["value"]["ok"], true, "{cell}");
    running.shutdown().await;
}

/// Code in a cell gets the same refusal as a direct call, with and without another machine.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_code_cell_never_changes_the_vault_fence() {
    let _helper = goat2_host::screen::test_support::ensure_helper();
    let dir = private_tempdir();
    let engine = active_engine();
    let running = start_test_host(dir.path(), engine.clone()).await;
    let (_thread_id, token) = start_regression_thread(&running, &engine, "start-fence").await;
    let client = reqwest::Client::new();
    let mcp = CodeMcp::new(&client, &running.ready.mcp_url, &token);
    let cell = mcp.envelope(1, "goat_run", json!({
        "code": r#"
const reasons = [];
for (const host of [undefined, "device-b"]) {
  try {
    await goat.call("environment.settings_update", { ...(host ? { host } : {}), patch: { vaultFenceEnabled: true } });
    reasons.push("changed");
  } catch (e) { reasons.push(e.reason); }
}
return reasons;
"#
    })).await;
    assert_eq!(cell["value"]["status"], "completed", "{cell}");
    assert_eq!(
        cell["value"]["value"],
        json!(["setting_not_allowed", "setting_not_allowed"]),
        "{cell}"
    );
    assert!(!running.host.settings_store().get().vault_fence_enabled);
    running.shutdown().await;
}
