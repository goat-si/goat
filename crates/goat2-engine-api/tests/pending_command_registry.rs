use goat2_contracts::{RunId, ThreadId};
use goat2_engine_api::pending_command_registry::{
    CommandSettlement, ExecutionJournal, InMemoryExecutionJournal, JournalOutcome,
    PendingCommandError, PendingCommandRecord, PendingCommandRegistry,
    PendingCommandRegistryConfig, PendingCommandSnapshot,
};
use goat2_engine_api::tool_assembler::{InterruptReason, ToolInterruptState};
use serde_json::json;

fn record(id: &str, epoch: u64, registered_at_ms: i64, thread: &str) -> PendingCommandRecord {
    PendingCommandRecord {
        command_id: id.to_owned(),
        thread_id: Some(ThreadId::from(thread)),
        run_id: Some(RunId::from("run-1")),
        tool_name: Some("bash".to_owned()),
        connection_epoch: epoch,
        dispatched: false,
        registered_at_ms,
        dispatched_at_ms: None,
    }
}

#[test]
fn reconciles_half_open_commands_recovering_completed_and_settling_orphans_fail_closed() {
    let mut registry = PendingCommandRegistry::default();

    // cmd-1: dispatched on epoch 1, durable journal proves Completed -> recover result!
    let mut rx1 = registry
        .register(record("cmd-1", 1, 100, "thr-1"))
        .expect("register cmd-1");
    registry
        .mark_dispatched("cmd-1", 1, 105)
        .expect("dispatch cmd-1");

    // cmd-2: dispatched on epoch 1, journal has no completion (DispatchedPending) -> UnknownExecutionState!
    let mut rx2 = registry
        .register(record("cmd-2", 1, 110, "thr-1"))
        .expect("register cmd-2");
    registry
        .mark_dispatched("cmd-2", 1, 115)
        .expect("dispatch cmd-2");

    // cmd-3: NOT dispatched on epoch 1, journal proves ProvenNotDispatched -> NotExecuted (auto-retry ok)
    let mut rx3 = registry
        .register(record("cmd-3", 1, 120, "thr-1"))
        .expect("register cmd-3");

    // cmd-4: NOT dispatched locally, but journal says NotFound -> fail closed UnknownExecutionState!
    let mut rx4 = registry
        .register(record("cmd-4", 1, 130, "thr-1"))
        .expect("register cmd-4");

    // cmd-5: dispatched on epoch 1, journal erroneously claims ProvenNotDispatched -> fail closed UnknownExecutionState!
    let mut rx5 = registry
        .register(record("cmd-5", 1, 140, "thr-1"))
        .expect("register cmd-5");
    registry
        .mark_dispatched("cmd-5", 1, 145)
        .expect("dispatch cmd-5");

    // cmd-6: already on newer epoch 2 -> must NOT be touched when epoch 1 drops.
    let mut rx6 = registry
        .register(record("cmd-6", 2, 150, "thr-1"))
        .expect("register cmd-6");

    let mut journal = InMemoryExecutionJournal::default();
    journal.insert("cmd-1", JournalOutcome::Completed(json!({"exit_code": 0})));
    journal.insert("cmd-2", JournalOutcome::DispatchedPending);
    journal.insert("cmd-3", JournalOutcome::ProvenNotDispatched);
    journal.insert("cmd-5", JournalOutcome::ProvenNotDispatched);

    let report = registry.reconcile_on_reconnect(Some(1), &journal, 200);
    assert_eq!(report.recovered_completed.len(), 1);
    assert_eq!(report.recovered_completed[0].command_id, "cmd-1");
    assert_eq!(
        report.recovered_completed[0].result,
        json!({"exit_code": 0})
    );

    assert_eq!(report.not_executed.len(), 1);
    assert_eq!(report.not_executed[0].command_id, "cmd-3");
    assert_eq!(
        report.not_executed[0].state,
        ToolInterruptState::NotExecuted
    );
    assert!(report.not_executed[0].state.is_proven_not_executed());

    let unknown_ids: Vec<&str> = report
        .unknown_execution_state
        .iter()
        .map(|s| s.command_id.as_str())
        .collect();
    assert_eq!(unknown_ids, vec!["cmd-2", "cmd-4", "cmd-5"]);
    assert!(
        report
            .unknown_execution_state
            .iter()
            .all(|s| s.state == ToolInterruptState::UnknownExecutionState
                && !s.state.is_proven_not_executed())
    );

    // Waiters received matching settlements.
    assert!(matches!(
        rx1.try_recv(),
        Ok(CommandSettlement::RecoveredFromJournal { ref command_id, ref result })
            if command_id == "cmd-1" && *result == json!({"exit_code": 0})
    ));
    assert!(matches!(
        rx2.try_recv(),
        Ok(CommandSettlement::Interrupted {
            ref command_id,
            state: ToolInterruptState::UnknownExecutionState,
            reason: InterruptReason::TransportDrop,
        }) if command_id == "cmd-2"
    ));
    assert!(matches!(
        rx3.try_recv(),
        Ok(CommandSettlement::Interrupted {
            ref command_id,
            state: ToolInterruptState::NotExecuted,
            reason: InterruptReason::TransportDrop,
        }) if command_id == "cmd-3"
    ));
    assert!(matches!(
        rx4.try_recv(),
        Ok(CommandSettlement::Interrupted {
            ref command_id,
            state: ToolInterruptState::UnknownExecutionState,
            ..
        }) if command_id == "cmd-4"
    ));
    assert!(matches!(
        rx5.try_recv(),
        Ok(CommandSettlement::Interrupted {
            ref command_id,
            state: ToolInterruptState::UnknownExecutionState,
            ..
        }) if command_id == "cmd-5"
    ));

    // Epoch 2 command is still live: complete_from_transport requires mark_dispatched first.
    assert!(rx6.try_recv().is_err());
    assert_eq!(registry.len(), 1);
    assert!(matches!(
        registry.complete_from_transport("cmd-6", 2, json!({"ok": true})),
        Err(PendingCommandError::NotDispatched { .. })
    ));
    registry
        .mark_dispatched("cmd-6", 2, 155)
        .expect("dispatch cmd-6");
    assert!(matches!(
        registry.mark_dispatched("cmd-6", 2, 156),
        Err(PendingCommandError::AlreadyDispatched { .. })
    ));
    registry
        .complete_from_transport("cmd-6", 2, json!({"ok": true}))
        .expect("complete cmd-6");
    assert!(matches!(
        rx6.try_recv(),
        Ok(CommandSettlement::Completed { ref command_id, ref result })
            if command_id == "cmd-6" && *result == json!({"ok": true})
    ));

    // Late register/dispatch/complete on dropped epoch <= 1 is rejected by monotonic watermark.
    assert!(matches!(
        registry.register(record("cmd-late", 1, 210, "thr-1")),
        Err(PendingCommandError::StaleConnectionEpoch { .. })
    ));
    assert!(matches!(
        registry.register(record("cmd-older", 0, 210, "thr-1")),
        Err(PendingCommandError::StaleConnectionEpoch { .. })
    ));
}

#[test]
fn restart_snapshot_restore_reconciles_across_process_restart_and_rejects_corrupt_snapshots() {
    let mut before_crash = PendingCommandRegistry::default();
    let _rx_a = before_crash
        .register(record("cmd-a", 3, 1000, "thr-a"))
        .expect("cmd-a");
    before_crash
        .mark_dispatched("cmd-a", 3, 1010)
        .expect("dispatch a");
    let _rx_b = before_crash
        .register(record("cmd-b", 3, 1020, "thr-b"))
        .expect("cmd-b");
    before_crash
        .mark_dispatched("cmd-b", 3, 1025)
        .expect("dispatch b");

    // Persist snapshot as JSON across simulated restart.
    let snap = before_crash.snapshot();
    let encoded = serde_json::to_string(&snap).expect("serialize snapshot");
    let decoded: PendingCommandSnapshot = serde_json::from_str(&encoded).expect("deserialize");

    let mut after_restart = PendingCommandRegistry::default();
    after_restart
        .restore_snapshot(decoded)
        .expect("restore snapshot");
    assert_eq!(after_restart.len(), 2);

    let mut journal = InMemoryExecutionJournal::default();
    journal.insert("cmd-a", JournalOutcome::Completed(json!({"saved": true})));
    journal.insert(
        "cmd-b",
        JournalOutcome::FailedAfterExecution {
            reason: "disk full".into(),
        },
    );

    let report = after_restart.reconcile_on_restart(&journal, 2000);
    assert_eq!(report.recovered_completed.len(), 1);
    assert_eq!(report.recovered_completed[0].command_id, "cmd-a");
    assert_eq!(report.failed_after_execution.len(), 1);
    assert_eq!(report.failed_after_execution[0].command_id, "cmd-b");
    assert!(after_restart.is_empty());

    // After restart reconciliation, epoch 3 is now <= highest_dropped_epoch, so stale epoch 3 is fenced!
    assert!(matches!(
        after_restart.register(record("cmd-stale", 3, 2100, "thr-a")),
        Err(PendingCommandError::StaleConnectionEpoch { .. })
    ));

    // Duplicate command_id in snapshot is rejected atomically without partial mutation.
    let mut bounded = PendingCommandRegistry::new(PendingCommandRegistryConfig {
        max_pending: 4,
        max_settled_tombstones: 16,
    });
    let _existing_rx = bounded
        .register(record("existing", 10, 500, "thr-x"))
        .expect("existing");
    let bad_snap = PendingCommandSnapshot {
        highest_dropped_epoch: Some(5),
        entries: vec![
            record("dup", 10, 600, "thr-x"),
            record("dup", 10, 601, "thr-x"),
        ],
    };
    assert!(matches!(
        bounded.restore_snapshot(bad_snap),
        Err(PendingCommandError::DuplicateCommandId { .. })
    ));
    assert_eq!(bounded.len(), 1);

    // A restored fence that would cut off a live command is refused without mutation.
    let fencing_snap = PendingCommandSnapshot {
        highest_dropped_epoch: Some(10),
        entries: vec![record("later", 11, 700, "thr-x")],
    };
    assert!(matches!(
        bounded.restore_snapshot(fencing_snap),
        Err(PendingCommandError::StaleConnectionEpoch { actual: 10, .. })
    ));
    assert_eq!(bounded.len(), 1);
    assert_eq!(bounded.highest_dropped_epoch(), None);
    bounded
        .mark_dispatched("existing", 10, 710)
        .expect("live command still usable");
}

#[test]
fn cancel_for_thread_and_stale_reconciliation_never_silently_drop_dispatched_commands() {
    let mut registry = PendingCommandRegistry::default();
    let _rx1 = registry
        .register(record("t1-dispatched", 1, 100, "thr-1"))
        .expect("reg");
    registry
        .mark_dispatched("t1-dispatched", 1, 105)
        .expect("dispatch");
    let _rx2 = registry
        .register(record("t2-fresh", 1, 500, "thr-2"))
        .expect("reg");

    let journal = InMemoryExecutionJournal::default();
    let cancel_report = registry.cancel_for_thread(&ThreadId::from("thr-1"), &journal, 200);
    assert_eq!(cancel_report.unknown_execution_state.len(), 1);
    assert_eq!(
        cancel_report.unknown_execution_state[0].command_id,
        "t1-dispatched"
    );
    assert_eq!(
        cancel_report.unknown_execution_state[0].reason,
        InterruptReason::UserCancel
    );
    assert_eq!(registry.len(), 1);

    // Stale cutoff drains thr-2 when older than cutoff.
    let stale_report = registry.reconcile_stale_before(600, &journal, 600);
    assert_eq!(stale_report.unknown_execution_state.len(), 1);
    assert_eq!(
        stale_report.unknown_execution_state[0].command_id,
        "t2-fresh"
    );
    assert_eq!(
        stale_report.unknown_execution_state[0].reason,
        InterruptReason::Timeout
    );
    assert!(registry.is_empty());

    // Proven not executed, but the user stopped the thread: never resent automatically.
    let mut rx3 = registry
        .register(record("t3-undispatched", 1, 700, "thr-3"))
        .expect("reg");
    let mut proven = InMemoryExecutionJournal::default();
    proven.insert("t3-undispatched", JournalOutcome::ProvenNotDispatched);
    let report = registry.cancel_for_thread(&ThreadId::from("thr-3"), &proven, 800);
    assert_eq!(report.not_executed.len(), 1);
    let settlement = rx3.try_recv().expect("t3 settlement");
    assert!(matches!(
        settlement,
        CommandSettlement::Interrupted {
            state: ToolInterruptState::NotExecuted,
            reason: InterruptReason::UserCancel,
            ..
        }
    ));
    assert!(!settlement.can_auto_retry());
}

#[test]
fn multi_epoch_drop_unavailable_journal_and_secret_redacted_debug() {
    let mut registry = PendingCommandRegistry::default();
    let mut rx1 = registry
        .register(record("ep1", 1, 100, "thr-1"))
        .expect("ep1");
    let _rx3 = registry
        .register(record("ep3", 3, 110, "thr-1"))
        .expect("ep3");
    let _rx6 = registry
        .register(record("ep6", 6, 120, "thr-1"))
        .expect("ep6");

    let mut journal = InMemoryExecutionJournal::default();
    journal.insert(
        "ep1",
        JournalOutcome::Unavailable {
            reason: "disk i/o error".into(),
        },
    );
    journal.insert(
        "ep3",
        JournalOutcome::Completed(json!({"secret": "sk-journal-canary-999"})),
    );

    // Dropping epoch 5 reconciles BOTH epoch 1 and epoch 3 (<= 5), leaving epoch 6 intact.
    let report = registry.reconcile_on_reconnect(Some(5), &journal, 300);
    assert_eq!(report.recovered_completed.len(), 1);
    assert_eq!(report.recovered_completed[0].command_id, "ep3");
    assert_eq!(report.unknown_execution_state.len(), 1);
    assert_eq!(report.unknown_execution_state[0].command_id, "ep1");
    assert_eq!(registry.len(), 1);
    assert_eq!(registry.highest_dropped_epoch(), Some(5));

    // Unavailable journal settles as UnknownExecutionState with can_auto_retry() == false.
    let settlement = rx1.try_recv().expect("rx1 settlement");
    assert!(!settlement.can_auto_retry());

    // Debug output on journal outcome & recovered command redacts secret result payloads.
    let outcome_dbg = format!("{:?}", journal.lookup("ep3"));
    let report_dbg = format!("{report:?}");
    assert!(
        !outcome_dbg.contains("sk-journal-canary-999"),
        "{outcome_dbg}"
    );
    assert!(
        !report_dbg.contains("sk-journal-canary-999"),
        "{report_dbg}"
    );

    // Wrong epoch on complete_from_transport does not remove live entry.
    registry
        .mark_dispatched("ep6", 6, 310)
        .expect("dispatch ep6");
    assert!(matches!(
        registry.complete_from_transport("ep6", 7, json!({})),
        Err(PendingCommandError::StaleConnectionEpoch { .. })
    ));
    assert_eq!(registry.len(), 1);
}

#[test]
fn long_lived_registry_keeps_accepting_commands_after_many_settlements() {
    let mut registry = PendingCommandRegistry::new(PendingCommandRegistryConfig {
        max_pending: 4,
        max_settled_tombstones: 4,
    });
    // Settle far more commands than the replay window over one live connection.
    for i in 0..20 {
        let id = format!("cmd-{i}");
        let _rx = registry
            .register(record(&id, 1, i64::from(i), "thr-1"))
            .unwrap_or_else(|err| panic!("register {id}: {err}"));
        registry
            .mark_dispatched(&id, 1, i64::from(i))
            .expect("dispatch");
        registry
            .complete_from_transport(&id, 1, json!({"ok": true}))
            .expect("complete");
    }
    assert!(registry.is_empty());

    // The most recently settled ids are still rejected as replays.
    assert!(matches!(
        registry.register(record("cmd-19", 1, 100, "thr-1")),
        Err(PendingCommandError::DuplicateCommandId { .. })
    ));
    assert!(matches!(
        registry.complete_from_transport("cmd-16", 1, json!({})),
        Err(PendingCommandError::AlreadySettled { .. })
    ));
    // Ids older than the replay window are forgotten instead of wedging the registry.
    assert!(matches!(
        registry.complete_from_transport("cmd-0", 1, json!({})),
        Err(PendingCommandError::UnknownCommand { .. })
    ));
    // A fresh command is still accepted.
    registry
        .register(record("cmd-new", 1, 101, "thr-1"))
        .expect("fresh command after many settlements");
}

#[test]
fn journal_failure_reasons_are_redacted_in_reports_settlements_and_debug() {
    const SECRET: &str = "sk-journal-secret-1234567890abcdef";
    let mut registry = PendingCommandRegistry::default();
    let mut rx_failed = registry
        .register(record("failed", 1, 100, "thr-1"))
        .expect("register failed");
    registry
        .mark_dispatched("failed", 1, 105)
        .expect("dispatch failed");
    let _rx_unavailable = registry
        .register(record("unavailable", 1, 110, "thr-1"))
        .expect("register unavailable");

    let mut journal = InMemoryExecutionJournal::default();
    journal.insert(
        "failed",
        JournalOutcome::FailedAfterExecution {
            reason: format!("curl exited 22: Authorization: Bearer {SECRET}"),
        },
    );
    journal.insert(
        "unavailable",
        JournalOutcome::Unavailable {
            reason: format!("journal read failed for Bearer {SECRET}"),
        },
    );
    let journal_dbg = format!("{:?}", journal.lookup("unavailable"));
    assert!(!journal_dbg.contains(SECRET), "{journal_dbg}");

    let report = registry.reconcile_on_reconnect(Some(1), &journal, 200);
    assert_eq!(report.failed_after_execution.len(), 1);
    assert!(!report.failed_after_execution[0].reason.contains(SECRET));
    let report_dbg = format!("{report:?}");
    assert!(!report_dbg.contains(SECRET), "{report_dbg}");
    let report_json = serde_json::to_string(&report.failed_after_execution).expect("json");
    assert!(!report_json.contains(SECRET), "{report_json}");

    let settlement = rx_failed.try_recv().expect("settlement");
    let settlement_dbg = format!("{settlement:?}");
    assert!(!settlement_dbg.contains(SECRET), "{settlement_dbg}");
    assert!(matches!(
        settlement,
        CommandSettlement::FailedAfterExecution { ref reason, .. } if !reason.contains(SECRET)
    ));
}

#[test]
fn oversized_command_ids_are_refused() {
    let mut registry = PendingCommandRegistry::default();
    let long_id = "c".repeat(4096);
    assert!(matches!(
        registry.register(record(&long_id, 1, 100, "thr-1")),
        Err(PendingCommandError::InvalidCommandId)
    ));
}
