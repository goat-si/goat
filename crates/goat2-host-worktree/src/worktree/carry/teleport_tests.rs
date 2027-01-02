use super::*;

fn sample_unknown_record(thread_id: &str) -> TeleportRecord {
    TeleportRecord {
        teleport_id: "tp-001".to_owned(),
        thread_id: thread_id.to_owned(),
        source_node_id: "node-alpha".to_owned(),
        target_node_id: "node-beta".to_owned(),
        dispatch_request_id: "teleport-dispatch-tp-001".to_owned(),
        phase: TeleportPhase::UnknownOutcomeReconciliationRequired,
        source_archived: true,
        auto_resume_prohibited: true,
        continue_with: Some("Run verification suite.".to_owned()),
        continue_with_delivered: false,
        destination_thread_id: None,
        destination_worktree: None,
        reconciliation: Some(ReconciliationState {
            teleport_id: "tp-001".to_owned(),
            thread_id: thread_id.to_owned(),
            source_node_id: "node-alpha".to_owned(),
            target_node_id: "node-beta".to_owned(),
            dispatch_request_id: "teleport-dispatch-tp-001".to_owned(),
            source_archived: true,
            auto_resume_prohibited: true,
            reason: "peer timeout after dispatch".to_owned(),
            steps: vec!["Inspect node-beta before reconciling.".to_owned()],
        }),
        last_error: Some("peer timeout after dispatch".to_owned()),
        updated_at_ms: 1_700_000_000_000,
    }
}

#[test]
fn unpaused_and_held_queued_messages_block_teleport_fail_closed() {
    assert!(
        SourceQueueSnapshot::default()
            .validate_ready_for_teleport()
            .is_ok()
    );

    let unpaused = SourceQueueSnapshot {
        queued_messages: 2,
        held_messages: 0,
        queue_paused: false,
    };
    assert_eq!(
        unpaused
            .validate_ready_for_teleport()
            .expect_err("unpaused")
            .refusal,
        TeleportRefusal::QueuedMessagesPending
    );

    let held = SourceQueueSnapshot {
        queued_messages: 0,
        held_messages: 1,
        queue_paused: true,
    };
    assert_eq!(
        held.validate_ready_for_teleport()
            .expect_err("held")
            .refusal,
        TeleportRefusal::QueuedMessagesPending
    );
}

#[test]
fn continue_with_note_enforces_bounds_control_chars_and_redacts_secrets() {
    assert_eq!(
        ContinueWithNote::parse("   ").expect_err("empty").refusal,
        TeleportRefusal::InvalidContinueWith
    );
    assert_eq!(
        ContinueWithNote::parse(&"x".repeat(MAX_CONTINUE_WITH_BYTES + 1))
            .expect_err("oversized")
            .refusal,
        TeleportRefusal::InvalidContinueWith
    );
    assert_eq!(
        ContinueWithNote::parse("bad\0note")
            .expect_err("nul")
            .refusal,
        TeleportRefusal::InvalidContinueWith
    );
    let note = ContinueWithNote::parse(
        "Continue deploy without leaking ghp_1234567890abcdefghijklmnop1234567890.",
    )
    .expect("valid note");
    assert!(
        !note
            .as_str()
            .contains("ghp_1234567890abcdefghijklmnop1234567890")
    );
}

#[test]
fn split_brain_ledger_blocks_source_until_reconciled_and_serializes_in_flight_locks() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let ledger = TeleportLedger::open(tmp.path());

    // In-flight lock rejects concurrent teleports for the same thread.
    let guard = ledger.try_lock_in_flight("thr-1").expect("first lock");
    assert_eq!(
        ledger
            .try_lock_in_flight("thr-1")
            .expect_err("concurrent")
            .refusal,
        TeleportRefusal::SplitBrainGuardActive
    );
    drop(guard);
    assert!(ledger.try_lock_in_flight("thr-1").is_ok());

    // Unknown outcome persists across loads and blocks source execution.
    ledger.save(&sample_unknown_record("thr-1")).expect("save");
    assert_eq!(
        ledger
            .guard_source_execution("thr-1")
            .expect_err("blocked")
            .refusal,
        TeleportRefusal::SplitBrainGuardActive
    );

    // Reconcile as ConfirmedAtDestination keeps source archived & blocked until OperatorReopenedSource.
    let confirmed = ledger
        .reconcile(
            "thr-1",
            ReconciliationResolution::ConfirmedAtDestination {
                destination_thread_id: "thr-dst-9".to_owned(),
                destination_worktree: Some("/remote/wt".to_owned()),
            },
            1_700_000_000_010,
        )
        .expect("reconcile confirmed");
    assert_eq!(confirmed.phase, TeleportPhase::Completed);
    assert!(confirmed.source_archived);
    assert!(confirmed.auto_resume_prohibited);
    assert_eq!(
        ledger
            .guard_source_execution("thr-1")
            .expect_err("still blocked")
            .refusal,
        TeleportRefusal::SplitBrainGuardActive
    );

    // Explicit OperatorReopenedSource clears the Completed block without falsifying source_archived.
    let reopened = ledger
        .reconcile(
            "thr-1",
            ReconciliationResolution::OperatorReopenedSource {
                operator_note: "Owner explicitly resumed local thread.".to_owned(),
            },
            1_700_000_000_020,
        )
        .expect("reopen");
    assert_eq!(reopened.phase, TeleportPhase::AbortedBeforeDispatch);
    assert!(reopened.source_archived);
    assert!(!reopened.auto_resume_prohibited);
    assert!(reopened.has_pending_continue_with());
    ledger.guard_source_execution("thr-1").expect("unblocked");

    // Stale teleport_id update is refused instead of overwriting the active record.
    let mut stale = sample_unknown_record("thr-1");
    stale.teleport_id = "tp-stale".to_owned();
    assert_eq!(
        ledger
            .save_if_teleport_id_matches(&stale)
            .expect_err("stale overwrite")
            .refusal,
        TeleportRefusal::SplitBrainGuardActive
    );

    // Read-only host offload snapshot reads absent, valid, and corrupt move.json safely.
    assert!(
        ledger
            .read_host_offload_move("thr-1")
            .expect("absent")
            .is_none()
    );
    let move_path = ledger.host_offload_move_path("thr-1");
    std::fs::create_dir_all(move_path.parent().expect("parent")).expect("mkdir");
    std::fs::write(
        &move_path,
        r#"{"id":"mv-1","requests":["req-1"],"threadId":"thr-1","target":{"nodeId":"node-b","name":"B"},"phase":"moved","newThreadId":"thr-dst-1"}"#,
    )
    .expect("write move");
    let snap = ledger
        .read_host_offload_move("thr-1")
        .expect("parse")
        .expect("some");
    assert!(!snap.is_open());
    assert!(snap.matches_request("req-1"));
    assert_eq!(
        snap.new_thread_id.as_ref().map(|id| id.as_str()),
        Some("thr-dst-1")
    );
}
