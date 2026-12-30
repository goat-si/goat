use crate::activity::{
    ActivityBucket, ActivityError, ActivityFilter, ActivityInboxStore, ActivityItemInput,
    ActivityItemKey, ActivityItemKind, ActivityTab, DEFAULT_STREAM_COALESCE_MS, NeedsYouReason,
    OFFSCREEN_BACKPRESSURE_MS, ThreadSessionCoalescer,
};
use crate::contracts::{ClientSurface, CoreContractError};

fn base_item(env: &str, id: &str, tab: ActivityTab) -> ActivityItemInput {
    ActivityItemInput {
        key: ActivityItemKey::new(env, id),
        kind: match tab {
            ActivityTab::Bots => ActivityItemKind::BotTask,
            ActivityTab::Approvals => ActivityItemKind::Approval,
            _ => ActivityItemKind::Thread,
        },
        tab,
        title: format!("Item {id}"),
        owned_by_current_user: true,
        has_pending_approvals: false,
        has_pending_user_input: false,
        pending_user_input_at_ms: None,
        has_pending_subagent_request: false,
        pending_guest_message_count: 0,
        has_actionable_proposed_plan: false,
        is_running: false,
        is_failed: false,
        failed_at_ms: None,
        has_runtime_error: false,
        is_settled: false,
        is_archived: false,
        is_pinned: false,
        snoozed_at_ms: None,
        snoozed_until_ms: None,
        last_activity_at_ms: 1_000,
        last_read_at_ms: None,
    }
}

#[test]
fn priority_bucketing_orders_needs_you_running_unread_done_snoozed_and_settled() {
    let mut store = ActivityInboxStore::new();
    let now = 5_000;

    let mut approval = base_item("env-1", "t-approval", ActivityTab::Approvals);
    approval.has_pending_approvals = true;
    approval.last_activity_at_ms = 2_000;
    store.upsert_item(approval, now).unwrap();

    let mut running = base_item("env-1", "t-running", ActivityTab::Threads);
    running.is_running = true;
    running.last_activity_at_ms = 4_000;
    store.upsert_item(running, now).unwrap();

    let mut unread = base_item("env-1", "t-unread", ActivityTab::Threads);
    unread.last_activity_at_ms = 3_000;
    store.upsert_item(unread, now).unwrap();

    let mut settled = base_item("env-1", "t-settled", ActivityTab::Bots);
    settled.last_activity_at_ms = 3_500;
    settled.last_read_at_ms = Some(3_500);
    store.upsert_item(settled, now).unwrap();

    let snooze_target = base_item("env-1", "t-snoozed", ActivityTab::Bots);
    store.upsert_item(snooze_target, now).unwrap();
    store
        .snooze_item(
            &ActivityItemKey::new("env-1", "t-snoozed"),
            now,
            now + 60_000,
        )
        .unwrap();

    let all = store.list_items(
        &ActivityFilter {
            include_snoozed: true,
            include_settled: true,
            ..ActivityFilter::default()
        },
        now,
    );
    let order: Vec<(&str, ActivityBucket)> = all
        .iter()
        .map(|item| (item.key.item_id.as_str(), item.bucket))
        .collect();
    assert_eq!(
        order,
        vec![
            ("t-approval", ActivityBucket::NeedsYou),
            ("t-running", ActivityBucket::Running),
            ("t-unread", ActivityBucket::UnreadDone),
            ("t-snoozed", ActivityBucket::Snoozed),
            ("t-settled", ActivityBucket::Settled),
        ]
    );
}

#[test]
fn snooze_and_unsnooze_preserve_exact_reverse_state_and_wake_early_on_hand_raise() {
    let mut store = ActivityInboxStore::new();
    let key = ActivityItemKey::new("env-1", "t-q");

    // Item has an existing user-input question asked at t=1_000 -> snoozable ("ask me later").
    let mut item = base_item("env-1", "t-q", ActivityTab::Threads);
    item.has_pending_user_input = true;
    item.pending_user_input_at_ms = Some(1_000);
    item.last_activity_at_ms = 1_000;
    let initial = store.upsert_item(item.clone(), 2_000).unwrap();
    assert_eq!(initial.bucket, ActivityBucket::NeedsYou);
    assert!(store.can_snooze(&key).unwrap());

    // Snooze at t=2_000 until t=10_000.
    let snoozed = store.snooze_item(&key, 2_000, 10_000).unwrap();
    assert_eq!(snoozed.bucket, ActivityBucket::Snoozed);
    assert_eq!(
        snoozed.snooze.as_ref().unwrap().previous_bucket,
        ActivityBucket::NeedsYou
    );

    // Manual unsnooze restores exact reverse state (NeedsYou, unread).
    let restored = store.unsnooze_item(&key, 3_000).unwrap();
    assert_eq!(restored.bucket, ActivityBucket::NeedsYou);
    assert!(restored.snooze.is_none());

    // Re-snooze at t=3_000 until t=10_000, then receive a *newer* question at t=4_000 -> early wake!
    store.snooze_item(&key, 3_000, 10_000).unwrap();
    let mut updated = item;
    updated.snoozed_at_ms = Some(3_000);
    updated.snoozed_until_ms = Some(10_000);
    updated.pending_user_input_at_ms = Some(4_000);
    let woken = store.upsert_item(updated, 4_500).unwrap();
    assert_eq!(woken.bucket, ActivityBucket::NeedsYou);
    assert_eq!(
        woken.woke_early_reason,
        Some(NeedsYouReason::PendingUserInput)
    );

    // Pending approval cannot be snoozed at all.
    let mut approval = base_item("env-1", "t-appr", ActivityTab::Approvals);
    approval.has_pending_approvals = true;
    store.upsert_item(approval, 5_000).unwrap();
    let appr_key = ActivityItemKey::new("env-1", "t-appr");
    assert!(!store.can_snooze(&appr_key).unwrap());
    assert!(matches!(
        store.snooze_item(&appr_key, 5_000, 10_000),
        Err(ActivityError::Contract(CoreContractError::Conflict { .. }))
    ));
}

#[test]
fn expired_snoozes_restore_unread_done_automatically() {
    let mut store = ActivityInboxStore::new();
    let key = ActivityItemKey::new("env-1", "t-1");
    let item = base_item("env-1", "t-1", ActivityTab::Threads);
    store.upsert_item(item, 1_000).unwrap();
    store.snooze_item(&key, 1_000, 5_000).unwrap();

    assert!(store.process_expired_snoozes(4_999).is_empty());
    let woken = store.process_expired_snoozes(5_000);
    assert_eq!(woken, vec![key]);

    let visible = store.list_items(&ActivityFilter::default(), 5_000);
    assert_eq!(visible.len(), 1);
    assert_eq!(visible[0].bucket, ActivityBucket::UnreadDone);
}

#[test]
fn tab_badges_owned_agents_filter_and_mark_all_read_are_deterministic() {
    let mut store = ActivityInboxStore::new();
    let now = 2_000;

    let mut mine_needs_you = base_item("env-1", "t-mine-fail", ActivityTab::Threads);
    mine_needs_you.is_failed = true;
    mine_needs_you.owned_by_current_user = true;
    store.upsert_item(mine_needs_you, now).unwrap();

    let mut peer_needs_you = base_item("env-1", "t-peer-appr", ActivityTab::Approvals);
    peer_needs_you.has_pending_approvals = true;
    peer_needs_you.owned_by_current_user = false;
    store.upsert_item(peer_needs_you, now).unwrap();

    let mut mine_unread_bot = base_item("env-1", "b-mine-done", ActivityTab::Bots);
    mine_unread_bot.owned_by_current_user = true;
    store.upsert_item(mine_unread_bot, now).unwrap();

    let all_summary = store.summary(false, now);
    assert_eq!(all_summary.needs_you_count, 2);
    assert_eq!(all_summary.unread_done_count, 1);
    assert_eq!(all_summary.total_unread_count, 3);

    let owned_summary = store.summary(true, now);
    assert_eq!(owned_summary.needs_you_count, 1);
    assert_eq!(owned_summary.unread_done_count, 1);
    assert_eq!(owned_summary.total_unread_count, 2);

    let owned_only = store.list_items(
        &ActivityFilter {
            owned_agents_only: true,
            ..ActivityFilter::default()
        },
        now,
    );
    assert_eq!(owned_only.len(), 2);
    assert!(owned_only.iter().all(|item| item.owned_by_current_user));

    // Mark-all-read on Bots tab clears only UnreadDone in Bots, leaving NeedsYou untouched.
    let cleared = store.mark_all_read(
        &ActivityFilter {
            tab: ActivityTab::Bots,
            ..ActivityFilter::default()
        },
        3_000,
        3_000,
    );
    assert_eq!(cleared, 1);
    let after = store.summary(false, 3_000);
    assert_eq!(after.needs_you_count, 2);
    assert_eq!(after.unread_done_count, 0);

    // Mark unread flips settled bot item back to UnreadDone.
    let reunread = store
        .mark_unread(&ActivityItemKey::new("env-1", "b-mine-done"), 3_500)
        .unwrap();
    assert_eq!(reunread.bucket, ActivityBucket::UnreadDone);
}

#[test]
fn change_drain_respects_byte_budget_without_stalling() {
    let mut store = ActivityInboxStore::new();
    for idx in 0..10 {
        let item = base_item("env-1", &format!("t-{idx}"), ActivityTab::Threads);
        store.upsert_item(item, 1_000 + idx).unwrap();
    }

    let mut total_drained = 0;
    let mut batches = 0;
    loop {
        let batch = store.drain_changes(300);
        assert!(!batch.changes.is_empty());
        total_drained += batch.changes.len();
        batches += 1;
        if !batch.has_more {
            break;
        }
    }
    assert!(batches > 1);
    assert_eq!(total_drained, 20); // 10 ItemUpserted + 10 SummaryUpdated
    assert_eq!(store.pending_changes(), 0);
}

#[test]
fn session_coalescer_applies_opt7_windows_and_memory_eviction() {
    let mut coalescer = ThreadSessionCoalescer::new();
    coalescer.open_session("env-1", "t-fg", 100).unwrap();
    coalescer.open_session("env-1", "t-bg", 100).unwrap();
    coalescer.set_active_surface(ClientSurface::Thread {
        environment_id: "env-1".into(),
        thread_id: "t-fg".into(),
    });

    assert_eq!(
        coalescer.coalesce_window_ms("env-1", "t-fg"),
        DEFAULT_STREAM_COALESCE_MS
    );
    assert_eq!(
        coalescer.coalesce_window_ms("env-1", "t-bg"),
        OFFSCREEN_BACKPRESSURE_MS
    );

    let d1 = coalescer
        .enqueue_delta("env-1", "t-fg", "hello ".into(), 100)
        .unwrap();
    assert!(d1.flushed.is_none());
    assert_eq!(d1.next_flush_at_ms, Some(100 + DEFAULT_STREAM_COALESCE_MS));

    let d2 = coalescer
        .enqueue_delta("env-1", "t-bg", "offscreen ".into(), 100)
        .unwrap();
    assert!(d2.flushed.is_none());
    assert_eq!(d2.next_flush_at_ms, Some(100 + OFFSCREEN_BACKPRESSURE_MS));

    // At 148ms only foreground flushes.
    let at_48 = coalescer.flush_due(148);
    assert_eq!(at_48.len(), 1);
    assert_eq!(at_48[0].thread_id, "t-fg");

    // Memory warning evicts offscreen session while keeping foreground active thread.
    let report = coalescer.evict_on_memory_warning(true);
    assert_eq!(report.evicted_thread_ids, vec!["t-bg".to_owned()]);
    assert_eq!(report.retained_session_count, 1);
    assert_eq!(report.freed_buffered_bytes, "offscreen ".len() as u64);

    // Enqueueing to evicted session returns SessionNotOpen.
    assert!(matches!(
        coalescer.enqueue_delta("env-1", "t-bg", "late".into(), 200),
        Err(ActivityError::SessionNotOpen { .. })
    ));
}

#[test]
fn imported_snooze_without_start_timestamp_keeps_questions_and_runtime_errors_visible() {
    let mut store = ActivityInboxStore::new();

    // Missing snoozed_at_ms MUST NOT invent ingestion time (250) and hide question from t=200.
    let mut question = base_item("env-1", "t-imported-q", ActivityTab::Threads);
    question.has_pending_user_input = true;
    question.pending_user_input_at_ms = Some(200);
    question.snoozed_at_ms = None;
    question.snoozed_until_ms = Some(400);
    let projected = store.upsert_item(question, 250).unwrap();
    assert_eq!(projected.bucket, ActivityBucket::NeedsYou);
    assert_eq!(
        projected.woke_early_reason,
        Some(NeedsYouReason::PendingUserInput)
    );

    // Fresh runtime error (without is_failed) wakes an active snooze early.
    let mut runtime_err = base_item("env-1", "t-runtime-err", ActivityTab::Threads);
    runtime_err.has_runtime_error = true;
    runtime_err.is_failed = false;
    runtime_err.failed_at_ms = Some(300);
    runtime_err.snoozed_at_ms = Some(200);
    runtime_err.snoozed_until_ms = Some(500);
    let woken_err = store.upsert_item(runtime_err, 350).unwrap();
    assert_eq!(woken_err.bucket, ActivityBucket::NeedsYou);
    assert_eq!(
        woken_err.woke_early_reason,
        Some(NeedsYouReason::RuntimeError)
    );

    // Marking read while snoozed is preserved when unsnoozed (does not revert to unread).
    let key = ActivityItemKey::new("env-1", "t-read-while-snoozed");
    let item = base_item("env-1", "t-read-while-snoozed", ActivityTab::Threads);
    store.upsert_item(item, 1_000).unwrap();
    store.snooze_item(&key, 1_000, 9_000).unwrap();
    store.mark_read(&key, 2_000, 2_000).unwrap();
    let after_unsnooze = store.unsnooze_item(&key, 3_000).unwrap();
    assert_eq!(after_unsnooze.bucket, ActivityBucket::Settled);

    // Host read watermark advancing while snoozed is also preserved on unsnooze.
    let key2 = ActivityItemKey::new("env-1", "t-host-read-snoozed");
    let mut item2 = base_item("env-1", "t-host-read-snoozed", ActivityTab::Threads);
    item2.last_activity_at_ms = 300;
    store.upsert_item(item2.clone(), 310).unwrap();
    store.snooze_item(&key2, 310, 9_000).unwrap();
    item2.snoozed_at_ms = Some(310);
    item2.snoozed_until_ms = Some(9_000);
    item2.last_read_at_ms = Some(320);
    store.upsert_item(item2, 330).unwrap();
    let unsnoozed2 = store.unsnooze_item(&key2, 340).unwrap();
    assert_eq!(unsnoozed2.last_read_at_ms, Some(320));
    assert_eq!(unsnoozed2.bucket, ActivityBucket::Settled);
}

#[test]
fn enqueue_tagged_delta_enforces_utf16_contiguity_for_duplicates_overlaps_and_gaps() {
    use crate::activity::TaggedDeltaInput;

    let mut coalescer = ThreadSessionCoalescer::new();
    coalescer.set_active_surface(ClientSurface::Thread {
        environment_id: "env-1".into(),
        thread_id: "t-1".into(),
    });

    // 1. First chunk with surrogate-pair emoji: "Hi 😀" = 5 UTF-16 code units.
    let o1 = coalescer
        .enqueue_tagged_delta(
            TaggedDeltaInput {
                environment_id: "env-1".into(),
                thread_id: "t-1".into(),
                item_id: "item-1".into(),
                offset_utf16: 0,
                text: "Hi 😀".into(),
                stream_kind: Some("assistant_message".into()),
                stream_epoch: 1,
                is_final: false,
                replace: false,
            },
            100,
        )
        .unwrap();
    assert!(o1.switched_out.is_none());
    assert!(o1.flushed.is_none());

    // 2. Exact duplicate chunk MUST NOT be concatenated into "Hi 😀Hi 😀".
    let dup = coalescer
        .enqueue_tagged_delta(
            TaggedDeltaInput {
                environment_id: "env-1".into(),
                thread_id: "t-1".into(),
                item_id: "item-1".into(),
                offset_utf16: 0,
                text: "Hi 😀".into(),
                stream_kind: Some("assistant_message".into()),
                stream_epoch: 1,
                is_final: false,
                replace: false,
            },
            105,
        )
        .unwrap();
    assert!(dup.switched_out.is_none());
    assert!(dup.flushed.is_none());

    // 3. Contiguous chunk at offset 5 merges cleanly.
    let contig = coalescer
        .enqueue_tagged_delta(
            TaggedDeltaInput {
                environment_id: "env-1".into(),
                thread_id: "t-1".into(),
                item_id: "item-1".into(),
                offset_utf16: 5,
                text: "!".into(),
                stream_kind: Some("assistant_message".into()),
                stream_epoch: 1,
                is_final: false,
                replace: false,
            },
            110,
        )
        .unwrap();
    assert!(contig.switched_out.is_none());
    assert!(contig.flushed.is_none());

    // 4. Gapped chunk at offset 12 (> 6) MUST flush [0..6) in switched_out instead of merging.
    let gapped = coalescer
        .enqueue_tagged_delta(
            TaggedDeltaInput {
                environment_id: "env-1".into(),
                thread_id: "t-1".into(),
                item_id: "item-1".into(),
                offset_utf16: 12,
                text: "tail".into(),
                stream_kind: Some("assistant_message".into()),
                stream_epoch: 1,
                is_final: true,
                replace: false,
            },
            115,
        )
        .unwrap();
    let prev = gapped
        .switched_out
        .expect("gapped chunk must flush earlier contiguous range");
    assert_eq!(prev.meta.first_offset_utf16, 0);
    assert_eq!(prev.packet.deltas.concat(), "Hi 😀!");
    let tail = gapped.flushed.expect("final gapped chunk flushes");
    assert_eq!(tail.meta.first_offset_utf16, 12);
    assert_eq!(tail.meta.next_expected_offset_utf16, 16);
    assert_eq!(tail.packet.deltas.concat(), "tail");

    // 5. Post-flush duplicate chunk is also dropped (and preserves is_final without duplicating text).
    let post_dup = coalescer
        .enqueue_tagged_delta(
            TaggedDeltaInput {
                environment_id: "env-1".into(),
                thread_id: "t-1".into(),
                item_id: "item-1".into(),
                offset_utf16: 12,
                text: "tail".into(),
                stream_kind: Some("assistant_message".into()),
                stream_epoch: 1,
                is_final: false,
                replace: false,
            },
            120,
        )
        .unwrap();
    assert!(post_dup.switched_out.is_none());
    assert!(post_dup.flushed.is_none());

    // 6. Clean partial overlap trims overlapping prefix and appends only the suffix.
    let mut c2 = ThreadSessionCoalescer::new();
    c2.enqueue_tagged_delta(
        TaggedDeltaInput {
            environment_id: "env-1".into(),
            thread_id: "t-2".into(),
            item_id: "item-2".into(),
            offset_utf16: 0,
            text: "Hello ".into(),
            stream_kind: Some("assistant_message".into()),
            stream_epoch: 1,
            is_final: false,
            replace: false,
        },
        100,
    )
    .unwrap();
    let overlap = c2
        .enqueue_tagged_delta(
            TaggedDeltaInput {
                environment_id: "env-1".into(),
                thread_id: "t-2".into(),
                item_id: "item-2".into(),
                offset_utf16: 3,
                text: "lo world".into(),
                stream_kind: Some("assistant_message".into()),
                stream_epoch: 1,
                is_final: true,
                replace: false,
            },
            110,
        )
        .unwrap();
    assert!(overlap.switched_out.is_none());
    let merged = overlap.flushed.expect("final trimmed overlap flushes");
    assert_eq!(merged.meta.first_offset_utf16, 0);
    assert_eq!(merged.meta.next_expected_offset_utf16, 11);
    assert_eq!(merged.packet.deltas.concat(), "Hello world");

    // 7. Mid-surrogate overlap never panics and separates packets instead of corrupting UTF-8.
    let mut c3 = ThreadSessionCoalescer::new();
    c3.enqueue_tagged_delta(
        TaggedDeltaInput {
            environment_id: "env-1".into(),
            thread_id: "t-3".into(),
            item_id: "item-3".into(),
            offset_utf16: 0,
            text: "😀".into(),
            stream_kind: Some("assistant_message".into()),
            stream_epoch: 1,
            is_final: false,
            replace: false,
        },
        100,
    )
    .unwrap();
    let mid_surrogate = c3
        .enqueue_tagged_delta(
            TaggedDeltaInput {
                environment_id: "env-1".into(),
                thread_id: "t-3".into(),
                item_id: "item-3".into(),
                offset_utf16: 1,
                text: "😀!".into(),
                stream_kind: Some("assistant_message".into()),
                stream_epoch: 1,
                is_final: true,
                replace: false,
            },
            110,
        )
        .unwrap();
    assert!(mid_surrogate.switched_out.is_some());
    assert!(mid_surrogate.flushed.is_some());

    // 8. Conflicting rewrite starting BEFORE meta.first_offset_utf16 (after prior flush) MUST NOT
    // bypass buffered-tail verification and corrupt buffered text.
    let mut c4 = ThreadSessionCoalescer::new();
    c4.set_active_surface(ClientSurface::Thread {
        environment_id: "env-1".into(),
        thread_id: "t-4".into(),
    });
    c4.enqueue_tagged_delta(
        TaggedDeltaInput {
            environment_id: "env-1".into(),
            thread_id: "t-4".into(),
            item_id: "item-4".into(),
            offset_utf16: 0,
            text: "Hello".into(),
            stream_kind: Some("assistant_message".into()),
            stream_epoch: 1,
            is_final: false,
            replace: false,
        },
        100,
    )
    .unwrap();
    let flushed_part1 = c4.flush_due_tagged(150);
    assert_eq!(flushed_part1.len(), 1);
    c4.enqueue_tagged_delta(
        TaggedDeltaInput {
            environment_id: "env-1".into(),
            thread_id: "t-4".into(),
            item_id: "item-4".into(),
            offset_utf16: 5,
            text: " world".into(),
            stream_kind: Some("assistant_message".into()),
            stream_epoch: 1,
            is_final: false,
            replace: false,
        },
        160,
    )
    .unwrap();
    let conflict = c4
        .enqueue_tagged_delta(
            TaggedDeltaInput {
                environment_id: "env-1".into(),
                thread_id: "t-4".into(),
                item_id: "item-4".into(),
                offset_utf16: 0,
                text: "COMPLETELY_DIFFERENT".into(),
                stream_kind: Some("assistant_message".into()),
                stream_epoch: 1,
                is_final: true,
                replace: false,
            },
            170,
        )
        .unwrap();
    let switched = conflict
        .switched_out
        .expect("conflicting pre-buffer rewrite must flush buffered text separately");
    assert_eq!(switched.meta.first_offset_utf16, 5);
    assert_eq!(switched.packet.deltas.concat(), " world");
    let rewritten = conflict.flushed.expect("final rewrite flushes");
    assert_eq!(rewritten.meta.first_offset_utf16, 0);
    assert_eq!(rewritten.packet.deltas.concat(), "COMPLETELY_DIFFERENT");

    // 9. replace: true advances last_watermark so an immediate duplicate delta is dropped.
    let mut c5 = ThreadSessionCoalescer::new();
    c5.enqueue_tagged_delta(
        TaggedDeltaInput {
            environment_id: "env-1".into(),
            thread_id: "t-5".into(),
            item_id: "item-5".into(),
            offset_utf16: 0,
            text: "Fresh".into(),
            stream_kind: Some("assistant_message".into()),
            stream_epoch: 1,
            is_final: false,
            replace: true,
        },
        100,
    )
    .unwrap();
    let dup_after_replace = c5
        .enqueue_tagged_delta(
            TaggedDeltaInput {
                environment_id: "env-1".into(),
                thread_id: "t-5".into(),
                item_id: "item-5".into(),
                offset_utf16: 0,
                text: "Fresh".into(),
                stream_kind: Some("assistant_message".into()),
                stream_epoch: 1,
                is_final: false,
                replace: false,
            },
            105,
        )
        .unwrap();
    assert!(dup_after_replace.switched_out.is_none());
    assert!(dup_after_replace.flushed.is_none());
    assert!(c5.flush_due_tagged(500).is_empty());
}

fn reference_summary(
    store: &ActivityInboxStore,
    owned_agents_only: bool,
    now_ms: u64,
) -> crate::activity::ActivitySummary {
    use crate::activity::{ActivitySummary, ActivityTabBadges};
    let items = store.list_items(
        &ActivityFilter {
            tab: ActivityTab::All,
            owned_agents_only,
            include_snoozed: true,
            include_settled: true,
            include_archived: false,
            environment_id: None,
        },
        now_ms,
    );
    let mut by_tab: Vec<ActivityTabBadges> = ActivityTab::CONCRETE_TABS
        .iter()
        .map(|&tab| ActivityTabBadges::empty(tab))
        .collect();
    let mut total = ActivityTabBadges::empty(ActivityTab::All);
    for item in items {
        for badge in
            std::iter::once(&mut total).chain(by_tab.iter_mut().filter(|b| b.tab == item.tab))
        {
            match item.bucket {
                ActivityBucket::NeedsYou => {
                    badge.needs_you_count += 1;
                    badge.total_unread_count += 1;
                }
                ActivityBucket::Running => badge.running_count += 1,
                ActivityBucket::UnreadDone => {
                    badge.unread_done_count += 1;
                    badge.total_unread_count += 1;
                }
                ActivityBucket::Snoozed => badge.snoozed_count += 1,
                ActivityBucket::Settled => {}
            }
        }
    }
    ActivitySummary {
        needs_you_count: total.needs_you_count,
        running_count: total.running_count,
        unread_done_count: total.unread_done_count,
        snoozed_count: total.snoozed_count,
        total_unread_count: total.total_unread_count,
        by_tab,
    }
}

#[test]
fn get_item_and_incremental_summary_match_full_scan_across_all_transitions_without_scanning() {
    let mut store = ActivityInboxStore::new();
    let check_summary = |s: &ActivityInboxStore, now_ms: u64| {
        for owned in [false, true] {
            assert_eq!(
                s.summary(owned, now_ms),
                reference_summary(s, owned, now_ms),
                "incremental summary drifted (owned={owned}, now_ms={now_ms})"
            );
        }
    };

    // 1. Seed 500 unsnoozed items across all tabs, buckets, archived & owned combinations.
    for i in 0..500u64 {
        let tab = match i % 3 {
            0 => ActivityTab::Threads,
            1 => ActivityTab::Bots,
            _ => ActivityTab::Approvals,
        };
        let mut input = base_item("env-1", &format!("item-{i}"), tab);
        input.last_activity_at_ms = 1_000 + i;
        input.owned_by_current_user = i % 2 == 0;
        input.is_archived = i % 11 == 0;
        input.is_running = i % 5 == 0;
        input.has_pending_user_input = i % 7 == 0;
        input.is_settled = i % 13 == 0;
        store.upsert_item(input, 2_000).unwrap();
    }

    // Pure O(1) summary: ZERO items scanned across 500 upserts when no snoozed items exist!
    assert_eq!(
        store.summary_items_scanned(),
        0,
        "unsnoozed burst must scan 0 items in summary()"
    );
    assert_eq!(
        store.list_items_calls(),
        0,
        "upserts must never call list_items()"
    );

    // Direct O(log N) get_item matches list_items projection byte-for-byte.
    let key_42 = ActivityItemKey::new("env-1", "item-42");
    let direct = store.get_item(&key_42, 2_000).expect("item-42 exists");
    let listed = store
        .list_items(
            &ActivityFilter {
                tab: ActivityTab::All,
                owned_agents_only: false,
                include_snoozed: true,
                include_settled: true,
                include_archived: true,
                environment_id: Some("env-1".into()),
            },
            2_000,
        )
        .into_iter()
        .find(|it| it.key == key_42)
        .expect("listed item-42");
    assert_eq!(direct, listed);
    assert!(
        store
            .get_item(&ActivityItemKey::new("env-1", "missing"), 2_000)
            .is_none()
    );

    check_summary(&store, 2_000);

    // 2. Mutate items through snooze, early hand-raise, unsnooze, expiry, mark_read/unread,
    //    mark_all_read, set_settled, archive toggle, and remove — checking summary equivalence at each step.
    let k1 = ActivityItemKey::new("env-1", "item-1");
    let k2 = ActivityItemKey::new("env-1", "item-2");
    let k3 = ActivityItemKey::new("env-1", "item-3");

    store.snooze_item(&k1, 2_000, 5_000).unwrap();
    check_summary(&store, 2_500);
    check_summary(&store, 6_000); // non-monotonic future check where snooze expired!
    check_summary(&store, 2_500); // non-monotonic back-in-time check!

    // Early hand-raise while snoozed (pending_user_input_at_ms > snoozed_at_ms) must wake into NeedsYou.
    let mut hand_raise = base_item("env-1", "item-1", ActivityTab::Bots);
    hand_raise.snoozed_at_ms = Some(2_000);
    hand_raise.snoozed_until_ms = Some(5_000);
    hand_raise.has_pending_user_input = true;
    hand_raise.pending_user_input_at_ms = Some(2_400);
    hand_raise.last_activity_at_ms = 2_400;
    store.upsert_item(hand_raise, 2_500).unwrap();
    check_summary(&store, 2_500);

    // Archive toggle (false -> true -> false) on an unsnoozed item.
    let mut toggle = base_item("env-1", "item-4", ActivityTab::Bots);
    toggle.is_archived = true;
    toggle.last_activity_at_ms = 2_500;
    store.upsert_item(toggle.clone(), 2_500).unwrap();
    check_summary(&store, 2_500);
    toggle.is_archived = false;
    store.upsert_item(toggle, 2_500).unwrap();
    check_summary(&store, 2_500);

    store.snooze_item(&k2, 2_000, 3_000).unwrap();
    check_summary(&store, 2_500);

    // Expire k2 only.
    let expired = store.process_expired_snoozes(3_500);
    assert_eq!(expired, vec![k2.clone()]);
    check_summary(&store, 3_500);

    store.unsnooze_item(&k1, 3_600).unwrap();
    check_summary(&store, 3_600);

    store.mark_read(&k1, 4_000, 4_000).unwrap();
    check_summary(&store, 4_000);

    store.mark_unread(&k1, 4_100).unwrap();
    check_summary(&store, 4_100);

    store.set_settled(&k3, true, 4_200).unwrap();
    check_summary(&store, 4_200);

    store.mark_all_read(&ActivityFilter::default(), 4_500, 4_500);
    check_summary(&store, 4_500);

    assert!(store.remove_item(&k1, 4_600));
    check_summary(&store, 4_600);
}

#[test]
fn idle_fast_path_eliminates_stacked_double_48ms_delay_while_preserving_backpressure() {
    use crate::CoalescedFrameBatcher;
    use crate::activity::TaggedDeltaInput;

    let mk = |thread_id: &str, item_id: &str, offset_utf16: u64, text: &str, is_final: bool| {
        TaggedDeltaInput {
            environment_id: "env-1".into(),
            thread_id: thread_id.into(),
            item_id: item_id.into(),
            offset_utf16,
            text: text.into(),
            stream_kind: Some("assistant_text".into()),
            stream_epoch: 1,
            is_final,
            replace: false,
        }
    };

    let mut batcher = CoalescedFrameBatcher::with_idle_fast_path(
        64,
        256 * 1024,
        CoalescedFrameBatcher::DEFAULT_ACTIVE_WINDOW_MS,
    )
    .with_offscreen_window(OFFSCREEN_BACKPRESSURE_MS);
    let _ = batcher.set_active_scope(["sock".to_owned()], Some("t-fg".to_owned()), 0);

    let mut coalescer = ThreadSessionCoalescer::with_idle_fast_path();
    coalescer.set_active_surface(ClientSurface::Thread {
        environment_id: "env-1".into(),
        thread_id: "t-fg".into(),
    });

    // 1. First foreground token at t=0: delivered at t=0 across BOTH stages (0 ms TTFT).
    let f0 = serde_json::json!({
        "type": "text_append", "subId": "s1", "threadId": "t-fg",
        "itemId": "i1", "offset": 0, "text": "Hello"
    })
    .to_string();
    assert_eq!(batcher.push_raw("sock", 1, f0, 0).len(), 1);
    let o0 = coalescer
        .enqueue_tagged_delta(mk("t-fg", "i1", 0, "Hello", false), 0)
        .unwrap();
    assert_eq!(
        o0.flushed.as_ref().map(|p| p.packet.deltas.concat()),
        Some("Hello".to_owned())
    );

    // 2. Burst at t=5..20: batcher flushes at t=21 (16 ms); coalescer anchors to last_flushed(0)+48=48.
    let f1 = serde_json::json!({
        "type": "text_append", "subId": "s1", "threadId": "t-fg",
        "itemId": "i1", "offset": 5, "text": " world"
    })
    .to_string();
    assert!(batcher.push_raw("sock", 1, f1, 5).is_empty());
    assert_eq!(batcher.next_deadline_ms(), Some(21));
    assert_eq!(batcher.flush_due(21).len(), 1);
    let o1 = coalescer
        .enqueue_tagged_delta(mk("t-fg", "i1", 5, " world", false), 21)
        .unwrap();
    assert!(o1.flushed.is_none());
    assert_eq!(coalescer.next_deadline_ms(), Some(48));
    let due = coalescer.flush_due_tagged(48);
    assert_eq!(due.len(), 1);
    assert_eq!(due[0].packet.deltas.concat(), " world");

    // 3. Offscreen thread still applies full 250 ms backpressure.
    let bg = coalescer
        .enqueue_tagged_delta(mk("t-bg", "i2", 0, "bg", false), 50)
        .unwrap();
    assert!(bg.flushed.is_none());
    assert_eq!(coalescer.next_deadline_ms(), Some(300));

    // 4. Configured 16 ms streaming foreground window bounds tagged deltas.
    let mut streamed = ThreadSessionCoalescer::new()
        .with_streaming_window_ms(ThreadSessionCoalescer::STREAMING_FOREGROUND_WINDOW_MS);
    streamed.set_active_surface(ClientSurface::Thread {
        environment_id: "env-1".into(),
        thread_id: "t-fg".into(),
    });
    let s0 = streamed
        .enqueue_tagged_delta(mk("t-fg", "i1", 0, "stream", false), 100)
        .unwrap();
    assert!(s0.flushed.is_none());
    assert_eq!(streamed.next_deadline_ms(), Some(116));
    assert!(streamed.flush_due_tagged(115).is_empty());
    let flushed_16 = streamed.flush_due_tagged(116);
    assert_eq!(flushed_16.len(), 1);
    assert_eq!(flushed_16[0].packet.deltas.concat(), "stream");

    // 5. Under idle_fast_path, switched_out and empty is_final flushes advance last_flushed_at_ms.
    let mut paced = ThreadSessionCoalescer::with_idle_fast_path();
    paced.set_active_surface(ClientSurface::Thread {
        environment_id: "env-1".into(),
        thread_id: "t-fg".into(),
    });
    assert!(
        paced
            .enqueue_tagged_delta(mk("t-fg", "item-a", 0, "a0", false), 0)
            .unwrap()
            .flushed
            .is_some()
    );
    assert!(
        paced
            .enqueue_tagged_delta(mk("t-fg", "item-a", 2, "a1", false), 10)
            .unwrap()
            .flushed
            .is_none()
    );
    let p2 = paced
        .enqueue_tagged_delta(mk("t-fg", "item-b", 0, "b0", false), 100)
        .unwrap();
    assert!(p2.switched_out.is_some());
    assert!(
        p2.flushed.is_none(),
        "new item chunk at same timestamp as switched_out must respect window pacing"
    );
    assert!(
        paced
            .enqueue_tagged_delta(mk("t-fg", "item-b", 2, "", true), 110)
            .unwrap()
            .flushed
            .is_some()
    );
    assert!(
        paced
            .enqueue_tagged_delta(mk("t-fg", "item-c", 0, "c0", false), 120)
            .unwrap()
            .flushed
            .is_none(),
        "chunk within window_ms of empty is_final flush must stay buffered"
    );
}
