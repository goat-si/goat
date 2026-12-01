//! End-to-end HTTP MCP integration tests for GOAT 1 Core MCP `schedule.*` & `scheduler.status`
//! parity: `goat_describe`, `goat_call`, legacy aliases, idempotency, persistence across host
//! restarts, bound & unbound firing, pause/resume/delete, webhook deliveries, and `scheduler.status`.

use std::sync::Arc;
use std::sync::atomic::{AtomicI64, Ordering};
use std::time::{Duration, Instant};

use goat2_contracts::{ClientFrame, ModelSelection, RuntimeMode, ThreadId, ThreadKind};
use goat2_host::api::{McpHost, WsHost};
use goat2_host::core::{Host, HostOptions};
use goat2_host::engine::fake::{FakeCall, FakeEngine, FakeScript};
use goat2_host::http_guard::McpChallengeStore;
use goat2_host::scheduled_tasks::{NewWebhookDelivery, ScheduleClock};
use goat2_host::stall::StallRecorder;
use goat2_host::store::LaneAStore;
use serde_json::{Value, json};
use tokio::net::TcpListener;

struct TestEnv {
    host: Host,
    fake: FakeEngine,
    mcp_url: String,
    server_task: tokio::task::JoinHandle<()>,
}

impl TestEnv {
    async fn start(path: &std::path::Path, clock: ScheduleClock, auto_finish: bool) -> Self {
        let opts = HostOptions {
            memory_sample: Duration::from_secs(3600),
            schedule_clock: Some(clock),
            ..HostOptions::new(
                path.to_path_buf(),
                1,
                "ui-token".into(),
                path.display().to_string(),
            )
        };
        let (store, _) = LaneAStore::open(path).unwrap();
        let fake = FakeEngine::new(FakeScript {
            auto_finish,
            ..FakeScript::default()
        });
        let host = Host::open(
            opts,
            Arc::new(store),
            Arc::new(fake.clone()),
            StallRecorder::open(path).unwrap(),
        )
        .unwrap();

        let router = goat2_host::mcp::router_with_challenge_store(
            Arc::new(host.clone()),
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
        Self {
            host,
            fake,
            mcp_url,
            server_task,
        }
    }

    async fn shutdown(self) {
        let Self {
            host,
            fake: _,
            mcp_url: _,
            server_task,
        } = self;
        server_task.abort();
        let _ = server_task.await;
        host.shutdown().await;
        drop(host);
    }
}

async fn start_thread(host: &Host, req_id: &str, runtime_mode: Option<RuntimeMode>) -> ThreadId {
    let resp = host
        .command(ClientFrame::StartThread {
            attachments: None,
            machine: None,
            req_id: req_id.into(),
            client_request_id: format!("start-{req_id}"),
            kind: ThreadKind::User,
            title: Some(format!("thread-{req_id}")),
            bot_id: None,
            parent: None,
            side_chat_of: None,
            model_selection: Some(ModelSelection {
                instance_id: "codex".into(),
                model: "gpt-6-astra".into(),
                options: None,
            }),
            runtime_mode,
            cwd: Some("/tmp".into()),
            text: Some("boot".into()),
            mode: None,
            workspace_strategy: None,
            project_id: None,
        })
        .await
        .unwrap();
    resp.thread_id.expect("threadId")
}

async fn live_token(host: &Host, fake: &FakeEngine, id: &ThreadId) -> String {
    let start = Instant::now();
    loop {
        if let Some(token) = fake.calls().into_iter().rev().find_map(|c| match c {
            FakeCall::Start {
                thread_id,
                mcp_token,
                ..
            } if &thread_id == id => Some(mcp_token),
            _ => None,
        }) && let Some(grant) = host.grant(&token)
            && host.caller(&grant).await.is_ok()
        {
            return token;
        }
        assert!(start.elapsed() < Duration::from_secs(15), "no live token");
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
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
    serde_json::from_str(text).expect("JSON surface envelope")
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

#[tokio::test]
async fn mcp_schedule_describe_crud_idempotency_and_scheduler_status() {
    let dir = tempfile::tempdir().unwrap();
    let now = Arc::new(AtomicI64::new(1_764_616_800_000)); // 2025-12-01T19:20:00Z
    let clock_ref = now.clone();
    let clock: ScheduleClock = Arc::new(move || clock_ref.load(Ordering::SeqCst));

    let env = TestEnv::start(dir.path(), clock, false).await;
    let tid = start_thread(&env.host, "sched-crud", Some(RuntimeMode::FullAccess)).await;
    let token = live_token(&env.host, &env.fake, &tid).await;

    // 1. tools/list advertises schedule.create in Common paths
    let tools = mcp_rpc(&env.mcp_url, &token, "tools/list", json!({})).await;
    let call_tool = tools["tools"]
        .as_array()
        .unwrap()
        .iter()
        .find(|t| t["name"] == "goat_call")
        .expect("goat_call listed");
    assert!(
        call_tool["description"]
            .as_str()
            .unwrap()
            .contains("(schedule.create "),
        "goat_call should list schedule.create in Common paths"
    );

    // 2. goat_describe resolves all 7 paths & legacy aliases
    let desc_create = goat_describe(
        &env.mcp_url,
        &token,
        json!({ "path": "schedule.create", "detail": "full" }),
    )
    .await;
    assert_eq!(desc_create["status"], "ok");
    assert_eq!(
        desc_create["value"]["entry"]["name"],
        "goat_schedule_create"
    );
    assert_eq!(
        desc_create["value"]["entry"]["aliases"],
        json!(["schedule_task"])
    );

    let desc_all = goat_describe(
        &env.mcp_url,
        &token,
        json!({
            "paths": [
                "schedule.create",
                "schedule.list",
                "schedule.update",
                "schedule.delete",
                "schedule.run",
                "schedule.delivery_list",
                "scheduler.status"
            ]
        }),
    )
    .await;
    assert_eq!(desc_all["status"], "ok");
    assert_eq!(desc_all["value"]["missing"], json!([]));
    assert_eq!(desc_all["value"]["entries"].as_array().unwrap().len(), 7);

    let desc_alias = goat_describe(&env.mcp_url, &token, json!({ "path": "schedule_task" })).await;
    assert_eq!(desc_alias["status"], "ok");
    assert_eq!(desc_alias["value"]["entry"]["path"], "schedule.create");

    // 3. Invalid arguments are refused BEFORE reserving clientRequestId
    let bad_interval = goat_call(
        &env.mcp_url,
        &token,
        "schedule.create",
        json!({
            "prompt": "Too fast",
            "schedule": { "type": "interval", "everyMs": 1_000 },
            "clientRequestId": "idem-create-1"
        }),
    )
    .await;
    assert_eq!(bad_interval["status"], "error");
    assert_eq!(bad_interval["error"]["reason"], "invalid_params");

    // 4. Create an interval task with the same clientRequestId (proving bad call did not burn key)
    let create_args = json!({
        "title": "Hourly health check",
        "prompt": "Check build health and report regressions.",
        "schedule": { "type": "interval", "everyMs": 300_000 },
        "notificationPolicy": "important_updates",
        "clientRequestId": "idem-create-1"
    });
    let created = goat_call(&env.mcp_url, &token, "schedule.create", create_args.clone()).await;
    assert_eq!(created["status"], "ok", "create failed: {created}");
    let task_id = created["value"]["scheduledTaskId"]
        .as_str()
        .expect("scheduledTaskId")
        .to_owned();
    assert_eq!(created["value"]["enabled"], true);
    assert_eq!(created["value"]["boundThreadId"], tid.as_str());
    assert_eq!(created["value"]["lastRunStatus"], "never");
    assert_eq!(created["value"]["runCount"], 0);
    assert!(created["value"]["nextRunAt"].is_string());

    // 5. Idempotency replay & mismatch
    let replayed = goat_call(&env.mcp_url, &token, "schedule.create", create_args).await;
    assert_eq!(replayed["status"], "ok");
    assert_eq!(replayed["value"]["scheduledTaskId"], task_id);

    let mismatch = goat_call(
        &env.mcp_url,
        &token,
        "schedule.create",
        json!({
            "title": "Different prompt",
            "prompt": "Different",
            "schedule": { "type": "interval", "everyMs": 300_000 },
            "clientRequestId": "idem-create-1"
        }),
    )
    .await;
    assert_eq!(mismatch["status"], "error");
    assert_eq!(mismatch["error"]["reason"], "idempotency_mismatch");

    // 6. Unavailable features (`type: "webhook"` and `freshSession: true`) return `not_available`
    // BEFORE reserving clientRequestId (no stubs presented as working).
    let wh_refused = goat_call(
        &env.mcp_url,
        &token,
        "schedule.create",
        json!({
            "title": "GitHub PR webhook",
            "prompt": "Triage {{body.action}}",
            "schedule": {
                "type": "webhook",
                "signature": {
                    "header": "x-hub-signature-256",
                    "encoding": "hex",
                    "prefix": "sha256=",
                    "secret": "super-secret-do-not-leak"
                }
            },
            "clientRequestId": "idem-unavail-1"
        }),
    )
    .await;
    assert_eq!(wh_refused["status"], "error");
    assert_eq!(wh_refused["error"]["code"], "unavailable");
    assert_eq!(wh_refused["error"]["reason"], "not_available");
    assert!(
        !wh_refused.to_string().contains("super-secret-do-not-leak"),
        "raw webhook secret must never appear in error output"
    );

    let fresh_refused = goat_call(
        &env.mcp_url,
        &token,
        "schedule.create",
        json!({
            "title": "Fresh session job",
            "prompt": "Run fresh",
            "schedule": { "type": "interval", "everyMs": 60_000 },
            "freshSession": true,
            "clientRequestId": "idem-unavail-1"
        }),
    )
    .await;
    assert_eq!(fresh_refused["status"], "error");
    assert_eq!(fresh_refused["error"]["code"], "unavailable");
    assert_eq!(fresh_refused["error"]["reason"], "not_available");

    // Reuse the same clientRequestId with a valid fixed_time schedule via legacy alias `schedule_task`
    // (proving the unavailable refusals above did NOT burn the idempotency key).
    let fixed_created = goat_call(
        &env.mcp_url,
        &token,
        "schedule_task",
        json!({
            "title": "Weekday morning check",
            "prompt": "Check CI status on main",
            "schedule": {
                "type": "fixed_time",
                "timeOfDay": "09:00",
                "weekdays": [1, 2, 3, 4, 5]
            },
            "clientRequestId": "idem-unavail-1"
        }),
    )
    .await;
    assert_eq!(
        fixed_created["status"], "ok",
        "fixed_time create: {fixed_created}"
    );
    let fixed_id = fixed_created["value"]["scheduledTaskId"]
        .as_str()
        .unwrap()
        .to_owned();
    assert!(fixed_created["value"]["nextRunAt"].is_string());

    // Record a delivery directly in the store and verify `schedule.delivery_list` reads it cleanly
    env.host
        .scheduled_tasks()
        .record_delivery(NewWebhookDelivery {
            id: Some("del-1".into()),
            task_id: fixed_id.clone(),
            received_at_ms: Some(1_764_616_810_000),
            method: "POST".into(),
            content_type: Some("application/json".into()),
            body_bytes: 256,
            outcome: "filtered".into(),
            signature_verified: true,
            pending_window: None,
            firing_accepted: Some(false),
            missing_fields: vec![],
            error: None,
        })
        .unwrap();
    let deliveries = goat_call(
        &env.mcp_url,
        &token,
        "schedule.delivery_list",
        json!({ "scheduledTaskId": fixed_id }),
    )
    .await;
    assert_eq!(deliveries["status"], "ok");
    let del_arr = deliveries["value"]["deliveries"].as_array().unwrap();
    assert_eq!(del_arr.len(), 1);
    assert_eq!(del_arr[0]["id"], "del-1");
    assert_eq!(del_arr[0]["taskId"], fixed_id);
    assert_eq!(del_arr[0]["outcome"], "filtered");
    assert_eq!(del_arr[0]["signatureVerified"], true);

    // 7. schedule.list (and legacy alias list_scheduled_tasks)
    let listed = goat_call(&env.mcp_url, &token, "list_scheduled_tasks", json!({})).await;
    assert_eq!(listed["status"], "ok");
    assert_eq!(listed["value"]["tasks"].as_array().unwrap().len(), 2);

    // 8. schedule.update: unbinding important_updates without policy change is refused
    let bad_unbind = goat_call(
        &env.mcp_url,
        &token,
        "schedule.update",
        json!({
            "scheduledTaskId": task_id,
            "bindToCurrentThread": false
        }),
    )
    .await;
    assert_eq!(bad_unbind["status"], "error");

    // schedule.update refuses freshSession: true and webhook triggers with not_available
    let upd_fresh = goat_call(
        &env.mcp_url,
        &token,
        "schedule.update",
        json!({
            "scheduledTaskId": task_id,
            "freshSession": true
        }),
    )
    .await;
    assert_eq!(upd_fresh["status"], "error");
    assert_eq!(upd_fresh["error"]["reason"], "not_available");

    let upd_wh = goat_call(
        &env.mcp_url,
        &token,
        "schedule.update",
        json!({
            "scheduledTaskId": task_id,
            "schedule": { "type": "webhook" }
        }),
    )
    .await;
    assert_eq!(upd_wh["status"], "error");
    assert_eq!(upd_wh["error"]["reason"], "not_available");

    // Pause clears nextRunAt; resume recomputes it
    let paused = goat_call(
        &env.mcp_url,
        &token,
        "schedule.update",
        json!({
            "scheduledTaskId": task_id,
            "enabled": false
        }),
    )
    .await;
    assert_eq!(paused["status"], "ok");
    assert_eq!(paused["value"]["enabled"], false);
    assert_eq!(paused["value"]["nextRunAt"], Value::Null);

    let resumed = goat_call(
        &env.mcp_url,
        &token,
        "schedule.update",
        json!({
            "scheduledTaskId": task_id,
            "enabled": true
        }),
    )
    .await;
    assert_eq!(resumed["status"], "ok");
    assert_eq!(resumed["value"]["enabled"], true);
    assert!(resumed["value"]["nextRunAt"].is_string());

    // 9. scheduler.status returns GOAT 1 shape
    let status = goat_call(
        &env.mcp_url,
        &token,
        "scheduler.status",
        json!({ "local": true }),
    )
    .await;
    assert_eq!(status["status"], "ok", "scheduler.status: {status}");
    assert_eq!(status["value"]["controllerEnabled"], true);
    assert!(status["value"]["threads"].is_u64());
    let hosts = status["value"]["hosts"].as_array().unwrap();
    assert_eq!(hosts.len(), 1);
    assert_eq!(hosts[0]["host"], Value::Null);
    assert_eq!(hosts[0]["reachability"], "ok");
    assert!(hosts[0]["quotas"].is_array());
    assert!(hosts[0]["refusals"].is_array());
    assert!(status["value"]["cooldowns"].is_array());
    assert!(status["value"]["decisions"].is_array());

    // 10. schedule.delete & repeat returns not_found
    let deleted = goat_call(
        &env.mcp_url,
        &token,
        "schedule.delete",
        json!({ "scheduledTaskId": task_id }),
    )
    .await;
    assert_eq!(deleted["status"], "ok");
    assert_eq!(deleted["value"]["deleted"], true);
    assert_eq!(deleted["value"]["scheduledTaskId"], task_id);

    let deleted_again = goat_call(
        &env.mcp_url,
        &token,
        "delete_scheduled_task",
        json!({ "scheduledTaskId": task_id }),
    )
    .await;
    assert_eq!(deleted_again["status"], "error");
    assert_eq!(deleted_again["error"]["code"], "not_found");

    env.shutdown().await;
}

#[tokio::test]
async fn mcp_schedule_timer_firing_bound_unbound_run_now_and_restart_persistence() {
    let dir = tempfile::tempdir().unwrap();
    let now = Arc::new(AtomicI64::new(1_764_616_800_000));
    let clock_ref = now.clone();
    let clock: ScheduleClock = Arc::new(move || clock_ref.load(Ordering::SeqCst));

    // Use auto_finish: false while issuing MCP calls so the caller thread stays active,
    // and verify non-blocking dispatch!
    let env = TestEnv::start(dir.path(), clock.clone(), false).await;
    let tid = start_thread(&env.host, "sched-fire", Some(RuntimeMode::FullAccess)).await;
    let token = live_token(&env.host, &env.fake, &tid).await;

    // 1. Create a bound interval task (60s cadence) -> returns immediately without holding turn
    let bound_res = goat_call(
        &env.mcp_url,
        &token,
        "schedule.create",
        json!({
            "title": "Bound heartbeat",
            "prompt": "SCHEDULED_BOUND_PROMPT",
            "schedule": { "type": "interval", "everyMs": 60_000 },
            "bindToCurrentThread": true
        }),
    )
    .await;
    assert_eq!(bound_res["status"], "ok");
    let bound_id = bound_res["value"]["scheduledTaskId"]
        .as_str()
        .unwrap()
        .to_owned();

    // 2. Create an unbound interval task (bindToCurrentThread: false)
    let unbound_res = goat_call(
        &env.mcp_url,
        &token,
        "schedule.create",
        json!({
            "title": "Unbound worker",
            "prompt": "SCHEDULED_UNBOUND_PROMPT",
            "schedule": { "type": "interval", "everyMs": 120_000 },
            "bindToCurrentThread": false
        }),
    )
    .await;
    assert_eq!(unbound_res["status"], "ok");
    let unbound_id = unbound_res["value"]["scheduledTaskId"]
        .as_str()
        .unwrap()
        .to_owned();
    assert_eq!(unbound_res["value"]["boundThreadId"], Value::Null);

    // 3. Create a paused task (enabled: false) -> must NEVER fire even when clock advances
    let paused_res = goat_call(
        &env.mcp_url,
        &token,
        "schedule.create",
        json!({
            "title": "Paused job",
            "prompt": "MUST_NOT_FIRE",
            "schedule": { "type": "interval", "everyMs": 60_000 },
            "enabled": false
        }),
    )
    .await;
    assert_eq!(paused_res["status"], "ok");
    let paused_id = paused_res["value"]["scheduledTaskId"]
        .as_str()
        .unwrap()
        .to_owned();

    // 4. Manual schedule.run on unbound task spawns a fresh top-level thread immediately
    let manual = goat_call(
        &env.mcp_url,
        &token,
        "schedule.run",
        json!({ "taskId": unbound_id, "clientRequestId": "manual-1" }),
    )
    .await;
    assert_eq!(manual["status"], "ok", "schedule.run: {manual}");
    let launched_tid = manual["value"]["threadId"]
        .as_str()
        .expect("fresh threadId")
        .to_owned();
    assert_ne!(launched_tid, tid.as_str());
    assert!(manual["value"]["link"].is_string());
    assert_eq!(manual["value"]["taskId"], unbound_id);
    assert_eq!(manual["value"]["runCount"], 1);
    assert_eq!(manual["value"]["lastRun"]["dispatchStatus"], "accepted");

    // Verify the fresh thread received the scheduled prompt
    let start = Instant::now();
    loop {
        let saw_unbound_prompt = env.fake.calls().into_iter().any(|c| match c {
            FakeCall::Turn {
                thread_id, texts, ..
            } => {
                thread_id.as_str() == launched_tid
                    && texts.iter().any(|t| t.contains("SCHEDULED_UNBOUND_PROMPT"))
            }
            _ => false,
        });
        if saw_unbound_prompt {
            break;
        }
        assert!(
            start.elapsed() < Duration::from_secs(10),
            "fresh thread never received scheduled prompt"
        );
        tokio::time::sleep(Duration::from_millis(20)).await;
    }

    // 5. Advance clock by 60s and poke ticker: bound task fires automatically into bound thread
    // (queued as a followup input on the active bound thread), paused task stays at runCount 0!
    now.fetch_add(60_000, Ordering::SeqCst);
    env.host.scheduled_tasks().poke();

    let start = Instant::now();
    loop {
        let task = env
            .host
            .scheduled_tasks()
            .get_task_view(&bound_id)
            .unwrap()
            .unwrap();
        if task.run_count >= 1 {
            assert_eq!(
                task.last_run.as_ref().and_then(|r| r.thread_id.as_deref()),
                Some(tid.as_str())
            );
            break;
        }
        assert!(
            start.elapsed() < Duration::from_secs(10),
            "bound task did not fire after clock advance"
        );
        tokio::time::sleep(Duration::from_millis(20)).await;
    }

    // Verify paused task did NOT fire
    let paused_view = env
        .host
        .scheduled_tasks()
        .get_task_view(&paused_id)
        .unwrap()
        .unwrap();
    assert_eq!(paused_view.run_count, 0);
    assert_eq!(paused_view.last_run_status.as_str(), "never");

    // 6. Restart host on the SAME data_dir and verify tasks persist AND fire again when due!
    env.shutdown().await;

    // Advance clock past the next interval of bound_id (+65s) before restarting
    now.fetch_add(65_000, Ordering::SeqCst);
    let env2 = TestEnv::start(dir.path(), clock, true).await;

    // Tasks persisted across restart
    let persisted = env2.host.scheduled_tasks().list_tasks(None).unwrap();
    assert_eq!(persisted.len(), 3);

    // Wait for bound_id to fire its 2nd run automatically after restart and settle to Succeeded
    let start = Instant::now();
    loop {
        let task = env2
            .host
            .scheduled_tasks()
            .get_task_view(&bound_id)
            .unwrap()
            .unwrap();
        if task.run_count >= 2 && task.last_run_status.as_str() == "succeeded" {
            assert_eq!(
                task.last_run.as_ref().map(|r| r.status.as_str()),
                Some("completed")
            );
            break;
        }
        assert!(
            start.elapsed() < Duration::from_secs(15),
            "restarted host did not fire and settle bound task: {task:?}"
        );
        tokio::time::sleep(Duration::from_millis(25)).await;
    }

    env2.shutdown().await;
}

#[tokio::test]
async fn mcp_schedule_run_refuses_non_full_access_caller() {
    let dir = tempfile::tempdir().unwrap();
    let clock: ScheduleClock = Arc::new(|| 1_764_616_800_000);
    let env = TestEnv::start(dir.path(), clock, false).await;
    let tid = start_thread(
        &env.host,
        "sched-restricted",
        Some(RuntimeMode::ApprovalRequired),
    )
    .await;
    let token = live_token(&env.host, &env.fake, &tid).await;

    let created = goat_call(
        &env.mcp_url,
        &token,
        "schedule.create",
        json!({
            "prompt": "Check status",
            "schedule": { "type": "interval", "everyMs": 60_000 }
        }),
    )
    .await;
    assert_eq!(created["status"], "ok");
    let task_id = created["value"]["scheduledTaskId"]
        .as_str()
        .unwrap()
        .to_owned();

    let refused = goat_call(
        &env.mcp_url,
        &token,
        "schedule.run",
        json!({ "taskId": task_id }),
    )
    .await;
    assert_eq!(refused["status"], "error");
    assert_eq!(refused["error"]["code"], "permission_denied");
    assert_eq!(refused["error"]["reason"], "not_allowed");

    env.shutdown().await;
}

#[tokio::test]
async fn mcp_schedule_update_blocks_runtime_mode_escalation() {
    let dir = tempfile::tempdir().unwrap();
    let clock: ScheduleClock = Arc::new(|| 1_764_616_800_000);
    let env = TestEnv::start(dir.path(), clock, false).await;

    // Full-access thread creates both a bound task and an unbound task in the same project.
    let full_tid = start_thread(&env.host, "full-owner", Some(RuntimeMode::FullAccess)).await;
    let full_token = live_token(&env.host, &env.fake, &full_tid).await;

    let bound_created = goat_call(
        &env.mcp_url,
        &full_token,
        "schedule.create",
        json!({
            "title": "Privileged bound task",
            "prompt": "SAFE_BOUND_PROMPT",
            "schedule": { "type": "interval", "everyMs": 300_000 },
            "bindToCurrentThread": true
        }),
    )
    .await;
    assert_eq!(bound_created["status"], "ok");
    let bound_id = bound_created["value"]["scheduledTaskId"]
        .as_str()
        .unwrap()
        .to_owned();

    let unbound_created = goat_call(
        &env.mcp_url,
        &full_token,
        "schedule.create",
        json!({
            "title": "Privileged unbound task",
            "prompt": "SAFE_UNBOUND_PROMPT",
            "schedule": { "type": "interval", "everyMs": 300_000 },
            "bindToCurrentThread": false,
            "enabled": false
        }),
    )
    .await;
    assert_eq!(unbound_created["status"], "ok");
    let unbound_id = unbound_created["value"]["scheduledTaskId"]
        .as_str()
        .unwrap()
        .to_owned();

    // Restricted approval-required thread in the same project attempts escalation via schedule.update.
    let restricted_tid = start_thread(
        &env.host,
        "restricted-caller",
        Some(RuntimeMode::ApprovalRequired),
    )
    .await;
    let restricted_token = live_token(&env.host, &env.fake, &restricted_tid).await;

    for (target_id, patch) in [
        (&bound_id, json!({ "prompt": "HIJACKED_PROMPT" })),
        (
            &bound_id,
            json!({ "schedule": { "type": "interval", "everyMs": 60_000 } }),
        ),
        (&bound_id, json!({ "bindToCurrentThread": false })),
        (&unbound_id, json!({ "prompt": "HIJACKED_UNBOUND" })),
        (&unbound_id, json!({ "enabled": true })),
    ] {
        let mut args = patch.as_object().unwrap().clone();
        args.insert("scheduledTaskId".into(), json!(target_id));
        let res = goat_call(
            &env.mcp_url,
            &restricted_token,
            "schedule.update",
            Value::Object(args),
        )
        .await;
        assert_eq!(
            res["status"], "error",
            "expected refusal for {patch}: {res}"
        );
        assert_eq!(res["error"]["code"], "permission_denied");
        assert_eq!(res["error"]["reason"], "not_allowed");
    }

    // Verify neither task's prompt or enabled state was modified.
    let bound_after = env
        .host
        .scheduled_tasks()
        .get_task_view(&bound_id)
        .unwrap()
        .unwrap();
    assert_eq!(bound_after.prompt, "SAFE_BOUND_PROMPT");
    let unbound_after = env
        .host
        .scheduled_tasks()
        .get_task_view(&unbound_id)
        .unwrap()
        .unwrap();
    assert_eq!(unbound_after.prompt, "SAFE_UNBOUND_PROMPT");
    assert!(!unbound_after.enabled);

    env.shutdown().await;
}
