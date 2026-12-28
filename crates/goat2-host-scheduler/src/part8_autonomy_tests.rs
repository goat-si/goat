//! End-to-end host integration tests for PRD Part 8 scheduler features:
//! - 0-token `gate_script` pre-checks (no-op skips LLM turn completely, proceed frames stdout,
//!   non-FullAccess refused fail-closed).
//! - H-35(c) inbound email trigger adapter (direct admission + webhook `message/rfc822` intake).
//! - Declarative team routines (`goat-team-routine/v1` + `<dataDir>/team-routines/<id>.toml`)
//!   with DAG ordering, 0-token routine gate skip, and bounded step execution.

use std::collections::BTreeMap;
use std::sync::Arc;

use goat2_contracts::{ClientFrame, ModelSelection, RuntimeMode, ThreadId, ThreadKind};

use crate::api::WsHost as _;
use crate::core::{Host, HostOptions};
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
        additional_workspace_roots: None,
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
    // A failed gate is terminal before admission, so a webhook delivery is finished, not retried.
    assert!(
        matches!(
            err,
            crate::scheduled_tasks::ScheduleError::InvalidRequest(_)
        ),
        "{err:?}"
    );
}

#[tokio::test]
async fn email_webhook_follows_the_task_rule_file_and_drops_loops_strangers_and_duplicates() {
    let (dir, host, _fake) = open_test_host(true).await;
    let cwd = dir.path().display().to_string();
    let tid = start_thread(&host, "email", RuntimeMode::FullAccess, &cwd).await;
    let task = host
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
                capture_mode: None,
            },
            creator_runtime_mode: Some(RuntimeMode::FullAccess),
            creator_cwd: Some(cwd),
            ..Default::default()
        })
        .unwrap();
    let runner = host.scheduled_tasks().runner();
    let admitted = || {
        host.store()
            .read_after(&tid, 0)
            .unwrap()
            .iter()
            .filter_map(|line| match &line.event {
                goat2_contracts::LogEvent::InputAccepted(i)
                    if i.text.starts_with("Handle email webhook") =>
                {
                    Some(i.text.clone())
                }
                _ => None,
            })
            .collect::<Vec<_>>()
    };
    let deliver = |id: &str, body: &[u8]| {
        let mut headers = BTreeMap::new();
        headers.insert("content-type".into(), "message/rfc822".into());
        crate::gateway::store::PendingWebhook {
            delivery_id: id.into(),
            webhook_id: task.scheduled_task_id.clone(),
            received_at_ms: 1_796_200_000_000,
            headers,
            body: body.to_vec(),
            path: String::new(),
            query: String::new(),
        }
    };
    let valid = b"From: Ops <ops@trusted.example>\r\nTo: bot@company.example\r\nSubject: SEV1 incident\r\nMessage-Id: <inc-1@trusted.example>\r\n\r\nAPI latency spiked";

    // No rule file: fail closed, no turn.
    runner
        .accept_webhook(&host, &deliver("whdel-email-0", valid))
        .await
        .unwrap();
    assert!(
        admitted().is_empty(),
        "an email with no rule must not start a turn"
    );

    let rules = dir
        .path()
        .join(crate::email_trigger::EMAIL_TRIGGER_RULES_DIR);
    std::fs::create_dir_all(&rules).unwrap();
    std::fs::write(
        rules.join(format!("{}.toml", task.scheduled_task_id)),
        "allowedSenders = [\"ops@trusted.example\"]\nsubjectContains = \"incident\"\nselfAddress = \"bot@company.example\"\n",
    )
    .unwrap();

    // Auto-responder and a sender outside the allowlist are dropped.
    let ooo = b"From: ops@trusted.example\r\nSubject: incident\r\nAuto-Submitted: auto-replied\r\nMessage-Id: <ooo-1@trusted.example>\r\n\r\nOut of office";
    runner
        .accept_webhook(&host, &deliver("whdel-email-1", ooo))
        .await
        .unwrap();
    let stranger = b"From: someone@elsewhere.example\r\nSubject: incident\r\nMessage-Id: <x-1@elsewhere.example>\r\n\r\nhello";
    runner
        .accept_webhook(&host, &deliver("whdel-email-2", stranger))
        .await
        .unwrap();
    assert!(
        admitted().is_empty(),
        "loop and stranger emails must not start a turn"
    );

    // The allowed email is admitted once, inside the untrusted frame; a repeat is dropped.
    runner
        .accept_webhook(&host, &deliver("whdel-email-3", valid))
        .await
        .unwrap();
    runner
        .accept_webhook(&host, &deliver("whdel-email-4", valid))
        .await
        .unwrap();
    let inputs = admitted();
    assert_eq!(inputs.len(), 1, "{inputs:?}");
    assert!(inputs[0].contains("API latency spiked"), "{}", inputs[0]);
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

#[tokio::test]
async fn a_team_step_that_timed_out_stays_a_scheduled_run_until_it_finishes() {
    // Runs never finish on their own, so the 1 s step timeout fires while the run goes on.
    let (dir, host, _fake) = open_test_host(false).await;
    let cwd = dir.path().display().to_string();
    let prompt = r#"goat-team-routine/v1
id = "slow-step"
name = "Slow Step"

[schedule]
type = "interval"
everyMs = 300000

[[steps]]
id = "slow"
prompt = "Take your time"
timeoutMs = 1000
"#;
    let task = host
        .scheduled_tasks()
        .create_task(CreateTaskRequest {
            project_id: "default".into(),
            title: "Slow Step".into(),
            prompt: prompt.into(),
            schedule: StoredSchedule::Interval { every_ms: 300_000 },
            creator_runtime_mode: Some(RuntimeMode::FullAccess),
            creator_cwd: Some(cwd),
            ..Default::default()
        })
        .unwrap();
    let err = host
        .scheduled_tasks()
        .run_now(&host, &task.scheduled_task_id, None)
        .await
        .expect_err("a timed-out step fails the routine");
    assert!(err.to_string().contains("timed out"), "{err}");

    let bot = host
        .bots_snapshot()
        .into_iter()
        .find(|b| b.role == goat2_contracts::BotRole::Main)
        .expect("main bot");
    let tid = bot.session_thread_id.clone();
    let lines = host.store().read_after(&tid, 0).unwrap();
    let input_id = lines
        .iter()
        .find_map(|line| match &line.event {
            goat2_contracts::LogEvent::InputAccepted(i)
                if i.client_request_id.starts_with("team:slow-step:") =>
            {
                Some(i.input_id.clone())
            }
            _ => None,
        })
        .expect("step input admitted");
    let run_id = lines
        .iter()
        .find_map(|line| match &line.event {
            goat2_contracts::LogEvent::RunStarted(rs) if rs.input_ids.contains(&input_id) => {
                Some(rs.run_id.clone())
            }
            _ => None,
        })
        .expect("step run started");
    assert_eq!(
        host.scheduled_tasks()
            .is_scheduled_task_origin(&host, &tid, &run_id)
            .await,
        Ok(true),
        "the still-running step run must stay under the recursive schedule guard"
    );
    // The bot's session thread itself is not marked for good.
    let other = goat2_contracts::RunId::new("run_not_the_step".to_owned());
    assert_eq!(
        host.scheduled_tasks()
            .is_scheduled_task_origin(&host, &tid, &other)
            .await,
        Ok(false)
    );
}

#[tokio::test]
async fn team_step_output_is_only_the_completed_runs_top_level_answer() {
    use goat2_contracts::{ItemCompleted, ItemId, LogEvent};
    let (dir, host, fake) = open_test_host(false).await;
    let tid = host
        .bot(&goat2_contracts::BotId::new("goat"))
        .unwrap()
        .session_thread_id;
    let spec = crate::team_routines::parse_team_routine_str(
        r#"
id = "output"
name = "Output"
[schedule]
type = "interval"
everyMs = 300000
[[steps]]
id = "first"
prompt = "Produce an answer"
[[steps]]
id = "empty"
dependsOn = ["first"]
prompt = "No answer"
[[steps]]
id = "nested"
dependsOn = ["empty"]
prompt = "Nested answer only"
"#,
    )
    .unwrap();
    let runner = host.scheduled_tasks().runner();
    let run = crate::team_routines::TeamRoutineExecutor::execute(
        &runner,
        &host,
        &spec,
        "team-routine:output",
        "fire_output",
        dir.path(),
        &RuntimeMode::FullAccess,
    );
    let replies = async {
        for (step, text) in [("first", "prior answer"), ("empty", ""), ("nested", "")] {
            tokio::time::timeout(std::time::Duration::from_secs(10), async {
                while fake.active_turn(&tid).is_none() {
                    tokio::task::yield_now().await;
                }
            })
            .await
            .expect("step started");
            if step == "nested" {
                let run_id = host.store().fold(&tid).unwrap().active_run_id.unwrap();
                let mut item = crate::engine::fake::assistant_item(
                    &tid,
                    &ItemId::new("nested"),
                    "turn",
                    "child answer",
                );
                item.parent_item_id = Some(ItemId::new("parent"));
                host.append(
                    &tid,
                    vec![LogEvent::ItemCompleted(Box::new(ItemCompleted {
                        run_id,
                        item,
                        engine_locator: None,
                        blob: None,
                        full_item: None,
                    }))],
                )
                .unwrap();
            }
            assert!(fake.finish_turn(&tid, text));
        }
    };
    let (result, ()) = tokio::join!(run, replies);
    let record = result.unwrap();
    assert_eq!(
        record.status,
        crate::team_routines::TeamRoutineRunStatus::Succeeded
    );
    assert_eq!(
        record
            .steps
            .iter()
            .map(|step| step.output.as_deref())
            .collect::<Vec<_>>(),
        [Some("prior answer"), None, None]
    );
    host.shutdown().await;
}

#[tokio::test]
async fn outer_gate_script_stdout_preserves_team_routine_resolution_and_forwards_gate_output() {
    use goat2_contracts::LogEvent;
    let (dir, host, _fake) = open_test_host(true).await;
    let cwd = dir.path().display().to_string();
    let bot_tid = host
        .bot(&goat2_contracts::BotId::new("goat"))
        .unwrap()
        .session_thread_id;

    // 1. File-referenced `team-routine:<id>` with an outer `gate_script` that prints stdout.
    let routines_dir = dir.path().join("team-routines");
    std::fs::create_dir_all(&routines_dir).unwrap();
    std::fs::write(
        routines_dir.join("gated-ref.toml"),
        r#"
id = "gated-ref"
name = "Gated Ref Team"
[schedule]
type = "interval"
everyMs = 300000
[[steps]]
id = "check"
prompt = "Inspect ref gate: {{gate.output}}"
"#,
    )
    .unwrap();

    let ref_task = host
        .scheduled_tasks()
        .create_task(CreateTaskRequest {
            project_id: "default".into(),
            title: "Gated ref team".into(),
            prompt: "team-routine:gated-ref".into(),
            bound_thread_id: None,
            schedule: StoredSchedule::Interval { every_ms: 300_000 },
            notification_policy: StoredNotificationPolicy::AllRuns,
            creator_runtime_mode: Some(RuntimeMode::FullAccess),
            creator_cwd: Some(cwd.clone()),
            gate_script: Some("echo outer-ref-signal".into()),
            gate_timeout_ms: Some(5_000),
            ..Default::default()
        })
        .unwrap();
    let seq_before_ref = host.store().last_seq(&bot_tid).unwrap_or(0);
    let ref_outcome = host
        .scheduled_tasks()
        .run_now(&host, &ref_task.scheduled_task_id, None)
        .await
        .expect("outer gate stdout must not break team-routine:<id> resolution");
    assert_eq!(ref_outcome.dispatch_status, "accepted");
    let ref_inputs: Vec<String> = host
        .store()
        .read_after(&bot_tid, seq_before_ref)
        .unwrap()
        .into_iter()
        .filter_map(|line| match line.event {
            LogEvent::InputAccepted(ev) => Some(ev.text),
            _ => None,
        })
        .collect();
    assert!(
        ref_inputs
            .iter()
            .any(|text| text.contains("outer-ref-signal") && text.contains("step=\"gate\"")),
        "expected forwarded outer gate output in ref step prompt, got: {ref_inputs:?}"
    );

    // 2. Inline `goat-team-routine/v1\n{...}` with an outer `gate_script` that prints stdout.
    let inline_prompt = "goat-team-routine/v1\n{\"id\":\"gated-inline\",\"name\":\"Gated Inline\",\"schedule\":{\"type\":\"interval\",\"everyMs\":300000},\"steps\":[{\"id\":\"check\",\"prompt\":\"Inspect inline gate: {{gate.output}}\"}]}";
    let inline_task = host
        .scheduled_tasks()
        .create_task(CreateTaskRequest {
            project_id: "default".into(),
            title: "Gated inline team".into(),
            prompt: inline_prompt.into(),
            bound_thread_id: None,
            schedule: StoredSchedule::Interval { every_ms: 300_000 },
            notification_policy: StoredNotificationPolicy::AllRuns,
            creator_runtime_mode: Some(RuntimeMode::FullAccess),
            creator_cwd: Some(cwd),
            gate_script: Some("echo outer-inline-signal".into()),
            gate_timeout_ms: Some(5_000),
            ..Default::default()
        })
        .unwrap();
    let seq_before_inline = host.store().last_seq(&bot_tid).unwrap_or(0);
    let inline_outcome = host
        .scheduled_tasks()
        .run_now(&host, &inline_task.scheduled_task_id, None)
        .await
        .expect("outer gate stdout must not break inline team routine JSON resolution");
    assert_eq!(inline_outcome.dispatch_status, "accepted");
    let inline_inputs: Vec<String> = host
        .store()
        .read_after(&bot_tid, seq_before_inline)
        .unwrap()
        .into_iter()
        .filter_map(|line| match line.event {
            LogEvent::InputAccepted(ev) => Some(ev.text),
            _ => None,
        })
        .collect();
    assert!(
        inline_inputs
            .iter()
            .any(|text| text.contains("outer-inline-signal") && text.contains("step=\"gate\"")),
        "expected forwarded outer gate output in inline step prompt, got: {inline_inputs:?}"
    );

    host.shutdown().await;
}

#[tokio::test]
async fn a_gate_test_runs_the_script_and_nothing_else() {
    let (dir, host, _fake) = open_test_host(true).await;
    let cwd = dir.path().display().to_string();
    let tid = start_thread(&host, "try", RuntimeMode::FullAccess, &cwd).await;
    let seq_before = host.store().last_seq(&tid);
    let task = host
        .scheduled_tasks()
        .create_task(CreateTaskRequest {
            project_id: "default".into(),
            title: "Tried".into(),
            prompt: "Look".into(),
            enabled: true,
            bound_thread_id: Some(tid.as_str().to_owned()),
            schedule: StoredSchedule::Interval { every_ms: 60_000 },
            gate_script: Some("exit 1".into()),
            ..Default::default()
        })
        .unwrap()
        .scheduled_task_id;
    let test = async |key: &str, id: &str, script: Option<&str>| {
        let frame = ClientFrame::TestGateScript {
            req_id: format!("req-{key}"),
            client_request_id: format!("cid-{key}"),
            scheduled_task_id: id.to_owned(),
            gate_script: script.map(str::to_owned),
            gate_timeout_ms: Some(10_000),
            machine: None,
        };
        host.command(frame).await
    };
    let outcome = async |key: &str, script: Option<&str>| {
        let value = test(key, &task, script).await.unwrap();
        value.gate_script_test.expect("a test result")
    };
    use goat2_contracts::GateScriptOutcome::{Failed, Proceed, Skip};
    assert_eq!(outcome("stored", None).await.outcome, Skip);
    // The edited script runs in the thread's folder, and its secrets are hidden.
    let secret = "ghp_123456789012345678901234567890123456";
    let shown = outcome("edited", Some(&format!("pwd; echo {secret}"))).await;
    assert_eq!(shown.outcome, Proceed);
    let output = shown.output.expect("output");
    assert!(output.contains(dir.path().file_name().unwrap().to_str().unwrap()));
    assert!(!output.contains(secret));
    assert_eq!(
        outcome("broken", Some("no_such_command_987")).await.outcome,
        Failed
    );
    assert_eq!(
        test("missing", "nope", None).await.unwrap_err().reason,
        "scheduled_task_not_found"
    );
    assert!(test("blank", &task, Some("  ")).await.is_err());

    let after = host.scheduled_tasks().get_task(&task).unwrap().unwrap();
    assert_eq!((after.run_count, after.last_run), (0, None));
    assert_eq!(after.gate_script.as_deref(), Some("exit 1"));
    assert_eq!(host.store().last_seq(&tid), seq_before);
}

#[tokio::test]
async fn a_running_gate_test_blocks_a_second_one_but_not_a_stop() {
    let (dir, host, _fake) = open_test_host(true).await;
    let cwd = dir.path().display().to_string();
    let tid = start_thread(&host, "slow", RuntimeMode::FullAccess, &cwd).await;
    let task = host
        .scheduled_tasks()
        .create_task(CreateTaskRequest {
            project_id: "default".into(),
            title: "Slow".into(),
            prompt: "Look".into(),
            bound_thread_id: Some(tid.as_str().to_owned()),
            schedule: StoredSchedule::Interval { every_ms: 60_000 },
            // Ends when the test says so.
            gate_script: Some("touch started; while [ ! -e done ]; do sleep 0.05; done".into()),
            gate_timeout_ms: Some(60_000),
            ..Default::default()
        })
        .unwrap()
        .scheduled_task_id;
    let frame = |key: &str| ClientFrame::TestGateScript {
        req_id: format!("req-{key}"),
        client_request_id: format!("cid-{key}"),
        scheduled_task_id: task.clone(),
        gate_script: None,
        gate_timeout_ms: None,
        machine: None,
    };
    let running = tokio::spawn({
        let (host, frame) = (host.clone(), frame("first"));
        async move { host.command(frame).await }
    });
    let started = dir.path().join("started");
    for _ in 0..200 {
        if started.exists() {
            break;
        }
        // discipline-allow: test-fixed-sleep a step of a bounded poll until the script says it started
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    }
    assert!(started.exists(), "the script started");
    assert_eq!(
        host.command(frame("second")).await.unwrap_err().reason,
        "scheduled_task_busy"
    );
    host.command(ClientFrame::StopThread {
        req_id: "req-stop".into(),
        client_request_id: "cid-stop".into(),
        thread_id: tid,
        machine: None,
        expected_run_id: None,
    })
    .await
    .unwrap();
    assert!(!running.is_finished(), "Stop answered while the test ran");
    std::fs::write(dir.path().join("done"), "").unwrap();
    running.await.unwrap().unwrap();
}
