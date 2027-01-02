use std::sync::{Arc, Mutex};

use futures_util::future::BoxFuture;
use goat2_contracts::{
    DeliveredAs, DeliveryOutcome, EngineDriver, EngineRef, InputDelivered, InputSource, LogEvent,
    ProjectId, RunFinished, RunId, RunOutcome, RunStarted, RuntimeMode, ThreadChanged,
    ThreadCreated, ThreadId, ThreadKind,
};
use goat2_host_ports::core::fork::source::read_source_lines;
use goat2_host_store::{LaneAStore, ThreadStore};
use goat2_host_worktree::carry::teleport::{
    DispatchResult, GraceShutdownOutcome, ReconciliationResolution, SourceQueueSnapshot,
    TeleportDriver, TeleportError, TeleportLedger, TeleportRequest,
};
use serde_json::json;

use super::*;
use crate::api::{Caller, ErrorCode, SurfaceResult};

struct FakeDriver {
    queue: SourceQueueSnapshot,
    dispatch: DispatchResult,
    unarchive_calls: Arc<Mutex<usize>>,
    dispatched_notes: Arc<Mutex<Vec<Option<String>>>>,
}

impl FakeDriver {
    fn new(queue: SourceQueueSnapshot, dispatch: DispatchResult) -> Self {
        Self {
            queue,
            dispatch,
            unarchive_calls: Arc::new(Mutex::new(0)),
            dispatched_notes: Arc::new(Mutex::new(Vec::new())),
        }
    }
}

impl TeleportDriver for FakeDriver {
    fn inspect_queue<'a>(
        &'a self,
        _: &'a str,
    ) -> BoxFuture<'a, Result<SourceQueueSnapshot, TeleportError>> {
        Box::pin(async move { Ok(self.queue.clone()) })
    }
    fn grace_shutdown<'a>(
        &'a self,
        _: &'a str,
        _: u64,
    ) -> BoxFuture<'a, Result<GraceShutdownOutcome, TeleportError>> {
        Box::pin(async move {
            Ok(GraceShutdownOutcome {
                had_active_turn: self.queue.active_run_id.is_some(),
                stopped_subagents: self.queue.running_subagents,
                quiesced: true,
                elapsed_ms: 40,
            })
        })
    }
    fn transfer_workspace<'a>(
        &'a self,
        _: &'a TeleportRequest,
    ) -> BoxFuture<'a, Result<Option<String>, TeleportError>> {
        Box::pin(async move { Ok(Some("/remote/wt/carried".to_owned())) })
    }
    fn archive_source<'a>(&'a self, _: &'a str) -> BoxFuture<'a, Result<(), TeleportError>> {
        Box::pin(async move { Ok(()) })
    }
    fn unarchive_source<'a>(&'a self, _: &'a str) -> BoxFuture<'a, Result<(), TeleportError>> {
        Box::pin(async move {
            *self.unarchive_calls.lock().expect("lock") += 1;
            Ok(())
        })
    }
    fn dispatch_destination<'a>(
        &'a self,
        req: &'a TeleportRequest,
        _: &'a str,
        _: Option<&'a str>,
    ) -> BoxFuture<'a, DispatchResult> {
        let note = req.continue_with.as_ref().map(|n| n.as_str().to_owned());
        Box::pin(async move {
            self.dispatched_notes.lock().expect("lock").push(note);
            self.dispatch.clone()
        })
    }
}

fn caller() -> Caller {
    Caller {
        thread_id: ThreadId::new("thr-agent-1"),
        run_id: RunId::new("run-1"),
        process_generation: 1,
        kind: ThreadKind::User,
    }
}

fn input_accepted(input_id: &str, req_id: &str, text: &str) -> LogEvent {
    let val = json!({
        "inputId": input_id, "from": InputSource::User,
        "mode": "followup", "text": text, "clientRequestId": req_id
    });
    LogEvent::InputAccepted(serde_json::from_value(val).expect("InputAccepted"))
}

fn seed_thread(
    store: &dyn ThreadStore,
    id: &str,
    cwd: &str,
    driver: EngineDriver,
    side_chat_of: Option<&str>,
) -> ThreadId {
    let tid = ThreadId::new(id);
    let prov = if driver == EngineDriver::ClaudeAgent {
        "claude"
    } else {
        "codex"
    };
    let created: ThreadCreated = serde_json::from_value(json!({
        "kind": "user", "title": format!("Thread {id}"), "projectId": "proj-a",
        "sideChatOf": side_chat_of, "followUpMode": "steer",
        "engine": { "providerInstanceId": prov, "modelSelection": { "instanceId": prov, "model": "m" },
            "runtimeMode": "full-access", "cwd": cwd }
    }))
    .expect("ThreadCreated");
    store.create(&tid, created).expect("create");
    let run_id: RunId = format!("run-{id}-1").into();
    let in_id = format!("in-{id}-1");
    let events = vec![
        LogEvent::ThreadChanged(Box::new(ThreadChanged {
            pinned_at: Some(Some("2027-01-01T00:00:00Z".to_owned())),
            ..Default::default()
        })),
        input_accepted(&in_id, &format!("req-{id}-1"), &format!("Question in {id}")),
        LogEvent::RunStarted(RunStarted {
            run_id: run_id.clone(),
            input_ids: vec![in_id.clone().into()],
            generation: 1,
            engine_ref: Some(EngineRef {
                driver,
                id: format!("sess-{id}-1"),
            }),
        }),
        LogEvent::InputDelivered(InputDelivered {
            input_id: in_id.into(),
            run_id: run_id.clone(),
            delivered_as: DeliveredAs::Turn,
            outcome: DeliveryOutcome::Accepted,
        }),
        LogEvent::RunFinished(RunFinished {
            run_id,
            outcome: RunOutcome::Completed,
            stopped_by: None,
            reason: None,
            token_usage: None,
            model_unavailable: None,
        }),
    ];
    store.append(&tid, events).expect("append");
    tid
}

fn tp_args(confirm: bool, req_id: &str, note: &str) -> WorkspaceTeleportArgs {
    WorkspaceTeleportArgs {
        thread_id: None,
        target_host: "host-b".to_owned(),
        confirm,
        continue_with: Some(note.to_owned()),
        grace_shutdown_secs: Some(30),
        client_request_id: req_id.to_owned(),
    }
}

#[tokio::test]
async fn mcp_teleport_refuses_unconfirmed_and_queued_messages_fail_closed() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let ledger = TeleportLedger::open(tmp.path());
    let ok = DispatchResult::Started {
        destination_thread_id: "thr-dst-1".to_owned(),
        destination_worktree: None,
    };

    let d1 = FakeDriver::new(SourceQueueSnapshot::default(), ok.clone());
    let r1 = execute_workspace_teleport(
        &ledger,
        &d1,
        &caller(),
        &RuntimeMode::FullAccess,
        "host-a",
        tp_args(false, "tp-unconfirmed", "finish migration"),
        1_700_000_000_000,
    )
    .await;
    assert!(matches!(r1, SurfaceResult::Error { ref error }
        if error.code == ErrorCode::FailedPrecondition && error.reason == "teleport_unconfirmed"));

    let q = SourceQueueSnapshot {
        queued_messages: 1,
        queue_paused: false,
        ..Default::default()
    };
    let d2 = FakeDriver::new(q, ok);
    let r2 = execute_workspace_teleport(
        &ledger,
        &d2,
        &caller(),
        &RuntimeMode::FullAccess,
        "host-a",
        tp_args(true, "tp-queued", "finish migration"),
        1_700_000_000_001,
    )
    .await;
    assert!(matches!(r2, SurfaceResult::Error { ref error }
        if error.code == ErrorCode::FailedPrecondition && error.reason == "queued_messages_pending"));
}

#[tokio::test]
async fn mcp_teleport_unknown_outcome_enforces_split_brain_guard_and_reconciles() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let ledger = TeleportLedger::open(tmp.path());
    let driver = FakeDriver::new(
        SourceQueueSnapshot::default(),
        DispatchResult::Unknown {
            reason: "timeout after peer write".to_owned(),
        },
    );

    let SurfaceResult::Ok { value, .. } = execute_workspace_teleport(
        &ledger,
        &driver,
        &caller(),
        &RuntimeMode::FullAccess,
        "host-a",
        tp_args(true, "tp-unknown-1", "Verify CI checks on host-b"),
        1_700_000_000_010,
    )
    .await
    else {
        panic!("expected ok reconciliation envelope");
    };
    assert_eq!(value["status"], "reconciliation_required");
    assert_eq!(value["outcome"], "unknown");
    assert_eq!(value["sourceArchived"], true);
    assert_eq!(value["autoResumeProhibited"], true);
    assert_eq!(*driver.unarchive_calls.lock().expect("lock"), 0);
    assert_eq!(
        *driver.dispatched_notes.lock().expect("lock"),
        vec![Some("Verify CI checks on host-b".to_owned())]
    );

    let blocked =
        guard_source_execution_surface(&ledger, &caller().thread_id).expect_err("blocked");
    assert!(
        matches!(*blocked, SurfaceResult::Error { ref error } if error.reason == "split_brain_guard_active")
    );

    let rec = reconcile_workspace_teleport(
        &ledger,
        &caller().thread_id,
        ReconciliationResolution::VerifiedAbsentAtDestination {
            operator_note: "Confirmed host-b has no continuation thread.".to_owned(),
        },
        1_700_000_000_020,
    );
    assert!(matches!(rec, SurfaceResult::Ok { .. }));
    guard_source_execution_surface(&ledger, &caller().thread_id)
        .expect("unblocked after reconcile");
}

#[test]
fn cross_project_thread_move_preserves_full_history_metadata_and_blocks_queued() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let (proj_a, proj_b) = (tmp.path().join("project-a"), tmp.path().join("project-b"));
    std::fs::create_dir_all(&proj_a).expect("mkdir a");
    std::fs::create_dir_all(&proj_b).expect("mkdir b");
    let (store, _) = LaneAStore::open(&tmp.path().join("data")).expect("open store");
    let (cwd_a, cwd_b) = (proj_a.display().to_string(), proj_b.display().to_string());

    let main_id = seed_thread(
        &store,
        "thr-claude-main",
        &cwd_a,
        EngineDriver::ClaudeAgent,
        None,
    );
    let side_id = seed_thread(
        &store,
        "thr-claude-side",
        &cwd_a,
        EngineDriver::ClaudeAgent,
        Some("thr-claude-main"),
    );
    let before = read_source_lines(&store, &main_id).expect("before");

    let move_args = |id: &ThreadId, key: &str| ThreadMoveProjectArgs {
        thread_id: id.clone(),
        target_project_id: Some(ProjectId::new("proj-b")),
        target_workspace_root: cwd_b.clone(),
        client_request_id: key.to_owned(),
    };
    let SurfaceResult::Ok { value, .. } = move_thread_to_project(
        &store,
        &move_args(&main_id, "move-1"),
        Some(&RuntimeMode::FullAccess),
    ) else {
        panic!("expected move to succeed");
    };
    let receipt: ThreadMoveProjectReceipt = serde_json::from_value(value).expect("receipt");
    assert_eq!(receipt.previous_project_id, Some(ProjectId::new("proj-a")));
    assert_eq!(receipt.project_id, Some(ProjectId::new("proj-b")));
    assert_eq!(receipt.moved_side_chat_ids, vec![side_id.clone()]);
    assert_eq!(receipt.preserved_history_events, before.len());
    assert!(receipt.session_carryover_armed);

    let after = read_source_lines(&store, &main_id).expect("after");
    assert!(after.len() > before.len());
    for (b, a) in before.iter().zip(after.iter()) {
        assert_eq!((b.seq, &b.event), (a.seq, &a.event));
    }
    let updated = store.card(&main_id).expect("updated");
    assert_eq!(updated.title, "Thread thr-claude-main");
    assert_eq!(updated.pinned_at.as_deref(), Some("2027-01-01T00:00:00Z"));
    assert_eq!(updated.project_id, Some(ProjectId::new("proj-b")));
    assert_eq!(
        std::fs::canonicalize(updated.resolved_cwd()).expect("c1"),
        std::fs::canonicalize(&proj_b).expect("c2")
    );
    assert!(
        store
            .fold(&main_id)
            .expect("fold")
            .branch_state
            .and_then(|b| b.pending_carryover)
            .is_some()
    );
    assert_eq!(
        store.card(&side_id).expect("side").project_id,
        Some(ProjectId::new("proj-b"))
    );

    // Queued message blocks cross-project move without writing anything.
    let queued_id = seed_thread(&store, "thr-queued", &cwd_a, EngineDriver::Codex, None);
    store
        .append(&queued_id, vec![input_accepted("in-q", "req-q", "waiting")])
        .expect("append");
    let seq_before = store.card(&queued_id).expect("card").applied_seq;
    let refused = move_thread_to_project(
        &store,
        &move_args(&queued_id, "move-q"),
        Some(&RuntimeMode::FullAccess),
    );
    assert!(
        matches!(refused, SurfaceResult::Error { ref error } if error.reason == "thread_running")
    );
    assert_eq!(
        store.card(&queued_id).expect("card").applied_seq,
        seq_before
    );
    assert_eq!(
        store.card(&queued_id).expect("card").project_id,
        Some(ProjectId::new("proj-a"))
    );
}
