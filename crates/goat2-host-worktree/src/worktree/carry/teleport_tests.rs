use std::sync::{Arc, Mutex};

use futures_util::future::BoxFuture;

use super::*;

#[derive(Debug, Default)]
struct RecordedCalls {
    grace_shutdown_calls: Vec<u64>,
    transfer_calls: usize,
    archive_calls: usize,
    unarchive_calls: usize,
    dispatch_calls: Vec<(String, Option<String>)>,
}

struct MockDriver {
    queues: Mutex<Vec<SourceQueueSnapshot>>,
    grace_outcome: GraceShutdownOutcome,
    transfer_result: Result<Option<String>, TeleportError>,
    dispatch_result: DispatchResult,
    calls: Arc<Mutex<RecordedCalls>>,
}

impl MockDriver {
    fn new(queue: SourceQueueSnapshot, dispatch_result: DispatchResult) -> Self {
        Self {
            queues: Mutex::new(vec![queue]),
            grace_outcome: GraceShutdownOutcome {
                had_active_turn: false,
                stopped_subagents: 0,
                quiesced: true,
                elapsed_ms: 120,
            },
            transfer_result: Ok(Some("/remote/worktrees/wt-1".to_owned())),
            dispatch_result,
            calls: Arc::new(Mutex::new(RecordedCalls::default())),
        }
    }

    fn with_queues(mut self, queues: Vec<SourceQueueSnapshot>) -> Self {
        self.queues = Mutex::new(queues);
        self
    }

    fn with_grace_outcome(mut self, outcome: GraceShutdownOutcome) -> Self {
        self.grace_outcome = outcome;
        self
    }
}

impl TeleportDriver for MockDriver {
    fn inspect_queue<'a>(
        &'a self,
        _thread_id: &'a str,
    ) -> BoxFuture<'a, Result<SourceQueueSnapshot, TeleportError>> {
        Box::pin(async move {
            let mut guard = self.queues.lock().expect("queues lock");
            if guard.len() > 1 {
                Ok(guard.remove(0))
            } else {
                Ok(guard.first().cloned().unwrap_or_default())
            }
        })
    }

    fn grace_shutdown<'a>(
        &'a self,
        _thread_id: &'a str,
        grace_secs: u64,
    ) -> BoxFuture<'a, Result<GraceShutdownOutcome, TeleportError>> {
        Box::pin(async move {
            self.calls
                .lock()
                .expect("calls lock")
                .grace_shutdown_calls
                .push(grace_secs);
            Ok(self.grace_outcome.clone())
        })
    }

    fn transfer_workspace<'a>(
        &'a self,
        _request: &'a TeleportRequest,
    ) -> BoxFuture<'a, Result<Option<String>, TeleportError>> {
        Box::pin(async move {
            self.calls.lock().expect("calls lock").transfer_calls += 1;
            self.transfer_result.clone()
        })
    }

    fn archive_source<'a>(
        &'a self,
        _thread_id: &'a str,
    ) -> BoxFuture<'a, Result<(), TeleportError>> {
        Box::pin(async move {
            self.calls.lock().expect("calls lock").archive_calls += 1;
            Ok(())
        })
    }

    fn unarchive_source<'a>(
        &'a self,
        _thread_id: &'a str,
    ) -> BoxFuture<'a, Result<(), TeleportError>> {
        Box::pin(async move {
            self.calls.lock().expect("calls lock").unarchive_calls += 1;
            Ok(())
        })
    }

    fn dispatch_destination<'a>(
        &'a self,
        request: &'a TeleportRequest,
        dispatch_request_id: &'a str,
        _destination_worktree: Option<&'a str>,
    ) -> BoxFuture<'a, DispatchResult> {
        let note = request
            .continue_with
            .as_ref()
            .map(|n| n.as_str().to_owned());
        let id = dispatch_request_id.to_owned();
        Box::pin(async move {
            self.calls
                .lock()
                .expect("calls lock")
                .dispatch_calls
                .push((id, note));
            self.dispatch_result.clone()
        })
    }
}

fn base_request(confirmed: bool) -> TeleportRequest {
    TeleportRequest {
        teleport_id: "tp-001".to_owned(),
        thread_id: "thr-src-1".to_owned(),
        source_node_id: "node-alpha".to_owned(),
        target_node_id: "node-beta".to_owned(),
        confirmed,
        continue_with: Some(
            ContinueWithNote::parse("Run integration tests and open PR.").expect("valid note"),
        ),
        grace_shutdown_secs: 45,
    }
}

#[tokio::test]
async fn unconfirmed_teleport_is_refused_fail_closed_before_side_effects() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let ledger = TeleportLedger::open(tmp.path());
    let driver = MockDriver::new(
        SourceQueueSnapshot::default(),
        DispatchResult::Started {
            destination_thread_id: "thr-dst-1".to_owned(),
            destination_worktree: None,
        },
    );

    let err = run_teleport(&ledger, &driver, base_request(false), 1_700_000_000_000)
        .await
        .expect_err("unconfirmed teleport must fail closed");
    assert_eq!(err.refusal, TeleportRefusal::Unconfirmed);
    assert_eq!(err.refusal.code(), "teleport_unconfirmed");

    let calls = driver.calls.lock().expect("calls");
    assert!(calls.grace_shutdown_calls.is_empty());
    assert_eq!(calls.transfer_calls, 0);
    assert_eq!(calls.archive_calls, 0);
    assert!(calls.dispatch_calls.is_empty());
    assert!(ledger.load("thr-src-1").expect("load").is_none());
}

#[tokio::test]
async fn unpaused_or_held_queued_messages_block_teleport_fail_closed() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let ledger = TeleportLedger::open(tmp.path());

    for (label, snapshot) in [
        (
            "unpaused queued messages",
            SourceQueueSnapshot {
                active_run_id: None,
                running_subagents: 0,
                queued_messages: 2,
                held_messages: 0,
                queue_paused: false,
            },
        ),
        (
            "held queued messages",
            SourceQueueSnapshot {
                active_run_id: None,
                running_subagents: 0,
                queued_messages: 0,
                held_messages: 1,
                queue_paused: true,
            },
        ),
    ] {
        let driver = MockDriver::new(
            snapshot,
            DispatchResult::Started {
                destination_thread_id: "thr-dst-1".to_owned(),
                destination_worktree: None,
            },
        );
        let err = run_teleport(&ledger, &driver, base_request(true), 1_700_000_000_001)
            .await
            .expect_err(label);
        assert_eq!(
            err.refusal,
            TeleportRefusal::QueuedMessagesPending,
            "{label}"
        );
        let calls = driver.calls.lock().expect("calls");
        assert_eq!(calls.archive_calls, 0, "{label}");
        assert!(calls.dispatch_calls.is_empty(), "{label}");
    }
}

#[tokio::test]
async fn grace_shutdown_drains_active_turn_and_subagents_and_delivers_continue_with_note() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let ledger = TeleportLedger::open(tmp.path());
    let driver = MockDriver::new(
        SourceQueueSnapshot {
            active_run_id: Some("run-active-1".to_owned()),
            running_subagents: 2,
            queued_messages: 0,
            held_messages: 0,
            queue_paused: false,
        },
        DispatchResult::Started {
            destination_thread_id: "thr-dst-99".to_owned(),
            destination_worktree: Some("/remote/worktrees/wt-99".to_owned()),
        },
    )
    .with_queues(vec![
        SourceQueueSnapshot {
            active_run_id: Some("run-active-1".to_owned()),
            running_subagents: 2,
            queued_messages: 0,
            held_messages: 0,
            queue_paused: false,
        },
        SourceQueueSnapshot::default(),
    ])
    .with_grace_outcome(GraceShutdownOutcome {
        had_active_turn: true,
        stopped_subagents: 2,
        quiesced: true,
        elapsed_ms: 850,
    });

    let outcome = run_teleport(&ledger, &driver, base_request(true), 1_700_000_000_010)
        .await
        .expect("teleport completes");
    let TeleportExecutionOutcome::Completed(record) = outcome else {
        panic!("expected Completed outcome");
    };
    assert_eq!(record.phase, TeleportPhase::Completed);
    assert_eq!(record.destination_thread_id.as_deref(), Some("thr-dst-99"));
    assert_eq!(
        record.continue_with.as_deref(),
        Some("Run integration tests and open PR.")
    );
    assert!(record.source_archived);
    assert!(record.auto_resume_prohibited);

    let calls = driver.calls.lock().expect("calls");
    assert_eq!(calls.grace_shutdown_calls, vec![45]);
    assert_eq!(calls.transfer_calls, 1);
    assert_eq!(calls.archive_calls, 1);
    assert_eq!(calls.unarchive_calls, 0);
    assert_eq!(
        calls.dispatch_calls,
        vec![(
            "teleport-dispatch-tp-001".to_owned(),
            Some("Run integration tests and open PR.".to_owned())
        )]
    );
}

#[tokio::test]
async fn queued_message_arriving_during_transfer_aborts_before_archive_and_dispatch() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let ledger = TeleportLedger::open(tmp.path());
    let driver = MockDriver::new(
        SourceQueueSnapshot::default(),
        DispatchResult::Started {
            destination_thread_id: "thr-dst-never".to_owned(),
            destination_worktree: None,
        },
    )
    .with_queues(vec![
        SourceQueueSnapshot::default(),
        SourceQueueSnapshot {
            queued_messages: 1,
            queue_paused: false,
            ..Default::default()
        },
    ]);

    let err = run_teleport(&ledger, &driver, base_request(true), 1_700_000_000_015)
        .await
        .expect_err("message queued during transfer must abort before archive/dispatch");
    assert_eq!(err.refusal, TeleportRefusal::QueuedMessagesPending);
    let calls = driver.calls.lock().expect("calls");
    assert_eq!(calls.transfer_calls, 1);
    assert_eq!(calls.archive_calls, 0);
    assert!(calls.dispatch_calls.is_empty());
}

#[tokio::test]
async fn unknown_destination_outcome_never_restarts_source_and_surfaces_reconciliation_state() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let ledger = TeleportLedger::open(tmp.path());
    let driver = MockDriver::new(
        SourceQueueSnapshot::default(),
        DispatchResult::Unknown {
            reason: "connection dropped after sending start frame".to_owned(),
        },
    );

    let outcome = run_teleport(&ledger, &driver, base_request(true), 1_700_000_000_020)
        .await
        .expect("unknown outcome surfaces explicit reconciliation state");
    let TeleportExecutionOutcome::ReconciliationRequired(record) = outcome else {
        panic!("expected ReconciliationRequired outcome");
    };
    assert_eq!(
        record.phase,
        TeleportPhase::UnknownOutcomeReconciliationRequired
    );
    assert!(record.source_archived);
    assert!(record.auto_resume_prohibited);
    let rec = record
        .reconciliation
        .as_ref()
        .expect("reconciliation state must be populated");
    assert!(rec.source_archived);
    assert!(rec.auto_resume_prohibited);
    assert_eq!(rec.dispatch_request_id, "teleport-dispatch-tp-001");
    assert!(!rec.steps.is_empty());

    // Source MUST NEVER have been unarchived or restarted.
    {
        let calls = driver.calls.lock().expect("calls");
        assert_eq!(calls.archive_calls, 1);
        assert_eq!(calls.unarchive_calls, 0);
    }

    // Persisted split-brain guard blocks any auto-resume or second teleport attempt.
    let guard_err = ledger
        .guard_source_execution("thr-src-1")
        .expect_err("split-brain guard must block source execution");
    assert_eq!(guard_err.refusal, TeleportRefusal::SplitBrainGuardActive);

    let retry_err = run_teleport(&ledger, &driver, base_request(true), 1_700_000_000_030)
        .await
        .expect_err("second teleport must be refused while reconciliation is pending");
    assert_eq!(retry_err.refusal, TeleportRefusal::SplitBrainGuardActive);

    // Explicit reconciliation clears or finalizes the state deterministically.
    let resolved = ledger
        .reconcile(
            "thr-src-1",
            ReconciliationResolution::ConfirmedAtDestination {
                destination_thread_id: "thr-dst-reconciled".to_owned(),
                destination_worktree: Some("/remote/worktrees/wt-1".to_owned()),
            },
            1_700_000_000_040,
        )
        .expect("reconcile confirmed");
    assert_eq!(resolved.phase, TeleportPhase::Completed);
    assert!(resolved.source_archived);
    assert!(resolved.auto_resume_prohibited);
    assert_eq!(
        resolved.destination_thread_id.as_deref(),
        Some("thr-dst-reconciled")
    );
}

#[tokio::test]
async fn definite_refusal_before_start_rolls_back_source_archive_safely() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let ledger = TeleportLedger::open(tmp.path());
    let driver = MockDriver::new(
        SourceQueueSnapshot::default(),
        DispatchResult::RefusedBeforeStart {
            reason: "target host does not have project registered".to_owned(),
        },
    );

    let err = run_teleport(&ledger, &driver, base_request(true), 1_700_000_000_050)
        .await
        .expect_err("definite refusal returns error");
    assert_eq!(err.refusal, TeleportRefusal::DestinationRefused);

    let calls = driver.calls.lock().expect("calls");
    assert_eq!(calls.archive_calls, 1);
    assert_eq!(calls.unarchive_calls, 1);

    let saved = ledger.load("thr-src-1").expect("load").expect("saved");
    assert_eq!(saved.phase, TeleportPhase::AbortedBeforeDispatch);
    assert!(!saved.source_archived);
    assert!(!saved.auto_resume_prohibited);
    ledger
        .guard_source_execution("thr-src-1")
        .expect("source execution allowed after pre-start refusal");
}

#[test]
fn continue_with_note_validates_bounds_and_redacts_secrets_in_prompt() {
    assert_eq!(
        ContinueWithNote::parse("   ")
            .expect_err("empty rejected")
            .refusal,
        TeleportRefusal::InvalidContinueWith
    );
    assert_eq!(
        ContinueWithNote::parse(&"x".repeat(MAX_CONTINUE_WITH_BYTES + 1))
            .expect_err("oversized rejected")
            .refusal,
        TeleportRefusal::InvalidContinueWith
    );
    let note = ContinueWithNote::parse(
        "Resume deploy without leaking ghp_1234567890abcdefghijklmnop1234567890.",
    )
    .expect("valid note");
    let prompt = build_continuation_prompt("node-alpha", "User asked to run tests.", Some(&note));
    assert!(prompt.contains("Handoff instructions (--continue-with):"));
    assert!(prompt.contains("Conversation history carried from source:"));
    assert!(!prompt.contains("ghp_1234567890abcdefghijklmnop1234567890"));
}
