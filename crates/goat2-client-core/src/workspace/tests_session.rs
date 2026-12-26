use super::tests_list::sample_thread;
use super::*;

fn sample_item(
    id: &str,
    kind: ConversationItemKind,
    text: &str,
    streaming: bool,
) -> ConversationItem {
    ConversationItem {
        item_id: id.into(),
        turn_id: Some("turn-1".into()),
        kind,
        text: text.into(),
        text_utf16_len: crate::cursor::utf16_len(text),
        streaming,
        tool_name: None,
        tool_status: None,
        created_at_ms: 1_000,
        updated_at_ms: 1_000,
    }
}

fn sample_approval(req_id: &str) -> PendingApprovalCard {
    PendingApprovalCard {
        request_id: req_id.into(),
        item_id: Some("item-tool-1".into()),
        request_kind: "command_execution".into(),
        title: "Run cargo test".into(),
        detail: "cargo test -p goat2-client-core".into(),
        reason: Some("Verify workspace projection".into()),
        app_name: Some("Terminal".into()),
        options: vec!["accept".into(), "decline".into()],
        response_capability: ApprovalResponseCapability::Live,
        supports_feedback: true,
        created_at_ms: 2_000,
    }
}

fn sample_ask(req_id: &str) -> PendingAskCard {
    PendingAskCard {
        request_id: req_id.into(),
        item_id: Some("item-ask-1".into()),
        title: Some("Deploy target".into()),
        questions: vec![AskQuestion {
            question_id: "q1".into(),
            prompt: "Choose target environment".into(),
            options: vec![
                AskOption {
                    option_id: "staging".into(),
                    label: "Staging".into(),
                    description: Some("Safe canary".into()),
                },
                AskOption {
                    option_id: "prod".into(),
                    label: "Production".into(),
                    description: None,
                },
            ],
            multi_select: false,
            allow_free_text: true,
        }],
        dismissible: false,
        created_at_ms: 2_100,
    }
}

#[test]
fn thread_session_streaming_deltas_validate_base_revision_seq_and_utf16_offsets() {
    let mut core = WorkspaceCore::new();
    let key = ThreadSessionKey::new("env-1", "thr-1");
    core.set_active_thread(Some(key.clone())).expect("focus");

    let snap = ThreadSessionSnapshot {
        key: key.clone(),
        base_revision: 10,
        turn_id: Some("turn-1".into()),
        turn_status: TurnLifecycleStatus::Running,
        error_message: None,
        items: vec![sample_item(
            "msg-1",
            ConversationItemKind::AssistantMessage,
            "Hi 😀",
            true,
        )],
        pending_approvals: vec![],
        pending_asks: vec![],
    };
    core.reset_session(snap.clone(), false).expect("reset");
    let _ = core.drain_changes(0);

    let mut older_snap = snap;
    older_snap.base_revision = 9;
    assert!(matches!(
        core.reset_session(older_snap, false),
        Err(WorkspaceError::StaleBase {
            expected_base: 10,
            got_base: 9,
            ..
        })
    ));

    let stale = core
        .apply_streaming_delta(
            key.clone(),
            StreamingDelta {
                item_id: "msg-1".into(),
                base: 9,
                seq: 1,
                offset_utf16: 5,
                text: " stale".into(),
                is_final: false,
                updated_at_ms: 1_010,
            },
        )
        .expect("stale");
    assert_eq!(
        stale.status,
        StreamApplyStatus::StaleBase {
            expected_base: 10,
            got_base: 9
        }
    );
    assert!(!stale.needs_resync);

    let future = core
        .apply_streaming_delta(
            key.clone(),
            StreamingDelta {
                item_id: "msg-1".into(),
                base: 11,
                seq: 1,
                offset_utf16: 5,
                text: " future".into(),
                is_final: false,
                updated_at_ms: 1_010,
            },
        )
        .expect("future");
    assert_eq!(
        future.status,
        StreamApplyStatus::FutureBase {
            expected_base: 10,
            got_base: 11
        }
    );
    assert!(future.needs_resync);

    let d1 = core
        .apply_streaming_delta(
            key.clone(),
            StreamingDelta {
                item_id: "msg-1".into(),
                base: 10,
                seq: 1,
                offset_utf16: 5,
                text: " world".into(),
                is_final: false,
                updated_at_ms: 1_020,
            },
        )
        .expect("d1");
    assert_eq!(d1.status, StreamApplyStatus::Applied);
    assert_eq!(d1.current_text_utf16_len, 11);

    let d2 = core
        .apply_streaming_delta(
            key.clone(),
            StreamingDelta {
                item_id: "msg-1".into(),
                base: 10,
                seq: 2,
                offset_utf16: 11,
                text: "!".into(),
                is_final: true,
                updated_at_ms: 1_030,
            },
        )
        .expect("d2");
    assert_eq!(d2.status, StreamApplyStatus::Applied);
    assert_eq!(d2.current_text_utf16_len, 12);

    let ooo = core
        .apply_streaming_delta(
            key.clone(),
            StreamingDelta {
                item_id: "msg-1".into(),
                base: 10,
                seq: 1,
                offset_utf16: 12,
                text: "?".into(),
                is_final: false,
                updated_at_ms: 1_040,
            },
        )
        .expect("ooo");
    assert_eq!(
        ooo.status,
        StreamApplyStatus::OutOfOrderSeq {
            last_seq: 2,
            got_seq: 1
        }
    );

    let gap = core
        .apply_streaming_delta(
            key.clone(),
            StreamingDelta {
                item_id: "msg-1".into(),
                base: 10,
                seq: 3,
                offset_utf16: 20,
                text: "gap".into(),
                is_final: false,
                updated_at_ms: 1_050,
            },
        )
        .expect("gap");
    assert_eq!(
        gap.status,
        StreamApplyStatus::OffsetGap {
            expected_offset: 12,
            got_offset: 20
        }
    );
    assert!(gap.needs_resync);

    let overlap = core
        .apply_streaming_delta(
            key.clone(),
            StreamingDelta {
                item_id: "msg-1".into(),
                base: 10,
                seq: 4,
                offset_utf16: 11,
                text: "! done".into(),
                is_final: true,
                updated_at_ms: 1_060,
            },
        )
        .expect("overlap");
    assert_eq!(overlap.status, StreamApplyStatus::Applied);
    assert_eq!(overlap.current_text_utf16_len, 17);

    let batch = core.drain_changes(0);
    assert_eq!(batch.changes.len(), 2);
    match &batch.changes[0] {
        WorkspaceChange::SessionTextDelta {
            offset_utf16,
            text,
            is_final,
            ..
        } => {
            assert_eq!(*offset_utf16, 5);
            assert_eq!(text, " world!");
            assert!(*is_final);
        }
        other => panic!("unexpected change: {other:?}"),
    }
    let final_snap = core.get_session_snapshot(&key).expect("snapshot");
    assert_eq!(final_snap.items[0].text, "Hi 😀 world! done");
    assert!(!final_snap.items[0].streaming);
}

#[test]
fn pending_approvals_and_asks_drive_turn_lifecycle_and_sync_thread_summary() {
    let mut core = WorkspaceCore::new();
    let key = ThreadSessionKey::new("env-1", "thr-1");
    core.set_active_thread(Some(key.clone())).expect("focus");

    let mut summary = sample_thread("env-1", "thr-1", "p1", "Deploy check");
    summary.status = ThreadStatus::Working;
    core.upsert_thread(summary).expect("upsert thread");

    core.reset_session(
        ThreadSessionSnapshot {
            key: key.clone(),
            base_revision: 1,
            turn_id: Some("turn-1".into()),
            turn_status: TurnLifecycleStatus::Running,
            error_message: None,
            items: vec![],
            pending_approvals: vec![],
            pending_asks: vec![],
        },
        false,
    )
    .expect("reset session");

    assert!(
        core.upsert_pending_approval(key.clone(), sample_approval("req-app-1"))
            .expect("approval")
    );
    let snap = core.get_session_snapshot(&key).expect("snap");
    assert_eq!(snap.turn_status, TurnLifecycleStatus::NeedsInput);
    assert_eq!(snap.pending_approvals.len(), 1);

    let list = core.query_threads(&ThreadListFilter::default());
    assert_eq!(list.threads[0].status, ThreadStatus::Approval);
    assert_eq!(list.threads[0].pending_approval_count, 1);

    assert!(
        core.upsert_pending_ask(key.clone(), sample_ask("req-ask-1"))
            .expect("ask")
    );
    assert!(
        core.resolve_pending_approval(key.clone(), "req-app-1".into())
            .expect("resolve approval")
    );
    let list_after_app = core.query_threads(&ThreadListFilter::default());
    assert_eq!(list_after_app.threads[0].status, ThreadStatus::Input);
    assert_eq!(list_after_app.threads[0].pending_approval_count, 0);
    assert_eq!(list_after_app.threads[0].pending_ask_count, 1);

    assert!(
        core.resolve_pending_ask(key.clone(), "req-ask-1".into())
            .expect("resolve ask")
    );
    let snap_done = core.get_session_snapshot(&key).expect("snap");
    assert_eq!(snap_done.turn_status, TurnLifecycleStatus::Running);
    let list_done = core.query_threads(&ThreadListFilter::default());
    assert_eq!(list_done.threads[0].status, ThreadStatus::Working);

    assert!(
        core.set_turn_status(
            key.clone(),
            Some("turn-1".into()),
            TurnLifecycleStatus::Failed,
            Some("network timeout".into())
        )
        .expect("failed")
    );
    let failed_snap = core.get_session_snapshot(&key).expect("snap");
    assert_eq!(failed_snap.turn_status, TurnLifecycleStatus::Failed);
    assert_eq!(
        failed_snap.error_message.as_deref(),
        Some("network timeout")
    );
}

#[test]
fn hidden_tab_freeze_and_unfocused_scope_suppress_live_deltas_and_coalesce_on_thaw() {
    let mut core = WorkspaceCore::new();
    let k1 = ThreadSessionKey::new("env-1", "thr-1");
    let k2 = ThreadSessionKey::new("env-1", "thr-2");

    core.set_tab_frozen(WorkspaceTab::Threads, true);
    core.set_active_thread(Some(k1.clone())).expect("focus");

    core.upsert_thread(sample_thread("env-1", "thr-1", "p1", "Thread 1"))
        .expect("upsert 1");
    core.upsert_thread(sample_thread("env-1", "thr-2", "p1", "Thread 2"))
        .expect("upsert 2");
    assert_eq!(core.pending_changes(), 0);
    assert_eq!(core.stats().suppressed_frozen_events, 2);
    assert_eq!(
        core.query_threads(&ThreadListFilter::default())
            .threads
            .len(),
        2
    );

    core.reset_session(
        ThreadSessionSnapshot {
            key: k2.clone(),
            base_revision: 3,
            turn_id: Some("turn-2".into()),
            turn_status: TurnLifecycleStatus::Running,
            error_message: None,
            items: vec![sample_item(
                "i1",
                ConversationItemKind::AssistantMessage,
                "A",
                true,
            )],
            pending_approvals: vec![],
            pending_asks: vec![],
        },
        false,
    )
    .expect("reset k2");
    core.apply_streaming_delta(
        k2.clone(),
        StreamingDelta {
            item_id: "i1".into(),
            base: 3,
            seq: 1,
            offset_utf16: 1,
            text: "BC".into(),
            is_final: true,
            updated_at_ms: 2_000,
        },
    )
    .expect("delta k2");
    assert_eq!(core.pending_changes(), 0);
    assert_eq!(
        core.get_session_snapshot(&k2).expect("k2").items[0].text,
        "ABC"
    );

    core.set_tab_frozen(WorkspaceTab::Threads, false);
    let batch1 = core.drain_changes(0);
    assert_eq!(batch1.changes.len(), 1);
    assert!(matches!(
        batch1.changes[0],
        WorkspaceChange::ListInvalidated { .. }
    ));

    core.set_active_thread(Some(k2.clone())).expect("focus k2");
    let batch2 = core.drain_changes(0);
    assert_eq!(batch2.changes.len(), 1);
    assert!(matches!(
        batch2.changes[0],
        WorkspaceChange::SessionInvalidated {
            base_revision: 3,
            ..
        }
    ));
}

#[test]
fn reset_session_equal_base_compares_effective_turn_status_and_validates_before_stale_base() {
    let mut core = WorkspaceCore::new();
    let key = ThreadSessionKey::new("env-1", "thr-eq");
    let approval = PendingApprovalCard {
        request_id: "req-1".into(),
        item_id: None,
        request_kind: "exec".into(),
        title: "Run cmd".into(),
        detail: "ls".into(),
        reason: None,
        app_name: None,
        options: vec!["allow".into()],
        response_capability: ApprovalResponseCapability::Live,
        supports_feedback: false,
        created_at_ms: 100,
    };

    // Snapshot with raw status Running + pending approval has effective status NeedsInput.
    let snap_running = ThreadSessionSnapshot {
        key: key.clone(),
        base_revision: 5,
        turn_id: Some("t1".into()),
        turn_status: TurnLifecycleStatus::Running,
        error_message: None,
        items: vec![sample_item(
            "i1",
            ConversationItemKind::UserMessage,
            "hi",
            false,
        )],
        pending_approvals: vec![approval.clone()],
        pending_asks: vec![],
    };
    let rev_initial = core
        .reset_session(snap_running.clone(), false)
        .expect("initial");
    let _ = core.drain_changes(0);

    // Re-delivering the same effective state (NeedsInput with the same approval) is a noop!
    let mut snap_needs_input = snap_running.clone();
    snap_needs_input.turn_status = TurnLifecycleStatus::NeedsInput;
    assert_eq!(
        core.reset_session(snap_needs_input, false).unwrap(),
        rev_initial
    );
    assert_eq!(core.pending_changes(), 0);

    // Invalid empty item_id MUST still return InvalidQuery even when base_revision is stale!
    let mut invalid_stale = snap_running.clone();
    invalid_stale.base_revision = 1;
    invalid_stale.items.push(sample_item(
        "   ",
        ConversationItemKind::UserMessage,
        "bad",
        false,
    ));
    assert!(matches!(
        core.reset_session(invalid_stale, false),
        Err(WorkspaceError::InvalidQuery { field, .. }) if field == "item_id"
    ));

    // Divergent equal-base snapshot still fails with StaleBase.
    let mut divergent = snap_running;
    divergent.items[0].text = "changed".into();
    assert!(matches!(
        core.reset_session(divergent, false),
        Err(WorkspaceError::StaleBase {
            expected_base: 6,
            got_base: 5,
            ..
        })
    ));
}
