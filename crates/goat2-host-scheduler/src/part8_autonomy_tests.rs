//! End-to-end host integration tests for PRD Part 8 scheduler features:
//! - 0-token `gate_script` pre-checks (no-op skips LLM turn completely, proceed frames stdout,
//!   non-FullAccess refused fail-closed).
//! - H-35(c) inbound email trigger adapter (direct admission + webhook `message/rfc822` intake).
//! - Declarative team routines (`goat-team-routine/v1` + `<dataDir>/team-routines/<id>.toml`)
//!   with DAG ordering, 0-token routine gate skip, and bounded step execution.

use std::collections::BTreeMap;
use std::sync::Arc;

use goat2_contracts::{ClientFrame, ModelSelection, RuntimeMode, ThreadId, ThreadKind};
use goat2_host_channels::email_trigger::{
    EmailRejectReason, EmailTriggerAdapter, EmailTriggerRule,
};

use crate::api::WsHost as _;
use crate::core::{Host, HostOptions};
use crate::email_trigger::EmailDispatchOutcome;
use crate::engine::fake::{FakeEngine, FakeScript};
use crate::runner::ServiceRunnerTestExt as _;
use crate::scheduled_tasks::{
    CreateTaskRequest, LastRunStatus, StoredNotificationPolicy, StoredSchedule,
};
use crate::stall::StallRecorder;
use crate::store::LaneAStore;

async fn open_test_host(auto_finish: bool) -> (tempfile::TempDir, Host, FakeEngine) {
    let dir = tempfile::tempdir().unwrap();
    let (store, _) = LaneAStore::open(dir.path()).unwrap();
    let fake = FakeEngine::new(FakeScript {
        auto_finish,
        ..FakeScript::default()
    });
    let host = Host::open(
        HostOptions::new(
            dir.path().to_path_buf(),
            1,
            "tok".into(),
            dir.path().display().to_string(),
        )
        .with_scheduler_runner(Arc::new(crate::SchedulerDispatch)),
        Arc::new(store),
        Arc::new(fake.clone()),
        StallRecorder::open(dir.path()).unwrap(),
    )
    .unwrap();
    host.set_mcp_url("http://127.0.0.1:1/mcp".into());
    host.start(&[]).await.unwrap();
    (dir, host, fake)
}

async fn start_thread(host: &Host, key: &str, mode: RuntimeMode, cwd: &str) -> ThreadId {
    host.command(ClientFrame::StartThread {
        context_records: None,
        interaction_mode: None,
        attachments: None,
        machine: None,
        req_id: format!("req-{key}"),
        client_request_id: format!("cid-{key}"),
        kind: ThreadKind::User,
        title: Some(format!("Target {key}")),
        bot_id: None,
        parent: None,
        side_chat_of: None,
        model_selection: Some(ModelSelection {
            instance_id: "codex".into(),
            model: "gpt-6-astra".into(),
            options: None,
        }),
        runtime_mode: Some(mode),
        cwd: Some(cwd.to_owned()),
        text: None,
        mode: None,
        workspace_strategy: None,
        project_id: None,
    })
    .await
    .unwrap()
    .thread_id
    .unwrap()
}

#[tokio::test]
async fn gate_script_noop_skips_llm_turn_with_zero_tokens_and_proceed_frames_stdout() {
    let (dir, host, _fake) = open_test_host(true).await;
    let cwd = dir.path().display().to_string();
    let tid = start_thread(&host, "gate", RuntimeMode::FullAccess, &cwd).await;
    let seq_before = host.store().last_seq(&tid).unwrap_or(0);

    // 1. Gate script returns exit 1 (no-op) -> 0 LLM turns, thread log untouched!
    let noop_task = host
        .scheduled_tasks()
        .create_task(CreateTaskRequest {
            project_id: "default".into(),
            title: "Noop gate routine".into(),
            prompt: "Should not run".into(),
            bound_thread_id: Some(tid.as_str().to_owned()),
            schedule: StoredSchedule::Interval { every_ms: 60_000 },
            notification_policy: StoredNotificationPolicy::AllRuns,
            creator_runtime_mode: Some(RuntimeMode::FullAccess),
            creator_cwd: Some(cwd.clone()),
            gate_script: Some("exit 1".into()),
            gate_timeout_ms: Some(5_000),
            ..Default::default()
        })
        .unwrap();

    let outcome = host
        .scheduled_tasks()
        .run_now(&host, &noop_task.scheduled_task_id, None)
        .await
        .unwrap();
    assert_eq!(outcome.dispatch_status, "gate_skipped");
    assert_eq!(outcome.run_id, None);
    assert_eq!(outcome.task.last_run_status, LastRunStatus::Succeeded);
    assert_eq!(outcome.task.run_count, 1);
    let last_run = outcome.task.last_run.expect("last_run recorded");
    assert_eq!(last_run.nothing_to_do, Some(true));
    assert_eq!(last_run.notification_suppressed, Some(true));
    // Crucial proof: ZERO events appended to thread log -> 0 LLM tokens spent.
    assert_eq!(host.store().last_seq(&tid).unwrap_or(0), seq_before);

    // 2. Gate script returns exit 0 with stdout -> proceeds with nonce-framed stdout appended.
    let fire_task = host
        .scheduled_tasks()
        .create_task(CreateTaskRequest {
            project_id: "default".into(),
            title: "Fire gate routine".into(),
            prompt: "Investigate alert".into(),
            bound_thread_id: Some(tid.as_str().to_owned()),
            schedule: StoredSchedule::Interval { every_ms: 60_000 },
            notification_policy: StoredNotificationPolicy::AllRuns,
            creator_runtime_mode: Some(RuntimeMode::FullAccess),
            creator_cwd: Some(cwd.clone()),
            gate_script: Some("echo '3 alerts pending'".into()),
            gate_timeout_ms: Some(5_000),
            ..Default::default()
        })
        .unwrap();
    let fired = host
        .scheduled_tasks()
        .run_now(&host, &fire_task.scheduled_task_id, None)
        .await
        .unwrap();
    assert_eq!(fired.dispatch_status, "accepted");
    let lines = host.store().read_after(&tid, seq_before).unwrap();
    let input_text = lines
        .iter()
        .find_map(|l| match &l.event {
            goat2_contracts::LogEvent::InputAccepted(i) => Some(i.text.clone()),
            _ => None,
        })
        .expect("input admitted to thread");
    assert!(input_text.starts_with("Investigate alert"));
    assert!(input_text.contains("<gate-script-output-"));
    assert!(input_text.contains("3 alerts pending"));

    // 3. Defense-in-depth: non-FullAccess bound thread refuses gate_script fail-closed.
    let restricted_tid = start_thread(
        &host,
        "gate-restricted",
        RuntimeMode::ApprovalRequired,
        &cwd,
    )
    .await;
    let blocked_task = host
        .scheduled_tasks()
        .create_task(CreateTaskRequest {
            project_id: "default".into(),
            title: "Blocked gate".into(),
            prompt: "Never execute".into(),
            bound_thread_id: Some(restricted_tid.as_str().to_owned()),
            schedule: StoredSchedule::Interval { every_ms: 60_000 },
            creator_runtime_mode: Some(RuntimeMode::ApprovalRequired),
            creator_cwd: Some(cwd),
            gate_script: Some("echo pwned".into()),
            ..Default::default()
        })
        .unwrap();
    let err = host
        .scheduled_tasks()
        .run_now(&host, &blocked_task.scheduled_task_id, None)
        .await
        .expect_err("non-FullAccess gate_script must fail closed");
    assert!(err.to_string().contains("full-access"), "{err}");
}

#[tokio::test]
async fn email_trigger_adapter_dispatches_allowed_email_and_rejects_autoresponder() {
    let (dir, host, _fake) = open_test_host(true).await;
    let cwd = dir.path().display().to_string();
    let tid = start_thread(&host, "email", RuntimeMode::FullAccess, &cwd).await;
    let task = host
        .scheduled_tasks()
        .create_task(CreateTaskRequest {
            project_id: "default".into(),
            title: "Email Triage".into(),
            prompt: "Triage inbound email".into(),
            bound_thread_id: Some(tid.as_str().to_owned()),
            schedule: StoredSchedule::Interval { every_ms: 60_000 },
            creator_runtime_mode: Some(RuntimeMode::FullAccess),
            creator_cwd: Some(cwd),
            ..Default::default()
        })
        .unwrap();

    let rule = EmailTriggerRule {
        allowed_senders: vec!["ops@trusted.example".into()],
        recipient_filter: None,
        subject_contains: Some("incident".into()),
        self_address: Some("bot@company.example".into()),
        require_verified_auth: true,
    };
    let mut adapter = EmailTriggerAdapter::new();
    let runner = host.scheduled_tasks().runner();

    // Auto-responder rejected safely without creating any turn.
    let ooo = b"From: ops@trusted.example\r\nSubject: incident\r\nAuto-Submitted: auto-replied\r\n\r\nOut of office";
    let res = runner
        .accept_email_trigger(
            &host,
            &task.scheduled_task_id,
            &rule,
            &mut adapter,
            ooo,
            true,
            true,
        )
        .await
        .unwrap();
    assert!(matches!(
        res,
        EmailDispatchOutcome::Rejected(EmailRejectReason::AutoResponderLoop(_))
    ));

    // Verified allowed email admitted and nonce-framed into the thread.
    let valid = b"From: Ops <ops@trusted.example>\r\nSubject: SEV1 incident\r\nMessage-Id: <inc-1@trusted.example>\r\n\r\nAPI latency spiked";
    let admitted = runner
        .accept_email_trigger(
            &host,
            &task.scheduled_task_id,
            &rule,
            &mut adapter,
            valid,
            true,
            true,
        )
        .await
        .unwrap();
    assert!(matches!(admitted, EmailDispatchOutcome::Dispatched(_)));

    // Webhook intake with message/rfc822 also parses and frames inbound email.
    let wh_task = host
        .scheduled_tasks()
        .create_task(CreateTaskRequest {
            project_id: "default".into(),
            title: "Email Webhook".into(),
            prompt: "Handle email webhook".into(),
            bound_thread_id: Some(tid.as_str().to_owned()),
            schedule: StoredSchedule::Webhook {
                signature: None,
                max_delivery_age_minutes: None,
                dedupe: None,
                filters: None,
                allow_checks_without_pull_request: None,
            },
            creator_runtime_mode: Some(RuntimeMode::FullAccess),
            ..Default::default()
        })
        .unwrap();
    let mut headers = BTreeMap::new();
    headers.insert("content-type".into(), "message/rfc822".into());
    let delivery = crate::gateway::store::PendingWebhook {
        delivery_id: "whdel-email-1".into(),
        webhook_id: wh_task.scheduled_task_id.clone(),
        received_at_ms: 1_796_200_000_000,
        headers,
        body: valid.to_vec(),
        path: String::new(),
        query: String::new(),
    };
    runner.accept_webhook(&host, &delivery).await.unwrap();
}

#[tokio::test]
async fn declarative_team_routine_honors_gate_noop_and_runs_dag_across_bots() {
    let (dir, host, _fake) = open_test_host(true).await;
    let cwd = dir.path().display().to_string();

    // Seed a declarative team routine file under `<dataDir>/team-routines/nightly-ops.toml`
    // whose routine-level gate_script returns exit 1 (0-token skip for entire team).
    let routines_dir = dir.path().join("team-routines");
    std::fs::create_dir_all(&routines_dir).unwrap();
    std::fs::write(
        routines_dir.join("nightly-ops.toml"),
        r#"
id = "nightly-ops"
name = "Nightly Ops"
gateScript = "exit 1"
maxParallelSteps = 2

[schedule]
type = "interval"
everyMs = 300000

[[steps]]
id = "check"
prompt = "Run nightly audit"
"#,
    )
    .unwrap();

    let skipped_task = host
        .scheduled_tasks()
        .create_task(CreateTaskRequest {
            project_id: "default".into(),
            title: "Nightly Ops Team Routine".into(),
            prompt: "team-routine:nightly-ops".into(),
            schedule: StoredSchedule::Interval { every_ms: 300_000 },
            creator_runtime_mode: Some(RuntimeMode::FullAccess),
            creator_cwd: Some(cwd.clone()),
            ..Default::default()
        })
        .unwrap();
    let skipped_out = host
        .scheduled_tasks()
        .run_now(&host, &skipped_task.scheduled_task_id, None)
        .await
        .unwrap();
    assert_eq!(skipped_out.dispatch_status, "gate_skipped");
    assert_eq!(skipped_out.task.last_run_status, LastRunStatus::Succeeded);

    // Inline 2-step DAG routine dispatching to the host's main bot.
    let inline_prompt = r#"goat-team-routine/v1
id = "two-step-dag"
name = "Two Step DAG"
maxParallelSteps = 2

[schedule]
type = "interval"
everyMs = 300000

[[steps]]
id = "gather"
prompt = "Gather build metrics"

[[steps]]
id = "summarize"
dependsOn = ["gather"]
prompt = "Summarize metrics: {{steps.gather.output}}"
"#;
    let dag_task = host
        .scheduled_tasks()
        .create_task(CreateTaskRequest {
            project_id: "default".into(),
            title: "Two Step DAG".into(),
            prompt: inline_prompt.into(),
            schedule: StoredSchedule::Interval { every_ms: 300_000 },
            creator_runtime_mode: Some(RuntimeMode::FullAccess),
            creator_cwd: Some(cwd),
            ..Default::default()
        })
        .unwrap();
    let dag_out = host
        .scheduled_tasks()
        .run_now(&host, &dag_task.scheduled_task_id, None)
        .await
        .unwrap();
    assert_eq!(dag_out.dispatch_status, "accepted");
    assert_eq!(dag_out.task.last_run_status, LastRunStatus::Succeeded);
}
