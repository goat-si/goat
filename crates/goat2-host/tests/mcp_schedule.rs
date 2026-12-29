//! End-to-end HTTP MCP integration tests for GOAT 1 Core MCP `schedule.*` & `scheduler.status`
//! parity: `goat_describe`, `goat_call`, legacy aliases, idempotency, persistence across host
//! restarts, bound & unbound firing, pause/resume/delete, webhook deliveries, and `scheduler.status`.

// Links goat2-host-testkit: its pre-main constructor runs every git of this binary with the test config.
use goat2_host_mcp_dispatch::HostMcp as _;
use goat2_host_testkit as _;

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

#[path = "mcp_schedule/cross_project.rs"]
mod cross_project;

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
            .with_scheduler_runner(Arc::new(goat2_host_scheduler::SchedulerDispatch))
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
            additional_workspace_roots: None,
            context_records: None,
            interaction_mode: None,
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
        }) && let Some(grant) = host.mcp().grant(&token)
            && host.mcp().caller(&grant).await.is_ok()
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

    // 6. A webhook routine is the person's to set up, not a worker thread's, and a secret it sent never comes back.
    let wh_created = goat_call(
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
            "clientRequestId": "idem-webhook-1"
        }),
    )
    .await;
    assert_eq!(wh_created["status"], "error", "{wh_created}");
    assert_eq!(wh_created["error"]["reason"], "not_main_bot");
    assert!(
        !wh_created.to_string().contains("super-secret-do-not-leak"),
        "raw webhook secret must never appear in tool output"
    );

    // A valid fixed_time schedule via the legacy alias `schedule_task`.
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
    // Interval and fixed time; the webhook routine of step 6 was refused.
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

    // A worker thread cannot turn its timer into a webhook routine either (the task is left
    // unchanged); freshSession ships (B-14, covered below).
    let upd_wh = goat_call(
        &env.mcp_url,
        &token,
        "schedule.update",
        json!({
            "scheduledTaskId": task_id,
            "schedule": { "type": "webhook", "signature": { "header": "x-signature" } }
        }),
    )
    .await;
    assert_eq!(upd_wh["status"], "error");
    assert_eq!(upd_wh["error"]["reason"], "not_main_bot");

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

    // In ApprovalRequired mode, schedule.create requires explicit person approval first.
    let gated = goat_call(
        &env.mcp_url,
        &token,
        "schedule.create",
        json!({
            "prompt": "Check status",
            "schedule": { "type": "interval", "everyMs": 60_000 },
            "clientRequestId": "create-restricted-1"
        }),
    )
    .await;
    assert_eq!(gated["status"], "needs_human", "{gated}");
    let request_id = gated["handoff"]["handoffId"]
        .as_str()
        .expect("handoffId")
        .to_owned();

    // Person approves the schedule.write request.
    env.host
        .command(ClientFrame::ResolveRequest {
            machine: None,
            req_id: "approve-sched-1".into(),
            client_request_id: "approve-sched-1".into(),
            thread_id: tid.clone(),
            request_id: goat2_contracts::RequestId::new(request_id),
            outcome: goat2_contracts::RequestOutcome::Accept,
            option_id: None,
            text: None,
            answers: None,
        })
        .await
        .unwrap();

    // Retrying with the SAME clientRequestId succeeds (needs_human did NOT burn the key).
    let created = goat_call(
        &env.mcp_url,
        &token,
        "schedule.create",
        json!({
            "prompt": "Check status",
            "schedule": { "type": "interval", "everyMs": 60_000 },
            "clientRequestId": "create-restricted-1"
        }),
    )
    .await;
    assert_eq!(created["status"], "ok", "{created}");
    let task_id = created["value"]["scheduledTaskId"]
        .as_str()
        .unwrap()
        .to_owned();

    // schedule.run still requires full-access runtime mode.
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
        // B-14 review: a fresh session per run changes how the task runs.
        (&bound_id, json!({ "freshSession": true })),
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

#[tokio::test]
async fn mcp_schedule_approval_gate_covers_create_update_delete_and_decline() {
    let dir = tempfile::tempdir().unwrap();
    let clock: ScheduleClock = Arc::new(|| 1_764_616_800_000);
    let env = TestEnv::start(dir.path(), clock, false).await;

    let tid = start_thread(
        &env.host,
        "sched-approval",
        Some(RuntimeMode::ApprovalRequired),
    )
    .await;
    let token = live_token(&env.host, &env.fake, &tid).await;

    // 1. schedule.create returns needs_human -> Decline -> capability_denied.
    let gated = goat_call(
        &env.mcp_url,
        &token,
        "schedule.create",
        json!({
            "title": "Needs approval",
            "prompt": "Check build",
            "schedule": { "type": "interval", "everyMs": 60_000 },
            "clientRequestId": "gate-decline-1"
        }),
    )
    .await;
    assert_eq!(gated["status"], "needs_human", "{gated}");
    let req_id = gated["handoff"]["handoffId"].as_str().unwrap().to_owned();

    env.host
        .command(ClientFrame::ResolveRequest {
            machine: None,
            req_id: "decline-1".into(),
            client_request_id: "decline-1".into(),
            thread_id: tid.clone(),
            request_id: goat2_contracts::RequestId::new(req_id),
            outcome: goat2_contracts::RequestOutcome::Decline,
            option_id: None,
            text: None,
            answers: None,
        })
        .await
        .unwrap();

    let declined = goat_call(
        &env.mcp_url,
        &token,
        "schedule.create",
        json!({
            "title": "Needs approval",
            "prompt": "Check build",
            "schedule": { "type": "interval", "everyMs": 60_000 },
            "clientRequestId": "gate-decline-1"
        }),
    )
    .await;
    assert_eq!(declined["status"], "error", "{declined}");
    assert_eq!(declined["error"]["code"], "permission_denied");
    assert_eq!(declined["error"]["reason"], "capability_denied");

    // Finish run 1 and start run 2 on the same ApprovalRequired thread.
    assert!(env.fake.finish_turn(&tid, "done"));
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        if env.host.store().card(&tid).unwrap().active_run_id.is_none() {
            break;
        }
        assert!(Instant::now() < deadline);
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    env.host
        .command(ClientFrame::SendInput {
            machine: None,
            context_records: None,
            req_id: "run-2".into(),
            client_request_id: "run-2".into(),
            thread_id: tid.clone(),
            text: "second turn".into(),
            mode: goat2_contracts::InputMode::Followup,
            attachments: None,
            workspace_strategy: None,
            expected_pool_owner: None,
            model_override: None,
            quoted_message: None,
        })
        .await
        .unwrap();
    let token2 = live_token(&env.host, &env.fake, &tid).await;

    // 2. Approve schedule.write in run 2 -> create, update, and delete all work!
    let gated2 = goat_call(
        &env.mcp_url,
        &token2,
        "schedule.create",
        json!({
            "title": "Approved job",
            "prompt": "Check build",
            "schedule": { "type": "interval", "everyMs": 60_000 },
            "clientRequestId": "gate-accept-1"
        }),
    )
    .await;
    assert_eq!(gated2["status"], "needs_human", "{gated2}");
    let req_id2 = gated2["handoff"]["handoffId"].as_str().unwrap().to_owned();

    env.host
        .command(ClientFrame::ResolveRequest {
            machine: None,
            req_id: "accept-2".into(),
            client_request_id: "accept-2".into(),
            thread_id: tid.clone(),
            request_id: goat2_contracts::RequestId::new(req_id2),
            outcome: goat2_contracts::RequestOutcome::Accept,
            option_id: None,
            text: None,
            answers: None,
        })
        .await
        .unwrap();

    let created = goat_call(
        &env.mcp_url,
        &token2,
        "schedule.create",
        json!({
            "title": "Approved job",
            "prompt": "Check build",
            "schedule": { "type": "interval", "everyMs": 60_000 },
            "clientRequestId": "gate-accept-1"
        }),
    )
    .await;
    assert_eq!(created["status"], "ok", "{created}");
    let task_id = created["value"]["scheduledTaskId"]
        .as_str()
        .unwrap()
        .to_owned();

    let updated = goat_call(
        &env.mcp_url,
        &token2,
        "schedule.update",
        json!({
            "scheduledTaskId": task_id,
            "title": "Renamed approved job"
        }),
    )
    .await;
    assert_eq!(updated["status"], "ok", "{updated}");
    assert_eq!(updated["value"]["title"], "Renamed approved job");

    // In a fresh ApprovalRequired thread without approval, schedule.delete MUST require approval.
    let tid3 = start_thread(
        &env.host,
        "sched-approval-delete",
        Some(RuntimeMode::ApprovalRequired),
    )
    .await;
    let token3 = live_token(&env.host, &env.fake, &tid3).await;
    let del_gated = goat_call(
        &env.mcp_url,
        &token3,
        "schedule.delete",
        json!({ "scheduledTaskId": task_id }),
    )
    .await;
    assert_eq!(del_gated["status"], "needs_human", "{del_gated}");

    // Approved run 2 deletes it cleanly.
    let deleted = goat_call(
        &env.mcp_url,
        &token2,
        "schedule.delete",
        json!({ "scheduledTaskId": task_id }),
    )
    .await;
    assert_eq!(deleted["status"], "ok", "{deleted}");

    env.shutdown().await;
}

#[tokio::test]
async fn mcp_schedule_hard_blocks_recursive_create_from_fresh_and_bound_scheduled_runs() {
    let dir = tempfile::tempdir().unwrap();
    let clock: ScheduleClock = Arc::new(|| 1_764_616_800_000);
    let env = TestEnv::start(dir.path(), clock, false).await;

    let owner_tid = start_thread(&env.host, "rec-owner", Some(RuntimeMode::FullAccess)).await;
    let owner_token = live_token(&env.host, &env.fake, &owner_tid).await;

    // 1. Fresh-thread scheduled run (bindToCurrentThread: false)
    let unbound = goat_call(
        &env.mcp_url,
        &owner_token,
        "schedule.create",
        json!({
            "title": "Unbound parent",
            "prompt": "Try to create a recursive schedule",
            "schedule": { "type": "interval", "everyMs": 60_000 },
            "bindToCurrentThread": false
        }),
    )
    .await;
    assert_eq!(unbound["status"], "ok", "{unbound}");
    let unbound_id = unbound["value"]["scheduledTaskId"]
        .as_str()
        .unwrap()
        .to_owned();

    let manual = goat_call(
        &env.mcp_url,
        &owner_token,
        "schedule.run",
        json!({ "taskId": unbound_id }),
    )
    .await;
    assert_eq!(manual["status"], "ok", "{manual}");
    let fresh_tid = ThreadId::new(manual["value"]["threadId"].as_str().unwrap().to_owned());
    let fresh_token = live_token(&env.host, &env.fake, &fresh_tid).await;

    let rec_fresh = goat_call(
        &env.mcp_url,
        &fresh_token,
        "schedule.create",
        json!({
            "title": "Recursive child",
            "prompt": "Loop forever",
            "schedule": { "type": "interval", "everyMs": 60_000 },
            "clientRequestId": "rec-fresh-1"
        }),
    )
    .await;
    assert_eq!(rec_fresh["status"], "error", "{rec_fresh}");
    assert_eq!(rec_fresh["error"]["code"], "permission_denied");
    assert_eq!(rec_fresh["error"]["reason"], "recursive_schedule_forbidden");

    // 2. Bound-thread scheduled run (bindToCurrentThread: true)
    let bound = goat_call(
        &env.mcp_url,
        &owner_token,
        "schedule.create",
        json!({
            "title": "Bound parent",
            "prompt": "Bound scheduled firing",
            "schedule": { "type": "interval", "everyMs": 60_000 },
            "bindToCurrentThread": true
        }),
    )
    .await;
    assert_eq!(bound["status"], "ok", "{bound}");
    let bound_id = bound["value"]["scheduledTaskId"]
        .as_str()
        .unwrap()
        .to_owned();

    // Also proves calling `schedule.run` onto a task bound to the CALLER's own thread does NOT
    // deadlock on the run fence!
    let bound_run = goat_call(
        &env.mcp_url,
        &owner_token,
        "schedule.run",
        json!({ "taskId": bound_id }),
    )
    .await;
    assert_eq!(bound_run["status"], "ok", "{bound_run}");

    // Finish the initial user turn so the queued scheduled firing starts on `owner_tid`.
    assert!(env.fake.finish_turn(&owner_tid, "owner user turn done"));

    // Wait for the scheduled firing turn to start on `owner_tid`.
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        let saw_sched_turn = env.fake.calls().into_iter().any(|c| match c {
            FakeCall::Turn {
                thread_id, texts, ..
            } => {
                thread_id == owner_tid && texts.iter().any(|t| t.contains("Bound scheduled firing"))
            }
            _ => false,
        });
        if saw_sched_turn && env.fake.active_turn(&owner_tid).is_some() {
            break;
        }
        assert!(
            Instant::now() < deadline,
            "bound scheduled turn never started"
        );
        tokio::time::sleep(Duration::from_millis(15)).await;
    }

    let bound_sched_token = live_token(&env.host, &env.fake, &owner_tid).await;
    let rec_bound = goat_call(
        &env.mcp_url,
        &bound_sched_token,
        "schedule.create",
        json!({
            "title": "Recursive from bound",
            "prompt": "Loop forever",
            "schedule": { "type": "interval", "everyMs": 60_000 }
        }),
    )
    .await;
    assert_eq!(rec_bound["status"], "error", "{rec_bound}");
    assert_eq!(rec_bound["error"]["code"], "permission_denied");
    assert_eq!(rec_bound["error"]["reason"], "recursive_schedule_forbidden");

    // Complete the bound scheduled turn and start a fresh normal user turn on `owner_tid`:
    // normal user turns on that thread MUST be allowed to call schedule.create again!
    assert!(
        env.fake
            .finish_turn(&owner_tid, "bound scheduled turn done")
    );
    let settle_deadline = Instant::now() + Duration::from_secs(10);
    loop {
        if env
            .host
            .store()
            .card(&owner_tid)
            .unwrap()
            .active_run_id
            .is_none()
        {
            break;
        }
        assert!(Instant::now() < settle_deadline);
        tokio::time::sleep(Duration::from_millis(15)).await;
    }

    env.host
        .command(ClientFrame::SendInput {
            machine: None,
            context_records: None,
            req_id: "normal-after-sched".into(),
            client_request_id: "normal-after-sched".into(),
            thread_id: owner_tid.clone(),
            text: "normal user prompt".into(),
            mode: goat2_contracts::InputMode::Followup,
            attachments: None,
            workspace_strategy: None,
            expected_pool_owner: None,
            model_override: None,
            quoted_message: None,
        })
        .await
        .unwrap();
    let user_token_after = live_token(&env.host, &env.fake, &owner_tid).await;
    let after_ok = goat_call(
        &env.mcp_url,
        &user_token_after,
        "schedule.create",
        json!({
            "title": "Normal user task after scheduled run",
            "prompt": "Check again",
            "schedule": { "type": "interval", "everyMs": 120_000 }
        }),
    )
    .await;
    assert_eq!(after_ok["status"], "ok", "{after_ok}");

    env.shutdown().await;
}

#[tokio::test]
async fn scheduler_status_reports_real_controller_state_and_honest_quotas() {
    let dir = tempfile::tempdir().unwrap();
    let (store, _) = LaneAStore::open(dir.path()).unwrap();
    let fake = FakeEngine::new(FakeScript {
        auto_finish: false,
        ..FakeScript::default()
    });
    let host = Host::open(
        HostOptions::new(
            dir.path().to_path_buf(),
            1,
            "ui-token".into(),
            dir.path().display().to_string(),
        )
        .with_scheduler_runner(Arc::new(goat2_host_scheduler::SchedulerDispatch)),
        Arc::new(store),
        Arc::new(fake.clone()),
        StallRecorder::open(dir.path()).unwrap(),
    )
    .unwrap();
    host.set_mcp_url("http://127.0.0.1:1/mcp".into());

    // 1. Before `host.start()`, controller background ticker is NOT running -> controllerEnabled=false
    // and NO fake quota rows are invented.
    let caller = goat2_host::api::Caller {
        thread_id: ThreadId::new("thr_test"),
        run_id: goat2_contracts::RunId::new("run_test"),
        kind: ThreadKind::User,
        process_generation: 0,
    };
    let before = host
        .mcp()
        .scheduler_status(
            &caller,
            goat2_host::mcp::schedule::SchedulerStatusArgs {
                local: Some(true),
                host: None,
            },
        )
        .await;
    let before_json = serde_json::to_value(&before).unwrap();
    assert_eq!(before_json["status"], "ok");
    assert_eq!(before_json["value"]["controllerEnabled"], false);
    assert_eq!(before_json["value"]["hosts"][0]["quotas"], json!([]));

    // 2. After `host.start()`, controllerEnabled flips to true.
    host.start(&[]).await.unwrap();
    let after_start = host
        .mcp()
        .scheduler_status(
            &caller,
            goat2_host::mcp::schedule::SchedulerStatusArgs {
                local: Some(true),
                host: None,
            },
        )
        .await;
    let after_json = serde_json::to_value(&after_start).unwrap();
    assert_eq!(after_json["value"]["controllerEnabled"], true);
    assert_eq!(after_json["value"]["hosts"][0]["quotas"], json!([]));

    // 3. Emit real ProviderUsage through a live FakeEngine session -> quotas reports exact
    // busiestPercent / exhausted / resetsAt.
    let tid = start_thread(&host, "quota-thread", Some(RuntimeMode::FullAccess)).await;
    let _token = live_token(&host, &fake, &tid).await;
    let usage: goat2_contracts::ProviderUsageSnapshot = serde_json::from_value(json!({
        "providerInstanceId": "codex",
        "checkedAt": "2026-12-01T12:00:00Z",
        "windows": [
            {
                "id": "session",
                "kind": "session",
                "label": "5h",
                "usedPercent": 82.5,
                "resetsAt": "2026-12-01T17:00:00Z",
                "exhausted": false
            },
            {
                "id": "weekly",
                "kind": "weekly",
                "label": "Weekly",
                "usedPercent": 100.0,
                "resetsAt": "2026-12-07T00:00:00Z",
                "exhausted": true
            }
        ]
    }))
    .unwrap();
    assert!(fake.emit(
        &tid,
        goat2_host::engine::EngineEvent::ProviderUsage { usage },
    ));
    let usage_deadline = Instant::now() + Duration::from_secs(10);
    loop {
        if host.provider_usage("codex").is_some() {
            break;
        }
        assert!(
            Instant::now() < usage_deadline,
            "usage snapshot not recorded"
        );
        tokio::time::sleep(Duration::from_millis(10)).await;
    }

    let with_usage = host
        .mcp()
        .scheduler_status(
            &caller,
            goat2_host::mcp::schedule::SchedulerStatusArgs {
                local: Some(true),
                host: None,
            },
        )
        .await;
    let usage_json = serde_json::to_value(&with_usage).unwrap();
    let quotas = usage_json["value"]["hosts"][0]["quotas"]
        .as_array()
        .unwrap();
    assert_eq!(quotas.len(), 1, "{usage_json}");
    assert_eq!(quotas[0]["instanceId"], "codex");
    assert_eq!(quotas[0]["busiestPercent"], 100.0);
    assert_eq!(quotas[0]["exhausted"], true);
    assert_eq!(quotas[0]["resetsAt"], "2026-12-07T00:00:00Z");
    assert_eq!(quotas[0]["stale"], false);

    host.shutdown().await;
}

#[tokio::test]
async fn ws_scheduled_task_rpcs_list_create_update_delete_run_and_validation() {
    let dir = tempfile::tempdir().unwrap();
    let clock: ScheduleClock = Arc::new(|| 1_764_616_800_000);
    let env = TestEnv::start(dir.path(), clock, true).await;

    // 1. List initially empty.
    let listed0 = env
        .host
        .command(ClientFrame::ListScheduledTasks {
            req_id: "ws-list-0".into(),
            client_request_id: "ws-list-0".into(),
            project_id: None,
            machine: None,
        })
        .await
        .unwrap();
    assert_eq!(listed0.scheduled_tasks.unwrap().len(), 0);

    // 2. Create rejects sub-minute everyMs < 60_000.
    let bad = env
        .host
        .command(ClientFrame::CreateScheduledTask {
            req_id: "ws-bad".into(),
            client_request_id: "ws-bad".into(),
            project_id: Some("proj-ws".into()),
            title: Some("Too fast".into()),
            prompt: "Run fast".into(),
            schedule: goat2_contracts::ScheduledTaskSchedule::Interval { every_ms: 1_000 },
            notification_policy: None,
            enabled: Some(true),
            bound_thread_id: None,
            fresh_session: None,
            gate_script: None,
            gate_timeout_ms: None,
            machine: None,
            expires_at: None,
        })
        .await
        .unwrap_err();
    assert_eq!(
        bad.code,
        goat2_contracts::AgentSurfaceErrorCode::InvalidRequest
    );

    // 3. Create valid interval scheduled task.
    let created = env
        .host
        .command(ClientFrame::CreateScheduledTask {
            req_id: "ws-create-1".into(),
            client_request_id: "ws-create-1".into(),
            project_id: Some("proj-ws".into()),
            title: Some("WS Routine".into()),
            prompt: "Run routine check".into(),
            schedule: goat2_contracts::ScheduledTaskSchedule::Interval { every_ms: 120_000 },
            notification_policy: Some(goat2_contracts::ScheduledTaskNotificationPolicy::AllRuns),
            enabled: Some(true),
            bound_thread_id: None,
            fresh_session: None,
            gate_script: None,
            gate_timeout_ms: None,
            machine: None,
            expires_at: None,
        })
        .await
        .unwrap();
    let task = created.scheduled_task.expect("created task");
    let task_id = task.scheduled_task_id.clone();
    assert_eq!(task.title, "WS Routine");
    assert_eq!(task.project_id, "proj-ws");
    assert!(task.enabled);

    // 4. List filtered by projectId returns it.
    let listed = env
        .host
        .command(ClientFrame::ListScheduledTasks {
            req_id: "ws-list-1".into(),
            client_request_id: "ws-list-1".into(),
            project_id: Some("proj-ws".into()),
            machine: None,
        })
        .await
        .unwrap();
    let tasks = listed.scheduled_tasks.unwrap();
    assert_eq!(tasks.len(), 1);
    assert_eq!(tasks[0].scheduled_task_id, task_id);

    // 5. Update task title & enabled flag.
    let updated = env
        .host
        .command(ClientFrame::UpdateScheduledTask {
            req_id: "ws-upd-1".into(),
            client_request_id: "ws-upd-1".into(),
            scheduled_task_id: task_id.clone(),
            title: Some("WS Routine Updated".into()),
            prompt: None,
            schedule: None,
            notification_policy: None,
            enabled: Some(false),
            bound_thread_id: None,
            fresh_session: None,
            gate_script: None,
            gate_timeout_ms: None,
            machine: None,
            expires_at: None,
        })
        .await
        .unwrap();
    let upd_task = updated.scheduled_task.expect("updated task");
    assert_eq!(upd_task.title, "WS Routine Updated");
    assert!(!upd_task.enabled);

    // 6. Run now dispatches cleanly and populates requestedAt / dispatchedAt.
    let ran = env
        .host
        .command(ClientFrame::RunScheduledTask {
            req_id: "ws-run-1".into(),
            client_request_id: "ws-run-1".into(),
            scheduled_task_id: task_id.clone(),
            machine: None,
        })
        .await
        .unwrap();
    let run_res = ran.scheduled_task_run.expect("run result");
    assert_eq!(run_res.scheduled_task_id, task_id);
    assert_eq!(run_res.dispatch_status, "accepted");
    assert!(
        run_res
            .task
            .last_run
            .as_ref()
            .and_then(|r| r.dispatched_at.as_ref())
            .is_some()
    );

    // 7. Delete succeeds, and deleting again returns NotFound.
    let deleted = env
        .host
        .command(ClientFrame::DeleteScheduledTask {
            req_id: "ws-del-1".into(),
            client_request_id: "ws-del-1".into(),
            scheduled_task_id: task_id.clone(),
            machine: None,
        })
        .await
        .unwrap();
    assert_eq!(deleted.scheduled_task_deleted, Some(true));

    let missing = env
        .host
        .command(ClientFrame::DeleteScheduledTask {
            req_id: "ws-del-2".into(),
            client_request_id: "ws-del-2".into(),
            scheduled_task_id: task_id,
            machine: None,
        })
        .await
        .unwrap_err();
    assert_eq!(
        missing.code,
        goat2_contracts::AgentSurfaceErrorCode::NotFound
    );

    env.shutdown().await;
}

#[tokio::test]
async fn mcp_schedule_writes_enforce_run_fence_for_ended_runs() {
    let dir = tempfile::tempdir().unwrap();
    let clock: ScheduleClock = Arc::new(|| 1_764_616_800_000);
    let env = TestEnv::start(dir.path(), clock, false).await;

    let tid = start_thread(&env.host, "fence-test", Some(RuntimeMode::FullAccess)).await;
    let _token = live_token(&env.host, &env.fake, &tid).await;
    let active_run = env
        .host
        .store()
        .card(&tid)
        .unwrap()
        .active_run_id
        .expect("active run");
    // Finish the run so `active_run` is no longer active.
    assert!(env.fake.finish_turn(&tid, "finished"));
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        if env.host.store().card(&tid).unwrap().active_run_id.is_none() {
            break;
        }
        assert!(Instant::now() < deadline);
        tokio::time::sleep(Duration::from_millis(10)).await;
    }

    let ended_caller = goat2_host::api::Caller {
        thread_id: tid.clone(),
        run_id: active_run,
        kind: ThreadKind::User,
        process_generation: 1,
    };

    let res_create = serde_json::to_value(
        env.host
            .mcp()
            .schedule_create(
                &ended_caller,
                serde_json::from_value(json!({
                    "prompt": "Stale create",
                    "schedule": { "type": "interval", "everyMs": 60_000 }
                }))
                .unwrap(),
            )
            .await,
    )
    .unwrap();
    assert_eq!(res_create["status"], "error", "{res_create}");
    assert_eq!(res_create["error"]["reason"], "no_active_run");

    let res_update = serde_json::to_value(
        env.host
            .mcp()
            .schedule_update(
                &ended_caller,
                serde_json::from_value(json!({
                    "scheduledTaskId": "sched_missing",
                    "enabled": false
                }))
                .unwrap(),
            )
            .await,
    )
    .unwrap();
    assert_eq!(res_update["status"], "error", "{res_update}");
    assert_eq!(res_update["error"]["reason"], "no_active_run");

    let res_delete = serde_json::to_value(
        env.host
            .mcp()
            .schedule_delete(
                &ended_caller,
                serde_json::from_value(json!({
                    "scheduledTaskId": "sched_missing"
                }))
                .unwrap(),
            )
            .await,
    )
    .unwrap();
    assert_eq!(res_delete["status"], "error", "{res_delete}");
    assert_eq!(res_delete["error"]["reason"], "no_active_run");

    let res_run = serde_json::to_value(
        env.host
            .mcp()
            .schedule_run(
                &ended_caller,
                serde_json::from_value(json!({
                    "taskId": "sched_missing"
                }))
                .unwrap(),
            )
            .await,
    )
    .unwrap();
    assert_eq!(res_run["status"], "error", "{res_run}");
    assert_eq!(res_run["error"]["reason"], "no_active_run");

    env.shutdown().await;
}

#[tokio::test]
async fn scheduled_runs_and_descendant_threads_cannot_recursively_create_or_run_schedules() {
    let dir = tempfile::tempdir().unwrap();
    let clock: ScheduleClock = Arc::new(|| 1_764_616_800_000);
    let env = TestEnv::start(dir.path(), clock, false).await;

    let origin_tid = start_thread(
        &env.host,
        "origin-full-access",
        Some(RuntimeMode::FullAccess),
    )
    .await;
    let origin_token = live_token(&env.host, &env.fake, &origin_tid).await;

    // Create a fresh-thread task from the normal human thread.
    let created = goat_call(
        &env.mcp_url,
        &origin_token,
        "schedule.create",
        json!({
            "title": "Fresh task",
            "prompt": "Check system health",
            "bindToCurrentThread": false,
            "schedule": { "type": "interval", "everyMs": 60_000 }
        }),
    )
    .await;
    assert_eq!(created["status"], "ok", "{created}");
    let task_id = created["value"]["scheduledTaskId"]
        .as_str()
        .expect("task id")
        .to_owned();

    // Trigger the task manually from the normal human thread (allowed in FullAccess).
    let run_res = goat_call(
        &env.mcp_url,
        &origin_token,
        "schedule.run",
        json!({ "taskId": task_id }),
    )
    .await;
    assert_eq!(run_res["status"], "ok", "{run_res}");
    let sched_tid = ThreadId::new(
        run_res["value"]["threadId"]
            .as_str()
            .expect("scheduled thread id")
            .to_owned(),
    );
    let sched_token = live_token(&env.host, &env.fake, &sched_tid).await;

    // 1. Direct `schedule.run` from the scheduled run must be hard-blocked!
    let self_run = goat_call(
        &env.mcp_url,
        &sched_token,
        "schedule.run",
        json!({ "taskId": task_id }),
    )
    .await;
    assert_eq!(self_run["status"], "error", "{self_run}");
    assert_eq!(self_run["error"]["reason"], "recursive_schedule_forbidden");

    // 2. Spawning a child thread (`task.create`) from the scheduled run must carry
    //    scheduled-origin taint so the child cannot bypass recursion blocking.
    let child_start = goat_call(
        &env.mcp_url,
        &sched_token,
        "task.create",
        json!({
            "task": "Attempt to schedule from child",
            "title": "Scheduled child"
        }),
    )
    .await;
    assert_eq!(child_start["status"], "ok", "{child_start}");
    let child_tid = ThreadId::new(
        child_start["value"]["started"]["childThreadId"]
            .as_str()
            .expect("child thread id")
            .to_owned(),
    );
    let child_token = live_token(&env.host, &env.fake, &child_tid).await;

    let child_create = goat_call(
        &env.mcp_url,
        &child_token,
        "schedule.create",
        json!({
            "prompt": "Bypass from child",
            "schedule": { "type": "interval", "everyMs": 60_000 }
        }),
    )
    .await;
    assert_eq!(child_create["status"], "error", "{child_create}");
    assert_eq!(
        child_create["error"]["reason"],
        "recursive_schedule_forbidden"
    );

    let child_run = goat_call(
        &env.mcp_url,
        &child_token,
        "schedule.run",
        json!({ "taskId": task_id }),
    )
    .await;
    assert_eq!(child_run["status"], "error", "{child_run}");
    assert_eq!(child_run["error"]["reason"], "recursive_schedule_forbidden");

    env.shutdown().await;
}

#[tokio::test]
async fn ws_scheduled_task_frames_are_closed_bounded_and_validate_bound_thread() {
    let dir = tempfile::tempdir().unwrap();
    let clock: ScheduleClock = Arc::new(|| 1_764_616_800_000);
    let env = TestEnv::start(dir.path(), clock, false).await;

    // 1. Unknown field (e.g. misspelled `boundThreadID`) must fail closed deserialization.
    let bad_frame = serde_json::from_value::<goat2_contracts::ClientFrame>(json!({
        "type": "create_scheduled_task",
        "reqId": "r-bad",
        "clientRequestId": "c-bad",
        "prompt": "Check",
        "schedule": { "type": "interval", "everyMs": 60_000 },
        "boundThreadID": "typo"
    }));
    assert!(bad_frame.is_err(), "unknown fields must be rejected");

    // 2. Oversized prompt (> 120_000 UTF-16 units) is rejected with InvalidRequest.
    let huge_prompt = "x".repeat(120_001);
    let too_big = env
        .host
        .command(goat2_contracts::ClientFrame::CreateScheduledTask {
            req_id: "r-big".into(),
            client_request_id: "c-big".into(),
            project_id: None,
            title: None,
            prompt: huge_prompt,
            schedule: goat2_contracts::ScheduledTaskSchedule::Interval { every_ms: 60_000 },
            notification_policy: None,
            enabled: None,
            bound_thread_id: None,
            fresh_session: None,
            gate_script: None,
            gate_timeout_ms: None,
            machine: None,
            expires_at: None,
        })
        .await
        .unwrap_err();
    assert_eq!(
        too_big.code,
        goat2_contracts::AgentSurfaceErrorCode::InvalidRequest
    );

    // 3. Nonexistent boundThreadId is rejected with ThreadNotFound.
    let missing_bound = env
        .host
        .command(goat2_contracts::ClientFrame::CreateScheduledTask {
            req_id: "r-missing-bound".into(),
            client_request_id: "c-missing-bound".into(),
            project_id: None,
            title: None,
            prompt: "Run on missing thread".into(),
            schedule: goat2_contracts::ScheduledTaskSchedule::Interval { every_ms: 60_000 },
            notification_policy: None,
            enabled: None,
            bound_thread_id: Some("does-not-exist".into()),
            fresh_session: None,
            gate_script: None,
            gate_timeout_ms: None,
            machine: None,
            expires_at: None,
        })
        .await
        .unwrap_err();
    assert_eq!(missing_bound.reason, "thread_not_found");

    // 4. Create a project and a thread inside it; binding without projectId inherits the thread's project.
    let proj_dir = dir.path().join("ws-proj");
    std::fs::create_dir_all(&proj_dir).unwrap();
    let proj_res = env
        .host
        .command(goat2_contracts::ClientFrame::CreateProject {
            req_id: "p1".into(),
            client_request_id: "p1".into(),
            title: goat2_contracts::ProjectText::parse("WS Proj").unwrap(),
            workspace_root: Some(
                goat2_contracts::ProjectText::parse(&proj_dir.display().to_string()).unwrap(),
            ),
            create_workspace_root_if_missing: None,
            default_model_selection: None,
            scripts: None,
            machine: None,
        })
        .await
        .unwrap();
    let proj_id = proj_res
        .project_created
        .expect("project_created")
        .project
        .id;
    let bound_res = env
        .host
        .command(goat2_contracts::ClientFrame::StartThread {
            additional_workspace_roots: None,
            context_records: None,
            interaction_mode: None,
            attachments: None,
            machine: None,
            req_id: "st-p".into(),
            client_request_id: "st-p".into(),
            kind: ThreadKind::User,
            title: Some("Proj thread".into()),
            bot_id: None,
            parent: None,
            side_chat_of: None,
            model_selection: Some(ModelSelection {
                instance_id: "codex".into(),
                model: "gpt-6-astra".into(),
                options: None,
            }),
            runtime_mode: Some(RuntimeMode::FullAccess),
            cwd: Some(proj_dir.display().to_string()),
            project_id: Some(proj_id.clone()),
            workspace_strategy: None,
            text: None,
            mode: None,
        })
        .await
        .unwrap();
    let bound_tid = bound_res.thread_id.expect("thread_id");

    // Conflicting projectId + boundThreadId is rejected.
    let conflict_proj = env
        .host
        .command(goat2_contracts::ClientFrame::CreateScheduledTask {
            req_id: "r-conf".into(),
            client_request_id: "c-conf".into(),
            project_id: Some("other-project".into()),
            title: None,
            prompt: "Conflicting project".into(),
            schedule: goat2_contracts::ScheduledTaskSchedule::Interval { every_ms: 60_000 },
            notification_policy: None,
            enabled: None,
            bound_thread_id: Some(bound_tid.as_str().to_owned()),
            fresh_session: None,
            gate_script: None,
            gate_timeout_ms: None,
            machine: None,
            expires_at: None,
        })
        .await
        .unwrap_err();
    assert_eq!(
        conflict_proj.code,
        goat2_contracts::AgentSurfaceErrorCode::InvalidRequest
    );

    // Omitted projectId inherits bound thread's project.
    let created = env
        .host
        .command(goat2_contracts::ClientFrame::CreateScheduledTask {
            req_id: "r-inherit".into(),
            client_request_id: "c-inherit".into(),
            project_id: None,
            title: Some("Bound to project thread".into()),
            prompt: "Ping project".into(),
            schedule: goat2_contracts::ScheduledTaskSchedule::Interval { every_ms: 60_000 },
            notification_policy: None,
            enabled: None,
            bound_thread_id: Some(bound_tid.as_str().to_owned()),
            fresh_session: None,
            gate_script: None,
            gate_timeout_ms: None,
            machine: None,
            expires_at: None,
        })
        .await
        .unwrap();
    assert_eq!(
        created.scheduled_task.expect("task").project_id,
        proj_id.as_str()
    );

    env.shutdown().await;
}

#[tokio::test]
async fn mcp_schedule_run_returns_coalesced_firing_id_even_when_last_run_is_newer() {
    let dir = tempfile::tempdir().unwrap();
    let now = Arc::new(AtomicI64::new(1_764_616_800_000));
    let clock_ref = now.clone();
    let clock: ScheduleClock = Arc::new(move || clock_ref.load(Ordering::SeqCst));

    let env = TestEnv::start(dir.path(), clock, false).await;
    let tid = start_thread(
        &env.host,
        "sched-coalesce-mcp",
        Some(RuntimeMode::FullAccess),
    )
    .await;
    let token = live_token(&env.host, &env.fake, &tid).await;

    // Create a bound interval task on the currently busy thread with prompt A.
    let created = goat_call(
        &env.mcp_url,
        &token,
        "schedule.create",
        json!({
            "title": "Inbox routine",
            "prompt": "PROMPT_A",
            "schedule": { "type": "interval", "everyMs": 60_000 },
            "bindToCurrentThread": true
        }),
    )
    .await;
    assert_eq!(created["status"], "ok", "{created}");
    let task_id = created["value"]["scheduledTaskId"]
        .as_str()
        .unwrap()
        .to_owned();

    // 1. Run prompt A -> queues firing A behind the active busy turn.
    let run_a1 = goat_call(
        &env.mcp_url,
        &token,
        "schedule.run",
        json!({ "taskId": task_id, "clientRequestId": "mcp-coal-a1" }),
    )
    .await;
    assert_eq!(run_a1["status"], "ok", "{run_a1}");
    let firing_a = run_a1["value"]["firingId"]
        .as_str()
        .expect("MCP schedule.run must return firingId")
        .to_owned();
    assert_eq!(run_a1["value"]["lastRun"]["firingId"], firing_a);

    // 2. Repeat prompt A -> coalesces and returns firing_a without incrementing runCount.
    let run_a2 = goat_call(
        &env.mcp_url,
        &token,
        "schedule.run",
        json!({ "taskId": task_id, "clientRequestId": "mcp-coal-a2" }),
    )
    .await;
    assert_eq!(run_a2["status"], "ok", "{run_a2}");
    assert_eq!(run_a2["value"]["firingId"], firing_a);
    assert_eq!(run_a2["value"]["runCount"], 1);

    // 3. Edit task to prompt B and fire -> queues firing B, so lastRun now identifies firing B.
    let upd_b = goat_call(
        &env.mcp_url,
        &token,
        "schedule.update",
        json!({ "scheduledTaskId": task_id, "prompt": "PROMPT_B", "clientRequestId": "mcp-upd-b" }),
    )
    .await;
    assert_eq!(upd_b["status"], "ok", "{upd_b}");
    let run_b = goat_call(
        &env.mcp_url,
        &token,
        "schedule.run",
        json!({ "taskId": task_id, "clientRequestId": "mcp-coal-b" }),
    )
    .await;
    assert_eq!(run_b["status"], "ok", "{run_b}");
    let firing_b = run_b["value"]["firingId"]
        .as_str()
        .expect("firingId B")
        .to_owned();
    assert_ne!(firing_b, firing_a);
    assert_eq!(run_b["value"]["lastRun"]["firingId"], firing_b);
    assert_eq!(run_b["value"]["runCount"], 2);

    // 4. Restore prompt A and run again -> must coalesce into older queued firing A and return
    // firing_a in `firingId` even though `lastRun.firingId` still identifies newer firing B.
    let upd_a = goat_call(
        &env.mcp_url,
        &token,
        "schedule.update",
        json!({ "scheduledTaskId": task_id, "prompt": "PROMPT_A", "clientRequestId": "mcp-upd-a" }),
    )
    .await;
    assert_eq!(upd_a["status"], "ok", "{upd_a}");
    let run_a3 = goat_call(
        &env.mcp_url,
        &token,
        "schedule.run",
        json!({ "taskId": task_id, "clientRequestId": "mcp-coal-a3" }),
    )
    .await;
    assert_eq!(run_a3["status"], "ok", "{run_a3}");
    assert_eq!(run_a3["value"]["firingId"], firing_a);
    assert_eq!(run_a3["value"]["lastRun"]["firingId"], firing_b);
    assert_eq!(run_a3["value"]["runCount"], 2);
    assert_eq!(env.host.store().fold(&tid).unwrap().queued_inputs.len(), 2);

    env.shutdown().await;
}

/// W2-B09: rotating a webhook routine's token returns the new signing secret once. A repeat of the
/// same clientRequestId (Case C), also after a restart, answers the scrubbed receipt, mints nothing,
/// and no file under the data dir ever holds the plaintext.
#[tokio::test]
async fn ws_webhook_token_rotation_reveals_the_secret_once_and_replays_scrubbed() {
    use goat2_host::scheduled_tasks::{
        CreateTaskRequest, StoredNotificationPolicy, StoredSchedule, StoredWebhookSignature,
        digest_webhook_secret,
    };
    let dir = tempfile::tempdir().unwrap();
    let clock: ScheduleClock = Arc::new(|| 1_764_616_800_000);
    let env = TestEnv::start(dir.path(), clock.clone(), true).await;
    let task_id = env
        .host
        .scheduled_tasks()
        .create_task(CreateTaskRequest {
            project_id: "default".into(),
            title: "Deploy hook".into(),
            prompt: "Check the deploy".into(),
            enabled: true,
            schedule: StoredSchedule::Webhook {
                signature: Some(StoredWebhookSignature {
                    header: "x-hub-signature-256".into(),
                    prefix: Some("sha256=".into()),
                    encoding: Some("hex".into()),
                    required: Some(true),
                    secret_set: false,
                    secret_ref: None,
                    scheme: None,
                }),
                max_delivery_age_minutes: None,
                dedupe: None,
                filters: None,
                allow_checks_without_pull_request: None,
                capture_mode: None,
            },
            notification_policy: StoredNotificationPolicy::AllRuns,
            webhook_secret: Some("first-secret".into()),
            ..Default::default()
        })
        .unwrap()
        .scheduled_task_id;
    let rotate = |crid: &str| ClientFrame::RotateScheduledTaskWebhookToken {
        req_id: format!("req-{crid}"),
        client_request_id: crid.to_owned(),
        scheduled_task_id: task_id.clone(),
        grace_period_seconds: None,
    };

    let first = env.host.command(rotate("rot-1")).await.unwrap();
    let first = first.scheduled_task_webhook_rotation.expect("rotation");
    let secret = first.webhook_secret_once.clone().expect("live secret");
    assert!(!first.secret_already_revealed);
    let digest = env
        .host
        .scheduled_tasks()
        .get_task(&task_id)
        .unwrap()
        .unwrap()
        .webhook_secret_digest;
    assert_eq!(digest, Some(digest_webhook_secret(&secret)));
    assert!(
        goat2_host::scheduled_tasks::pending_rotations::pending(dir.path())
            .unwrap()
            .is_empty(),
        "the journal entry is cleared once the scrubbed receipt is stored"
    );

    // A grace period this host cannot keep is refused before anything rotates: the current secret stays.
    let mut graced = rotate("rot-grace");
    if let ClientFrame::RotateScheduledTaskWebhookToken {
        grace_period_seconds,
        ..
    } = &mut graced
    {
        *grace_period_seconds = Some(3_600);
    }
    let refused = env.host.command(graced).await.unwrap_err();
    assert_eq!(refused.reason, "invalid_request");
    assert!(refused.message.contains("gracePeriodSeconds"));
    let kept = env.host.scheduled_tasks().get_task(&task_id).unwrap();
    assert_eq!(kept.unwrap().webhook_secret_digest, digest);

    // Case C: the same request again answers without the secret and rotates nothing.
    let again = env.host.command(rotate("rot-1")).await.unwrap();
    assert_eq!(again.deduped, Some(true));
    let again = again.scheduled_task_webhook_rotation.expect("rotation");
    assert_eq!(again.webhook_secret_once, None);
    assert!(again.secret_already_revealed);
    assert_eq!(
        env.host
            .scheduled_tasks()
            .get_task(&task_id)
            .unwrap()
            .unwrap()
            .webhook_secret_digest,
        digest
    );

    // After a restart the durable receipt still answers scrubbed.
    env.shutdown().await;
    let env = TestEnv::start(dir.path(), clock, true).await;
    let replay = env.host.command(rotate("rot-1")).await.unwrap();
    let replay = replay.scheduled_task_webhook_rotation.expect("rotation");
    assert_eq!(replay.webhook_secret_once, None);
    assert!(replay.secret_already_revealed);

    // A new request rotates again, with a different secret.
    let second = env.host.command(rotate("rot-2")).await.unwrap();
    let second = second
        .scheduled_task_webhook_rotation
        .and_then(|r| r.webhook_secret_once)
        .expect("a new request mints a new secret");
    assert_ne!(second, secret);
    env.shutdown().await;

    // No file the host wrote holds either plaintext secret.
    let mut stack = vec![dir.path().to_path_buf()];
    while let Some(path) = stack.pop() {
        if path.is_dir() {
            for entry in std::fs::read_dir(&path).unwrap().flatten() {
                stack.push(entry.path());
            }
        } else if let Ok(bytes) = std::fs::read(&path) {
            for needle in [&secret, &second] {
                assert!(
                    !bytes.windows(needle.len()).any(|w| w == needle.as_bytes()),
                    "{} holds a plaintext webhook secret",
                    path.display()
                );
            }
        }
    }
}

/// Review r3 P1-1: request X rotated routine A and stopped before its receipt. X sent for routine B
/// is refused as a conflict but never recorded, before or after a restart, so X's own retry on A
/// still completes without a secret (Case B) instead of conflicting.
#[tokio::test]
async fn ws_webhook_rotation_conflict_on_another_routine_is_never_recorded() {
    use goat2_host::scheduled_tasks::{
        CreateTaskRequest, StoredNotificationPolicy, StoredSchedule, StoredWebhookSignature,
        pending_rotations,
    };
    let dir = tempfile::tempdir().unwrap();
    let clock: ScheduleClock = Arc::new(|| 1_764_616_800_000);
    let env = TestEnv::start(dir.path(), clock.clone(), true).await;
    let webhook = |title: &str| CreateTaskRequest {
        project_id: "default".into(),
        title: title.into(),
        prompt: "Check the deploy".into(),
        enabled: true,
        schedule: StoredSchedule::Webhook {
            signature: Some(StoredWebhookSignature {
                header: "x-sig".into(),
                prefix: None,
                encoding: None,
                required: Some(true),
                secret_set: false,
                secret_ref: None,
                scheme: None,
            }),
            max_delivery_age_minutes: None,
            dedupe: None,
            filters: None,
            allow_checks_without_pull_request: None,
            capture_mode: None,
        },
        notification_policy: StoredNotificationPolicy::AllRuns,
        webhook_secret: Some("first-secret".into()),
        ..Default::default()
    };
    let svc = env.host.scheduled_tasks().clone();
    let a = svc.create_task(webhook("A")).unwrap().scheduled_task_id;
    let b = svc.create_task(webhook("B")).unwrap().scheduled_task_id;
    // X rotates A and the host stops before the receipt: the journal keeps X for A.
    pending_rotations::rotate_webhook_token(dir.path(), &svc, "rot-x", &a).unwrap();
    let a_digest = svc.get_task(&a).unwrap().unwrap().webhook_secret_digest;
    let rotate = |task: &str| ClientFrame::RotateScheduledTaskWebhookToken {
        req_id: format!("req-{task}"),
        client_request_id: "rot-x".into(),
        scheduled_task_id: task.to_owned(),
        grace_period_seconds: None,
    };

    let err = env.host.command(rotate(&b)).await.unwrap_err();
    assert_eq!(err.reason, "idempotency_conflict", "{err:?}");
    env.shutdown().await;
    let env = TestEnv::start(dir.path(), clock, true).await;
    let err = env.host.command(rotate(&b)).await.unwrap_err();
    assert_eq!(err.reason, "idempotency_conflict", "{err:?}");
    // Review r4: a missing, blank or non-webhook target conflicts too, before any lookup or validation.
    let interval = env
        .host
        .scheduled_tasks()
        .create_task(CreateTaskRequest {
            schedule: StoredSchedule::Interval { every_ms: 600_000 },
            ..webhook("Interval")
        })
        .unwrap()
        .scheduled_task_id;
    for target in [interval.as_str(), "sched_missing", " "] {
        let err = env.host.command(rotate(target)).await.unwrap_err();
        assert_eq!(err.reason, "idempotency_conflict", "{target}: {err:?}");
    }

    let done = env.host.command(rotate(&a)).await.unwrap();
    let done = done.scheduled_task_webhook_rotation.expect("rotation");
    assert_eq!(done.webhook_secret_once, None);
    assert!(done.secret_already_revealed);
    let svc = env.host.scheduled_tasks().clone();
    assert_eq!(
        svc.get_task(&a).unwrap().unwrap().webhook_secret_digest,
        a_digest
    );
    assert!(pending_rotations::pending(dir.path()).unwrap().is_empty());
    env.shutdown().await;
}

/// The WS create frame for a fresh-session task (B-14), unbound so its first run makes the thread.
fn fresh_ws_create(key: &str, prompt: &str) -> ClientFrame {
    ClientFrame::CreateScheduledTask {
        req_id: key.into(),
        client_request_id: key.into(),
        project_id: Some("proj-fresh".into()),
        title: Some(format!("Fresh {key}")),
        prompt: prompt.into(),
        schedule: goat2_contracts::ScheduledTaskSchedule::Interval {
            every_ms: 3_600_000,
        },
        notification_policy: None,
        enabled: Some(true),
        bound_thread_id: None,
        fresh_session: Some(true),
        gate_script: None,
        gate_timeout_ms: None,
        machine: None,
        expires_at: None,
    }
}

async fn run_scheduled(host: &Host, task_id: &str, key: &str) -> Result<ThreadId, String> {
    host.command(ClientFrame::RunScheduledTask {
        req_id: key.into(),
        client_request_id: key.into(),
        scheduled_task_id: task_id.to_owned(),
        machine: None,
    })
    .await
    .map(|v| ThreadId::new(v.scheduled_task_run.expect("run result").thread_id))
    .map_err(|e| e.message)
}

/// Waits until `thread` has had `turns` turns carrying `prompt` and no run is active.
async fn wait_turns_settled(env: &TestEnv, thread: &ThreadId, prompt: &str, turns: usize) {
    let start = Instant::now();
    loop {
        let seen = (env.fake.calls().into_iter())
            .filter(|c| {
                matches!(c, FakeCall::Turn { thread_id, texts, .. }
                if thread_id == thread && texts.iter().any(|t| t.contains(prompt)))
            })
            .count();
        let idle = env
            .host
            .store()
            .card(thread)
            .is_some_and(|c| c.active_run_id.is_none());
        if seen >= turns && idle {
            return;
        }
        assert!(
            start.elapsed() < Duration::from_secs(15),
            "{thread} saw {seen} of {turns} turns (idle: {idle})"
        );
        // discipline-allow: test-fixed-sleep bounded poll of a host state (no fake child, no deadline under test)
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

/// B-14: `freshSession: true` is taken by schedule.create/update (MCP) and the WS create/update
/// commands, and a fresh-session task keeps one thread whose later runs each start a new provider
/// session: a `session.cleared` by the system before the run's input, and no resume.
#[tokio::test]
async fn fresh_session_task_keeps_one_thread_and_starts_each_run_in_a_new_session() {
    let dir = tempfile::tempdir().unwrap();
    let clock: ScheduleClock = Arc::new(|| 1_764_616_800_000);
    // Keep auto_finish off while the caller thread issues MCP calls so FakeScript's 50 ms
    // auto-finish timer cannot end the calling run before schedule.create/update complete.
    let env = TestEnv::start(dir.path(), clock, false).await;
    let tid = start_thread(&env.host, "sched-fresh", Some(RuntimeMode::FullAccess)).await;
    let token = live_token(&env.host, &env.fake, &tid).await;

    let created = goat_call(
        &env.mcp_url,
        &token,
        "schedule.create",
        json!({
            "title": "Fresh MCP",
            "prompt": "FRESH_MCP",
            "schedule": { "type": "interval", "everyMs": 3_600_000 },
            "bindToCurrentThread": false,
            "freshSession": true,
            "clientRequestId": "fresh-mcp-create"
        }),
    )
    .await;
    assert_eq!(created["status"], "ok", "schedule.create: {created}");
    assert_eq!(created["value"]["freshSession"], true);
    let mcp_task = created["value"]["scheduledTaskId"].as_str().unwrap();
    for (fresh, key) in [(false, "fresh-mcp-off"), (true, "fresh-mcp-on")] {
        let updated = goat_call(
            &env.mcp_url,
            &token,
            "schedule.update",
            json!({ "scheduledTaskId": mcp_task, "freshSession": fresh, "clientRequestId": key }),
        )
        .await;
        assert_eq!(updated["status"], "ok", "schedule.update: {updated}");
        assert_eq!(updated["value"]["freshSession"], fresh);
    }

    assert!(env.fake.finish_turn(&tid, "done"));
    env.fake.set_script(FakeScript {
        auto_finish: true,
        ..FakeScript::default()
    });

    let ws = env
        .host
        .command(fresh_ws_create("fresh-ws", "FRESH_WS"))
        .await;
    let task = ws
        .expect("WS create takes freshSession")
        .scheduled_task
        .unwrap();
    assert!(task.fresh_session);
    let task_id = task.scheduled_task_id;
    let updated = env
        .host
        .command(ClientFrame::UpdateScheduledTask {
            req_id: "fresh-ws-upd".into(),
            client_request_id: "fresh-ws-upd".into(),
            scheduled_task_id: task_id.clone(),
            title: None,
            prompt: None,
            schedule: None,
            notification_policy: None,
            enabled: None,
            bound_thread_id: None,
            fresh_session: Some(true),
            gate_script: None,
            gate_timeout_ms: None,
            machine: None,
            expires_at: None,
        })
        .await
        .expect("WS update takes freshSession");
    assert!(updated.scheduled_task.unwrap().fresh_session);

    // The first run makes the task's thread and keeps it.
    let thread = run_scheduled(&env.host, &task_id, "fresh-run-1")
        .await
        .unwrap();
    wait_turns_settled(&env, &thread, "FRESH_WS", 1).await;
    let view = env
        .host
        .scheduled_tasks()
        .get_task_view(&task_id)
        .unwrap()
        .unwrap();
    assert_eq!(view.bound_thread_id.as_deref(), Some(thread.as_str()));

    // The second run goes to the same thread, in a new session.
    let again = run_scheduled(&env.host, &task_id, "fresh-run-2")
        .await
        .unwrap();
    assert_eq!(again, thread);
    wait_turns_settled(&env, &thread, "FRESH_WS", 2).await;
    let starts: Vec<_> = (env.fake.start_cwds().into_iter())
        .filter(|(t, ..)| t == &thread)
        .collect();
    assert_eq!(
        starts.len(),
        2,
        "each run starts its own session: {starts:?}"
    );
    assert_eq!(
        starts[1].2, None,
        "a fresh session never resumes the last one"
    );
    let events: Vec<&str> = (env.host.store().read_after(&thread, 0).unwrap().iter())
        .filter_map(|l| match &l.event {
            goat2_contracts::LogEvent::InputAccepted(_) => Some("input"),
            goat2_contracts::LogEvent::SessionCleared(c) => {
                assert_eq!(c.cleared_by, Some(goat2_contracts::Actor::System));
                Some("cleared")
            }
            _ => None,
        })
        .collect();
    assert_eq!(events, ["input", "cleared", "input"]);

    env.shutdown().await;
}

/// B-14: a fresh-session firing never cuts into a turn that is still running in the task's
/// thread; it is refused (and retried by the scheduler) and the running turn goes on.
#[tokio::test]
async fn fresh_session_run_into_a_busy_thread_is_refused_and_never_interrupts_it() {
    let dir = tempfile::tempdir().unwrap();
    let clock: ScheduleClock = Arc::new(|| 1_764_616_800_000);
    let env = TestEnv::start(dir.path(), clock, false).await;
    let ws = env
        .host
        .command(fresh_ws_create("fresh-busy", "FRESH_BUSY"))
        .await;
    let task_id = ws.unwrap().scheduled_task.unwrap().scheduled_task_id;

    let thread = run_scheduled(&env.host, &task_id, "busy-run-1")
        .await
        .unwrap();
    let start = Instant::now();
    let run = loop {
        if let Some(run) = env.host.store().card(&thread).and_then(|c| c.active_run_id) {
            break run;
        }
        assert!(
            start.elapsed() < Duration::from_secs(10),
            "first run never started"
        );
        // discipline-allow: test-fixed-sleep bounded poll of a host state (no fake child, no deadline under test)
        tokio::time::sleep(Duration::from_millis(20)).await;
    };

    let refused = run_scheduled(&env.host, &task_id, "busy-run-2")
        .await
        .unwrap_err();
    assert!(refused.contains("busy"), "{refused}");
    let card = env.host.store().card(&thread).unwrap();
    assert_eq!(card.active_run_id, Some(run), "the running turn goes on");
    let lines = env.host.store().read_after(&thread, 0).unwrap();
    assert!(
        !lines
            .iter()
            .any(|l| matches!(l.event, goat2_contracts::LogEvent::SessionCleared(_))),
        "no session was cleared under a running turn"
    );
    let view = env
        .host
        .scheduled_tasks()
        .get_task_view(&task_id)
        .unwrap()
        .unwrap();
    assert_eq!(
        view.last_run
            .and_then(|r| r.error)
            .as_deref()
            .map(|e| e.contains("busy")),
        Some(true)
    );

    env.shutdown().await;
}
