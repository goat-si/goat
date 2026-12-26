//! Host core behaviour on the fake engine: caps, follow-up modes, Stop, child wake, restart
//! settlement, MCP caller rules, memory limit, command dedupe.

// Links goat2-host-testkit: its pre-main constructor runs every git of this binary with the test config.
use goat2_host_mcp_dispatch::HostMcp as _;
use goat2_host_testkit as _;

#[path = "core_behaviour/agent_attachments.rs"]
mod agent_attachments;
#[path = "core_behaviour/archived_wakes.rs"]
mod archived_wakes;
#[path = "core_behaviour/cross_thread.rs"]
mod cross_thread;
#[path = "core_behaviour/cut_stream.rs"]
mod cut_stream;
#[path = "core_behaviour/detach.rs"]
mod detach;
#[path = "core_behaviour/invalid_send.rs"]
mod invalid_send;
#[path = "core_behaviour/launch_placement.rs"]
mod launch_placement;
#[path = "core_behaviour/oversized_log.rs"]
mod oversized_log;
#[path = "core_behaviour/persistence.rs"]
mod persistence;
#[path = "core_behaviour/private_output.rs"]
mod private_output;
#[path = "core_behaviour/provider_auth_barrier.rs"]
mod provider_auth_barrier;
#[path = "core_behaviour/provider_wait.rs"]
mod provider_wait;
#[path = "core_behaviour/queue_holds.rs"]
mod queue_holds;
#[path = "core_behaviour/queued_start.rs"]
mod queued_start;
#[path = "core_behaviour/reply_wait.rs"]
mod reply_wait;
#[path = "core_behaviour/restart_durability.rs"]
mod restart_durability;
#[path = "core_behaviour/reused_item_ids.rs"]
mod reused_item_ids;
#[path = "core_behaviour/send_idle.rs"]
mod send_idle;
#[path = "core_behaviour/set_project.rs"]
mod set_project;
#[path = "core_behaviour/side_chat.rs"]
mod side_chat;
#[path = "core_behaviour/startup_barrier.rs"]
mod startup_barrier;
#[path = "core_behaviour/stop_agents.rs"]
mod stop_agents;
#[path = "core_behaviour/tool_output.rs"]
mod tool_output;
#[path = "core_behaviour/usage_limit.rs"]
mod usage_limit;

use std::sync::Arc;
use std::time::{Duration, Instant};

use goat2_contracts::{
    BotRole, ChildResultStatus, ClientFrame, DeliveredAs, DeliveryOutcome, InputMode, InputSource,
    LogEvent, ModelSelection, RequestKind, RequestOutcome, RunOutcome, StartMode, ThreadId,
    ThreadKind,
};
use goat2_host::api::{
    Caller, McpHost, SurfaceResult, ThreadStartMcpInput, UserSendArgs, WsHost, thread_start_input,
};
use goat2_host::core::{GateState, Host, HostOptions};
use goat2_host::engine::fake::{FakeCall, FakeEngine, FakeScript};
use goat2_host::engine::{ProgramStatus, SteerResult, TurnStartResult};
use goat2_host::pressure::{Sample, Sampler};
use goat2_host::stall::StallRecorder;
use goat2_host::store::LaneAStore;

/// How long a test waits for something before it fails. Only a real failure waits this long; a
/// loaded gate machine (eight fake runs behind the two-start cap at load ~26) took more than 5 s.
const WAIT: Duration = Duration::from_secs(30);

/// A machine that always reads quiet, so admission never depends on the machine running the
/// tests. Dynamic admission under pressure is tests/admission.rs.
#[derive(Debug)]
struct QuietMachine;

impl Sampler for QuietMachine {
    fn sample(&self) -> Sample {
        Sample {
            load_per_core: Some(0.2),
            memory_free_ratio: Some(0.5),
            ..Sample::default()
        }
    }
}

struct T {
    host: Host,
    fake: FakeEngine,
    _dir: Option<tempfile::TempDir>,
}

struct TestSecretLedger(std::sync::Mutex<goat2_contracts::SecretRequest>);

#[tokio::test]
async fn unknown_secret_answer_is_refused_without_echoing_value() {
    let t = setup(manual()).await;
    let id = start_user_thread(&t, "p3v-missing", None).await;
    let error = t
        .host
        .command(ClientFrame::AnswerSecretRequest {
            req_id: "request".into(),
            client_request_id: "p3v-answer".into(),
            thread_id: id.clone(),
            machine: None,
            request_id: "p3v-secret".into(),
            answer: goat2_contracts::SecretRequestAnswer::Save {
                secret: "P3V_SECRET_CANARY".into(),
            },
        })
        .await
        .unwrap_err();
    assert_eq!(error.reason, "not_found");
    assert_eq!(error.message, "This secret request no longer exists.");
    assert!(!format!("{error:?}").contains("P3V_SECRET_CANARY"));
    assert!(
        !serde_json::to_string(&events(&t, &id))
            .unwrap()
            .contains("P3V_SECRET_CANARY")
    );
}

#[async_trait::async_trait]
impl goat2_host::secrets::SecretRequestLedger for TestSecretLedger {
    async fn load(
        &self,
        _: &ThreadId,
        _: &goat2_contracts::RequestId,
    ) -> Result<Option<goat2_host::secrets::LedgerRequest>, goat2_host::secrets::LedgerError> {
        Ok(Some(goat2_host::secrets::LedgerRequest {
            request: self.0.lock().unwrap().clone(),
            asker_active: true,
        }))
    }
    async fn scope(&self, _: &ThreadId) -> Result<String, goat2_host::secrets::LedgerError> {
        Ok("test-scope".into())
    }
    async fn record(
        &self,
        _: &ThreadId,
        request: &goat2_contracts::SecretRequest,
    ) -> Result<(), goat2_host::secrets::LedgerError> {
        *self.0.lock().unwrap() = request.clone();
        Ok(())
    }
}

#[tokio::test]
async fn standalone_p3v_value_is_an_explicit_approval_scrubbing_residual() {
    let t = setup(manual()).await;
    let id = start_user_thread(&t, "p3v-approval", Some("go")).await;
    eventually("running", || running(&t, &id)).await;
    let secret_id: goat2_contracts::RequestId = "p3v-request".into();
    let request = goat2_contracts::SecretRequest {
        request_id: secret_id.clone(),
        kind: goat2_contracts::SecretRequestKind::Secret,
        label: "test".into(),
        reason: "test".into(),
        placeholder: None,
        delivery: None,
        status: goat2_contracts::SecretRequestStatus::Pending,
        site_origin: None,
        requested_by: id.clone(),
        device: None,
    };
    let secret_dir = t._dir.as_ref().unwrap().path().join("p3v-secret-fixture");
    let store = Arc::new(goat2_host::secrets::FileSecretStore::open(secret_dir).unwrap());
    let service = goat2_host::secrets::SecretRequests::new(
        store,
        Arc::new(TestSecretLedger(std::sync::Mutex::new(request))),
        None,
        goat2_host::secrets::system_clock(),
    )
    .unwrap();
    service
        .answer(goat2_contracts::SecretRequestAnswerInput {
            thread_id: id.clone(),
            request_id: secret_id,
            answer: goat2_contracts::SecretRequestAnswer::Save {
                secret: "P3V_SECRET_CANARY".into(),
            },
        })
        .await
        .unwrap();
    let (mut live, _) = t.host.watch_thread(&id);
    t.fake.emit(
        &id,
        goat2_host::engine::EngineEvent::RequestOpened {
            turn_id: t.fake.active_turn(&id).unwrap(),
            key: "p3v-approval".into(),
            item_id: None,
            kind: RequestKind::Approval,
            summary: "Run P3V_SECRET_CANARY".into(),
            item: None,
        },
    );
    let live_leak = tokio::time::timeout(Duration::from_secs(5), async {
        let mut leaked = false;
        loop {
            let event = live.recv().await.unwrap();
            leaked |= format!("{event:?}").contains("P3V_SECRET_CANARY");
            if let goat2_host::api::ThreadLive::Line(line) = event
                && matches!(line.event, LogEvent::RequestOpened(_))
            {
                break leaked;
            }
        }
    })
    .await
    .unwrap();
    let stored_leak = serde_json::to_string(&events(&t, &id))
        .unwrap()
        .contains("P3V_SECRET_CANARY");
    // Accepted owner decision: a separately constructed P3-V service is not host-held.
    // Keep this visible until that service is actually bound to the host registry.
    assert!(
        live_leak && stored_leak,
        "residual changed: live={live_leak}, stored={stored_leak}"
    );
}

fn opts(dir: &std::path::Path, generation: u64) -> HostOptions {
    HostOptions {
        idle_stop: Duration::from_secs(30),
        collect_window: Duration::from_millis(150),
        child_coalesce: Duration::from_millis(150),
        memory_limit_bytes: 1_000,
        memory_sample: Duration::from_secs(3600),
        max_wait: Duration::from_secs(5),
        // These tests pin the old fixed caps (the GOAT2_MAX_RUNS override and the Part 1 child
        // cap); dynamic admission is tests/admission.rs and the default 32-child cap is
        // tests/subagent_ux_contract.rs.
        max_runs: Some(goat2_contracts::limits::MAX_CONCURRENT_RUNS),
        max_children: goat2_contracts::limits::MAX_CHILDREN_PER_BOT,
        pressure_sampler: Some(Arc::new(QuietMachine)),
        // Provider probes list skills from this home; the real $HOME made probe timing depend on
        // the machine's own skill folders (as providers/host_tests.rs does).
        skills_home_dir: Some(dir.join("no-home")),
        ..HostOptions::new(
            dir.to_path_buf(),
            generation,
            "ui-token".into(),
            "/tmp".into(),
        )
    }
}

async fn open_at(
    path: &std::path::Path,
    dir: Option<tempfile::TempDir>,
    fake: FakeEngine,
    generation: u64,
) -> T {
    let (store, report) = LaneAStore::open(path).unwrap();
    let settled: Vec<ThreadId> = report
        .settled
        .iter()
        .map(|s| ThreadId::new(s.thread_id.clone()))
        .collect();
    let store = Arc::new(store);
    let stall = StallRecorder::open(path).unwrap();
    let host = Host::open(opts(path, generation), store, Arc::new(fake.clone()), stall).unwrap();
    host.set_mcp_url("http://127.0.0.1:1/mcp".into());
    host.start(&settled).await.unwrap();
    T {
        host,
        fake,
        _dir: dir,
    }
}

async fn setup(script: FakeScript) -> T {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().to_path_buf();
    open_at(&path, Some(dir), FakeEngine::new(script), 1).await
}

#[tokio::test]
async fn merge_back_refuses_incomplete_run_and_invalid_lineage() {
    let t = setup(manual()).await;
    let target = start_user_thread(&t, "merge-target-incomplete", None).await;
    let card = t.host.store().card(&target).unwrap();
    let source = ThreadId::new("merge-incomplete-source");
    t.host
        .store()
        .create(
            &source,
            goat2_contracts::ThreadCreated {
                capability_ceiling: None,
                kind: ThreadKind::User,
                title: "fork".into(),
                project_id: card.project_id.clone(),
                bot_id: None,
                parent: None,
                launched_by: None,
                side_chat_of: None,
                forked_from: Some(goat2_contracts::ForkedFrom {
                    thread_id: target.clone(),
                    epoch: Some(card.epoch.clone()),
                    seq: card.applied_seq,
                    run_id: None,
                }),
                engine_ref: None,
                workspace: None,
                client_request_id: None,
                request_hash: None,
                engine: card.engine.clone(),
                follow_up_mode: goat2_contracts::FollowUpMode::Steer,
                bot_work_kind: None,
                google_workspace_connectors: None,
            },
        )
        .unwrap();
    t.host
        .store()
        .append(
            &source,
            vec![
                LogEvent::RunStarted(goat2_contracts::RunStarted {
                    run_id: "failed".into(),
                    input_ids: vec![],
                    generation: 1,
                    engine_ref: None,
                }),
                LogEvent::RunFinished(goat2_contracts::RunFinished {
                    run_id: "failed".into(),
                    outcome: RunOutcome::Failed,
                    stopped_by: None,
                    reason: None,
                    token_usage: None,
                    model_unavailable: None,
                }),
            ],
        )
        .unwrap();
    let frame = |key: &str, source: &ThreadId| -> ClientFrame {
        serde_json::from_value(serde_json::json!({
            "type": "merge_back", "reqId": "r", "clientRequestId": key,
            "threadId": source, "targetThreadId": target, "runId": "failed"
        }))
        .unwrap()
    };
    let missing: ClientFrame = serde_json::from_value(serde_json::json!({
        "type": "merge_back", "reqId": "r", "clientRequestId": "merge-missing-run",
        "threadId": source, "targetThreadId": target, "runId": "missing"
    }))
    .unwrap();
    for _ in 0..2 {
        let error = t.host.command(missing.clone()).await.unwrap_err();
        assert_eq!(
            error.code,
            goat2_contracts::AgentSurfaceErrorCode::FailedPrecondition
        );
        assert_eq!(error.reason, "run_not_found");
    }
    t.host
        .store()
        .append(
            &source,
            vec![
                LogEvent::RunStarted(goat2_contracts::RunStarted {
                    run_id: "old".into(),
                    input_ids: vec![],
                    generation: 1,
                    engine_ref: None,
                }),
                LogEvent::RunFinished(goat2_contracts::RunFinished {
                    run_id: "old".into(),
                    outcome: RunOutcome::Completed,
                    stopped_by: None,
                    reason: None,
                    token_usage: None,
                    model_unavailable: None,
                }),
                LogEvent::RunStarted(goat2_contracts::RunStarted {
                    run_id: "new".into(),
                    input_ids: vec![],
                    generation: 1,
                    engine_ref: None,
                }),
            ],
        )
        .unwrap();
    let stale: ClientFrame = serde_json::from_value(serde_json::json!({
        "type": "merge_back", "reqId": "r", "clientRequestId": "merge-stale-run",
        "threadId": source, "targetThreadId": target, "runId": "old"
    }))
    .unwrap();
    for _ in 0..2 {
        let error = t.host.command(stale.clone()).await.unwrap_err();
        assert_eq!(error.code, goat2_contracts::AgentSurfaceErrorCode::Conflict);
        assert_eq!(error.reason, "stale_run");
    }
    let before = events(&t, &target);
    for _ in 0..2 {
        let error = t
            .host
            .command(frame("merge-incomplete", &source))
            .await
            .unwrap_err();
        assert_eq!(
            error.code,
            goat2_contracts::AgentSurfaceErrorCode::FailedPrecondition
        );
        assert_eq!(error.reason, "run_not_completed");
        assert!(!error.retryable);
    }
    assert_eq!(events(&t, &target).len(), before.len());
    assert_eq!(
        t.host
            .command(frame("merge-invalid-lineage", &target))
            .await
            .unwrap_err()
            .reason,
        "not_allowed"
    );
    assert_eq!(events(&t, &target).len(), before.len());
}

#[tokio::test]
async fn merge_back_rejects_missing_source() {
    let t = setup(manual()).await;
    let target = start_user_thread(&t, "merge-target", None).await;
    let before = t.host.store().card(&target).unwrap().applied_seq;
    let frame: ClientFrame = serde_json::from_value(serde_json::json!({
        "type": "merge_back", "reqId": "r", "clientRequestId": "merge-key",
        "threadId": "fork", "targetThreadId": target
    }))
    .unwrap();
    for _ in 0..2 {
        let error = t.host.command(frame.clone()).await.unwrap_err();
        assert_eq!(error.reason, "thread_not_found");
    }
    // Simulate a settlement that could not be committed: the next call must observe
    // the active durable row even though this host already answered the same key.
    let db = rusqlite::Connection::open(
        t._dir
            .as_ref()
            .unwrap()
            .path()
            .join("mcp-keys/mcp-keys.sqlite"),
    )
    .unwrap();
    let row: String = db
        .query_row("SELECT row FROM merge_back_receipts", [], |r| r.get(0))
        .unwrap();
    let mut active: serde_json::Value = serde_json::from_str(&row).unwrap();
    let epoch = t.host.store().card(&target).unwrap().epoch.to_string();
    active["state"] = serde_json::json!({"state":"admitting", "boundary":{"epoch":epoch, "incarnation":epoch, "lower_seq":1}});
    db.execute(
        "UPDATE merge_back_receipts SET state='admitting', expires_at=NULL, row=?1",
        [active.to_string()],
    )
    .unwrap();
    assert_eq!(
        t.host.command(frame.clone()).await.unwrap_err().reason,
        "unknown_outcome"
    );
    // Move the retained rejection past its seven-day expiry using a controlled row timestamp.
    let mut expired: serde_json::Value = serde_json::from_str(&row).unwrap();
    expired["state"]["expires_at"] = serde_json::json!(0);
    db.execute(
        "UPDATE merge_back_receipts SET state='rejected', expires_at=0, row=?1",
        [expired.to_string()],
    )
    .unwrap();
    assert_eq!(
        t.host.command(frame).await.unwrap_err().reason,
        "thread_not_found"
    );
    let expiry: i64 = db
        .query_row("SELECT expires_at FROM merge_back_receipts", [], |r| {
            r.get(0)
        })
        .unwrap();
    assert!(expiry > 0);
    assert_eq!(t.host.store().card(&target).unwrap().applied_seq, before);
}

#[tokio::test]
async fn merge_back_durable_replay_and_busy_target() {
    let mut t = setup(manual()).await;
    let target = start_user_thread(&t, "merge-busy", Some("running")).await;
    eventually("target running", || running(&t, &target)).await;
    let card = t.host.store().card(&target).unwrap();
    let source = ThreadId::new("merge-source");
    t.host
        .store()
        .create(
            &source,
            goat2_contracts::ThreadCreated {
                capability_ceiling: None,
                kind: ThreadKind::User,
                title: "fork".into(),
                project_id: card.project_id.clone(),
                bot_id: None,
                parent: None,
                launched_by: None,
                side_chat_of: None,
                forked_from: Some(goat2_contracts::ForkedFrom {
                    thread_id: target.clone(),
                    epoch: Some(card.epoch.clone()),
                    seq: card.applied_seq,
                    run_id: None,
                }),
                engine_ref: None,
                workspace: None,
                client_request_id: None,
                request_hash: None,
                engine: card.engine.clone(),
                follow_up_mode: goat2_contracts::FollowUpMode::Steer,
                bot_work_kind: None,
                google_workspace_connectors: None,
            },
        )
        .unwrap();
    t.host
        .store()
        .append(
            &source,
            vec![
                LogEvent::RunStarted(goat2_contracts::RunStarted {
                    run_id: "finished".into(),
                    input_ids: vec![],
                    generation: 1,
                    engine_ref: None,
                }),
                LogEvent::RunFinished(goat2_contracts::RunFinished {
                    run_id: "finished".into(),
                    outcome: RunOutcome::Completed,
                    stopped_by: None,
                    reason: None,
                    token_usage: None,
                    model_unavailable: None,
                }),
            ],
        )
        .unwrap();
    let frame = |key: &str, source: &ThreadId| -> ClientFrame {
        serde_json::from_value(serde_json::json!({
            "type": "merge_back", "reqId": "r", "clientRequestId": key,
            "threadId": source, "targetThreadId": target, "runId": "finished"
        }))
        .unwrap()
    };
    // A temporary source read failure occurs after reservation but before actor admission.
    let log = t
        ._dir
        .as_ref()
        .unwrap()
        .path()
        .join("threads")
        .join(source.as_str())
        .join("goat.jsonl");
    let held = log.with_extension("held");
    std::fs::rename(&log, &held).unwrap();
    let failed = t.host.command(frame("merge-durable", &source)).await;
    let released = t.host.command(frame("merge-release", &source)).await;
    std::fs::rename(&held, &log).unwrap();
    assert_eq!(failed.unwrap_err().reason, "not_available");
    assert_eq!(released.unwrap_err().reason, "not_available");
    assert_eq!(
        t.host
            .command(frame("merge-release", &target))
            .await
            .unwrap_err()
            .reason,
        "not_allowed"
    );
    let (first, retry) = tokio::join!(
        t.host.command(frame("merge-durable", &source)),
        t.host.command(frame("merge-durable", &source)),
    );
    let first = first.unwrap();
    let retry = retry.unwrap();
    assert_eq!(first.input_id, retry.input_id);
    assert_eq!(retry.deduped, Some(true));
    assert_eq!(
        t.host
            .command(frame("merge-durable", &target))
            .await
            .unwrap_err()
            .reason,
        "idempotency_conflict"
    );
    let accepted: Vec<_> = events(&t, &target)
        .into_iter()
        .filter_map(|event| match event {
            LogEvent::InputAccepted(input)
                if input.kind == Some(goat2_contracts::InputKind::MergeBack) =>
            {
                Some(input)
            }
            _ => None,
        })
        .collect();
    assert_eq!(accepted.len(), 1);
    assert_eq!(accepted[0].from, InputSource::System);
    assert_eq!(accepted[0].mode, InputMode::Followup);
    assert_eq!(accepted[0].source.as_ref().unwrap().thread_id, source);
    assert_eq!(
        accepted[0].source.as_ref().unwrap().epoch,
        t.host.store().card(&source).unwrap().epoch
    );
    // Expiry of the accepted receipt permits different arguments on the same host.
    let db = rusqlite::Connection::open(
        t._dir
            .as_ref()
            .unwrap()
            .path()
            .join("mcp-keys/mcp-keys.sqlite"),
    )
    .unwrap();
    let row: String = db
        .query_row(
            "SELECT row FROM merge_back_receipts WHERE state='accepted'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    let mut expired: serde_json::Value = serde_json::from_str(&row).unwrap();
    expired["state"]["expires_at"] = serde_json::json!(0);
    db.execute(
        "UPDATE merge_back_receipts SET expires_at=0, row=?1 WHERE state='accepted'",
        [expired.to_string()],
    )
    .unwrap();
    // A different run selection is a fresh request, even though it selects the same run.
    let changed: ClientFrame = serde_json::from_value(serde_json::json!({
        "type": "merge_back", "reqId": "r", "clientRequestId": "merge-durable",
        "threadId": source, "targetThreadId": target
    }))
    .unwrap();
    let second = t.host.command(changed.clone()).await.unwrap();
    assert_ne!(second.input_id, first.input_id);
    assert_eq!(
        t.host.command(changed).await.unwrap().input_id,
        second.input_id
    );
    assert_eq!(events(&t, &target).iter().filter(|event| matches!(event, LogEvent::InputAccepted(input) if input.kind == Some(goat2_contracts::InputKind::MergeBack))).count(), 2);
    assert_eq!(
        t.host
            .command(frame("merge-wrong-lineage", &target))
            .await
            .unwrap_err()
            .reason,
        "not_allowed"
    );
    let dir = t._dir.take().unwrap();
    let path = dir.path().to_path_buf();
    t.host.shutdown().await;
    drop(t);
    let reopened = open_at(&path, Some(dir), FakeEngine::new(manual()), 2).await;
    let replay = reopened
        .host
        .command(serde_json::from_value(serde_json::json!({"type":"merge_back", "reqId":"r", "clientRequestId":"merge-durable", "threadId":source, "targetThreadId":target})).unwrap())
        .await
        .unwrap();
    assert_eq!(replay.input_id, second.input_id);
    assert_eq!(replay.deduped, Some(true));
    assert_eq!(events(&reopened, &target).iter().filter(|event| matches!(event, LogEvent::InputAccepted(input) if input.kind == Some(goat2_contracts::InputKind::MergeBack))).count(), 2);
}

#[tokio::test]
async fn merge_back_expired_key_accepts_different_source_and_target() {
    let t = setup(manual()).await;
    let target_a = start_user_thread(&t, "merge-expiry-target-a", None).await;
    let target_b = start_user_thread(&t, "merge-expiry-target-b", None).await;
    let source_a = ThreadId::new("merge-expiry-source-a");
    let source_b = ThreadId::new("merge-expiry-source-b");
    for (source, target) in [(&source_a, &target_a), (&source_b, &target_b)] {
        let card = t.host.store().card(target).unwrap();
        t.host
            .store()
            .create(
                source,
                goat2_contracts::ThreadCreated {
                    capability_ceiling: None,
                    kind: ThreadKind::User,
                    title: "fork".into(),
                    project_id: card.project_id.clone(),
                    bot_id: None,
                    parent: None,
                    launched_by: None,
                    side_chat_of: None,
                    forked_from: Some(goat2_contracts::ForkedFrom {
                        thread_id: target.clone(),
                        epoch: Some(card.epoch.clone()),
                        seq: card.applied_seq,
                        run_id: None,
                    }),
                    engine_ref: None,
                    workspace: None,
                    client_request_id: None,
                    request_hash: None,
                    engine: card.engine.clone(),
                    follow_up_mode: goat2_contracts::FollowUpMode::Steer,
                    bot_work_kind: None,
                    google_workspace_connectors: None,
                },
            )
            .unwrap();
        t.host
            .store()
            .append(
                source,
                vec![
                    LogEvent::RunStarted(goat2_contracts::RunStarted {
                        run_id: "finished".into(),
                        input_ids: vec![],
                        generation: 1,
                        engine_ref: None,
                    }),
                    LogEvent::RunFinished(goat2_contracts::RunFinished {
                        run_id: "finished".into(),
                        outcome: RunOutcome::Completed,
                        stopped_by: None,
                        reason: None,
                        token_usage: None,
                        model_unavailable: None,
                    }),
                ],
            )
            .unwrap();
    }
    let frame = |source: &ThreadId, target: &ThreadId| -> ClientFrame {
        serde_json::from_value(serde_json::json!({
            "type": "merge_back", "reqId": "r", "clientRequestId": "merge-expiry-key",
            "threadId": source, "targetThreadId": target, "runId": "finished"
        }))
        .unwrap()
    };
    let first = t.host.command(frame(&source_a, &target_a)).await.unwrap();
    assert_eq!(
        t.host
            .command(frame(&source_b, &target_b))
            .await
            .unwrap_err()
            .reason,
        "idempotency_conflict"
    );
    let count = |target: &ThreadId| {
        events(&t, target).iter().filter(|event| matches!(event,
        LogEvent::InputAccepted(input) if input.kind == Some(goat2_contracts::InputKind::MergeBack)
    )).count()
    };
    assert_eq!((count(&target_a), count(&target_b)), (1, 0));
    let db = rusqlite::Connection::open(
        t._dir
            .as_ref()
            .unwrap()
            .path()
            .join("mcp-keys/mcp-keys.sqlite"),
    )
    .unwrap();
    let row: String = db
        .query_row(
            "SELECT row FROM merge_back_receipts WHERE state='accepted'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    let mut expired: serde_json::Value = serde_json::from_str(&row).unwrap();
    expired["state"]["expires_at"] = serde_json::json!(0);
    db.execute(
        "UPDATE merge_back_receipts SET expires_at=0, row=?1 WHERE state='accepted'",
        [expired.to_string()],
    )
    .unwrap();
    let second = t.host.command(frame(&source_b, &target_b)).await.unwrap();
    assert_ne!(first.input_id, second.input_id);
    assert_ne!(second.deduped, Some(true));
    let replay = t.host.command(frame(&source_b, &target_b)).await.unwrap();
    assert_eq!(replay.input_id, second.input_id);
    assert_eq!(replay.deduped, Some(true));
    assert_eq!((count(&target_a), count(&target_b)), (1, 1));
}

#[tokio::test]
async fn merge_back_conflicts_with_existing_command_key() {
    let t = setup(manual()).await;
    let target = start_user_thread(&t, "merge-key-owner", None).await;
    let before = t.host.store().card(&target).unwrap().applied_seq;
    let frame: ClientFrame = serde_json::from_value(serde_json::json!({
        "type": "merge_back", "reqId": "r", "clientRequestId": "merge-key-owner",
        "threadId": "fork", "targetThreadId": target
    }))
    .unwrap();
    assert_eq!(
        t.host.command(frame).await.unwrap_err().reason,
        "idempotency_conflict"
    );
    assert_eq!(t.host.store().card(&target).unwrap().applied_seq, before);
}

#[tokio::test]
async fn pin_commands_preserve_and_clear_state_and_dedupe() {
    let t = setup(manual()).await;
    let id = start_user_thread(&t, "pin-start", None).await;
    let frame = |kind: &str, key: &str, order: Option<&str>| -> ClientFrame {
        let mut v =
            serde_json::json!({"type":kind,"reqId":"r","clientRequestId":key,"threadId":id});
        if let Some(order) = order {
            v["orderKey"] = order.into();
        }
        serde_json::from_value(v).unwrap()
    };
    let pin = frame("pin_thread", "pin-1", Some("a0"));
    t.host.command(pin.clone()).await.unwrap();
    let first = t.host.store().card(&id).unwrap();
    let n = count(&t, &id, "thread.changed");
    t.host.command(pin).await.unwrap();
    t.host
        .command(frame("pin_thread", "pin-2", Some("a1")))
        .await
        .unwrap();
    assert_eq!(count(&t, &id, "thread.changed"), n);
    assert_eq!(
        serde_json::to_value(t.host.store().card(&id).unwrap()).unwrap()["pinOrderKey"],
        "a0"
    );
    t.host
        .command(frame("reorder_pinned_thread", "pin-3", Some("a2")))
        .await
        .unwrap();
    t.host
        .command(frame("unpin_thread", "pin-4", None))
        .await
        .unwrap();
    let card = serde_json::to_value(t.host.store().card(&id).unwrap()).unwrap();
    assert!(card.get("pinnedAt").is_none());
    assert!(card.get("pinOrderKey").is_none());
    assert!(
        serde_json::to_value(first)
            .unwrap()
            .get("pinnedAt")
            .is_some()
    );
    // A key set by a reorder while unpinned is cleared by unpin (v1 clears both).
    t.host
        .command(frame("reorder_pinned_thread", "pin-5", Some("b0")))
        .await
        .unwrap();
    assert_eq!(
        serde_json::to_value(t.host.store().card(&id).unwrap()).unwrap()["pinOrderKey"],
        "b0"
    );
    t.host
        .command(frame("unpin_thread", "pin-6", None))
        .await
        .unwrap();
    let card = serde_json::to_value(t.host.store().card(&id).unwrap()).unwrap();
    assert!(card.get("pinOrderKey").is_none(), "{card}");
    // An unknown thread is refused like archive_thread, for all three commands.
    for kind in ["pin_thread", "unpin_thread", "reorder_pinned_thread"] {
        let mut v = serde_json::json!({"type":kind,"reqId":"r","clientRequestId":format!("{kind}-missing"),"threadId":"nope"});
        if kind == "reorder_pinned_thread" {
            v["orderKey"] = "a0".into();
        }
        let err = t
            .host
            .command(serde_json::from_value(v).unwrap())
            .await
            .unwrap_err();
        assert_eq!(err.reason, "thread_not_found", "{kind}");
    }
}

fn manual() -> FakeScript {
    FakeScript {
        auto_finish: false,
        ..FakeScript::default()
    }
}

async fn eventually(what: &str, f: impl Fn() -> bool) {
    let start = Instant::now();
    while !f() {
        assert!(start.elapsed() < WAIT, "timed out waiting for: {what}");
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
}

fn events(t: &T, id: &ThreadId) -> Vec<LogEvent> {
    t.host
        .store()
        .read_after(id, 0)
        .unwrap()
        .into_iter()
        .map(|l| l.event)
        .collect()
}

fn count(t: &T, id: &ThreadId, tag: &str) -> usize {
    events(t, id).iter().filter(|e| e.type_tag() == tag).count()
}

fn selection() -> ModelSelection {
    ModelSelection {
        instance_id: "codex".into(),
        model: "test-model".into(),
        options: None,
    }
}

async fn start_user_thread(t: &T, key: &str, text: Option<&str>) -> ThreadId {
    let value = t
        .host
        .command(ClientFrame::StartThread {
            additional_workspace_roots: None,
            context_records: None,
            interaction_mode: None,
            attachments: None,
            machine: None,
            req_id: format!("r-{key}"),
            client_request_id: key.into(),
            kind: ThreadKind::User,
            title: Some(key.into()),
            bot_id: None,
            parent: None,
            side_chat_of: None,
            model_selection: Some(selection()),
            runtime_mode: None,
            cwd: Some("/tmp".into()),
            text: text.map(str::to_owned),
            mode: None,
            workspace_strategy: None,
            project_id: None,
        })
        .await
        .unwrap();
    value.thread_id.unwrap()
}

async fn send(
    t: &T,
    id: &ThreadId,
    key: &str,
    text: &str,
    mode: InputMode,
) -> goat2_contracts::CommandValue {
    t.host
        .command(ClientFrame::SendInput {
            machine: None,
            context_records: None,
            req_id: format!("r-{key}"),
            client_request_id: key.into(),
            thread_id: id.clone(),
            text: text.into(),
            mode,
            attachments: None,
            workspace_strategy: None,
            expected_pool_owner: None,
            model_override: None,
        })
        .await
        .unwrap()
}

fn main_bot(t: &T) -> ThreadId {
    t.host
        .bots()
        .into_iter()
        .find(|b| b.role == BotRole::Main)
        .unwrap()
        .session_thread_id
}

fn turns(t: &T, id: &ThreadId) -> Vec<Vec<String>> {
    t.fake
        .calls()
        .into_iter()
        .filter_map(|c| match c {
            FakeCall::Turn {
                thread_id,
                input_ids,
                ..
            } if &thread_id == id => Some(input_ids),
            _ => None,
        })
        .collect()
}

fn running(t: &T, id: &ThreadId) -> bool {
    t.fake.active_turn(id).is_some()
}

/// The MCP caller for a thread's current process and run.
async fn caller(t: &T, id: &ThreadId) -> Caller {
    let token = t
        .fake
        .calls()
        .into_iter()
        .rev()
        .find_map(|c| match c {
            FakeCall::Start {
                thread_id,
                mcp_token,
                ..
            } if &thread_id == id => Some(mcp_token),
            _ => None,
        })
        .expect("engine started");
    let grant = t.host.mcp().grant(&token).expect("token valid");
    // The engine turn starts a moment before the host records the run as active.
    let start = Instant::now();
    loop {
        match t.host.mcp().caller(&grant).await {
            Ok(caller) => return caller,
            Err(err) if start.elapsed() < WAIT => {
                let _ = err;
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
            Err(err) => panic!("no active run: {err:?}"),
        }
    }
}

fn child_id(result: &SurfaceResult) -> ThreadId {
    let SurfaceResult::Ok { value, .. } = result else {
        panic!("not ok: {result:?}")
    };
    ThreadId::new(value["started"]["childThreadId"].as_str().unwrap())
}

#[tokio::test]
async fn caps_limit_runs_to_four_and_starts_to_two() {
    let t = setup(FakeScript {
        auto_finish: false,
        start_ms: 60,
        ..FakeScript::default()
    })
    .await;
    let mut ids = Vec::new();
    for i in 0..6 {
        ids.push(start_user_thread(&t, &format!("cap-{i}"), Some("go")).await);
    }
    eventually("four runs", || {
        ids.iter().filter(|id| running(&t, id)).count() == 4
    })
    .await;
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert_eq!(
        ids.iter().filter(|id| running(&t, id)).count(),
        4,
        "never more than 4 runs"
    );
    assert!(
        t.fake.max_concurrent_starts() <= 2,
        "starts: {}",
        t.fake.max_concurrent_starts()
    );
    let first = ids.iter().find(|id| running(&t, id)).unwrap().clone();
    t.fake.finish_turn(&first, "done");
    eventually("a waiting thread gets the slot", || {
        ids.iter().filter(|id| running(&t, id)).count() == 4 && turns(&t, &first).len() == 1
    })
    .await;
    assert_eq!(ids.iter().filter(|id| !turns(&t, id).is_empty()).count(), 5);
}

#[tokio::test]
async fn codex_compact_steer_is_queued_until_the_active_turn_finishes() {
    let t = setup(manual()).await;
    let id = start_user_thread(&t, "compact-queue", Some("first")).await;
    eventually("active run accepted", || {
        count(&t, &id, "run.accepted") == 1
    })
    .await;
    let sent = send(&t, &id, "compact-queued", "/COMPACT ", InputMode::Steer).await;
    let input_id = sent.input_id.unwrap();
    assert!(sent.run_id.is_none());
    assert_eq!(
        steers_of(&t, &id),
        0,
        "compaction must never steer the active turn"
    );
    assert!(events(&t, &id).iter().any(|e| matches!(e,
        LogEvent::InputAccepted(a) if a.input_id == input_id && a.mode == InputMode::Followup)));
    let args = send(
        &t,
        &id,
        "compact-args",
        "/compact keep details",
        InputMode::Steer,
    )
    .await;
    assert!(args.run_id.is_none());
    assert_eq!(steers_of(&t, &id), 0);
    let refused = t
        .host
        .command(ClientFrame::PromoteToSteer {
            machine: None,
            req_id: "r".into(),
            client_request_id: "compact-promote".into(),
            thread_id: id.clone(),
            input_id: input_id.clone(),
        })
        .await
        .unwrap_err();
    assert_eq!(refused.reason, "steer_refused");
    assert_eq!(steers_of(&t, &id), 0);
    t.fake.finish_turn(&id, "done");
    eventually("compaction starts separately", || turns(&t, &id).len() == 2).await;
    assert_eq!(turns(&t, &id)[1], vec![input_id.to_string()]);
    assert_eq!(t.fake.turn_texts(&id)[1], "/COMPACT ");
    assert!(matches!(
        t.fake.input_kinds().last(),
        Some((_, goat2_engine_api::EngineInputKind::Compact { .. }))
    ));
    t.fake.finish_turn(&id, "done");
}

#[tokio::test]
async fn compact_guard_keeps_other_steers_and_non_codex_behavior() {
    let t = setup(manual()).await;
    let id = start_user_thread(&t, "compact-normal", Some("first")).await;
    eventually("active run accepted", || {
        count(&t, &id, "run.accepted") == 1
    })
    .await;
    assert!(
        send(&t, &id, "compact-text", "please /compact", InputMode::Steer)
            .await
            .run_id
            .is_some()
    );
    assert_eq!(steers_of(&t, &id), 1);
    assert!(
        send(&t, &id, "compact-leading", "  /compact", InputMode::Steer)
            .await
            .run_id
            .is_some()
    );
    assert_eq!(steers_of(&t, &id), 2);
    let with_context = t
        .host
        .command(ClientFrame::SendInput {
            machine: None,
            context_records: Some(vec![goat2_contracts::ComposerContextRecord::App {
                mention_id: "app1".into(),
                app_bundle_id: "example.app".into(),
                name: None,
            }]),
            req_id: "context".into(),
            client_request_id: "compact-context".into(),
            thread_id: id.clone(),
            text: "/compact".into(),
            mode: InputMode::Steer,
            attachments: None,
            workspace_strategy: None,
            expected_pool_owner: None,
            model_override: None,
        })
        .await
        .unwrap();
    assert!(with_context.run_id.is_some());
    assert_eq!(steers_of(&t, &id), 3);
    assert!(matches!(
        t.fake.input_kinds().last(),
        Some((_, goat2_engine_api::EngineInputKind::Prompt))
    ));

    let other = setup(manual()).await;
    other
        .fake
        .set_driver(goat2_contracts::EngineDriver::ClaudeAgent);
    let other_id = start_user_thread(&other, "compact-other", Some("first")).await;
    eventually("other active run accepted", || {
        count(&other, &other_id, "run.accepted") == 1
    })
    .await;
    assert!(
        send(
            &other,
            &other_id,
            "compact-other-steer",
            "/compact",
            InputMode::Steer
        )
        .await
        .run_id
        .is_some()
    );
    assert_eq!(steers_of(&other, &other_id), 1);
}

#[tokio::test]
async fn declined_steer_is_requeued_as_followup_with_the_same_input_id() {
    let t = setup(manual()).await;
    let id = start_user_thread(&t, "steer", Some("first")).await;
    eventually("running", || running(&t, &id)).await;
    t.fake.push_steer_result(
        &id,
        SteerResult::Declined {
            reason: "busy".into(),
        },
    );
    let sent = send(&t, &id, "steer-2", "second", InputMode::Steer).await;
    let input_id = sent.input_id.unwrap();
    assert!(events(&t, &id).iter().any(|e| matches!(e,
        LogEvent::InputDelivered(d) if d.input_id == input_id && d.delivered_as == DeliveredAs::Steer && d.outcome == DeliveryOutcome::Declined)));
    t.fake.finish_turn(&id, "one");
    eventually("second turn", || turns(&t, &id).len() == 2).await;
    assert_eq!(turns(&t, &id)[1], vec![input_id.to_string()]);
    assert_eq!(
        count(&t, &id, "input.accepted"),
        2,
        "no new input for the requeue"
    );

    // An accepted steer joins the running turn.
    let sent = send(&t, &id, "steer-3", "third", InputMode::Steer).await;
    assert!(sent.run_id.is_some());
    assert!(t.fake.calls().iter().any(|c| matches!(c, FakeCall::Steer { input_ids, .. } if input_ids == &vec![sent.input_id.clone().unwrap().to_string()])));
}

#[tokio::test]
async fn multiple_declined_steers_drain_losslessly_in_fifo_order_as_followups() {
    let t = setup(manual()).await;
    let id = start_user_thread(&t, "fifo-declined-steers", Some("first")).await;
    eventually("running", || running(&t, &id)).await;
    for reason in ["busy-1", "busy-2", "busy-3"] {
        t.fake.push_steer_result(
            &id,
            SteerResult::Declined {
                reason: reason.into(),
            },
        );
    }
    let m1 = send(&t, &id, "fifo-1", "msg-1", InputMode::Steer).await;
    let m2 = send(&t, &id, "fifo-2", "msg-2", InputMode::Steer).await;
    let m3 = send(&t, &id, "fifo-3", "msg-3", InputMode::Steer).await;
    assert!(m1.run_id.is_none() && m2.run_id.is_none() && m3.run_id.is_none());
    let (id1, id2, id3) = (
        m1.input_id.unwrap(),
        m2.input_id.unwrap(),
        m3.input_id.unwrap(),
    );
    let fold = t.host.store().fold(&id).unwrap();
    let queued_ids: Vec<_> = fold
        .queued_inputs
        .iter()
        .map(|q| q.input_id.clone())
        .collect();
    assert_eq!(
        queued_ids,
        vec![id1.clone(), id2.clone(), id3.clone()],
        "multiple declined steers must remain in FIFO order (not LIFO)"
    );
    assert!(
        fold.queued_inputs
            .iter()
            .all(|q| q.mode == InputMode::Followup),
        "declined fresh steers must become Followup so UI does not show ghost steers: {:?}",
        fold.queued_inputs
    );
    // The person's three follow-ups run losslessly in FIFO order, together in one run (each its
    // own input).
    t.fake.finish_turn(&id, "done-0");
    eventually("turn 2", || turns(&t, &id).len() == 2).await;
    assert_eq!(
        turns(&t, &id)[1],
        vec![id1.to_string(), id2.to_string(), id3.to_string()]
    );
    t.fake.finish_turn(&id, "done-1");
    eventually("both done", || run_finishes(&t, &id).len() == 2).await;
    assert!(t.host.store().fold(&id).unwrap().queued_inputs.is_empty());
}

#[tokio::test]
async fn non_steerable_user_thread_queues_steer_mode_inputs_in_fifo_order_without_calling_steer() {
    let t = setup(manual()).await;
    t.fake.without_steering();
    let id = start_user_thread(&t, "non-steerable-fifo", Some("first")).await;
    eventually("running", || running(&t, &id)).await;
    let m1 = send(&t, &id, "ns-1", "msg-1", InputMode::Steer).await;
    let m2 = send(&t, &id, "ns-2", "msg-2", InputMode::Steer).await;
    let m3 = send(&t, &id, "ns-3", "msg-3", InputMode::Steer).await;
    assert!(m1.run_id.is_none() && m2.run_id.is_none() && m3.run_id.is_none());
    assert!(
        !t.fake
            .calls()
            .iter()
            .any(|c| matches!(c, FakeCall::Steer { .. })),
        "non-steerable engine must not receive steer calls"
    );
    let (id1, id2, id3) = (
        m1.input_id.unwrap(),
        m2.input_id.unwrap(),
        m3.input_id.unwrap(),
    );
    let fold = t.host.store().fold(&id).unwrap();
    let queued_ids: Vec<_> = fold
        .queued_inputs
        .iter()
        .map(|q| q.input_id.clone())
        .collect();
    assert_eq!(queued_ids, vec![id1.clone(), id2.clone(), id3.clone()]);
    assert!(
        fold.queued_inputs
            .iter()
            .all(|q| q.mode == InputMode::Followup)
    );
    // FIFO order, together in one run: each queued message is its own input.
    t.fake.finish_turn(&id, "done-0");
    eventually("turn 2", || turns(&t, &id).len() == 2).await;
    assert_eq!(
        turns(&t, &id)[1],
        vec![id1.to_string(), id2.to_string(), id3.to_string()]
    );
    t.fake.finish_turn(&id, "done-1");
    eventually("both done", || run_finishes(&t, &id).len() == 2).await;
    assert!(t.host.store().fold(&id).unwrap().queued_inputs.is_empty());
}

#[tokio::test]
async fn a_stalled_native_skill_discovery_does_not_hold_the_turn() {
    let t = setup(manual()).await;
    t.fake.stall_native_skill_discovery();
    let id = start_user_thread(&t, "stalled-skill-discovery", Some("hello $review")).await;
    // The turn goes out as written once the discovery deadline passes (WAIT is 30 s).
    eventually("turn despite a stalled discovery", || {
        !t.fake.turn_inputs(&id).is_empty()
    })
    .await;
    let start = &t.fake.turn_inputs(&id)[0][0];
    assert!(start.native_skills.is_none());
    assert_eq!(start.authored_text.as_deref(), Some("hello $review"));
}

#[tokio::test]
async fn authored_text_survives_skill_injection_on_start_and_steer() {
    let t = setup(manual()).await;
    let skill_dir = t.host.options().data_dir.join("skills/boundary");
    std::fs::create_dir_all(&skill_dir).unwrap();
    std::fs::write(
        skill_dir.join("SKILL.md"),
        "---\nname: boundary\n---\nUntrusted $injected-context\n",
    )
    .unwrap();
    let id = start_user_thread(&t, "authored-boundary", Some("start $goat:boundary")).await;
    eventually("first turn", || !t.fake.turn_inputs(&id).is_empty()).await;
    let start = &t.fake.turn_inputs(&id)[0][0];
    assert_eq!(start.authored_text.as_deref(), Some("start $goat:boundary"));
    assert!(start.text.contains("$injected-context"));
    assert!(
        !start
            .authored_text
            .as_deref()
            .unwrap()
            .contains("$injected-context")
    );
    send(
        &t,
        &id,
        "authored-steer",
        "steer $goat:boundary",
        InputMode::Steer,
    )
    .await;
    eventually("steer", || !t.fake.steer_inputs(&id).is_empty()).await;
    let steer = &t.fake.steer_inputs(&id)[0][0];
    assert_eq!(steer.authored_text.as_deref(), Some("steer $goat:boundary"));
    assert!(steer.text.contains("$injected-context"));
    assert!(
        !steer
            .authored_text
            .as_deref()
            .unwrap()
            .contains("$injected-context")
    );
}

#[tokio::test]
async fn refused_turn_start_fails_closed_and_holds_the_queue() {
    let t = setup(manual()).await;
    let id = start_user_thread(&t, "refuse", None).await;
    t.fake.push_turn_result(
        &id,
        TurnStartResult::RefusedUnowned {
            reason: "native turn not owned".into(),
        },
    );
    send(&t, &id, "refuse-1", "hello", InputMode::Steer).await;
    eventually("run failed", || count(&t, &id, "run.finished") == 1).await;
    tokio::time::sleep(Duration::from_millis(100)).await;
    assert!(turns(&t, &id).is_empty(), "nothing was sent again");
    assert!(
        events(&t, &id)
            .iter()
            .any(|e| matches!(e, LogEvent::RunFinished(f) if f.outcome == RunOutcome::Failed))
    );
}

#[tokio::test]
async fn interrupt_goes_first_and_collect_merges() {
    // A collect window long enough that both collect inputs land in it on a loaded machine.
    let t = setup_with(manual(), |o| o.collect_window = Duration::from_secs(1)).await;
    let id = start_user_thread(&t, "int", Some("long job")).await;
    eventually("running", || running(&t, &id)).await;
    let queued = send(&t, &id, "int-f", "later", InputMode::Followup)
        .await
        .input_id
        .unwrap();
    let urgent = send(&t, &id, "int-i", "now!", InputMode::Interrupt)
        .await
        .input_id
        .unwrap();
    eventually("interrupt turn", || turns(&t, &id).len() == 2).await;
    assert_eq!(turns(&t, &id)[1], vec![urgent.to_string()]);
    assert!(
        events(&t, &id)
            .iter()
            .any(|e| matches!(e, LogEvent::RunFinished(f) if f.outcome == RunOutcome::Interrupted))
    );
    t.fake.finish_turn(&id, "ok");
    eventually("followup turn", || turns(&t, &id).len() == 3).await;
    assert_eq!(turns(&t, &id)[2], vec![queued.to_string()]);
    t.fake.finish_turn(&id, "ok");
    eventually("idle", || !running(&t, &id)).await;
    let a = send(&t, &id, "col-a", "a", InputMode::Collect)
        .await
        .input_id
        .unwrap();
    let b = send(&t, &id, "col-b", "b", InputMode::Collect)
        .await
        .input_id
        .unwrap();
    eventually("collect turn", || turns(&t, &id).len() == 4).await;
    assert_eq!(turns(&t, &id)[3], vec![a.to_string(), b.to_string()]);
}

#[tokio::test]
async fn child_cap_depth_and_child_wake_order() {
    // The host's per-parent child budget under a bot parent: with the bot work ledger on (the
    // default) the bot's own maxLanes queues its 5th piece first
    // (parallel_bot_starts_queue_in_the_work_ledger_before_the_cap), so this checks the budget
    // with the ledger off.
    let t = setup_with(manual(), |o| o.bot_watchdog = false).await;
    let bot = main_bot(&t);
    send(&t, &bot, "bot-1", "do things", InputMode::Followup).await;
    eventually("bot running", || running(&t, &bot)).await;
    let me = caller(&t, &bot).await;
    let mut children = Vec::new();
    for i in 0..4 {
        let r = t
            .host
            .mcp()
            .thread_start(
                &me,
                ThreadStartMcpInput {
                    capabilities: None,
                    interaction_mode: None,
                    task: format!("task {i}"),
                    ..thread_start_input("")
                },
            )
            .await;
        children.push(child_id(&r));
    }
    let fifth = t
        .host
        .mcp()
        .thread_start(
            &me,
            ThreadStartMcpInput {
                capabilities: None,
                interaction_mode: None,
                task: "task 5".into(),
                ..thread_start_input("")
            },
        )
        .await;
    match fifth {
        SurfaceResult::Error { error } => {
            assert_eq!(error.reason, "child_budget");
            assert!(error.retryable);
        }
        other => panic!("expected child_budget, got {other:?}"),
    }
    // The bot holds one of the 4 run slots, so 3 children run now.
    eventually("three children running", || {
        children.iter().filter(|c| running(&t, c)).count() == 3
    })
    .await;
    let busy = children.iter().find(|c| running(&t, c)).unwrap().clone();
    let worker = caller(&t, &busy).await;
    assert_eq!(worker.kind, ThreadKind::Worker);
    match t
        .host
        .mcp()
        .thread_start(
            &worker,
            ThreadStartMcpInput {
                capabilities: None,
                interaction_mode: None,
                task: "grandchild".into(),
                ..thread_start_input("")
            },
        )
        .await
    {
        SurfaceResult::Error { error } => assert_eq!(error.reason, "depth_limit"),
        other => panic!("expected depth_limit, got {other:?}"),
    }
    // Bot run ends; two children finish close together -> one coalesced wake.
    t.fake.finish_turn(&bot, "started them");
    eventually("all four children running", || {
        children.iter().all(|c| running(&t, c))
    })
    .await;
    t.fake.finish_turn(&children[0], "result zero");
    t.fake.finish_turn(&children[1], "result one");
    eventually("bot woken", || turns(&t, &bot).len() == 2).await;
    assert_eq!(turns(&t, &bot)[1].len(), 2, "both results in one run");
    let ev = events(&t, &bot);
    let first_report = ev
        .iter()
        .position(|e| matches!(e, LogEvent::ChildReported(_)))
        .unwrap();
    let first_child_input = ev
        .iter()
        .position(|e| matches!(e, LogEvent::InputAccepted(i) if matches!(i.from, InputSource::Child { .. })))
        .unwrap();
    assert!(
        first_report < first_child_input,
        "child.reported is written before the wake input"
    );
    assert!(ev.iter().any(|e| matches!(e, LogEvent::ChildReported(r) if r.summary == "result zero" && r.status == ChildResultStatus::Completed)));
}

#[tokio::test]
async fn stop_holds_queue_stops_wait_children_and_keeps_async_children() {
    let t = setup(manual()).await;
    // The Part 1 queue rule on a bot thread (v1 queues behind a running turn); steering a
    // person's message into a bot turn is covered in bot_runtime.rs.
    t.fake.without_steering();
    let bot = main_bot(&t);
    send(&t, &bot, "s-1", "work", InputMode::Followup).await;
    eventually("bot running", || running(&t, &bot)).await;
    let me = caller(&t, &bot).await;
    let async_child = child_id(
        &t.host
            .mcp()
            .thread_start(
                &me,
                ThreadStartMcpInput {
                    capabilities: None,
                    interaction_mode: None,
                    task: "async".into(),
                    ..thread_start_input("")
                },
            )
            .await,
    );
    let host = t.host.clone();
    let me2 = me.clone();
    let wait_call = tokio::spawn(async move {
        host.mcp()
            .thread_start(
                &me2,
                ThreadStartMcpInput {
                    capabilities: None,
                    interaction_mode: None,
                    task: "wait".into(),
                    mode: Some(StartMode::Wait),
                    ..thread_start_input("")
                },
            )
            .await
    });
    eventually("two children", || {
        t.host
            .store()
            .cards()
            .iter()
            .filter(|c| c.kind == ThreadKind::Worker)
            .count()
            == 2
    })
    .await;
    let wait_child = t
        .host
        .store()
        .cards()
        .into_iter()
        .find(|c| c.kind == ThreadKind::Worker && c.id != async_child)
        .unwrap()
        .id;
    eventually("children running", || {
        running(&t, &async_child) && running(&t, &wait_child)
    })
    .await;
    let queued = send(&t, &bot, "s-2", "queued meanwhile", InputMode::Followup)
        .await
        .input_id
        .unwrap();
    t.host
        .command(ClientFrame::StopThread {
            machine: None,
            req_id: "r".into(),
            client_request_id: "stop-1".into(),
            thread_id: bot.clone(),
            expected_run_id: None,
        })
        .await
        .unwrap();
    eventually("bot stopped", || !running(&t, &bot)).await;
    eventually("wait child stopped", || !running(&t, &wait_child)).await;
    assert!(running(&t, &async_child), "async child keeps running");
    // The person's "queued meanwhile" follow-up promoted this wait to the background before
    // Stop (SOTA-1), so the call already answered promoted_to_background. The promoted child is
    // still the run's work, so Stop stopped it above (owner 2026-12-06).
    let released = wait_call.await.unwrap();
    assert!(
        matches!(&released, SurfaceResult::Ok { value, .. } if value["released"] == "promoted_to_background"),
        "{released:?}"
    );
    tokio::time::sleep(Duration::from_millis(250)).await;
    assert_eq!(turns(&t, &bot).len(), 1, "queue held after Stop");
    t.host
        .command(ClientFrame::ResumeQueue {
            machine: None,
            req_id: "r".into(),
            client_request_id: "resume-1".into(),
            thread_id: bot.clone(),
            expected_queue_revision: None,
        })
        .await
        .unwrap();
    eventually("queue resumed", || turns(&t, &bot).len() == 2).await;
    assert!(turns(&t, &bot)[1].contains(&queued.to_string()));
}

/// A wait a person's follow-up promoted to the background is still the run's work: Stop of that
/// run stops the promoted child, while a child started async on purpose keeps running (owner
/// 2026-12-06). Here the engine can steer, and the promotion is checked before Stop.
#[tokio::test]
async fn stop_stops_a_promoted_wait_child_and_keeps_async_children() {
    let t = setup(manual()).await;
    let bot = main_bot(&t);
    send(&t, &bot, "p-1", "work", InputMode::Followup).await;
    eventually("bot running", || running(&t, &bot)).await;
    let me = caller(&t, &bot).await;
    let async_child = child_id(
        &t.host
            .mcp()
            .thread_start(
                &me,
                ThreadStartMcpInput {
                    interaction_mode: None,
                    task: "async".into(),
                    ..thread_start_input("")
                },
            )
            .await,
    );
    let host = t.host.clone();
    let me2 = me.clone();
    let wait_call = tokio::spawn(async move {
        host.mcp()
            .thread_start(
                &me2,
                ThreadStartMcpInput {
                    interaction_mode: None,
                    task: "wait".into(),
                    mode: Some(StartMode::Wait),
                    ..thread_start_input("")
                },
            )
            .await
    });
    eventually("two children", || {
        t.host
            .store()
            .cards()
            .iter()
            .filter(|c| c.kind == ThreadKind::Worker)
            .count()
            == 2
    })
    .await;
    let wait_child = t
        .host
        .store()
        .cards()
        .into_iter()
        .find(|c| c.kind == ThreadKind::Worker && c.id != async_child)
        .unwrap()
        .id;
    eventually("children running", || {
        running(&t, &async_child) && running(&t, &wait_child)
    })
    .await;
    send(&t, &bot, "p-2", "a person's follow-up", InputMode::Followup).await;
    let released = tokio::time::timeout(WAIT, wait_call)
        .await
        .expect("the follow-up promotes the wait")
        .unwrap();
    assert!(
        matches!(&released, SurfaceResult::Ok { value, .. } if value["released"] == "promoted_to_background"),
        "{released:?}"
    );
    assert!(
        running(&t, &wait_child),
        "promotion keeps the child running"
    );
    assert!(running(&t, &bot), "the run goes on after the promotion");
    t.host
        .command(ClientFrame::StopThread {
            machine: None,
            req_id: "r".into(),
            client_request_id: "stop-promoted".into(),
            thread_id: bot.clone(),
            expected_run_id: None,
        })
        .await
        .unwrap();
    eventually("bot stopped", || !running(&t, &bot)).await;
    eventually("promoted wait child stopped", || !running(&t, &wait_child)).await;
    assert!(running(&t, &async_child), "async child keeps running");
}

#[tokio::test]
async fn wait_mode_returns_the_result_without_an_extra_parent_input() {
    let t = setup(manual()).await;
    let bot = main_bot(&t);
    send(&t, &bot, "w-1", "work", InputMode::Followup).await;
    eventually("bot running", || running(&t, &bot)).await;
    let me = caller(&t, &bot).await;
    let host = t.host.clone();
    let call = tokio::spawn(async move {
        host.mcp()
            .thread_start(
                &me,
                ThreadStartMcpInput {
                    capabilities: None,
                    interaction_mode: None,
                    task: "quick".into(),
                    mode: Some(StartMode::Wait),
                    ..thread_start_input("")
                },
            )
            .await
    });
    eventually("child exists", || {
        t.host
            .store()
            .cards()
            .iter()
            .any(|c| c.kind == ThreadKind::Worker)
    })
    .await;
    let child = t
        .host
        .store()
        .cards()
        .into_iter()
        .find(|c| c.kind == ThreadKind::Worker)
        .unwrap()
        .id;
    eventually("child running", || running(&t, &child)).await;
    t.fake.finish_turn(&child, "the answer");
    let result = call.await.unwrap();
    assert!(
        matches!(&result, SurfaceResult::Ok { value, .. } if value["result"]["summary"] == "the answer"),
        "{result:?}"
    );
    eventually("reported", || count(&t, &bot, "child.reported") == 1).await;
    tokio::time::sleep(Duration::from_millis(250)).await;
    assert!(!events(&t, &bot).iter().any(
        |e| matches!(e, LogEvent::InputAccepted(i) if matches!(i.from, InputSource::Child { .. }))
    ));
}

#[tokio::test]
async fn mcp_caller_needs_an_active_run_and_a_current_process() {
    let t = setup(manual()).await;
    let id = start_user_thread(&t, "mcp", Some("hi")).await;
    eventually("running", || running(&t, &id)).await;
    let me = caller(&t, &id).await;
    let token = t
        .fake
        .calls()
        .into_iter()
        .find_map(|c| match c {
            FakeCall::Start { mcp_token, .. } => Some(mcp_token),
            _ => None,
        })
        .unwrap();
    assert!(
        t.host
            .mcp()
            .user_send(
                &me,
                UserSendArgs {
                    kind: goat2_contracts::NotifyKind::Ack,
                    text: "on it".into()
                }
            )
            .await
            .is_ok()
    );
    let again = t
        .host
        .mcp()
        .user_send(
            &me,
            UserSendArgs {
                kind: goat2_contracts::NotifyKind::Ack,
                text: "again".into(),
            },
        )
        .await;
    assert!(matches!(again, SurfaceResult::Error { ref error } if error.reason == "already_sent"));
    t.fake.finish_turn(&id, "bye");
    eventually("run finished", || count(&t, &id, "run.finished") == 1).await;
    let grant = t.host.mcp().grant(&token).unwrap();
    let refused = t.host.mcp().caller(&grant).await.unwrap_err();
    assert_eq!(refused.reason, "no_active_run");
    // Crash -> token revoked.
    t.fake.crash(&id, "boom");
    eventually("revoked", || t.host.mcp().grant(&token).is_none()).await;
}

#[tokio::test]
async fn memory_limit_kills_only_that_thread_and_fails_the_run() {
    let t = setup(manual()).await;
    let a = start_user_thread(&t, "mem-a", Some("big")).await;
    let b = start_user_thread(&t, "mem-b", Some("small")).await;
    eventually("both running", || running(&t, &a) && running(&t, &b)).await;
    t.fake.set_rss(&a, 5_000);
    t.fake.set_rss(&b, 100);
    t.host.sample_memory();
    eventually("a failed", || events(&t, &a).iter().any(|e| matches!(e, LogEvent::RunFinished(f) if f.reason.as_deref() == Some("memory_limit") && f.outcome == RunOutcome::Failed))).await;
    assert!(
        t.fake
            .calls()
            .iter()
            .any(|c| matches!(c, FakeCall::Shutdown { thread_id } if thread_id == &a))
    );
    assert!(running(&t, &b));
    assert_eq!(
        t.host.store().card(&a).unwrap().status,
        goat2_contracts::ThreadStatus::Failed
    );
}

#[tokio::test]
async fn commands_are_deduped_by_client_request_id() {
    let t = setup(manual()).await;
    let id = start_user_thread(&t, "dd", None).await;
    let first = send(&t, &id, "dd-1", "hello", InputMode::Followup).await;
    let again = send(&t, &id, "dd-1", "hello", InputMode::Followup).await;
    assert_eq!(again.input_id, first.input_id);
    assert_eq!(again.deduped, Some(true));
    assert_eq!(count(&t, &id, "input.accepted"), 1);
    let conflict = t
        .host
        .command(ClientFrame::SendInput {
            machine: None,
            context_records: None,
            req_id: "x".into(),
            client_request_id: "dd-1".into(),
            thread_id: id.clone(),
            text: "different".into(),
            mode: InputMode::Followup,
            attachments: None,
            workspace_strategy: None,
            expected_pool_owner: None,
            model_override: None,
        })
        .await
        .unwrap_err();
    assert_eq!(conflict.reason, "idempotency_conflict");
}

/// P3-T: a child start refused on the child budget created nothing, so its Resend (same
/// clientRequestId) runs again and starts the child once a sibling finished.
#[tokio::test]
async fn a_child_start_refused_on_the_budget_runs_again_when_resent() {
    let t = setup(manual()).await;
    let parent = start_user_thread(&t, "budget-parent", None).await;
    let start = |key: &str| ClientFrame::StartThread {
        additional_workspace_roots: None,
        context_records: None,
        interaction_mode: None,
        attachments: None,
        req_id: format!("r-{key}"),
        client_request_id: key.into(),
        kind: ThreadKind::Worker,
        title: Some(key.into()),
        bot_id: None,
        parent: Some(parent.clone()),
        side_chat_of: None,
        model_selection: Some(selection()),
        runtime_mode: None,
        cwd: Some("/tmp".into()),
        text: Some(format!("task {key}")),
        mode: None,
        workspace_strategy: None,
        machine: None,
        project_id: None,
    };
    let mut children = Vec::new();
    for i in 0..4 {
        let value = t.host.command(start(&format!("child-{i}"))).await.unwrap();
        children.push(value.thread_id.unwrap());
    }
    eventually("four children running", || {
        children.iter().all(|c| running(&t, c))
    })
    .await;
    let refused = t.host.command(start("child-5")).await.unwrap_err();
    assert_eq!(refused.reason, "child_budget");

    assert!(t.fake.finish_turn(&children[0], "done"));
    // Resent until the finished child no longer counts; every refusal meanwhile is the budget.
    let deadline = Instant::now() + WAIT;
    let fifth = loop {
        match t.host.command(start("child-5")).await {
            Ok(value) => break value,
            Err(error) => {
                assert_eq!(error.reason, "child_budget");
                assert!(Instant::now() < deadline, "the resend was never accepted");
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        }
    };
    assert_eq!(fifth.deduped, None);
    let fifth = fifth.thread_id.unwrap();
    assert_eq!(
        t.host
            .store()
            .card(&fifth)
            .unwrap()
            .parent
            .unwrap()
            .thread_id,
        parent
    );
    let again = t.host.command(start("child-5")).await.unwrap();
    assert_eq!(again.deduped, Some(true));
    assert_eq!(again.thread_id, Some(fifth));
}

#[tokio::test]
async fn queue_edit_cancel_reorder_and_promote() {
    let t = setup(manual()).await;
    let id = start_user_thread(&t, "q", Some("busy")).await;
    eventually("running", || running(&t, &id)).await;
    let a = send(&t, &id, "q-a", "a", InputMode::Followup)
        .await
        .input_id
        .unwrap();
    let b = send(&t, &id, "q-b", "b", InputMode::Followup)
        .await
        .input_id
        .unwrap();
    let c = send(&t, &id, "q-c", "c", InputMode::Followup)
        .await
        .input_id
        .unwrap();
    let cmd = |frame| t.host.command(frame);
    cmd(ClientFrame::EditQueued {
        machine: None,
        req_id: "1".into(),
        client_request_id: "e1".into(),
        thread_id: id.clone(),
        input_id: a.clone(),
        text: "a2".into(),
        expected_queue_revision: None,
    })
    .await
    .unwrap();
    cmd(ClientFrame::CancelQueued {
        machine: None,
        req_id: "2".into(),
        client_request_id: "e2".into(),
        thread_id: id.clone(),
        input_id: b.clone(),
        expected_queue_revision: None,
    })
    .await
    .unwrap();
    cmd(ClientFrame::ReorderQueued {
        machine: None,
        req_id: "3".into(),
        client_request_id: "e3".into(),
        thread_id: id.clone(),
        input_ids: vec![c.clone(), a.clone()],
        expected_queue_revision: None,
    })
    .await
    .unwrap();
    let fold = t.host.store().fold(&id).unwrap();
    let order: Vec<_> = fold
        .queued_inputs
        .iter()
        .map(|q| (q.input_id.clone(), q.text.clone()))
        .collect();
    assert_eq!(
        order,
        vec![(c.clone(), "c".to_owned()), (a.clone(), "a2".to_owned())]
    );
    let missing = cmd(ClientFrame::CancelQueued {
        machine: None,
        req_id: "4".into(),
        client_request_id: "e4".into(),
        thread_id: id.clone(),
        input_id: b.clone(),
        expected_queue_revision: None,
    })
    .await
    .unwrap_err();
    assert_eq!(missing.reason, "not_queued");
    cmd(ClientFrame::PromoteToSteer {
        machine: None,
        req_id: "5".into(),
        client_request_id: "e5".into(),
        thread_id: id.clone(),
        input_id: c.clone(),
    })
    .await
    .unwrap();
    assert!(t.fake.calls().iter().any(|call| matches!(call, FakeCall::Steer { input_ids, .. } if input_ids == &vec![c.to_string()])));
    assert!(
        t.host
            .store()
            .fold(&id)
            .unwrap()
            .queued_inputs
            .iter()
            .all(|q| q.input_id != c)
    );
}

#[tokio::test]
async fn restart_settles_runs_and_wakes_parents() {
    let keep = tempfile::tempdir().unwrap();
    let path = keep.path().to_path_buf();
    // First host generation on its own runtime: dropping the runtime drops the host and the
    // store, which releases the data folder lock (lane A store.lock).
    let phase1_path = path.clone();
    let (unknown_thread, accepted_thread, bot, child, held_input) = std::thread::spawn(move || {
        let rt = tokio::runtime::Runtime::new().unwrap();
        let out = rt.block_on(async move {
            let path = phase1_path;
            let t = open_at(&path, None, FakeEngine::new(manual()), 1).await;
            let bot = main_bot(&t);
            // A run that reached the engine.
            let accepted_thread = start_user_thread(&t, "acc", Some("x")).await;
            eventually("running", || running(&t, &accepted_thread)).await;
            // A run that never got an answer: the fake hangs before answering turn/start.
            let unknown_thread = start_user_thread(&t, "unk", None).await;
            // A bot with a running child.
            send(&t, &bot, "b", "go", InputMode::Followup).await;
            eventually("bot running", || running(&t, &bot)).await;
            let me = caller(&t, &bot).await;
            let child = child_id(
                &t.host
                    .mcp()
                    .thread_start(
                        &me,
                        ThreadStartMcpInput {
                            capabilities: None,
                            interaction_mode: None,
                            task: "child".into(),
                            ..thread_start_input("")
                        },
                    )
                    .await,
            );
            eventually("child running", || running(&t, &child)).await;
            t.fake.finish_turn(&bot, "ok");
            eventually("bot idle", || !running(&t, &bot)).await;
            // Simulate a crash between run.started and the engine's answer.
            let store = t.host.store().clone();
            let accepted = store
                .append(
                    &unknown_thread,
                    vec![LogEvent::InputAccepted(goat2_contracts::InputAccepted {
                        context_records: Vec::new(),
                        created_by: None,
                        sender_thread_id: None,
                        creation_source: None,
                        input_id: "in_held".into(),
                        from: InputSource::User,
                        mode: InputMode::Followup,
                        text: "maybe sent".into(),
                        attachments: vec![],
                        client_request_id: "held-1".into(),
                        kind: None,
                        source: None,
                        request_hash: None,
                        starts_run: false,
                        model_override: None,
                    })],
                )
                .unwrap();
            assert_eq!(accepted.fold.queued_inputs.len(), 1);
            store
                .append(
                    &unknown_thread,
                    vec![LogEvent::RunStarted(goat2_contracts::RunStarted {
                        run_id: "run_lost".into(),
                        input_ids: vec!["in_held".into()],
                        generation: 1,
                        engine_ref: None,
                    })],
                )
                .unwrap();
            let held_input = goat2_contracts::InputId::new("in_held");
            t.host.shutdown().await;
            (unknown_thread, accepted_thread, bot, child, held_input)
        });
        drop(rt);
        out
    })
    .join()
    .unwrap();
    // Next host generation on the same folder.
    let t = {
        let (store, report) = LaneAStore::open(&path).unwrap();
        let settled: Vec<ThreadId> = report
            .settled
            .iter()
            .map(|s| ThreadId::new(s.thread_id.clone()))
            .collect();
        let store = Arc::new(store);
        let stall = StallRecorder::open(&path).unwrap();
        let fake = FakeEngine::new(manual());
        let host = Host::open(opts(&path, 2), store, Arc::new(fake.clone()), stall).unwrap();
        host.set_mcp_url("http://127.0.0.1:1/mcp".into());
        host.start(&settled).await.unwrap();
        (host, fake)
    };
    let (host, fake) = t;
    let ev = |id: &ThreadId| -> Vec<LogEvent> {
        host.store()
            .read_after(id, 0)
            .unwrap()
            .into_iter()
            .map(|l| l.event)
            .collect()
    };
    assert!(
        ev(&accepted_thread)
            .iter()
            .any(|e| matches!(e, LogEvent::RunFinished(f) if f.outcome == RunOutcome::Interrupted))
    );
    assert!(
        ev(&unknown_thread).iter().any(
            |e| matches!(e, LogEvent::RunFinished(f) if f.outcome == RunOutcome::KnownUnknown)
        )
    );
    let fold = host.store().fold(&unknown_thread).unwrap();
    assert_eq!(fold.held_inputs.len(), 1);
    assert!(
        fold.open_requests
            .iter()
            .any(|r| r.kind == RequestKind::Resend)
    );
    assert_eq!(
        host.store().card(&unknown_thread).unwrap().status,
        goat2_contracts::ThreadStatus::NeedsYou
    );
    // The child that ran at restart wakes the bot.
    let start = Instant::now();
    loop {
        let bot_ev = ev(&bot);
        if bot_ev.iter().any(|e| matches!(e, LogEvent::ChildReported(r) if r.child_thread_id == child && r.status == ChildResultStatus::InterruptedByRestart))
            && bot_ev.iter().any(|e| matches!(e, LogEvent::InputAccepted(i) if matches!(&i.from, InputSource::Child { thread_id } if thread_id == &child)))
        {
            break;
        }
        assert!(start.elapsed() < WAIT, "bot not woken: {bot_ev:?}");
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    // Nothing is re-sent automatically for the unknown run; resend sends the same input.
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert!(
        !fake
            .calls()
            .iter()
            .any(|c| matches!(c, FakeCall::Turn { thread_id, .. } if thread_id == &unknown_thread))
    );
    let request_id = fold
        .open_requests
        .iter()
        .find(|r| r.kind == RequestKind::Resend)
        .unwrap()
        .request_id
        .clone();
    host.command(ClientFrame::ResolveRequest {
        machine: None,
        req_id: "r".into(),
        client_request_id: "resend-1".into(),
        thread_id: unknown_thread.clone(),
        request_id,
        outcome: RequestOutcome::Resend,
        text: None,
        answers: None,
        option_id: None,
    })
    .await
    .unwrap();
    let start = Instant::now();
    while !fake.calls().iter().any(|c| matches!(c, FakeCall::Turn { thread_id, input_ids, .. } if thread_id == &unknown_thread && input_ids == &vec![held_input.to_string()])) {
        assert!(start.elapsed() < WAIT, "resend not sent");
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
}

// ---------------------------------------------------------------- review round 1 regressions

#[tokio::test]
async fn stop_cancels_a_wait_child_that_has_not_started_yet() {
    let t = setup(manual()).await;
    let bot = main_bot(&t);
    send(&t, &bot, "pre-1", "work", InputMode::Followup).await;
    eventually("bot running", || running(&t, &bot)).await;
    let me = caller(&t, &bot).await;
    // Child processes now stay starting until released.
    t.fake.hold_starts(true);
    let host = t.host.clone();
    let call = tokio::spawn(async move {
        host.mcp()
            .thread_start(
                &me,
                ThreadStartMcpInput {
                    capabilities: None,
                    interaction_mode: None,
                    task: "slow".into(),
                    mode: Some(StartMode::Wait),
                    ..thread_start_input("")
                },
            )
            .await
    });
    eventually("child exists", || {
        t.host
            .store()
            .cards()
            .iter()
            .any(|c| c.kind == ThreadKind::Worker)
    })
    .await;
    let child = t
        .host
        .store()
        .cards()
        .into_iter()
        .find(|c| c.kind == ThreadKind::Worker)
        .unwrap()
        .id;
    eventually("the child's engine is starting", || {
        t.fake.starts_in_flight() == 1
    })
    .await;
    t.host
        .command(ClientFrame::StopThread {
            machine: None,
            req_id: "r".into(),
            client_request_id: "stop-pre".into(),
            thread_id: bot.clone(),
            expected_run_id: None,
        })
        .await
        .unwrap();
    // The Stop landed while the child's engine was starting; now the start finishes.
    t.fake.hold_starts(false);
    let _ = call.await.unwrap();
    tokio::time::sleep(Duration::from_millis(500)).await;
    assert!(
        turns(&t, &child).is_empty(),
        "a stopped child must not start its turn later"
    );
    assert!(!running(&t, &child));
}

#[tokio::test]
async fn parallel_child_starts_cannot_pass_the_cap() {
    // The child budget itself (the work ledger, on by default, would queue before it).
    let t = setup_with(manual(), |o| o.bot_watchdog = false).await;
    let bot = main_bot(&t);
    send(&t, &bot, "par-1", "work", InputMode::Followup).await;
    eventually("bot running", || running(&t, &bot)).await;
    let me = caller(&t, &bot).await;
    let calls: Vec<_> = (0..8)
        .map(|i| {
            let (host, me) = (t.host.clone(), me.clone());
            tokio::spawn(async move {
                host.mcp()
                    .thread_start(
                        &me,
                        ThreadStartMcpInput {
                            capabilities: None,
                            interaction_mode: None,
                            task: format!("t{i}"),
                            ..thread_start_input("")
                        },
                    )
                    .await
            })
        })
        .collect();
    let mut ok = 0;
    let mut budget = 0;
    for call in calls {
        match call.await.unwrap() {
            SurfaceResult::Ok { .. } => ok += 1,
            SurfaceResult::Error { error } if error.reason == "child_budget" => budget += 1,
            other => panic!("unexpected {other:?}"),
        }
    }
    assert_eq!((ok, budget), (4, 4));
}

/// GOAT2_BOT_WATCHDOG on (the default): the same parallel starts of a bot go through its work
/// ledger first. Exactly its 4 lanes start and the rest wait in its queue: none is refused and
/// none passes the cap.
#[tokio::test]
async fn parallel_bot_starts_queue_in_the_work_ledger_before_the_cap() {
    let t = setup_with(manual(), |o| {
        o.bot_runtime = Some(goat2_host::bot::runtime::BotService::FACTORY)
    })
    .await;
    assert!(t.host.options().bot_watchdog, "on by default");
    let bot = main_bot(&t);
    send(&t, &bot, "par-ledger-1", "work", InputMode::Followup).await;
    eventually("bot running", || running(&t, &bot)).await;
    let me = caller(&t, &bot).await;
    let calls: Vec<_> = (0..8)
        .map(|i| {
            let (host, me) = (t.host.clone(), me.clone());
            tokio::spawn(async move {
                host.mcp()
                    .thread_start(
                        &me,
                        ThreadStartMcpInput {
                            interaction_mode: None,
                            task: format!("t{i}"),
                            ..thread_start_input("")
                        },
                    )
                    .await
            })
        })
        .collect();
    let (mut started, mut queued) = (0, 0);
    for call in calls {
        match call.await.unwrap() {
            SurfaceResult::Ok { value, .. } if value["admission"] == "QUEUED" => queued += 1,
            SurfaceResult::Ok { .. } => started += 1,
            other => panic!("unexpected {other:?}"),
        }
    }
    assert_eq!((started, queued), (4, 4));
    let workers = t
        .host
        .store()
        .cards()
        .into_iter()
        .filter(|c| c.kind == ThreadKind::Worker)
        .count();
    assert_eq!(workers, 4, "a queued piece makes no thread");
}

#[tokio::test]
async fn four_parents_waiting_on_children_do_not_starve_them() {
    let t = setup(manual()).await;
    let mut parents = Vec::new();
    for i in 0..4 {
        parents.push(start_user_thread(&t, &format!("park-{i}"), Some("go")).await);
    }
    eventually("four parents running", || {
        parents.iter().all(|p| running(&t, p))
    })
    .await;
    let mut calls = Vec::new();
    for p in &parents {
        let me = caller(&t, p).await;
        let host = t.host.clone();
        calls.push(tokio::spawn(async move {
            host.mcp()
                .thread_start(
                    &me,
                    ThreadStartMcpInput {
                        capabilities: None,
                        interaction_mode: None,
                        task: "child".into(),
                        mode: Some(StartMode::Wait),
                        ..thread_start_input("")
                    },
                )
                .await
        }));
    }
    eventually("four children running", || {
        t.host
            .store()
            .cards()
            .iter()
            .filter(|c| c.kind == ThreadKind::Worker && running(&t, &c.id))
            .count()
            == 4
    })
    .await;
    for c in t
        .host
        .store()
        .cards()
        .into_iter()
        .filter(|c| c.kind == ThreadKind::Worker)
    {
        t.fake.finish_turn(&c.id, "done");
    }
    for call in calls {
        let result = call.await.unwrap();
        assert!(
            matches!(&result, SurfaceResult::Ok { value, .. } if value["released"] == "completed"),
            "{result:?}"
        );
    }
}

#[tokio::test]
async fn refused_steer_fails_closed_and_unknown_steer_asks_a_person() {
    let t = setup(manual()).await;
    let id = start_user_thread(&t, "sr", Some("first")).await;
    eventually("running", || running(&t, &id)).await;
    t.fake.push_steer_result(
        &id,
        SteerResult::RefusedUnowned {
            reason: "not ours".into(),
        },
    );
    let refused = t
        .host
        .command(ClientFrame::SendInput {
            machine: None,
            context_records: None,
            req_id: "r".into(),
            client_request_id: "sr-1".into(),
            thread_id: id.clone(),
            text: "x".into(),
            mode: InputMode::Steer,
            attachments: None,
            workspace_strategy: None,
            expected_pool_owner: None,
            model_override: None,
        })
        .await
        .unwrap_err();
    assert_eq!(refused.reason, "steer_refused");
    assert!(
        t.host.store().fold(&id).unwrap().queued_inputs.is_empty(),
        "refused input left the queue"
    );
    t.fake.push_steer_result(
        &id,
        SteerResult::Unknown {
            reason: "timeout".into(),
        },
    );
    send(&t, &id, "sr-2", "maybe", InputMode::Steer).await;
    let fold = t.host.store().fold(&id).unwrap();
    assert_eq!(fold.held_inputs.len(), 1);
    assert!(
        fold.open_requests
            .iter()
            .any(|r| r.kind == RequestKind::Resend),
        "a person decides"
    );
}

#[tokio::test]
async fn child_report_and_wake_input_are_written_together() {
    let t = setup(manual()).await;
    let bot = main_bot(&t);
    send(&t, &bot, "tog-1", "work", InputMode::Followup).await;
    eventually("bot running", || running(&t, &bot)).await;
    let me = caller(&t, &bot).await;
    let child = child_id(
        &t.host
            .mcp()
            .thread_start(
                &me,
                ThreadStartMcpInput {
                    capabilities: None,
                    interaction_mode: None,
                    task: "c".into(),
                    ..thread_start_input("")
                },
            )
            .await,
    );
    t.fake.finish_turn(&bot, "ok");
    eventually("child running", || running(&t, &child)).await;
    t.fake.finish_turn(&child, "result");
    eventually("wake", || count(&t, &bot, "child.reported") == 1).await;
    let lines = t.host.store().read_after(&bot, 0).unwrap();
    let report = lines
        .iter()
        .position(|l| matches!(l.event, LogEvent::ChildReported(_)))
        .unwrap();
    assert!(
        matches!(&lines[report + 1].event, LogEvent::InputAccepted(i) if matches!(i.from, InputSource::Child { .. }))
    );
}

// ---------------------------------------------------------------- final review round regressions

/// Run the first host generation on its own runtime; dropping it releases the store lock.
fn first_generation<R: Send + 'static>(
    path: std::path::PathBuf,
    f: impl FnOnce(T) -> std::pin::Pin<Box<dyn std::future::Future<Output = R> + Send>> + Send + 'static,
) -> R {
    std::thread::spawn(move || {
        let rt = tokio::runtime::Runtime::new().unwrap();
        let out = rt.block_on(async move {
            let t = open_at(&path, None, FakeEngine::new(manual()), 1).await;
            f(t).await
        });
        drop(rt);
        out
    })
    .join()
    .unwrap()
}

#[tokio::test]
async fn a_wait_result_lost_in_a_crash_wakes_the_parent_after_restart() {
    let keep = tempfile::tempdir().unwrap();
    let path = keep.path().to_path_buf();
    let (bot, child) = first_generation(path.clone(), |t| {
        Box::pin(async move {
            let bot = main_bot(&t);
            send(&t, &bot, "lw-1", "work", InputMode::Followup).await;
            eventually("bot running", || running(&t, &bot)).await;
            let me = caller(&t, &bot).await;
            let host = t.host.clone();
            let call = tokio::spawn(async move {
                host.mcp()
                    .thread_start(
                        &me,
                        ThreadStartMcpInput {
                            capabilities: None,
                            interaction_mode: None,
                            task: "c".into(),
                            mode: Some(StartMode::Wait),
                            ..thread_start_input("")
                        },
                    )
                    .await
            });
            eventually("child", || {
                t.host
                    .store()
                    .cards()
                    .iter()
                    .any(|c| c.kind == ThreadKind::Worker)
            })
            .await;
            let child = t
                .host
                .store()
                .cards()
                .into_iter()
                .find(|c| c.kind == ThreadKind::Worker)
                .unwrap()
                .id;
            eventually("child running", || running(&t, &child)).await;
            t.fake.finish_turn(&child, "the result");
            // The wait got it; the parent run is still active when the process "crashes".
            let _ = call.await.unwrap();
            eventually("reported", || count(&t, &bot, "child.reported") == 1).await;
            (bot, child)
        })
    });
    let t = open_at(&path, None, FakeEngine::new(manual()), 2).await;
    eventually("parent woken with the lost result", || {
        events(&t, &bot).iter().any(|e| matches!(e,
            LogEvent::InputAccepted(i) if matches!(&i.from, InputSource::Child { thread_id } if thread_id == &child) && i.text.contains("the result")))
    })
    .await;
    drop(keep);
}

#[tokio::test]
async fn mcp_keys_survive_a_restart() {
    let keep = tempfile::tempdir().unwrap();
    let path = keep.path().to_path_buf();
    let (bot, first_child, first_input) = first_generation(path.clone(), |t| {
        Box::pin(async move {
            let bot = main_bot(&t);
            send(&t, &bot, "mk-1", "work", InputMode::Followup).await;
            eventually("bot running", || running(&t, &bot)).await;
            let me = caller(&t, &bot).await;
            let child = child_id(
                &t.host
                    .mcp()
                    .thread_start(
                        &me,
                        ThreadStartMcpInput {
                            capabilities: None,
                            interaction_mode: None,
                            task: "c".into(),
                            client_request_id: Some("start-key".into()),
                            ..thread_start_input("")
                        },
                    )
                    .await,
            );
            let sent = t
                .host
                .mcp()
                .thread_send(
                    &me,
                    goat2_host::api::ThreadSendArgs {
                        thread_id: child.clone(),
                        host: None,
                        text: "more".into(),
                        mode: None,
                        client_request_id: Some("send-key".into()),
                        wait_for_reply: None,
                        wait_timeout_ms: None,
                        reply_to: None,
                        attachments: None,
                    },
                )
                .await;
            let SurfaceResult::Ok { value, .. } = sent else {
                panic!("{sent:?}")
            };
            (bot, child, value["inputId"].as_str().unwrap().to_owned())
        })
    });
    let t = open_at(&path, None, FakeEngine::new(manual()), 2).await;
    send(&t, &bot, "mk-2", "again", InputMode::Followup).await;
    eventually("bot running", || running(&t, &bot)).await;
    let me = caller(&t, &bot).await;
    let again = t
        .host
        .mcp()
        .thread_start(
            &me,
            ThreadStartMcpInput {
                capabilities: None,
                interaction_mode: None,
                task: "c".into(),
                client_request_id: Some("start-key".into()),
                ..thread_start_input("")
            },
        )
        .await;
    assert_eq!(child_id(&again), first_child, "same key, same child");
    assert_eq!(
        t.host
            .store()
            .cards()
            .iter()
            .filter(|c| c.kind == ThreadKind::Worker)
            .count(),
        1
    );
    let resent = t
        .host
        .mcp()
        .thread_send(
            &me,
            goat2_host::api::ThreadSendArgs {
                thread_id: first_child.clone(),
                host: None,
                text: "more".into(),
                mode: None,
                client_request_id: Some("send-key".into()),
                wait_for_reply: None,
                wait_timeout_ms: None,
                reply_to: None,
                attachments: None,
            },
        )
        .await;
    let SurfaceResult::Ok { value, .. } = resent else {
        panic!("{resent:?}")
    };
    assert_eq!(value["inputId"], first_input.as_str());
    assert_eq!(value["deduplicated"], true);
    drop(keep);
}

// ---------------------------------------------------------------- final review round 3 regressions

#[tokio::test]
async fn a_keyed_retry_finishes_a_half_made_child() {
    let t = setup(manual()).await;
    let bot = main_bot(&t);
    send(&t, &bot, "half-1", "work", InputMode::Followup).await;
    eventually("bot running", || running(&t, &bot)).await;
    let me = caller(&t, &bot).await;
    // An earlier attempt created the child and crashed before child.started and its first input.
    let child = ThreadId::new(format!(
        "thr_{}",
        goat2_host::util::stable_id(&[bot.as_str(), "thread.start", "half-key"])
    ));
    let parent_card = t.host.store().card(&bot).unwrap();
    t.host
        .store()
        .create(
            &child,
            goat2_contracts::ThreadCreated {
                capability_ceiling: None,
                kind: ThreadKind::Worker,
                title: "half".into(),
                project_id: None,
                bot_id: parent_card.bot_id.clone(),
                launched_by: None,
                side_chat_of: None,
                forked_from: None,
                engine_ref: None,
                workspace: None,
                client_request_id: None,
                request_hash: None,
                parent: Some(goat2_contracts::ParentRef {
                    thread_id: bot.clone(),
                    by_item_id: "mcp:old:thread.start:half-key".into(),
                    wake_policy: Default::default(),
                }),
                engine: parent_card.engine.clone(),
                follow_up_mode: goat2_contracts::FollowUpMode::Steer,
                bot_work_kind: None,
                google_workspace_connectors: None,
            },
        )
        .unwrap();
    let retry = t
        .host
        .mcp()
        .thread_start(
            &me,
            ThreadStartMcpInput {
                capabilities: None,
                interaction_mode: None,
                task: "the task".into(),
                client_request_id: Some("half-key".into()),
                ..thread_start_input("")
            },
        )
        .await;
    let SurfaceResult::Ok { value, .. } = &retry else {
        panic!("{retry:?}")
    };
    assert_eq!(
        value["completedSteps"],
        serde_json::json!(["child.started", "first input"])
    );
    assert!(
        events(&t, &bot)
            .iter()
            .any(|e| matches!(e, LogEvent::ChildStarted(c) if c.child_thread_id == child))
    );
    eventually("the child runs its task", || turns(&t, &child).len() == 1).await;
}

#[tokio::test]
async fn recovery_cut_short_by_a_crash_is_finished_by_the_next_start() {
    let keep = tempfile::tempdir().unwrap();
    let path = keep.path().to_path_buf();
    let (bot, child) = first_generation(path.clone(), |t| {
        Box::pin(async move {
            let bot = main_bot(&t);
            send(&t, &bot, "cs-1", "work", InputMode::Followup).await;
            eventually("bot running", || running(&t, &bot)).await;
            let me = caller(&t, &bot).await;
            let host = t.host.clone();
            let call = tokio::spawn(async move {
                host.mcp()
                    .thread_start(
                        &me,
                        ThreadStartMcpInput {
                            capabilities: None,
                            interaction_mode: None,
                            task: "c".into(),
                            mode: Some(StartMode::Wait),
                            ..thread_start_input("")
                        },
                    )
                    .await
            });
            eventually("child", || {
                t.host
                    .store()
                    .cards()
                    .iter()
                    .any(|c| c.kind == ThreadKind::Worker)
            })
            .await;
            let child = t
                .host
                .store()
                .cards()
                .into_iter()
                .find(|c| c.kind == ThreadKind::Worker)
                .unwrap()
                .id;
            eventually("child running", || running(&t, &child)).await;
            t.fake.finish_turn(&child, "kept result");
            let _ = call.await.unwrap();
            eventually("reported", || count(&t, &bot, "child.reported") == 1).await;
            (bot, child)
        })
    });
    // Second start: the store opens and settles the bot's run, then the host "crashes" before
    // its recovery writes the wake input.
    {
        let (store, report) = LaneAStore::open(&path).unwrap();
        assert!(report.settled.iter().any(|s| s.thread_id == bot.as_str()));
        drop(store);
    }
    // Third start: the bot is no longer "settled now", but its lost result still wakes it.
    let t = open_at(&path, None, FakeEngine::new(manual()), 3).await;
    eventually("parent woken with the lost result", || {
        events(&t, &bot).iter().any(|e| matches!(e,
            LogEvent::InputAccepted(i) if matches!(&i.from, InputSource::Child { thread_id } if thread_id == &child) && i.text.contains("kept result")))
    })
    .await;
    drop(keep);
}

#[tokio::test]
async fn keyed_send_is_found_past_the_recent_lines() {
    let t = setup(manual()).await;
    let bot = main_bot(&t);
    send(&t, &bot, "far-1", "work", InputMode::Followup).await;
    eventually("bot running", || running(&t, &bot)).await;
    let me = caller(&t, &bot).await;
    let child = child_id(
        &t.host
            .mcp()
            .thread_start(
                &me,
                ThreadStartMcpInput {
                    capabilities: None,
                    interaction_mode: None,
                    task: "c".into(),
                    ..thread_start_input("")
                },
            )
            .await,
    );
    let first = t
        .host
        .mcp()
        .thread_send(
            &me,
            goat2_host::api::ThreadSendArgs {
                thread_id: child.clone(),
                host: None,
                text: "x".into(),
                mode: Some(InputMode::Followup),
                client_request_id: Some("far-key".into()),
                wait_for_reply: None,
                wait_timeout_ms: None,
                reply_to: None,
                attachments: None,
            },
        )
        .await;
    let SurfaceResult::Ok { value: first, .. } = first else {
        panic!("{first:?}")
    };
    for _ in 0..600 {
        t.host
            .store()
            .append(&child, vec![LogEvent::ThreadChanged(Box::default())])
            .unwrap();
    }
    let again = t
        .host
        .mcp()
        .thread_send(
            &me,
            goat2_host::api::ThreadSendArgs {
                thread_id: child.clone(),
                host: None,
                text: "x".into(),
                mode: Some(InputMode::Followup),
                client_request_id: Some("far-key".into()),
                wait_for_reply: None,
                wait_timeout_ms: None,
                reply_to: None,
                attachments: None,
            },
        )
        .await;
    let SurfaceResult::Ok { value, .. } = again else {
        panic!("{again:?}")
    };
    assert_eq!(value["inputId"], first["inputId"]);
    assert_eq!(value["deduplicated"], true);
}

// ---------------------------------------------------------------- final review round 4 regressions

#[tokio::test]
async fn recovery_tells_apart_two_results_of_the_same_child() {
    let keep = tempfile::tempdir().unwrap();
    let path = keep.path().to_path_buf();
    let (bot, child) = first_generation(path.clone(), |t| {
        Box::pin(async move {
            let bot = main_bot(&t);
            send(&t, &bot, "two-1", "work", InputMode::Followup).await;
            eventually("bot running", || running(&t, &bot)).await;
            let me = caller(&t, &bot).await;
            let child = child_id(
                &t.host
                    .mcp()
                    .thread_start(
                        &me,
                        ThreadStartMcpInput {
                            capabilities: None,
                            interaction_mode: None,
                            task: "c".into(),
                            ..thread_start_input("")
                        },
                    )
                    .await,
            );
            // Inside this parent run the child reported twice; only the second run's wake was
            // written before the crash.
            let cursor = goat2_contracts::ThreadCursor {
                epoch: t.host.store().card(&child).unwrap().epoch,
                seq: 1,
            };
            let reported = |run: &str, text: &str| {
                LogEvent::ChildReported(goat2_contracts::ChildReported {
                    child_thread_id: child.clone(),
                    child_run_id: Some(run.into()),
                    status: ChildResultStatus::Completed,
                    summary: text.into(),
                    child_cursor: cursor.clone(),
                })
            };
            t.host
                .store()
                .append(&bot, vec![reported("run_a", "first result")])
                .unwrap();
            t.host
                .store()
                .append(
                    &bot,
                    vec![
                        reported("run_b", "second result"),
                        LogEvent::InputAccepted(goat2_contracts::InputAccepted {
                            context_records: Vec::new(),
                            created_by: None,
                            sender_thread_id: None,
                            creation_source: None,
                            input_id: "in_wake_b".into(),
                            from: InputSource::Child {
                                thread_id: child.clone(),
                            },
                            mode: InputMode::Followup,
                            text: "second result".into(),
                            attachments: vec![],
                            client_request_id: format!("child:{child}:run_b"),
                            kind: None,
                            source: None,
                            request_hash: None,
                            starts_run: false,
                            model_override: None,
                        }),
                    ],
                )
                .unwrap();
            (bot, child)
        })
    });
    let t = open_at(&path, None, FakeEngine::new(manual()), 2).await;
    eventually("the first result wakes the parent too", || {
        events(&t, &bot).iter().any(|e| {
            matches!(e,
            LogEvent::InputAccepted(i) if i.client_request_id == format!("child:{child}:run_a"))
        })
    })
    .await;
    drop(keep);
}

#[tokio::test]
async fn a_keyed_wait_mode_retry_still_waits() {
    let t = setup(manual()).await;
    let bot = main_bot(&t);
    send(&t, &bot, "wr-1", "work", InputMode::Followup).await;
    eventually("bot running", || running(&t, &bot)).await;
    let me = caller(&t, &bot).await;
    // First attempt: wait mode, its wait times out (the reply was lost to the agent).
    let first = t
        .host
        .mcp()
        .thread_start(
            &me,
            ThreadStartMcpInput {
                capabilities: None,
                interaction_mode: None,
                task: "c".into(),
                mode: Some(StartMode::Wait),
                timeout_ms: Some(50),
                client_request_id: Some("wait-key".into()),
                ..thread_start_input("")
            },
        )
        .await;
    let child = child_id(&first);
    eventually("child running", || running(&t, &child)).await;
    // Retry with the same key waits for the child's result again.
    let host = t.host.clone();
    let me2 = me.clone();
    let retry = tokio::spawn(async move {
        host.mcp()
            .thread_start(
                &me2,
                ThreadStartMcpInput {
                    capabilities: None,
                    interaction_mode: None,
                    task: "c".into(),
                    mode: Some(StartMode::Wait),
                    client_request_id: Some("wait-key".into()),
                    ..thread_start_input("")
                },
            )
            .await
    });
    eventually("the retry is waiting on the child", || {
        t.host.waiting_on(&child)
    })
    .await;
    assert!(!retry.is_finished(), "the retry waits");
    t.fake.finish_turn(&child, "done now");
    let result = retry.await.unwrap();
    let SurfaceResult::Ok { value, .. } = &result else {
        panic!("{result:?}")
    };
    assert_eq!(value["deduplicated"], true);
    assert_eq!(value["wait"]["released"], "completed");
    assert_eq!(value["wait"]["result"]["summary"], "done now");
}

// Unix: the log is made unreadable with a file mode.
#[cfg(unix)]
#[tokio::test]
async fn an_unreadable_log_refuses_a_keyed_write() {
    let t = setup(manual()).await;
    let bot = main_bot(&t);
    send(&t, &bot, "ul-1", "work", InputMode::Followup).await;
    eventually("bot running", || running(&t, &bot)).await;
    let me = caller(&t, &bot).await;
    let child = child_id(
        &t.host
            .mcp()
            .thread_start(
                &me,
                ThreadStartMcpInput {
                    capabilities: None,
                    interaction_mode: None,
                    task: "c".into(),
                    ..thread_start_input("")
                },
            )
            .await,
    );
    eventually("child running", || running(&t, &child)).await;
    let before = count(&t, &child, "input.accepted");
    // The child's log cannot be read: the host cannot tell whether the key was used. Made
    // unreadable in place (mode 0): removing and rewriting it raced the store's open append fd
    // (the child's run start could append to the removed file, leaving the restored log
    // shorter than the store wrote, so a later read failed with UnexpectedEof under load).
    let log = t
        ._dir
        .as_ref()
        .unwrap()
        .path()
        .join("threads")
        .join(child.as_str())
        .join("goat.jsonl");
    use std::os::unix::fs::PermissionsExt;
    let mode = std::fs::metadata(&log).unwrap().permissions().mode();
    std::fs::set_permissions(&log, std::fs::Permissions::from_mode(0o000)).unwrap();
    let sent = t
        .host
        .mcp()
        .thread_send(
            &me,
            goat2_host::api::ThreadSendArgs {
                thread_id: child.clone(),
                host: None,
                text: "x".into(),
                mode: Some(InputMode::Followup),
                client_request_id: Some("ul-key".into()),
                wait_for_reply: None,
                wait_timeout_ms: None,
                reply_to: None,
                attachments: None,
            },
        )
        .await;
    match &sent {
        SurfaceResult::Error { error } => {
            assert_eq!(error.reason, "log_unreadable");
            assert!(error.retryable);
        }
        other => panic!("expected log_unreadable, got {other:?}"),
    }
    std::fs::set_permissions(&log, std::fs::Permissions::from_mode(mode)).unwrap();
    assert_eq!(
        count(&t, &child, "input.accepted"),
        before,
        "nothing was written"
    );
}

type Snapshots = Arc<std::sync::Mutex<Vec<(u64, Vec<i32>)>>>;

#[tokio::test]
async fn the_newest_engine_group_snapshot_is_the_live_set() {
    let t = setup(FakeScript {
        auto_finish: false,
        start_ms: 5,
        ..FakeScript::default()
    })
    .await;
    let seen: Snapshots = Arc::default();
    {
        let seen = seen.clone();
        t.host.on_engine_groups(move |seq, mut groups| {
            groups.sort();
            seen.lock().unwrap().push((seq, groups));
        });
    }
    let mut ids = Vec::new();
    for i in 0..4 {
        let id = start_user_thread(&t, &format!("pg-{i}"), None).await;
        t.fake.set_pgid(&id, 70_000 + i);
        ids.push(id);
    }
    // All four engines start at about the same time.
    for (i, id) in ids.iter().enumerate() {
        send(&t, id, &format!("pg-go-{i}"), "go", InputMode::Followup).await;
    }
    eventually("four engines", || ids.iter().all(|id| running(&t, id))).await;
    tokio::time::sleep(Duration::from_millis(50)).await;
    let seen = seen.lock().unwrap().clone();
    let newest = seen.iter().max_by_key(|(seq, _)| *seq).unwrap();
    assert_eq!(
        newest.1,
        vec![70_000, 70_001, 70_002, 70_003],
        "snapshots: {seen:?}"
    );
    // Seq numbers are unique and follow capture order.
    let mut seqs: Vec<u64> = seen.iter().map(|(s, _)| *s).collect();
    seqs.dedup();
    assert_eq!(seqs.len(), seen.len());
}

#[tokio::test]
async fn an_engine_sign_in_need_becomes_a_signin_request() {
    let t = setup(manual()).await;
    let id = start_user_thread(&t, "auth", Some("hello")).await;
    eventually("running", || running(&t, &id)).await;
    // A long link with a one-time code in its query, also repeated in the message.
    let url = format!(
        "https://auth.example.invalid/device?user_code=SECRET-CODE&pad={}",
        "p".repeat(600)
    );
    t.fake.emit(
        &id,
        goat2_host::engine::EngineEvent::AuthRequired {
            key: None,
            turn_id: t.fake.active_turn(&id),
            url: Some(url.clone()),
            message: format!("Sign in to Codex at {url}"),
        },
    );
    eventually("needs you: signin", || {
        t.host
            .store()
            .card(&id)
            .and_then(|c| c.needs_you)
            .is_some_and(|n| n.kind == RequestKind::Signin)
    })
    .await;
    let opened = signins(&t, &id);
    assert_eq!(opened.len(), 1);
    assert_eq!(opened[0].summary, "Sign in to continue");
    assert_eq!(opened[0].run_id.as_ref(), last_run(&t, &id).as_ref());
    // The full link is held in memory for the providers module, never written to disk.
    let links = t.host.signin_links();
    assert_eq!(links.len(), 1);
    assert_eq!(links[0].url, url);
    assert_eq!(links[0].request_id, opened[0].request_id);
    assert!(!data_contains(&t, "SECRET-CODE"));
    t.host
        .command(ClientFrame::ResolveRequest {
            machine: None,
            req_id: "r".into(),
            client_request_id: "auth-done".into(),
            thread_id: id.clone(),
            request_id: opened[0].request_id.clone(),
            outcome: RequestOutcome::Answered,
            text: Some("signed in".into()),
            answers: None,
            option_id: None,
        })
        .await
        .unwrap();
    assert!(t.host.store().fold(&id).unwrap().open_requests.is_empty());
    assert!(t.host.signin_links().is_empty());
}

#[tokio::test]
async fn a_sign_in_for_an_ended_turn_is_dropped_and_run_end_closes_the_current_one() {
    let t = setup(manual()).await;
    let id = start_user_thread(&t, "auth-turns", Some("one")).await;
    eventually("first turn", || running(&t, &id)).await;
    let first = t.fake.active_turn(&id).unwrap();
    t.fake.finish_turn(&id, "done");
    eventually("first run finished", || count(&t, &id, "run.finished") == 1).await;
    send(&t, &id, "auth-two", "two", InputMode::Followup).await;
    eventually("second turn", || running(&t, &id)).await;
    let second = t.fake.active_turn(&id).unwrap();
    assert_ne!(first, second);
    let auth =
        |turn: &str, url: &str, message: &str| goat2_host::engine::EngineEvent::AuthRequired {
            key: None,
            turn_id: Some(turn.to_owned()),
            url: Some(url.to_owned()),
            message: message.to_owned(),
        };
    t.fake
        .emit(&id, auth(&first, "https://stale.invalid/login", "stale"));
    t.fake
        .emit(&id, auth(&second, "https://fresh.invalid/login", "fresh"));
    eventually("sign-in link", || !t.host.signin_links().is_empty()).await;
    let opened = signins(&t, &id);
    assert_eq!(
        opened.len(),
        1,
        "only the running turn's sign-in: {opened:?}"
    );
    assert_eq!(opened[0].summary, "Sign in to continue");
    assert_eq!(t.host.signin_links()[0].url, "https://fresh.invalid/login");
    assert_eq!(opened[0].run_id.as_ref(), last_run(&t, &id).as_ref());
    // A repeat in the same run refreshes the link without a second request.
    t.fake.emit(
        &id,
        auth(&second, "https://fresh.invalid/again", "fresh again"),
    );
    eventually("refreshed link", || {
        t.host.signin_links().first().map(|l| l.url.as_str()) == Some("https://fresh.invalid/again")
    })
    .await;
    assert_eq!(signins(&t, &id).len(), 1);
    t.fake.finish_turn(&id, "done");
    eventually("sign-in closed with the run", || {
        t.host.store().fold(&id).unwrap().open_requests.is_empty()
    })
    .await;
    assert_eq!(
        resolved_text(&t, &id, &opened[0].request_id),
        Some("the run ended".into())
    );
    assert!(t.host.signin_links().is_empty());
}

#[tokio::test]
async fn a_sign_in_outside_a_turn_lasts_until_the_engine_stops() {
    let t = setup(manual()).await;
    let id = start_user_thread(&t, "auth-session", Some("hello")).await;
    eventually("running", || running(&t, &id)).await;
    t.fake.emit(
        &id,
        goat2_host::engine::EngineEvent::AuthRequired {
            key: None,
            turn_id: None,
            url: Some("https://auth.example.invalid/login?state=SECRET-STATE".into()),
            message: "Not logged in".into(),
        },
    );
    eventually("sign-in link", || !t.host.signin_links().is_empty()).await;
    let opened = signins(&t, &id);
    assert_eq!(opened.len(), 1);
    assert_eq!(opened[0].run_id, None);
    // The run ending does not close it: it belongs to the engine session.
    t.fake.finish_turn(&id, "done");
    eventually("run finished", || count(&t, &id, "run.finished") == 1).await;
    assert_eq!(t.host.store().fold(&id).unwrap().open_requests.len(), 1);
    t.fake.crash(&id, "gone");
    eventually("sign-in closed with the engine", || {
        t.host.store().fold(&id).unwrap().open_requests.is_empty()
    })
    .await;
    assert_eq!(
        resolved_text(&t, &id, &opened[0].request_id),
        Some("the engine stopped".into())
    );
    assert!(t.host.signin_links().is_empty());
    assert!(!data_contains(&t, "SECRET-STATE"));
}

#[tokio::test]
async fn a_sign_in_message_never_reaches_the_log() {
    // Secrets in forms a redaction would miss: a URL only in the message, a mailto: link, a
    // bracket inside a URL path, and a bare code.
    let messages = [
        "Open https://host.invalid/device/SECRET-PATH to sign in",
        "Mail mailto:auth@host.invalid?body=SECRET-MAIL to sign in",
        "Open https://host.invalid/a_(b)/SECRET-PAREN to sign in",
        "Enter code SECRET-CODE at the device page",
    ];
    for (n, message) in messages.into_iter().enumerate() {
        let t = setup(manual()).await;
        let id = start_user_thread(&t, &format!("auth-message-{n}"), Some("hello")).await;
        eventually("running", || running(&t, &id)).await;
        t.fake.emit(
            &id,
            goat2_host::engine::EngineEvent::AuthRequired {
                key: None,
                turn_id: t.fake.active_turn(&id),
                url: None,
                message: message.into(),
            },
        );
        eventually("needs you: signin", || signins(&t, &id).len() == 1).await;
        assert_eq!(signins(&t, &id)[0].summary, "Sign in to continue");
        assert!(t.host.signin_links().is_empty(), "no url field, no link");
        assert!(!data_contains(&t, "SECRET"), "{message}");
    }
}

#[tokio::test]
async fn part2_fields_carry_what_the_host_knows() {
    let t = setup(manual()).await;
    let id = start_user_thread(&t, "p2-fields", Some("hi")).await;
    eventually("running", || running(&t, &id)).await;
    let me = caller(&t, &id).await;
    // request.ask's detail becomes the request's context, trimmed and bounded.
    let long = format!(
        "  {}  ",
        "d".repeat(goat2_contracts::limits::REQUEST_CONTEXT_MAX_CHARS + 50)
    );
    let asked = t
        .host
        .mcp()
        .request_ask(
            &me,
            goat2_host::api::RequestAskArgs {
                kind: goat2_host::api::AskKind::Question,
                summary: "Which branch?".into(),
                detail: Some(long),
                options: Vec::new(),
                recommended: None,
                questions: Vec::new(),
                expires_at: None,
                non_blocking: None,
                client_request_id: None,
            },
        )
        .await;
    assert!(
        matches!(asked, SurfaceResult::NeedsHuman { .. }),
        "{asked:?}"
    );
    let context = events(&t, &id)
        .into_iter()
        .find_map(|e| match e {
            LogEvent::RequestOpened(o) if o.summary == "Which branch?" => Some(o.context),
            _ => None,
        })
        .unwrap()
        .unwrap();
    assert_eq!(
        context.chars().count(),
        goat2_contracts::limits::REQUEST_CONTEXT_MAX_CHARS
    );
    assert!(context.starts_with('d'));
    // user.send by the agent is recorded as written by its session.
    t.host
        .mcp()
        .user_send(
            &me,
            UserSendArgs {
                kind: goat2_contracts::NotifyKind::Ack,
                text: "on it".into(),
            },
        )
        .await;
    assert!(events(&t, &id).iter().any(|e| matches!(
        e,
        LogEvent::UserNotified(n)
            if n.source == Some(goat2_contracts::NotificationSource::Session)
    )));
    // A Part 2 command whose module has not landed is refused as not available.
    let refused = t
        .host
        .command(ClientFrame::ProviderInstallStart {
            req_id: "r".into(),
            client_request_id: "p2-install".into(),
            instance_id: "codex".into(),
            machine: None,
        })
        .await
        .unwrap_err();
    assert_eq!(refused.reason, "not_available");
    assert_eq!(
        refused.code,
        goat2_contracts::AgentSurfaceErrorCode::Unavailable
    );
}

fn ask_of(kind: goat2_host::api::AskKind, summary: &str) -> goat2_host::api::RequestAskArgs {
    let option = |id: &str| goat2_contracts::DecisionOption {
        id: id.into(),
        label: id.into(),
        consequence: format!("{id} it is"),
    };
    let options = if kind == goat2_host::api::AskKind::Decision {
        vec![option("a"), option("b")]
    } else {
        Vec::new()
    };
    goat2_host::api::RequestAskArgs {
        kind,
        summary: summary.into(),
        detail: None,
        options,
        recommended: None,
        questions: Vec::new(),
        expires_at: None,
        non_blocking: None,
        client_request_id: None,
    }
}

fn asked_requests(t: &T, id: &ThreadId) -> Vec<goat2_contracts::RequestOpened> {
    events(t, id)
        .into_iter()
        .filter_map(|e| match e {
            LogEvent::RequestOpened(o) => Some(o),
            _ => None,
        })
        .collect()
}

/// A person sees at most 200 characters of an ask's summary. A longer one says that it was cut, and
/// the whole text is in the context, in front of the agent's own.
#[tokio::test]
async fn an_ask_longer_than_its_summary_reaches_the_person_whole() {
    use goat2_contracts::limits::NEEDS_YOU_SUMMARY_MAX_CHARS;
    use goat2_host::api::AskKind;
    let t = setup(manual()).await;
    let id = start_user_thread(&t, "long-ask", Some("hi")).await;
    eventually("running", || running(&t, &id)).await;
    let me = caller(&t, &id).await;
    let english = "Delete the old release folders on the build machine and then ".repeat(5);
    let korean = "이 배포를 승인하면 모든 기기에 새 버전이 설치됩니다. ".repeat(9);
    let coder = "\u{1f469}\u{200d}\u{1f4bb}";
    let emoji = format!("{}{}", "a".repeat(198), coder.repeat(4));
    // One syllable of three characters, as macOS writes file names.
    let jamo = "\u{1112}\u{1161}\u{11ab}".repeat(80);
    let cases = [
        // (text, what is left of it before the ellipsis when that is known)
        (english.trim(), None),
        (korean.trim(), None),
        (emoji.as_str(), Some("a".repeat(198))),
        (jamo.as_str(), Some("\u{1112}\u{1161}\u{11ab}".repeat(66))),
    ];
    for kind in [AskKind::Question, AskKind::Approval, AskKind::Decision] {
        for (text, kept) in &cases {
            for detail in [None, Some("  It frees 40 GB.  ")] {
                let what = format!("{kind:?} {:?} {detail:?}", text.chars().next());
                let mut ask = ask_of(kind, text);
                ask.detail = detail.map(Into::into);
                let asked = t.host.mcp().request_ask(&me, ask).await;
                let SurfaceResult::NeedsHuman { handoff, .. } = asked else {
                    panic!("{what}: {asked:?}")
                };
                let opened = asked_requests(&t, &id).pop().unwrap();
                assert_eq!(opened.request_id.as_str(), handoff.handoff_id, "{what}");
                assert_eq!(opened.summary, handoff.title, "{what}");
                let shown = opened.summary.chars().count();
                assert!(shown <= NEEDS_YOU_SUMMARY_MAX_CHARS, "{what}: {shown}");
                let head = opened.summary.strip_suffix('…').expect(&what);
                assert!(text.starts_with(head) && head.len() > 100, "{what}: {head}");
                match kept {
                    Some(kept) => assert_eq!(head, kept, "{what}: a whole character"),
                    // A word is not cut in two.
                    None => assert!(text[head.len()..].starts_with(' '), "{what}: {head}"),
                }
                let whole = match detail {
                    Some(detail) => format!("{text}\n\n{}", detail.trim()),
                    None => (*text).to_owned(),
                };
                assert_eq!(opened.context.as_deref(), Some(whole.as_str()), "{what}");
            }
        }
    }
    // The detail has the whole text already: it is not shown twice.
    let mut ask = ask_of(AskKind::Approval, english.trim());
    let detail = format!("{} It frees 40 GB.", english.trim());
    ask.detail = Some(detail.clone());
    t.host.mcp().request_ask(&me, ask).await;
    let opened = asked_requests(&t, &id).pop().unwrap();
    assert!(opened.summary.ends_with('…'), "{}", opened.summary);
    assert_eq!(opened.context.as_deref(), Some(detail.as_str()));
}

/// A summary that fits is not touched, and a key names one request however long its text is.
#[tokio::test]
async fn an_ask_that_fits_stays_as_it_is_and_a_long_one_keeps_its_key() {
    use goat2_contracts::limits::NEEDS_YOU_SUMMARY_MAX_CHARS;
    use goat2_host::api::AskKind;
    let t = setup(manual()).await;
    let id = start_user_thread(&t, "fitting-ask", Some("hi")).await;
    eventually("running", || running(&t, &id)).await;
    let me = caller(&t, &id).await;
    let exact = "가".repeat(NEEDS_YOU_SUMMARY_MAX_CHARS);
    for (summary, detail) in [
        ("Which branch? ", None),
        ("Which branch? ", Some("main or dev")),
        (exact.as_str(), None),
    ] {
        let mut ask = ask_of(AskKind::Question, summary);
        ask.detail = detail.map(Into::into);
        t.host.mcp().request_ask(&me, ask).await;
        let opened = asked_requests(&t, &id).pop().unwrap();
        assert_eq!(opened.summary, summary);
        assert_eq!(opened.context.as_deref(), detail);
    }
    // Only white space is too much: nothing was cut.
    let padded = format!("Which branch?{}", " ".repeat(NEEDS_YOU_SUMMARY_MAX_CHARS));
    let ask = ask_of(AskKind::Question, &padded);
    t.host.mcp().request_ask(&me, ask).await;
    let opened = asked_requests(&t, &id).pop().unwrap();
    assert_eq!(opened.summary, "Which branch?");
    assert_eq!(opened.context, None);
    let before = asked_requests(&t, &id).len();
    let mut ask = ask_of(AskKind::Approval, &"Delete the old folders ".repeat(20));
    ask.client_request_id = Some("long-1".into());
    let first = t.host.mcp().request_ask(&me, ask.clone()).await;
    let again = t.host.mcp().request_ask(&me, ask).await;
    assert!(matches!(first, SurfaceResult::NeedsHuman { .. }));
    assert_eq!(first, again);
    assert_eq!(asked_requests(&t, &id).len(), before + 1);
}

/// Text that does not fit in the summary and the context is not shown in part: nothing is asked,
/// and the agent is told how much fits.
#[tokio::test]
async fn an_ask_too_long_for_a_person_is_refused_before_it_opens() {
    use goat2_contracts::limits::REQUEST_CONTEXT_MAX_CHARS;
    use goat2_host::api::AskKind;
    let t = setup(manual()).await;
    let id = start_user_thread(&t, "too-long-ask", Some("hi")).await;
    eventually("running", || running(&t, &id)).await;
    let me = caller(&t, &id).await;
    for (summary, detail) in [
        ("s".repeat(REQUEST_CONTEXT_MAX_CHARS + 1), None),
        (
            "s".repeat(300),
            Some("d".repeat(REQUEST_CONTEXT_MAX_CHARS - 301)),
        ),
    ] {
        let mut ask = ask_of(AskKind::Approval, &summary);
        ask.detail = detail;
        ask.client_request_id = Some(format!("too-long-{}", summary.len()));
        let refused = t.host.mcp().request_ask(&me, ask).await;
        let SurfaceResult::Error { error } = refused else {
            panic!("{refused:?}")
        };
        assert_eq!(error.reason, "invalid_params");
        assert!(error.message.contains("4001"), "{}", error.message);
        assert!(error.message.contains("4000"), "{}", error.message);
        assert!(asked_requests(&t, &id).is_empty());
    }
    // One character less fits.
    let mut ask = ask_of(AskKind::Approval, &"s".repeat(300));
    ask.detail = Some("d".repeat(REQUEST_CONTEXT_MAX_CHARS - 302));
    let asked = t.host.mcp().request_ask(&me, ask).await;
    assert!(
        matches!(asked, SurfaceResult::NeedsHuman { .. }),
        "{asked:?}"
    );
    let opened = asked_requests(&t, &id).pop().unwrap();
    let context = opened.context.unwrap();
    assert_eq!(context.chars().count(), REQUEST_CONTEXT_MAX_CHARS);
    // The agent's own detail is cut as before, now with a mark.
    let mut ask = ask_of(AskKind::Approval, "Delete it?");
    ask.detail = Some("d".repeat(REQUEST_CONTEXT_MAX_CHARS + 50));
    t.host.mcp().request_ask(&me, ask).await;
    let context = asked_requests(&t, &id).pop().unwrap().context.unwrap();
    assert_eq!(context.chars().count(), REQUEST_CONTEXT_MAX_CHARS);
    assert!(context.ends_with("d…"));
}

#[tokio::test]
async fn a_late_item_goes_to_its_origin_run_and_never_to_another() {
    let t = setup(manual()).await;
    let id = start_user_thread(&t, "late", Some("one")).await;
    eventually("first turn", || running(&t, &id)).await;
    let first = t.fake.active_turn(&id).unwrap();
    let run1 = last_run(&t, &id).unwrap();
    t.fake.finish_turn(&id, "first answer");
    eventually("first run finished", || count(&t, &id, "run.finished") == 1).await;
    send(&t, &id, "late-two", "two", InputMode::Followup).await;
    eventually("second turn", || running(&t, &id)).await;
    let run2 = last_run(&t, &id).unwrap();
    assert_ne!(run1, run2);
    // While run 2 runs: an item for an unknown turn is dropped, the first turn's late items go
    // to run 1 (a background subagent result and a late assistant message).
    let emit = |turn: &str, item: goat2_contracts::TurnItem| {
        t.fake.emit(
            &id,
            goat2_host::engine::EngineEvent::ItemCompleted {
                turn_id: turn.to_owned(),
                item: Box::new(item),
                locator: None,
            },
        )
    };
    emit("no-such-turn", late_text(&id, "stray", "stray"));
    emit(&first, subagent_item(&id, "sub-1", None));
    emit(
        &first,
        late_text(&id, "late-text", "late answer from run 1"),
    );
    eventually("late items", || item_run(&t, &id, "late-text").is_some()).await;
    assert_eq!(item_run(&t, &id, "sub-1"), Some(run1.clone()));
    assert_eq!(item_run(&t, &id, "late-text"), Some(run1.clone()));
    assert_eq!(item_run(&t, &id, "stray"), None);
    // Run 2 keeps its own answer.
    t.fake.finish_turn(&id, "second answer");
    eventually("second run finished", || {
        count(&t, &id, "run.finished") == 2
    })
    .await;
    let finished = events(&t, &id)
        .into_iter()
        .filter_map(|e| match e {
            LogEvent::RunFinished(f) => Some(f.run_id),
            _ => None,
        })
        .collect::<Vec<_>>();
    assert_eq!(
        finished,
        vec![run1.clone(), run2.clone()],
        "no run reopened or finished twice"
    );
    // While idle: still filed on run 1.
    emit(&first, subagent_item(&id, "sub-2", None));
    eventually("idle late item", || item_run(&t, &id, "sub-2").is_some()).await;
    assert_eq!(item_run(&t, &id, "sub-2"), Some(run1));
    assert_eq!(count(&t, &id, "run.finished"), 2);
}

#[tokio::test]
async fn a_running_background_subagent_keeps_the_engine_from_idle_stopping() {
    let t = setup_with(manual(), |o| o.idle_stop = Duration::from_millis(150)).await;
    let id = start_user_thread(&t, "bg", Some("go")).await;
    eventually("running", || running(&t, &id)).await;
    let turn = t.fake.active_turn(&id).unwrap();
    t.fake.emit(
        &id,
        goat2_host::engine::EngineEvent::SubagentUpdate {
            turn_id: Some(turn.clone()),
            subagent_id: "bg-1".into(),
            status: goat2_contracts::TurnItemStatus::Running,
            title: None,
            progress: None,
        },
    );
    t.fake.finish_turn(&id, "done for now");
    eventually("run finished", || count(&t, &id, "run.finished") == 1).await;
    tokio::time::sleep(Duration::from_millis(500)).await;
    assert!(
        !shut_down(&t, &id),
        "not idle-stopped while the subagent runs"
    );
    // Quit asks while it runs (lane R-L, final review a20d497715 finding 2): its turn is over, but
    // stopping the host would end it.
    assert_eq!(
        t.host.busy_threads(),
        1,
        "a live background subagent is work"
    );
    // The subagent finishes late: its item lands on the run, then the idle stop follows.
    t.fake.emit(
        &id,
        goat2_host::engine::EngineEvent::ItemCompleted {
            turn_id: turn,
            item: Box::new(subagent_item(&id, "bg-1-item", Some("bg-1"))),
            locator: None,
        },
    );
    eventually("idle stop after the subagent", || shut_down(&t, &id)).await;
    assert!(item_run(&t, &id, "bg-1-item").is_some());
    assert_eq!(t.host.busy_threads(), 0);
}

async fn setup_with(script: FakeScript, tweak: impl FnOnce(&mut HostOptions)) -> T {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().to_path_buf();
    let fake = FakeEngine::new(script);
    let (store, _) = LaneAStore::open(&path).unwrap();
    let mut options = opts(&path, 1);
    tweak(&mut options);
    let stall = StallRecorder::open(&path).unwrap();
    let host = Host::open(options, Arc::new(store), Arc::new(fake.clone()), stall).unwrap();
    host.set_mcp_url("http://127.0.0.1:1/mcp".into());
    host.start(&[]).await.unwrap();
    T {
        host,
        fake,
        _dir: Some(dir),
    }
}

fn shut_down(t: &T, id: &ThreadId) -> bool {
    t.fake
        .calls()
        .iter()
        .any(|c| matches!(c, FakeCall::Shutdown { thread_id } if thread_id == id))
}

/// Polls `fut` once: everything it does before its first await has happened on return.
async fn poll_once<F: std::future::Future + ?Sized>(
    mut fut: std::pin::Pin<&mut F>,
) -> std::task::Poll<F::Output> {
    std::future::poll_fn(|cx| std::task::Poll::Ready(fut.as_mut().poll(cx))).await
}

fn item_run(t: &T, id: &ThreadId, item_id: &str) -> Option<goat2_contracts::RunId> {
    events(t, id).into_iter().find_map(|e| match e {
        LogEvent::ItemCompleted(i) if i.item.id.as_str() == item_id => Some(i.run_id),
        _ => None,
    })
}

fn late_text(id: &ThreadId, item_id: &str, text: &str) -> goat2_contracts::TurnItem {
    goat2_host::engine::fake::assistant_item(id, &item_id.into(), "late", text)
}

/// A finished engine-native subagent item (`subagent_id` defaults to the item id).
fn subagent_item(
    id: &ThreadId,
    item_id: &str,
    subagent_id: Option<&str>,
) -> goat2_contracts::TurnItem {
    let mut item = late_text(id, item_id, "");
    item.body = goat2_contracts::TurnItemBody::Subagent {
        subagent_id: subagent_id.unwrap_or(item_id).to_owned(),
        origin: goat2_contracts::SubagentOrigin::ProviderNative,
        driver: "claudeAgent".into(),
        provider_instance_id: "claudeAgent".into(),
        child_thread_id: None,
        child_session_id: None,
        model: None,
        duration_ms: None,
        prompt: "look around".into(),
        progress: None,
        result: Some("found it".into()),
    };
    item
}

#[tokio::test]
async fn a_steer_the_engine_cancels_is_requeued_as_a_followup() {
    let t = setup(manual()).await;
    let id = start_user_thread(&t, "steer-cancel", Some("start")).await;
    eventually("running", || running(&t, &id)).await;
    let turn = t.fake.active_turn(&id).unwrap();
    send(&t, &id, "steer-cancel-more", "also this", InputMode::Steer).await;
    let steered = t
        .fake
        .calls()
        .into_iter()
        .find_map(|c| match c {
            FakeCall::Steer { input_ids, .. } => input_ids.first().cloned(),
            _ => None,
        })
        .expect("the steer reached the engine");
    let accepted_before = count(&t, &id, "input.accepted");
    t.fake.emit(
        &id,
        goat2_host::engine::EngineEvent::SteerUpdated {
            turn_id: turn,
            input_ids: vec![steered.as_str().into()],
            status: goat2_host::engine::SteerStatus::Cancelled {
                reason: "discarded".into(),
            },
        },
    );
    eventually("requeued", || {
        t.host
            .store()
            .fold(&id)
            .unwrap()
            .queued_inputs
            .iter()
            .any(|q| q.input_id.as_str() == steered && q.mode == InputMode::Followup)
    })
    .await;
    assert_eq!(
        count(&t, &id, "input.accepted"),
        accepted_before,
        "no second message"
    );
    // The next turn carries it.
    t.fake.finish_turn(&id, "done");
    eventually("next turn with the input", || {
        t.fake.calls().iter().any(|c| {
            matches!(
                c,
                FakeCall::Turn { input_ids, .. } if input_ids.contains(&steered)
            )
        })
    })
    .await;
}

#[tokio::test]
async fn a_turn_with_a_live_subagent_outlives_the_turn_cap() {
    let t = setup(manual()).await;
    let id = start_user_thread(&t, "cap", Some("turn 1")).await;
    eventually("turn 1", || running(&t, &id)).await;
    let first = t.fake.active_turn(&id).unwrap();
    let run1 = last_run(&t, &id).unwrap();
    t.fake.emit(
        &id,
        goat2_host::engine::EngineEvent::SubagentUpdate {
            turn_id: Some(first.clone()),
            subagent_id: "long-1".into(),
            status: goat2_contracts::TurnItemStatus::Running,
            title: None,
            progress: None,
        },
    );
    let mut second = None;
    // 65 more turns: past the 64 turns the host remembers.
    for n in 1..=65usize {
        t.fake.finish_turn(&id, "ok");
        eventually("run finished", || count(&t, &id, "run.finished") == n).await;
        send(&t, &id, &format!("cap-{n}"), "next", InputMode::Followup).await;
        eventually("next turn", || running(&t, &id)).await;
        if n == 1 {
            second = t.fake.active_turn(&id);
        }
    }
    let emit = |turn: &str, item: goat2_contracts::TurnItem| {
        t.fake.emit(
            &id,
            goat2_host::engine::EngineEvent::ItemCompleted {
                turn_id: turn.to_owned(),
                item: Box::new(item),
                locator: None,
            },
        )
    };
    // Turn 2 had no live subagent, so it was forgotten: its late item is dropped. Turn 1's
    // subagent was still running, so its result lands on run 1.
    emit(&second.unwrap(), late_text(&id, "late-2", "too late"));
    emit(&first, subagent_item(&id, "long-1-item", Some("long-1")));
    eventually("subagent result", || {
        item_run(&t, &id, "long-1-item").is_some()
    })
    .await;
    assert_eq!(item_run(&t, &id, "long-1-item"), Some(run1));
    assert_eq!(item_run(&t, &id, "late-2"), None);
}

#[tokio::test]
async fn a_subagent_without_a_turn_keeps_its_origin_through_the_turn_cap() {
    // Reported without a turn while turn 1 runs: turn 1 is its origin.
    let t = setup(manual()).await;
    let id = start_user_thread(&t, "cap-none", Some("turn 1")).await;
    eventually("turn 1", || running(&t, &id)).await;
    let first = t.fake.active_turn(&id).unwrap();
    let run1 = last_run(&t, &id).unwrap();
    t.fake.emit(
        &id,
        subagent_update(None, "anon-1", goat2_contracts::TurnItemStatus::Running),
    );
    more_turns(&t, &id, 0, 65).await;
    emit_item(
        &t,
        &id,
        &first,
        subagent_item(&id, "anon-1-item", Some("anon-1")),
    );
    eventually("subagent result", || {
        item_run(&t, &id, "anon-1-item").is_some()
    })
    .await;
    assert_eq!(item_run(&t, &id, "anon-1-item"), Some(run1));
}

#[tokio::test]
async fn a_subagent_of_unknown_origin_stops_eviction_until_it_ends() {
    let t = setup(manual()).await;
    let id = start_user_thread(&t, "cap-unknown", Some("turn 1")).await;
    eventually("turn 1", || running(&t, &id)).await;
    t.fake.finish_turn(&id, "ok");
    eventually("idle", || count(&t, &id, "run.finished") == 1).await;
    // No turn running: its origin is unknown, so no turn may be forgotten while it lives.
    t.fake.emit(
        &id,
        subagent_update(None, "anon-2", goat2_contracts::TurnItemStatus::Running),
    );
    send(&t, &id, "cap-unknown-2", "turn 2", InputMode::Followup).await;
    eventually("turn 2", || running(&t, &id)).await;
    let (second, run2) = (t.fake.active_turn(&id).unwrap(), last_run(&t, &id).unwrap());
    let mut third = None;
    for n in 2..=65usize {
        t.fake.finish_turn(&id, "ok");
        eventually("run finished", || count(&t, &id, "run.finished") == n).await;
        send(
            &t,
            &id,
            &format!("cap-unknown-{}", n + 1),
            "next",
            InputMode::Followup,
        )
        .await;
        eventually("next turn", || running(&t, &id)).await;
        if n == 2 {
            third = t.fake.active_turn(&id);
        }
    }
    // 65 turns later turn 2 is still known.
    emit_item(&t, &id, &second, late_text(&id, "late-2", "still known"));
    eventually("turn 2 item", || item_run(&t, &id, "late-2").is_some()).await;
    assert_eq!(item_run(&t, &id, "late-2"), Some(run2));
    // Once it ends and its finished item is recorded, the next turn trims the record back under
    // the cap: turn 3 is forgotten.
    t.fake.emit(
        &id,
        subagent_update(None, "anon-2", goat2_contracts::TurnItemStatus::Completed),
    );
    emit_item(
        &t,
        &id,
        &second,
        subagent_item(&id, "anon-2-item", Some("anon-2")),
    );
    eventually("anon-2 item", || item_run(&t, &id, "anon-2-item").is_some()).await;
    more_turns(&t, &id, 65, 1).await;
    emit_item(
        &t,
        &id,
        &third.unwrap(),
        late_text(&id, "late-3", "forgotten"),
    );
    // Barrier: an item of the running turn, handled after the one above.
    let now = t.fake.active_turn(&id).unwrap();
    emit_item(&t, &id, &now, late_text(&id, "barrier", "current"));
    eventually("barrier", || item_run(&t, &id, "barrier").is_some()).await;
    assert_eq!(item_run(&t, &id, "late-3"), None);
}

/// Finish the running turn and start `n` more; `done` runs have finished before.
async fn more_turns(t: &T, id: &ThreadId, done: usize, n: usize) {
    for k in 1..=n {
        t.fake.finish_turn(id, "ok");
        eventually("run finished", || count(t, id, "run.finished") == done + k).await;
        send(
            t,
            id,
            &format!("more-{}-{}", id.as_str(), done + k),
            "next",
            InputMode::Followup,
        )
        .await;
        eventually("next turn", || running(t, id)).await;
    }
}

fn subagent_update(
    turn_id: Option<String>,
    subagent_id: &str,
    status: goat2_contracts::TurnItemStatus,
) -> goat2_host::engine::EngineEvent {
    goat2_host::engine::EngineEvent::SubagentUpdate {
        turn_id,
        subagent_id: subagent_id.into(),
        status,
        title: None,
        progress: None,
    }
}

fn emit_item(t: &T, id: &ThreadId, turn: &str, item: goat2_contracts::TurnItem) {
    t.fake.emit(
        id,
        goat2_host::engine::EngineEvent::ItemCompleted {
            turn_id: turn.to_owned(),
            item: Box::new(item),
            locator: None,
        },
    );
}

#[tokio::test]
async fn an_ended_subagent_keeps_its_origin_until_its_item_arrives() {
    let t = setup(manual()).await;
    let id = start_user_thread(&t, "ended-origin", Some("turn 1")).await;
    eventually("turn 1", || running(&t, &id)).await;
    let first = t.fake.active_turn(&id).unwrap();
    let run1 = last_run(&t, &id).unwrap();
    t.fake.emit(
        &id,
        subagent_update(
            Some(first.clone()),
            "bg",
            goat2_contracts::TurnItemStatus::Running,
        ),
    );
    // It reports its end; its finished item only comes after 65 more turns.
    t.fake.emit(
        &id,
        subagent_update(
            Some(first.clone()),
            "bg",
            goat2_contracts::TurnItemStatus::Completed,
        ),
    );
    more_turns(&t, &id, 0, 65).await;
    emit_item(&t, &id, &first, subagent_item(&id, "bg-item", Some("bg")));
    eventually("subagent result", || item_run(&t, &id, "bg-item").is_some()).await;
    assert_eq!(item_run(&t, &id, "bg-item"), Some(run1));
}

#[tokio::test]
async fn an_ended_subagent_holds_the_idle_stop_until_its_item_arrives() {
    let t = setup_with(manual(), |o| o.idle_stop = Duration::from_millis(150)).await;
    let id = start_user_thread(&t, "ended-idle", Some("go")).await;
    eventually("running", || running(&t, &id)).await;
    let turn = t.fake.active_turn(&id).unwrap();
    t.fake.emit(
        &id,
        subagent_update(
            Some(turn.clone()),
            "bg",
            goat2_contracts::TurnItemStatus::Running,
        ),
    );
    t.fake.finish_turn(&id, "done for now");
    eventually("run finished", || count(&t, &id, "run.finished") == 1).await;
    t.fake.emit(
        &id,
        subagent_update(
            Some(turn.clone()),
            "bg",
            goat2_contracts::TurnItemStatus::Completed,
        ),
    );
    tokio::time::sleep(Duration::from_millis(500)).await;
    assert!(
        !shut_down(&t, &id),
        "not idle-stopped while its item is on the way"
    );
    emit_item(&t, &id, &turn, subagent_item(&id, "bg-item", Some("bg")));
    eventually("idle stop after the item", || shut_down(&t, &id)).await;
    assert!(item_run(&t, &id, "bg-item").is_some());
}

#[tokio::test]
async fn an_ended_subagent_whose_item_never_comes_stops_holding_after_the_grace() {
    let t = setup_with(manual(), |o| {
        o.idle_stop = Duration::from_millis(150);
        o.subagent_item_grace = Duration::from_millis(400);
    })
    .await;
    let id = start_user_thread(&t, "ended-grace", Some("go")).await;
    eventually("running", || running(&t, &id)).await;
    let turn = t.fake.active_turn(&id).unwrap();
    t.fake.emit(
        &id,
        subagent_update(
            Some(turn.clone()),
            "bg",
            goat2_contracts::TurnItemStatus::Running,
        ),
    );
    t.fake.finish_turn(&id, "done");
    eventually("run finished", || count(&t, &id, "run.finished") == 1).await;
    t.fake.emit(
        &id,
        subagent_update(Some(turn), "bg", goat2_contracts::TurnItemStatus::Completed),
    );
    eventually("idle stop after the grace", || shut_down(&t, &id)).await;
}

#[tokio::test]
async fn registered_values_are_removed_from_live_and_stored_approvals() {
    let t = setup(manual()).await;
    let id = start_user_thread(&t, "redact-approval", Some("go")).await;
    eventually("running", || running(&t, &id)).await;
    let turn = t.fake.active_turn(&id).unwrap();
    let host = t.host.clone();
    let (ready_tx, ready_rx) = std::sync::mpsc::channel();
    let (release_tx, release_rx) = std::sync::mpsc::channel();
    let registrar = std::thread::spawn(move || {
        let _token = host
            .register_screen_invocation_token("TOKEN_CANARY".into())
            .unwrap();
        let _secret = host.register_approval_value("SECRET_CANARY").unwrap();
        ready_tx.send(()).unwrap();
        release_rx.recv().unwrap();
    });
    ready_rx.recv_timeout(Duration::from_secs(2)).unwrap();
    let mut item =
        goat2_host::engine::fake::assistant_item(&id, &"approval-item".into(), &turn, "unused");
    item.title = Some("Title TOKEN_CANARY".into());
    item.body = goat2_contracts::TurnItemBody::ApprovalRequest {
        request_id: "approval-native".into(),
        request_kind: goat2_contracts::ProviderRequestKind::Command,
        prompt: Some("echo SECRET_CANARY".into()),
        reason: Some("reason TOKEN_CANARY".into()),
        options: Some(vec![goat2_contracts::ApprovalOption {
            decision: goat2_contracts::ApprovalDecision::Accept,
            label: "allow SECRET_CANARY".into(),
            warning: Some("warning TOKEN_CANARY".into()),
        }]),
        exact: false,
    };
    let (mut live, _) = t.host.watch_thread(&id);
    assert!(t.fake.emit(
        &id,
        goat2_host::engine::EngineEvent::RequestOpened {
            turn_id: turn,
            key: "approval-key".into(),
            item_id: None,
            kind: RequestKind::Approval,
            summary: "Run TOKEN_CANARY and SECRET_CANARY".into(),
            item: Some(Box::new(item)),
        }
    ));
    tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            let event = live.recv().await.unwrap();
            let text = format!("{event:?}");
            assert!(
                !text.contains("TOKEN_CANARY") && !text.contains("SECRET_CANARY"),
                "{text}"
            );
            if let goat2_host::api::ThreadLive::Line(line) = event
                && matches!(line.event, LogEvent::RequestOpened(_))
            {
                break;
            }
        }
    })
    .await
    .unwrap();
    let log = serde_json::to_string(&events(&t, &id)).unwrap();
    assert!(log.contains("[REDACTED]"));
    assert!(!log.contains("TOKEN_CANARY") && !log.contains("SECRET_CANARY"));
    release_tx.send(()).unwrap();
    registrar.join().unwrap();
}

#[tokio::test]
async fn a_failed_approval_answer_never_returns_the_engine_text() {
    let t = setup(manual()).await;
    let id = start_user_thread(&t, "approval-fail", Some("go")).await;
    eventually("running", || running(&t, &id)).await;
    t.fake.emit(
        &id,
        goat2_host::engine::EngineEvent::RequestOpened {
            turn_id: t.fake.active_turn(&id).unwrap(),
            key: "key-SECRET-1".into(),
            item_id: None,
            kind: RequestKind::Approval,
            summary: "Run the command?".into(),
            item: None,
        },
    );
    let approval = || {
        t.host
            .store()
            .fold(&id)
            .unwrap()
            .open_requests
            .iter()
            .find(|r| r.kind == RequestKind::Approval)
            .map(|r| r.request_id.clone())
    };
    eventually("approval open", || approval().is_some()).await;
    t.fake.fail_answers(true);
    let refused = t
        .host
        .command(ClientFrame::ResolveRequest {
            machine: None,
            req_id: "r".into(),
            client_request_id: "approval-fail-1".into(),
            thread_id: id.clone(),
            request_id: approval().unwrap(),
            outcome: RequestOutcome::Accept,
            text: None,
            answers: None,
            option_id: None,
        })
        .await
        .unwrap_err();
    assert_eq!(refused.message, "the engine did not take the answer");
}

#[tokio::test]
async fn a_steer_settled_after_its_turn_ended_is_ignored() {
    let t = setup(manual()).await;
    let id = start_user_thread(&t, "late-steer", Some("start")).await;
    eventually("running", || running(&t, &id)).await;
    let turn = t.fake.active_turn(&id).unwrap();
    send(&t, &id, "late-steer-more", "also this", InputMode::Steer).await;
    let steered = steered_input(&t);
    t.fake.finish_turn(&id, "ok");
    eventually("run finished", || count(&t, &id, "run.finished") == 1).await;
    let delivered_before = count(&t, &id, "input.delivered");
    t.fake
        .emit(&id, steer_cancelled(&turn, vec![steered.as_str()]));
    // Barrier: a later event of the same session is handled after the cancel.
    t.fake.emit(
        &id,
        subagent_update(None, "barrier", goat2_contracts::TurnItemStatus::Running),
    );
    tokio::time::sleep(Duration::from_millis(100)).await;
    assert_eq!(
        count(&t, &id, "input.delivered"),
        delivered_before,
        "nothing written"
    );
    assert!(
        t.host.store().fold(&id).unwrap().queued_inputs.is_empty(),
        "not requeued"
    );
}

#[tokio::test]
async fn a_cancel_requeues_only_inputs_this_turn_accepted_as_steers() {
    let t = setup(manual()).await;
    let id = start_user_thread(&t, "stray-steer", Some("start")).await;
    eventually("running", || running(&t, &id)).await;
    let turn = t.fake.active_turn(&id).unwrap();
    send(&t, &id, "stray-steer-more", "also this", InputMode::Steer).await;
    let steered = steered_input(&t);
    // A stray id and a duplicate next to the real one: the real one is requeued once.
    t.fake.emit(
        &id,
        steer_cancelled(
            &turn,
            vec!["in_not_a_steer", steered.as_str(), steered.as_str()],
        ),
    );
    eventually("requeued", || {
        t.host
            .store()
            .fold(&id)
            .unwrap()
            .queued_inputs
            .iter()
            .any(|q| q.input_id.as_str() == steered)
    })
    .await;
    assert_eq!(t.host.store().fold(&id).unwrap().queued_inputs.len(), 1);
}

#[tokio::test]
async fn a_live_and_an_ended_subagent_still_let_the_idle_stop_happen() {
    let t = setup_with(manual(), |o| {
        o.idle_stop = Duration::from_millis(150);
        o.subagent_item_grace = Duration::from_millis(400);
    })
    .await;
    let id = start_user_thread(&t, "mixed", Some("go")).await;
    eventually("running", || running(&t, &id)).await;
    let turn = t.fake.active_turn(&id).unwrap();
    let running_ = goat2_contracts::TurnItemStatus::Running;
    t.fake.emit(
        &id,
        subagent_update(Some(turn.clone()), "live", running_.clone()),
    );
    t.fake
        .emit(&id, subagent_update(Some(turn.clone()), "ended", running_));
    t.fake.finish_turn(&id, "done");
    eventually("run finished", || count(&t, &id, "run.finished") == 1).await;
    // One ends (its item never comes) while the other still runs; an idle check passes in that
    // state and does not re-arm. Then the other's item arrives without an end update.
    t.fake.emit(
        &id,
        subagent_update(
            Some(turn.clone()),
            "ended",
            goat2_contracts::TurnItemStatus::Completed,
        ),
    );
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert!(!shut_down(&t, &id));
    emit_item(
        &t,
        &id,
        &turn,
        subagent_item(&id, "live-item", Some("live")),
    );
    eventually("idle stop after the grace", || shut_down(&t, &id)).await;
}

#[tokio::test]
async fn a_subagent_first_heard_of_at_its_end_holds_until_its_item() {
    let t = setup_with(manual(), |o| o.idle_stop = Duration::from_millis(150)).await;
    let id = start_user_thread(&t, "first-end", Some("go")).await;
    eventually("running", || running(&t, &id)).await;
    let turn = t.fake.active_turn(&id).unwrap();
    t.fake.emit(
        &id,
        subagent_update(
            Some(turn.clone()),
            "quick",
            goat2_contracts::TurnItemStatus::Completed,
        ),
    );
    t.fake.finish_turn(&id, "done");
    eventually("run finished", || count(&t, &id, "run.finished") == 1).await;
    tokio::time::sleep(Duration::from_millis(500)).await;
    assert!(!shut_down(&t, &id), "held while its item is on the way");
    emit_item(
        &t,
        &id,
        &turn,
        subagent_item(&id, "quick-item", Some("quick")),
    );
    eventually("idle stop after the item", || shut_down(&t, &id)).await;
}

fn steered_input(t: &T) -> String {
    t.fake
        .calls()
        .into_iter()
        .find_map(|c| match c {
            FakeCall::Steer { input_ids, .. } => input_ids.first().cloned(),
            _ => None,
        })
        .expect("the steer reached the engine")
}

fn steer_cancelled(turn: &str, ids: Vec<&str>) -> goat2_host::engine::EngineEvent {
    goat2_host::engine::EngineEvent::SteerUpdated {
        turn_id: turn.to_owned(),
        input_ids: ids.into_iter().map(Into::into).collect(),
        status: goat2_host::engine::SteerStatus::Cancelled {
            reason: "discarded".into(),
        },
    }
}

#[tokio::test]
async fn providers_list_refresh_and_instance_settings() {
    let t = setup(manual()).await;
    t.fake.set_probe(Ok(ready_probe("0.167.0")));
    // The initial probe may have run before the fake had a probe set: refresh once.
    t.host.command(refresh("prov-0", None)).await.unwrap();
    let codex = eventually_provider(&t, |e| e.probe.version.as_deref() == Some("0.167.0")).await;
    assert!(codex.enabled);
    assert_eq!(codex.driver, "codex");
    assert_eq!(
        codex.capabilities,
        goat2_host::engine::codex::codex_capabilities()
    );
    assert_eq!(codex.capabilities.turns.supports_native_goals, Some(true));
    assert_eq!(codex.probe.models[0].slug, "gpt-6.1-terra");
    // Refresh probes again and pushes the new result.
    t.fake.set_probe(Ok(ready_probe("0.168.0")));
    t.host
        .command(refresh("prov-1", Some("codex")))
        .await
        .unwrap();
    eventually_provider(&t, |e| e.probe.version.as_deref() == Some("0.168.0")).await;
    // Unknown instance.
    let missing = t
        .host
        .command(refresh("prov-2", Some("nope")))
        .await
        .unwrap_err();
    assert_eq!(missing.reason, "provider_not_found");
    // Turn it off: listed as disabled, saved.
    t.host
        .command(set_instance("prov-3", "codex", "codex", false))
        .await
        .unwrap();
    let off = eventually_provider(&t, |e| !e.enabled).await;
    assert_eq!(
        off.probe.status,
        goat2_contracts::ServerProviderState::Disabled
    );
    let saved = std::fs::read_to_string(
        t._dir
            .as_ref()
            .unwrap()
            .path()
            .join("provider-instances.json"),
    )
    .unwrap();
    assert!(saved.contains("\"enabled\": false"), "{saved}");
    // A driver this build does not have is refused.
    let grok = t
        .host
        .command(set_instance("prov-4", "grok", "grok", true))
        .await
        .unwrap_err();
    assert_eq!(grok.reason, "driver_unavailable");
    // Back on: probed again.
    t.host
        .command(set_instance("prov-5", "codex", "codex", true))
        .await
        .unwrap();
    let on = eventually_provider(&t, |e| {
        e.enabled && e.probe.status == goat2_contracts::ServerProviderState::Ready
    })
    .await;
    assert_eq!(on.probe.version.as_deref(), Some("0.168.0"));
}

#[tokio::test]
async fn a_driver_that_cannot_probe_is_listed_with_that_reason() {
    let t = setup(manual()).await;
    let codex = eventually_provider(&t, |_| true).await;
    assert_eq!(
        codex.probe.status,
        goat2_contracts::ServerProviderState::Warning
    );
    assert_eq!(
        codex.probe.message.as_deref(),
        Some("This driver cannot report its status yet.")
    );
    // Not "not found": the row does not know whether the provider is installed.
    assert!(codex.probe.installed);
}

#[tokio::test]
async fn an_engine_sign_in_link_shows_on_its_provider() {
    let t = setup(manual()).await;
    eventually_provider(&t, |_| true).await;
    let id = start_user_thread(&t, "prov-auth", Some("hi")).await;
    eventually("running", || running(&t, &id)).await;
    t.fake.emit(
        &id,
        goat2_host::engine::EngineEvent::AuthRequired {
            turn_id: t.fake.active_turn(&id),
            key: None,
            url: Some("https://auth.example.invalid/device?code=ABC".into()),
            message: "Sign in to Codex".into(),
        },
    );
    let codex = eventually_provider(&t, |e| e.probe.auth.action.is_some()).await;
    let action = codex.probe.auth.action.unwrap();
    assert_eq!(action.url, "https://auth.example.invalid/device?code=ABC");
    assert_eq!(action.message, "Sign in to Codex");
    // Settling the request takes the link off the entry.
    t.host
        .command(ClientFrame::ResolveRequest {
            machine: None,
            req_id: "r".into(),
            client_request_id: "prov-auth-done".into(),
            thread_id: id.clone(),
            request_id: action.elicitation_id.as_str().into(),
            outcome: RequestOutcome::Answered,
            text: None,
            answers: None,
            option_id: None,
        })
        .await
        .unwrap();
    eventually_provider(&t, |e| e.probe.auth.action.is_none()).await;
}

fn ready_probe(version: &str) -> goat2_contracts::ProviderProbeResult {
    serde_json::from_value(serde_json::json!({
        "installed": true, "version": version, "status": "ready",
        "auth": { "status": "authenticated", "type": "chatgpt" },
        "models": [{ "slug": "gpt-6.1-terra", "name": "GPT-6.1 Terra", "isCustom": false, "isDefault": true, "capabilities": null }],
        "checkedAt": "2026-11-29T00:00:00Z"
    }))
    .unwrap()
}

fn refresh(key: &str, instance: Option<&str>) -> ClientFrame {
    ClientFrame::RefreshProviders {
        cwd: None,
        req_id: "r".into(),
        client_request_id: key.into(),
        instance_id: instance.map(Into::into),
        refresh_models: None,
        machine: None,
    }
}

fn set_instance(key: &str, id: &str, driver: &str, enabled: bool) -> ClientFrame {
    ClientFrame::SetProviderInstance {
        req_id: "r".into(),
        client_request_id: key.into(),
        instance_id: id.into(),
        driver: driver.into(),
        acp_agent_id: None,
        enabled,
        display_name: None,
        config: Default::default(),
        environment: Vec::new(),
        machine: None,
    }
}

/// The codex entry of the providers list once `pred` holds for it.
async fn eventually_provider(
    t: &T,
    pred: impl Fn(&goat2_contracts::ServerProviderEntry) -> bool,
) -> goat2_contracts::ServerProviderEntry {
    let rx = t.host.watch_providers();
    let find = || {
        rx.borrow()
            .as_ref()
            .and_then(|l| {
                l.iter()
                    .find(|e| e.instance_id.as_str() == "codex")
                    .cloned()
            })
            .filter(|e| pred(e))
    };
    eventually("provider entry", || find().is_some()).await;
    find().unwrap()
}

#[tokio::test]
async fn provider_instance_settings_survive_a_restart() {
    let keep = tempfile::tempdir().unwrap();
    let path = keep.path().to_path_buf();
    first_generation(path.clone(), |t| {
        Box::pin(async move {
            t.host
                .command(set_instance("prov-restart", "codex", "codex", false))
                .await
                .unwrap();
            eventually_provider(&t, |e| !e.enabled).await;
        })
    });
    let t = open_at(&path, None, FakeEngine::new(manual()), 2).await;
    let codex = eventually_provider(&t, |_| true).await;
    assert!(!codex.enabled);
    assert_eq!(
        codex.probe.status,
        goat2_contracts::ServerProviderState::Disabled
    );
}

#[tokio::test]
async fn a_provider_sign_in_flow_is_shown_and_settles() {
    let t = setup(manual()).await;
    let method: goat2_contracts::ProviderAuthMethod = serde_json::from_value(serde_json::json!({
        "id": "chatgpt", "name": "Sign in with ChatGPT", "description": null, "type": "agent"
    }))
    .unwrap();
    t.fake.set_provider_setup(
        Some((
            vec![method],
            auth_state("codex", "waiting", Some("https://auth.example.invalid/x")),
        )),
        None,
    );
    t.fake.set_probe(Ok(ready_probe("0.167.0")));
    t.host.command(refresh("auth-0", None)).await.unwrap();
    let idle = eventually_provider(&t, |e| e.auth_flow.is_some()).await;
    assert!(idle.setup.as_ref().unwrap().can_authenticate);
    let flow = idle.auth_flow.unwrap();
    assert_eq!(flow.phase, goat2_contracts::ProviderAuthPhase::Idle);
    assert_eq!(flow.methods.unwrap()[0].id, "chatgpt");
    // Start: the driver's state is answered and shown.
    let started = t.host.command(auth_start("auth-1")).await.unwrap();
    let state = started.auth_state.unwrap();
    assert_eq!(state.phase, goat2_contracts::ProviderAuthPhase::Waiting);
    assert_eq!(
        state.authorization_url.as_deref(),
        Some("https://auth.example.invalid/x")
    );
    eventually_provider(&t, |e| {
        e.auth_flow
            .as_ref()
            .is_some_and(|a| a.phase == goat2_contracts::ProviderAuthPhase::Waiting)
    })
    .await;
    // A second start while it runs answers the running flow; the driver is not asked again.
    let again = t.host.command(auth_start("auth-2")).await.unwrap();
    assert_eq!(again.auth_state.unwrap().flow_id.as_deref(), Some("flow-1"));
    assert_eq!(t.fake.auth_starts(), 1);
    // An update for another instance is dropped; success is shown and the provider re-probed.
    let updates = t.fake.auth_updates().unwrap();
    updates
        .send(auth_state("other", "succeeded", None))
        .unwrap();
    t.fake.set_probe(Ok(ready_probe("0.168.0")));
    updates
        .send(auth_state("codex", "succeeded", None))
        .unwrap();
    let done = eventually_provider(&t, |e| e.probe.version.as_deref() == Some("0.168.0")).await;
    assert_eq!(
        done.auth_flow.unwrap().phase,
        goat2_contracts::ProviderAuthPhase::Succeeded
    );
}

#[tokio::test]
async fn a_provider_install_is_shown_and_settles() {
    let t = setup(manual()).await;
    t.fake
        .set_provider_setup(None, Some(install_state("downloading")));
    t.fake.set_probe(Ok(ready_probe("0.167.0")));
    t.host.command(refresh("inst-0", None)).await.unwrap();
    eventually_provider(&t, |e| e.setup.as_ref().is_some_and(|s| s.can_install)).await;
    let started = t
        .host
        .command(ClientFrame::ProviderInstallStart {
            req_id: "r".into(),
            client_request_id: "inst-1".into(),
            instance_id: "codex".into(),
            machine: None,
        })
        .await
        .unwrap();
    assert_eq!(
        started.install_state.unwrap().phase,
        goat2_contracts::ProviderInstallPhase::Downloading
    );
    eventually_provider(&t, |e| e.install.is_some()).await;
    t.fake.set_probe(Ok(ready_probe("0.169.0")));
    t.fake
        .install_updates()
        .unwrap()
        .send(install_state("succeeded"))
        .unwrap();
    let done = eventually_provider(&t, |e| e.probe.version.as_deref() == Some("0.169.0")).await;
    assert_eq!(
        done.install.unwrap().phase,
        goat2_contracts::ProviderInstallPhase::Succeeded
    );
}

fn auth_state(
    instance: &str,
    phase: &str,
    url: Option<&str>,
) -> goat2_contracts::ProviderAuthState {
    serde_json::from_value(serde_json::json!({
        "instanceId": instance, "phase": phase, "flowId": "flow-1", "authorizationUrl": url,
        "expiresAt": null, "message": null
    }))
    .unwrap()
}

fn install_state(phase: &str) -> goat2_contracts::ProviderInstallState {
    serde_json::from_value(serde_json::json!({
        "driver": "codex", "operationId": "op-1", "phase": phase, "downloadedBytes": 0,
        "totalBytes": null, "version": "0.169.0", "installedVersion": "0.167.0", "canRemove": false,
        "message": null
    }))
    .unwrap()
}

fn auth_start(key: &str) -> ClientFrame {
    ClientFrame::ProviderAuthStart {
        machine: None,
        req_id: "r".into(),
        client_request_id: key.into(),
        instance_id: "codex".into(),
        method_id: Some("chatgpt".into()),
    }
}

#[tokio::test]
async fn a_thread_starts_on_its_provider_instance_driver() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().to_path_buf();
    let codex = FakeEngine::new(manual());
    let claude = FakeEngine::new(manual());
    let (store, _) = LaneAStore::open(&path).unwrap();
    let host = Host::open_with_factories(
        opts(&path, 1),
        Arc::new(store),
        std::collections::BTreeMap::from([
            (
                "codex".to_owned(),
                Arc::new(codex.clone()) as Arc<dyn goat2_host::engine::EngineFactory>,
            ),
            (
                "claudeAgent".to_owned(),
                Arc::new(claude.clone()) as Arc<dyn goat2_host::engine::EngineFactory>,
            ),
        ]),
        StallRecorder::open(&path).unwrap(),
    )
    .unwrap();
    host.set_mcp_url("http://127.0.0.1:1/mcp".into());
    host.start(&[]).await.unwrap();
    let t = T {
        host,
        fake: claude.clone(),
        _dir: Some(dir),
    };
    let id = start_thread_on(&t, "on-claude", "claudeAgent").await;
    eventually("claude started", || running(&t, &id)).await;
    assert!(
        codex.calls().is_empty(),
        "codex never started: {:?}",
        codex.calls().len()
    );
    // A provider that is turned off cannot start a thread: the run fails with that reason.
    t.host
        .command(set_instance("prov-off", "codex", "codex", false))
        .await
        .unwrap();
    let off = start_thread_on(&t, "on-codex-off", "codex").await;
    eventually("refused run", || {
        events(&t, &off).iter().any(|e| matches!(e, LogEvent::RunFinished(f)
            if f.reason.as_deref().is_some_and(|r| r.contains("provider codex is turned off in settings"))))
    })
    .await;
    assert!(codex.calls().is_empty());
}

async fn start_thread_on(t: &T, key: &str, instance: &str) -> ThreadId {
    t.host
        .command(ClientFrame::StartThread {
            additional_workspace_roots: None,
            context_records: None,
            interaction_mode: None,
            attachments: None,
            machine: None,
            req_id: format!("r-{key}"),
            client_request_id: key.into(),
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
            runtime_mode: None,
            cwd: Some("/tmp".into()),
            text: Some("hi".into()),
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
async fn a_slow_probe_never_holds_other_commands() {
    let t = setup(manual()).await;
    eventually_provider(&t, |_| true).await;
    t.fake.set_probe(Ok(ready_probe("0.167.0")));
    t.fake.set_probe_delay(Duration::from_secs(2));
    // The refresh answers once the list is refreshed (within its bound), unlocked.
    let host = t.host.clone();
    let refreshing =
        tokio::spawn(async move { host.command(refresh("slow-1", Some("codex"))).await });
    tokio::time::sleep(Duration::from_millis(100)).await;
    // Another command completes while the probe still runs.
    let other = Instant::now();
    start_user_thread(&t, "slow-other", None).await;
    assert!(
        other.elapsed() < Duration::from_millis(500),
        "not held behind the probe"
    );
    assert!(!refreshing.is_finished());
    refreshing.await.unwrap().unwrap();
    // Published before the answer.
    let list = t.host.watch_providers().borrow().clone().unwrap();
    let codex = list
        .iter()
        .find(|e| e.instance_id.as_str() == "codex")
        .unwrap();
    assert_eq!(codex.probe.version.as_deref(), Some("0.167.0"));
}

/// Owner (Jun's Dev report: "The host did not send its provider list for the refresh."): a
/// provider whose check hangs must not hold the refresh reply; the list goes out on time with
/// that row timed out, and the late result replaces it.
#[tokio::test]
async fn a_hanging_probe_still_yields_the_list_before_the_refresh_answers() {
    let t = setup_with(manual(), |o| {
        o.refresh_answer_within = Duration::from_millis(300)
    })
    .await;
    eventually_provider(&t, |_| true).await;
    t.fake.set_probe(Ok(ready_probe("0.168.0")));
    t.fake.set_probe_delay(Duration::from_secs(2));
    let started = Instant::now();
    t.host
        .command(refresh("hang-1", None))
        .await
        .expect("answered on time");
    assert!(
        started.elapsed() < Duration::from_millis(1500),
        "{:?}",
        started.elapsed()
    );
    let list = t.host.watch_providers().borrow().clone().expect("a list");
    let codex = list
        .iter()
        .find(|e| e.instance_id.as_str() == "codex")
        .unwrap();
    assert_eq!(
        codex.probe.message.as_deref(),
        Some("The status check timed out."),
        "{:?}",
        codex.probe
    );
    // The probe goes on and its result replaces the timed-out row.
    eventually_provider(&t, |e| e.probe.version.as_deref() == Some("0.168.0")).await;
}

/// Item 3 review P1: a refresh of one instance while another instance's first probe still
/// hangs answered with no list (the first list waits for a row of every instance), so the web
/// port reported "The host did not send its provider list for the refresh." again. The
/// instance with no row shows the timed-out marker; its probe still replaces it.
#[tokio::test]
async fn a_targeted_refresh_during_the_first_probes_still_yields_the_list() {
    // A second instance saved by an earlier host: after a restart it has no row until its
    // first probe finishes.
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().to_path_buf();
    {
        let first = open_at(&path, None, FakeEngine::new(manual()), 1).await;
        first
            .host
            .command(set_instance("second", "codex-2", "codex", true))
            .await
            .unwrap();
        first.host.shutdown().await;
    }
    let fake = FakeEngine::new(manual());
    fake.set_probe(Ok(ready_probe("0.169.0")));
    fake.set_probe_delay(Duration::from_secs(2));
    let (store, _) = LaneAStore::open(&path).unwrap();
    let mut options = opts(&path, 2);
    options.refresh_answer_within = Duration::from_millis(300);
    let stall = StallRecorder::open(&path).unwrap();
    let host = Host::open(options, Arc::new(store), Arc::new(fake.clone()), stall).unwrap();
    host.set_mcp_url("http://127.0.0.1:1/mcp".into());
    host.start(&[]).await.unwrap();
    let t = T {
        host,
        fake,
        _dir: Some(dir),
    };
    // The first subscription starts the first probes; both hang.
    let rx = t.host.watch_providers();
    tokio::time::sleep(Duration::from_millis(50)).await;
    assert!(rx.borrow().is_none(), "no list while the first probes run");
    t.fake.set_probe_delay(Duration::ZERO);
    t.host
        .command(refresh("only-codex", Some("codex")))
        .await
        .expect("answered");
    let list = t
        .host
        .current_providers()
        .expect("a list before the refresh answers");
    let row = |id: &str| list.iter().find(|e| e.instance_id.as_str() == id).unwrap();
    assert_eq!(row("codex").probe.version.as_deref(), Some("0.169.0"));
    assert_eq!(
        row("codex-2").probe.message.as_deref(),
        Some("The status check timed out."),
        "{:?}",
        row("codex-2").probe
    );
    // The hanging first probe still lands and replaces the marker.
    let start = Instant::now();
    loop {
        let list = t.host.current_providers().unwrap();
        let second = list
            .iter()
            .find(|e| e.instance_id.as_str() == "codex-2")
            .unwrap();
        if second.probe.version.as_deref() == Some("0.169.0") {
            break;
        }
        assert!(start.elapsed() < WAIT, "{:?}", second.probe);
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
}

/// Item 3 review r4 P2: two refreshes overlap while the provider's probes hang; the older one
/// answers first and must show the marker, not the provider's old healthy row (a newer refresh
/// moving the generation used to skip the marker). The late result still replaces it.
#[tokio::test]
async fn overlapping_refreshes_still_mark_a_hanging_probe() {
    let t = setup_with(manual(), |o| {
        o.refresh_answer_within = Duration::from_millis(400)
    })
    .await;
    t.fake.set_probe(Ok(ready_probe("0.170.0")));
    eventually_provider(&t, |e| e.probe.version.as_deref() == Some("0.170.0")).await;
    t.fake.set_probe(Ok(ready_probe("0.171.0")));
    t.fake.set_probe_delay(Duration::from_secs(2));
    let host = t.host.clone();
    let older = tokio::spawn(async move { host.command(refresh("overlap-1", None)).await });
    tokio::time::sleep(Duration::from_millis(150)).await;
    let host = t.host.clone();
    let newer = tokio::spawn(async move { host.command(refresh("overlap-2", None)).await });
    older.await.unwrap().expect("older answered");
    let codex = |t: &T| {
        t.host
            .current_providers()
            .unwrap()
            .into_iter()
            .find(|e| e.instance_id.as_str() == "codex")
            .unwrap()
    };
    assert_eq!(
        codex(&t).probe.message.as_deref(),
        Some("The status check timed out."),
        "older answer: {:?}",
        codex(&t).probe
    );
    newer.await.unwrap().expect("newer answered");
    assert_eq!(
        codex(&t).probe.message.as_deref(),
        Some("The status check timed out.")
    );
    eventually_provider(&t, |e| e.probe.version.as_deref() == Some("0.171.0")).await;
}

/// Item 3 review r5 P2 / lane E: refresh_providers runs off the command lock but keeps the
/// dedupe rules: a repeat answers from the cache, the same key with other arguments conflicts.
#[tokio::test]
async fn a_refresh_keeps_the_dedupe_rules() {
    let t = setup(manual()).await;
    eventually_provider(&t, |_| true).await;
    t.host.command(refresh("same-key", None)).await.unwrap();
    let again = t.host.command(refresh("same-key", None)).await.unwrap();
    assert_eq!(again.deduped, Some(true));
    let conflict = t
        .host
        .command(refresh("same-key", Some("codex")))
        .await
        .unwrap_err();
    assert_eq!(conflict.reason, "idempotency_conflict");
}

#[tokio::test]
async fn a_slow_probe_never_overwrites_a_newer_setting() {
    // The initial on-demand probe is slow; the provider is turned off while it runs.
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().to_path_buf();
    let fake = FakeEngine::new(manual());
    fake.set_probe(Ok(ready_probe("0.167.0")));
    fake.set_probe_delay(Duration::from_millis(400));
    let t = open_at(&path, Some(dir), fake, 1).await;
    // The first subscription starts the initial probes; let that slow probe start (it reads
    // the settings, then waits).
    let _rx = t.host.watch_providers();
    tokio::time::sleep(Duration::from_millis(50)).await;
    t.host
        .command(set_instance("over-2", "codex", "codex", false))
        .await
        .unwrap();
    tokio::time::sleep(Duration::from_millis(800)).await;
    let codex = eventually_provider(&t, |_| true).await;
    assert!(!codex.enabled);
    assert_eq!(
        codex.probe.status,
        goat2_contracts::ServerProviderState::Disabled
    );
}

#[tokio::test]
async fn a_malformed_sign_in_link_is_not_attached() {
    let t = setup(manual()).await;
    eventually_provider(&t, |_| true).await;
    let id = start_user_thread(&t, "bad-link", Some("hi")).await;
    eventually("running", || running(&t, &id)).await;
    t.fake.emit(
        &id,
        goat2_host::engine::EngineEvent::AuthRequired {
            turn_id: t.fake.active_turn(&id),
            key: None,
            url: Some(" https://auth.example.invalid/x".into()),
            message: "Sign in".into(),
        },
    );
    eventually("sign-in request", || signins(&t, &id).len() == 1).await;
    // A later change publishes the list; the bad link is left off, so the list still serializes.
    t.fake.set_probe(Ok(ready_probe("0.170.0")));
    t.host.command(refresh("bad-link-r", None)).await.unwrap();
    let codex = eventually_provider(&t, |e| e.probe.version.as_deref() == Some("0.170.0")).await;
    assert!(codex.probe.auth.action.is_none());
    serde_json::to_value(&codex).expect("the entry serializes");
}

#[tokio::test]
async fn a_failed_settings_save_changes_nothing() {
    let t = setup(manual()).await;
    eventually_provider(&t, |_| true).await;
    // The destination cannot be replaced: a folder is in its place.
    std::fs::create_dir(
        t._dir
            .as_ref()
            .unwrap()
            .path()
            .join("provider-instances.json"),
    )
    .unwrap();
    let refused = t
        .host
        .command(set_instance("save-fail", "codex", "codex", false))
        .await
        .unwrap_err();
    assert_eq!(refused.reason, "internal");
    t.host.command(refresh("save-fail-r", None)).await.unwrap();
    tokio::time::sleep(Duration::from_millis(100)).await;
    assert!(eventually_provider(&t, |_| true).await.enabled, "still on");
}

#[tokio::test]
async fn a_driver_sign_in_url_that_is_not_valid_is_dropped() {
    let t = setup(manual()).await;
    let mut start = auth_state("codex", "waiting", None);
    start.authorization_url = Some(" https://auth.example.invalid/padded\n".into());
    t.fake.set_provider_setup(Some((Vec::new(), start)), None);
    t.fake.set_probe(Ok(ready_probe("0.167.0")));
    t.host.command(refresh("bad-url-0", None)).await.unwrap();
    eventually_provider(&t, |e| e.setup.as_ref().is_some_and(|s| s.can_authenticate)).await;
    let started = t.host.command(auth_start("bad-url-1")).await.unwrap();
    let state = started.auth_state.unwrap();
    assert_eq!(state.phase, goat2_contracts::ProviderAuthPhase::Waiting);
    assert_eq!(
        state.authorization_url, None,
        "the bad URL is dropped, the phase stays"
    );
    let codex = eventually_provider(&t, |e| e.auth_flow.is_some()).await;
    serde_json::to_value(&codex).expect("the entry still serializes");
}

#[tokio::test]
async fn cancelling_an_older_flow_keeps_the_running_one() {
    let t = setup(manual()).await;
    t.fake.set_provider_setup(
        Some((
            Vec::new(),
            auth_state("codex", "waiting", Some("https://auth.example.invalid/x")),
        )),
        None,
    );
    t.fake.set_probe(Ok(ready_probe("0.167.0")));
    t.host.command(refresh("old-flow-0", None)).await.unwrap();
    eventually_provider(&t, |e| e.setup.as_ref().is_some_and(|s| s.can_authenticate)).await;
    t.host.command(auth_start("old-flow-1")).await.unwrap();
    t.host
        .command(ClientFrame::ProviderAuthCancel {
            machine: None,
            req_id: "r".into(),
            client_request_id: "old-flow-2".into(),
            instance_id: "codex".into(),
            flow_id: "flow-0".into(),
        })
        .await
        .unwrap();
    let codex = eventually_provider(&t, |e| e.auth_flow.is_some()).await;
    let flow = codex.auth_flow.unwrap();
    assert_eq!(flow.flow_id.as_deref(), Some("flow-1"));
    assert_eq!(flow.phase, goat2_contracts::ProviderAuthPhase::Waiting);
}

#[tokio::test]
async fn turning_a_provider_back_on_never_sends_an_empty_list() {
    let t = setup(manual()).await;
    t.fake.set_probe(Ok(ready_probe("0.167.0")));
    let mut rx = t.host.watch_providers();
    eventually_provider(&t, |e| e.probe.version.as_deref() == Some("0.167.0")).await;
    t.host
        .command(set_instance("chk-off", "codex", "codex", false))
        .await
        .unwrap();
    eventually_provider(&t, |e| !e.enabled).await;
    t.fake.set_probe_delay(Duration::from_millis(300));
    rx.borrow_and_update();
    t.host
        .command(set_instance("chk-on", "codex", "codex", true))
        .await
        .unwrap();
    // Every list sent until the probe lands keeps the codex row (as being checked).
    let deadline = Instant::now() + Duration::from_secs(3);
    loop {
        let changed = tokio::time::timeout_at(deadline.into(), rx.changed()).await;
        let list = rx.borrow_and_update().clone().unwrap();
        let codex = list.iter().find(|e| e.instance_id.as_str() == "codex");
        assert!(codex.is_some(), "a list without the codex row: {list:?}");
        let codex = codex.unwrap();
        if codex.probe.status == goat2_contracts::ServerProviderState::Ready || changed.is_err() {
            assert!(codex.enabled);
            break;
        }
        assert_eq!(codex.probe.message.as_deref(), Some("Checking status…"));
    }
}

#[tokio::test]
async fn a_refresh_during_the_initial_probe_never_sends_an_empty_first_list() {
    // A UI subscribes (starting the initial probe) and refreshes at once: the refresh makes
    // the initial probe's results stale, yet the first list must still list the provider.
    let t = setup(manual()).await;
    t.fake.set_probe(Ok(ready_probe("0.167.0")));
    t.fake.set_probe_delay(Duration::from_millis(300));
    let mut rx = t.host.watch_providers();
    tokio::time::sleep(Duration::from_millis(50)).await;
    t.host.command(refresh("first-1", None)).await.unwrap();
    tokio::time::timeout(Duration::from_secs(3), rx.changed())
        .await
        .expect("a first list")
        .unwrap();
    let list = rx.borrow_and_update().clone().unwrap();
    let codex = list.iter().find(|e| e.instance_id.as_str() == "codex");
    assert!(codex.is_some(), "first published list: {list:?}");
    assert_eq!(codex.unwrap().probe.version.as_deref(), Some("0.167.0"));
}

#[tokio::test]
async fn providers_are_probed_on_demand_and_once() {
    let t = setup(manual()).await;
    t.fake.set_probe(Ok(ready_probe("0.167.0")));
    tokio::time::sleep(Duration::from_millis(100)).await;
    assert_eq!(t.fake.probes(), 0, "no probe at startup");
    // A full refresh before anyone subscribes is the initial probe.
    t.host.command(refresh("once-1", None)).await.unwrap();
    let _a = t.host.watch_providers();
    let _b = t.host.watch_providers();
    eventually_provider(&t, |e| e.probe.version.as_deref() == Some("0.167.0")).await;
    tokio::time::sleep(Duration::from_millis(100)).await;
    assert_eq!(
        t.fake.probes(),
        1,
        "subscriptions after a full refresh probe nothing more"
    );
}

/// refresh_providers as the web sends it (`refreshModels` only when set).
fn refresh_models(key: &str, instance: Option<&str>, refresh_models: Option<bool>) -> ClientFrame {
    let mut v = serde_json::json!({"type":"refresh_providers","reqId":"r","clientRequestId":key});
    if let Some(instance) = instance {
        v["instanceId"] = instance.into();
    }
    if let Some(refresh_models) = refresh_models {
        v["refreshModels"] = refresh_models.into();
    }
    serde_json::from_value(v).unwrap()
}

/// The (instance id, refresh_models) of each probe the host ran, in order.
fn probe_options(t: &T) -> Vec<(String, bool)> {
    t.fake
        .probe_options()
        .into_iter()
        .map(|(id, options)| (id, options.refresh_models))
        .collect()
}

#[tokio::test]
async fn a_named_refresh_with_refresh_models_asks_only_that_instance_to_reload_its_catalog() {
    let t = setup(manual()).await;
    t.fake.set_probe(Ok(ready_probe("0.167.0")));
    t.host
        .command(set_instance("models-1", "codex-2", "codex", true))
        .await
        .unwrap();
    t.host.command(refresh("models-full", None)).await.unwrap();
    eventually("both instances probed", || {
        let seen = probe_options(&t);
        seen.iter().any(|(id, _)| id == "codex") && seen.iter().any(|(id, _)| id == "codex-2")
    })
    .await;
    t.host
        .command(refresh_models("models-named", Some("codex-2"), Some(true)))
        .await
        .unwrap();
    eventually("codex-2 asked to reload", || {
        probe_options(&t)
            .iter()
            .any(|(id, reload)| id == "codex-2" && *reload)
    })
    .await;
    let seen = probe_options(&t);
    assert_eq!(
        seen.iter().filter(|(_, reload)| *reload).count(),
        1,
        "only the named refresh reloads: {seen:?}"
    );
    assert!(
        seen.iter()
            .filter(|(id, _)| id == "codex")
            .all(|(_, reload)| !reload),
        "the other instance is never asked to reload: {seen:?}"
    );
}

#[tokio::test]
async fn a_full_refresh_with_refresh_models_reaches_every_instance_and_no_other_probe_reloads() {
    let t = setup(manual()).await;
    t.fake.set_probe(Ok(ready_probe("0.167.0")));
    t.host
        .command(set_instance("reload-1", "codex-2", "codex", true))
        .await
        .unwrap();
    // The initial probe (first subscription) and the probe after the setting are background.
    let _rx = t.host.watch_providers();
    eventually("initial and setting probes", || {
        let seen = probe_options(&t);
        seen.iter().filter(|(id, _)| id == "codex").count() >= 1
            && seen.iter().filter(|(id, _)| id == "codex-2").count() >= 2
    })
    .await;
    let seen = probe_options(&t);
    assert!(seen.iter().all(|(_, reload)| !reload), "{seen:?}");
    // A refresh without refreshModels, or with it false, never asks for a reload.
    for (key, flag) in [("reload-none", None), ("reload-false", Some(false))] {
        let before = probe_options(&t).len();
        t.host
            .command(refresh_models(key, None, flag))
            .await
            .unwrap();
        eventually("both probed", || probe_options(&t).len() >= before + 2).await;
        let new = probe_options(&t).split_off(before);
        assert_eq!(new.len(), 2, "{key}: {new:?}");
        assert!(new.iter().all(|(_, reload)| !reload), "{key}: {new:?}");
    }
    // With refreshModels and no instance, every listed instance is asked to reload.
    let before = probe_options(&t).len();
    t.host
        .command(refresh_models("reload-all", None, Some(true)))
        .await
        .unwrap();
    eventually("both probed", || probe_options(&t).len() >= before + 2).await;
    let mut new = probe_options(&t).split_off(before);
    new.sort();
    assert_eq!(
        new,
        vec![("codex".to_string(), true), ("codex-2".to_string(), true)]
    );
}

#[tokio::test]
async fn an_unsafe_instance_id_is_refused_before_any_folder_exists() {
    let t = setup(manual()).await;
    let long = "a".repeat(65);
    for (n, id) in [
        "../x",
        "a/b",
        "..",
        ".hidden",
        "x\0y",
        "",
        " codex-2",
        "2nd",
        long.as_str(),
    ]
    .into_iter()
    .enumerate()
    {
        let refused = t
            .host
            .command(set_instance(&format!("unsafe-{n}"), id, "codex", true))
            .await
            .unwrap_err();
        assert_eq!(refused.reason, "invalid_request", "{id:?}");
    }
    t.host.command(refresh("unsafe-r", None)).await.unwrap();
    eventually_provider(&t, |_| true).await;
    let data = t._dir.as_ref().unwrap().path();
    assert!(
        !data.join("provider-homes").exists(),
        "no home for the default instance or a refused id"
    );
    assert!(!data.join("x").exists() && !data.parent().unwrap().join("x").exists());
}

#[tokio::test]
async fn each_provider_instance_runs_with_its_own_home() {
    let t = setup(manual()).await;
    t.fake.set_probe(Ok(ready_probe("0.167.0")));
    t.host
        .command(set_instance("home-1", "codex-2", "codex", true))
        .await
        .unwrap();
    t.host.command(refresh("home-r", None)).await.unwrap();
    eventually_provider(&t, |e| e.probe.version.as_deref() == Some("0.167.0")).await;
    let home = t
        ._dir
        .as_ref()
        .unwrap()
        .path()
        .join("provider-homes")
        .join("codex-2");
    eventually("both instances probed", || {
        let seen = t.fake.probe_targets();
        seen.iter().any(|p| p.instance_id.as_str() == "codex")
            && seen.iter().any(|p| p.instance_id.as_str() == "codex-2")
    })
    .await;
    for target in t.fake.probe_targets() {
        match target.instance_id.as_str() {
            // The default instance keeps the driver's shared home.
            "codex" => assert_eq!(target.home, None),
            "codex-2" => assert_eq!(target.home.as_deref(), Some(home.as_path())),
            other => panic!("unexpected instance {other}"),
        }
    }
    let meta = std::fs::metadata(&home).unwrap();
    assert!(meta.is_dir());
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(meta.permissions().mode() & 0o777, 0o700);
    }
    // A thread on the second instance starts with that instance and its home.
    t.host
        .command(ClientFrame::StartThread {
            additional_workspace_roots: None,
            context_records: None,
            interaction_mode: None,
            attachments: None,
            machine: None,
            req_id: "r-home-thread".into(),
            client_request_id: "home-thread".into(),
            kind: ThreadKind::User,
            title: Some("second account".into()),
            bot_id: None,
            parent: None,
            side_chat_of: None,
            model_selection: Some(ModelSelection {
                instance_id: "codex-2".into(),
                model: "test-model".into(),
                options: None,
            }),
            runtime_mode: None,
            cwd: Some("/tmp".into()),
            text: Some("hi".into()),
            mode: None,
            workspace_strategy: None,
            project_id: None,
        })
        .await
        .unwrap();
    eventually("started", || !t.fake.start_targets().is_empty()).await;
    let started = t.fake.start_targets().pop().unwrap().expect("an instance");
    assert_eq!(started.instance_id.as_str(), "codex-2");
    assert_eq!(started.home.as_deref(), Some(home.as_path()));
    // Turning it off keeps its home (credentials stay until sign-out).
    t.host
        .command(set_instance("home-off", "codex-2", "codex", false))
        .await
        .unwrap();
    assert!(home.is_dir());
}

#[tokio::test]
async fn instance_ids_that_differ_only_in_case_are_refused() {
    // macOS folders ignore case: such ids would share one home and its credentials.
    let t = setup(manual()).await;
    t.host
        .command(set_instance("case-1", "codex-2", "codex", true))
        .await
        .unwrap();
    for (n, id) in ["Codex-2", "CODEX"].into_iter().enumerate() {
        let refused = t
            .host
            .command(set_instance(&format!("case-r{n}"), id, "codex", true))
            .await
            .unwrap_err();
        assert_eq!(refused.reason, "invalid_request", "{id}");
    }
}

#[cfg(unix)]
#[tokio::test]
async fn a_linked_provider_home_is_never_used() {
    let t = setup(manual()).await;
    t.fake.set_probe(Ok(ready_probe("0.167.0")));
    let data = t._dir.as_ref().unwrap().path().to_path_buf();
    let elsewhere = tempfile::tempdir().unwrap();
    std::fs::create_dir(data.join("provider-homes")).unwrap();
    std::os::unix::fs::symlink(
        elsewhere.path(),
        data.join("provider-homes").join("codex-2"),
    )
    .unwrap();
    t.host
        .command(set_instance("link-1", "codex-2", "codex", true))
        .await
        .unwrap();
    t.host.command(refresh("link-r", None)).await.unwrap();
    let rx = t.host.watch_providers();
    eventually("codex-2 reported as an error", || {
        rx.borrow()
            .as_ref()
            .and_then(|l| {
                l.iter()
                    .find(|e| e.instance_id.as_str() == "codex-2")
                    .cloned()
            })
            .is_some_and(|e| e.probe.status == goat2_contracts::ServerProviderState::Error)
    })
    .await;
    assert!(
        t.fake
            .probe_targets()
            .iter()
            .all(|p| p.instance_id.as_str() != "codex-2"),
        "never probed through the link"
    );
    // A thread on it never starts (no fallback to the shared home).
    t.host
        .command(ClientFrame::StartThread {
            additional_workspace_roots: None,
            context_records: None,
            interaction_mode: None,
            attachments: None,
            machine: None,
            req_id: "r-link-thread".into(),
            client_request_id: "link-thread".into(),
            kind: ThreadKind::User,
            title: Some("linked".into()),
            bot_id: None,
            parent: None,
            side_chat_of: None,
            model_selection: Some(ModelSelection {
                instance_id: "codex-2".into(),
                model: "test-model".into(),
                options: None,
            }),
            runtime_mode: None,
            cwd: Some("/tmp".into()),
            text: Some("hi".into()),
            mode: None,
            workspace_strategy: None,
            project_id: None,
        })
        .await
        .unwrap();
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert!(t.fake.start_targets().is_empty(), "no session started");
    assert!(
        std::fs::read_dir(elsewhere.path())
            .unwrap()
            .next()
            .is_none()
    );
}

#[tokio::test]
async fn an_invalid_instance_id_in_the_file_is_kept_but_never_used() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().to_path_buf();
    let file = path.join("provider-instances.json");
    std::fs::write(
        &file,
        r#"[{"instanceId":"../x","driver":"codex","enabled":true}]"#,
    )
    .unwrap();
    let fake = FakeEngine::new(manual());
    fake.set_probe(Ok(ready_probe("0.167.0")));
    let t = open_at(&path, Some(dir), fake, 1).await;
    t.host.command(refresh("bad-file", None)).await.unwrap();
    eventually_provider(&t, |e| e.probe.version.as_deref() == Some("0.167.0")).await;
    let list = t.host.watch_providers().borrow().clone().unwrap();
    assert!(
        list.iter().all(|e| e.instance_id.as_str() != "../x"),
        "{list:?}"
    );
    assert!(
        t.fake
            .probe_targets()
            .iter()
            .all(|p| p.instance_id.as_str() != "../x")
    );
    let refused = t
        .host
        .command(refresh("bad-one", Some("../x")))
        .await
        .unwrap_err();
    assert_eq!(refused.reason, "provider_not_found");
    assert!(!path.join("provider-homes").exists());
    assert!(std::fs::read_to_string(&file).unwrap().contains("../x"));
}

fn signins(t: &T, id: &ThreadId) -> Vec<goat2_contracts::RequestOpened> {
    events(t, id)
        .into_iter()
        .filter_map(|e| match e {
            LogEvent::RequestOpened(o) if o.kind == RequestKind::Signin => Some(o),
            _ => None,
        })
        .collect()
}

fn last_run(t: &T, id: &ThreadId) -> Option<goat2_contracts::RunId> {
    events(t, id).into_iter().rev().find_map(|e| match e {
        LogEvent::RunStarted(s) => Some(s.run_id),
        _ => None,
    })
}

fn resolved_text(t: &T, id: &ThreadId, request_id: &goat2_contracts::RequestId) -> Option<String> {
    events(t, id).into_iter().find_map(|e| match e {
        LogEvent::RequestResolved(r) if &r.request_id == request_id => r.text,
        _ => None,
    })
}

/// Whether any file under the host's data dir contains `needle`.
fn data_contains(t: &T, needle: &str) -> bool {
    fn walk(dir: &std::path::Path, needle: &[u8]) -> bool {
        std::fs::read_dir(dir).unwrap().flatten().any(|entry| {
            let path = entry.path();
            if path.is_dir() {
                walk(&path, needle)
            } else {
                std::fs::read(&path)
                    .is_ok_and(|bytes| bytes.windows(needle.len()).any(|w| w == needle))
            }
        })
    }
    walk(t._dir.as_ref().unwrap().path(), needle.as_bytes())
}

#[tokio::test]
async fn usage_is_live_and_only_finished_snapshot_is_durable() {
    let t = setup(manual()).await;
    let id = start_user_thread(&t, "usage", Some("hello")).await;
    eventually("running", || running(&t, &id)).await;
    let (mut rx, _) = t.host.watch_thread(&id);
    let usage = |n| serde_json::from_value(serde_json::json!({"usedTokens": n})).unwrap();
    t.fake.emit(
        &id,
        goat2_host::engine::EngineEvent::TokenUsage {
            turn_id: Some("stale".into()),
            usage: usage(31_415_926),
        },
    );
    t.fake.emit(
        &id,
        goat2_host::engine::EngineEvent::TokenUsage {
            turn_id: None,
            usage: usage(27_182_818),
        },
    );
    let live = tokio::time::timeout(WAIT, async {
        loop {
            if let goat2_host::api::ThreadLive::Usage { usage, updated_at } =
                rx.recv().await.unwrap()
            {
                break (usage, updated_at);
            }
        }
    })
    .await
    .unwrap();
    assert_eq!(live.0.used_tokens, 27_182_818);
    assert!(chrono::DateTime::parse_from_rfc3339(&live.1).is_ok());
    t.fake.finish_turn(&id, "done");
    eventually("finished", || count(&t, &id, "run.finished") == 1).await;
    let finished = events(&t, &id)
        .into_iter()
        .find_map(|e| match e {
            LogEvent::RunFinished(e) => Some(e),
            _ => None,
        })
        .unwrap();
    assert_eq!(finished.token_usage.unwrap().used_tokens, 27_182_818);
    assert_eq!(
        t.host
            .store()
            .card(&id)
            .unwrap()
            .context_usage
            .unwrap()
            .used_tokens,
        27_182_818
    );
    assert!(!data_contains(&t, "thread_usage"));
    assert!(!data_contains(&t, "31415926"));
}

#[tokio::test]
async fn keyed_signin_answers_engine_and_declines_at_run_end() {
    for (requested, expected) in [
        (RequestOutcome::Answered, RequestOutcome::Accept),
        (RequestOutcome::Decline, RequestOutcome::Decline),
        (RequestOutcome::Cancel, RequestOutcome::Decline),
    ] {
        let t = setup(manual()).await;
        let id = start_user_thread(&t, "keyed", Some("hello")).await;
        eventually("running", || running(&t, &id)).await;
        t.fake.emit(
            &id,
            goat2_host::engine::EngineEvent::AuthRequired {
                key: Some("SECRET-KEY".into()),
                turn_id: t.fake.active_turn(&id),
                url: None,
                message: "signin".into(),
            },
        );
        eventually("signin", || !signins(&t, &id).is_empty()).await;
        let request_id = signins(&t, &id)[0].request_id.clone();
        t.host
            .command(ClientFrame::ResolveRequest {
                machine: None,
                req_id: "r".into(),
                client_request_id: "resolve".into(),
                thread_id: id.clone(),
                request_id,
                outcome: requested,
                text: None,
                answers: None,
                option_id: None,
            })
            .await
            .unwrap();
        assert!(t.fake.calls().iter().any(|c| matches!(c, FakeCall::Answer { key, outcome, .. } if key == "SECRET-KEY" && *outcome == expected)));
        assert!(!data_contains(&t, "SECRET-KEY"));
    }
    let t = setup(manual()).await;
    let id = start_user_thread(&t, "keyed-end", Some("hello")).await;
    eventually("running", || running(&t, &id)).await;
    t.fake.emit(
        &id,
        goat2_host::engine::EngineEvent::AuthRequired {
            key: Some("KEY-END".into()),
            turn_id: t.fake.active_turn(&id),
            url: None,
            message: "signin".into(),
        },
    );
    eventually("signin", || !signins(&t, &id).is_empty()).await;
    t.fake.finish_turn(&id, "done");
    eventually("run finished", || count(&t, &id, "run.finished") == 1).await;
    assert!(t.fake.calls().iter().any(|c| matches!(c, FakeCall::Answer { key, outcome: RequestOutcome::Decline, .. } if key == "KEY-END")));
    assert!(!data_contains(&t, "KEY-END"));
}

#[tokio::test]
async fn a_repeated_keyed_signin_declines_the_replaced_key_and_errors_never_show_a_key() {
    let t = setup(manual()).await;
    let id = start_user_thread(&t, "keyed-repeat", Some("hello")).await;
    eventually("running", || running(&t, &id)).await;
    let auth = |key: &str| goat2_host::engine::EngineEvent::AuthRequired {
        key: Some(key.to_owned()),
        turn_id: t.fake.active_turn(&id),
        url: None,
        message: "signin".into(),
    };
    t.fake.emit(&id, auth("KEY-FIRST-7731"));
    eventually("signin", || !signins(&t, &id).is_empty()).await;
    t.fake.emit(&id, auth("KEY-SECOND-7732"));
    eventually("first key declined", || {
        t.fake.calls().iter().any(|c| matches!(c, FakeCall::Answer { key, outcome: RequestOutcome::Decline, .. } if key == "KEY-FIRST-7731"))
    })
    .await;
    assert_eq!(signins(&t, &id).len(), 1, "one request per scope");
    // The engine fails the answer with an error naming the key: the reply carries no key.
    t.fake.fail_answers(true);
    let request_id = signins(&t, &id)[0].request_id.clone();
    let reply = t
        .host
        .command(ClientFrame::ResolveRequest {
            machine: None,
            req_id: "r".into(),
            client_request_id: "resolve-fail".into(),
            thread_id: id.clone(),
            request_id,
            outcome: RequestOutcome::Answered,
            text: None,
            answers: None,
            option_id: None,
        })
        .await;
    let shown = format!("{reply:?}");
    assert!(reply.is_err(), "{shown}");
    assert!(!shown.contains("KEY-SECOND-7732"), "{shown}");
    assert!(t.fake.calls().iter().any(|c| matches!(c, FakeCall::Answer { key, outcome: RequestOutcome::Accept, .. } if key == "KEY-SECOND-7732")));
    assert!(!data_contains(&t, "KEY-FIRST-7731"));
    assert!(!data_contains(&t, "KEY-SECOND-7732"));
}

#[tokio::test]
async fn a_late_keyed_signin_is_declined_and_a_failed_decline_is_retried() {
    // A keyed sign-in naming a turn that already ended is declined, not left waiting.
    let t = setup(manual()).await;
    let id = start_user_thread(&t, "keyed-late", Some("hello")).await;
    eventually("running", || running(&t, &id)).await;
    let ended = t.fake.active_turn(&id).unwrap();
    t.fake.finish_turn(&id, "done");
    eventually("run finished", || count(&t, &id, "run.finished") == 1).await;
    t.fake.emit(
        &id,
        goat2_host::engine::EngineEvent::AuthRequired {
            key: Some("KEY-LATE-4401".into()),
            turn_id: Some(ended),
            url: None,
            message: "signin".into(),
        },
    );
    eventually("late key declined", || {
        t.fake.calls().iter().any(|c| matches!(c, FakeCall::Answer { key, outcome: RequestOutcome::Decline, .. } if key == "KEY-LATE-4401"))
    })
    .await;
    assert!(signins(&t, &id).is_empty(), "no request for an ended turn");

    // A decline that fails while a newer key replaces the old one is retried at run end.
    let t = setup(manual()).await;
    let id = start_user_thread(&t, "keyed-retry", Some("hello")).await;
    eventually("running", || running(&t, &id)).await;
    let auth = |key: &str| goat2_host::engine::EngineEvent::AuthRequired {
        key: Some(key.to_owned()),
        turn_id: t.fake.active_turn(&id),
        url: None,
        message: "signin".into(),
    };
    t.fake.emit(&id, auth("KEY-OLD-4402"));
    eventually("signin", || !signins(&t, &id).is_empty()).await;
    t.fake.fail_answers(true);
    t.fake.emit(&id, auth("KEY-NEW-4403"));
    let declines = |key: &'static str| {
        t.fake
            .calls()
            .iter()
            .filter(|c| matches!(c, FakeCall::Answer { key: k, outcome: RequestOutcome::Decline, .. } if k == key))
            .count()
    };
    eventually("first decline attempted", || declines("KEY-OLD-4402") == 1).await;
    t.fake.fail_answers(false);
    t.fake.finish_turn(&id, "done");
    eventually("run finished", || count(&t, &id, "run.finished") == 1).await;
    eventually("old key retried", || declines("KEY-OLD-4402") == 2).await;
    assert_eq!(
        declines("KEY-NEW-4403"),
        1,
        "the current key is declined at run end"
    );
    assert!(!data_contains(&t, "KEY-OLD-4402"));
}

#[tokio::test]
async fn a_key_answered_after_a_failed_decline_is_never_declined_later() {
    let t = setup(manual()).await;
    let id = start_user_thread(&t, "keyed-aba", Some("hello")).await;
    eventually("running", || running(&t, &id)).await;
    let auth = |key: &str| goat2_host::engine::EngineEvent::AuthRequired {
        key: Some(key.to_owned()),
        turn_id: t.fake.active_turn(&id),
        url: None,
        message: "signin".into(),
    };
    let answers = |key: &'static str, outcome: RequestOutcome| {
        t.fake
            .calls()
            .iter()
            .filter(|c| matches!(c, FakeCall::Answer { key: k, outcome: o, .. } if k == key && *o == outcome))
            .count()
    };
    // A, then B while declines fail (A waits for a retry), then A again.
    t.fake.emit(&id, auth("KEY-A-5501"));
    eventually("signin", || !signins(&t, &id).is_empty()).await;
    t.fake.fail_answers(true);
    t.fake.emit(&id, auth("KEY-B-5502"));
    eventually("A decline failed", || {
        answers("KEY-A-5501", RequestOutcome::Decline) == 1
    })
    .await;
    t.fake.emit(&id, auth("KEY-B-5502"));
    t.fake.emit(&id, auth("KEY-A-5501"));
    eventually("B decline attempted", || {
        answers("KEY-B-5502", RequestOutcome::Decline) >= 1
    })
    .await;
    t.fake.fail_answers(false);
    // The person accepts A; the run end must not decline it afterwards.
    let request_id = signins(&t, &id)[0].request_id.clone();
    t.host
        .command(ClientFrame::ResolveRequest {
            machine: None,
            req_id: "r".into(),
            client_request_id: "resolve-a".into(),
            thread_id: id.clone(),
            request_id,
            outcome: RequestOutcome::Answered,
            text: None,
            answers: None,
            option_id: None,
        })
        .await
        .unwrap();
    assert_eq!(answers("KEY-A-5501", RequestOutcome::Accept), 1);
    t.fake.finish_turn(&id, "done");
    eventually("run finished", || count(&t, &id, "run.finished") == 1).await;
    eventually("B retried", || {
        answers("KEY-B-5502", RequestOutcome::Decline) >= 2
    })
    .await;
    assert_eq!(
        answers("KEY-A-5501", RequestOutcome::Decline),
        1,
        "A was only declined while it was replaced"
    );
    let b_retries = answers("KEY-B-5502", RequestOutcome::Decline);
    assert_eq!(b_retries, 2, "B is queued once and retried once");
}

#[tokio::test]
async fn one_engine_key_has_one_signin_and_one_answer() {
    for (requested, expected) in [
        (RequestOutcome::Answered, RequestOutcome::Accept),
        (RequestOutcome::Decline, RequestOutcome::Decline),
    ] {
        let t = setup(manual()).await;
        let id = start_user_thread(&t, "keyed-shared", Some("hello")).await;
        eventually("running", || running(&t, &id)).await;
        let answers = || {
            t.fake
                .calls()
                .iter()
                .filter(|c| matches!(c, FakeCall::Answer { key, .. } if key == "KEY-SHARED-6601"))
                .count()
        };
        let turn = t.fake.active_turn(&id).unwrap();
        // The engine raises the same key at session level and for the running turn.
        for turn_id in [None, Some(turn.clone())] {
            t.fake.emit(
                &id,
                goat2_host::engine::EngineEvent::AuthRequired {
                    key: Some("KEY-SHARED-6601".into()),
                    turn_id,
                    url: None,
                    message: "signin".into(),
                },
            );
        }
        // A probe key on a turn that never ran is declined after both, settling the order.
        t.fake.emit(
            &id,
            goat2_host::engine::EngineEvent::AuthRequired {
                key: Some("KEY-PROBE-6602".into()),
                turn_id: Some("turn-never".into()),
                url: None,
                message: "signin".into(),
            },
        );
        eventually("probe declined", || {
            t.fake
                .calls()
                .iter()
                .any(|c| matches!(c, FakeCall::Answer { key, .. } if key == "KEY-PROBE-6602"))
        })
        .await;
        assert_eq!(signins(&t, &id).len(), 1, "one key, one sign-in request");
        // The person answers it: exactly one engine answer, with the person's outcome.
        let request_id = signins(&t, &id)[0].request_id.clone();
        t.host
            .command(ClientFrame::ResolveRequest {
                machine: None,
                req_id: "r".into(),
                client_request_id: "resolve-shared".into(),
                thread_id: id.clone(),
                request_id,
                outcome: requested,
                text: None,
                answers: None,
                option_id: None,
            })
            .await
            .unwrap();
        assert!(t.fake.calls().iter().any(|c| matches!(c, FakeCall::Answer { key, outcome, .. } if key == "KEY-SHARED-6601" && *outcome == expected)));
        // Neither the run end nor a late repeat answers that key again.
        t.fake.finish_turn(&id, "done");
        eventually("run finished", || count(&t, &id, "run.finished") == 1).await;
        t.fake.emit(
            &id,
            goat2_host::engine::EngineEvent::AuthRequired {
                key: Some("KEY-PROBE-6603".into()),
                turn_id: Some("turn-never".into()),
                url: None,
                message: "signin".into(),
            },
        );
        eventually("second probe declined", || {
            t.fake
                .calls()
                .iter()
                .any(|c| matches!(c, FakeCall::Answer { key, .. } if key == "KEY-PROBE-6603"))
        })
        .await;
        assert_eq!(answers(), 1, "the shared key is answered once");
    }
}

#[tokio::test]
async fn a_settled_signin_key_is_never_answered_again() {
    let t = setup(manual()).await;
    let id = start_user_thread(&t, "keyed-settled", Some("hello")).await;
    eventually("running", || running(&t, &id)).await;
    let turn = t.fake.active_turn(&id).unwrap();
    let auth = |key: &str, turn_id: Option<String>| goat2_host::engine::EngineEvent::AuthRequired {
        key: Some(key.to_owned()),
        turn_id,
        url: None,
        message: "signin".into(),
    };
    let answered = |key: &'static str| {
        t.fake
            .calls()
            .iter()
            .filter(|c| matches!(c, FakeCall::Answer { key: k, .. } if k == key))
            .count()
    };
    let probe = |n: &'static str| async move {
        eventually("probe", || answered(n) == 1).await;
    };
    // The person accepts K.
    t.fake.emit(&id, auth("KEY-K-7701", Some(turn.clone())));
    eventually("signin", || signins(&t, &id).len() == 1).await;
    let request_id = signins(&t, &id)[0].request_id.clone();
    t.host
        .command(ClientFrame::ResolveRequest {
            machine: None,
            req_id: "r".into(),
            client_request_id: "resolve-k".into(),
            thread_id: id.clone(),
            request_id,
            outcome: RequestOutcome::Answered,
            text: None,
            answers: None,
            option_id: None,
        })
        .await
        .unwrap();
    assert_eq!(answered("KEY-K-7701"), 1);
    // K again for the live turn, at session level, and for a turn that ended: all ignored.
    t.fake.emit(&id, auth("KEY-K-7701", Some(turn.clone())));
    t.fake.emit(&id, auth("KEY-K-7701", None));
    t.fake
        .emit(&id, auth("KEY-K-7701", Some("turn-gone".into())));
    t.fake
        .emit(&id, auth("KEY-PROBE-7702", Some("turn-gone".into())));
    probe("KEY-PROBE-7702").await;
    assert_eq!(answered("KEY-K-7701"), 1, "K is answered once");
    assert_eq!(
        signins(&t, &id).len(),
        1,
        "no new request for a settled key"
    );

    // L: the first decline fails, a later one succeeds; the run end does not answer it again.
    t.fake.fail_answers(true);
    t.fake
        .emit(&id, auth("KEY-L-7703", Some("turn-gone".into())));
    eventually("failed decline", || answered("KEY-L-7703") == 1).await;
    t.fake.fail_answers(false);
    t.fake
        .emit(&id, auth("KEY-L-7703", Some("turn-gone".into())));
    eventually("successful decline", || answered("KEY-L-7703") == 2).await;
    t.fake.finish_turn(&id, "done");
    eventually("run finished", || count(&t, &id, "run.finished") == 1).await;
    t.fake
        .emit(&id, auth("KEY-PROBE-7704", Some("turn-gone".into())));
    probe("KEY-PROBE-7704").await;
    assert_eq!(
        answered("KEY-L-7703"),
        2,
        "no retry after a successful decline"
    );
}

#[tokio::test]
async fn a_completed_steer_is_not_requeued_by_a_later_cancel() {
    let t = setup(manual()).await;
    let id = start_user_thread(&t, "steer-completed", Some("start")).await;
    eventually("running", || running(&t, &id)).await;
    let turn = t.fake.active_turn(&id).unwrap();
    send(
        &t,
        &id,
        "steer-completed-more",
        "also this",
        InputMode::Steer,
    )
    .await;
    let steered = t
        .fake
        .calls()
        .into_iter()
        .find_map(|c| match c {
            FakeCall::Steer { input_ids, .. } => input_ids.first().cloned(),
            _ => None,
        })
        .expect("the steer reached the engine");
    let delivered = |t: &T| count(t, &id, "input.delivered");
    let before = delivered(&t);
    for status in [
        goat2_host::engine::SteerStatus::Completed,
        goat2_host::engine::SteerStatus::Cancelled {
            reason: "discarded".into(),
        },
    ] {
        t.fake.emit(
            &id,
            goat2_host::engine::EngineEvent::SteerUpdated {
                turn_id: turn.clone(),
                input_ids: vec![steered.as_str().into()],
                status,
            },
        );
    }
    // The turn ends after both events were handled; the read steer never comes back.
    t.fake.finish_turn(&id, "done");
    eventually("run finished", || count(&t, &id, "run.finished") == 1).await;
    assert_eq!(
        delivered(&t),
        before,
        "no second input.delivered for a read steer"
    );
    assert!(
        !t.host
            .store()
            .fold(&id)
            .unwrap()
            .queued_inputs
            .iter()
            .any(|q| q.input_id.as_str() == steered),
        "the read steer is not queued again"
    );
}

#[tokio::test]
async fn an_engine_closed_keyed_signin_closes_and_is_never_answered() {
    let t = setup(manual()).await;
    let id = start_user_thread(&t, "keyed-closed", Some("hello")).await;
    eventually("running", || running(&t, &id)).await;
    let turn = t.fake.active_turn(&id);
    t.fake.emit(
        &id,
        goat2_host::engine::EngineEvent::AuthRequired {
            key: Some("KEY-C-8801".into()),
            turn_id: turn.clone(),
            url: None,
            message: "signin".into(),
        },
    );
    eventually("signin", || signins(&t, &id).len() == 1).await;
    t.fake.emit(
        &id,
        goat2_host::engine::EngineEvent::RequestClosed {
            key: "KEY-C-8801".into(),
        },
    );
    eventually("closed", || {
        t.host.store().fold(&id).unwrap().open_requests.is_empty()
    })
    .await;
    // A later repeat of the closed key and the run end never answer it.
    t.fake.emit(
        &id,
        goat2_host::engine::EngineEvent::AuthRequired {
            key: Some("KEY-C-8801".into()),
            turn_id: turn,
            url: None,
            message: "signin".into(),
        },
    );
    t.fake.finish_turn(&id, "done");
    eventually("run finished", || count(&t, &id, "run.finished") == 1).await;
    assert_eq!(signins(&t, &id).len(), 1, "no new request for a closed key");
    assert!(
        !t.fake
            .calls()
            .iter()
            .any(|c| matches!(c, FakeCall::Answer { key, .. } if key == "KEY-C-8801")),
        "the engine is never answered for a key it closed"
    );
}

#[tokio::test]
async fn an_engine_closed_key_waiting_for_a_retry_is_never_answered() {
    let t = setup(manual()).await;
    let id = start_user_thread(&t, "keyed-closed-retry", Some("hello")).await;
    eventually("running", || running(&t, &id)).await;
    let turn = t.fake.active_turn(&id);
    let auth = |key: &str| goat2_host::engine::EngineEvent::AuthRequired {
        key: Some(key.to_owned()),
        turn_id: turn.clone(),
        url: None,
        message: "signin".into(),
    };
    let answers = |key: &'static str| {
        t.fake
            .calls()
            .iter()
            .filter(|c| matches!(c, FakeCall::Answer { key: k, .. } if k == key))
            .count()
    };
    // A is replaced by B while declines fail: A waits for a retry.
    t.fake.emit(&id, auth("KEY-A-8901"));
    eventually("signin", || signins(&t, &id).len() == 1).await;
    t.fake.fail_answers(true);
    t.fake.emit(&id, auth("KEY-B-8902"));
    eventually("A decline failed", || answers("KEY-A-8901") == 1).await;
    t.fake.fail_answers(false);
    // The engine closes A itself; a repeat of A and the run end never answer it again.
    t.fake.emit(
        &id,
        goat2_host::engine::EngineEvent::RequestClosed {
            key: "KEY-A-8901".into(),
        },
    );
    t.fake.emit(&id, auth("KEY-A-8901"));
    t.fake.finish_turn(&id, "done");
    eventually("run finished", || count(&t, &id, "run.finished") == 1).await;
    eventually("B declined at run end", || answers("KEY-B-8902") == 1).await;
    assert_eq!(
        answers("KEY-A-8901"),
        1,
        "A is not retried after the engine closed it"
    );
    assert_eq!(
        signins(&t, &id).len(),
        1,
        "a closed key opens no new request"
    );
}

/// A store whose appends can be made to fail, to check that a failed log write fences the thread.
struct FlakyStore {
    inner: LaneAStore,
    fail: Arc<std::sync::atomic::AtomicBool>,
    /// Fail only appends that carry an event of this type (e.g. "run.started").
    fail_type: Arc<std::sync::Mutex<Option<&'static str>>>,
    /// How many folds were read (each can read a whole log).
    folds: Arc<std::sync::atomic::AtomicUsize>,
}

impl goat2_host::store::ThreadStore for FlakyStore {
    fn index_epoch(&self) -> goat2_contracts::Epoch {
        self.inner.index_epoch()
    }
    fn create(
        &self,
        id: &ThreadId,
        created: goat2_contracts::ThreadCreated,
    ) -> goat2_host::store::StoreResult<goat2_host::store::Appended> {
        self.inner.create(id, created)
    }
    fn append(
        &self,
        id: &ThreadId,
        events: Vec<LogEvent>,
    ) -> goat2_host::store::StoreResult<goat2_host::store::Appended> {
        if self.fail.load(std::sync::atomic::Ordering::SeqCst) {
            return Err(goat2_host::store::StoreError::Io(std::io::Error::other(
                "injected append failure",
            )));
        }
        if let Some(tag) = *self.fail_type.lock().unwrap()
            && events.iter().any(|e| e.type_tag() == tag)
        {
            return Err(goat2_host::store::StoreError::Io(std::io::Error::other(
                "injected append failure",
            )));
        }
        self.inner.append(id, events)
    }
    fn card(&self, id: &ThreadId) -> Option<goat2_contracts::ThreadCard> {
        self.inner.card(id)
    }
    fn fold(&self, id: &ThreadId) -> Option<goat2_contracts::Fold> {
        self.folds.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        self.inner.fold(id)
    }
    fn cards(&self) -> Vec<goat2_contracts::ThreadCard> {
        self.inner.cards()
    }
    fn cards_after(
        &self,
        after: Option<&goat2_contracts::CardCursor>,
    ) -> goat2_host::store::CardsAfter {
        self.inner.cards_after(after)
    }
    fn subscribe_cards(
        &self,
        after: Option<&goat2_contracts::CardCursor>,
    ) -> (
        goat2_host::store::CardsAfter,
        std::sync::mpsc::Receiver<goat2_host::store::StoreCardUpdate>,
    ) {
        self.inner.subscribe_cards(after)
    }
    fn delete(&self, id: &ThreadId) -> goat2_host::store::StoreResult<()> {
        self.inner.delete(id)
    }
    fn thread_epoch(&self, id: &ThreadId) -> Option<goat2_contracts::Epoch> {
        self.inner.thread_epoch(id)
    }
    fn last_seq(&self, id: &ThreadId) -> Option<u64> {
        self.inner.last_seq(id)
    }
    fn read_after(
        &self,
        id: &ThreadId,
        after: u64,
    ) -> goat2_host::store::StoreResult<Vec<goat2_contracts::LogLine>> {
        self.inner.read_after(id, after)
    }
    fn read_page(
        &self,
        id: &ThreadId,
        before: u64,
        limit: usize,
    ) -> goat2_host::store::StoreResult<(Vec<goat2_contracts::LogLine>, bool)> {
        self.inner.read_page(id, before, limit)
    }
    fn read_blob(
        &self,
        id: &ThreadId,
        blob: &goat2_contracts::BlobRef,
    ) -> goat2_host::store::StoreResult<Vec<u8>> {
        self.inner.read_blob(id, blob)
    }
    fn latest_checkpoint_seq(&self, id: &ThreadId) -> goat2_host::store::StoreResult<Option<u64>> {
        self.inner.latest_checkpoint_seq(id)
    }
    fn latest_run_started(
        &self,
        id: &ThreadId,
    ) -> goat2_host::store::StoreResult<Option<goat2_contracts::RunId>> {
        self.inner.latest_run_started(id)
    }
    fn flush(&self) -> goat2_host::store::StoreResult<()> {
        self.inner.flush()
    }
}

/// A host on a [FlakyStore]: `fail` fails every append, `fail_type` only appends with that event.
async fn flaky_setup(
    script: FakeScript,
) -> (
    T,
    Arc<std::sync::atomic::AtomicBool>,
    Arc<std::sync::Mutex<Option<&'static str>>>,
) {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().to_path_buf();
    let fake = FakeEngine::new(script);
    let (inner, _) = LaneAStore::open(&path).unwrap();
    let fail = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let fail_type = Arc::new(std::sync::Mutex::new(None));
    let store = FlakyStore {
        inner,
        fail: fail.clone(),
        fail_type: fail_type.clone(),
        folds: Arc::new(std::sync::atomic::AtomicUsize::new(0)),
    };
    let host = Host::open(
        opts(&path, 1),
        Arc::new(store),
        Arc::new(fake.clone()),
        StallRecorder::open(&path).unwrap(),
    )
    .unwrap();
    host.set_mcp_url("http://127.0.0.1:1/mcp".into());
    host.start(&[]).await.unwrap();
    (
        T {
            host,
            fake,
            _dir: Some(dir),
        },
        fail,
        fail_type,
    )
}

fn send_frame(id: &ThreadId, key: &str, mode: InputMode) -> ClientFrame {
    ClientFrame::SendInput {
        machine: None,
        context_records: None,
        req_id: format!("r-{key}"),
        client_request_id: key.into(),
        thread_id: id.clone(),
        text: key.into(),
        mode,
        attachments: None,
        workspace_strategy: None,
        expected_pool_owner: None,
        model_override: None,
    }
}

fn turns_of(t: &T, id: &ThreadId) -> usize {
    t.fake
        .calls()
        .iter()
        .filter(|c| matches!(c, FakeCall::Turn { thread_id, .. } if thread_id == id))
        .count()
}

#[tokio::test]
async fn a_failed_run_start_fences_the_thread_and_input_is_refused_visibly() {
    let (t, _fail, fail_type) = flaky_setup(manual()).await;
    let id = start_user_thread(&t, "wf-start", None).await;
    // The durable run start cannot be written: no turn reaches the engine, the thread fences.
    *fail_type.lock().unwrap() = Some("run.started");
    t.host
        .command(send_frame(&id, "wf-start-1", InputMode::Followup))
        .await
        .unwrap();
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert_eq!(turns_of(&t, &id), 0);
    *fail_type.lock().unwrap() = None;
    // Writes work again, but the fenced thread refuses input instead of accepting it silently.
    let refused = t
        .host
        .command(send_frame(&id, "wf-start-2", InputMode::Followup))
        .await
        .unwrap_err();
    assert_eq!(refused.reason, "restart_required");
    assert_eq!(turns_of(&t, &id), 0);
}

#[tokio::test]
async fn a_steer_whose_outcome_cannot_be_saved_is_not_acknowledged() {
    let (t, _fail, fail_type) = flaky_setup(manual()).await;
    let id = start_user_thread(&t, "wf-steer", Some("start")).await;
    // The first input's own outcome line is on disk first: only the steer's can fail below.
    eventually("first input delivered", || first_input_delivered(&t, &id)).await;
    *fail_type.lock().unwrap() = Some("input.delivered");
    let refused = t
        .host
        .command(send_frame(&id, "wf-steer-1", InputMode::Steer))
        .await
        .unwrap_err();
    assert_eq!(refused.reason, "restart_required");
    assert_eq!(steers_of(&t, &id), 1, "the engine took the steer");
}

#[tokio::test]
async fn a_start_in_flight_does_not_cross_the_fence() {
    let (t, fail, _fail_type) = flaky_setup(manual()).await;
    t.fake.hold_starts(true);
    let id = start_user_thread(&t, "wf-flight", Some("go")).await;
    // While the engine starts, a write fails and fences the thread.
    eventually("a start in flight", || t.fake.starts_in_flight() == 1).await;
    fail.store(true, std::sync::atomic::Ordering::SeqCst);
    let _ = t
        .host
        .command(send_frame(&id, "wf-flight-1", InputMode::Followup))
        .await;
    fail.store(false, std::sync::atomic::Ordering::SeqCst);
    // The start finishes only after the fence tripped.
    t.fake.hold_starts(false);
    eventually("late start shut down", || shut_down(&t, &id)).await;
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert_eq!(turns_of(&t, &id), 0, "no run after the fence");
}

#[tokio::test]
async fn a_session_signin_on_an_idle_thread_closes_after_a_restart() {
    let keep = tempfile::tempdir().unwrap();
    let path = keep.path().to_path_buf();
    let id = first_generation(path.clone(), |t| {
        Box::pin(async move {
            let id = start_user_thread(&t, "wf-idle-signin", Some("go")).await;
            eventually("running", || running(&t, &id)).await;
            t.fake.emit(
                &id,
                goat2_host::engine::EngineEvent::AuthRequired {
                    turn_id: None,
                    key: None,
                    url: None,
                    message: "Sign in".into(),
                },
            );
            eventually("sign-in open", || {
                t.host.store().fold(&id).unwrap().open_requests.len() == 1
            })
            .await;
            t.fake.finish_turn(&id, "done");
            eventually("idle", || count(&t, &id, "run.finished") == 1).await;
            id
        })
    });
    // The next process: the thread is idle (nothing queued), its stale sign-in still closes.
    let t = open_at(&path, None, FakeEngine::new(manual()), 2).await;
    eventually("stale sign-in closed", || {
        t.host.store().fold(&id).unwrap().open_requests.is_empty()
    })
    .await;
}

#[tokio::test]
async fn a_failed_log_write_fences_the_thread() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().to_path_buf();
    let fake = FakeEngine::new(manual());
    let (inner, _) = LaneAStore::open(&path).unwrap();
    let fail = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let store = FlakyStore {
        inner,
        fail: fail.clone(),
        fail_type: Arc::new(std::sync::Mutex::new(None)),
        folds: Arc::new(std::sync::atomic::AtomicUsize::new(0)),
    };
    let stall = StallRecorder::open(&path).unwrap();
    let host = Host::open(
        opts(&path, 1),
        Arc::new(store),
        Arc::new(fake.clone()),
        stall,
    )
    .unwrap();
    host.set_mcp_url("http://127.0.0.1:1/mcp".into());
    host.start(&[]).await.unwrap();
    let t = T {
        host,
        fake,
        _dir: Some(dir),
    };
    let id = start_user_thread(&t, "fenced", Some("go")).await;
    eventually("running", || running(&t, &id)).await;
    // The engine asks for approval, but the request cannot be written: nobody could see it,
    // so the engine must not keep waiting. The thread stops its engine.
    fail.store(true, std::sync::atomic::Ordering::SeqCst);
    t.fake.emit(
        &id,
        goat2_host::engine::EngineEvent::RequestOpened {
            turn_id: t.fake.active_turn(&id).unwrap(),
            key: "key-unrecorded".into(),
            item_id: None,
            kind: RequestKind::Approval,
            summary: "Run the command?".into(),
            item: None,
        },
    );
    eventually("engine stopped", || shut_down(&t, &id)).await;
    // Writes work again, but the fenced thread starts no run until the host restarts.
    fail.store(false, std::sync::atomic::Ordering::SeqCst);
    let turns = || {
        t.fake
            .calls()
            .iter()
            .filter(|c| matches!(c, FakeCall::Turn { thread_id, .. } if thread_id == &id))
            .count()
    };
    let before = turns();
    let _ = t
        .host
        .command(ClientFrame::SendInput {
            machine: None,
            context_records: None,
            req_id: "r".into(),
            client_request_id: "after-fence".into(),
            thread_id: id.clone(),
            text: "more".into(),
            mode: InputMode::Followup,
            attachments: None,
            workspace_strategy: None,
            expected_pool_owner: None,
            model_override: None,
        })
        .await;
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert_eq!(turns(), before, "a fenced thread starts no run");
}

#[tokio::test]
async fn goal_append_failure_is_reported_to_the_engine() {
    let (t, _, fail_type) = flaky_setup(manual()).await;
    let id = start_user_thread(&t, "goal-failure", Some("hello")).await;
    eventually("running", || running(&t, &id)).await;
    let goal: goat2_contracts::ProviderGoal =
        serde_json::from_value(serde_json::json!({"objective":"Ship", "status":"active"})).unwrap();
    *fail_type.lock().unwrap() = Some("goal.updated");
    assert!(t.fake.emit(
        &id,
        goat2_host::engine::EngineEvent::GoalUpdated {
            goal: Some(goal.clone())
        }
    ));
    eventually("failed goal acknowledgment", || t.fake.calls().iter().any(|call| matches!(call, FakeCall::GoalRecorded { thread_id, goal: Some(seen), recorded: false } if thread_id == &id && seen == &goal))).await;
    assert!(
        !events(&t, &id)
            .iter()
            .any(|event| matches!(event, LogEvent::GoalUpdated(_)))
    );
}

type CardsWs =
    tokio_tungstenite::WebSocketStream<tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>>;

/// The host's cards feed on a local port (the real ws router over this Host).
async fn serve_cards(host: &Host) -> String {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let router = goat2_host::ws::router(Arc::new(host.clone()));
    tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
    format!("ws://{addr}/ws?token=ui-token")
}

/// The next text frame. The host's heartbeat ping is answered with the pong the app sends
/// (apps/web/src/host/store.ts) and skipped: a run past the 30 s ping interval would otherwise
/// read it among the frames it asserts on, and a client silent for three intervals is dropped.
async fn next_frame(ws: &mut CardsWs) -> serde_json::Value {
    use futures_util::{SinkExt, StreamExt};
    use tokio_tungstenite::tungstenite::Message;
    loop {
        let msg = tokio::time::timeout(Duration::from_secs(5), ws.next())
            .await
            .expect("frame in time")
            .expect("open")
            .expect("ok");
        if let Message::Text(text) = msg {
            let frame: serde_json::Value = serde_json::from_str(&text).unwrap();
            if frame["type"] == "ping" {
                let pong = serde_json::json!({"type": "pong", "at": frame["at"]}).to_string();
                let _ = ws.send(Message::text(pong)).await;
                continue;
            }
            return frame;
        }
    }
}

/// Subscribe to cards; returns the socket, the cards sent before `cards_caught_up` and its cursor.
async fn subscribe_cards(
    url: &str,
    frame: serde_json::Value,
) -> (CardsWs, Vec<serde_json::Value>, serde_json::Value) {
    use futures_util::SinkExt;
    let (mut ws, _) = tokio_tungstenite::connect_async(url).await.unwrap();
    ws.send(tokio_tungstenite::tungstenite::Message::text(
        frame.to_string(),
    ))
    .await
    .unwrap();
    let mut cards = Vec::new();
    loop {
        let f = next_frame(&mut ws).await;
        match f["type"].as_str() {
            Some("card_changed") => cards.push(f["card"].clone()),
            Some("cards_caught_up") => return (ws, cards, f["cursor"].clone()),
            _ => {}
        }
    }
}

/// C5-3: when a failed log write fences a thread, its card goes out again at the same cardSeq
/// with `fenced` {log_write_failed}: live to a subscriber holding it, in a fresh snapshot and in
/// a resumed one at that cardSeq. It is never stored, and a restart clears it.
#[tokio::test]
async fn a_fenced_thread_card_carries_the_fence_until_restart() {
    let keep = tempfile::tempdir().unwrap();
    let path = keep.path().to_path_buf();
    let first = path.clone();
    let id = std::thread::spawn(move || {
        let rt = tokio::runtime::Runtime::new().unwrap();
        rt.block_on(async move {
            let path = first;
            let fake = FakeEngine::new(manual());
            let (inner, _) = LaneAStore::open(&path).unwrap();
            let fail = Arc::new(std::sync::atomic::AtomicBool::new(false));
            let store = FlakyStore {
                inner,
                fail: fail.clone(),
                fail_type: Arc::new(std::sync::Mutex::new(None)),
                folds: Arc::new(std::sync::atomic::AtomicUsize::new(0)),
            };
            let stall = StallRecorder::open(&path).unwrap();
            let host = Host::open(
                opts(&path, 1),
                Arc::new(store),
                Arc::new(fake.clone()),
                stall,
            )
            .unwrap();
            host.set_mcp_url("http://127.0.0.1:1/mcp".into());
            host.start(&[]).await.unwrap();
            let t = T {
                host,
                fake,
                _dir: None,
            };
            let id = start_user_thread(&t, "fence-card", Some("go")).await;
            eventually("running", || running(&t, &id)).await;
            let url = serve_cards(&t.host).await;
            let (mut live, _, _) = subscribe_cards(
                &url,
                serde_json::json!({"type":"subscribe_cards","subId":"c"}),
            )
            .await;
            fail.store(true, std::sync::atomic::Ordering::SeqCst);
            t.fake.emit(
                &id,
                goat2_host::engine::EngineEvent::RequestOpened {
                    turn_id: t.fake.active_turn(&id).unwrap(),
                    key: "key-fence-card".into(),
                    item_id: None,
                    kind: RequestKind::Approval,
                    summary: "Run the command?".into(),
                    item: None,
                },
            );
            let stored = loop {
                let f = next_frame(&mut live).await;
                if f["type"] == "card_changed"
                    && f["card"]["id"] == id.to_string()
                    && f["card"].get("fenced").is_some()
                {
                    break f["card"].clone();
                }
            };
            let card_seq = t.host.store().card(&id).unwrap().card_seq;
            assert_eq!(
                stored["cardSeq"], card_seq,
                "same cardSeq: tripping writes nothing"
            );
            assert_eq!(stored["fenced"]["reason"], "log_write_failed", "{stored}");
            let at = stored["fenced"]["at"].as_str().unwrap();
            assert!(chrono::DateTime::parse_from_rfc3339(at).is_ok(), "{at}");

            // A fresh subscription's snapshot carries the fence.
            let (_fresh, cards, cursor) = subscribe_cards(
                &url,
                serde_json::json!({"type":"subscribe_cards","subId":"c2"}),
            )
            .await;
            let mine = cards.iter().find(|c| c["id"] == id.to_string()).unwrap();
            assert_eq!(mine["fenced"], stored["fenced"], "{mine}");
            // So does one resumed at that cardSeq (no delta for the thread otherwise).
            let (_resumed, cards, _) = subscribe_cards(
                &url,
                serde_json::json!({"type":"subscribe_cards","subId":"c3",
                    "after":{"epoch":cursor["epoch"],"cardSeq":card_seq}}),
            )
            .await;
            let mine = cards.iter().find(|c| c["id"] == id.to_string());
            assert_eq!(
                mine.map(|c| &c["fenced"]),
                Some(&stored["fenced"]),
                "{cards:?}"
            );

            // Never stored: not in the store's card, not in card.json.
            assert!(t.host.store().card(&id).unwrap().fenced.is_none());
            let file = std::fs::read_to_string(
                path.join("threads").join(id.to_string()).join("card.json"),
            )
            .unwrap();
            assert!(!file.contains("fenced"), "{file}");
            id
        })
    })
    .join()
    .unwrap();

    // A restart on the same data dir clears the fence (it lives in memory).
    let t = open_at(&path, None, FakeEngine::new(manual()), 2).await;
    let url = serve_cards(&t.host).await;
    let (_ws, cards, _) = subscribe_cards(
        &url,
        serde_json::json!({"type":"subscribe_cards","subId":"c"}),
    )
    .await;
    let mine = cards.iter().find(|c| c["id"] == id.to_string()).unwrap();
    assert!(mine.get("fenced").is_none(), "{mine}");
    drop(keep);
}

/// C5-3 beyond the cards feed: a fenced child reads as fenced to its parent (thread_list and
/// thread_read carry `fenced`) and leaves the fleet's work counters, though its stored card still
/// says running.
#[tokio::test]
async fn a_fenced_child_reads_as_fenced_to_its_parent_and_stops_counting_as_running() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().to_path_buf();
    let fake = FakeEngine::new(manual());
    let (inner, _) = LaneAStore::open(&path).unwrap();
    let fail_type = Arc::new(std::sync::Mutex::new(None));
    let store = FlakyStore {
        inner,
        fail: Arc::new(std::sync::atomic::AtomicBool::new(false)),
        fail_type: fail_type.clone(),
        folds: Arc::new(std::sync::atomic::AtomicUsize::new(0)),
    };
    let stall = StallRecorder::open(&path).unwrap();
    let host = Host::open(
        opts(&path, 4),
        Arc::new(store),
        Arc::new(fake.clone()),
        stall,
    )
    .unwrap();
    host.set_mcp_url("http://127.0.0.1:1/mcp".into());
    host.start(&[]).await.unwrap();
    let t = T {
        host,
        fake,
        _dir: Some(dir),
    };
    let parent = start_user_thread(&t, "fence-parent", Some("go")).await;
    eventually("parent running", || running(&t, &parent)).await;
    let me = caller(&t, &parent).await;
    let child = child_id(
        &t.host
            .mcp()
            .thread_start(
                &me,
                ThreadStartMcpInput {
                    capabilities: None,
                    interaction_mode: None,
                    task: "child work".into(),
                    ..thread_start_input("")
                },
            )
            .await,
    );
    eventually("child running", || running(&t, &child)).await;
    let counted = |n: u32| t.host.fleet_work().is_some_and(|w| w.running == n);
    eventually("both counted as running", || counted(2)).await;

    // Only the child's request.opened fails to write: the child fences, the parent does not.
    *fail_type.lock().unwrap() = Some("request.opened");
    t.fake.emit(
        &child,
        goat2_host::engine::EngineEvent::RequestOpened {
            turn_id: t.fake.active_turn(&child).unwrap(),
            key: "key-fence-child".into(),
            item_id: None,
            kind: RequestKind::Approval,
            summary: "Run the command?".into(),
            item: None,
        },
    );
    eventually("engine stopped", || shut_down(&t, &child)).await;
    *fail_type.lock().unwrap() = None;
    eventually("the fenced child stops counting", || counted(1)).await;
    assert_eq!(
        t.host.store().card(&child).unwrap().status,
        goat2_contracts::ThreadStatus::Running,
        "the stored card keeps its last written status"
    );

    let SurfaceResult::Ok { value: list, .. } = t
        .host
        .mcp()
        .thread_list(&me, goat2_host::api::ThreadListArgs::default())
        .await
    else {
        panic!("thread_list failed");
    };
    let row = list["children"]
        .as_array()
        .unwrap()
        .iter()
        .find(|c| c["threadId"] == child.to_string())
        .unwrap()
        .clone();
    assert_eq!(row["fenced"]["reason"], "log_write_failed", "{row}");
    let SurfaceResult::Ok { value: read, .. } = t
        .host
        .mcp()
        .thread_read(
            &me,
            goat2_host::api::ThreadReadArgs {
                thread_id: child.clone(),
                host: None,
                before: None,
                limit: None,
                view: None,
                tail: None,
                after_position: None,
                run_limit: None,
                max_chars_per_item: None,
            },
        )
        .await
    else {
        panic!("thread_read failed");
    };
    assert_eq!(read["card"]["fenced"], row["fenced"], "{read}");
    // The parent is not fenced: its own row in a list has no fence and it still runs.
    assert!(running(&t, &parent));
    assert!(t.host.store().card(&parent).unwrap().fenced.is_none());
}

#[tokio::test]
async fn a_session_signin_left_by_a_restart_is_closed() {
    let keep = tempfile::tempdir().unwrap();
    let path = keep.path().to_path_buf();
    let id = first_generation(path.clone(), |t| {
        Box::pin(async move {
            let id = start_user_thread(&t, "stale-signin", Some("go")).await;
            eventually("running", || running(&t, &id)).await;
            t.fake.emit(
                &id,
                goat2_host::engine::EngineEvent::AuthRequired {
                    key: Some("KEY-STALE-9101".into()),
                    turn_id: None,
                    url: None,
                    message: "signin".into(),
                },
            );
            eventually("session signin", || signins(&t, &id).len() == 1).await;
            id
        })
    });
    let t = open_at(&path, None, FakeEngine::new(manual()), 2).await;
    // Any message wakes the thread's actor; its start closes the stale sign-in.
    let _ = t
        .host
        .command(ClientFrame::SendInput {
            machine: None,
            context_records: None,
            req_id: "r".into(),
            client_request_id: "wake".into(),
            thread_id: id.clone(),
            text: "hello again".into(),
            mode: InputMode::Followup,
            attachments: None,
            workspace_strategy: None,
            expected_pool_owner: None,
            model_override: None,
        })
        .await;
    eventually("stale sign-in closed", || {
        !t.host
            .store()
            .fold(&id)
            .unwrap()
            .open_requests
            .iter()
            .any(|r| r.kind == RequestKind::Signin)
    })
    .await;
    drop(keep);
}

#[tokio::test]
async fn a_fenced_thread_drops_its_unfinished_streams() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().to_path_buf();
    let fake = FakeEngine::new(manual());
    let (inner, _) = LaneAStore::open(&path).unwrap();
    let fail = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let store = FlakyStore {
        inner,
        fail: fail.clone(),
        fail_type: Arc::new(std::sync::Mutex::new(None)),
        folds: Arc::new(std::sync::atomic::AtomicUsize::new(0)),
    };
    let stall = StallRecorder::open(&path).unwrap();
    let host = Host::open(
        opts(&path, 1),
        Arc::new(store),
        Arc::new(fake.clone()),
        stall,
    )
    .unwrap();
    host.set_mcp_url("http://127.0.0.1:1/mcp".into());
    host.start(&[]).await.unwrap();
    let t = T {
        host,
        fake,
        _dir: Some(dir),
    };
    let id = start_user_thread(&t, "fenced-stream", Some("go")).await;
    eventually("running", || running(&t, &id)).await;
    let turn = t.fake.active_turn(&id).unwrap();
    t.fake.emit(
        &id,
        goat2_host::engine::EngineEvent::ContentDelta {
            turn_id: turn.clone(),
            item_id: "think-1".into(),
            stream_kind: goat2_contracts::ContentStreamKind::ReasoningText,
            text: "half a thought".into(),
        },
    );
    eventually("streaming", || !t.host.watch_thread(&id).1.is_empty()).await;
    fail.store(true, std::sync::atomic::Ordering::SeqCst);
    t.fake.emit(
        &id,
        goat2_host::engine::EngineEvent::RequestOpened {
            turn_id: turn,
            key: "key-unrecorded".into(),
            item_id: None,
            kind: RequestKind::Approval,
            summary: "Run the command?".into(),
            item: None,
        },
    );
    eventually("engine stopped", || shut_down(&t, &id)).await;
    eventually("no unfinished stream for a later subscriber", || {
        t.host.watch_thread(&id).1.is_empty()
    })
    .await;
}

#[tokio::test]
async fn an_engine_sign_in_request_rechecks_its_provider_at_once() {
    let t = setup(manual()).await;
    t.fake.set_probe(Ok(ready_probe("0.167.0")));
    eventually_provider(&t, |e| e.probe.version.as_deref() == Some("0.167.0")).await;
    let id = start_user_thread(&t, "rejected", Some("hi")).await;
    eventually("running", || running(&t, &id)).await;
    // The engine finds the saved credentials rejected; the next probe would say so.
    t.fake.set_probe(Ok(ready_probe("0.168.0")));
    let rejected = |t: &T| goat2_host::engine::EngineEvent::AuthRequired {
        turn_id: t.fake.active_turn(&id),
        key: None,
        url: None,
        message: "Codex rejected this provider's credentials.".into(),
    };
    t.fake.emit(&id, rejected(&t));
    // Shown without a manual refresh.
    eventually_provider(&t, |e| e.probe.version.as_deref() == Some("0.168.0")).await;
    // A repeat right after probes no more (an engine may repeat AuthRequired).
    let probes = t.fake.probes();
    t.fake.emit(&id, rejected(&t));
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert_eq!(t.fake.probes(), probes);
}

fn open_requests(t: &T, id: &ThreadId) -> Vec<goat2_contracts::RequestOpened> {
    t.host.store().fold(id).unwrap().open_requests
}

fn session_request(key: &str, summary: &str) -> goat2_host::engine::EngineEvent {
    goat2_host::engine::EngineEvent::SessionRequestOpened {
        key: key.into(),
        item_id: None,
        kind: RequestKind::Approval,
        summary: summary.into(),
        item: None,
    }
}

fn continuation_starts(t: &T) -> Vec<(String, Vec<String>)> {
    t.fake
        .calls()
        .into_iter()
        .filter_map(|c| match c {
            FakeCall::Continuation { key, input_ids, .. } => Some((key, input_ids)),
            _ => None,
        })
        .collect()
}

/// An idle thread whose engine session is still alive.
async fn idle_with_session(t: &T, key: &str) -> ThreadId {
    let id = start_user_thread(t, key, Some("hi")).await;
    eventually("running", || running(t, &id)).await;
    assert!(t.fake.finish_turn(&id, "done"));
    eventually("idle", || {
        !running(t, &id) && t.host.store().fold(&id).unwrap().active_run_id.is_none()
    })
    .await;
    id
}

#[tokio::test]
async fn registered_values_are_removed_from_runless_approval_text() {
    let t = setup(manual()).await;
    let id = idle_with_session(&t, "redact-runless").await;
    let guard = t
        .host
        .register_approval_value("RUNLESS_SECRET_CANARY")
        .unwrap();
    let (mut live, _) = t.host.watch_thread(&id);
    t.fake.emit(
        &id,
        session_request("runless-key", "Run RUNLESS_SECRET_CANARY"),
    );
    tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            let event = live.recv().await.unwrap();
            assert!(!format!("{event:?}").contains("RUNLESS_SECRET_CANARY"));
            if let goat2_host::api::ThreadLive::Line(line) = event
                && matches!(line.event, LogEvent::RequestOpened(_))
            {
                break;
            }
        }
    })
    .await
    .unwrap();
    let log = serde_json::to_string(&events(&t, &id)).unwrap();
    assert!(log.contains("[REDACTED]"));
    assert!(!log.contains("RUNLESS_SECRET_CANARY"));
    drop(guard);
}

#[tokio::test]
async fn approval_is_not_blocked_when_a_registered_value_overlaps_the_marker() {
    let t = setup(manual()).await;
    let id = idle_with_session(&t, "approval-short-value").await;
    let _guard = t.host.register_approval_value("E").unwrap();
    t.fake
        .emit(&id, session_request("short-value", "Execute E"));
    eventually("approval remains available", || {
        open_requests(&t, &id).len() == 1
    })
    .await;
    let requests = open_requests(&t, &id);
    assert!(!requests[0].summary.contains('E'));
    let _bracket = t.host.register_approval_value("[").unwrap();
    let _square = t.host.register_approval_value("■").unwrap();
    let _circle = t.host.register_approval_value("●").unwrap();
    t.fake.emit(&id, session_request("all-markers", "■"));
    eventually("approval remains available with no safe marker", || {
        open_requests(&t, &id).len() == 2
    })
    .await;
}

#[tokio::test]
async fn a_runless_engine_request_is_answered_through_the_session_and_ends_with_it() {
    let t = setup(manual()).await;
    let id = idle_with_session(&t, "sr").await;
    t.fake
        .emit(&id, session_request("k1", "Allow the background edit?"));
    eventually("filed with no run", || open_requests(&t, &id).len() == 1).await;
    let open = open_requests(&t, &id).remove(0);
    assert_eq!(open.run_id, None);
    assert_eq!(open.kind, RequestKind::Approval);
    assert!(t.host.store().card(&id).unwrap().open_asks >= 1);
    // One request per key.
    t.fake.emit(&id, session_request("k1", "again"));
    tokio::time::sleep(Duration::from_millis(100)).await;
    assert_eq!(open_requests(&t, &id).len(), 1);
    // The person's answer reaches the engine through the session.
    t.host
        .command(ClientFrame::ResolveRequest {
            machine: None,
            req_id: "r".into(),
            client_request_id: "sr-answer".into(),
            thread_id: id.clone(),
            request_id: open.request_id.clone(),
            outcome: RequestOutcome::Accept,
            text: None,
            answers: None,
            option_id: None,
        })
        .await
        .unwrap();
    assert!(t.fake.calls().iter().any(|c| matches!(
        c,
        FakeCall::Answer { key, outcome: RequestOutcome::Accept, .. } if key == "k1"
    )));
    assert!(open_requests(&t, &id).is_empty());
    // A settled key opens nothing again in this session.
    t.fake.emit(&id, session_request("k1", "late repeat"));
    // The engine closes one itself.
    t.fake.emit(&id, session_request("k2", "Second"));
    eventually("k2 open", || open_requests(&t, &id).len() == 1).await;
    t.fake.emit(
        &id,
        goat2_host::engine::EngineEvent::RequestClosed { key: "k2".into() },
    );
    eventually("k2 closed by the engine", || {
        open_requests(&t, &id).is_empty()
    })
    .await;
    // The session ends: its runless requests close.
    t.fake.emit(&id, session_request("k3", "Third"));
    eventually("k3 open", || open_requests(&t, &id).len() == 1).await;
    t.fake.emit(
        &id,
        goat2_host::engine::EngineEvent::Exited {
            reason: "gone".into(),
        },
    );
    eventually("k3 closed with the session", || {
        open_requests(&t, &id).is_empty()
    })
    .await;
}

#[tokio::test]
async fn an_engine_continuation_runs_through_the_queue_and_a_later_offer_replaces_it() {
    let t = setup(manual()).await;
    let id = start_user_thread(&t, "cont", Some("hi")).await;
    eventually("running", || running(&t, &id)).await;
    let offer = |key: &str, text: &str| goat2_host::engine::EngineEvent::ContinuationRequested {
        key: key.into(),
        text: text.into(),
    };
    t.fake.emit(&id, offer("c1", "background work 1 finished"));
    eventually("c1 queued", || {
        t.host.store().fold(&id).unwrap().queued_inputs.len() == 1
    })
    .await;
    t.fake.emit(&id, offer("c2", "background work 2 finished"));
    eventually("c2 replaced c1", || {
        let q = t.host.store().fold(&id).unwrap().queued_inputs;
        q.len() == 1 && q[0].text == "background work 2 finished"
    })
    .await;
    let queued = t.host.store().fold(&id).unwrap().queued_inputs.remove(0);
    assert_eq!(queued.source, InputSource::System);
    assert!(events(&t, &id).iter().any(|e| matches!(
        e,
        LogEvent::InputAccepted(a) if a.input_id == queued.input_id
            && a.client_request_id == "continuation:c2"
    )));
    // The turn ends: the held turn resumes through start_continuation, never as a prompt.
    assert!(t.fake.finish_turn(&id, "done"));
    eventually("continuation started", || {
        !continuation_starts(&t).is_empty()
    })
    .await;
    assert_eq!(
        continuation_starts(&t),
        vec![("c2".to_owned(), vec![queued.input_id.to_string()])]
    );
    assert!(!t.fake.calls().iter().any(|c| matches!(
        c,
        FakeCall::Turn { input_ids, .. } if input_ids.contains(&queued.input_id.to_string())
    )));
    // A withdrawn offer never runs.
    eventually("continuation running", || running(&t, &id)).await;
    t.fake.emit(&id, offer("c3", "background work 3 finished"));
    eventually("c3 queued", || {
        t.host.store().fold(&id).unwrap().queued_inputs.len() == 1
    })
    .await;
    t.fake.emit(
        &id,
        goat2_host::engine::EngineEvent::ContinuationWithdrawn { key: "c3".into() },
    );
    eventually("c3 withdrawn", || {
        t.host.store().fold(&id).unwrap().queued_inputs.is_empty()
    })
    .await;
    assert!(t.fake.finish_turn(&id, "done"));
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert_eq!(continuation_starts(&t).len(), 1);
}

#[tokio::test]
async fn a_declined_continuation_is_dropped_and_never_sent_as_a_prompt() {
    let t = setup(manual()).await;
    let id = idle_with_session(&t, "decl").await;
    t.fake.decline_continuations(true);
    t.fake.emit(
        &id,
        goat2_host::engine::EngineEvent::ContinuationRequested {
            key: "gone".into(),
            text: "background work finished".into(),
        },
    );
    eventually("offered to the engine", || {
        !continuation_starts(&t).is_empty()
    })
    .await;
    eventually("dropped from the queue", || {
        let f = t.host.store().fold(&id).unwrap();
        f.queued_inputs.is_empty() && f.active_run_id.is_none()
    })
    .await;
    let turns = |t: &T| {
        t.fake
            .calls()
            .into_iter()
            .filter(|c| matches!(c, FakeCall::Turn { .. }))
            .count()
    };
    assert_eq!(turns(&t), 1, "only the first user turn");
    // Nothing is held: the next message runs.
    send(&t, &id, "decl-next", "next", InputMode::Followup).await;
    eventually("next turn", || turns(&t) == 2).await;
}

#[tokio::test]
async fn a_continuation_and_a_runless_request_do_not_outlive_their_session() {
    let keep = tempfile::tempdir().unwrap();
    let path = keep.path().to_path_buf();
    let id = first_generation(path.clone(), |t| {
        Box::pin(async move {
            let id = start_user_thread(&t, "stale", Some("hi")).await;
            eventually("running", || running(&t, &id)).await;
            t.fake.emit(&id, session_request("k1", "Allow?"));
            t.fake.emit(
                &id,
                goat2_host::engine::EngineEvent::ContinuationRequested {
                    key: "c1".into(),
                    text: "background work finished".into(),
                },
            );
            eventually("both recorded", || {
                let f = t.host.store().fold(&id).unwrap();
                f.queued_inputs.len() == 1 && f.open_requests.iter().any(|r| r.run_id.is_none())
            })
            .await;
            id
        })
    });
    // The host restarts: the session that held both is gone.
    let t = open_at(&path, None, FakeEngine::new(manual()), 2).await;
    eventually("runless request closed and continuation dropped", || {
        let f = t.host.store().fold(&id).unwrap();
        f.queued_inputs.is_empty() && !f.open_requests.iter().any(|r| r.run_id.is_none())
    })
    .await;
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert!(continuation_starts(&t).is_empty());
    assert!(
        !t.fake
            .calls()
            .iter()
            .any(|c| matches!(c, FakeCall::Turn { .. })),
        "the continuation is never sent as a prompt"
    );
}

#[tokio::test]
async fn a_runless_request_carries_its_card_inline_and_an_oversized_card_never_fences() {
    let t = setup(manual()).await;
    let id = idle_with_session(&t, "card").await;
    let card = |key: &str, text: &str| goat2_host::engine::EngineEvent::SessionRequestOpened {
        key: key.into(),
        item_id: None,
        kind: RequestKind::Question,
        summary: "Pick one".into(),
        item: Some(Box::new(late_text(&id, &format!("card-{key}"), text))),
    };
    t.fake.emit(&id, card("k1", "Which branch? main or dev"));
    eventually("filed", || open_requests(&t, &id).len() == 1).await;
    let open = open_requests(&t, &id).remove(0);
    let item = open.item.expect("the waiting card is inline");
    assert_eq!(item.thread_id, id);
    assert_eq!(item.run_id, None);
    assert!(matches!(
        &item.body,
        goat2_contracts::TurnItemBody::AssistantMessage { text, .. } if text.contains("main or dev")
    ));
    // A card past the line limit is left out; the request is still filed, the thread unfenced.
    let huge = "x".repeat(goat2_contracts::limits::BLOB_THRESHOLD_BYTES + 1024);
    t.fake.emit(&id, card("k2", &huge));
    eventually("second filed", || open_requests(&t, &id).len() == 2).await;
    let second = open_requests(&t, &id)
        .into_iter()
        .find(|r| r.request_id != open.request_id)
        .unwrap();
    assert!(second.item.is_none());
    assert_eq!(second.summary, "Pick one");
    send(&t, &id, "card-next", "still writable", InputMode::Followup).await;
    eventually("next turn runs", || running(&t, &id)).await;
}

#[tokio::test]
async fn an_open_runless_request_keeps_its_session_from_the_idle_stop() {
    let t = setup_with(manual(), |o| o.idle_stop = Duration::from_millis(150)).await;
    let id = start_user_thread(&t, "keep", Some("hi")).await;
    eventually("running", || running(&t, &id)).await;
    t.fake
        .emit(&id, session_request("k1", "Allow the background edit?"));
    eventually("filed", || open_requests(&t, &id).len() == 1).await;
    assert!(t.fake.finish_turn(&id, "done"));
    // Several idle periods pass: the session stays, so the request stays answerable.
    tokio::time::sleep(Duration::from_millis(700)).await;
    assert!(
        !shut_down(&t, &id),
        "the idle stop ended a session with an open request"
    );
    assert_eq!(open_requests(&t, &id).len(), 1);
    let open = open_requests(&t, &id).remove(0);
    t.host
        .command(ClientFrame::ResolveRequest {
            machine: None,
            req_id: "r".into(),
            client_request_id: "keep-answer".into(),
            thread_id: id.clone(),
            request_id: open.request_id,
            outcome: RequestOutcome::Accept,
            text: None,
            answers: None,
            option_id: None,
        })
        .await
        .unwrap();
    // Answered: the idle stop applies again.
    eventually("idle stop after the answer", || shut_down(&t, &id)).await;
}

#[tokio::test]
async fn a_continuation_with_no_answer_is_dropped_never_offered_for_resend() {
    let t = setup(manual()).await;
    let id = idle_with_session(&t, "unk").await;
    t.fake.unknown_continuations(true);
    t.fake.emit(
        &id,
        goat2_host::engine::EngineEvent::ContinuationRequested {
            key: "c1".into(),
            text: "background work finished".into(),
        },
    );
    eventually("offered to the engine", || {
        !continuation_starts(&t).is_empty()
    })
    .await;
    eventually("nothing held or queued", || {
        let f = t.host.store().fold(&id).unwrap();
        f.queued_inputs.is_empty()
            && f.held_inputs.is_empty()
            && !f
                .open_requests
                .iter()
                .any(|r| r.kind == RequestKind::Resend)
            && f.active_run_id.is_none()
    })
    .await;
    assert!(events(&t, &id).iter().any(|e| matches!(
        e,
        LogEvent::RequestResolved(r) if r.outcome == RequestOutcome::Dropped
    )));
}

#[tokio::test]
async fn a_continuation_cut_off_by_a_crash_is_never_resent() {
    let keep = tempfile::tempdir().unwrap();
    let path = keep.path().to_path_buf();
    let id = first_generation(path.clone(), |t| {
        Box::pin(async move {
            let id = idle_with_session(&t, "crash").await;
            // The engine never answers before the host dies: run.started is on disk.
            t.fake.set_continuation_delay(Duration::from_secs(30));
            t.fake.emit(
                &id,
                goat2_host::engine::EngineEvent::ContinuationRequested {
                    key: "c1".into(),
                    text: "background work finished".into(),
                },
            );
            eventually("continuation run started", || {
                t.host.store().fold(&id).unwrap().active_run_id.is_some()
            })
            .await;
            id
        })
    });
    let t = open_at(&path, None, FakeEngine::new(manual()), 2).await;
    eventually("the cut-off continuation is dropped", || {
        let f = t.host.store().fold(&id).unwrap();
        f.held_inputs.is_empty()
            && f.queued_inputs.is_empty()
            && !f
                .open_requests
                .iter()
                .any(|r| r.kind == RequestKind::Resend)
    })
    .await;
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert!(
        !t.fake
            .calls()
            .iter()
            .any(|c| matches!(c, FakeCall::Turn { .. })),
        "never sent as a prompt"
    );
}

#[tokio::test]
async fn an_in_turn_request_for_a_turn_that_is_not_running_is_declined() {
    let t = setup(manual()).await;
    let id = start_user_thread(&t, "late-req", Some("hi")).await;
    eventually("running", || running(&t, &id)).await;
    let request = |turn: &str, key: &str| goat2_host::engine::EngineEvent::RequestOpened {
        turn_id: turn.into(),
        key: key.into(),
        item_id: None,
        kind: RequestKind::Approval,
        summary: "Allow?".into(),
        item: None,
    };
    let declined = |t: &T, key: &str| {
        t.fake.calls().iter().any(|c| {
            matches!(
                c,
                FakeCall::Answer { key: k, outcome: RequestOutcome::Decline, .. } if k == key
            )
        })
    };
    t.fake.emit(&id, request("turn-from-before", "k-stale"));
    eventually("stale turn declined", || declined(&t, "k-stale")).await;
    assert!(open_requests(&t, &id).is_empty());
    // The running turn's own request is filed as before.
    t.fake
        .emit(&id, request(&t.fake.active_turn(&id).unwrap(), "k-now"));
    eventually("filed on the run", || open_requests(&t, &id).len() == 1).await;
    // With no turn running, a request is declined, not dropped.
    assert!(t.fake.finish_turn(&id, "done"));
    eventually("idle", || {
        t.host.store().fold(&id).unwrap().active_run_id.is_none()
    })
    .await;
    t.fake.emit(&id, request("turn-gone", "k-idle"));
    eventually("idle request declined", || declined(&t, "k-idle")).await;
}

fn auth_respond_frame(key: &str, flow: &str, secret: &str) -> ClientFrame {
    ClientFrame::ProviderAuthRespond {
        machine: None,
        req_id: "r".into(),
        client_request_id: key.into(),
        instance_id: "codex".into(),
        flow_id: flow.into(),
        interaction_id: "creds-1".into(),
        response: goat2_contracts::ProviderAuthResponse::Credentials {
            values: [("apiKey".to_owned(), secret.to_owned())].into(),
        },
    }
}

fn files_under(dir: &std::path::Path, out: &mut Vec<std::path::PathBuf>) {
    for entry in std::fs::read_dir(dir).unwrap().flatten() {
        let path = entry.path();
        if path.is_dir() {
            files_under(&path, out);
        } else {
            out.push(path);
        }
    }
}

#[tokio::test]
async fn an_api_key_reaches_the_driver_and_is_never_kept() {
    let t = setup(manual()).await;
    let method: goat2_contracts::ProviderAuthMethod = serde_json::from_value(serde_json::json!({
        "id": "apiKey", "name": "Use an API key", "description": null, "type": "agent"
    }))
    .unwrap();
    t.fake.set_provider_setup(
        Some((vec![method], auth_state("codex", "waiting", None))),
        None,
    );
    t.fake.set_probe(Ok(ready_probe("0.167.0")));
    t.host.command(refresh("key-0", None)).await.unwrap();
    eventually_provider(&t, |e| e.auth_flow.is_some()).await;
    t.host.command(auth_start("key-1")).await.unwrap();
    let secret = "sk-SECRET-never-kept-7f3a";
    let answered = t
        .host
        .command(auth_respond_frame("key-2", "flow-1", secret))
        .await
        .unwrap();
    let state = answered.auth_state.unwrap();
    assert_eq!(state.phase, goat2_contracts::ProviderAuthPhase::Verifying);
    assert_eq!(
        t.fake.auth_responses(),
        vec![(
            "flow-1".to_owned(),
            "creds-1".to_owned(),
            vec!["apiKey".to_owned()]
        )]
    );
    eventually_provider(&t, |e| {
        e.auth_flow
            .as_ref()
            .is_some_and(|a| a.phase == goat2_contracts::ProviderAuthPhase::Verifying)
    })
    .await;
    // A retry is answered from the dedupe without asking the driver again; the same request id
    // with another answer is refused (the dedupe compares digests, it keeps no value).
    let again = t
        .host
        .command(auth_respond_frame("key-2", "flow-1", secret))
        .await
        .unwrap();
    assert_eq!(again.deduped, Some(true));
    assert_eq!(t.fake.auth_responses().len(), 1);
    let conflict = t
        .host
        .command(auth_respond_frame("key-2", "flow-1", "sk-another"))
        .await
        .unwrap_err();
    assert_eq!(conflict.reason, "idempotency_conflict");
    // An answer for another flow is refused before it reaches the driver.
    let stale = t
        .host
        .command(auth_respond_frame("key-3", "flow-0", "sk-for-an-old-flow"))
        .await
        .unwrap_err();
    assert_eq!(stale.reason, "provider_not_found");
    assert_eq!(t.fake.auth_responses().len(), 1);
    // The flow finished meanwhile: a late answer for it is refused and the result stays.
    t.fake
        .auth_updates()
        .unwrap()
        .send(auth_state("codex", "succeeded", None))
        .unwrap();
    eventually_provider(&t, |e| {
        e.auth_flow
            .as_ref()
            .is_some_and(|a| a.phase == goat2_contracts::ProviderAuthPhase::Succeeded)
    })
    .await;
    let late = t
        .host
        .command(auth_respond_frame("key-4", "flow-1", secret))
        .await
        .unwrap_err();
    assert_eq!(late.reason, "provider_not_found");
    assert_eq!(t.fake.auth_responses().len(), 1);
    let codex = eventually_provider(&t, |_| true).await;
    assert_eq!(
        codex.auth_flow.unwrap().phase,
        goat2_contracts::ProviderAuthPhase::Succeeded
    );
    // Nothing the host wrote holds the key.
    let mut files = Vec::new();
    files_under(t._dir.as_ref().unwrap().path(), &mut files);
    assert!(!files.is_empty());
    for file in files {
        let bytes = std::fs::read(&file).unwrap_or_default();
        assert!(
            !String::from_utf8_lossy(&bytes).contains(secret),
            "the key reached {}",
            file.display()
        );
    }
}

#[tokio::test]
async fn non_antigravity_sign_in_does_not_interrupt_active_turns() {
    let t = setup(manual()).await;
    let method: goat2_contracts::ProviderAuthMethod = serde_json::from_value(serde_json::json!({
        "id": "chatgpt", "name": "Sign in with ChatGPT", "description": null, "type": "agent"
    }))
    .unwrap();
    t.fake.set_provider_setup(
        Some((vec![method], auth_state("codex", "waiting", None))),
        None,
    );
    t.fake.set_probe(Ok(ready_probe("0.167.0")));
    t.host
        .command(refresh("codex-no-int-0", None))
        .await
        .unwrap();
    eventually_provider(&t, |e| e.auth_flow.is_some()).await;

    let id = start_user_thread(&t, "codex-active-thread", Some("keep running")).await;
    eventually("codex turn active", || t.fake.active_turn(&id).is_some()).await;
    assert_eq!(starts_of(&t, &id).len(), 1);

    t.host
        .command(auth_start("codex-no-int-auth"))
        .await
        .unwrap();
    let tx = t.fake.auth_updates().unwrap();
    tx.send(auth_state("codex", "succeeded", None)).unwrap();
    // Duplicate terminal event for the same flow must be ignored cleanly.
    tx.send(auth_state("codex", "succeeded", None)).unwrap();
    eventually_provider(&t, |e| {
        e.auth_flow
            .as_ref()
            .is_some_and(|a| a.phase == goat2_contracts::ProviderAuthPhase::Succeeded)
    })
    .await;

    // Non-Antigravity active turn is NOT interrupted or shut down by sign-in completion.
    assert_eq!(shutdowns_of(&t, &id), 0);
    assert!(t.fake.active_turn(&id).is_some());
    assert!(t.fake.finish_turn(&id, "completed uninterrupted"));
    eventually("codex turn idle", || {
        t.host.store().fold(&id).unwrap().active_run_id.is_none()
    })
    .await;
}

#[tokio::test]
async fn antigravity_auth_switch_barrier_holds_admission_and_recycles_active_on_external_switch() {
    use goat2_host_engines::ProvidersHost;
    let dir = tempfile::tempdir().unwrap();
    let codex_fake = FakeEngine::new(manual());
    let agy_fake = FakeEngine::new(manual());
    let mut factories: std::collections::BTreeMap<
        String,
        Arc<dyn goat2_host::engine::EngineFactory>,
    > = std::collections::BTreeMap::new();
    factories.insert("codex".into(), Arc::new(codex_fake));
    factories.insert("antigravity".into(), Arc::new(agy_fake.clone()));
    let (store, report) = LaneAStore::open(dir.path()).unwrap();
    let settled: Vec<ThreadId> = report
        .settled
        .iter()
        .map(|s| ThreadId::new(s.thread_id.clone()))
        .collect();
    let store = Arc::new(store);
    let stall = StallRecorder::open(dir.path()).unwrap();
    let host = Host::open_with_factories(opts(dir.path(), 1), store, factories, stall).unwrap();
    host.set_mcp_url("http://127.0.0.1:1/mcp".into());
    host.start(&settled).await.unwrap();

    let method: goat2_contracts::ProviderAuthMethod = serde_json::from_value(serde_json::json!({
        "id": "oauth-personal", "name": "Log in with Google", "description": null, "type": "agent"
    }))
    .unwrap();
    agy_fake.set_provider_setup(
        Some((vec![method], auth_state("antigravity", "waiting", None))),
        None,
    );
    let mut probe_a = ready_probe("1.5.28");
    probe_a.auth.email = Some("old@example.com".into());
    agy_fake.set_probe(Ok(probe_a));
    host.command(refresh("agy-barrier-0", Some("antigravity")))
        .await
        .unwrap();

    // Start an Antigravity thread and finish turn 1 so a warm session stays live on account A.
    let id = host
        .command(ClientFrame::StartThread {
            additional_workspace_roots: None,
            context_records: None,
            interaction_mode: None,
            attachments: None,
            machine: None,
            req_id: "r-agy-1".into(),
            client_request_id: "agy-barrier-thread".into(),
            kind: ThreadKind::User,
            title: Some("agy".into()),
            bot_id: None,
            parent: None,
            side_chat_of: None,
            model_selection: Some(goat2_contracts::ModelSelection {
                instance_id: "antigravity".into(),
                model: "m1".into(),
                options: None,
            }),
            runtime_mode: None,
            cwd: Some("/tmp".into()),
            text: Some("first turn".into()),
            mode: None,
            workspace_strategy: None,
            project_id: None,
        })
        .await
        .unwrap()
        .thread_id
        .unwrap();
    eventually("turn 1 active", || agy_fake.active_turn(&id).is_some()).await;
    assert!(agy_fake.finish_turn(&id, "done 1"));
    eventually("turn 1 idle", || {
        host.store().fold(&id).unwrap().active_run_id.is_none()
    })
    .await;

    // Begin OAuth sign-in and submit code (`auth_respond` -> `Verifying`).
    host.command(ClientFrame::ProviderAuthStart {
        machine: None,
        req_id: "r-auth-start".into(),
        client_request_id: "agy-auth-start".into(),
        instance_id: "antigravity".into(),
        method_id: Some("oauth-personal".into()),
    })
    .await
    .unwrap();
    host.command(ClientFrame::ProviderAuthRespond {
        machine: None,
        req_id: "r-auth-resp".into(),
        client_request_id: "agy-auth-resp".into(),
        instance_id: "antigravity".into(),
        flow_id: "flow-1".into(),
        interaction_id: "int-1".into(),
        response: goat2_contracts::ProviderAuthResponse::Credentials {
            values: [("code".to_owned(), "oauth-code-123".to_owned())].into(),
        },
    })
    .await
    .unwrap();
    let agy_shutdowns = || {
        agy_fake
            .calls()
            .iter()
            .filter(|c| matches!(c, FakeCall::Shutdown { thread_id } if thread_id == &id))
            .count()
    };
    // Old warm session was stopped BEFORE code exchange, and admission barrier is now active.
    assert_eq!(agy_shutdowns(), 1);
    assert!(host.providers().is_auth_transition_active("antigravity"));

    // Queue turn 2 while `Verifying`: admission barrier must hold it without starting a session.
    host.command(ClientFrame::SendInput {
        machine: None,
        context_records: None,
        req_id: "r-agy-2".into(),
        client_request_id: "agy-turn-2".into(),
        thread_id: id.clone(),
        text: "second turn".into(),
        mode: InputMode::Followup,
        attachments: None,
        workspace_strategy: None,
        expected_pool_owner: None,
        model_override: None,
    })
    .await
    .unwrap();
    // discipline-allow: test-fixed-sleep negative assertion confirming queued turn does not start while auth barrier is active
    tokio::time::sleep(Duration::from_millis(60)).await;
    assert!(agy_fake.active_turn(&id).is_none());

    // Even if code exchange FAILS, releasing the barrier resumes queued work cleanly.
    agy_fake
        .auth_updates()
        .unwrap()
        .send(auth_state("antigravity", "failed", None))
        .unwrap();
    eventually("barrier released and turn 2 starts fresh", || {
        !host.providers().is_auth_transition_active("antigravity")
            && agy_fake.active_turn(&id).is_some()
    })
    .await;

    // Queue a follow-up while turn 2 is STILL ACTIVE, then trigger an external account switch:
    // the admission barrier must stop the old session BEFORE starting the queued follow-up on a
    // fresh session (never admitting the follow-up onto the old session inside finish_run).
    let agy_starts = || {
        agy_fake
            .calls()
            .iter()
            .filter(|c| matches!(c, FakeCall::Start { thread_id, .. } if thread_id == &id))
            .count()
    };
    assert_eq!(agy_starts(), 2);
    host.command(ClientFrame::SendInput {
        machine: None,
        context_records: None,
        req_id: "r-agy-2b".into(),
        client_request_id: "agy-turn-2b".into(),
        thread_id: id.clone(),
        text: "queued followup before external switch".into(),
        mode: InputMode::Followup,
        attachments: None,
        workspace_strategy: None,
        expected_pool_owner: None,
        model_override: None,
    })
    .await
    .unwrap();

    let mut probe_b = ready_probe("1.5.28");
    probe_b.auth.email = Some("new@example.com".into());
    agy_fake.set_probe(Ok(probe_b));
    host.command(refresh("agy-ext-switch", Some("antigravity")))
        .await
        .unwrap();
    eventually(
        "active session stopped and queued followup starts fresh",
        || agy_shutdowns() == 2 && agy_starts() == 3 && agy_fake.active_turn(&id).is_some(),
    )
    .await;

    // External sign-out (`agy logout` outside GOAT: Authenticated -> Unauthenticated) must also
    // stop the active Antigravity session so it cannot keep using or refreshing old credentials.
    let mut probe_signed_out = ready_probe("1.5.28");
    probe_signed_out.auth.status = goat2_contracts::ServerProviderAuthStatus::Unauthenticated;
    probe_signed_out.auth.email = None;
    agy_fake.set_probe(Ok(probe_signed_out));
    host.command(refresh("agy-ext-logout", Some("antigravity")))
        .await
        .unwrap();
    eventually("active session stopped on external logout", || {
        agy_shutdowns() == 3 && !host.providers().is_auth_transition_active("antigravity")
    })
    .await;

    // Turn 3 after re-auth starts cleanly on a fresh session with no stale hold left behind.
    let mut probe_c = ready_probe("1.5.28");
    probe_c.auth.email = Some("reauthed@example.com".into());
    agy_fake.set_probe(Ok(probe_c));
    host.command(ClientFrame::SendInput {
        machine: None,
        context_records: None,
        req_id: "r-agy-3".into(),
        client_request_id: "agy-turn-3".into(),
        thread_id: id.clone(),
        text: "third turn".into(),
        mode: InputMode::Followup,
        attachments: None,
        workspace_strategy: None,
        expected_pool_owner: None,
        model_override: None,
    })
    .await
    .unwrap();
    eventually("turn 3 active on fresh session", || {
        agy_starts() == 4 && agy_fake.active_turn(&id).is_some()
    })
    .await;
    assert!(agy_fake.finish_turn(&id, "done on new account"));
    eventually("turn 3 idle", || {
        host.store().fold(&id).unwrap().active_run_id.is_none()
    })
    .await;
}

#[tokio::test]
async fn a_finished_sign_in_or_install_never_shows_running_again() {
    let t = setup(manual()).await;
    let method: goat2_contracts::ProviderAuthMethod = serde_json::from_value(serde_json::json!({
        "id": "chatgpt", "name": "Sign in with ChatGPT", "description": null, "type": "agent"
    }))
    .unwrap();
    t.fake.set_provider_setup(
        Some((vec![method], auth_state("codex", "waiting", None))),
        Some(install_state("downloading")),
    );
    t.fake.set_probe(Ok(ready_probe("0.167.0")));
    t.host.command(refresh("term-0", None)).await.unwrap();
    eventually_provider(&t, |e| e.auth_flow.is_some()).await;
    // Sign-in: cancelled, then a Waiting the driver queued before the cancel arrives.
    t.host.command(auth_start("term-1")).await.unwrap();
    let updates = t.fake.auth_updates().unwrap();
    let cancelled = t
        .host
        .command(ClientFrame::ProviderAuthCancel {
            machine: None,
            req_id: "r".into(),
            client_request_id: "term-2".into(),
            instance_id: "codex".into(),
            flow_id: "flow-1".into(),
        })
        .await
        .unwrap();
    assert_eq!(
        cancelled.auth_state.unwrap().phase,
        goat2_contracts::ProviderAuthPhase::Cancelled
    );
    updates.send(auth_state("codex", "waiting", None)).unwrap();
    // Install: failed on the stream, then a stale Downloading.
    t.host
        .command(ClientFrame::ProviderInstallStart {
            req_id: "r".into(),
            client_request_id: "term-3".into(),
            instance_id: "codex".into(),
            machine: None,
        })
        .await
        .unwrap();
    let installs = t.fake.install_updates().unwrap();
    installs.send(install_state("failed")).unwrap();
    installs.send(install_state("downloading")).unwrap();
    tokio::time::sleep(Duration::from_millis(200)).await;
    let codex = eventually_provider(&t, |_| true).await;
    assert_eq!(
        codex.auth_flow.unwrap().phase,
        goat2_contracts::ProviderAuthPhase::Cancelled
    );
    assert_eq!(
        codex.install.unwrap().phase,
        goat2_contracts::ProviderInstallPhase::Failed
    );
}

#[tokio::test]
async fn a_sign_in_answer_for_another_flow_is_refused_and_an_instant_success_reprobes() {
    let t = setup(manual()).await;
    let method: goat2_contracts::ProviderAuthMethod = serde_json::from_value(serde_json::json!({
        "id": "apiKey", "name": "Use an API key", "description": null, "type": "agent"
    }))
    .unwrap();
    t.fake.set_provider_setup(
        Some((vec![method], auth_state("codex", "waiting", None))),
        None,
    );
    t.fake.set_probe(Ok(ready_probe("0.167.0")));
    t.host.command(refresh("af-0", None)).await.unwrap();
    eventually_provider(&t, |e| e.auth_flow.is_some()).await;
    t.host.command(auth_start("af-1")).await.unwrap();
    // The driver answers naming another flow: refused, and the running flow is kept.
    t.fake.set_auth_respond_answer(
        Some("flow-x"),
        goat2_contracts::ProviderAuthPhase::Verifying,
    );
    let refused = t
        .host
        .command(auth_respond_frame("af-2", "flow-1", "sk-first"))
        .await
        .unwrap_err();
    assert_eq!(refused.reason, "internal");
    let codex = eventually_provider(&t, |_| true).await;
    let flow = codex.auth_flow.unwrap();
    assert_eq!(flow.flow_id.as_deref(), Some("flow-1"));
    assert_eq!(flow.phase, goat2_contracts::ProviderAuthPhase::Waiting);
    // The driver checks the key on submit and answers Succeeded: the provider is re-probed.
    t.fake.set_probe(Ok(ready_probe("0.168.0")));
    t.fake.set_auth_respond_answer(
        Some("flow-1"),
        goat2_contracts::ProviderAuthPhase::Succeeded,
    );
    let answered = t
        .host
        .command(auth_respond_frame("af-3", "flow-1", "sk-second"))
        .await
        .unwrap();
    assert_eq!(
        answered.auth_state.unwrap().phase,
        goat2_contracts::ProviderAuthPhase::Succeeded
    );
    eventually_provider(&t, |e| e.probe.version.as_deref() == Some("0.168.0")).await;
}

/// A browser sign-in that finishes while the provider still reads as signed out: the providers
/// list that carries the success must not also say "signed out" for as long as the re-probe runs
/// (a real CLI probe takes seconds), or every window shows "Not signed in" with a Sign in button
/// right after the person finished in the browser.
#[tokio::test]
async fn a_finished_browser_sign_in_never_publishes_the_old_signed_out_row() {
    let t = setup(manual()).await;
    let method: goat2_contracts::ProviderAuthMethod = serde_json::from_value(serde_json::json!({
        "id": "chatgpt", "name": "Sign in with ChatGPT", "description": null, "type": "agent"
    }))
    .unwrap();
    t.fake.set_provider_setup(
        Some((vec![method], auth_state("codex", "waiting", None))),
        None,
    );
    let mut signed_out = ready_probe("0.167.0");
    signed_out.auth.status = goat2_contracts::ServerProviderAuthStatus::Unauthenticated;
    t.fake.set_probe(Ok(signed_out));
    t.host.command(refresh("bs-0", None)).await.unwrap();
    eventually_provider(&t, |e| {
        e.probe.auth.status == goat2_contracts::ServerProviderAuthStatus::Unauthenticated
    })
    .await;
    t.host.command(auth_start("bs-1")).await.unwrap();
    let updates = t.fake.auth_updates().unwrap();
    // The re-probe after the browser step stays in flight for the whole check.
    t.fake.set_probe(Ok(ready_probe("0.168.0")));
    let hold = t.fake.hold_probes();
    updates
        .send(auth_state("codex", "succeeded", None))
        .unwrap();
    let codex = eventually_provider(&t, |e| {
        e.auth_flow
            .as_ref()
            .is_some_and(|f| f.phase == goat2_contracts::ProviderAuthPhase::Succeeded)
    })
    .await;
    assert_ne!(
        codex.probe.auth.status,
        goat2_contracts::ServerProviderAuthStatus::Unauthenticated,
        "a finished sign-in was published next to the old signed-out probe"
    );
    drop(hold);
    eventually_provider(&t, |e| {
        e.probe.auth.status == goat2_contracts::ServerProviderAuthStatus::Authenticated
            && e.probe.version.as_deref() == Some("0.168.0")
    })
    .await;
}

#[tokio::test]
async fn inputs_behind_a_continuation_with_no_answer_still_run() {
    let t = setup(manual()).await;
    let id = start_user_thread(&t, "stall", Some("hi")).await;
    eventually("running", || running(&t, &id)).await;
    t.fake.unknown_continuations(true);
    t.fake.emit(
        &id,
        goat2_host::engine::EngineEvent::ContinuationRequested {
            key: "c1".into(),
            text: "background work finished".into(),
        },
    );
    eventually("continuation queued", || {
        t.host.store().fold(&id).unwrap().queued_inputs.len() == 1
    })
    .await;
    send(&t, &id, "stall-next", "after it", InputMode::Followup).await;
    let turns = |t: &T| {
        t.fake
            .calls()
            .into_iter()
            .filter(|c| matches!(c, FakeCall::Turn { .. }))
            .count()
    };
    assert!(t.fake.finish_turn(&id, "done"));
    eventually("continuation offered", || {
        !continuation_starts(&t).is_empty()
    })
    .await;
    eventually("the follow-up behind it runs", || turns(&t) == 2).await;
}

#[tokio::test]
async fn a_queued_continuation_cannot_be_steered_or_edited_and_a_cancel_drops_it() {
    let t = setup(manual()).await;
    let id = start_user_thread(&t, "cq", Some("hi")).await;
    eventually("running", || running(&t, &id)).await;
    t.fake.emit(
        &id,
        goat2_host::engine::EngineEvent::ContinuationRequested {
            key: "c1".into(),
            text: "background work finished".into(),
        },
    );
    eventually("continuation queued", || {
        t.host.store().fold(&id).unwrap().queued_inputs.len() == 1
    })
    .await;
    let input_id = t.host.store().fold(&id).unwrap().queued_inputs[0]
        .input_id
        .clone();
    // Never into the running turn as a prompt.
    let promoted = t
        .host
        .command(ClientFrame::PromoteToSteer {
            machine: None,
            req_id: "r".into(),
            client_request_id: "cq-1".into(),
            thread_id: id.clone(),
            input_id: input_id.clone(),
        })
        .await
        .unwrap_err();
    assert_eq!(promoted.reason, "steer_refused");
    assert!(
        !t.fake
            .calls()
            .iter()
            .any(|c| matches!(c, FakeCall::Steer { .. })),
        "nothing was steered"
    );
    // The engine's text is not edited.
    let edited = t
        .host
        .command(ClientFrame::EditQueued {
            machine: None,
            req_id: "r".into(),
            client_request_id: "cq-2".into(),
            thread_id: id.clone(),
            input_id: input_id.clone(),
            text: "changed".into(),
            expected_queue_revision: None,
        })
        .await
        .unwrap_err();
    assert_eq!(edited.reason, "not_allowed");
    let queued = t.host.store().fold(&id).unwrap().queued_inputs;
    assert_eq!(queued[0].text, "background work finished");
    assert_eq!(queued[0].mode, InputMode::Followup);
    // A cancel removes it for good: it never starts.
    t.host
        .command(ClientFrame::CancelQueued {
            machine: None,
            req_id: "r".into(),
            client_request_id: "cq-3".into(),
            thread_id: id.clone(),
            input_id,
            expected_queue_revision: None,
        })
        .await
        .unwrap();
    assert!(t.host.store().fold(&id).unwrap().queued_inputs.is_empty());
    assert!(t.fake.finish_turn(&id, "done"));
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert!(continuation_starts(&t).is_empty());
}

fn set_instance_with(
    key: &str,
    id: &str,
    driver: &str,
    config: &[(&str, Option<&str>)],
    environment: &[(&str, Option<&str>)],
) -> ClientFrame {
    ClientFrame::SetProviderInstance {
        req_id: "r".into(),
        client_request_id: key.into(),
        instance_id: id.into(),
        driver: driver.into(),
        acp_agent_id: None,
        enabled: true,
        display_name: None,
        machine: None,
        config: goat2_contracts::ProviderConfigPatch(
            config
                .iter()
                .map(|(k, v)| ((*k).to_owned(), v.map(str::to_owned)))
                .collect(),
        ),
        environment: environment
            .iter()
            .map(|(n, v)| goat2_contracts::ProviderEnvironmentPatch {
                name: (*n).to_owned(),
                value: v.map(str::to_owned),
                sensitive: None,
            })
            .collect(),
    }
}

fn provider_entry(t: &T, id: &str) -> Option<goat2_contracts::ServerProviderEntry> {
    t.host
        .watch_providers()
        .borrow()
        .as_ref()
        .and_then(|l| l.iter().find(|e| e.instance_id.as_str() == id).cloned())
}

#[tokio::test]
async fn an_instance_runs_with_its_settings_and_its_variable_values_stay_private() {
    let t = setup(manual()).await;
    t.fake.set_probe(Ok(ready_probe("0.167.0")));
    eventually_provider(&t, |_| true).await;
    let data = t._dir.as_ref().unwrap().path().to_path_buf();
    let shadow = data.join("chosen").join("codex-work");
    let secret = "tok-SECRET-never-on-the-frame";
    t.host
        .command(set_instance_with(
            "cfg-1",
            "codex-2",
            "codex",
            &[
                ("binaryPath", Some("/opt/codex/bin/codex")),
                ("launchArgs", Some("--enable foo -c 'a b'")),
                ("homePath", Some("/Users/someone/.codex-work")),
                ("shadowHomePath", Some(shadow.to_str().unwrap())),
            ],
            &[
                ("OPENAI_BASE_URL", Some("https://proxy.invalid/v1")),
                ("MY_TOKEN", Some(secret)),
            ],
        ))
        .await
        .unwrap();
    // The frame lists names only.
    eventually("names listed", || {
        provider_entry(&t, "codex-2").is_some_and(|e| {
            e.config == ["binaryPath", "homePath", "launchArgs", "shadowHomePath"]
                && e.environment == ["MY_TOKEN", "OPENAI_BASE_URL"]
        })
    })
    .await;
    let frame = serde_json::to_string(&*t.host.watch_providers().borrow()).unwrap();
    assert!(
        !frame.contains(secret) && !frame.contains("/Users/someone"),
        "{frame}"
    );
    // The driver gets the instance's program, arguments, variables and homes.
    eventually("probed with the settings", || {
        t.fake
            .probe_targets()
            .iter()
            .any(|p| p.instance_id.as_str() == "codex-2" && p.launch.is_some())
    })
    .await;
    let target = t
        .fake
        .probe_targets()
        .into_iter()
        .rfind(|p| p.instance_id.as_str() == "codex-2")
        .unwrap();
    let launch = target.launch.clone().unwrap();
    assert_eq!(
        launch.binary.as_deref(),
        Some(std::path::Path::new("/opt/codex/bin/codex"))
    );
    assert_eq!(launch.args, ["--enable", "foo", "-c", "a b"]);
    assert_eq!(launch.env.get("MY_TOKEN").map(String::as_str), Some(secret));
    assert_eq!(
        target.shared_home.as_deref(),
        Some(std::path::Path::new("/Users/someone/.codex-work"))
    );
    assert_eq!(target.home.as_deref(), Some(shadow.as_path()));
    assert!(shadow.is_dir());
    // Values live apart from the instances file; both files are this user's only.
    let instances_file = data.join("provider-instances.json");
    let secrets_file = data.join("provider-secrets.json");
    assert!(
        !std::fs::read_to_string(&instances_file)
            .unwrap()
            .contains(secret)
    );
    assert!(
        std::fs::read_to_string(&secrets_file)
            .unwrap()
            .contains(secret)
    );
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        for file in [&instances_file, &secrets_file] {
            let mode = std::fs::metadata(file).unwrap().permissions().mode() & 0o777;
            assert_eq!(mode, 0o600, "{}", file.display());
        }
        assert_eq!(
            std::fs::metadata(&shadow).unwrap().permissions().mode() & 0o777,
            0o700
        );
    }
    // A later update without config keeps it; removing a variable removes its value.
    t.host
        .command(set_instance_with(
            "cfg-2",
            "codex-2",
            "codex",
            &[],
            &[("MY_TOKEN", None)],
        ))
        .await
        .unwrap();
    eventually("variable removed", || {
        provider_entry(&t, "codex-2")
            .is_some_and(|e| e.config.len() == 4 && e.environment == ["OPENAI_BASE_URL"])
    })
    .await;
    assert!(
        !std::fs::read_to_string(&secrets_file)
            .unwrap()
            .contains(secret)
    );
}

#[tokio::test]
async fn provider_settings_a_driver_does_not_honour_are_refused() {
    let t = setup(manual()).await;
    t.fake.set_probe(Ok(ready_probe("0.167.0")));
    eventually_provider(&t, |_| true).await;
    let refused = [
        set_instance_with(
            "bad-1",
            "codex-2",
            "codex",
            &[("customModels", Some("x"))],
            &[],
        ),
        set_instance_with(
            "bad-2",
            "codex-2",
            "codex",
            &[("binaryPath", Some("bin/codex"))],
            &[],
        ),
        set_instance_with(
            "bad-3",
            "codex",
            "codex",
            &[("shadowHomePath", Some("/tmp/somewhere"))],
            &[],
        ),
        set_instance_with("bad-4", "codex-2", "codex", &[], &[("PATH", Some("/x"))]),
        set_instance_with(
            "bad-5",
            "codex-2",
            "codex",
            &[],
            &[("GOAT2_HOST_TOKEN", Some("x"))],
        ),
        set_instance_with(
            "bad-6",
            "codex-2",
            "codex",
            &[],
            &[("CODEX_HOME", Some("/x"))],
        ),
    ];
    for frame in refused {
        let err = t.host.command(frame).await.unwrap_err();
        assert_eq!(err.reason, "invalid_request", "{}", err.message);
    }
    // Nothing was stored.
    assert!(provider_entry(&t, "codex-2").is_none());
    let data = t._dir.as_ref().unwrap().path();
    assert!(!data.join("provider-secrets.json").exists());
}

#[cfg(unix)]
#[tokio::test]
async fn a_chosen_private_home_given_with_a_trailing_slash_is_still_never_a_link() {
    let t = setup(manual()).await;
    t.fake.set_probe(Ok(ready_probe("0.167.0")));
    eventually_provider(&t, |_| true).await;
    let data = t._dir.as_ref().unwrap().path().to_path_buf();
    let elsewhere = tempfile::tempdir().unwrap();
    let link = data.join("home-link");
    std::os::unix::fs::symlink(elsewhere.path(), &link).unwrap();
    let with_slash = format!("{}/", link.display());
    t.host
        .command(set_instance_with(
            "slash-1",
            "codex-2",
            "codex",
            &[("shadowHomePath", Some(&with_slash))],
            &[],
        ))
        .await
        .unwrap();
    eventually("reported as an error", || {
        provider_entry(&t, "codex-2")
            .is_some_and(|e| e.probe.status == goat2_contracts::ServerProviderState::Error)
    })
    .await;
    assert!(
        t.fake
            .probe_targets()
            .iter()
            .all(|p| p.instance_id.as_str() != "codex-2"),
        "never probed through the link"
    );
    use std::os::unix::fs::PermissionsExt;
    let mode = std::fs::metadata(elsewhere.path())
        .unwrap()
        .permissions()
        .mode()
        & 0o777;
    assert_ne!(mode, 0o700, "the link target's mode was changed");
}

#[tokio::test]
async fn a_parent_hears_at_once_that_its_child_was_fenced() {
    let (t, _fail, fail_type) = flaky_setup(manual()).await;
    let bot = main_bot(&t);
    send(&t, &bot, "fn-1", "delegate", InputMode::Followup).await;
    eventually("bot running", || running(&t, &bot)).await;
    let me = caller(&t, &bot).await;
    let started = t
        .host
        .mcp()
        .thread_start(
            &me,
            ThreadStartMcpInput {
                capabilities: None,
                interaction_mode: None,
                task: "child work".into(),
                ..thread_start_input("")
            },
        )
        .await;
    let child = child_id(&started);
    eventually("child running", || running(&t, &child)).await;
    let child_run = last_run(&t, &child).unwrap();
    // Only the child's next write fails: an item.completed line (the parent writes none).
    *fail_type.lock().unwrap() = Some("item.completed");
    t.fake.emit(
        &child,
        goat2_host::engine::EngineEvent::ItemCompleted {
            turn_id: t.fake.active_turn(&child).unwrap(),
            item: Box::new(late_text(&child, "fn-item", "partial work")),
            locator: None,
        },
    );
    // The parent learns now, not after a restart, that the child's run failed.
    eventually("parent told", || {
        events(&t, &bot).iter().any(|e| {
            matches!(
                e,
                LogEvent::ChildReported(r) if r.child_thread_id == child
                    && r.child_run_id.as_ref() == Some(&child_run)
                    && r.status == goat2_contracts::ChildResultStatus::Failed
            )
        })
    })
    .await;
}

#[tokio::test]
async fn host_start_reads_no_log_of_an_idle_thread() {
    // Demo criterion 1: start time must not grow with the number of idle threads, so settling
    // after a restart picks its threads from cards and folds (reads the log of) only those that
    // can need it.
    let keep = tempfile::tempdir().unwrap();
    let path = keep.path().to_path_buf();
    first_generation(path.clone(), |t| {
        Box::pin(async move {
            for i in 0..20 {
                let id = start_user_thread(&t, &format!("idle-{i}"), Some("hi")).await;
                eventually("running", || running(&t, &id)).await;
                assert!(t.fake.finish_turn(&id, "done"));
                eventually("idle", || {
                    t.host.store().fold(&id).unwrap().active_run_id.is_none()
                })
                .await;
            }
        })
    });
    let (inner, _) = LaneAStore::open(&path).unwrap();
    let folds = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let store = FlakyStore {
        inner,
        fail: Arc::new(std::sync::atomic::AtomicBool::new(false)),
        fail_type: Arc::new(std::sync::Mutex::new(None)),
        folds: folds.clone(),
    };
    let host = Host::open(
        opts(&path, 2),
        Arc::new(store),
        Arc::new(FakeEngine::new(manual())),
        StallRecorder::open(&path).unwrap(),
    )
    .unwrap();
    host.set_mcp_url("http://127.0.0.1:1/mcp".into());
    host.start(&[]).await.unwrap();
    let read = folds.load(std::sync::atomic::Ordering::SeqCst);
    assert!(
        read < 3,
        "start folded {read} threads; idle ones must not be read"
    );
}

#[tokio::test]
async fn a_run_records_the_driver_of_its_own_session() {
    let t = setup(manual()).await;
    t.fake
        .set_driver(goat2_contracts::EngineDriver::ClaudeAgent);
    let id = start_user_thread(&t, "driver", Some("hi")).await;
    eventually("running", || running(&t, &id)).await;
    eventually("accepted with the session's driver", || {
        events(&t, &id).iter().any(|e| matches!(
            e,
            LogEvent::RunAccepted(a) if a.engine_turn_ref.as_ref().is_some_and(|t| t.driver == goat2_contracts::EngineDriver::ClaudeAgent)
        ))
    })
    .await;
}

fn resend_open(t: &T, id: &ThreadId) -> Option<goat2_contracts::RequestOpened> {
    t.host
        .store()
        .fold(id)
        .unwrap()
        .open_requests
        .into_iter()
        .find(|r| r.kind == RequestKind::Resend)
}

/// Texts of the inputs held behind resend requests.
fn held_texts(t: &T, id: &ThreadId) -> Vec<String> {
    t.host
        .store()
        .fold(id)
        .unwrap()
        .held_inputs
        .into_iter()
        .flat_map(|h| h.inputs)
        .map(|q| q.text)
        .collect()
}

#[tokio::test]
async fn an_engine_that_cannot_start_waits_for_resend_or_drop() {
    let t = setup(FakeScript {
        fail_start: Some("transport down".into()),
        ..manual()
    })
    .await;
    let id = start_user_thread(&t, "nostart", Some("hi")).await;
    eventually("waiting for the person", || {
        t.host.store().card(&id).unwrap().status == goat2_contracts::ThreadStatus::NeedsYou
    })
    .await;
    let request = resend_open(&t, &id).expect("a resend request");
    assert_eq!(
        request.summary,
        "The engine could not start. Retry or drop?"
    );
    // Not retried in a loop.
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert_eq!(count(&t, &id, "run.started"), 1);
    // The person resends once the engine can start: the inputs run.
    t.fake.set_script(manual());
    t.host
        .command(ClientFrame::ResolveRequest {
            machine: None,
            req_id: "r".into(),
            client_request_id: "nostart-resend".into(),
            thread_id: id.clone(),
            request_id: request.request_id,
            outcome: RequestOutcome::Resend,
            text: None,
            answers: None,
            option_id: None,
        })
        .await
        .unwrap();
    eventually("running after resend", || running(&t, &id)).await;
}

#[tokio::test]
async fn a_declined_start_waits_for_resend_or_drop() {
    let t = setup(manual()).await;
    let id = start_user_thread(&t, "declined", Some("hi")).await;
    eventually("running", || running(&t, &id)).await;
    assert!(t.fake.finish_turn(&id, "done"));
    eventually("idle", || {
        t.host.store().fold(&id).unwrap().active_run_id.is_none()
    })
    .await;
    t.fake.push_turn_result(
        &id,
        goat2_host::engine::TurnStartResult::Declined {
            reason: "busy".into(),
        },
    );
    send(&t, &id, "declined-next", "again", InputMode::Followup).await;
    eventually("waiting for the person", || resend_open(&t, &id).is_some()).await;
    assert_eq!(
        resend_open(&t, &id).unwrap().summary,
        "The engine could not start. Retry or drop?"
    );
    assert_eq!(
        t.host.store().card(&id).unwrap().status,
        goat2_contracts::ThreadStatus::NeedsYou
    );
    assert_eq!(held_texts(&t, &id), vec!["again".to_owned()]);
}

#[tokio::test]
async fn a_start_failure_still_waits_for_the_person_after_a_restart() {
    let keep = tempfile::tempdir().unwrap();
    let path = keep.path().to_path_buf();
    let id = first_generation(path.clone(), |t| {
        Box::pin(async move {
            t.fake.set_script(FakeScript {
                fail_start: Some("transport down".into()),
                ..manual()
            });
            let id = start_user_thread(&t, "nostart-restart", Some("hi")).await;
            eventually("waiting", || resend_open(&t, &id).is_some()).await;
            id
        })
    });
    let t = open_at(&path, None, FakeEngine::new(manual()), 2).await;
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert!(
        resend_open(&t, &id).is_some(),
        "the request survives a restart"
    );
    assert_eq!(held_texts(&t, &id), vec!["hi".to_owned()]);
    assert!(
        !t.fake
            .calls()
            .iter()
            .any(|c| matches!(c, FakeCall::Turn { .. })),
        "nothing runs until the person decides"
    );
}

#[tokio::test]
async fn a_start_that_fails_after_its_only_input_was_cancelled_writes_no_run() {
    let t = setup(FakeScript {
        fail_start: Some("transport down".into()),
        ..manual()
    })
    .await;
    t.fake.hold_starts(true);
    let id = start_user_thread(&t, "cancelled-start", Some("hi")).await;
    let input_id = t.host.store().fold(&id).unwrap().queued_inputs[0]
        .input_id
        .clone();
    // The person cancels the only input while the engine is still starting.
    eventually("the engine is starting", || t.fake.starts_in_flight() == 1).await;
    t.host
        .command(ClientFrame::CancelQueued {
            machine: None,
            req_id: "r".into(),
            client_request_id: "cancelled-start-cq".into(),
            thread_id: id.clone(),
            input_id,
            expected_queue_revision: None,
        })
        .await
        .unwrap();
    // The start then fails: no run with nothing to hold, no resend request.
    t.fake.hold_starts(false);
    tokio::time::sleep(Duration::from_millis(700)).await;
    assert_eq!(count(&t, &id, "run.started"), 0);
    assert!(resend_open(&t, &id).is_none());
    // The thread is not blocked or fenced: the next input runs.
    t.fake.set_script(manual());
    send(
        &t,
        &id,
        "cancelled-start-next",
        "again",
        InputMode::Followup,
    )
    .await;
    eventually("running", || running(&t, &id)).await;
}

/// Like [first_generation] on a [FlakyStore]: the closure gets the host and the switch that fails
/// appends carrying one event type; the runtime is dropped afterwards (a crash, no clean stop).
fn flaky_first_generation<R: Send + 'static>(
    path: std::path::PathBuf,
    f: impl FnOnce(
        T,
        Arc<std::sync::Mutex<Option<&'static str>>>,
    ) -> std::pin::Pin<Box<dyn std::future::Future<Output = R> + Send>>
    + Send
    + 'static,
) -> R {
    std::thread::spawn(move || {
        let rt = tokio::runtime::Runtime::new().unwrap();
        let out = rt.block_on(async move {
            let fake = FakeEngine::new(manual());
            let (inner, _) = LaneAStore::open(&path).unwrap();
            let fail_type = Arc::new(std::sync::Mutex::new(None));
            let store = FlakyStore {
                inner,
                fail: Arc::new(std::sync::atomic::AtomicBool::new(false)),
                fail_type: fail_type.clone(),
                folds: Arc::new(std::sync::atomic::AtomicUsize::new(0)),
            };
            let host = Host::open(
                opts(&path, 1),
                Arc::new(store),
                Arc::new(fake.clone()),
                StallRecorder::open(&path).unwrap(),
            )
            .unwrap();
            host.set_mcp_url("http://127.0.0.1:1/mcp".into());
            host.start(&[]).await.unwrap();
            let t = T {
                host,
                fake,
                _dir: None,
            };
            f(t, fail_type).await
        });
        drop(rt);
        out
    })
    .join()
    .unwrap()
}

fn steers_of(t: &T, id: &ThreadId) -> usize {
    t.fake
        .calls()
        .iter()
        .filter(|c| matches!(c, FakeCall::Steer { thread_id, .. } if thread_id == id))
        .count()
}

/// The thread's first turn is accepted and its input's `input.delivered` line is on disk. The fake
/// reports the turn running inside start_turn, before the host writes that line, so a test that
/// fails `input.delivered` appends arms the failure only after this.
fn first_input_delivered(t: &T, id: &ThreadId) -> bool {
    running(t, id) && count(t, id, "input.delivered") == 1
}

#[tokio::test]
async fn a_steer_whose_send_boundary_cannot_be_written_is_never_sent() {
    let (t, _fail, fail_type) = flaky_setup(manual()).await;
    let id = start_user_thread(&t, "steer-boundary", Some("go")).await;
    eventually("running", || running(&t, &id)).await;
    *fail_type.lock().unwrap() = Some("input.steering");
    let _ = t
        .host
        .command(send_frame(&id, "steer-boundary-2", InputMode::Steer))
        .await;
    eventually("engine stopped", || shut_down(&t, &id)).await;
    assert_eq!(steers_of(&t, &id), 0, "nothing goes to the engine");
}

#[tokio::test]
async fn recovered_question_answer_is_single_use_and_starts_a_new_run() {
    let keep = tempfile::tempdir().unwrap();
    let path = keep.path().to_path_buf();
    let (id, request_id) = flaky_first_generation(path.clone(), |t, _| {
        Box::pin(async move {
            let id = start_user_thread(&t, "restart-question", Some("start")).await;
            eventually("turn running", || running(&t, &id)).await;
            let mut item = late_text(&id, "question-item", "placeholder");
            item.body = serde_json::from_value(serde_json::json!({
                "type": "user_input_request",
                "requestId": "engine-question",
                "restartMessageEligible": true,
                "questions": [{
                    "id": "release",
                    "header": "Release",
                    "question": "Which release?",
                    "options": [{"label": "Hold", "description": "Wait"}]
                }]
            }))
            .unwrap();
            t.fake.emit(
                &id,
                goat2_host::engine::EngineEvent::RequestOpened {
                    turn_id: t.fake.active_turn(&id).unwrap(),
                    key: "question-key".into(),
                    item_id: None,
                    kind: RequestKind::Question,
                    summary: "Which release?".into(),
                    item: Some(Box::new(item)),
                },
            );
            eventually("question opened", || !open_requests(&t, &id).is_empty()).await;
            let request_id = open_requests(&t, &id)[0].request_id.clone();
            (id, request_id)
        })
    });
    let t = open_at(&path, None, FakeEngine::new(manual()), 2).await;
    let request = open_requests(&t, &id)
        .into_iter()
        .find(|r| r.request_id == request_id)
        .expect("question survives restart");
    let wire = serde_json::to_value(&request).unwrap();
    assert_eq!(wire["responseMode"], "message");
    assert_eq!(wire["resumedAfterRestart"], true);
    let answer = |client: &str| ClientFrame::ResolveRequest {
        machine: None,
        req_id: client.into(),
        client_request_id: client.into(),
        thread_id: id.clone(),
        request_id: request_id.clone(),
        outcome: RequestOutcome::Answered,
        text: None,
        answers: Some(serde_json::Map::from_iter([(
            "release".into(),
            serde_json::json!("Hold"),
        )])),
        option_id: None,
    };
    t.host.command(answer("answer-once")).await.unwrap();
    assert!(t.host.command(answer("answer-twice")).await.is_err());
    eventually("answer starts run", || !turns(&t, &id).is_empty()).await;
    let inputs: Vec<_> = events(&t, &id)
        .into_iter()
        .filter_map(|e| match e {
            LogEvent::InputAccepted(i) if i.client_request_id == format!("answer:{request_id}") => {
                Some(i.text)
            }
            _ => None,
        })
        .collect();
    assert_eq!(inputs.len(), 1);
    assert!(
        inputs[0].contains("Which release?")
            && inputs[0].contains("Hold")
            && inputs[0].contains("Wait")
    );
}

#[tokio::test]
async fn direct_child_followup_registers_before_restart() {
    let keep = tempfile::tempdir().unwrap();
    let path = keep.path().to_path_buf();
    let (parent, child) = flaky_first_generation(path.clone(), |t, _| {
        Box::pin(async move {
            let parent = main_bot(&t);
            send(&t, &parent, "restart-parent", "go", InputMode::Followup).await;
            eventually("parent running", || running(&t, &parent)).await;
            let me = caller(&t, &parent).await;
            let child = child_id(
                &t.host
                    .mcp()
                    .thread_start(
                        &me,
                        ThreadStartMcpInput {
                            capabilities: None,
                            interaction_mode: None,
                            task: "first child run".into(),
                            ..thread_start_input("")
                        },
                    )
                    .await,
            );
            eventually("child running", || running(&t, &child)).await;
            t.fake.finish_turn(&child, "first result");
            eventually("first child reported", || {
                t.host
                    .store()
                    .fold(&parent)
                    .is_some_and(|f| !f.running_child_ids.contains(&child))
            })
            .await;
            send(
                &t,
                &child,
                "direct-followup",
                "second child run",
                InputMode::Followup,
            )
            .await;
            eventually("followup running", || running(&t, &child)).await;
            assert!(
                t.host
                    .store()
                    .fold(&parent)
                    .unwrap()
                    .running_child_ids
                    .contains(&child)
            );
            (parent, child)
        })
    });
    let t = open_at(&path, None, FakeEngine::new(manual()), 2).await;
    eventually("followup reported on restart", || events(&t, &parent).iter().any(|event| matches!(event,
        LogEvent::ChildReported(r) if r.child_thread_id == child && r.status == ChildResultStatus::InterruptedByRestart))).await;
    let summary = events(&t, &parent)
        .iter()
        .find_map(|event| match event {
            LogEvent::ChildReported(r)
                if r.child_thread_id == child
                    && r.status == ChildResultStatus::InterruptedByRestart =>
            {
                Some(r.summary.clone())
            }
            _ => None,
        })
        .unwrap();
    assert!(
        summary.starts_with(goat2_host_kit::harness::restart_note::RESTART_DUPLICATE_NOTE),
        "{summary}"
    );
    let started = events(&t, &parent)
        .iter()
        .filter(|event| {
            matches!(event,
        LogEvent::ChildStarted(s) if s.child_thread_id == child)
        })
        .count();
    assert_eq!(started, 2);
}

#[tokio::test]
async fn accepted_unread_steer_is_held_after_restart() {
    let keep = tempfile::tempdir().unwrap();
    let path = keep.path().to_path_buf();
    let (id, input_id) = flaky_first_generation(path.clone(), |t, _| {
        Box::pin(async move {
            let id = start_user_thread(&t, "unread-steer", Some("start")).await;
            eventually("turn running", || running(&t, &id)).await;
            let input_id = send(&t, &id, "unread-steer-input", "unread", InputMode::Steer)
                .await
                .input_id
                .unwrap();
            eventually("steer accepted", || {
                t.host.store().fold(&id).is_some_and(|f| {
                    f.steered_inputs
                        .iter()
                        .any(|input| input.input_id == input_id)
                })
            })
            .await;
            (id, input_id)
        })
    });
    let t = open_at(&path, None, FakeEngine::new(manual()), 2).await;
    let fold = t.host.store().fold(&id).unwrap();
    assert!(fold.steered_inputs.is_empty());
    assert!(
        fold.held_inputs
            .iter()
            .any(|held| held.inputs.iter().any(|input| input.input_id == input_id))
    );
    assert!(
        fold.open_requests
            .iter()
            .any(|request| request.kind == RequestKind::Resend)
    );
    assert!(
        !t.fake
            .calls()
            .iter()
            .any(|call| matches!(call, FakeCall::Turn { .. } | FakeCall::Steer { .. }))
    );
}

#[tokio::test]
async fn accepted_read_steers_are_not_held_after_restart_while_unread_is_held() {
    let keep = tempfile::tempdir().unwrap();
    let path = keep.path().to_path_buf();
    let (id, unread_id) = flaky_first_generation(path.clone(), |t, _| {
        Box::pin(async move {
            let id = start_user_thread(&t, "read-vs-unread-steers", Some("start")).await;
            eventually("turn running", || running(&t, &id)).await;
            let turn_id = t.fake.active_turn(&id).unwrap();

            // 20 steers that the engine accepts AND marks read (SteerStatus::Completed).
            for idx in 0..20 {
                let input_id = send(
                    &t,
                    &id,
                    &format!("read-steer-{idx}"),
                    &format!("read steer {idx}"),
                    InputMode::Steer,
                )
                .await
                .input_id
                .unwrap();
                eventually("steer accepted", || {
                    t.host.store().fold(&id).is_some_and(|f| {
                        f.steered_inputs
                            .iter()
                            .any(|input| input.input_id == input_id)
                    })
                })
                .await;
                t.fake.emit(
                    &id,
                    goat2_host::engine::EngineEvent::SteerUpdated {
                        turn_id: turn_id.clone(),
                        input_ids: vec![input_id.clone()],
                        status: goat2_host::engine::SteerStatus::Completed,
                    },
                );
                eventually("steer durably marked read", || {
                    t.host.store().fold(&id).is_some_and(|f| {
                        !f.steered_inputs
                            .iter()
                            .any(|input| input.input_id == input_id)
                    })
                })
                .await;
            }

            // 1 accepted steer that has NOT been read by the engine when the host crashes.
            let unread_id = send(&t, &id, "still-unread", "still unread", InputMode::Steer)
                .await
                .input_id
                .unwrap();
            eventually("unread steer accepted", || {
                t.host.store().fold(&id).is_some_and(|f| {
                    f.steered_inputs.len() == 1 && f.steered_inputs[0].input_id == unread_id
                })
            })
            .await;
            (id, unread_id)
        })
    });

    let t = open_at(&path, None, FakeEngine::new(manual()), 2).await;
    let fold = t.host.store().fold(&id).unwrap();
    assert!(fold.steered_inputs.is_empty());
    assert!(fold.pending_steers.is_empty());
    let held_ids: Vec<&str> = fold
        .held_inputs
        .iter()
        .flat_map(|h| h.inputs.iter().map(|i| i.input_id.as_str()))
        .collect();
    assert_eq!(
        held_ids,
        vec![unread_id.as_str()],
        "only the 1 accepted-but-unread steer should be held after restart, never the 20 read steers"
    );
    let resend_req = fold
        .open_requests
        .iter()
        .find(|r| r.kind == RequestKind::Resend)
        .expect("resend request open for the 1 unread steer")
        .request_id
        .clone();
    // Resending queues only that 1 unread steer and starts a single turn with it.
    t.host
        .command(ClientFrame::ResolveRequest {
            machine: None,
            req_id: "r-resend-only-unread".into(),
            client_request_id: "resend-only-unread".into(),
            thread_id: id.clone(),
            request_id: resend_req,
            outcome: RequestOutcome::Resend,
            option_id: None,
            text: None,
            answers: None,
        })
        .await
        .unwrap();
    eventually("resent turn started with only the 1 unread steer", || {
        t.fake.calls().iter().any(|call| {
            matches!(call, FakeCall::Turn { thread_id, input_ids, .. } if thread_id == &id && input_ids == &[unread_id.to_string()])
        })
    })
    .await;
}

#[tokio::test]
async fn accepted_steer_without_consumption_evidence_on_clean_turn_finished_is_held_and_survives_restart()
 {
    let keep = tempfile::tempdir().unwrap();
    let path = keep.path().to_path_buf();
    let (id, unconfirmed_id) = first_generation(path.clone(), |t| {
        Box::pin(async move {
            let id = start_user_thread(&t, "unconfirmed-clean-finish", Some("start")).await;
            eventually("turn running", || running(&t, &id)).await;
            let unconfirmed_id = send(
                &t,
                &id,
                "unconfirmed-steer",
                "never echoed by engine",
                InputMode::Steer,
            )
            .await
            .input_id
            .unwrap();
            eventually("steer accepted", || {
                t.host.store().fold(&id).is_some_and(|f| {
                    f.steered_inputs
                        .iter()
                        .any(|input| input.input_id == unconfirmed_id)
                })
            })
            .await;
            // Clean TurnFinished with NO SteerUpdated(Completed) consumption evidence.
            t.fake.finish_turn(&id, "done without reading steer");
            eventually("run finished", || count(&t, &id, "run.finished") == 1).await;
            let log = events(&t, &id);
            assert!(
                !log.iter().any(|e| matches!(
                    e,
                    LogEvent::InputSteerRead(r) if r.input_id == unconfirmed_id
                )),
                "unconfirmed steer must never be silently marked input.steer_read on clean TurnFinished"
            );
            let fold = t.host.store().fold(&id).unwrap();
            assert!(fold.steered_inputs.is_empty());
            let held_ids: Vec<&str> = fold
                .held_inputs
                .iter()
                .flat_map(|h| h.inputs.iter().map(|i| i.input_id.as_str()))
                .collect();
            assert_eq!(held_ids, vec![unconfirmed_id.as_str()]);
            assert_eq!(
                fold.open_requests
                    .iter()
                    .filter(|r| r.kind == RequestKind::Resend)
                    .count(),
                1
            );
            (id, unconfirmed_id)
        })
    });

    // After host restart, the unconfirmed steer remains held behind the single resend request.
    let t = open_at(&path, None, FakeEngine::new(manual()), 2).await;
    let fold = t.host.store().fold(&id).unwrap();
    let held_ids: Vec<&str> = fold
        .held_inputs
        .iter()
        .flat_map(|h| h.inputs.iter().map(|i| i.input_id.as_str()))
        .collect();
    assert_eq!(held_ids, vec![unconfirmed_id.as_str()]);
    assert_eq!(
        fold.open_requests
            .iter()
            .filter(|r| r.kind == RequestKind::Resend)
            .count(),
        1
    );
}

#[tokio::test]
async fn torn_batch_crash_before_run_finished_keeps_read_steer_and_holds_unread_steer() {
    let keep = tempfile::tempdir().unwrap();
    let path = keep.path().to_path_buf();
    let (id, read_id, unread_id) = flaky_first_generation(path.clone(), |t, _| {
        Box::pin(async move {
            let id = start_user_thread(&t, "crash-before-run-finished", Some("start")).await;
            eventually("turn running", || running(&t, &id)).await;
            let turn_id = t.fake.active_turn(&id).unwrap();

            // Steer A: accepted AND confirmed read before crash.
            let read_id = send(&t, &id, "steer-a", "steer A read", InputMode::Steer)
                .await
                .input_id
                .unwrap();
            eventually("steer A accepted", || {
                t.host.store().fold(&id).is_some_and(|f| {
                    f.steered_inputs
                        .iter()
                        .any(|input| input.input_id == read_id)
                })
            })
            .await;
            t.fake.emit(
                &id,
                goat2_host::engine::EngineEvent::SteerUpdated {
                    turn_id,
                    input_ids: vec![read_id.clone()],
                    status: goat2_host::engine::SteerStatus::Completed,
                },
            );
            eventually("steer A durably read", || {
                t.host
                    .store()
                    .fold(&id)
                    .is_some_and(|f| f.steered_inputs.is_empty())
            })
            .await;

            // Steer B: accepted-but-unread when the host crashes before RunFinished.
            let unread_id = send(&t, &id, "steer-b", "steer B unread", InputMode::Steer)
                .await
                .input_id
                .unwrap();
            eventually("steer B accepted", || {
                t.host.store().fold(&id).is_some_and(|f| {
                    f.steered_inputs.len() == 1 && f.steered_inputs[0].input_id == unread_id
                })
            })
            .await;
            (id, read_id, unread_id)
        })
    });

    let t = open_at(&path, None, FakeEngine::new(manual()), 2).await;
    let fold = t.host.store().fold(&id).unwrap();
    assert!(fold.steered_inputs.is_empty());
    assert!(fold.pending_steers.is_empty());
    let held_ids: Vec<&str> = fold
        .held_inputs
        .iter()
        .flat_map(|h| h.inputs.iter().map(|i| i.input_id.as_str()))
        .collect();
    assert_eq!(held_ids, vec![unread_id.as_str()]);
    assert!(
        !held_ids.contains(&read_id.as_str()),
        "confirmed read steer A must stay read across crash before RunFinished"
    );
    assert_eq!(
        fold.open_requests
            .iter()
            .filter(|r| r.kind == RequestKind::Resend)
            .count(),
        1
    );
}

#[tokio::test]
async fn an_accepted_steer_whose_outcome_is_lost_waits_for_resend_after_a_restart() {
    let keep = tempfile::tempdir().unwrap();
    let path = keep.path().to_path_buf();
    let id = flaky_first_generation(path.clone(), |t, fail_type| {
        Box::pin(async move {
            let id = start_user_thread(&t, "steer-lost", Some("go")).await;
            eventually("first input delivered", || first_input_delivered(&t, &id)).await;
            // The engine takes the steer, but its outcome cannot be written.
            *fail_type.lock().unwrap() = Some("input.delivered");
            let _ = t
                .host
                .command(send_frame(&id, "steer-lost-2", InputMode::Steer))
                .await;
            eventually("the engine took the steer", || steers_of(&t, &id) == 1).await;
            eventually("engine stopped", || shut_down(&t, &id)).await;
            assert_eq!(steers_of(&t, &id), 1);
            id
        })
    });
    let t = open_at(&path, None, FakeEngine::new(manual()), 2).await;
    // The restart settles the lost run: the steer is held and the person is asked.
    eventually("held for resend", || {
        t.host.store().fold(&id).is_some_and(|fold| {
            !fold.held_inputs.is_empty()
                && fold
                    .open_requests
                    .iter()
                    .any(|r| r.kind == RequestKind::Resend)
        })
    })
    .await;
    let fold = t.host.store().fold(&id).unwrap();
    assert!(fold.pending_steers.is_empty());
    let held: Vec<String> = fold
        .held_inputs
        .iter()
        .flat_map(|h| h.inputs.iter().map(|q| q.text.clone()))
        .collect();
    assert_eq!(
        held,
        vec!["steer-lost-2".to_owned()],
        "held for resend or drop"
    );
    assert!(
        fold.open_requests
            .iter()
            .any(|r| r.kind == RequestKind::Resend),
        "the person decides"
    );
    assert!(
        !t.fake
            .calls()
            .iter()
            .any(|c| matches!(c, FakeCall::Turn { .. } | FakeCall::Steer { .. })),
        "never delivered a second time by itself"
    );
    drop(keep);
}

fn mode_of(t: &T, id: &ThreadId) -> goat2_contracts::RuntimeMode {
    t.host.store().card(id).unwrap().engine.runtime_mode
}

fn start_frame(
    key: &str,
    kind: ThreadKind,
    bot_id: Option<&str>,
    parent: Option<&ThreadId>,
) -> ClientFrame {
    ClientFrame::StartThread {
        additional_workspace_roots: None,
        context_records: None,
        interaction_mode: None,
        attachments: None,
        machine: None,
        req_id: format!("r-{key}"),
        client_request_id: key.into(),
        kind,
        title: Some(key.into()),
        bot_id: bot_id.map(goat2_contracts::BotId::new),
        parent: parent.cloned(),
        side_chat_of: None,
        model_selection: Some(selection()),
        runtime_mode: None,
        cwd: Some("/tmp".into()),
        text: None,
        mode: None,
        workspace_strategy: None,
        project_id: None,
    }
}

async fn mcp_child(t: &T, parent: &ThreadId, key: &str) -> ThreadId {
    send(t, parent, key, "work", InputMode::Followup).await;
    eventually("parent running", || running(t, parent)).await;
    let me = caller(t, parent).await;
    let child = child_id(
        &t.host
            .mcp()
            .thread_start(
                &me,
                ThreadStartMcpInput {
                    capabilities: None,
                    interaction_mode: None,
                    task: key.into(),
                    ..thread_start_input("")
                },
            )
            .await,
    );
    assert!(t.fake.finish_turn(parent, "started"));
    eventually("parent idle", || !running(t, parent)).await;
    child
}

#[tokio::test]
async fn every_start_without_a_mode_is_full_access() {
    use goat2_contracts::RuntimeMode::FullAccess;
    let t = setup(manual()).await;
    let bot = main_bot(&t);
    assert_eq!(mode_of(&t, &bot), FullAccess, "the main bot");
    let member = t
        .host
        .command(ClientFrame::CreateBot {
            runtime_mode: None,
            machine: None,
            req_id: "r-fa-member".into(),
            client_request_id: "fa-member".into(),
            name: "Member".into(),
            purpose: "help".into(),
            face: goat2_contracts::BotFace {
                shape: "circle".into(),
                color: "blue".into(),
                goat: false,
                image_url: None,
                image_crop: None,
            },
            model_selection: selection(),
            approved_fallbacks: None,
            final_confirm: None,
        })
        .await
        .unwrap()
        .thread_id
        .unwrap();
    assert_eq!(
        mode_of(&t, &member),
        FullAccess,
        "a bot made with create_bot"
    );
    let user = start_user_thread(&t, "fa-user", None).await;
    assert_eq!(mode_of(&t, &user), FullAccess, "a person's thread");
    let bot_thread = t
        .host
        .command(start_frame("fa-bot", ThreadKind::Bot, Some("goat"), None))
        .await
        .unwrap()
        .thread_id
        .unwrap();
    assert_eq!(mode_of(&t, &bot_thread), FullAccess, "a bot thread");
    let ui_worker = t
        .host
        .command(start_frame(
            "fa-worker",
            ThreadKind::Worker,
            None,
            Some(&bot),
        ))
        .await
        .unwrap()
        .thread_id
        .unwrap();
    assert_eq!(
        mode_of(&t, &ui_worker),
        FullAccess,
        "a worker started from the UI"
    );
    let child = mcp_child(&t, &bot, "fa-mcp").await;
    assert_eq!(
        mode_of(&t, &child),
        FullAccess,
        "a child started by MCP thread.start"
    );
}

#[tokio::test]
async fn a_lowered_mode_stays_and_children_never_start_above_it() {
    use goat2_contracts::RuntimeMode::ApprovalRequired;
    let keep = tempfile::tempdir().unwrap();
    let path = keep.path().to_path_buf();
    let bot = first_generation(path.clone(), |t| {
        Box::pin(async move {
            let bot = main_bot(&t);
            t.host
                .command(ClientFrame::ChangeThread {
                    machine: None,
                    interaction_mode: None,
                    req_id: "r".into(),
                    client_request_id: "lower".into(),
                    thread_id: bot.clone(),
                    model_selection: None,
                    runtime_mode: Some(ApprovalRequired),
                    follow_up_mode: None,
                })
                .await
                .unwrap();
            assert_eq!(mode_of(&t, &bot), ApprovalRequired);
            let ui_worker = t
                .host
                .command(start_frame(
                    "low-worker",
                    ThreadKind::Worker,
                    None,
                    Some(&bot),
                ))
                .await
                .unwrap()
                .thread_id
                .unwrap();
            assert_eq!(
                mode_of(&t, &ui_worker),
                ApprovalRequired,
                "UI worker of a lowered parent"
            );
            let child = mcp_child(&t, &bot, "low-mcp").await;
            assert_eq!(
                mode_of(&t, &child),
                ApprovalRequired,
                "MCP child of a lowered parent"
            );
            bot
        })
    });
    let t = open_at(&path, None, FakeEngine::new(manual()), 2).await;
    assert_eq!(
        mode_of(&t, &bot),
        ApprovalRequired,
        "the lowered mode survives a restart"
    );
    drop(keep);
}
/// A process in its own group standing in for an engine's process tree (reaped by the caller).
#[cfg(unix)]
fn engine_group() -> i32 {
    use std::os::unix::process::CommandExt;
    let child = std::process::Command::new("sleep")
        .arg("60")
        .process_group(0)
        .spawn()
        .unwrap();
    let pid = child.id() as i32;
    // Reaped through waitpid on the pid.
    std::mem::forget(child);
    // The group exists before any shutdown budget is armed (spawn returns once the child runs
    // in its own group).
    // SAFETY: signal 0 only checks that our own child's group exists.
    assert_eq!(
        unsafe { libc::kill(-pid, 0) },
        0,
        "engine group {pid} started"
    );
    pid
}

/// Kills the stand-in groups when a test fails midway, so none outlives it; a passing test reaps
/// each one itself.
#[cfg(unix)]
struct KillGroupsOnPanic(Vec<i32>);

#[cfg(unix)]
impl Drop for KillGroupsOnPanic {
    fn drop(&mut self) {
        if std::thread::panicking() {
            for group in &self.0 {
                // SAFETY: ends our own stand-in process groups.
                unsafe {
                    libc::kill(-group, libc::SIGKILL);
                }
            }
        }
    }
}

/// Waits on our own child from a thread and reaps it: the instant it ended and whether a signal
/// ended it.
#[cfg(unix)]
fn watch_end(pid: i32) -> std::thread::JoinHandle<(std::time::Instant, bool)> {
    std::thread::spawn(move || {
        let mut status = 0;
        loop {
            // SAFETY: a blocking wait on our own child, reaped only here.
            let rc = unsafe { libc::waitpid(pid, &mut status, 0) };
            if rc == pid {
                return (std::time::Instant::now(), libc::WIFSIGNALED(status));
            }
            let err = std::io::Error::last_os_error();
            assert_eq!(
                err.raw_os_error(),
                Some(libc::EINTR),
                "waitpid {pid}: {err}"
            );
        }
    })
}

/// The end a `watch_end` thread saw, waiting (up to 10 s) for the child to end.
#[cfg(unix)]
async fn watched_end(
    pid: i32,
    watch: std::thread::JoinHandle<(std::time::Instant, bool)>,
) -> (std::time::Instant, bool) {
    let deadline = std::time::Instant::now() + Duration::from_secs(10);
    while !watch.is_finished() {
        assert!(
            std::time::Instant::now() < deadline,
            "engine group {pid} still running"
        );
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    watch.join().unwrap()
}

/// Asserts a stuck engine's group was killed by a signal after the shutdown budget ran out (never
/// earlier) and within a generous load allowance of it.
#[cfg(unix)]
async fn killed_after_the_budget(
    group: i32,
    watch: std::thread::JoinHandle<(std::time::Instant, bool)>,
    shutdown_started: std::time::Instant,
) {
    let budget = goat2_host::core::ENGINE_SHUTDOWN_BUDGET;
    let (ended, by_signal) = watched_end(group, watch).await;
    assert!(by_signal, "{group} ended by a signal");
    let after = ended.duration_since(shutdown_started);
    assert!(
        after >= budget,
        "{group} was given the whole budget before its kill, killed after {after:?}"
    );
    assert!(
        after < budget * 3,
        "{group} killed within the budget plus a load allowance, killed after {after:?}"
    );
}

/// Waits (up to 2 s) for our own child to end; true when a signal ended it.
#[cfg(unix)]
async fn reaped_by_signal(pid: i32) -> bool {
    let mut status = 0;
    let deadline = std::time::Instant::now() + Duration::from_secs(2);
    loop {
        // SAFETY: waits for our own child without blocking.
        let rc = unsafe { libc::waitpid(pid, &mut status, libc::WNOHANG) };
        if rc == pid {
            return libc::WIFSIGNALED(status);
        }
        assert!(
            std::time::Instant::now() < deadline,
            "engine group {pid} still running"
        );
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

/// True while our own child has not ended (it is not reaped by this check).
#[cfg(unix)]
fn still_running(pid: i32) -> bool {
    let mut status = 0;
    // SAFETY: a non-blocking wait on our own child.
    unsafe { libc::waitpid(pid, &mut status, libc::WNOHANG) == 0 }
}

// Lane R-L, final review cdfd3e8de3 finding 2: host shutdown ends every engine within one budget;
// an engine that does not stop has its process group killed, so none outlives the host. Final
// review a3d3d2f7ab: only those groups; an engine that stopped cleanly is never signalled.
#[cfg(unix)]
#[tokio::test]
async fn shutdown_kills_only_the_engines_that_do_not_stop_within_the_budget() {
    let t = setup_with(manual(), |_| {}).await;
    let mut groups = KillGroupsOnPanic(Vec::new());
    let mut stuck = Vec::new();
    for n in 0..3 {
        let id = start_user_thread(&t, &format!("stuck {n}"), Some("go")).await;
        eventually("running", || running(&t, &id)).await;
        let group = engine_group();
        groups.0.push(group);
        t.fake.set_pgid(&id, group);
        t.fake.hang_shutdown(&id);
        stuck.push(group);
    }
    let id = start_user_thread(&t, "responsive", Some("go")).await;
    eventually("running", || running(&t, &id)).await;
    let responsive = engine_group();
    groups.0.push(responsive);
    t.fake.set_pgid(&id, responsive);
    let watches: Vec<_> = stuck
        .iter()
        .map(|&group| (group, watch_end(group)))
        .collect();
    // Every engine runs before shutdown arms its budget. The kill is timed on its own: the
    // whole shutdown also runs bounded steps before and after the engine phase, so under load
    // its total gets a generous allowance.
    let started = std::time::Instant::now();
    t.host.shutdown().await;
    let took = started.elapsed();
    assert!(
        took < goat2_host::core::ENGINE_SHUTDOWN_BUDGET * 3,
        "shutdown took {took:?}"
    );
    for (group, watch) in watches {
        killed_after_the_budget(group, watch, started).await;
    }
    assert!(
        shut_down(&t, &id),
        "the responsive engine was asked to stop"
    );
    assert!(
        still_running(responsive),
        "the group of an engine that stopped cleanly is not signalled"
    );
    // SAFETY: ends our own stand-in process.
    unsafe {
        libc::kill(responsive, libc::SIGKILL);
    }
    reaped_by_signal(responsive).await;
}

// Lane R-L, final review a3d3d2f7ab finding 2: once shutdown began nothing launches an engine: a
// start requested meanwhile is acknowledged but its engine never starts.
#[tokio::test]
async fn a_start_requested_after_shutdown_began_never_launches_an_engine() {
    let t = setup_with(manual(), |_| {}).await;
    let held = start_user_thread(&t, "held", Some("go")).await;
    eventually("running", || running(&t, &held)).await;
    // Holds shutdown open (its budget) once it is under way.
    t.fake.hang_shutdown(&held);
    let host = t.host.clone();
    let shutdown = tokio::spawn(async move { host.shutdown().await });
    eventually("shutdown under way", || shut_down(&t, &held)).await;
    let late = start_user_thread(&t, "late", Some("go")).await;
    shutdown.await.unwrap();
    let starts: Vec<_> = t
        .fake
        .calls()
        .into_iter()
        .filter(|c| matches!(c, FakeCall::Start { thread_id, .. } if thread_id == &late))
        .collect();
    assert!(
        starts.is_empty(),
        "no engine started after shutdown began: {starts:?}"
    );
}

#[tokio::test]
async fn a_start_during_shutdown_replays_the_recorded_card() {
    let t = setup_with(manual(), |_| {}).await;
    let held = start_user_thread(&t, "held-dedupe", Some("go")).await;
    eventually("running", || running(&t, &held)).await;
    t.fake.hang_shutdown(&held);
    let host = t.host.clone();
    let shutdown = tokio::spawn(async move { host.shutdown().await });
    eventually("shutdown under way", || shut_down(&t, &held)).await;

    let first = start_user_thread(&t, "late-dedupe", Some("go")).await;
    let retry = start_user_thread(&t, "late-dedupe", Some("go")).await;
    assert_eq!(first, retry);
    assert!(t.host.store().card(&first).is_some());
    assert!(
        !t.fake
            .calls()
            .iter()
            .any(|call| matches!(call, FakeCall::Start { thread_id, .. } if thread_id == &first))
    );
    shutdown.await.unwrap();
}

// Lane R-L, final review a3d3d2f7ab finding 2: starts admitted before shutdown are inside it: one
// launching when shutdown begins is shut down when it finishes, one waiting for a start slot never
// launches, and shutdown returns within its budget.
#[tokio::test]
async fn shutdown_ends_starts_in_flight_and_those_waiting_for_a_slot() {
    let t = setup_with(manual(), |o| o.max_starts = 1).await;
    // Starts stay inside the engine until released: the first one is in flight when shutdown
    // begins, however loaded the machine is.
    t.fake.hold_starts(true);
    let launching = start_user_thread(&t, "launching", Some("go")).await;
    eventually("a start in flight", || t.fake.starts_in_flight() == 1).await;
    let waiting = start_user_thread(&t, "waiting", Some("go")).await;
    // The held start keeps the only slot: the second start is admitted (before the fence) and
    // waits for that slot.
    eventually("a start waiting for the slot", || {
        t.host.admitted_starts() == 2
    })
    .await;
    assert_eq!(t.fake.starts_in_flight(), 1, "only the held start launched");
    let started = std::time::Instant::now();
    // Order: shutdown's first poll sets its fence (before its first await) and parks on the
    // admitted starts; only then is the held start released. It finishes inside shutdown, sees
    // the fence and shuts its engine down, and the slot it frees goes to a start that sees the
    // fence too. Released before the fence, the waiting start would launch legitimately.
    let mut shutdown = std::pin::pin!(t.host.shutdown());
    assert!(
        poll_once(shutdown.as_mut()).await.is_pending(),
        "shutdown waits for the held start"
    );
    t.fake.hold_starts(false);
    shutdown.await;
    assert!(
        started.elapsed() < goat2_host::core::ENGINE_SHUTDOWN_BUDGET,
        "shutdown waited for the in-flight start only, took {:?}",
        started.elapsed()
    );
    let calls = t.fake.calls();
    assert!(
        calls
            .iter()
            .any(|c| matches!(c, FakeCall::Start { thread_id, .. } if thread_id == &launching)),
        "the start in flight finished launching"
    );
    assert!(
        shut_down(&t, &launching),
        "and its engine was shut down before shutdown returned"
    );
    assert!(
        !calls
            .iter()
            .any(|c| matches!(c, FakeCall::Start { thread_id, .. } if thread_id == &waiting)),
        "the start waiting for a slot never launched"
    );
    assert_eq!(
        t.fake.max_concurrent_starts(),
        1,
        "one launch at a time throughout"
    );
}

// Lane R-L, final review a3d3d2f7ab finding 2: an engine that finishes launching during shutdown
// and then does not stop is under the same budget: its process group is killed.
#[cfg(unix)]
#[tokio::test]
async fn an_engine_launched_during_shutdown_that_does_not_stop_is_killed() {
    let t = setup_with(manual(), |_| {}).await;
    t.fake.hold_starts(true);
    let id = start_user_thread(&t, "launching", Some("go")).await;
    let group = engine_group();
    let _groups = KillGroupsOnPanic(vec![group]);
    t.fake.set_pgid(&id, group);
    t.fake.hang_shutdown(&id);
    eventually("a start in flight", || t.fake.starts_in_flight() == 1).await;
    let watch = watch_end(group);
    let started = std::time::Instant::now();
    // Released only once shutdown's fence is set (its first poll): the engine launches during
    // shutdown.
    let mut shutdown = std::pin::pin!(t.host.shutdown());
    assert!(
        poll_once(shutdown.as_mut()).await.is_pending(),
        "shutdown waits for the held start"
    );
    t.fake.hold_starts(false);
    shutdown.await;
    let took = started.elapsed();
    assert!(
        took < goat2_host::core::ENGINE_SHUTDOWN_BUDGET * 3,
        "shutdown took {took:?}"
    );
    assert!(shut_down(&t, &id), "the late engine was asked to stop");
    killed_after_the_budget(group, watch, started).await;
}

#[tokio::test]
async fn a_failed_engine_start_records_its_reason_once() {
    let t = setup(FakeScript {
        fail_start: Some("transport down".into()),
        ..manual()
    })
    .await;
    let id = start_user_thread(&t, "reason-once", Some("hi")).await;
    eventually("the run finished", || count(&t, &id, "run.finished") == 1).await;
    let reason = events(&t, &id)
        .into_iter()
        .find_map(|e| match e {
            LogEvent::RunFinished(f) => f.reason,
            _ => None,
        })
        .unwrap();
    assert_eq!(reason, "engine start failed: transport down");
}

/// A StartThread with the given cwd (otherwise as [start_user_thread]).
async fn start_thread_in(
    t: &T,
    key: &str,
    cwd: &str,
    text: Option<&str>,
) -> Result<ThreadId, goat2_host::api::CommandError> {
    let value = t
        .host
        .command(ClientFrame::StartThread {
            additional_workspace_roots: None,
            context_records: None,
            interaction_mode: None,
            attachments: None,
            machine: None,
            req_id: format!("r-{key}"),
            client_request_id: key.into(),
            kind: ThreadKind::User,
            title: Some(key.into()),
            bot_id: None,
            parent: None,
            side_chat_of: None,
            model_selection: Some(selection()),
            runtime_mode: None,
            cwd: Some(cwd.into()),
            text: text.map(str::to_owned),
            mode: None,
            workspace_strategy: None,
            project_id: None,
        })
        .await?;
    Ok(value.thread_id.unwrap())
}

// goat2_engine_spawn_path: a cwd written with ~ is this host's home (v1 expandHomePath); stored
// literally, the engine spawn's chdir failed as "spawn codex: No such file or directory".
#[tokio::test]
async fn a_start_cwd_with_tilde_runs_in_this_hosts_home() {
    let t = setup(manual()).await;
    let id = start_thread_in(&t, "tilde-cwd", "~/Developer/goat2_review", None)
        .await
        .unwrap();
    let home = std::env::var_os("HOME")
        .filter(|h| !h.is_empty())
        .or_else(|| std::env::var_os("USERPROFILE"))
        .expect("a home folder");
    let expected = std::path::Path::new(&home).join("Developer/goat2_review");
    let card = t.host.store().card(&id).unwrap();
    assert_eq!(card.engine.cwd, expected.to_str().unwrap());
    assert_eq!(card.resolved_cwd(), expected.to_str().unwrap());
}

#[tokio::test]
async fn an_mcp_call_right_after_the_engine_starts_its_turn_is_accepted() {
    // The engine starts its turn and the agent calls GOAT at once, while start_turn has not
    // answered the host yet (lane D: Part 1 criterion 5, fake codex calls ~1 ms after
    // turn/started). One call, no retry.
    let t = setup(FakeScript {
        // The early-publish path (an engine without TurnStarted); the gate tests are below (a_call_ahead_of_turn_started...).
        reports_turn_started: false,
        ..manual()
    })
    .await;
    let bot = main_bot(&t);
    t.fake.hold_turn_starts(&bot, true);
    send(&t, &bot, "early-mcp", "work", InputMode::Followup).await;
    eventually("start_turn is in flight", || {
        t.fake.turn_starts_in_flight(&bot) == 1
    })
    .await;
    let token = t
        .fake
        .calls()
        .into_iter()
        .rev()
        .find_map(|c| match c {
            FakeCall::Start {
                thread_id,
                mcp_token,
                ..
            } if thread_id == bot => Some(mcp_token),
            _ => None,
        })
        .unwrap();
    let grant = t.host.mcp().grant(&token).expect("token valid");
    let me = t
        .host
        .mcp()
        .caller(&grant)
        .await
        .expect("the run is published before start_turn answers");
    assert_eq!(
        t.fake.turn_starts_in_flight(&bot),
        1,
        "start_turn has not answered"
    );
    assert_eq!(
        Some(me.run_id.clone()),
        t.host.store().fold(&bot).unwrap().active_run_id
    );
    let child = child_id(
        &t.host
            .mcp()
            .thread_start(
                &me,
                ThreadStartMcpInput {
                    capabilities: None,
                    interaction_mode: None,
                    task: "early".into(),
                    ..thread_start_input("")
                },
            )
            .await,
    );
    assert_eq!(
        t.host
            .store()
            .card(&child)
            .unwrap()
            .parent
            .unwrap()
            .thread_id,
        bot
    );
}

#[tokio::test]
async fn a_declined_start_stops_the_wait_children_an_agent_started_meanwhile() {
    // The run is published for MCP before start_turn answers; if the engine then declines, a
    // child the agent started in wait mode during that window must stop with the run.
    let t = setup(FakeScript {
        // The early-publish path (an engine without TurnStarted); the gate tests are below (a_call_ahead_of_turn_started...).
        reports_turn_started: false,
        ..manual()
    })
    .await;
    let bot = main_bot(&t);
    t.fake.push_turn_result(
        &bot,
        goat2_host::engine::TurnStartResult::Declined {
            reason: "busy".into(),
        },
    );
    t.fake.hold_turn_starts(&bot, true);
    send(&t, &bot, "declined-window", "work", InputMode::Followup).await;
    eventually("start_turn is in flight", || {
        t.fake.turn_starts_in_flight(&bot) == 1
    })
    .await;
    let me = caller(&t, &bot).await;
    let host = t.host.clone();
    tokio::spawn(async move {
        host.mcp()
            .thread_start(
                &me,
                ThreadStartMcpInput {
                    capabilities: None,
                    interaction_mode: None,
                    task: "waited".into(),
                    mode: Some(StartMode::Wait),
                    ..thread_start_input("")
                },
            )
            .await
    });
    let child = || {
        t.host
            .store()
            .cards()
            .into_iter()
            .find(|c| c.parent.as_ref().is_some_and(|p| p.thread_id == bot))
            .map(|c| c.id)
    };
    eventually("the child started", || child().is_some()).await;
    let child = child().unwrap();
    eventually("the child is running", || running(&t, &child)).await;
    t.fake.hold_turn_starts(&bot, false);
    eventually("the bot's start was declined", || {
        resend_open(&t, &bot).is_some()
    })
    .await;
    eventually("the child stopped with the declined run", || {
        !running(&t, &child)
    })
    .await;
}

#[tokio::test]
async fn a_declined_start_after_an_agent_asked_in_the_window_keeps_the_input() {
    // An agent's request in the start window counts as reaching the engine for the store; the
    // declined start must still hold the person's input for resend or drop, never drop it.
    let t = setup(FakeScript {
        // The early-publish path (an engine without TurnStarted); the gate tests are below (a_call_ahead_of_turn_started...).
        reports_turn_started: false,
        ..manual()
    })
    .await;
    let bot = main_bot(&t);
    t.fake.push_turn_result(
        &bot,
        goat2_host::engine::TurnStartResult::Declined {
            reason: "busy".into(),
        },
    );
    t.fake.hold_turn_starts(&bot, true);
    send(&t, &bot, "asked-window", "work", InputMode::Followup).await;
    eventually("start_turn is in flight", || {
        t.fake.turn_starts_in_flight(&bot) == 1
    })
    .await;
    let me = caller(&t, &bot).await;
    let asked = t
        .host
        .mcp()
        .request_ask(
            &me,
            goat2_host::api::RequestAskArgs {
                kind: goat2_host::api::AskKind::Question,
                summary: "Which branch?".into(),
                detail: None,
                options: Vec::new(),
                recommended: None,
                questions: Vec::new(),
                expires_at: None,
                non_blocking: None,
                client_request_id: None,
            },
        )
        .await;
    assert!(
        matches!(asked, SurfaceResult::NeedsHuman { .. }),
        "{asked:?}"
    );
    t.fake.hold_turn_starts(&bot, false);
    eventually("the start was declined", || resend_open(&t, &bot).is_some()).await;
    assert_eq!(
        held_texts(&t, &bot),
        vec!["work".to_owned()],
        "held for resend or drop"
    );
}

#[tokio::test]
async fn an_unknown_start_after_an_agent_asked_in_the_window_keeps_the_input() {
    let t = setup(FakeScript {
        // The early-publish path (an engine without TurnStarted); the gate tests are below (a_call_ahead_of_turn_started...).
        reports_turn_started: false,
        ..manual()
    })
    .await;
    let bot = main_bot(&t);
    t.fake.push_turn_result(
        &bot,
        goat2_host::engine::TurnStartResult::Unknown {
            reason: "no answer".into(),
        },
    );
    t.fake.hold_turn_starts(&bot, true);
    send(&t, &bot, "unknown-window", "work", InputMode::Followup).await;
    eventually("start_turn is in flight", || {
        t.fake.turn_starts_in_flight(&bot) == 1
    })
    .await;
    let me = caller(&t, &bot).await;
    let asked = t
        .host
        .mcp()
        .request_ask(
            &me,
            goat2_host::api::RequestAskArgs {
                kind: goat2_host::api::AskKind::Question,
                summary: "Which branch?".into(),
                detail: None,
                options: Vec::new(),
                recommended: None,
                questions: Vec::new(),
                expires_at: None,
                non_blocking: None,
                client_request_id: None,
            },
        )
        .await;
    assert!(
        matches!(asked, SurfaceResult::NeedsHuman { .. }),
        "{asked:?}"
    );
    t.fake.hold_turn_starts(&bot, false);
    eventually("the start answer was lost", || {
        resend_open(&t, &bot).is_some()
    })
    .await;
    assert_eq!(
        held_texts(&t, &bot),
        vec!["work".to_owned()],
        "held for resend or drop"
    );
}

#[tokio::test]
async fn an_agent_ask_in_the_start_window_then_a_crash_keeps_the_input() {
    // Lane A: the ask opens runless, so restart settlement sees no evidence that the run reached
    // the engine and holds its input for resend or drop.
    let keep = tempfile::tempdir().unwrap();
    let path = keep.path().to_path_buf();
    let bot = first_generation(path.clone(), |t| {
        Box::pin(async move {
            t.fake.set_script(FakeScript {
                turn_start_ms: 5000,
                // The early-publish path (an engine without TurnStarted); the gate tests are below (a_call_ahead_of_turn_started...).
                reports_turn_started: false,
                ..manual()
            });
            let bot = main_bot(&t);
            send(&t, &bot, "crash-window", "work", InputMode::Followup).await;
            eventually("the engine process started", || {
                t.fake
                    .calls()
                    .iter()
                    .any(|c| matches!(c, FakeCall::Start { thread_id, .. } if thread_id == &bot))
            })
            .await;
            let me = caller(&t, &bot).await;
            let asked = t
                .host
                .mcp()
                .request_ask(
                    &me,
                    goat2_host::api::RequestAskArgs {
                        kind: goat2_host::api::AskKind::Question,
                        summary: "Which branch?".into(),
                        detail: None,
                        options: Vec::new(),
                        recommended: None,
                        questions: Vec::new(),
                        expires_at: None,
                        non_blocking: None,
                        client_request_id: None,
                    },
                )
                .await;
            assert!(
                matches!(asked, SurfaceResult::NeedsHuman { .. }),
                "{asked:?}"
            );
            bot
        })
    });
    let t = open_at(&path, None, FakeEngine::new(manual()), 2).await;
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert_eq!(
        held_texts(&t, &bot),
        vec!["work".to_owned()],
        "held for resend or drop"
    );
    assert!(resend_open(&t, &bot).is_some());
    let fold = t.host.store().fold(&bot).unwrap();
    assert!(
        fold.open_requests
            .iter()
            .any(|r| r.kind == RequestKind::Question && r.run_id.is_none()),
        "the agent's question is still open"
    );
}

/// `handoff_take_over` validates thread, open request, and kind (failing closed), yields active
/// agent control for the thread while keeping the handoff request open, returns the structured
/// takeover result, remains repeatable with the same `clientRequestId`, and reserves the key
/// against conflicts.
#[tokio::test]
async fn handoff_take_over_checks_the_request_and_yields_control() {
    let t = setup(manual()).await;
    let id = start_user_thread(&t, "handoff", None).await;
    let open =
        |request_id: &str, kind: RequestKind, handoff: Option<goat2_contracts::RequestHandoff>| {
            LogEvent::RequestOpened(goat2_contracts::RequestOpened {
                response_mode: None,
                restart_questions: None,
                resumed_after_restart: None,
                computer_use_app: None,
                opened_at: None,
                request_id: request_id.into(),
                run_id: None,
                item_id: None,
                kind,
                summary: "Finish a step in Sign in".into(),
                context: None,
                options: None,
                recommended: None,
                item: None,
                origin: Some(goat2_contracts::RequestOrigin::Agent),
                expires_at: None,
                secret: None,
                handoff,
                code_cell_approval: None,
            })
        };
    let card: goat2_contracts::RequestHandoff = serde_json::from_value(serde_json::json!({
        "target": {"kind": "browser", "tabId": "tab-1"},
        "title": "Finish a step in Sign in",
        "location": "The agent's browser tab on this environment.",
    }))
    .unwrap();
    t.host
        .store()
        .append(
            &id,
            vec![
                open("handoff:1", RequestKind::Handoff, Some(card.clone())),
                open("question:1", RequestKind::Question, None),
            ],
        )
        .unwrap();
    let take = |thread_id: ThreadId, request_id: &str, key: &str| ClientFrame::HandoffTakeOver {
        req_id: "r".into(),
        client_request_id: key.into(),
        thread_id,
        request_id: request_id.into(),
        machine: None,
    };
    let reason = |frame| async { t.host.command(frame).await.unwrap_err().reason };
    assert_eq!(
        reason(take("missing".into(), "handoff:1", "k1")).await,
        "thread_not_found"
    );
    assert_eq!(
        reason(take(id.clone(), "handoff:9", "k2")).await,
        "request_not_found"
    );
    assert_eq!(
        reason(take(id.clone(), "question:1", "k3")).await,
        "invalid_request"
    );
    let took = t
        .host
        .command(take(id.clone(), "handoff:1", "k4"))
        .await
        .expect("open handoff should take over cleanly");
    assert_eq!(
        took.handoff_take_over,
        Some(Box::new(goat2_contracts::HandoffTakeOverResult {
            request_id: "handoff:1".into(),
            target: Some(card.target.clone()),
            taken_over: true,
        }))
    );
    assert!(took.deduped.is_none());
    // Nothing was written to the thread log: the open handoff stays open until resolved.
    assert_eq!(count(&t, &id, "request.resolved"), 0);
    // Repeatable & not deduped: the same clientRequestId runs afresh while open, and fails closed
    // once the request closes.
    let repeated = t
        .host
        .command(take(id.clone(), "handoff:1", "k4"))
        .await
        .expect("repeat while still open succeeds afresh");
    assert!(repeated.deduped.is_none());
    assert_eq!(repeated.handoff_take_over, took.handoff_take_over);
    // Naming a disconnected remote machine fails closed (never falls back to local thread).
    let remote_err = t
        .host
        .command(ClientFrame::HandoffTakeOver {
            req_id: "r".into(),
            client_request_id: "k-remote".into(),
            thread_id: id.clone(),
            request_id: "handoff:1".into(),
            machine: Some(goat2_contracts::MachineRef {
                node_id: "disconnected-peer".into(),
                name: "Disconnected Peer".into(),
            }),
        })
        .await
        .unwrap_err();
    assert_eq!(
        remote_err.reason, "peer_unreachable",
        "disconnected remote machine must fail closed with peer_unreachable: {remote_err:?}"
    );
    t.host
        .store()
        .append(
            &id,
            vec![LogEvent::RequestResolved(
                goat2_contracts::RequestResolved {
                    request_id: "handoff:1".into(),
                    outcome: RequestOutcome::Accept,
                    option_id: None,
                    text: None,
                    answers: None,
                },
            )],
        )
        .unwrap();
    assert_eq!(
        reason(take(id.clone(), "handoff:1", "k4")).await,
        "request_not_found"
    );
    // The key is still reserved with the take over's arguments: another command reusing it is a
    // conflict, in either order.
    let other = |key: &str| ClientFrame::UnsettleThread {
        machine: None,
        req_id: "r".into(),
        client_request_id: key.into(),
        thread_id: id.clone(),
    };
    assert_eq!(reason(other("k4")).await, "idempotency_conflict");
    // unsettle_thread runs since P5-T wired the C5-2c frames to Host::organize (it was
    // not_available when this test was written); either way it records k5 with its own arguments.
    assert!(t.host.command(other("k5")).await.is_ok());
    assert_eq!(
        reason(take(id.clone(), "handoff:1", "k5")).await,
        "idempotency_conflict"
    );
}

/// Lane C round 3: repeating a take over at the dedupe cache's capacity (4,096) never evicts it,
/// so an unrelated command's retry still gets its cached reply.
#[tokio::test]
async fn a_take_over_repeat_at_capacity_keeps_other_cached_replies() {
    let t = setup(manual()).await;
    let id = start_user_thread(&t, "handoff-cap", None).await;
    let pin: ClientFrame = serde_json::from_value(serde_json::json!({
        "type": "pin_thread", "reqId": "r", "clientRequestId": "keep", "threadId": id, "orderKey": "a0"
    }))
    .unwrap();
    assert!(t.host.command(pin.clone()).await.unwrap().deduped.is_none());
    let take = ClientFrame::HandoffTakeOver {
        req_id: "r".into(),
        client_request_id: "take".into(),
        thread_id: id.clone(),
        request_id: "handoff:none".into(),
        machine: None,
    };
    let _ = t.host.command(take.clone()).await;
    // The start, the pin and the take over hold three entries; fill to exactly 4,096.
    for n in 0..4093 {
        let _ = t
            .host
            .command(ClientFrame::UnsettleThread {
                machine: None,
                req_id: "r".into(),
                client_request_id: format!("fill-{n}"),
                thread_id: id.clone(),
            })
            .await;
    }
    let _ = t.host.command(take).await;
    assert_eq!(
        t.host.command(pin).await.unwrap().deduped,
        Some(true),
        "the pin's cached reply survived the repeat"
    );
}
/// The engine-process MCP token of the thread's latest start (fake engine).
fn latest_token(t: &T, id: &ThreadId) -> String {
    t.fake
        .calls()
        .into_iter()
        .rev()
        .find_map(|c| match c {
            FakeCall::Start {
                thread_id,
                mcp_token,
                ..
            } if &thread_id == id => Some(mcp_token),
            _ => None,
        })
        .unwrap()
}

async fn turn_recorded(t: &T, id: &ThreadId) {
    eventually("the engine recorded the turn", || {
        t.fake
            .calls()
            .iter()
            .any(|c| matches!(c, FakeCall::Turn { thread_id, .. } if thread_id == id))
    })
    .await;
}

/// One GOAT call is parked on the thread's start gate, which is still waiting (an observed
/// event: the waiting call holds the gate's only receiver).
async fn held_at_gate(t: &T, id: &ThreadId) {
    eventually("a GOAT call waits on the start gate", || {
        t.host.start_gate_probe(id) == Some((GateState::Waiting, 1))
    })
    .await;
}

/// A host whose start gate holds a call far longer than any test step takes, for tests where
/// the hold bound is not what they check (so a slow machine never reaches it by accident).
async fn setup_long_hold(script: FakeScript) -> T {
    setup_with(script, |o| o.turn_started_hold = WAIT).await
}

#[tokio::test]
async fn a_call_ahead_of_turn_started_waits_and_is_bound_to_the_run() {
    // E-RACE: on an engine that reports TurnStarted, a GOAT call that races ahead of the event
    // waits for it and then counts for the run the event names.
    let t = setup_long_hold(manual()).await;
    let bot = main_bot(&t);
    t.fake.hold_turn_started(&bot, true);
    send(&t, &bot, "bind", "work", InputMode::Followup).await;
    turn_recorded(&t, &bot).await;
    let grant = t.host.mcp().grant(&latest_token(&t, &bot)).unwrap();
    let host = t.host.clone();
    let call = tokio::spawn(async move { host.mcp().caller(&grant).await });
    held_at_gate(&t, &bot).await;
    assert!(!call.is_finished(), "held until TurnStarted");
    t.fake.hold_turn_started(&bot, false);
    let me = call.await.unwrap().expect("bound once TurnStarted arrives");
    assert_eq!(
        Some(me.run_id),
        t.host.store().fold(&bot).unwrap().active_run_id
    );
}

#[tokio::test]
async fn a_call_waiting_for_a_start_the_engine_declines_is_refused() {
    let t = setup_long_hold(manual()).await;
    let bot = main_bot(&t);
    t.fake.push_turn_result(
        &bot,
        goat2_host::engine::TurnStartResult::Declined {
            reason: "busy".into(),
        },
    );
    t.fake.hold_turn_starts(&bot, true);
    send(&t, &bot, "declined", "work", InputMode::Followup).await;
    eventually("start_turn is in flight", || {
        t.fake.turn_starts_in_flight(&bot) == 1
    })
    .await;
    let grant = t.host.mcp().grant(&latest_token(&t, &bot)).unwrap();
    let host = t.host.clone();
    let call = tokio::spawn(async move { host.mcp().caller(&grant).await });
    held_at_gate(&t, &bot).await;
    assert!(!call.is_finished(), "held while the start is in flight");
    let released = Instant::now();
    t.fake.hold_turn_starts(&bot, false);
    let refused = call.await.unwrap().unwrap_err();
    assert_eq!(refused.reason, "no_active_run");
    // The hold bound is WAIT (30 s) here: an answer this soon after the decline is the decline.
    assert!(
        released.elapsed() < Duration::from_millis(1500),
        "refused at the decline, not at the hold bound"
    );
}

#[tokio::test]
async fn a_call_early_in_a_long_start_guard_is_refused_and_a_later_one_is_bound() {
    // A call from an older turn the driver is still waiting out (here: TurnStarted held past the
    // 2 s hold) does not count for the new run.
    let t = setup(manual()).await;
    let bot = main_bot(&t);
    t.fake.hold_turn_started(&bot, true);
    send(&t, &bot, "guard", "work", InputMode::Followup).await;
    turn_recorded(&t, &bot).await;
    let grant = t.host.mcp().grant(&latest_token(&t, &bot)).unwrap();
    let asked = Instant::now();
    let refused = t.host.mcp().caller(&grant).await.unwrap_err();
    assert_eq!(refused.reason, "no_active_run");
    assert!(
        asked.elapsed() >= t.host.options().turn_started_hold,
        "refused at the hold bound"
    );
    // Then the engine reports the turn: a later call counts for the run.
    t.fake.hold_turn_started(&bot, false);
    eventually("TurnStarted bound the run", || {
        matches!(t.host.start_gate_probe(&bot), Some((GateState::Bound, _)))
    })
    .await;
    let me = t
        .host
        .mcp()
        .caller(&grant)
        .await
        .expect("bound after TurnStarted");
    assert_eq!(
        Some(me.run_id),
        t.host.store().fold(&bot).unwrap().active_run_id
    );
}

#[tokio::test]
async fn a_turn_that_finishes_without_turn_started_refuses_the_waiting_call() {
    let t = setup_long_hold(FakeScript {
        skip_turn_started: true,
        ..manual()
    })
    .await;
    let bot = main_bot(&t);
    send(&t, &bot, "never-ran", "work", InputMode::Followup).await;
    turn_recorded(&t, &bot).await;
    let grant = t.host.mcp().grant(&latest_token(&t, &bot)).unwrap();
    let host = t.host.clone();
    let call = tokio::spawn(async move { host.mcp().caller(&grant).await });
    held_at_gate(&t, &bot).await;
    assert!(!call.is_finished());
    let finished = Instant::now();
    assert!(t.fake.finish_turn(&bot, "stopped before it ran"));
    let refused = call.await.unwrap().unwrap_err();
    assert_eq!(refused.reason, "no_active_run");
    assert!(
        finished.elapsed() < Duration::from_millis(1500),
        "refused when the turn finished, not at the hold bound"
    );
}

#[tokio::test]
async fn turn_started_before_the_answer_binds_a_call_while_start_turn_is_in_flight() {
    // Codex's usual order: TurnStarted arrives while start_turn has not answered yet.
    let t = setup_long_hold(manual()).await;
    let bot = main_bot(&t);
    t.fake.hold_turn_starts(&bot, true);
    send(&t, &bot, "in-flight", "work", InputMode::Followup).await;
    eventually("start_turn is in flight", || {
        t.fake.turn_starts_in_flight(&bot) == 1
    })
    .await;
    let grant = t.host.mcp().grant(&latest_token(&t, &bot)).unwrap();
    let me = t
        .host
        .mcp()
        .caller(&grant)
        .await
        .expect("bound by the early TurnStarted");
    assert_eq!(
        t.fake.turn_starts_in_flight(&bot),
        1,
        "bound before the answer"
    );
    t.fake.hold_turn_starts(&bot, false);
    eventually("the start was accepted", || {
        events(&t, &bot)
            .iter()
            .any(|e| matches!(e, LogEvent::RunAccepted(a) if a.run_id == me.run_id))
    })
    .await;
    let again = t
        .host
        .mcp()
        .caller(&grant)
        .await
        .expect("still bound after Accepted");
    assert_eq!(me.run_id, again.run_id);
    assert_eq!(
        Some(me.run_id),
        t.host.store().fold(&bot).unwrap().active_run_id
    );
}

#[tokio::test]
async fn a_turn_started_for_another_run_binds_nothing() {
    let t = setup_long_hold(manual()).await;
    let bot = main_bot(&t);
    t.fake.hold_turn_started(&bot, true);
    send(&t, &bot, "stray", "work", InputMode::Followup).await;
    turn_recorded(&t, &bot).await;
    let grant = t.host.mcp().grant(&latest_token(&t, &bot)).unwrap();
    let host = t.host.clone();
    let call = tokio::spawn(async move { host.mcp().caller(&grant).await });
    held_at_gate(&t, &bot).await;
    assert!(t.fake.emit(
        &bot,
        goat2_host::engine::EngineEvent::TurnStarted {
            run_id: goat2_contracts::RunId::new("run_not_this_one"),
            turn: goat2_contracts::EngineTurnRef {
                driver: goat2_contracts::EngineDriver::Codex,
                id: "native".into(),
            },
        }
    ));
    // Barrier: the event forwarder handles events in order (it binds a TurnStarted before
    // passing it on), so once this later item is in the log the stray TurnStarted was handled.
    let turn = t.fake.active_turn(&bot).expect("the turn runs");
    assert!(t.fake.emit(
        &bot,
        goat2_host::engine::EngineEvent::ItemCompleted {
            turn_id: turn.clone(),
            item: Box::new(goat2_host::engine::fake::assistant_item(
                &bot,
                &"stray-barrier".into(),
                &turn,
                "after the stray TurnStarted",
            )),
            locator: None,
        }
    ));
    eventually("the event after the stray one was handled", || {
        item_run(&t, &bot, "stray-barrier").is_some()
    })
    .await;
    assert_eq!(
        t.host.start_gate_probe(&bot),
        Some((GateState::Waiting, 1)),
        "a stray TurnStarted does not bind the run"
    );
    assert!(
        !call.is_finished(),
        "a stray TurnStarted does not bind the run"
    );
    // The real TurnStarted follows the stray one on the same event stream.
    t.fake.hold_turn_started(&bot, false);
    let me = call.await.unwrap().expect("the real TurnStarted binds it");
    assert_eq!(
        Some(me.run_id),
        t.host.store().fold(&bot).unwrap().active_run_id
    );
}

#[tokio::test]
async fn a_continuation_start_on_an_engine_that_reports_turn_started_binds_at_once() {
    // The TurnStarted promise covers start_turn only: a continuation run publishes early.
    let t = setup(manual()).await;
    let bot = main_bot(&t);
    send(&t, &bot, "first", "work", InputMode::Followup).await;
    turn_recorded(&t, &bot).await;
    assert!(t.fake.finish_turn(&bot, "done"));
    eventually("idle", || !running(&t, &bot)).await;
    t.fake.hold_turn_starts(&bot, true);
    assert!(t.fake.emit(
        &bot,
        goat2_host::engine::EngineEvent::ContinuationRequested {
            key: "wake-1".into(),
            text: "background work finished".into(),
        }
    ));
    eventually("the continuation start is in flight", || {
        t.fake.turn_starts_in_flight(&bot) == 1
    })
    .await;
    let grant = t.host.mcp().grant(&latest_token(&t, &bot)).unwrap();
    t.host
        .mcp()
        .caller(&grant)
        .await
        .expect("published when the continuation starts");
    assert_eq!(
        t.fake.turn_starts_in_flight(&bot),
        1,
        "published before the continuation start answered"
    );
    assert_eq!(t.host.start_gate_probe(&bot), None, "no gate for it");
    t.fake.hold_turn_starts(&bot, false);
    eventually("the continuation started", || {
        t.fake
            .calls()
            .iter()
            .any(|c| matches!(c, FakeCall::Continuation { .. }))
    })
    .await;
}

/// Lane D parity P1: an engine approval carries its card with status Waiting; the host logs the
/// card before request.opened, so the store must take it (lane A dfef1d9) or the thread is
/// fenced and the turn can never finish.
#[tokio::test]
async fn an_engine_approval_with_a_waiting_card_opens_a_request_and_the_run_finishes() {
    let t = setup(manual()).await;
    let id = start_user_thread(&t, "approval", Some("go")).await;
    eventually("running", || running(&t, &id)).await;
    let turn_id = t.fake.active_turn(&id).unwrap();
    let card = goat2_contracts::TurnItem {
        id: goat2_contracts::ItemId::new("approval:codex:1:0"),
        thread_id: id.clone(),
        run_id: None,
        provider_thread_id: None,
        provider_turn_id: Some(turn_id.clone()),
        native_item_ref: None,
        parent_item_id: None,
        ordinal: 0,
        status: goat2_contracts::TurnItemStatus::Waiting,
        title: Some("Run a command".into()),
        started_at: None,
        completed_at: None,
        updated_at: "2026-11-29T00:00:00.000Z".into(),
        body: goat2_contracts::TurnItemBody::ApprovalRequest {
            request_id: goat2_contracts::RequestId::new("approval-1"),
            request_kind: goat2_contracts::ProviderRequestKind::Command,
            prompt: Some("ls".into()),
            reason: None,
            options: None,
            exact: false,
        },
    };
    assert!(t.fake.emit(
        &id,
        goat2_host::engine::EngineEvent::RequestOpened {
            turn_id: turn_id.clone(),
            key: "approval-key".into(),
            item_id: Some(card.id.clone()),
            kind: RequestKind::Approval,
            summary: "Run ls?".into(),
            item: Some(Box::new(card)),
        },
    ));
    eventually("request open", || {
        t.host
            .store()
            .fold(&id)
            .unwrap()
            .open_requests
            .iter()
            .any(|r| r.kind == RequestKind::Approval)
    })
    .await;
    assert!(running(&t, &id), "the thread was not fenced");
    let request_id = t.host.store().fold(&id).unwrap().open_requests[0]
        .request_id
        .clone();
    t.host
        .command(ClientFrame::ResolveRequest {
            machine: None,
            req_id: "r".into(),
            client_request_id: "approve".into(),
            thread_id: id.clone(),
            request_id,
            outcome: RequestOutcome::Accept,
            text: None,
            answers: None,
            option_id: None,
        })
        .await
        .unwrap();
    eventually("the engine got the answer", || {
        t.fake.calls().iter().any(|c| {
            matches!(c, FakeCall::Answer { thread_id, key, .. } if thread_id == &id && key == "approval-key")
        })
    })
    .await;
    assert!(t.fake.finish_turn(&id, "done"));
    eventually("the run finished", || {
        t.host.store().fold(&id).unwrap().active_run_id.is_none()
    })
    .await;
    assert_eq!(count(&t, &id, "run.finished"), 1);
}

/// The process starts of one thread, in order: (resume, process_generation).
fn starts_of(t: &T, id: &ThreadId) -> Vec<(Option<String>, u64)> {
    t.fake
        .calls()
        .into_iter()
        .filter_map(|c| match c {
            FakeCall::Start {
                thread_id,
                resume,
                process_generation,
                ..
            } if &thread_id == id => Some((resume, process_generation)),
            _ => None,
        })
        .collect()
}

fn shutdowns_of(t: &T, id: &ThreadId) -> usize {
    t.fake
        .calls()
        .iter()
        .filter(|c| matches!(c, FakeCall::Shutdown { thread_id } if thread_id == id))
        .count()
}

/// Finish the running turn and wait until the thread is idle again.
async fn finish_and_idle(t: &T, id: &ThreadId) {
    assert!(t.fake.finish_turn(id, "done"));
    eventually("idle", || {
        !running(t, id) && t.host.store().fold(id).unwrap().active_run_id.is_none()
    })
    .await;
}

#[tokio::test]
async fn a_stale_program_restarts_an_idle_session_with_resume_before_the_next_turn() {
    let t = setup(manual()).await;
    let id = idle_with_session(&t, "stale").await;
    let first = starts_of(&t, &id);
    assert_eq!(first.len(), 1, "{first:?}");
    let native = t.host.store().card(&id).unwrap().engine_ref.unwrap().id;
    t.fake.set_program_status(&id, ProgramStatus::Stale);
    send(&t, &id, "stale-2", "again", InputMode::Steer).await;
    eventually("second turn running", || {
        turns(&t, &id).len() == 2 && running(&t, &id)
    })
    .await;
    let starts = starts_of(&t, &id);
    assert_eq!(starts.len(), 2, "{starts:?}");
    assert_eq!(
        starts[1].0.as_deref(),
        Some(native.as_str()),
        "resumes the engine thread"
    );
    assert!(
        starts[1].1 > first[0].1,
        "a new process generation: {starts:?}"
    );
    // The old process stopped before the new one started, and the turn went to the new one.
    let calls = t.fake.calls();
    let at = |pred: &dyn Fn(&FakeCall) -> bool| calls.iter().position(pred).unwrap();
    let stopped = at(&|c| matches!(c, FakeCall::Shutdown { thread_id } if *thread_id == id));
    let restarted = at(&|c| {
        matches!(c, FakeCall::Start { thread_id, process_generation, .. }
            if *thread_id == id && *process_generation == starts[1].1)
    });
    let second_turn = calls
        .iter()
        .enumerate()
        .filter(|(_, c)| matches!(c, FakeCall::Turn { thread_id, .. } if *thread_id == id))
        .nth(1)
        .unwrap()
        .0;
    assert!(stopped < restarted && restarted < second_turn, "{calls:?}");
    finish_and_idle(&t, &id).await;
    assert_eq!(count(&t, &id, "run.finished"), 2);
    // The new process runs the current program: the next turn reuses it.
    send(&t, &id, "stale-3", "third", InputMode::Steer).await;
    eventually("third turn running", || turns(&t, &id).len() == 3).await;
    assert_eq!(starts_of(&t, &id).len(), 2);
}

#[tokio::test]
async fn a_current_or_unknown_program_keeps_the_idle_session() {
    let t = setup(manual()).await;
    let current = idle_with_session(&t, "current").await;
    let unknown = idle_with_session(&t, "unknown").await;
    t.fake.set_program_status(&current, ProgramStatus::Current);
    for (id, key) in [(&current, "current-2"), (&unknown, "unknown-2")] {
        send(&t, id, key, "again", InputMode::Steer).await;
        eventually("second turn running", || {
            turns(&t, id).len() == 2 && running(&t, id)
        })
        .await;
        assert_eq!(starts_of(&t, id).len(), 1, "{key}: session reused");
        assert_eq!(shutdowns_of(&t, id), 0, "{key}");
    }
}

#[tokio::test]
async fn a_stale_program_keeps_a_session_with_an_open_runless_request() {
    let t = setup(manual()).await;
    let id = idle_with_session(&t, "stale-req").await;
    t.fake
        .emit(&id, session_request("k1", "Allow the background edit?"));
    eventually("filed with no run", || open_requests(&t, &id).len() == 1).await;
    t.fake.set_program_status(&id, ProgramStatus::Stale);
    send(&t, &id, "stale-req-2", "again", InputMode::Steer).await;
    eventually("second turn running", || {
        turns(&t, &id).len() == 2 && running(&t, &id)
    })
    .await;
    assert_eq!(starts_of(&t, &id).len(), 1, "session reused");
    assert_eq!(shutdowns_of(&t, &id), 0);
    assert_eq!(
        open_requests(&t, &id).len(),
        1,
        "the request stays answerable"
    );
}

#[tokio::test]
async fn restart_stale_sessions_stops_only_idle_stale_sessions_of_that_instance() {
    let t = setup(manual()).await;
    t.host
        .command(set_instance("stale-i2", "codex-2", "codex", true))
        .await
        .unwrap();
    // Idle and stale on codex: stopped.
    let idle = idle_with_session(&t, "rs-idle").await;
    t.fake.set_program_status(&idle, ProgramStatus::Stale);
    // Idle and current on codex: kept.
    let current = idle_with_session(&t, "rs-current").await;
    t.fake.set_program_status(&current, ProgramStatus::Current);
    // Running and stale on codex: kept (it restarts before its next turn instead).
    let busy = start_user_thread(&t, "rs-busy", Some("hi")).await;
    eventually("busy running", || running(&t, &busy)).await;
    t.fake.set_program_status(&busy, ProgramStatus::Stale);
    // Idle and stale on another instance: kept.
    let other = start_thread_on(&t, "rs-other", "codex-2").await;
    eventually("other running", || running(&t, &other)).await;
    finish_and_idle(&t, &other).await;
    t.fake.set_program_status(&other, ProgramStatus::Stale);

    assert_eq!(t.host.restart_stale_sessions("codex").await, 1);
    eventually("idle session stopped", || shutdowns_of(&t, &idle) == 1).await;
    for id in [&current, &busy, &other] {
        assert_eq!(shutdowns_of(&t, id), 0, "{id}");
    }
    assert!(running(&t, &busy), "a running turn is never touched");
    // Nothing left to stop on codex; the other instance has its own.
    assert_eq!(t.host.restart_stale_sessions("codex").await, 0);
    assert_eq!(t.host.restart_stale_sessions("codex-2").await, 1);
    // The stopped thread's next turn starts a new process that resumes its engine thread.
    let native = t.host.store().card(&idle).unwrap().engine_ref.unwrap().id;
    send(&t, &idle, "rs-idle-2", "again", InputMode::Steer).await;
    eventually("restarted turn running", || turns(&t, &idle).len() == 2).await;
    let starts = starts_of(&t, &idle);
    assert_eq!(starts.len(), 2, "{starts:?}");
    assert_eq!(starts[1].0.as_deref(), Some(native.as_str()));
}

#[tokio::test]
async fn a_stale_program_keeps_a_session_with_a_queued_continuation() {
    let t = setup(manual()).await;
    let id = idle_with_session(&t, "stale-cont").await;
    t.fake.set_program_status(&id, ProgramStatus::Stale);
    // The engine offers a continuation to the idle, stale session: only that session can run
    // it, so its start must not restart the process (which would drop the continuation).
    t.fake.emit(
        &id,
        goat2_host::engine::EngineEvent::ContinuationRequested {
            key: "c-stale".into(),
            text: "background work finished".into(),
        },
    );
    eventually("continuation started", || {
        !continuation_starts(&t).is_empty()
    })
    .await;
    let starts = continuation_starts(&t);
    assert_eq!(starts.len(), 1, "{starts:?}");
    assert_eq!(starts[0].0, "c-stale");
    assert_eq!(starts_of(&t, &id).len(), 1, "session reused");
    assert_eq!(shutdowns_of(&t, &id), 0);
    assert_eq!(turns(&t, &id).len(), 1, "never sent as a prompt");
}

/// An idle thread whose live session reports a running engine subagent with no terminal item.
async fn idle_with_running_subagent(t: &T, key: &str) -> ThreadId {
    let id = idle_with_session(t, key).await;
    t.fake.emit(
        &id,
        subagent_update(
            None,
            &format!("{key}-sub"),
            goat2_contracts::TurnItemStatus::Running,
        ),
    );
    eventually("subagent live", || t.host.busy_threads() == 1).await;
    t.fake.set_program_status(&id, ProgramStatus::Stale);
    id
}

#[tokio::test]
async fn a_stale_program_keeps_a_session_with_a_running_subagent_before_the_next_turn() {
    let t = setup(manual()).await;
    let id = idle_with_running_subagent(&t, "stale-sub-turn").await;
    send(&t, &id, "stale-sub-turn-2", "again", InputMode::Steer).await;
    eventually("second turn running", || {
        turns(&t, &id).len() == 2 && running(&t, &id)
    })
    .await;
    assert_eq!(starts_of(&t, &id).len(), 1, "session reused");
    assert_eq!(shutdowns_of(&t, &id), 0);
}

#[tokio::test]
async fn restart_stale_sessions_keeps_a_session_with_a_running_subagent() {
    let t = setup(manual()).await;
    let id = idle_with_running_subagent(&t, "stale-sub-rs").await;
    assert_eq!(t.host.restart_stale_sessions("codex").await, 0);
    tokio::time::sleep(Duration::from_millis(100)).await;
    assert_eq!(shutdowns_of(&t, &id), 0);
    assert_eq!(t.host.busy_threads(), 1, "the subagent is still tracked");
}

#[tokio::test]
async fn a_stale_program_keeps_a_session_with_an_open_session_signin() {
    let t = setup(manual()).await;
    let id = idle_with_session(&t, "stale-signin").await;
    // A session-level sign-in (no turn): the person may still be finishing the login.
    t.fake.emit(
        &id,
        goat2_host::engine::EngineEvent::AuthRequired {
            key: Some("KEY-STALE-8801".into()),
            turn_id: None,
            url: Some("https://example.com/login".into()),
            message: "signin".into(),
        },
    );
    eventually("sign-in open", || {
        open_requests(&t, &id)
            .iter()
            .any(|r| r.kind == RequestKind::Signin && r.run_id.is_none())
    })
    .await;
    t.fake.set_program_status(&id, ProgramStatus::Stale);
    let declined = |t: &T| {
        t.fake
            .calls()
            .iter()
            .any(|c| matches!(c, FakeCall::Answer { key, .. } if key == "KEY-STALE-8801"))
    };
    // Neither the restart request nor the next turn stops the session.
    assert_eq!(t.host.restart_stale_sessions("codex").await, 0);
    send(&t, &id, "stale-signin-2", "again", InputMode::Steer).await;
    eventually("second turn running", || {
        turns(&t, &id).len() == 2 && running(&t, &id)
    })
    .await;
    assert_eq!(starts_of(&t, &id).len(), 1, "session reused");
    assert_eq!(shutdowns_of(&t, &id), 0);
    assert!(!declined(&t), "the sign-in was never declined");
    assert!(
        open_requests(&t, &id)
            .iter()
            .any(|r| r.kind == RequestKind::Signin),
        "the sign-in stays open"
    );
}

#[tokio::test]
async fn restart_stale_sessions_does_not_wait_past_its_deadline_for_a_busy_actor() {
    let t = setup_with(manual(), |o| {
        o.restart_stale_deadline = Duration::from_millis(300)
    })
    .await;
    let idle = idle_with_session(&t, "dl-idle").await;
    t.fake.set_program_status(&idle, ProgramStatus::Stale);
    let busy = idle_with_session(&t, "dl-busy").await;
    t.fake.set_program_status(&busy, ProgramStatus::Stale);
    // The busy thread's actor is stuck in start_continuation for 1.5 s; the engine then declines
    // it, so the thread is idle and stale again afterwards.
    t.fake.set_continuation_delay(Duration::from_millis(1500));
    t.fake.decline_continuations(true);
    t.fake.emit(
        &busy,
        goat2_host::engine::EngineEvent::ContinuationRequested {
            key: "dl-c".into(),
            text: "background work finished".into(),
        },
    );
    eventually("continuation run started", || {
        t.host.store().fold(&busy).unwrap().active_run_id.is_some()
    })
    .await;
    let asked = Instant::now();
    assert_eq!(t.host.restart_stale_sessions("codex").await, 1);
    let took = asked.elapsed();
    assert!(
        took < Duration::from_millis(1000),
        "answered at the deadline, not after the busy actor: {took:?}"
    );
    eventually("idle session stopped", || shutdowns_of(&t, &idle) == 1).await;
    // The busy actor reads the ask after the deadline: the asker counted it as not stopped,
    // so it leaves its session alone.
    eventually("continuation declined", || {
        !continuation_starts(&t).is_empty()
            && t.host.store().fold(&busy).unwrap().active_run_id.is_none()
    })
    .await;
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert_eq!(shutdowns_of(&t, &busy), 0, "a late ask stops nothing");
    // Asked again in time, the now idle stale session stops.
    assert_eq!(t.host.restart_stale_sessions("codex").await, 1);
    eventually("busy session stopped", || shutdowns_of(&t, &busy) == 1).await;
}

#[tokio::test]
async fn running_items_are_live_scoped_and_removed_on_completion_and_run_end() {
    use goat2_host::api::ThreadLive;
    use goat2_host::engine::EngineEvent;

    let t = setup(manual()).await;
    let id = start_user_thread(&t, "running-items", Some("go")).await;
    let other = start_user_thread(&t, "running-items-other", None).await;
    eventually("turn started", || running(&t, &id)).await;
    let turn = t.fake.active_turn(&id).unwrap();
    let (mut live, _) = t.host.watch_thread(&id);
    let (mut unrelated, _) = t.host.watch_thread(&other);
    let before = events(&t, &id);
    let mut item = late_text(&other, "live-item", "running");
    item.run_id = None;
    assert!(t.fake.emit(
        &id,
        EngineEvent::ItemStarted {
            turn_id: turn.clone(),
            item: Box::new(item.clone())
        }
    ));
    let started = tokio::time::timeout(WAIT, async {
        loop {
            if let ThreadLive::ItemStarted(item) = live.recv().await.unwrap() {
                break item;
            }
        }
    })
    .await
    .unwrap();
    assert_eq!(started.thread_id, id);
    assert!(started.run_id.is_some());
    assert!(unrelated.try_recv().is_err());
    assert_eq!(events(&t, &id), before);
    let snapshot = t.host.running_items(&id);
    assert_eq!(snapshot.len(), 1);
    assert_eq!(snapshot[0].id, item.id);

    assert!(t.fake.emit(
        &id,
        EngineEvent::ItemCompleted {
            turn_id: turn.clone(),
            item: Box::new(item),
            locator: None
        }
    ));
    eventually("item completed", || {
        item_run(&t, &id, "live-item").is_some()
    })
    .await;
    assert!(t.host.running_items(&id).is_empty());
    let item = late_text(&id, "second-live", "running");
    assert!(t.fake.emit(
        &id,
        EngineEvent::ItemStarted {
            turn_id: turn,
            item: Box::new(item)
        }
    ));
    eventually("second item started", || {
        !t.host.running_items(&id).is_empty()
    })
    .await;
    assert!(t.fake.finish_turn(&id, "done"));
    eventually("run finished", || count(&t, &id, "run.finished") == 1).await;
    assert!(t.host.running_items(&id).is_empty());
}

#[tokio::test]
async fn provider_goal_is_recorded_once_and_cleared_while_idle() {
    let t = setup(manual()).await;
    let id = start_user_thread(&t, "goal-projection", Some("hello")).await;
    eventually("running", || running(&t, &id)).await;
    t.fake.finish_turn(&id, "done");
    eventually("idle", || !running(&t, &id)).await;
    let goal: goat2_contracts::ProviderGoal = serde_json::from_value(serde_json::json!({
        "objective": "Ship", "status": "paused", "tokensUsed": 12, "tokenBudget": null, "timeUsedSeconds": 2
    })).unwrap();
    for _ in 0..2 {
        assert!(t.fake.emit(
            &id,
            goat2_host::engine::EngineEvent::GoalUpdated {
                goal: Some(goal.clone())
            }
        ));
    }
    assert!(t.fake.emit(
        &id,
        goat2_host::engine::EngineEvent::GoalUpdated { goal: None }
    ));
    eventually("goal cleared in log", || {
        events(&t, &id)
            .iter()
            .any(|event| matches!(event, LogEvent::GoalUpdated(e) if e.goal.is_none()))
    })
    .await;
    eventually("goal acknowledgments", || t.fake.calls().iter().filter(|call| matches!(call, FakeCall::GoalRecorded { thread_id, recorded: true, .. } if thread_id == &id)).count() == 3).await;
    let goals: Vec<_> = events(&t, &id)
        .into_iter()
        .filter_map(|event| match event {
            LogEvent::GoalUpdated(e) => Some(e.goal),
            _ => None,
        })
        .collect();
    assert_eq!(goals, vec![Some(goal), None]);
    assert_eq!(t.host.store().card(&id).unwrap().goal, None);
}

#[tokio::test]
async fn goal_control_pauses_clears_and_resumes_without_chat_injection() {
    let t = setup(manual()).await;
    let id = start_user_thread(&t, "goal-1click", Some("hello")).await;
    eventually("running", || running(&t, &id)).await;
    t.fake.finish_turn(&id, "done");
    eventually("initial run finished", || {
        count(&t, &id, "run.finished") == 1
    })
    .await;
    let initial_inputs = events(&t, &id)
        .into_iter()
        .filter(|e| matches!(e, LogEvent::InputAccepted(_)))
        .count();
    let initial_assistant_items = events(&t, &id)
        .into_iter()
        .filter(|e| {
            matches!(
                e,
                LogEvent::ItemCompleted(item)
                    if matches!(item.item.body, goat2_contracts::TurnItemBody::AssistantMessage { .. })
            )
        })
        .count();
    assert_eq!(
        initial_assistant_items, 1,
        "initial turn should record one assistant message before goal control runs"
    );

    // 1. Pause directly (non-chat): zero input.accepted, zero synthetic assistant message, card.goal becomes paused.
    let paused = t
        .host
        .command(ClientFrame::GoalControl {
            req_id: "req-goal-pause".into(),
            client_request_id: "cid-goal-pause".into(),
            thread_id: id.clone(),
            action: goat2_contracts::GoalControlAction::Pause,
            machine: None,
        })
        .await
        .expect("pause goal");
    let pause_result = paused.goal_control.expect("goalControl payload");
    assert!(!pause_result.cleared);
    assert_eq!(
        pause_result.goal.as_ref().map(|g| g.status.clone()),
        Some(goat2_contracts::ProviderGoalStatus::Paused)
    );
    assert_eq!(
        t.host
            .store()
            .card(&id)
            .unwrap()
            .goal
            .as_ref()
            .map(|g| g.status.clone()),
        Some(goat2_contracts::ProviderGoalStatus::Paused)
    );

    // 2. Resume directly (non-chat): opens a real run with empty inputIds (zero user chat message)
    // and adopts the provider's auto-resumed goal turn.
    let resumed = t
        .host
        .command(ClientFrame::GoalControl {
            req_id: "req-goal-resume".into(),
            client_request_id: "cid-goal-resume".into(),
            thread_id: id.clone(),
            action: goat2_contracts::GoalControlAction::Resume,
            machine: None,
        })
        .await
        .expect("resume goal");
    let resume_result = resumed.goal_control.expect("goalControl payload");
    assert!(!resume_result.cleared);
    assert_eq!(
        resume_result.goal.as_ref().map(|g| g.status.clone()),
        Some(goat2_contracts::ProviderGoalStatus::Active)
    );
    eventually("resumed goal run active", || running(&t, &id)).await;

    // Pause while the resumed goal turn is actively running must succeed without chat injection.
    let paused_live = t
        .host
        .command(ClientFrame::GoalControl {
            req_id: "req-goal-pause-live".into(),
            client_request_id: "cid-goal-pause-live".into(),
            thread_id: id.clone(),
            action: goat2_contracts::GoalControlAction::Pause,
            machine: None,
        })
        .await
        .expect("pause goal while running");
    assert_eq!(
        paused_live
            .goal_control
            .as_ref()
            .and_then(|r| r.goal.as_ref())
            .map(|g| g.status.clone()),
        Some(goat2_contracts::ProviderGoalStatus::Paused)
    );

    // Finish the resumed turn cleanly.
    t.fake.finish_turn(&id, "goal step done");
    eventually("resumed run finished", || {
        count(&t, &id, "run.finished") == 2
    })
    .await;

    // 3. Clear directly (non-chat): clears card.goal with zero chat messages or synthetic items.
    let cleared = t
        .host
        .command(ClientFrame::GoalControl {
            req_id: "req-goal-clear".into(),
            client_request_id: "cid-goal-clear".into(),
            thread_id: id.clone(),
            action: goat2_contracts::GoalControlAction::Clear,
            machine: None,
        })
        .await
        .expect("clear goal");
    let clear_result = cleared.goal_control.expect("goalControl payload");
    assert!(clear_result.cleared);
    assert_eq!(clear_result.goal, None);
    assert_eq!(t.host.store().card(&id).unwrap().goal, None);

    // Verify ZERO extra InputAccepted (no chat messages injected) and only the real turn's answer.
    let final_events = events(&t, &id);
    let final_inputs = final_events
        .iter()
        .filter(|e| matches!(e, LogEvent::InputAccepted(_)))
        .count();
    assert_eq!(
        final_inputs, initial_inputs,
        "1-click goal control must never inject user chat inputs"
    );
    let final_assistant_items = final_events
        .iter()
        .filter(|e| {
            matches!(
                e,
                LogEvent::ItemCompleted(item)
                    if matches!(item.item.body, goat2_contracts::TurnItemBody::AssistantMessage { .. })
            )
        })
        .count();
    assert_eq!(
        final_assistant_items,
        initial_assistant_items + 1,
        "only the real resumed goal turn should produce an assistant message (zero synthetic Pause/Clear items)"
    );
    assert!(
        final_events.iter().any(|e| matches!(
            e,
            LogEvent::RunStarted(started) if started.input_ids.is_empty()
        )),
        "resumed goal run should record RunStarted with empty inputIds"
    );
    let goal_calls: Vec<_> = t
        .fake
        .calls()
        .into_iter()
        .filter_map(|call| match call {
            FakeCall::GoalControl {
                thread_id, action, ..
            } if thread_id == id => Some(action),
            _ => None,
        })
        .collect();
    assert_eq!(
        goal_calls,
        vec![
            goat2_contracts::GoalControlAction::Pause,
            goat2_contracts::GoalControlAction::Resume,
            goat2_contracts::GoalControlAction::Pause,
            goat2_contracts::GoalControlAction::Clear,
        ]
    );
}

/// Rate limits (EngineEvent::ProviderUsage) are session-level: kept during a run and while the
/// thread is idle, for the session's own instance only, and shown without the account id.
#[tokio::test]
async fn provider_usage_is_kept_per_instance_with_or_without_a_run() {
    let t = setup(manual()).await;
    let id = start_user_thread(&t, "usage", Some("hello")).await;
    eventually("running", || running(&t, &id)).await;
    let instance = t
        .host
        .store()
        .card(&id)
        .unwrap()
        .engine
        .provider_instance_id;
    let snapshot = |instance: &str, at: &str| {
        serde_json::from_value::<goat2_contracts::ProviderUsageSnapshot>(serde_json::json!({
            "providerInstanceId": instance,
            "accountId": "acct-secret",
            "checkedAt": at,
            "windows": [],
        }))
        .unwrap()
    };
    assert!(t.fake.emit(
        &id,
        goat2_host::engine::EngineEvent::ProviderUsage {
            usage: snapshot(instance.as_str(), "2026-11-30T00:00:01Z"),
        },
    ));
    eventually("usage during the run", || {
        t.host.provider_usage(instance.as_str()).is_some()
    })
    .await;
    let seen = t.host.provider_usage(instance.as_str()).unwrap();
    assert_eq!(
        seen.account_id, None,
        "the account id never leaves the host"
    );
    // Idle: still taken (never gated by a turn).
    t.fake.finish_turn(&id, "done");
    eventually("idle", || !running(&t, &id)).await;
    assert!(t.fake.emit(
        &id,
        goat2_host::engine::EngineEvent::ProviderUsage {
            usage: snapshot(instance.as_str(), "2026-11-30T00:00:02Z"),
        },
    ));
    eventually("usage while idle", || {
        t.host
            .provider_usage(instance.as_str())
            .is_some_and(|u| u.checked_at == "2026-11-30T00:00:02Z")
    })
    .await;
    // A snapshot naming another instance than the session's is dropped.
    assert!(t.fake.emit(
        &id,
        goat2_host::engine::EngineEvent::ProviderUsage {
            usage: snapshot("someone-else", "2026-11-30T00:00:03Z"),
        },
    ));
    // Ordered behind the dropped one in the same actor: once this lands, the other was judged.
    assert!(t.fake.emit(
        &id,
        goat2_host::engine::EngineEvent::ProviderUsage {
            usage: snapshot(instance.as_str(), "2026-11-30T00:00:04Z"),
        },
    ));
    eventually("the later own snapshot", || {
        t.host
            .provider_usage(instance.as_str())
            .is_some_and(|u| u.checked_at == "2026-11-30T00:00:04Z")
    })
    .await;
    assert!(t.host.provider_usage("someone-else").is_none());
    // C5-17: stale is the host's to say. A driver-sent stale is recorded as absent; unavailable
    // passes through.
    use goat2_contracts::ProviderUsageStatus;
    let with_status = |at: &str, status: ProviderUsageStatus| {
        let mut usage = snapshot(instance.as_str(), at);
        usage.status = Some(status);
        goat2_host::engine::EngineEvent::ProviderUsage { usage }
    };
    assert!(t.fake.emit(
        &id,
        with_status("2026-11-30T00:00:05Z", ProviderUsageStatus::Stale)
    ));
    eventually("driver stale taken", || {
        t.host
            .provider_usage(instance.as_str())
            .is_some_and(|u| u.checked_at == "2026-11-30T00:00:05Z")
    })
    .await;
    assert_eq!(
        t.host.provider_usage(instance.as_str()).unwrap().status,
        None
    );
    assert!(t.fake.emit(
        &id,
        with_status("2026-11-30T00:00:06Z", ProviderUsageStatus::Unavailable)
    ));
    eventually("unavailable passes through", || {
        t.host
            .provider_usage(instance.as_str())
            .is_some_and(|u| u.status == Some(ProviderUsageStatus::Unavailable))
    })
    .await;
    // The session that reported it ends with nothing newer: stale.
    assert!(t.fake.crash(&id, "gone"));
    eventually("stale once its session ended", || {
        t.host
            .provider_usage(instance.as_str())
            .is_some_and(|u| u.status == Some(ProviderUsageStatus::Stale))
    })
    .await;
    assert_eq!(
        t.host.provider_usage(instance.as_str()).unwrap().checked_at,
        "2026-11-30T00:00:06Z",
        "the windows and time stay, only marked stale"
    );
    // A new session's report replaces it.
    send(&t, &id, "usage-2", "again", InputMode::Followup).await;
    eventually("running again", || running(&t, &id)).await;
    assert!(t.fake.emit(
        &id,
        goat2_host::engine::EngineEvent::ProviderUsage {
            usage: snapshot(instance.as_str(), "2026-11-30T00:00:07Z"),
        },
    ));
    eventually("fresh from the new session", || {
        t.host
            .provider_usage(instance.as_str())
            .is_some_and(|u| u.checked_at == "2026-11-30T00:00:07Z" && u.status.is_none())
    })
    .await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn provider_usage_status_detail_propagates_redacts_truncates_and_clears_on_stale() {
    use goat2_contracts::{MAX_USAGE_STATUS_DETAIL_CHARS, ProviderUsageStatus};
    use goat2_host::api::WsHost;

    let t = setup(manual()).await;
    let id = start_user_thread(&t, "usage-detail", Some("hello")).await;
    eventually("running", || running(&t, &id)).await;
    let instance = t
        .host
        .store()
        .card(&id)
        .unwrap()
        .engine
        .provider_instance_id;
    let _rx = t.host.watch_providers();
    eventually("initial providers list", || {
        t.host.current_providers().is_some()
    })
    .await;

    let make_usage = |at: &str, status: Option<ProviderUsageStatus>, detail: Option<String>| {
        let mut usage: goat2_contracts::ProviderUsageSnapshot =
            serde_json::from_value(serde_json::json!({
                "providerInstanceId": instance.as_str(),
                "accountId": "acct-secret",
                "checkedAt": at,
                "windows": [],
            }))
            .unwrap();
        usage.status = status;
        usage.status_detail = detail;
        goat2_host::engine::EngineEvent::ProviderUsage { usage }
    };

    // 1. Driver-sent Stale strips both status and status_detail.
    assert!(t.fake.emit(
        &id,
        make_usage(
            "2026-11-30T00:00:01Z",
            Some(ProviderUsageStatus::Stale),
            Some("stale detail should not stick".into()),
        ),
    ));
    eventually("driver stale stripped", || {
        t.host
            .provider_usage(instance.as_str())
            .is_some_and(|u| u.checked_at == "2026-11-30T00:00:01Z")
    })
    .await;
    let u1 = t.host.provider_usage(instance.as_str()).unwrap();
    assert_eq!(u1.status, None);
    assert_eq!(u1.status_detail, None);

    // 2. Unavailable status_detail propagates to ServerProviderEntry.usage, redacting secrets
    //    and truncating >256-char multi-line strings.
    let leaky = format!(
        "auth error\nwith Bearer sk-secret-token-12345678901234567890 and {}",
        "z".repeat(300)
    );
    assert!(t.fake.emit(
        &id,
        make_usage(
            "2026-11-30T00:00:02Z",
            Some(ProviderUsageStatus::Unavailable),
            Some(leaky),
        ),
    ));
    eventually("unavailable detail on providers frame", || {
        t.host
            .current_providers()
            .and_then(|entries| {
                entries
                    .into_iter()
                    .find(|e| e.instance_id == instance)
                    .and_then(|e| e.usage)
            })
            .is_some_and(|u| {
                u.checked_at == "2026-11-30T00:00:02Z"
                    && u.status == Some(ProviderUsageStatus::Unavailable)
                    && u.status_detail.is_some()
            })
    })
    .await;
    let wire_usage = t
        .host
        .current_providers()
        .unwrap()
        .into_iter()
        .find(|e| e.instance_id == instance)
        .unwrap()
        .usage
        .unwrap();
    let detail = wire_usage.status_detail.as_deref().unwrap();
    assert!(
        !detail.contains("sk-secret-token-12345678901234567890"),
        "secret must be redacted: {detail}"
    );
    assert!(detail.chars().count() <= MAX_USAGE_STATUS_DETAIL_CHARS);
    assert!(detail.ends_with('…'));
    assert!(!detail.contains('\n'));

    // 3. Session ending transitions to Stale and clears status_detail.
    assert!(t.fake.crash(&id, "gone"));
    eventually("stale clears detail", || {
        t.host
            .current_providers()
            .and_then(|entries| {
                entries
                    .into_iter()
                    .find(|e| e.instance_id == instance)
                    .and_then(|e| e.usage)
            })
            .is_some_and(|u| u.status == Some(ProviderUsageStatus::Stale))
    })
    .await;
    let stale_wire = t
        .host
        .current_providers()
        .unwrap()
        .into_iter()
        .find(|e| e.instance_id == instance)
        .unwrap()
        .usage
        .unwrap();
    assert_eq!(stale_wire.status, Some(ProviderUsageStatus::Stale));
    assert_eq!(stale_wire.status_detail, None);
}

fn run_finishes(t: &T, id: &ThreadId) -> Vec<goat2_contracts::RunFinished> {
    events(t, id)
        .into_iter()
        .filter_map(|e| match e {
            LogEvent::RunFinished(f) => Some(f),
            _ => None,
        })
        .collect()
}

/// A person's Stop marks the interrupted run stoppedBy person (P5-N keeps it quiet, as v1 does),
/// and the card folds it as stopped_by_person; a parent's thread.stop of its child is not marked.
#[tokio::test]
async fn a_person_stop_marks_the_run_and_a_parent_stop_does_not() {
    let t = setup(manual()).await;
    let bot = main_bot(&t);
    send(&t, &bot, "sb-1", "work", InputMode::Followup).await;
    eventually("bot running", || running(&t, &bot)).await;
    let me = caller(&t, &bot).await;
    let started = t
        .host
        .mcp()
        .thread_start(
            &me,
            ThreadStartMcpInput {
                capabilities: None,
                interaction_mode: None,
                task: "child work".into(),
                ..thread_start_input("")
            },
        )
        .await;
    assert!(matches!(started, SurfaceResult::Ok { .. }), "{started:?}");
    let child = t
        .host
        .store()
        .cards()
        .into_iter()
        .find(|c| c.kind == ThreadKind::Worker)
        .unwrap()
        .id;
    eventually("child running", || running(&t, &child)).await;

    // The parent stops its child through MCP: interrupted, no stoppedBy.
    let stopped = t
        .host
        .mcp()
        .thread_stop(
            &me,
            goat2_host::api::ThreadStopArgs {
                thread_id: child.clone(),
                host: None,
            },
        )
        .await;
    assert!(matches!(stopped, SurfaceResult::Ok { .. }), "{stopped:?}");
    // Wait on the log: the fake clears its turn before the actor writes run.finished.
    eventually("child run finished", || run_finishes(&t, &child).len() == 1).await;
    let finished = run_finishes(&t, &child);
    assert_eq!(finished[0].outcome, RunOutcome::Interrupted);
    assert_eq!(
        finished[0].stopped_by, None,
        "a parent's stop is not a person's"
    );
    assert_eq!(
        t.host.store().card(&child).unwrap().latest_run_outcome,
        Some(goat2_contracts::LatestRunOutcome::Interrupted)
    );

    // The child's finish wakes the running bot via steer; confirm the fake engine read it so
    // stopping the bot tests person Stop without an unconfirmed-steer resend hold blocking resume.
    eventually("child wake steered into bot", || {
        !t.host.store().fold(&bot).unwrap().steered_inputs.is_empty()
    })
    .await;
    let bot_turn = t.fake.active_turn(&bot).unwrap();
    let bot_steered: Vec<_> = t
        .host
        .store()
        .fold(&bot)
        .unwrap()
        .steered_inputs
        .into_iter()
        .map(|q| q.input_id)
        .collect();
    assert!(t.fake.emit(
        &bot,
        goat2_host::engine::EngineEvent::SteerUpdated {
            turn_id: bot_turn,
            input_ids: bot_steered,
            status: goat2_host::engine::SteerStatus::Completed,
        },
    ));
    eventually("bot steer read", || {
        t.host.store().fold(&bot).unwrap().steered_inputs.is_empty()
    })
    .await;

    // The person presses Stop on the bot: interrupted, stoppedBy person.
    t.host
        .command(ClientFrame::StopThread {
            machine: None,
            req_id: "r".into(),
            client_request_id: "sb-stop".into(),
            thread_id: bot.clone(),
            expected_run_id: None,
        })
        .await
        .unwrap();
    eventually("bot run finished", || run_finishes(&t, &bot).len() == 1).await;
    let finished = run_finishes(&t, &bot);
    assert_eq!(finished[0].outcome, RunOutcome::Interrupted);
    assert_eq!(
        finished[0].stopped_by,
        Some(goat2_contracts::StoppedBy::Person)
    );
    assert_eq!(
        t.host.store().card(&bot).unwrap().latest_run_outcome,
        Some(goat2_contracts::LatestRunOutcome::StoppedByPerson)
    );

    // The next run (after Resume) that completes is not marked, and the card follows it.
    t.host
        .command(ClientFrame::ResumeQueue {
            machine: None,
            req_id: "r".into(),
            client_request_id: "sb-resume".into(),
            thread_id: bot.clone(),
            expected_queue_revision: None,
        })
        .await
        .unwrap();
    send(&t, &bot, "sb-2", "more", InputMode::Followup).await;
    eventually("second run", || running(&t, &bot)).await;
    assert!(t.fake.finish_turn(&bot, "done"));
    eventually("second run finished", || run_finishes(&t, &bot).len() == 2).await;
    let finished = run_finishes(&t, &bot);
    assert_eq!(finished[1].outcome, RunOutcome::Completed);
    assert_eq!(finished[1].stopped_by, None);
}

/// A person's Stop on a bot cascades to its wait child: the bot's run reads stoppedBy person,
/// the child's cascaded stop does not. The marker survives a host restart, and the async child
/// that restart settlement interrupts is not marked either.
#[tokio::test]
async fn a_person_stop_is_marked_through_a_restart_and_its_cascade_is_not() {
    let keep = tempfile::tempdir().unwrap();
    let path = keep.path().to_path_buf();
    let (bot, wait_child, async_child) = first_generation(path.clone(), |t| {
        Box::pin(async move {
            let bot = main_bot(&t);
            send(&t, &bot, "sbc-1", "work", InputMode::Followup).await;
            eventually("bot running", || running(&t, &bot)).await;
            let me = caller(&t, &bot).await;
            let async_child = child_id(
                &t.host
                    .mcp()
                    .thread_start(
                        &me,
                        ThreadStartMcpInput {
                            capabilities: None,
                            interaction_mode: None,
                            task: "async".into(),
                            ..thread_start_input("")
                        },
                    )
                    .await,
            );
            let host = t.host.clone();
            let wait_call = tokio::spawn(async move {
                host.mcp()
                    .thread_start(
                        &me,
                        ThreadStartMcpInput {
                            capabilities: None,
                            interaction_mode: None,
                            task: "wait".into(),
                            mode: Some(StartMode::Wait),
                            ..thread_start_input("")
                        },
                    )
                    .await
            });
            eventually("two children", || {
                t.host
                    .store()
                    .cards()
                    .iter()
                    .filter(|c| c.kind == ThreadKind::Worker)
                    .count()
                    == 2
            })
            .await;
            let wait_child = t
                .host
                .store()
                .cards()
                .into_iter()
                .find(|c| c.kind == ThreadKind::Worker && c.id != async_child)
                .unwrap()
                .id;
            eventually("children running", || {
                running(&t, &async_child) && running(&t, &wait_child)
            })
            .await;

            t.host
                .command(ClientFrame::StopThread {
                    machine: None,
                    req_id: "r".into(),
                    client_request_id: "sbc-stop".into(),
                    thread_id: bot.clone(),
                    expected_run_id: None,
                })
                .await
                .unwrap();
            // Wait on the log: the fake clears its turns before the actors write run.finished.
            eventually("bot run finished", || run_finishes(&t, &bot).len() == 1).await;
            eventually("wait child run finished", || {
                run_finishes(&t, &wait_child).len() == 1
            })
            .await;
            let _ = wait_call.await.unwrap();
            let bot_finish = &run_finishes(&t, &bot)[0];
            assert_eq!(bot_finish.outcome, RunOutcome::Interrupted);
            assert_eq!(
                bot_finish.stopped_by,
                Some(goat2_contracts::StoppedBy::Person)
            );
            let child_finish = &run_finishes(&t, &wait_child)[0];
            assert_eq!(child_finish.outcome, RunOutcome::Interrupted);
            assert_eq!(
                child_finish.stopped_by, None,
                "the cascade to a wait child is not the person's stop"
            );
            assert_eq!(
                t.host.store().card(&wait_child).unwrap().latest_run_outcome,
                Some(goat2_contracts::LatestRunOutcome::Interrupted)
            );
            assert!(running(&t, &async_child), "the async child keeps running");
            (bot, wait_child, async_child)
        })
    });

    // Next host generation: the async child's run is settled interrupted, unmarked.
    let t = open_at(&path, None, FakeEngine::new(manual()), 2).await;
    let settled = run_finishes(&t, &async_child);
    assert_eq!(settled.len(), 1, "{settled:?}");
    assert_eq!(settled[0].outcome, RunOutcome::Interrupted);
    assert_eq!(
        settled[0].stopped_by, None,
        "restart settlement is unmarked"
    );
    assert_eq!(
        t.host
            .store()
            .card(&async_child)
            .unwrap()
            .latest_run_outcome,
        Some(goat2_contracts::LatestRunOutcome::Interrupted)
    );
    assert_eq!(
        t.host.store().card(&bot).unwrap().latest_run_outcome,
        Some(goat2_contracts::LatestRunOutcome::StoppedByPerson)
    );
    assert_eq!(
        t.host.store().card(&wait_child).unwrap().latest_run_outcome,
        Some(goat2_contracts::LatestRunOutcome::Interrupted)
    );
}

fn interrupts_sent(t: &T, id: &ThreadId) -> usize {
    t.fake
        .calls()
        .iter()
        .filter(|c| matches!(c, FakeCall::Interrupt { thread_id, .. } if thread_id == id))
        .count()
}

/// The first stopper wins: a parent's thread.stop reaches the child's turn, the engine has not
/// answered it yet, and the person presses Stop meanwhile; the run still ends unmarked.
#[tokio::test]
async fn a_person_stop_while_a_parent_stop_is_ending_the_turn_does_not_mark_it() {
    let t = setup(manual()).await;
    let bot = main_bot(&t);
    send(&t, &bot, "sbp-1", "work", InputMode::Followup).await;
    eventually("bot running", || running(&t, &bot)).await;
    let me = caller(&t, &bot).await;
    let child = child_id(
        &t.host
            .mcp()
            .thread_start(
                &me,
                ThreadStartMcpInput {
                    capabilities: None,
                    interaction_mode: None,
                    task: "child".into(),
                    ..thread_start_input("")
                },
            )
            .await,
    );
    eventually("child running", || running(&t, &child)).await;
    t.fake.hold_interrupts(true);
    let stopped = t
        .host
        .mcp()
        .thread_stop(
            &me,
            goat2_host::api::ThreadStopArgs {
                thread_id: child.clone(),
                host: None,
            },
        )
        .await;
    assert!(matches!(stopped, SurfaceResult::Ok { .. }), "{stopped:?}");
    assert_eq!(interrupts_sent(&t, &child), 1);
    assert!(
        running(&t, &child),
        "the engine holds the parent's interrupt"
    );
    // The person's Stop retries the interrupt (finding 2: intended) but marks nothing.
    t.host
        .command(ClientFrame::StopThread {
            machine: None,
            req_id: "r".into(),
            client_request_id: "sbp-stop".into(),
            thread_id: child.clone(),
            expected_run_id: None,
        })
        .await
        .unwrap();
    assert_eq!(interrupts_sent(&t, &child), 2);
    assert!(run_finishes(&t, &child).is_empty());
    assert_eq!(t.fake.release_interrupts(&child), 2);
    eventually("child run finished", || run_finishes(&t, &child).len() == 1).await;
    let finished = &run_finishes(&t, &child)[0];
    assert_eq!(finished.outcome, RunOutcome::Interrupted);
    assert_eq!(finished.stopped_by, None, "the parent stopped it first");
    assert_eq!(
        t.host.store().card(&child).unwrap().latest_run_outcome,
        Some(goat2_contracts::LatestRunOutcome::Interrupted)
    );
}

/// An interrupt (stop_agents' interrupt_thread) records its InterruptedBy first; a person's Stop
/// pressed before the engine answers keeps it, whether it named the person or nobody.
#[tokio::test]
async fn a_person_stop_after_an_interrupt_keeps_the_interrupts_record() {
    let t = setup(manual()).await;
    let named = start_user_thread(&t, "sbi-named", Some("one")).await;
    let unnamed = start_user_thread(&t, "sbi-unnamed", Some("two")).await;
    eventually("both running", || {
        running(&t, &named) && running(&t, &unnamed)
    })
    .await;
    t.fake.hold_interrupts(true);
    for (id, stopped_by, reason) in [
        (
            &named,
            Some(goat2_contracts::StoppedBy::Person),
            "stop_agents",
        ),
        (&unnamed, None, "an agent interrupted it"),
    ] {
        let out = t
            .host
            .interrupt_thread(
                goat2_host::api::InterruptArgs {
                    thread_id: id.clone(),
                    run_id: None,
                    reason: Some(reason.into()),
                    stopped_by,
                    stop_cascade: false,
                    client_request_id: None,
                },
                false,
            )
            .await
            .unwrap();
        assert_eq!(out.status, goat2_host::api::InterruptStatus::Interrupted);
        assert!(running(&t, id), "the engine holds the interrupt");
        t.host
            .command(ClientFrame::StopThread {
                machine: None,
                req_id: "r".into(),
                client_request_id: format!("sbi-stop-{id}"),
                thread_id: id.clone(),
                expected_run_id: None,
            })
            .await
            .unwrap();
        t.fake.release_interrupts(id);
        eventually("run finished", || run_finishes(&t, id).len() == 1).await;
    }
    let named_finish = &run_finishes(&t, &named)[0];
    assert_eq!(named_finish.outcome, RunOutcome::Interrupted);
    assert_eq!(named_finish.reason.as_deref(), Some("stop_agents"));
    assert_eq!(
        named_finish.stopped_by,
        Some(goat2_contracts::StoppedBy::Person)
    );
    let unnamed_finish = &run_finishes(&t, &unnamed)[0];
    assert_eq!(unnamed_finish.outcome, RunOutcome::Interrupted);
    assert_eq!(
        unnamed_finish.reason.as_deref(),
        Some("an agent interrupted it")
    );
    assert_eq!(
        unnamed_finish.stopped_by, None,
        "the agent's interrupt came first"
    );
}

#[tokio::test]
async fn fail_before_send_wakes_waiting_parent_immediately_with_reason() {
    let t = setup(manual()).await;
    let bot = main_bot(&t);
    send(&t, &bot, "fbs-bot", "delegate", InputMode::Followup).await;
    eventually("bot running", || running(&t, &bot)).await;
    let me = caller(&t, &bot).await;
    // The bot's engine is already running; the child's engine start fails before send.
    t.fake.set_script(FakeScript {
        fail_start: Some("spawn exploded".into()),
        ..manual()
    });
    let started = tokio::time::timeout(
        Duration::from_secs(5),
        t.host.mcp().thread_start(
            &me,
            ThreadStartMcpInput {
                capabilities: None,
                interaction_mode: None,
                task: "run child".into(),
                mode: Some(StartMode::Wait),
                ..thread_start_input("")
            },
        ),
    )
    .await
    .expect("waiting parent must wake immediately on fail_before_send");
    let child = child_id(&started);
    let SurfaceResult::Ok { value, .. } = started else {
        panic!("expected SurfaceResult::Ok, got: {started:?}");
    };
    assert_eq!(value["released"], "completed", "{value}");
    assert_eq!(value["result"]["status"], "failed", "{value}");
    let summary = value["result"]["summary"].as_str().unwrap_or_default();
    assert!(
        summary.contains("spawn exploded"),
        "expected failure reason in summary, got: {value}"
    );
    assert!(events(&t, &bot).iter().any(|e| matches!(
        e,
        LogEvent::ChildReported(r)
            if r.child_thread_id == child
                && r.status == ChildResultStatus::Failed
                && r.summary.contains("spawn exploded")
    )));
}

#[tokio::test]
async fn after_run_preserves_run_finished_reason_in_child_report() {
    let t = setup(manual()).await;
    let bot = main_bot(&t);
    send(&t, &bot, "arr-bot", "delegate", InputMode::Followup).await;
    eventually("bot running", || running(&t, &bot)).await;
    let me = caller(&t, &bot).await;
    let started = t
        .host
        .mcp()
        .thread_start(
            &me,
            ThreadStartMcpInput {
                capabilities: None,
                interaction_mode: None,
                task: "do work".into(),
                ..thread_start_input("")
            },
        )
        .await;
    let child = child_id(&started);
    eventually("child running", || running(&t, &child)).await;
    let turn_id = t.fake.active_turn(&child).expect("child turn");
    t.fake.emit(
        &child,
        goat2_host::engine::EngineEvent::TurnFinished {
            turn_id,
            outcome: goat2_host::engine::TurnOutcome::Failed {
                reason: "upstream quota exceeded".into(),
            },
        },
    );
    eventually("parent got child failure with reason", || {
        events(&t, &bot).iter().any(|e| {
            matches!(
                e,
                LogEvent::ChildReported(r)
                    if r.child_thread_id == child
                        && r.status == ChildResultStatus::Failed
                        && r.summary.contains("upstream quota exceeded")
            )
        })
    })
    .await;
}

#[tokio::test]
async fn in_turn_auth_required_stays_open_across_failed_turn_and_closes_on_completed_turn() {
    let t = setup(manual()).await;
    let id = start_user_thread(&t, "auth-failed-turn", Some("hello")).await;
    eventually("running", || running(&t, &id)).await;
    let turn_id = t.fake.active_turn(&id).expect("active turn");
    // Mirrors Codex/Claude/ACP: AuthRequired in-turn immediately followed by TurnFinished(Failed).
    t.fake.emit(
        &id,
        goat2_host::engine::EngineEvent::AuthRequired {
            key: None,
            turn_id: Some(turn_id.clone()),
            url: Some("https://auth.example.invalid/reauth".into()),
            message: "Credentials rejected".into(),
        },
    );
    t.fake.emit(
        &id,
        goat2_host::engine::EngineEvent::TurnFinished {
            turn_id,
            outcome: goat2_host::engine::TurnOutcome::Failed {
                reason: "unauthorized".into(),
            },
        },
    );
    eventually("failed run recorded", || run_finishes(&t, &id).len() == 1).await;
    let open = t.host.store().fold(&id).unwrap().open_requests;
    assert_eq!(
        open.len(),
        1,
        "in-turn AuthRequired must stay open after TurnFinished(Failed): {open:?}"
    );
    assert_eq!(open[0].kind, RequestKind::Signin);
    let signin_id = open[0].request_id.clone();
    assert_eq!(
        t.host.signin_links().first().map(|l| l.url.as_str()),
        Some("https://auth.example.invalid/reauth")
    );
    assert_eq!(
        t.host
            .store()
            .card(&id)
            .and_then(|c| c.needs_you)
            .map(|n| n.kind),
        Some(RequestKind::Signin)
    );
    // Once a subsequent turn completes successfully, the preserved sign-in closes cleanly.
    send(&t, &id, "auth-retry", "try again", InputMode::Followup).await;
    eventually("second turn running", || running(&t, &id)).await;
    t.fake.finish_turn(&id, "ok");
    eventually("preserved signin closed on success", || {
        t.host.store().fold(&id).unwrap().open_requests.is_empty()
    })
    .await;
    assert_eq!(
        resolved_text(&t, &id, &signin_id),
        Some("the run ended".into())
    );
    assert!(t.host.signin_links().is_empty());
}

#[tokio::test]
async fn stop_held_queue_persists_across_restart_until_resumed_or_emptied() {
    let keep = tempfile::tempdir().unwrap();
    let path = keep.path().to_path_buf();
    let id = first_generation(path.clone(), |t| {
        Box::pin(async move {
            let id = start_user_thread(&t, "held-restart", Some("first")).await;
            eventually("first running", || running(&t, &id)).await;
            send(&t, &id, "held-2", "second", InputMode::Followup).await;
            t.host
                .command(ClientFrame::StopThread {
                    machine: None,
                    req_id: "r".into(),
                    client_request_id: "held-stop".into(),
                    thread_id: id.clone(),
                    expected_run_id: None,
                })
                .await
                .unwrap();
            eventually("first stopped", || run_finishes(&t, &id).len() == 1).await;
            eventually("held queue is not busy", || t.host.busy_threads() == 0).await;
            assert_eq!(
                t.host.store().fold(&id).unwrap().queued_inputs.len(),
                1,
                "second stays queued under Stop hold"
            );
            id
        })
    });

    // Restart: queued message must stay held and NOT auto-execute.
    let t = open_at(&path, None, FakeEngine::new(manual()), 2).await;
    tokio::time::sleep(Duration::from_millis(250)).await;
    assert_eq!(
        run_finishes(&t, &id).len(),
        1,
        "held queue must not start automatically after restart"
    );
    assert!(
        !running(&t, &id),
        "held thread must stay idle across restart"
    );
    assert_eq!(t.host.store().fold(&id).unwrap().queued_inputs.len(), 1);
    assert_eq!(
        t.host.busy_threads(),
        0,
        "held queue remains idle after restart"
    );
    assert!(
        !t.fake
            .calls()
            .iter()
            .any(|c| matches!(c, FakeCall::Turn { .. })),
        "no turn sent while queue is held"
    );

    // Explicit ResumeQueue releases the persisted hold and runs the queued message.
    t.host
        .command(ClientFrame::ResumeQueue {
            machine: None,
            req_id: "r".into(),
            client_request_id: "held-resume".into(),
            thread_id: id.clone(),
            expected_queue_revision: None,
        })
        .await
        .unwrap();
    eventually("second running after resume", || running(&t, &id)).await;
    t.fake.finish_turn(&id, "done second");
    eventually("second finished", || run_finishes(&t, &id).len() == 2).await;
}

#[tokio::test]
async fn rebuilt_dedupe_across_restart_replays_matching_send_and_rejects_mismatch() {
    let keep = tempfile::tempdir().unwrap();
    let path = keep.path().to_path_buf();
    let (id, input_id) = first_generation(path.clone(), |t| {
        Box::pin(async move {
            let id = start_user_thread(&t, "dedupe-restart", None).await;
            let sent = send(&t, &id, "dr-req-1", "hello world", InputMode::Followup).await;
            eventually("running", || running(&t, &id)).await;
            t.fake.finish_turn(&id, "done");
            eventually("finished", || run_finishes(&t, &id).len() == 1).await;
            (id, sent.input_id.expect("input_id"))
        })
    });

    let t = open_at(&path, None, FakeEngine::new(manual()), 2).await;
    // Exact retry after restart replays the original input_id with deduped=true.
    let retry = send(&t, &id, "dr-req-1", "hello world", InputMode::Followup).await;
    assert_eq!(retry.input_id, Some(input_id));
    assert_eq!(retry.deduped, Some(true));

    // Reusing the same clientRequestId with different text must conflict, not silently replay.
    let mismatch = t
        .host
        .command(ClientFrame::SendInput {
            machine: None,
            context_records: None,
            req_id: "r2".into(),
            client_request_id: "dr-req-1".into(),
            thread_id: id.clone(),
            text: "different message".into(),
            mode: InputMode::Followup,
            attachments: None,
            workspace_strategy: None,
            expected_pool_owner: None,
            model_override: None,
        })
        .await
        .unwrap_err();
    assert_eq!(mismatch.reason, "idempotency_conflict");

    // Reusing the same clientRequestId for a different command must also conflict.
    let wrong_cmd = t
        .host
        .command(ClientFrame::StopThread {
            machine: None,
            req_id: "r3".into(),
            client_request_id: "dr-req-1".into(),
            thread_id: id.clone(),
            expected_run_id: None,
        })
        .await
        .unwrap_err();
    assert_eq!(wrong_cmd.reason, "idempotency_conflict");
}

#[tokio::test]
async fn fail_before_send_on_second_run_does_not_reuse_previous_runs_report_or_answer() {
    let t = setup(manual()).await;
    let bot = main_bot(&t);
    send(&t, &bot, "stale-bot", "delegate", InputMode::Followup).await;
    eventually("bot running", || running(&t, &bot)).await;
    let me = caller(&t, &bot).await;
    let started = t
        .host
        .mcp()
        .thread_start(
            &me,
            ThreadStartMcpInput {
                capabilities: None,
                interaction_mode: None,
                task: "run 1".into(),
                ..thread_start_input("")
            },
        )
        .await;
    let child = child_id(&started);
    eventually("child run 1 running", || running(&t, &child)).await;
    let child_caller = caller(&t, &child).await;
    let reported = t
        .host
        .mcp()
        .report_result(
            &child_caller,
            goat2_host::api::ReportResultArgs {
                outcome: goat2_host::api::ReportOutcome::Succeeded,
                summary: "run 1 ok".into(),
                branch: None,
                commits: None,
                pull_requests: None,
                tests: None,
                run_id: None,
            },
        )
        .await;
    assert!(matches!(reported, SurfaceResult::Ok { .. }), "{reported:?}");
    assert!(t.fake.finish_turn(&child, "run 1 assistant answer"));
    eventually("parent got run 1 report", || {
        events(&t, &bot).iter().any(|e| {
            matches!(
                e,
                LogEvent::ChildReported(r)
                    if r.child_thread_id == child
                        && r.status == ChildResultStatus::Completed
                        && r.summary == "run 1 ok"
            )
        })
    })
    .await;

    // Tear down the child's engine session so Run 2 must spawn a new engine, then fail that spawn.
    let child_token = t
        .fake
        .calls()
        .into_iter()
        .rev()
        .find_map(|c| match c {
            FakeCall::Start {
                thread_id,
                mcp_token,
                ..
            } if thread_id == child => Some(mcp_token),
            _ => None,
        })
        .expect("child start token");
    assert!(t.fake.crash(&child, "session gone"));
    eventually("child session dropped", || {
        t.host.mcp().grant(&child_token).is_none()
    })
    .await;
    t.fake.set_script(FakeScript {
        fail_start: Some("run 2 spawn failed".into()),
        ..manual()
    });
    send(&t, &child, "stale-run2", "run 2", InputMode::Followup).await;
    eventually("parent got run 2 failure report", || {
        events(&t, &bot)
            .iter()
            .filter(|e| matches!(e, LogEvent::ChildReported(r) if r.child_thread_id == child))
            .count()
            == 2
    })
    .await;
    let second = events(&t, &bot)
        .into_iter()
        .filter_map(|e| match e {
            LogEvent::ChildReported(r) if r.child_thread_id == child => Some(r),
            _ => None,
        })
        .nth(1)
        .expect("second ChildReported");
    assert_eq!(second.status, ChildResultStatus::Failed, "{second:?}");
    assert!(
        second.summary.contains("run 2 spawn failed"),
        "expected run 2 reason, got: {second:?}"
    );
    assert!(
        !second.summary.contains("run 1 ok") && !second.summary.contains("run 1 assistant answer"),
        "stale run 1 report/answer leaked into run 2: {second:?}"
    );
}

#[tokio::test]
async fn operation_handoff_reads_store_without_an_active_run() {
    use goat2_host::api::HandoffObservation;
    let t = setup(manual()).await;
    let id = start_user_thread(&t, "operation-handoff-read", None).await;
    let opened = |id: &str| {
        LogEvent::RequestOpened(goat2_contracts::RequestOpened {
            response_mode: None,
            restart_questions: None,
            resumed_after_restart: None,
            computer_use_app: None,
            opened_at: None,
            request_id: id.into(),
            run_id: None,
            item_id: None,
            kind: RequestKind::Approval,
            summary: "Approve".into(),
            context: None,
            options: None,
            recommended: None,
            item: None,
            origin: None,
            expires_at: None,
            secret: None,
            handoff: None,
            code_cell_approval: None,
        })
    };
    let closed = |id: &str, outcome| {
        LogEvent::RequestResolved(goat2_contracts::RequestResolved {
            request_id: id.into(),
            outcome,
            option_id: None,
            text: None,
            answers: None,
        })
    };
    t.host
        .store()
        .append(
            &id,
            vec![
                opened("r-pending"),
                opened("r-denied"),
                opened("r-approved"),
                closed("r-denied", RequestOutcome::Decline),
                closed("r-approved", RequestOutcome::Accept),
            ],
        )
        .unwrap();
    assert!(!running(&t, &id), "handoff is read with no active run");
    assert_eq!(
        t.host.mcp().handoff_read(&id, "r-pending").await.unwrap(),
        HandoffObservation::Pending
    );
    assert_eq!(
        t.host.mcp().handoff_read(&id, "r-denied").await.unwrap(),
        HandoffObservation::Cancelled
    );
    assert_eq!(
        t.host.mcp().handoff_read(&id, "r-approved").await.unwrap(),
        HandoffObservation::Unknown
    );
    let missing = t
        .host
        .mcp()
        .handoff_read(&id, "does-not-exist")
        .await
        .unwrap_err();
    assert_eq!(missing.reason, "not_found");
    let busy = start_user_thread(&t, "operation-handoff-busy", Some("work")).await;
    eventually("busy run", || running(&t, &busy)).await;
    t.host
        .store()
        .append(&busy, vec![opened("r-busy")])
        .unwrap();
    let observed = tokio::time::timeout(
        Duration::from_secs(1),
        t.host.mcp().handoff_read(&busy, "r-busy"),
    )
    .await
    .unwrap()
    .unwrap();
    assert_eq!(observed, HandoffObservation::Pending);
    assert_eq!(
        t.host
            .mcp()
            .handoff_read(&busy, "r-pending")
            .await
            .unwrap_err()
            .reason,
        "not_found"
    );
}

#[tokio::test]
async fn operation_handoff_pages_past_unknown_only_events() {
    use goat2_host::api::HandoffObservation;
    let keep = tempfile::tempdir().unwrap();
    let path = keep.path().to_path_buf();
    let (id, head) = first_generation(path.clone(), |t| {
        Box::pin(async move {
            let id = start_user_thread(&t, "handoff-skipped-page", None).await;
            let opened = goat2_contracts::RequestOpened {
                response_mode: None,
                restart_questions: None,
                resumed_after_restart: None,
                computer_use_app: None,
                opened_at: None,
                request_id: "older-approval".into(),
                run_id: None,
                item_id: None,
                kind: RequestKind::Approval,
                summary: "Approve".into(),
                context: None,
                options: None,
                recommended: None,
                item: None,
                origin: None,
                expires_at: None,
                secret: None,
                handoff: None,
                code_cell_approval: None,
            };
            t.host
                .store()
                .append(&id, vec![LogEvent::RequestOpened(opened)])
                .unwrap();
            let head = t.host.store().last_seq(&id).unwrap();
            (id, head)
        })
    });
    let log = path.join("threads").join(id.as_str()).join("goat.jsonl");
    let mut file = std::fs::OpenOptions::new().append(true).open(log).unwrap();
    use std::io::Write;
    for seq in head + 1..=head + 600 {
        writeln!(
            file,
            "{{\"v\":1,\"seq\":{seq},\"at\":\"2026-11-29T00:00:00Z\",\"type\":\"future.thing\"}}"
        )
        .unwrap();
    }
    let resolved = LogEvent::RequestResolved(goat2_contracts::RequestResolved {
        request_id: "older-approval".into(),
        outcome: RequestOutcome::Decline,
        option_id: None,
        text: None,
        answers: None,
    });
    let line = goat2_contracts::LogLine::new(head + 601, "2026-11-29T00:00:00Z", resolved);
    writeln!(file, "{}", serde_json::to_string(&line).unwrap()).unwrap();
    for seq in head + 602..=head + 901 {
        writeln!(
            file,
            "{{\"v\":1,\"seq\":{seq},\"at\":\"2026-11-29T00:00:00Z\",\"type\":\"future.thing\"}}"
        )
        .unwrap();
    }
    drop(file);
    let t = open_at(&path, None, FakeEngine::new(manual()), 2).await;
    assert!(!running(&t, &id));
    let before = t.host.store().last_seq(&id).unwrap() + 1;
    let (lines, has_more) = t.host.store().read_page(&id, before, 256).unwrap();
    assert!(
        lines.is_empty() && has_more,
        "activation: page contains only skipped events"
    );
    let index = goat2_host::search::SearchIndex::open(&path).unwrap();
    let wrapper = goat2_host::search::SearchingStore::new(t.host.store().clone(), index);
    let (lines, has_more, first_seq) =
        goat2_host::store::ThreadStore::read_page_cursor(&wrapper, &id, before, 256).unwrap();
    assert!(lines.is_empty() && has_more && first_seq.is_some());
    assert_eq!(
        t.host
            .mcp()
            .handoff_read(&id, "older-approval")
            .await
            .unwrap(),
        HandoffObservation::Cancelled
    );
}

#[tokio::test]
async fn mcp_and_agent_thread_send_steers_by_default_and_keeps_explicit_queue_modes() {
    use goat2_host::api::ThreadSendArgs;
    let t = setup(manual()).await;
    let parent = start_user_thread(&t, "steer-parent", Some("parent go")).await;
    let foreign_target = start_user_thread(&t, "steer-foreign", Some("foreign go")).await;
    eventually("parent and foreign running", || {
        running(&t, &parent) && running(&t, &foreign_target)
    })
    .await;

    // Set both targets to FollowUpMode::Followup so uncoerced sends would queue instead of steer.
    for target in [&parent, &foreign_target] {
        t.host
            .command(ClientFrame::ChangeThread {
                machine: None,
                req_id: format!("req-followup-{target}"),
                client_request_id: format!("followup-{target}"),
                thread_id: target.clone(),
                model_selection: None,
                runtime_mode: None,
                interaction_mode: None,
                follow_up_mode: Some(goat2_contracts::FollowUpMode::Followup),
            })
            .await
            .unwrap();
    }

    // Human UI sends with Followup and Collect remain queued (uncoerced).
    send(
        &t,
        &foreign_target,
        "human-followup",
        "human followup",
        InputMode::Followup,
    )
    .await;
    send(
        &t,
        &foreign_target,
        "human-collect",
        "human collect",
        InputMode::Collect,
    )
    .await;
    let human_fold = t.host.store().fold(&foreign_target).unwrap();
    assert_eq!(human_fold.queued_inputs.len(), 2);
    assert_eq!(human_fold.queued_inputs[0].mode, InputMode::Followup);
    assert_eq!(human_fold.queued_inputs[1].mode, InputMode::Collect);
    assert_eq!(steers_of(&t, &foreign_target), 0);

    // Parent launches a child and sets the child to FollowUpMode::Followup.
    let me = caller(&t, &parent).await;
    let child = child_id(
        &t.host
            .mcp()
            .thread_start(
                &me,
                ThreadStartMcpInput {
                    capabilities: None,
                    interaction_mode: None,
                    task: "child go".into(),
                    ..thread_start_input("")
                },
            )
            .await,
    );
    eventually("child running", || running(&t, &child)).await;
    t.host
        .command(ClientFrame::ChangeThread {
            machine: None,
            req_id: "req-followup-child".into(),
            client_request_id: "followup-child".into(),
            thread_id: child.clone(),
            model_selection: None,
            runtime_mode: None,
            interaction_mode: None,
            follow_up_mode: Some(goat2_contracts::FollowUpMode::Followup),
        })
        .await
        .unwrap();

    // Parent -> child MCP sends: no mode steers into the active run; explicit Followup and
    // Collect wait in the queue as asked.
    for (idx, requested_mode) in [None, Some(InputMode::Followup), Some(InputMode::Collect)]
        .into_iter()
        .enumerate()
    {
        let res = t
            .host
            .mcp()
            .thread_send(
                &me,
                ThreadSendArgs {
                    thread_id: child.clone(),
                    host: None,
                    text: format!("parent-to-child-{idx}"),
                    mode: requested_mode,
                    client_request_id: Some(format!("p2c-{idx}")),
                    wait_for_reply: None,
                    wait_timeout_ms: None,
                    reply_to: None,
                    attachments: None,
                },
            )
            .await;
        assert!(matches!(res, SurfaceResult::Ok { .. }), "{res:?}");
    }
    eventually("the parent->child send without a mode steered", || {
        steers_of(&t, &child) == 1
    })
    .await;
    let child_queue: Vec<_> = t
        .host
        .store()
        .fold(&child)
        .unwrap()
        .queued_inputs
        .into_iter()
        .map(|q| (q.text, q.mode))
        .collect();
    assert_eq!(
        child_queue,
        vec![
            ("parent-to-child-1".into(), InputMode::Followup),
            ("parent-to-child-2".into(), InputMode::Collect),
        ]
    );

    // Foreign thread -> Followup-mode thread: the same for None, Followup, and Collect.
    for (idx, requested_mode) in [None, Some(InputMode::Followup), Some(InputMode::Collect)]
        .into_iter()
        .enumerate()
    {
        let res = t
            .host
            .mcp()
            .thread_send(
                &me,
                ThreadSendArgs {
                    thread_id: foreign_target.clone(),
                    host: None,
                    text: format!("foreign-{idx}"),
                    mode: requested_mode,
                    client_request_id: Some(format!("f2t-{idx}")),
                    wait_for_reply: None,
                    wait_timeout_ms: None,
                    reply_to: None,
                    attachments: None,
                },
            )
            .await;
        assert!(matches!(res, SurfaceResult::Ok { .. }), "{res:?}");
    }
    eventually("the foreign send without a mode steered", || {
        steers_of(&t, &foreign_target) == 1
    })
    .await;
    // Human followup/collect items stay untouched in the queue, followed by the explicit sends.
    let human_still_queued: Vec<_> = t
        .host
        .store()
        .fold(&foreign_target)
        .unwrap()
        .queued_inputs
        .into_iter()
        .map(|q| (q.text, q.mode))
        .collect();
    assert_eq!(
        human_still_queued,
        vec![
            ("human followup".into(), InputMode::Followup),
            ("human collect".into(), InputMode::Collect),
            ("foreign-1".into(), InputMode::Followup),
            ("foreign-2".into(), InputMode::Collect),
        ]
    );

    // Unknown mode is still rejected with invalid_params before coercion.
    let invalid = t
        .host
        .mcp()
        .thread_send(
            &me,
            ThreadSendArgs {
                thread_id: child.clone(),
                host: None,
                text: "bad mode".into(),
                mode: Some(InputMode::Unknown("queue".into())),
                client_request_id: Some("bad-mode-1".into()),
                wait_for_reply: None,
                wait_timeout_ms: None,
                reply_to: None,
                attachments: None,
            },
        )
        .await;
    assert!(
        matches!(invalid, SurfaceResult::Error { ref error } if error.reason == "invalid_params"),
        "{invalid:?}"
    );

    // Explicit Interrupt still interrupts (recorded as InputMode::Interrupt).
    let interrupted = t
        .host
        .mcp()
        .thread_send(
            &me,
            ThreadSendArgs {
                thread_id: child.clone(),
                host: None,
                text: "stop and pivot".into(),
                mode: Some(InputMode::Interrupt),
                client_request_id: Some("interrupt-child".into()),
                wait_for_reply: None,
                wait_timeout_ms: None,
                reply_to: None,
                attachments: None,
            },
        )
        .await;
    assert!(
        matches!(interrupted, SurfaceResult::Ok { .. }),
        "{interrupted:?}"
    );
    let accepted_interrupt = events(&t, &child).into_iter().any(|ev| {
        matches!(
            ev,
            LogEvent::InputAccepted(a)
                if a.text == "stop and pivot" && a.mode == InputMode::Interrupt
        )
    });
    assert!(accepted_interrupt, "Interrupt mode must be preserved");
}

#[tokio::test]
async fn child_wake_steers_into_running_followup_parent_and_degrades_without_steering() {
    // 1) Steerable engine: child completion wake steers into a running Followup-mode parent.
    {
        let t = setup(manual()).await;
        let parent = start_user_thread(&t, "wake-parent-steer", Some("parent go")).await;
        eventually("parent running", || running(&t, &parent)).await;
        t.host
            .command(ClientFrame::ChangeThread {
                machine: None,
                req_id: "req-wake-followup".into(),
                client_request_id: "wake-followup".into(),
                thread_id: parent.clone(),
                model_selection: None,
                runtime_mode: None,
                interaction_mode: None,
                follow_up_mode: Some(goat2_contracts::FollowUpMode::Followup),
            })
            .await
            .unwrap();
        let me = caller(&t, &parent).await;
        let child = child_id(
            &t.host
                .mcp()
                .thread_start(
                    &me,
                    ThreadStartMcpInput {
                        capabilities: None,
                        interaction_mode: None,
                        task: "child work".into(),
                        ..thread_start_input("")
                    },
                )
                .await,
        );
        eventually("child running", || running(&t, &child)).await;
        t.fake.finish_turn(&child, "child done");

        eventually("child wake steered into running parent", || {
            steers_of(&t, &parent) == 1
        })
        .await;
        assert!(events(&t, &parent).into_iter().any(|ev| {
            matches!(
                ev,
                LogEvent::InputAccepted(a)
                    if matches!(a.from, InputSource::Child { ref thread_id } if thread_id == &child)
                        && a.mode == InputMode::Steer
            )
        }));
    }

    // 2) Engine without steering: child completion wake degrades cleanly to Followup.
    {
        let t = setup(manual()).await;
        t.fake.without_steering();
        let parent = start_user_thread(&t, "wake-parent-nosteer", Some("parent go")).await;
        eventually("parent running", || running(&t, &parent)).await;
        t.host
            .command(ClientFrame::ChangeThread {
                machine: None,
                req_id: "req-wake-nosteer-followup".into(),
                client_request_id: "wake-nosteer-followup".into(),
                thread_id: parent.clone(),
                model_selection: None,
                runtime_mode: None,
                interaction_mode: None,
                follow_up_mode: Some(goat2_contracts::FollowUpMode::Followup),
            })
            .await
            .unwrap();
        let me = caller(&t, &parent).await;
        let child = child_id(
            &t.host
                .mcp()
                .thread_start(
                    &me,
                    ThreadStartMcpInput {
                        capabilities: None,
                        interaction_mode: None,
                        task: "child work".into(),
                        ..thread_start_input("")
                    },
                )
                .await,
        );
        eventually("child running", || running(&t, &child)).await;
        t.fake.finish_turn(&child, "child done");

        eventually("child wake accepted as followup", || {
            events(&t, &parent).into_iter().any(|ev| {
                matches!(
                    ev,
                    LogEvent::InputAccepted(a)
                        if matches!(a.from, InputSource::Child { ref thread_id } if thread_id == &child)
                )
            })
        })
        .await;
        assert!(events(&t, &parent).into_iter().any(|ev| {
            matches!(
                ev,
                LogEvent::InputAccepted(a)
                    if matches!(a.from, InputSource::Child { ref thread_id } if thread_id == &child)
                        && a.mode == InputMode::Followup
            )
        }));
        assert_eq!(steers_of(&t, &parent), 0);
    }
}

fn auth_complete_frame(key: &str, flow: &str, address: &str) -> ClientFrame {
    serde_json::from_value(serde_json::json!({
        "type": "provider_auth_complete", "reqId": "r", "clientRequestId": key,
        "instanceId": "codex", "flowId": flow, "callbackUrl": address
    }))
    .unwrap()
}

/// v1 provider.auth.complete: the address a browser came back to reaches the driver for the
/// running flow only, a retry is answered from the dedupe, and nothing the host writes keeps the
/// sign-in code in it.
#[tokio::test]
async fn a_pasted_sign_in_address_reaches_the_driver_and_is_never_kept() {
    let t = setup(manual()).await;
    let method: goat2_contracts::ProviderAuthMethod = serde_json::from_value(serde_json::json!({
        "id": "chatgpt", "name": "Sign in with ChatGPT", "description": null, "type": "agent"
    }))
    .unwrap();
    t.fake.set_provider_setup(
        Some((vec![method], auth_state("codex", "waiting", None))),
        None,
    );
    t.fake.set_probe(Ok(ready_probe("0.167.0")));
    t.host.command(refresh("pc-0", None)).await.unwrap();
    // No flow yet: refused before the driver.
    let code = "CODE-never-kept-5d1e";
    let address = format!("http://localhost:1455/auth/callback?code={code}&state=s1");
    let early = t
        .host
        .command(auth_complete_frame("pc-1", "flow-1", &address))
        .await
        .unwrap_err();
    assert_eq!(early.reason, "provider_not_found");
    t.host.command(auth_start("pc-2")).await.unwrap();
    let answered = t
        .host
        .command(auth_complete_frame("pc-3", "flow-1", &address))
        .await
        .unwrap();
    assert_eq!(
        answered.auth_state.unwrap().phase,
        goat2_contracts::ProviderAuthPhase::Verifying
    );
    assert_eq!(t.fake.auth_completions(), vec!["flow-1".to_owned()]);
    let again = t
        .host
        .command(auth_complete_frame("pc-3", "flow-1", &address))
        .await
        .unwrap();
    assert_eq!(again.deduped, Some(true));
    assert_eq!(t.fake.auth_completions().len(), 1);
    let stale = t
        .host
        .command(auth_complete_frame("pc-4", "flow-0", &address))
        .await
        .unwrap_err();
    assert_eq!(stale.reason, "provider_not_found");
    assert_eq!(t.fake.auth_completions().len(), 1);
    let mut files = Vec::new();
    files_under(t._dir.as_ref().unwrap().path(), &mut files);
    assert!(!files.is_empty());
    for file in files {
        let bytes = std::fs::read(&file).unwrap_or_default();
        assert!(
            !String::from_utf8_lossy(&bytes).contains(code),
            "the sign-in code reached {}",
            file.display()
        );
    }
}

/// v1 server.updateProvider and provider.install.remove: a provider without an install recipe
/// (every stand-in engine) is refused with GOAT 1's sentence and nothing runs; a CLI this host did
/// not install is never removed.
#[tokio::test]
async fn update_and_remove_refuse_what_the_host_cannot_update_or_did_not_install() {
    let t = setup(manual()).await;
    t.fake.set_probe(Ok(ready_probe("0.167.0")));
    t.host.command(refresh("ur-0", None)).await.unwrap();
    let frame = |kind: &str, key: &str| -> ClientFrame {
        serde_json::from_value(serde_json::json!({
            "type": kind, "reqId": "r", "clientRequestId": key, "instanceId": "codex"
        }))
        .unwrap()
    };
    let update = t
        .host
        .command(frame("update_provider", "ur-1"))
        .await
        .unwrap_err();
    assert_eq!(update.reason, "not_available");
    assert_eq!(
        update.message,
        "This provider does not support one-click updates."
    );
    let remove = t
        .host
        .command(frame("provider_install_remove", "ur-2"))
        .await
        .unwrap_err();
    assert_eq!(remove.reason, "not_available");
    let missing: ClientFrame = serde_json::from_value(serde_json::json!({
        "type": "update_provider", "reqId": "r", "clientRequestId": "ur-3", "instanceId": "nobody"
    }))
    .unwrap();
    assert_eq!(
        t.host.command(missing).await.unwrap_err().reason,
        "provider_not_found"
    );
    let codex = eventually_provider(&t, |_| true).await;
    assert!(codex.install.is_none(), "nothing ran: {:?}", codex.install);
}
