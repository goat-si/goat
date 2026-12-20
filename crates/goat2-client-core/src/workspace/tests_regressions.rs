use super::tests_list::{sample_project, sample_thread};
use super::*;
use crate::contracts::DEFAULT_DRAIN_BATCH_BYTES;

fn item(id: &str, text: &str, streaming: bool) -> ConversationItem {
    ConversationItem {
        item_id: id.into(),
        turn_id: Some("turn-1".into()),
        kind: ConversationItemKind::AssistantMessage,
        text: text.into(),
        text_utf16_len: crate::cursor::utf16_len(text),
        streaming,
        tool_name: None,
        tool_status: None,
        created_at_ms: 1_000,
        updated_at_ms: 1_000,
    }
}

fn approval(req_id: &str) -> PendingApprovalCard {
    PendingApprovalCard {
        request_id: req_id.into(),
        item_id: None,
        request_kind: "command_execution".into(),
        title: "Approve command".into(),
        detail: "cargo check".into(),
        reason: None,
        app_name: None,
        options: vec!["accept".into(), "decline".into()],
        response_capability: ApprovalResponseCapability::Live,
        supports_feedback: false,
        created_at_ms: 2_000,
    }
}

#[test]
fn three_32kib_streaming_appends_respect_64kib_drain_budget_and_preserve_utf16_and_final() {
    let mut core = WorkspaceCore::new();
    let key = ThreadSessionKey::new("env-1", "thr-stream");
    core.set_active_thread(Some(key.clone())).expect("focus");
    core.reset_session(
        ThreadSessionSnapshot {
            key: key.clone(),
            base_revision: 1,
            turn_id: Some("t1".into()),
            turn_status: TurnLifecycleStatus::Running,
            error_message: None,
            items: vec![item("m1", "", true)],
            pending_approvals: vec![],
            pending_asks: vec![],
        },
        false,
    )
    .expect("reset");
    let _ = core.drain_changes(0);

    // Three 32 KiB chunks (including multi-byte UTF-8 / surrogate-pair emoji at boundaries).
    let chunk_a = "a".repeat(32 * 1024);
    let chunk_b = format!("{}😀", "b".repeat(32 * 1024 - 4));
    let chunk_c = "c".repeat(32 * 1024);
    let len_a = crate::cursor::utf16_len(&chunk_a);
    let len_b = crate::cursor::utf16_len(&chunk_b);

    for (seq, offset, text, is_final) in [
        (1, 0, chunk_a.clone(), false),
        (2, len_a, chunk_b.clone(), false),
        (3, len_a + len_b, chunk_c.clone(), true),
    ] {
        let out = core
            .apply_streaming_delta(
                key.clone(),
                StreamingDelta {
                    item_id: "m1".into(),
                    base: 1,
                    seq,
                    offset_utf16: offset,
                    text,
                    is_final,
                    updated_at_ms: 1_000 + seq as i64,
                },
            )
            .expect("delta");
        assert_eq!(out.status, StreamApplyStatus::Applied);
    }

    let mut reconstructed = String::new();
    let mut expected_offset = 0u64;
    let mut saw_final = false;
    let mut batches = 0usize;
    let mut prev_rev = 0u64;

    loop {
        let batch = core.drain_changes(0);
        batches += 1;
        assert!(
            batch.estimated_bytes <= DEFAULT_DRAIN_BATCH_BYTES,
            "batch {batches} exceeded 64 KiB budget: {}",
            batch.estimated_bytes
        );
        assert!(batch.revision >= prev_rev);
        prev_rev = batch.revision;
        for change in batch.changes {
            match change {
                WorkspaceChange::SessionTextDelta {
                    offset_utf16,
                    text,
                    is_final,
                    ..
                } => {
                    assert!(!saw_final, "received delta after is_final=true");
                    assert_eq!(offset_utf16, expected_offset);
                    expected_offset += crate::cursor::utf16_len(&text);
                    reconstructed.push_str(&text);
                    saw_final = is_final;
                }
                other => panic!("unexpected change: {other:?}"),
            }
        }
        if !batch.has_more {
            break;
        }
    }

    assert!(batches >= 2);
    assert!(saw_final);
    assert_eq!(reconstructed, format!("{chunk_a}{chunk_b}{chunk_c}"));
}

#[test]
fn overflowing_change_queue_compacts_into_bounded_resnapshot_invalidations() {
    let mut core = WorkspaceCore::new();
    for i in 0..(MAX_PENDING_CHANGES + 50) {
        let t = sample_thread("env-1", &format!("t-{i}"), "p1", &format!("Thread {i}"));
        core.upsert_thread(t).expect("upsert");
    }
    assert!(core.pending_changes() as usize <= MAX_PENDING_CHANGES);
    let batch = core.drain_changes(0);
    assert!(
        batch
            .changes
            .iter()
            .any(|c| matches!(c, WorkspaceChange::ListInvalidated { .. }))
    );
}

#[test]
fn failed_turn_updates_working_summary_and_late_upserts_preserve_live_approvals() {
    let mut core = WorkspaceCore::new();
    let key = ThreadSessionKey::new("env-1", "thr-1");
    core.set_active_thread(Some(key.clone())).expect("focus");

    let mut summary = sample_thread("env-1", "thr-1", "p1", "Build");
    summary.status = ThreadStatus::Working;
    core.upsert_thread(summary.clone()).expect("upsert");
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

    // Failed turn must transition summary from Working -> Failed.
    core.set_turn_status(
        key.clone(),
        Some("turn-1".into()),
        TurnLifecycleStatus::Failed,
        Some("compile error".into()),
    )
    .expect("set failed");
    assert_eq!(
        core.query_threads(&ThreadListFilter::default()).threads[0].status,
        ThreadStatus::Failed
    );

    // Move back to Running and attach a live pending approval.
    core.set_turn_status(
        key.clone(),
        Some("turn-2".into()),
        TurnLifecycleStatus::Running,
        None,
    )
    .expect("running");
    core.upsert_pending_approval(key.clone(), approval("req-1"))
        .expect("approval");
    assert_eq!(
        core.query_threads(&ThreadListFilter::default()).threads[0].pending_approval_count,
        1
    );

    // Late stale upsert_thread with count=0, status=Working must NOT hide the live approval.
    let mut stale_thread = summary.clone();
    stale_thread.title = "Build (renamed)".into();
    stale_thread.status = ThreadStatus::Working;
    stale_thread.pending_approval_count = 0;
    stale_thread.has_pending_approvals = false;
    core.upsert_thread(stale_thread).expect("stale upsert");

    let after_upsert = &core.query_threads(&ThreadListFilter::default()).threads[0];
    assert_eq!(after_upsert.title, "Build (renamed)");
    assert_eq!(after_upsert.status, ThreadStatus::Approval);
    assert_eq!(after_upsert.pending_approval_count, 1);
    assert!(after_upsert.has_pending_approvals);

    // Late stale reset_workspace must also preserve live open-session approvals.
    core.reset_workspace(
        vec![sample_project("env-1", "p1", "Goat", "/repo/goat")],
        vec![summary],
    )
    .expect("stale reset");
    let after_reset = &core.query_threads(&ThreadListFilter::default()).threads[0];
    assert_eq!(after_reset.status, ThreadStatus::Approval);
    assert_eq!(after_reset.pending_approval_count, 1);
    assert!(after_reset.has_pending_approvals);
}

#[test]
fn equal_base_snapshot_retry_cannot_erase_streamed_text_or_seq_without_force() {
    let mut core = WorkspaceCore::new();
    let key = ThreadSessionKey::new("env-1", "thr-retry");
    core.set_active_thread(Some(key.clone())).expect("focus");

    let initial = ThreadSessionSnapshot {
        key: key.clone(),
        base_revision: 10,
        turn_id: Some("t1".into()),
        turn_status: TurnLifecycleStatus::Running,
        error_message: None,
        items: vec![item("m1", "Hi", true)],
        pending_approvals: vec![],
        pending_asks: vec![],
    };
    core.reset_session(initial.clone(), false).expect("initial");

    // Identical unmodified equal-base retry is a harmless no-op.
    let rev_before = core.revision();
    assert_eq!(
        core.reset_session(initial.clone(), false).expect("noop"),
        rev_before
    );

    // Stream "abc" at seq 1, 2, 3.
    for (seq, ch) in [(1, "a"), (2, "b"), (3, "c")] {
        let out = core
            .apply_streaming_delta(
                key.clone(),
                StreamingDelta {
                    item_id: "m1".into(),
                    base: 10,
                    seq,
                    offset_utf16: 1 + seq,
                    text: ch.into(),
                    is_final: false,
                    updated_at_ms: 1_000 + seq as i64,
                },
            )
            .expect("delta");
        assert_eq!(out.status, StreamApplyStatus::Applied);
    }

    // Equal-base snapshot retry with force=false is rejected cleanly; streamed text & seq remain intact.
    assert!(matches!(
        core.reset_session(initial.clone(), false),
        Err(WorkspaceError::StaleBase {
            expected_base: 11,
            got_base: 10,
            ..
        })
    ));
    assert_eq!(
        core.get_session_snapshot(&key).expect("snap").items[0].text,
        "Hiabc"
    );
    let ooo = core
        .apply_streaming_delta(
            key.clone(),
            StreamingDelta {
                item_id: "m1".into(),
                base: 10,
                seq: 2,
                offset_utf16: 5,
                text: "z".into(),
                is_final: false,
                updated_at_ms: 1_010,
            },
        )
        .expect("ooo");
    assert_eq!(
        ooo.status,
        StreamApplyStatus::OutOfOrderSeq {
            last_seq: 3,
            got_seq: 2
        }
    );

    // Explicit force=true succeeds.
    core.reset_session(initial, true).expect("forced reset");
    assert_eq!(
        core.get_session_snapshot(&key).expect("snap").items[0].text,
        "Hi"
    );
}

#[test]
fn session_item_cap_eviction_emits_removal_event() {
    let mut core = WorkspaceCore::new();
    let key = ThreadSessionKey::new("env-1", "thr-cap");
    core.set_active_thread(Some(key.clone())).expect("focus");

    let initial_items: Vec<ConversationItem> = (0..MAX_SESSION_ITEMS)
        .map(|i| item(&format!("item-{i}"), "x", false))
        .collect();
    core.reset_session(
        ThreadSessionSnapshot {
            key: key.clone(),
            base_revision: 1,
            turn_id: None,
            turn_status: TurnLifecycleStatus::Idle,
            error_message: None,
            items: initial_items,
            pending_approvals: vec![],
            pending_asks: vec![],
        },
        false,
    )
    .expect("reset");
    let _ = core.drain_changes(0);

    // Inserting item 8192 (the 8193rd) must emit SessionItemRemoved for item-0 before upsert.
    core.upsert_session_item(key.clone(), item("item-8192", "new", false))
        .expect("upsert 8193rd");
    let batch = core.drain_changes(0);
    assert_eq!(batch.changes.len(), 2);
    assert!(matches!(
        &batch.changes[0],
        WorkspaceChange::SessionItemRemoved { item_id, .. } if item_id == "item-0"
    ));
    assert!(matches!(
        &batch.changes[1],
        WorkspaceChange::SessionItemUpserted { item, .. } if item.item_id == "item-8192"
    ));
    assert_eq!(
        core.get_session_snapshot(&key).expect("snap").items.len(),
        MAX_SESSION_ITEMS
    );
}

#[test]
fn streaming_seq_advances_on_content_duplicate_and_rejects_conflicting_same_seq() {
    let mut core = WorkspaceCore::new();
    let key = ThreadSessionKey::new("env-1", "thr-seq");
    core.set_active_thread(Some(key.clone())).expect("focus");
    core.reset_session(
        ThreadSessionSnapshot {
            key: key.clone(),
            base_revision: 1,
            turn_id: Some("t1".into()),
            turn_status: TurnLifecycleStatus::Running,
            error_message: None,
            items: vec![item("m1", "hello", true)],
            pending_approvals: vec![],
            pending_asks: vec![],
        },
        false,
    )
    .expect("reset");

    // seq=3 content duplicate advances last_delta_seq to 3.
    let dup = core
        .apply_streaming_delta(
            key.clone(),
            StreamingDelta {
                item_id: "m1".into(),
                base: 1,
                seq: 3,
                offset_utf16: 0,
                text: "hello".into(),
                is_final: false,
                updated_at_ms: 1_001,
            },
        )
        .expect("dup");
    assert_eq!(dup.status, StreamApplyStatus::Duplicate);

    // Subsequent seq=2 must be rejected as OutOfOrderSeq.
    let stale_seq = core
        .apply_streaming_delta(
            key.clone(),
            StreamingDelta {
                item_id: "m1".into(),
                base: 1,
                seq: 2,
                offset_utf16: 5,
                text: " world".into(),
                is_final: false,
                updated_at_ms: 1_002,
            },
        )
        .expect("stale seq");
    assert_eq!(
        stale_seq.status,
        StreamApplyStatus::OutOfOrderSeq {
            last_seq: 3,
            got_seq: 2
        }
    );

    // Conflicting payload reusing seq=3 must be rejected as OffsetMismatch (needs_resync=true).
    let conflict = core
        .apply_streaming_delta(
            key.clone(),
            StreamingDelta {
                item_id: "m1".into(),
                base: 1,
                seq: 3,
                offset_utf16: 0,
                text: "WRONG".into(),
                is_final: false,
                updated_at_ms: 1_003,
            },
        )
        .expect("conflict");
    assert_eq!(
        conflict.status,
        StreamApplyStatus::OffsetMismatch {
            expected_offset: 5,
            got_offset: 0
        }
    );
    assert!(conflict.needs_resync);
}

#[test]
fn hidden_close_session_does_not_leak_deferred_dirty_key() {
    let mut core = WorkspaceCore::new();
    let k1 = ThreadSessionKey::new("env-1", "thr-active");
    let k2 = ThreadSessionKey::new("env-1", "thr-hidden");
    core.set_active_thread(Some(k1)).expect("focus k1");

    core.reset_session(
        ThreadSessionSnapshot {
            key: k2.clone(),
            base_revision: 1,
            turn_id: None,
            turn_status: TurnLifecycleStatus::Idle,
            error_message: None,
            items: vec![],
            pending_approvals: vec![],
            pending_asks: vec![],
        },
        false,
    )
    .expect("open hidden k2");
    assert_eq!(core.stats().deferred_dirty_scopes, 1);

    assert!(core.close_session(k2).expect("close hidden k2"));
    assert_eq!(core.stats().deferred_dirty_scopes, 0);
}

#[test]
fn thread_upserted_changes_coalesce_by_env_and_thread_preserving_monotonic_revisions() {
    let mut core = WorkspaceCore::new();

    core.upsert_thread(sample_thread("env-1", "t-1", "p1", "v1"))
        .expect("upsert 1");
    core.upsert_thread(sample_thread("env-1", "t-2", "p1", "other"))
        .expect("upsert 2");
    core.upsert_thread(sample_thread("env-2", "t-1", "p1", "env2-v1"))
        .expect("upsert 3");
    core.upsert_thread(sample_thread("env-1", "t-1", "p1", "v2"))
        .expect("upsert 4");

    assert_eq!(core.pending_changes(), 3);
    let batch = core.drain_changes(0);
    assert_eq!(batch.changes.len(), 3);
    assert!(batch.changes[0].revision() < batch.changes[1].revision());
    assert!(batch.changes[1].revision() < batch.changes[2].revision());
    match &batch.changes[2] {
        WorkspaceChange::ThreadUpserted { thread, .. } => {
            assert_eq!(thread.environment_id, "env-1");
            assert_eq!(thread.thread_id, "t-1");
            assert_eq!(thread.title, "v2");
        }
        other => panic!("expected coalesced ThreadUpserted at tail, got {other:?}"),
    }

    // 5,000 repeated upserts of the same thread must stay coalesced at 1 change (no ListInvalidated).
    for i in 0..(MAX_PENDING_CHANGES + 904) {
        core.upsert_thread(sample_thread("env-1", "t-hot", "p1", &format!("Title {i}")))
            .expect("hot upsert");
    }
    assert_eq!(core.pending_changes(), 1);
    let hot_batch = core.drain_changes(0);
    assert_eq!(hot_batch.changes.len(), 1);
    assert!(matches!(
        &hot_batch.changes[0],
        WorkspaceChange::ThreadUpserted { thread, .. } if thread.thread_id == "t-hot"
    ));
}
