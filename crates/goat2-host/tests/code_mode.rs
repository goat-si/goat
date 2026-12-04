//! End-to-end integration tests for Universal Code Mode (`goat_run` / `code.run`),
//! ephemeral redacted script endpoint + `ResolveRequest` purge, 1-call-only approval cards,
//! `provider.update` MCP tool, and `goat2 provider update` CLI (`D-2026-12-01-R`).

// Links goat2-host-testkit: its pre-main constructor runs every git of this binary with the test config.
use goat2_host_testkit as _;

use std::path::Path;
use std::sync::Arc;
use std::time::{Duration, Instant};

use goat2_contracts::{
    ApprovalDecision, ClientFrame, LogEvent, ModelSelection, RequestOutcome, RuntimeMode,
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

async fn mcp_post(client: &reqwest::Client, url: &str, token: &str, body: Value) -> Value {
    let resp = client
        .post(url)
        .header("Authorization", format!("Bearer {token}"))
        .header("Accept", "application/json, text/event-stream")
        .json(&body)
        .send()
        .await
        .expect("POST /mcp");
    assert_eq!(resp.status(), reqwest::StatusCode::OK);
    resp.json::<Value>().await.expect("parse MCP JSON")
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

    let engine = FakeEngine::new(FakeScript {
        auto_finish: false,
        ..FakeScript::default()
    });
    let running = start_test_host(dir.path(), engine.clone()).await;

    // Wait for providers snapshot to populate.
    let mut prov_rx = running.host.watch_providers();
    tokio::time::timeout(Duration::from_secs(10), prov_rx.wait_for(Option::is_some))
        .await
        .expect("providers snapshot timeout")
        .expect("providers watch");

    // Start a person thread on `codex` with RuntimeMode::Auto (non-full-access) so
    // `provider.update` opens an inline approval card.
    let thread_id = running
        .host
        .command(ClientFrame::StartThread {
            context_records: None,
            interaction_mode: None,
            attachments: None,
            machine: None,
            req_id: "r1".into(),
            client_request_id: "start-cm-e2e".into(),
            kind: ThreadKind::User,
            title: Some("Code Mode E2E".into()),
            bot_id: None,
            parent: None,
            side_chat_of: None,
            model_selection: Some(ModelSelection {
                instance_id: "codex".into(),
                model: "gpt-6.1-terra".into(),
                options: None,
            }),
            runtime_mode: Some(RuntimeMode::Auto),
            cwd: Some("/tmp".into()),
            text: Some("Run code mode".into()),
            mode: None,
            workspace_strategy: None,
            project_id: None,
        })
        .await
        .expect("start thread")
        .thread_id
        .expect("thread_id");

    // Wait for the fake engine to receive the thread's MCP bearer token.
    let deadline = Instant::now() + Duration::from_secs(10);
    let mcp_token = loop {
        let calls = engine.calls();
        let started_turn = calls
            .iter()
            .any(|c| matches!(c, FakeCall::Turn { thread_id: tid, .. } if tid == &thread_id));
        if started_turn
            && let Some(tok) = calls.into_iter().rev().find_map(|c| match c {
                FakeCall::Start {
                    thread_id: tid,
                    mcp_token,
                    ..
                } if tid == thread_id => Some(mcp_token),
                _ => None,
            })
        {
            break tok;
        }
        assert!(
            Instant::now() < deadline,
            "engine never received mcp_token + active turn"
        );
        tokio::time::sleep(Duration::from_millis(15)).await;
    };

    // Emit Layer 1 `NativeCodeModeDetected { has_native_code_mode: false }` from the engine so
    // `actor.rs` wires it into `CodeModeProbeStore` and exposes `goat_run` on this session!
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

    let client = reqwest::Client::new();
    let mcp_url = &running.ready.mcp_url;

    // 1. Wait briefly for actor to ingest the Layer 1 probe event, then verify `tools/list`
    //    exposes `goat_run`.
    tokio::time::sleep(Duration::from_millis(50)).await;
    let listed = mcp_post(
        &client,
        mcp_url,
        &mcp_token,
        json!({ "jsonrpc": "2.0", "id": 1, "method": "tools/list" }),
    )
    .await;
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

    // 2. Run a `goat_run` cell with a secret canary on line 1, read step 0, and write step 1
    //    (`provider.update`) which triggers `control::gate` `NeedsHuman`.
    let secret_canary = "sk-canary9876543210abcdef9876543210";
    let script = format!(
        "// token: {secret_canary}\n\
const p = await goat.call(\"provider.list\", {{}});\n\
const u = await goat.call(\"provider.update\", {{ instanceId: \"codex\", codeMode: \"off\" }});\n\
return {{ providers: p.providers.length, updated: u }};"
    );

    let first_resp = mcp_post(
        &client,
        mcp_url,
        &mcp_token,
        json!({
            "jsonrpc": "2.0",
            "id": 2,
            "method": "tools/call",
            "params": {
                "name": "goat_run",
                "arguments": {
                    "code": script
                }
            }
        }),
    )
    .await;
    let first_text = first_resp["result"]["content"][0]["text"]
        .as_str()
        .expect("MCP content text");
    let first_body: Value = serde_json::from_str(first_text).expect("parse surface envelope");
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

    // 3. Inspect `goat.jsonl` lines for this thread:
    //    - `RequestOpened` carries `code_cell_approval` with `script_blob_id`
    //    - Approval options are strictly 1-call only (`Accept` / `Decline`, NO `AcceptForSession`)
    //    - Neither the raw script nor `secret_canary` appears anywhere in `goat.jsonl`!
    //    - `TurnItemBody::ScreenCell` stays strictly source-free!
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

    // Check 1-call-only options (NO AcceptForSession).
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

    // 4. Ephemeral script HTTP endpoint requires auth, serves redacted line-preserving script,
    //    and purges immediately to 404 on ResolveRequest!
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

    // Resolve approval (`Accept`) -> ephemeral script blob is purged immediately!
    running
        .host
        .command(ClientFrame::ResolveRequest {
            machine: None,
            req_id: "resolve-1".into(),
            client_request_id: "resolve-cm-1".into(),
            thread_id: thread_id.clone(),
            request_id: goat2_contracts::RequestId::new(request_id),
            outcome: RequestOutcome::Accept,
            option_id: None,
            text: None,
            answers: None,
        })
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

    // 5. Resume `goat_run` with the exact same `lineageId` -> step 0 replays from journal,
    //    step 1 (`provider.update`) executes cleanly and sets claude's `codeMode` to `"off"`.
    let resume_resp = mcp_post(
        &client,
        mcp_url,
        &mcp_token,
        json!({
            "jsonrpc": "2.0",
            "id": 3,
            "method": "tools/call",
            "params": {
                "name": "goat_run",
                "arguments": {
                    "code": script,
                    "lineageId": lineage_id
                }
            }
        }),
    )
    .await;
    let resume_text = resume_resp["result"]["content"][0]["text"]
        .as_str()
        .expect("resume content text");
    let resume_body: Value = serde_json::from_str(resume_text).expect("parse resume body");
    assert_eq!(resume_body["status"], "ok", "{resume_body}");
    assert_eq!(resume_body["value"]["status"], "completed", "{resume_body}");
    assert_eq!(
        resume_body["value"]["value"]["updated"]["codeMode"], "off",
        "{resume_body}"
    );

    // Verify ServerProviderEntry reflects `codeMode: "off"` for codex.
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

    // 6. Test `goat2 provider update` CLI end-to-end against the running host!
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

/// Helper: start a person thread on `codex` (`RuntimeMode::Auto`), emit Layer 1
/// `NativeCodeModeDetected { has_native_code_mode: false }`, and return `(thread_id, mcp_token)`.
async fn start_code_mode_thread(
    running: &goat2_host::server::Running,
    engine: &FakeEngine,
    client_req_id: &str,
) -> (goat2_contracts::ThreadId, String) {
    let mut prov_rx = running.host.watch_providers();
    tokio::time::timeout(Duration::from_secs(10), prov_rx.wait_for(Option::is_some))
        .await
        .expect("providers snapshot timeout")
        .expect("providers watch");

    let thread_id = running
        .host
        .command(ClientFrame::StartThread {
            context_records: None,
            interaction_mode: None,
            attachments: None,
            machine: None,
            req_id: "r1".into(),
            client_request_id: client_req_id.into(),
            kind: ThreadKind::User,
            title: Some("Code Mode Regression".into()),
            bot_id: None,
            parent: None,
            side_chat_of: None,
            model_selection: Some(ModelSelection {
                instance_id: "codex".into(),
                model: "gpt-6.1-terra".into(),
                options: None,
            }),
            runtime_mode: Some(RuntimeMode::Auto),
            cwd: Some("/tmp".into()),
            text: Some("Run code mode".into()),
            mode: None,
            workspace_strategy: None,
            project_id: None,
        })
        .await
        .expect("start thread")
        .thread_id
        .expect("thread_id");

    let deadline = Instant::now() + Duration::from_secs(10);
    let mcp_token = loop {
        let calls = engine.calls();
        let started_turn = calls
            .iter()
            .any(|c| matches!(c, FakeCall::Turn { thread_id: tid, .. } if tid == &thread_id));
        if started_turn
            && let Some(tok) = calls.into_iter().rev().find_map(|c| match c {
                FakeCall::Start {
                    thread_id: tid,
                    mcp_token,
                    ..
                } if tid == thread_id => Some(mcp_token),
                _ => None,
            })
        {
            break tok;
        }
        assert!(
            Instant::now() < deadline,
            "engine never received mcp_token + active turn"
        );
        tokio::time::sleep(Duration::from_millis(15)).await;
    };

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
    tokio::time::sleep(Duration::from_millis(50)).await;
    (thread_id, mcp_token)
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn p1_1_approval_in_code_cell_is_strictly_single_call_scoped() {
    let _helper = goat2_host::screen::test_support::ensure_helper();
    let dir = private_tempdir();
    let engine = FakeEngine::new(FakeScript {
        auto_finish: false,
        ..FakeScript::default()
    });
    let running = start_test_host(dir.path(), engine.clone()).await;
    let (thread_id, mcp_token) = start_code_mode_thread(&running, &engine, "start-p1-1").await;

    let client = reqwest::Client::new();
    let mcp_url = &running.ready.mcp_url;

    // Script performs TWO `settings.write`-category writes in the SAME run:
    // - step 0: `provider.update` with `{ instanceId: "codex", enabled: true }`
    // - step 1: `environment.settings_update` with `{ memoryEnabled: true }`
    // Approving step 0 MUST ONLY authorize step 0 (`provider.update` with those exact args) —
    // step 1 MUST open a fresh approval request (`NeedsHuman`) with a distinct handoffId!
    let script = r#"
const a = await goat.call("provider.update", { instanceId: "codex", enabled: true });
const b = await goat.call("environment.settings_update", { patch: { autoResumeLimitedThreads: true } });
return { a, b };
"#;

    let call1 = mcp_post(
        &client,
        mcp_url,
        &mcp_token,
        json!({
            "jsonrpc": "2.0",
            "id": 1,
            "method": "tools/call",
            "params": { "name": "goat_run", "arguments": { "code": script } }
        }),
    )
    .await;
    let body1: Value =
        serde_json::from_str(call1["result"]["content"][0]["text"].as_str().unwrap()).unwrap();
    assert_eq!(body1["status"], "needs_human", "{body1}");
    let req_step0 = body1["handoff"]["handoffId"].as_str().unwrap().to_owned();
    let lineage_id = body1["cellAbort"]["lineageId"].as_str().unwrap().to_owned();
    assert_eq!(body1["cellAbort"]["blockedCall"]["stepIndex"], 0);
    assert_eq!(body1["cellAbort"]["blockedCall"]["path"], "provider.update");

    // Approve step 0 (`Accept`).
    running
        .host
        .command(ClientFrame::ResolveRequest {
            machine: None,
            req_id: "res-1".into(),
            client_request_id: "resolve-p1-1-step0".into(),
            thread_id: thread_id.clone(),
            request_id: goat2_contracts::RequestId::new(req_step0.clone()),
            outcome: RequestOutcome::Accept,
            option_id: None,
            text: None,
            answers: None,
        })
        .await
        .expect("approve step 0");

    // Resume with the same lineageId in the SAME run: step 0 MUST succeed, and step 1
    // (`environment.settings_update`) MUST NOT inherit `settings.write` approval — it MUST return
    // a fresh `NeedsHuman` with a DIFFERENT handoffId!
    let call2 = mcp_post(
        &client,
        mcp_url,
        &mcp_token,
        json!({
            "jsonrpc": "2.0",
            "id": 2,
            "method": "tools/call",
            "params": {
                "name": "goat_run",
                "arguments": { "code": script, "lineageId": lineage_id }
            }
        }),
    )
    .await;
    let body2: Value =
        serde_json::from_str(call2["result"]["content"][0]["text"].as_str().unwrap()).unwrap();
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

    // Also verify a fresh cell calling `provider.update` with DIFFERENT args in the SAME run
    // STILL requires a fresh approval!
    let diff_args_call = mcp_post(
        &client,
        mcp_url,
        &mcp_token,
        json!({
            "jsonrpc": "2.0",
            "id": 3,
            "method": "tools/call",
            "params": {
                "name": "goat_run",
                "arguments": {
                    "code": "return await goat.call(\"provider.update\", { instanceId: \"codex\", enabled: false });"
                }
            }
        }),
    )
    .await;
    let diff_body: Value = serde_json::from_str(
        diff_args_call["result"]["content"][0]["text"]
            .as_str()
            .unwrap(),
    )
    .unwrap();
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
    let engine = FakeEngine::new(FakeScript {
        auto_finish: false,
        ..FakeScript::default()
    });
    let running = start_test_host(dir.path(), engine.clone()).await;
    let (thread_id, mcp_token) = start_code_mode_thread(&running, &engine, "start-p1-2").await;

    let client = reqwest::Client::new();
    let mcp_url = &running.ready.mcp_url;

    // 1. Inside a code cell, run a parallel read containing `terminal.list` (which requires
    //    `Grant::TerminalRead` in `grants.rs`) alongside `provider.list`.
    let read_script = r#"
const [p, t] = await goat.parallel([
  { path: "provider.list", args: {} },
  { path: "terminal.list", args: {} }
]);
return { p, t };
"#;
    let cell_resp = mcp_post(
        &client,
        mcp_url,
        &mcp_token,
        json!({
            "jsonrpc": "2.0",
            "id": 1,
            "method": "tools/call",
            "params": { "name": "goat_run", "arguments": { "code": read_script } }
        }),
    )
    .await;
    let cell_body: Value =
        serde_json::from_str(cell_resp["result"]["content"][0]["text"].as_str().unwrap()).unwrap();
    assert_eq!(cell_body["status"], "needs_human", "{cell_body}");
    let term_req_id = cell_body["handoff"]["handoffId"]
        .as_str()
        .unwrap()
        .to_owned();
    let lineage_id = cell_body["cellAbort"]["lineageId"]
        .as_str()
        .unwrap()
        .to_owned();

    // Verify the `RequestOpened` for the parallel read `terminal.list`:
    // - carries its OWN `code_cell_approval` metadata (`blocked_path == "terminal.list"`,
    //   `blocked_args_summary == Some("{}")`, `script_blob_id.is_some()`), AND
    // - strips `AcceptForSession` (`Accept` / `Decline` only)!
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

    // Verify P2 #6 (CORS Origin validation on script endpoint): untrusted Origin is rejected /
    // NOT echoed as `Access-Control-Allow-Origin`!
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

    // 2. Now issue an outer `goat_call` (`provider.update`) on the SAME thread concurrently with
    //    a running code cell: the outer call MUST get NO `code_cell_approval` metadata and MUST
    //    still offer `AcceptForSession`!
    let outer_future = mcp_post(
        &client,
        mcp_url,
        &mcp_token,
        json!({
            "jsonrpc": "2.0",
            "id": 2,
            "method": "tools/call",
            "params": {
                "name": "goat_call",
                "arguments": {
                    "path": "provider.update",
                    "args": {
                        "instanceId": "codex",
                        "enabled": true,
                        "clientRequestId": "outer-p1-2-1"
                    }
                }
            }
        }),
    );
    let cell_concurrent = mcp_post(
        &client,
        mcp_url,
        &mcp_token,
        json!({
            "jsonrpc": "2.0",
            "id": 3,
            "method": "tools/call",
            "params": {
                "name": "goat_run",
                "arguments": {
                    "code": "return await goat.call(\"provider.list\", {});"
                }
            }
        }),
    );
    let (outer_resp, concurrent_cell_resp) = tokio::join!(outer_future, cell_concurrent);
    let concurrent_body: Value = serde_json::from_str(
        concurrent_cell_resp["result"]["content"][0]["text"]
            .as_str()
            .unwrap(),
    )
    .unwrap();
    assert_eq!(concurrent_body["status"], "ok", "{concurrent_body}");

    let outer_body: Value =
        serde_json::from_str(outer_resp["result"]["content"][0]["text"].as_str().unwrap()).unwrap();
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

    // 3. Verify terminal grant inside code cell is strictly 1-call scoped too: approve `term_req_id`
    //    -> resume cell -> a SECOND `terminal.list` call in a new cell in the same run MUST ask again!
    running
        .host
        .command(ClientFrame::ResolveRequest {
            machine: None,
            req_id: "res-term".into(),
            client_request_id: "resolve-p1-2-term".into(),
            thread_id: thread_id.clone(),
            request_id: goat2_contracts::RequestId::new(term_req_id.clone()),
            outcome: RequestOutcome::Accept,
            option_id: None,
            text: None,
            answers: None,
        })
        .await
        .expect("approve terminal.list step");

    let second_term_cell = mcp_post(
        &client,
        mcp_url,
        &mcp_token,
        json!({
            "jsonrpc": "2.0",
            "id": 4,
            "method": "tools/call",
            "params": {
                "name": "goat_run",
                "arguments": { "code": "return await goat.call(\"terminal.list\", {});" }
            }
        }),
    )
    .await;
    let second_term_body: Value = serde_json::from_str(
        second_term_cell["result"]["content"][0]["text"]
            .as_str()
            .unwrap(),
    )
    .unwrap();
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
    let engine = FakeEngine::new(FakeScript {
        auto_finish: false,
        ..FakeScript::default()
    });
    let (store, _report) =
        goat2_host::store::LaneAStore::open(dir.path()).expect("open LaneAStore");
    let store = Arc::new(store);
    let opts = goat2_host::core::HostOptions::new(
        dir.path().to_path_buf(),
        1,
        TEST_UI_TOKEN.to_owned(),
        "/tmp".to_owned(),
    );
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

    // Bind an ephemeral MCP HTTP server for this host.
    let app = goat2_host::mcp::router_with_challenge_store(
        Arc::new(host.clone()),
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

    // 1. Providers snapshot for `claudeAgent` (`codeMode: Auto`) MUST surface
    //    `Auto (currently Off: appcontainer_verify_failed)`!
    let mut prov_rx = host.watch_providers();
    tokio::time::timeout(Duration::from_secs(10), prov_rx.wait_for(Option::is_some))
        .await
        .expect("providers snapshot timeout")
        .expect("providers watch");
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

    // 2. Start a `claudeAgent` thread and obtain its MCP token.
    let thread_id = host
        .command(ClientFrame::StartThread {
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

    let deadline = Instant::now() + Duration::from_secs(10);
    let mcp_token = loop {
        let calls = engine.calls();
        let started_turn = calls
            .iter()
            .any(|c| matches!(c, FakeCall::Turn { thread_id: tid, .. } if tid == &thread_id));
        if started_turn
            && let Some(tok) = calls.into_iter().rev().find_map(|c| match c {
                FakeCall::Start {
                    thread_id: tid,
                    mcp_token,
                    ..
                } if tid == thread_id => Some(mcp_token),
                _ => None,
            })
        {
            break tok;
        }
        assert!(
            Instant::now() < deadline,
            "engine never received mcp_token + active turn"
        );
        tokio::time::sleep(Duration::from_millis(15)).await;
    };

    let client = reqwest::Client::new();

    // 3. `tools/list` MUST hide `goat_run` when sandbox probe failed!
    let listed = mcp_post(
        &client,
        &mcp_url,
        &mcp_token,
        json!({ "jsonrpc": "2.0", "id": 1, "method": "tools/list" }),
    )
    .await;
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

    // 4. Direct `tools/call` to `goat_run` MUST be refused with `code_mode_unavailable`!
    let call_resp = mcp_post(
        &client,
        &mcp_url,
        &mcp_token,
        json!({
            "jsonrpc": "2.0",
            "id": 2,
            "method": "tools/call",
            "params": {
                "name": "goat_run",
                "arguments": { "code": "return 1 + 1;" }
            }
        }),
    )
    .await;
    let call_body: Value =
        serde_json::from_str(call_resp["result"]["content"][0]["text"].as_str().unwrap()).unwrap();
    assert_eq!(call_body["status"], "error", "{call_body}");
    assert_eq!(
        call_body["error"]["reason"], "code_mode_unavailable",
        "{call_body}"
    );

    server_handle.abort();
    host.shutdown().await;
}

async fn wait_for_mcp_token(engine: &FakeEngine, thread_id: &goat2_contracts::ThreadId) -> String {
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
        assert!(
            Instant::now() < deadline,
            "engine never received mcp_token + active turn for {thread_id}"
        );
        tokio::time::sleep(Duration::from_millis(15)).await;
    }
}

async fn mcp_tool_call_envelope(
    client: &reqwest::Client,
    mcp_url: &str,
    token: &str,
    id: u64,
    tool_name: &str,
    arguments: Value,
) -> Value {
    let resp = mcp_post(
        client,
        mcp_url,
        token,
        json!({
            "jsonrpc": "2.0",
            "id": id,
            "method": "tools/call",
            "params": {
                "name": tool_name,
                "arguments": arguments
            }
        }),
    )
    .await;
    let text = resp["result"]["content"][0]["text"]
        .as_str()
        .expect("MCP content text");
    serde_json::from_str(text).expect("parse surface envelope")
}

fn assert_code_cell_request_single_call_only(
    host: &goat2_host::core::Host,
    thread_id: &goat2_contracts::ThreadId,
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
    let engine = FakeEngine::new(FakeScript {
        auto_finish: false,
        ..FakeScript::default()
    });
    let running = start_test_host(dir.path(), engine.clone()).await;

    let mut prov_rx = running.host.watch_providers();
    tokio::time::timeout(Duration::from_secs(10), prov_rx.wait_for(Option::is_some))
        .await
        .expect("providers snapshot timeout")
        .expect("providers watch");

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

    // Thread 1: verify prior outer `AcceptForSession` is ignored inside `goat_run`,
    // `AcceptForSession` on a code-cell card is rejected with `InvalidRequest`, and
    // each step (`appearance.theme_set` -> `provider.set_enabled` -> `machine.drain`) gets a
    // distinct single-call approval handoff.
    let thread_id = running
        .host
        .command(ClientFrame::StartThread {
            interaction_mode: None,
            attachments: None,
            context_records: None,
            machine: None,
            req_id: "r-s302-1".into(),
            client_request_id: "start-s302-1".into(),
            kind: ThreadKind::User,
            title: Some("S3-02 Control Single Call".into()),
            bot_id: None,
            parent: None,
            side_chat_of: None,
            model_selection: Some(ModelSelection {
                instance_id: "codex".into(),
                model: "gpt-6.1-terra".into(),
                options: None,
            }),
            runtime_mode: Some(RuntimeMode::Auto),
            cwd: Some("/tmp".into()),
            text: Some("Test S3-02 control gate".into()),
            mode: None,
            workspace_strategy: None,
            project_id: None,
        })
        .await
        .expect("start thread 1")
        .thread_id
        .expect("thread_id");

    let mcp_token = wait_for_mcp_token(&engine, &thread_id).await;
    assert!(engine.emit(
        &thread_id,
        EngineEvent::NativeCodeModeDetected {
            has_native_code_mode: false,
            source: "codex_config_read".into(),
        }
    ));
    tokio::time::sleep(Duration::from_millis(50)).await;

    let client = reqwest::Client::new();
    let mcp_url = &running.ready.mcp_url;

    // 1. Issue an outer `goat_call("environment.settings_update")` and resolve with AcceptForSession.
    let outer_ask = mcp_tool_call_envelope(
        &client,
        mcp_url,
        &mcp_token,
        1,
        "goat_call",
        json!({
            "path": "environment.settings_update",
            "args": {
                "patch": { "snoozeLimitedThreads": true },
                "clientRequestId": "outer-settings-session-1"
            }
        }),
    )
    .await;
    assert_eq!(outer_ask["status"], "needs_human", "{outer_ask}");
    let outer_req_id = outer_ask["handoff"]["handoffId"]
        .as_str()
        .expect("outer handoffId")
        .to_owned();

    running
        .host
        .command(ClientFrame::ResolveRequest {
            machine: None,
            req_id: "res-outer-session".into(),
            client_request_id: "res-outer-session-1".into(),
            thread_id: thread_id.clone(),
            request_id: goat2_contracts::RequestId::new(outer_req_id),
            outcome: RequestOutcome::AcceptForSession,
            option_id: None,
            text: None,
            answers: None,
        })
        .await
        .expect("resolve outer settings.write with AcceptForSession");

    let outer_ok = mcp_tool_call_envelope(
        &client,
        mcp_url,
        &mcp_token,
        2,
        "goat_call",
        json!({
            "path": "environment.settings_update",
            "args": {
                "patch": { "snoozeLimitedThreads": true },
                "clientRequestId": "outer-settings-session-1"
            }
        }),
    )
    .await;
    assert_eq!(outer_ok["status"], "ok", "{outer_ok}");

    // 2. Run `goat_run` with step 0 = appearance.theme_set, step 1 = provider.set_enabled,
    //    step 2 = machine.drain.
    let script = r#"
const a = await goat.call("appearance.theme_set", { clear: true });
const p = await goat.call("provider.set_enabled", { instanceId: "codex", enabled: true });
const m = await goat.call("machine.drain", { nodeId: "local-dev" });
return { a, p, m };
"#;
    let step0_resp = mcp_tool_call_envelope(
        &client,
        mcp_url,
        &mcp_token,
        3,
        "goat_run",
        json!({ "code": script }),
    )
    .await;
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

    // 3. Attempting `ResolveRequest { outcome: AcceptForSession }` on step 0 MUST fail with
    //    `InvalidRequest` so the card stays open!
    let bad_resolve = running
        .host
        .command(ClientFrame::ResolveRequest {
            machine: None,
            req_id: "res-step0-bad".into(),
            client_request_id: "res-step0-bad-1".into(),
            thread_id: thread_id.clone(),
            request_id: goat2_contracts::RequestId::new(step0_req_id.clone()),
            outcome: RequestOutcome::AcceptForSession,
            option_id: None,
            text: None,
            answers: None,
        })
        .await
        .expect_err("AcceptForSession must be rejected on code_cell_approval card");
    assert_eq!(
        bad_resolve.reason, "invalid_request",
        "expected invalid_request, got {bad_resolve:?}"
    );

    // Approve step 0 with `Accept` and resume same `lineageId` -> step 1 (`provider.set_enabled`)
    // MUST return a fresh `NeedsHuman` with a distinct `handoffId`.
    running
        .host
        .command(ClientFrame::ResolveRequest {
            machine: None,
            req_id: "res-step0-ok".into(),
            client_request_id: "res-step0-ok-1".into(),
            thread_id: thread_id.clone(),
            request_id: goat2_contracts::RequestId::new(step0_req_id.clone()),
            outcome: RequestOutcome::Accept,
            option_id: None,
            text: None,
            answers: None,
        })
        .await
        .expect("accept step 0");

    let step1_resp = mcp_tool_call_envelope(
        &client,
        mcp_url,
        &mcp_token,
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

    // Approve step 1 with `Accept` and resume same `lineageId` -> step 2 (`machine.drain`)
    // MUST return a fresh `NeedsHuman` with a distinct `handoffId`.
    running
        .host
        .command(ClientFrame::ResolveRequest {
            machine: None,
            req_id: "res-step1-ok".into(),
            client_request_id: "res-step1-ok-1".into(),
            thread_id: thread_id.clone(),
            request_id: goat2_contracts::RequestId::new(step1_req_id.clone()),
            outcome: RequestOutcome::Accept,
            option_id: None,
            text: None,
            answers: None,
        })
        .await
        .expect("accept step 1");

    let step2_resp = mcp_tool_call_envelope(
        &client,
        mcp_url,
        &mcp_token,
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

    // 4. Fresh thread without prior `AcceptForSession`: approving `appearance.theme_set` inside
    //    `goat_run` MUST NOT authorize an outer `goat_call("provider.set_enabled")` in the same run!
    let thread2_id = running
        .host
        .command(ClientFrame::StartThread {
            interaction_mode: None,
            attachments: None,
            context_records: None,
            machine: None,
            req_id: "r-s302-2".into(),
            client_request_id: "start-s302-2".into(),
            kind: ThreadKind::User,
            title: Some("S3-02 Fresh Isolation".into()),
            bot_id: None,
            parent: None,
            side_chat_of: None,
            model_selection: Some(ModelSelection {
                instance_id: "codex".into(),
                model: "gpt-6.1-terra".into(),
                options: None,
            }),
            runtime_mode: Some(RuntimeMode::Auto),
            cwd: Some("/tmp".into()),
            text: Some("Test fresh isolation".into()),
            mode: None,
            workspace_strategy: None,
            project_id: None,
        })
        .await
        .expect("start thread 2")
        .thread_id
        .expect("thread2_id");
    let token2 = wait_for_mcp_token(&engine, &thread2_id).await;
    assert!(engine.emit(
        &thread2_id,
        EngineEvent::NativeCodeModeDetected {
            has_native_code_mode: false,
            source: "codex_config_read".into(),
        }
    ));
    tokio::time::sleep(Duration::from_millis(50)).await;

    let single_script = r#"return await goat.call("appearance.theme_set", { clear: true });"#;
    let ask_t2 = mcp_tool_call_envelope(
        &client,
        mcp_url,
        &token2,
        10,
        "goat_run",
        json!({ "code": single_script }),
    )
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
        .command(ClientFrame::ResolveRequest {
            machine: None,
            req_id: "res-t2-ok".into(),
            client_request_id: "res-t2-ok-1".into(),
            thread_id: thread2_id.clone(),
            request_id: goat2_contracts::RequestId::new(t2_req_id),
            outcome: RequestOutcome::Accept,
            option_id: None,
            text: None,
            answers: None,
        })
        .await
        .expect("accept t2 step 0");

    let done_t2 = mcp_tool_call_envelope(
        &client,
        mcp_url,
        &token2,
        11,
        "goat_run",
        json!({ "code": single_script, "lineageId": t2_lineage }),
    )
    .await;
    assert_eq!(done_t2["status"], "ok", "{done_t2}");

    // Outer `goat_call("provider.set_enabled")` in the same run MUST still require approval!
    let outer_after_cell = mcp_tool_call_envelope(
        &client,
        mcp_url,
        &token2,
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
    let engine = FakeEngine::new(FakeScript {
        auto_finish: false,
        ..FakeScript::default()
    });
    let running = start_test_host(dir.path(), engine.clone()).await;

    let mut prov_rx = running.host.watch_providers();
    tokio::time::timeout(Duration::from_secs(10), prov_rx.wait_for(Option::is_some))
        .await
        .expect("providers snapshot timeout")
        .expect("providers watch");

    let thread_id = running
        .host
        .command(ClientFrame::StartThread {
            interaction_mode: None,
            attachments: None,
            context_records: None,
            machine: None,
            req_id: "r-s302-sched".into(),
            client_request_id: "start-s302-sched".into(),
            kind: ThreadKind::User,
            title: Some("S3-02 Schedule Single Call".into()),
            bot_id: None,
            parent: None,
            side_chat_of: None,
            model_selection: Some(ModelSelection {
                instance_id: "codex".into(),
                model: "gpt-6.1-terra".into(),
                options: None,
            }),
            runtime_mode: Some(RuntimeMode::ApprovalRequired),
            cwd: Some("/tmp".into()),
            text: Some("Test S3-02 schedule gate".into()),
            mode: None,
            workspace_strategy: None,
            project_id: None,
        })
        .await
        .expect("start schedule thread")
        .thread_id
        .expect("thread_id");

    let mcp_token = wait_for_mcp_token(&engine, &thread_id).await;
    assert!(engine.emit(
        &thread_id,
        EngineEvent::NativeCodeModeDetected {
            has_native_code_mode: false,
            source: "codex_config_read".into(),
        }
    ));
    tokio::time::sleep(Duration::from_millis(50)).await;

    let client = reqwest::Client::new();
    let mcp_url = &running.ready.mcp_url;

    // 1. Resolve an outer `schedule.create` with `AcceptForSession`.
    let outer_args = json!({
        "title": "Outer task",
        "prompt": "Check status",
        "schedule": { "type": "interval", "everyMs": 300_000 },
        "clientRequestId": "outer-sched-1"
    });
    let outer_ask = mcp_tool_call_envelope(
        &client,
        mcp_url,
        &mcp_token,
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
        .command(ClientFrame::ResolveRequest {
            machine: None,
            req_id: "res-outer-sched".into(),
            client_request_id: "res-outer-sched-1".into(),
            thread_id: thread_id.clone(),
            request_id: goat2_contracts::RequestId::new(outer_req_id),
            outcome: RequestOutcome::AcceptForSession,
            option_id: None,
            text: None,
            answers: None,
        })
        .await
        .expect("resolve outer schedule.create with AcceptForSession");

    let outer_ok = mcp_tool_call_envelope(
        &client,
        mcp_url,
        &mcp_token,
        2,
        "goat_call",
        json!({ "path": "schedule.create", "args": outer_args }),
    )
    .await;
    assert_eq!(outer_ok["status"], "ok", "{outer_ok}");

    // 2. Inside `goat_run`, step 0 `schedule.create` MUST still return `NeedsHuman` with
    //    `code_cell_approval.is_some()` and NO `AcceptForSession` option!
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
    let step0 = mcp_tool_call_envelope(
        &client,
        mcp_url,
        &mcp_token,
        3,
        "goat_run",
        json!({ "code": script }),
    )
    .await;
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

    // Reject `AcceptForSession` on code-cell schedule card too.
    let bad_sched_res = running
        .host
        .command(ClientFrame::ResolveRequest {
            machine: None,
            req_id: "res-sched-bad".into(),
            client_request_id: "res-sched-bad-1".into(),
            thread_id: thread_id.clone(),
            request_id: goat2_contracts::RequestId::new(step0_req_id.clone()),
            outcome: RequestOutcome::AcceptForSession,
            option_id: None,
            text: None,
            answers: None,
        })
        .await
        .expect_err("AcceptForSession must be rejected on code-cell schedule card");
    assert_eq!(bad_sched_res.reason, "invalid_request");

    // 3. Approve step 0 (`Accept`), resume same `lineageId` -> step 1 `schedule.create` MUST
    //    return a fresh `NeedsHuman` with a distinct `handoffId`!
    running
        .host
        .command(ClientFrame::ResolveRequest {
            machine: None,
            req_id: "res-sched-step0".into(),
            client_request_id: "res-sched-step0-1".into(),
            thread_id: thread_id.clone(),
            request_id: goat2_contracts::RequestId::new(step0_req_id.clone()),
            outcome: RequestOutcome::Accept,
            option_id: None,
            text: None,
            answers: None,
        })
        .await
        .expect("accept step 0 schedule.create");

    let step1 = mcp_tool_call_envelope(
        &client,
        mcp_url,
        &mcp_token,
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

    // Approve step 1 and verify clean completion.
    running
        .host
        .command(ClientFrame::ResolveRequest {
            machine: None,
            req_id: "res-sched-step1".into(),
            client_request_id: "res-sched-step1-1".into(),
            thread_id: thread_id.clone(),
            request_id: goat2_contracts::RequestId::new(step1_req_id),
            outcome: RequestOutcome::Accept,
            option_id: None,
            text: None,
            answers: None,
        })
        .await
        .expect("accept step 1 schedule.create");

    let done = mcp_tool_call_envelope(
        &client,
        mcp_url,
        &mcp_token,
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
async fn s3_01_host_plan_mode_blocks_writes_via_goat_run_and_goat_call_end_to_end() {
    let _helper = goat2_host::screen::test_support::ensure_helper();
    let dir = private_tempdir();
    let engine = FakeEngine::new(FakeScript {
        auto_finish: false,
        ..FakeScript::default()
    });
    // Plan runs only on a provider that reports it can enforce Plan.
    engine.set_supports_plan_mode(true);
    engine.set_probe(Ok(serde_json::from_value(json!({
        "installed": true, "version": "1.0.0", "status": "ready",
        "auth": {"status": "authenticated", "type": "chatgpt"},
        "models": [], "checkedAt": "2026-11-29T00:00:00Z"
    }))
    .unwrap()));
    let running = start_test_host(dir.path(), engine.clone()).await;

    let mut prov_rx = running.host.watch_providers();
    tokio::time::timeout(Duration::from_secs(10), prov_rx.wait_for(Option::is_some))
        .await
        .expect("providers snapshot timeout")
        .expect("providers watch");

    let enable_theme_frame: ClientFrame = serde_json::from_value(json!({
        "type": "update_settings",
        "reqId": "enable-theme-plan",
        "clientRequestId": "enable-theme-plan-1",
        "enableAgentThemeWrites": true
    }))
    .expect("UpdateSettings frame");
    running
        .host
        .command(enable_theme_frame)
        .await
        .expect("enableAgentThemeWrites");

    // Start the thread in Plan mode (an explicit interactionMode; a new start no longer reads the
    // legacy `interactionMode: "plan"` option as Plan), EVEN WITH `RuntimeMode::FullAccess`!
    let thread_id = running
        .host
        .command(ClientFrame::StartThread {
            interaction_mode: Some(goat2_contracts::ProviderInteractionMode::Plan),
            attachments: None,
            context_records: None,
            machine: None,
            req_id: "r-s301".into(),
            client_request_id: "start-s301".into(),
            kind: ThreadKind::User,
            title: Some("S3-01 Plan Mode E2E".into()),
            bot_id: None,
            parent: None,
            side_chat_of: None,
            model_selection: Some(ModelSelection {
                instance_id: "codex".into(),
                model: "gpt-6.1-terra".into(),
                options: Some(vec![goat2_contracts::ProviderOptionSelection {
                    id: "interactionMode".into(),
                    value: goat2_contracts::ProviderOptionSelectionValue::Text("plan".into()),
                }]),
            }),
            runtime_mode: Some(RuntimeMode::FullAccess),
            cwd: Some("/tmp".into()),
            text: Some("Inspect in plan mode".into()),
            mode: None,
            workspace_strategy: None,
            project_id: None,
        })
        .await
        .expect("start plan thread")
        .thread_id
        .expect("thread_id");

    let mcp_token = wait_for_mcp_token(&engine, &thread_id).await;
    assert!(engine.emit(
        &thread_id,
        EngineEvent::NativeCodeModeDetected {
            has_native_code_mode: false,
            source: "codex_config_read".into(),
        }
    ));
    tokio::time::sleep(Duration::from_millis(50)).await;

    let client = reqwest::Client::new();
    let mcp_url = &running.ready.mcp_url;

    // 1. `goat_run` executing read-only `thread.read` MUST succeed.
    let read_cell = mcp_tool_call_envelope(
        &client,
        mcp_url,
        &mcp_token,
        1,
        "goat_run",
        json!({
            "code": format!(
                "const t = await goat.call(\"thread.read\", {{ threadId: {:?} }}); return {{ ok: true, id: t.threadId || t.id || {:?} }};",
                thread_id.as_str(),
                thread_id.as_str()
            )
        }),
    )
    .await;
    assert_eq!(
        read_cell["status"], "ok",
        "read-only thread.read inside goat_run must succeed in Plan mode: {read_cell}"
    );
    assert_eq!(read_cell["value"]["status"], "completed", "{read_cell}");
    assert_eq!(read_cell["value"]["value"]["ok"], true, "{read_cell}");

    // 2. Direct `goat_call` for mutating tools MUST fail with `permission_denied` /
    //    `plan_mode_read_only`, open zero approval cards, and not burn `clientRequestId`.
    let write_cases: Vec<(&str, Value)> = vec![
        (
            "memory.remember",
            json!({
                "scope": "user",
                "text": "Blocked memory in plan mode",
                "clientRequestId": "s301-key-mem"
            }),
        ),
        (
            "decision.request",
            json!({
                "title": "Blocked decision",
                "context": "Should not open",
                "options": [
                    { "id": "a", "label": "A", "consequence": "A" },
                    { "id": "b", "label": "B", "consequence": "B" }
                ],
                "clientRequestId": "s301-key-dec"
            }),
        ),
        (
            "appearance.theme_set",
            json!({
                "clear": true,
                "clientRequestId": "s301-key-theme"
            }),
        ),
        (
            "schedule.create",
            json!({
                "title": "Blocked schedule",
                "prompt": "Should not create",
                "schedule": { "type": "interval", "everyMs": 300_000 },
                "clientRequestId": "s301-key-sched"
            }),
        ),
        (
            "thread.send",
            json!({
                "threadId": thread_id.as_str(),
                "text": "Blocked send",
                "clientRequestId": "s301-key-send"
            }),
        ),
    ];

    for (idx, (path, args)) in write_cases.iter().enumerate() {
        let resp = mcp_tool_call_envelope(
            &client,
            mcp_url,
            &mcp_token,
            10 + idx as u64,
            "goat_call",
            json!({ "path": path, "args": args }),
        )
        .await;
        assert_eq!(
            resp["status"], "error",
            "direct goat_call {path} must fail in Plan mode: {resp}"
        );
        assert_eq!(
            resp["error"]["code"], "permission_denied",
            "direct goat_call {path} wrong error code: {resp}"
        );
        assert_eq!(
            resp["error"]["reason"], "plan_mode_read_only",
            "direct goat_call {path} wrong reason: {resp}"
        );
    }

    // Verify `clientRequestId` was NOT burned: reusing `s301-key-mem` with different text still
    // fails with `plan_mode_read_only` (not `idempotency_conflict`).
    let reuse_resp = mcp_tool_call_envelope(
        &client,
        mcp_url,
        &mcp_token,
        25,
        "goat_call",
        json!({
            "path": "memory.remember",
            "args": {
                "scope": "user",
                "text": "Different payload same key",
                "clientRequestId": "s301-key-mem"
            }
        }),
    )
    .await;
    assert_eq!(reuse_resp["error"]["reason"], "plan_mode_read_only");

    // 3. Inside `goat_run`, all 5 mutating tools MUST ALSO fail with `plan_mode_read_only`!
    let cases_json = serde_json::to_string(
        &write_cases
            .iter()
            .map(|(p, a)| json!({ "path": p, "args": a }))
            .collect::<Vec<_>>(),
    )
    .unwrap();
    let write_cell = mcp_tool_call_envelope(
        &client,
        mcp_url,
        &mcp_token,
        30,
        "goat_run",
        json!({
            "code": format!(
                r#"
const cases = {cases_json};
const out = [];
for (const c of cases) {{
  try {{
    await goat.call(c.path, c.args);
    out.push({{ path: c.path, ok: true }});
  }} catch (e) {{
    out.push({{ path: c.path, ok: false, code: e.code, reason: e.reason }});
  }}
}}
return out;
"#
            )
        }),
    )
    .await;
    assert_eq!(write_cell["status"], "ok", "{write_cell}");
    assert_eq!(write_cell["value"]["status"], "completed", "{write_cell}");
    for entry in write_cell["value"]["value"].as_array().unwrap() {
        let path = entry["path"].as_str().unwrap();
        assert_eq!(entry["ok"], false, "goat_run {path} must fail: {entry}");
        assert_eq!(
            entry["reason"], "plan_mode_read_only",
            "goat_run {path} must return plan_mode_read_only: {entry}"
        );
    }

    // 4. Zero approval cards (`LogEvent::RequestOpened`) opened on the thread!
    let lines = running.host.store().read_after(&thread_id, 0).unwrap();
    let opened_count = lines
        .iter()
        .filter(|l| matches!(l.event, LogEvent::RequestOpened(_)))
        .count();
    assert_eq!(
        opened_count, 0,
        "Plan mode blocks must open zero approval/decision cards"
    );

    running.shutdown().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn legacy_launch_args_plan_reaches_code_cell_and_cua_checks() {
    use goat2_contracts::ThreadId;
    use goat2_host::api::McpHost;
    use goat2_host::cua::{desk::HostDesk, engine::CuaAppEngine};
    use goat2_host::screen::app_port::{AppCallCtx, AppEngine, AppLimits, AppMethod};

    let _helper = goat2_host::screen::test_support::ensure_helper();
    let dir = private_tempdir();
    let thread_id = ThreadId::new("legacy-runtime");
    let thread_dir = dir.path().join("threads").join(thread_id.as_str());
    std::fs::create_dir_all(&thread_dir).unwrap();
    // The old log has no interactionMode. Its runtime must not itself imply Plan.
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

    let engine = FakeEngine::new(FakeScript {
        auto_finish: false,
        ..FakeScript::default()
    });
    engine.set_supports_plan_mode(true);
    engine.set_probe(Ok(serde_json::from_value(json!({
        "installed": true, "version": "1.0.0", "status": "ready",
        "auth": {"status": "authenticated", "type": "chatgpt"},
        "models": [], "checkedAt": "2026-11-29T00:00:00Z"
    }))
    .unwrap()));
    let running = start_test_host(dir.path(), engine.clone()).await;
    let card = running.host.store().card(&thread_id).unwrap();
    assert!(card.engine.interaction_mode.is_none());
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
    let grant = McpHost::grant(&running.host, &token).expect("active MCP grant");
    let caller = McpHost::caller(&running.host, &grant)
        .await
        .expect("active MCP caller");
    assert!(
        McpHost::is_plan_mode(&running.host, &caller).await,
        "legacy launch arguments must reach the Plan check used by screen code cells"
    );
    let fork = McpHost::thread_fork(
        &running.host,
        &caller,
        goat2_host::api::ThreadForkArgs {
            thread_id: None,
            source_point: goat2_host::api::MergeBackSourcePoint::LatestStable,
            title: None,
            workspace: Some(goat2_host::api::ForkWorkspace::Worktree {
                include_uncommitted: None,
            }),
            client_request_id: "legacy-plan-fork".into(),
        },
    )
    .await;
    assert!(
        matches!(fork, goat2_host::api::SurfaceResult::Error { ref error } if error.reason == "plan_mode_read_only"),
        "legacy Plan must refuse a worktree fork: {fork:?}"
    );
    assert!(
        running
            .host
            .store()
            .card(&thread_id)
            .unwrap()
            .engine
            .interaction_mode
            .is_none()
    );
    assert!(engine.emit(
        &thread_id,
        EngineEvent::NativeCodeModeDetected {
            has_native_code_mode: false,
            source: "codex_config_read".into(),
        }
    ));
    tokio::time::sleep(Duration::from_millis(50)).await;

    let client = reqwest::Client::new();
    let cell = mcp_tool_call_envelope(&client, &running.ready.mcp_url, &token, 1, "goat_run", json!({
        "code": "try { await goat.call('memory.remember', {scope:'user', text:'blocked', clientRequestId:'legacy-plan-write'}); return {ok:true}; } catch (e) { return {ok:false, reason:e.reason}; }"
    })).await;
    assert_eq!(cell["status"], "ok", "{cell}");
    assert_eq!(cell["value"]["status"], "completed", "{cell}");
    assert_eq!(cell["value"]["value"]["ok"], false, "{cell}");
    assert_eq!(
        cell["value"]["value"]["reason"], "plan_mode_read_only",
        "{cell}"
    );

    let run_id = running
        .host
        .store()
        .read_after(&thread_id, 0)
        .unwrap()
        .iter()
        .find_map(|line| match &line.event {
            LogEvent::RunStarted(start) => Some(start.run_id.clone()),
            _ => None,
        })
        .expect("active run recorded");
    let desk = Arc::new(HostDesk::default());
    desk.attach(&running.host);
    let cua = CuaAppEngine::new(None, None, desk);
    let error = cua
        .call(
            AppCallCtx {
                binding_hints: Default::default(),
                thread: thread_id.clone(),
                run_id,
                turn_id: "turn-1".into(),
                cell_id: "cell-1".into(),
                call_id: 1,
                binding: None,
                target_ref: None,
                limits: AppLimits::default(),
                deadline: tokio::time::Instant::now() + Duration::from_secs(5),
            },
            AppMethod::LaunchApp,
            json!({"bundle_id":"com.apple.calculator"}),
        )
        .await
        .expect_err("legacy launch-argument Plan must refuse CUA");
    assert_eq!(error.code(), "plan_mode_read_only");
    assert!(
        !running
            .host
            .store()
            .read_after(&thread_id, 0)
            .unwrap()
            .iter()
            .any(|line| matches!(line.event, LogEvent::RequestOpened(_)))
    );
    running.shutdown().await;
}
