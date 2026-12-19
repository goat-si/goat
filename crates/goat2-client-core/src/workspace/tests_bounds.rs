use super::tests_list::sample_thread;
use super::*;
use crate::changes::CHANGE_OVERHEAD_BYTES;
use crate::contracts::DEFAULT_DRAIN_BATCH_BYTES;

fn empty_session(key: ThreadSessionKey, base: u64) -> ThreadSessionSnapshot {
    ThreadSessionSnapshot {
        key,
        base_revision: base,
        turn_id: None,
        turn_status: TurnLifecycleStatus::Idle,
        error_message: None,
        items: vec![],
        pending_approvals: vec![],
        pending_asks: vec![],
    }
}

#[test]
fn compaction_collapses_4097_distinct_sessions_to_single_full_resync_event() {
    let mut core = WorkspaceCore::new();
    for i in 0..=(MAX_PENDING_CHANGES) {
        let key = ThreadSessionKey::new("env-1", format!("thr-{i}"));
        core.set_active_thread(Some(key.clone())).expect("focus");
        core.reset_session(empty_session(key.clone(), 1), false)
            .expect("reset");
        core.close_session(key).expect("close");
    }
    assert_eq!(core.stats().open_sessions, 0);
    assert_eq!(core.pending_changes(), 1);
    let batch = core.drain_changes(0);
    assert_eq!(batch.changes.len(), 1);
    assert_eq!(batch.estimated_bytes, CHANGE_OVERHEAD_BYTES);
    assert!(matches!(
        batch.changes[0],
        WorkspaceChange::FullResyncRequired { .. }
    ));
    assert!(!batch.has_more);
}

#[test]
fn compaction_collapses_oversized_distinct_session_keys_under_4mib_cap() {
    let mut core = WorkspaceCore::new();
    let pad = "k".repeat(64_780);
    for i in 0..66 {
        let key = ThreadSessionKey::new("env-1", format!("s{i:04}-{pad}"));
        core.set_active_thread(Some(key.clone())).expect("focus");
        core.reset_session(empty_session(key, 1), false)
            .expect("reset");
    }
    assert_eq!(core.pending_changes(), 1);
    let batch = core.drain_changes(0);
    assert_eq!(batch.estimated_bytes, CHANGE_OVERHEAD_BYTES);
    assert!(matches!(
        batch.changes[0],
        WorkspaceChange::FullResyncRequired { .. }
    ));
}

#[test]
fn oversized_indivisible_item_and_20k_empty_approval_options_downgrade_within_64kib_budget() {
    let mut core = WorkspaceCore::new();
    let key = ThreadSessionKey::new("env-1", "thr-big");
    core.set_active_thread(Some(key.clone())).expect("focus");
    core.reset_session(empty_session(key.clone(), 7), false)
        .expect("reset");
    let _ = core.drain_changes(0);

    // 100 KiB indivisible item upsert must downgrade to bounded SessionInvalidated (<= 64 KiB).
    core.upsert_session_item(
        key.clone(),
        ConversationItem {
            item_id: "huge-item".into(),
            turn_id: None,
            kind: ConversationItemKind::AssistantMessage,
            text: "z".repeat(100_000),
            text_utf16_len: 100_000,
            streaming: false,
            tool_name: None,
            tool_status: None,
            created_at_ms: 1_000,
            updated_at_ms: 1_000,
        },
    )
    .expect("upsert huge");
    let item_batch = core.drain_changes(0);
    assert!(item_batch.estimated_bytes <= DEFAULT_DRAIN_BATCH_BYTES);
    assert!(matches!(
        item_batch.changes.as_slice(),
        [WorkspaceChange::SessionInvalidated {
            base_revision: 7,
            ..
        }]
    ));

    // Approval with 20,000 empty options must account for Vec element overhead and downgrade cleanly.
    let card = PendingApprovalCard {
        request_id: "req-20k".into(),
        item_id: None,
        request_kind: "permission".into(),
        title: "Huge options".into(),
        detail: "d".into(),
        reason: None,
        app_name: None,
        options: vec![String::new(); 20_000],
        response_capability: ApprovalResponseCapability::Live,
        supports_feedback: false,
        created_at_ms: 2_000,
    };
    assert!(card.estimated_bytes() > DEFAULT_DRAIN_BATCH_BYTES);
    core.upsert_pending_approval(key, card).expect("approval");
    loop {
        let batch = core.drain_changes(0);
        assert!(
            batch.estimated_bytes <= DEFAULT_DRAIN_BATCH_BYTES,
            "drained {} bytes > 64 KiB",
            batch.estimated_bytes
        );
        if !batch.has_more {
            break;
        }
    }
}

#[test]
fn compaction_emits_session_removed_not_invalidated_after_hidden_close() {
    let mut core = WorkspaceCore::new();
    let k1 = ThreadSessionKey::new("env-1", "thr-closed");
    let k2 = ThreadSessionKey::new("env-1", "thr-other");

    core.set_active_thread(Some(k1.clone())).expect("focus k1");
    core.reset_session(empty_session(k1.clone(), 4), false)
        .expect("reset k1");
    // Switch away from k1, then close k1 while unfocused.
    core.set_active_thread(Some(k2)).expect("focus k2");
    assert!(core.close_session(k1.clone()).expect("close k1"));

    // Trigger queue compaction via list updates (still below distinct-session cap).
    for i in 0..(MAX_PENDING_CHANGES + 10) {
        core.upsert_thread(sample_thread("env-1", &format!("t-{i}"), "p1", "Title"))
            .expect("upsert");
    }

    let batch = core.drain_changes(0);
    assert!(
        batch
            .changes
            .iter()
            .any(|c| matches!(c, WorkspaceChange::SessionRemoved { key, .. } if key == &k1)),
        "closed session must compact to SessionRemoved, got {:?}",
        batch.changes
    );
    assert!(
        !batch
            .changes
            .iter()
            .any(|c| matches!(c, WorkspaceChange::SessionInvalidated { key, .. } if key == &k1))
    );
}

#[test]
fn reset_session_rejects_empty_item_and_request_ids() {
    let mut core = WorkspaceCore::new();
    let key = ThreadSessionKey::new("env-1", "thr-val");

    let mut bad_item = empty_session(key.clone(), 1);
    bad_item.items.push(ConversationItem {
        item_id: "   ".into(),
        turn_id: None,
        kind: ConversationItemKind::AssistantMessage,
        text: "x".into(),
        text_utf16_len: 1,
        streaming: false,
        tool_name: None,
        tool_status: None,
        created_at_ms: 1,
        updated_at_ms: 1,
    });
    assert!(matches!(
        core.reset_session(bad_item, false),
        Err(WorkspaceError::InvalidQuery { field, .. }) if field == "item_id"
    ));

    let mut bad_approval = empty_session(key, 1);
    bad_approval.pending_approvals.push(PendingApprovalCard {
        request_id: "".into(),
        item_id: None,
        request_kind: "perm".into(),
        title: "t".into(),
        detail: "d".into(),
        reason: None,
        app_name: None,
        options: vec![],
        response_capability: ApprovalResponseCapability::Live,
        supports_feedback: false,
        created_at_ms: 1,
    });
    assert!(matches!(
        core.reset_session(bad_approval, false),
        Err(WorkspaceError::InvalidQuery { field, .. }) if field == "request_id"
    ));
}
