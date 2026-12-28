use super::*;
use goat2_contracts::{
    ChildCounts, EngineConfig, Epoch, FollowUpMode, LogLine, ModelSelection, ProviderInstanceId,
    RuntimeMode, ThreadKind, ThreadStatus,
};

fn card(id: &str, updated_at: &str) -> ThreadCard {
    ThreadCard {
        origin_client: None,
        external_job_id: None,
        has_delivered_conversation: None,
        goal: None,
        queue_held: false,
        queue_revision: None,
        pre_compaction_recommended: false,
        execution_fence: Default::default(),
        bot_api_origin: None,
        cache_keep_warm: None,
        interaction_mode: Default::default(),
        id: ThreadId::from(id),
        kind: ThreadKind::Worker,
        title: format!("worker {id}"),
        project_id: None,
        bot_id: None,
        parent: None,
        launched_by: None,
        side_chat_of: None,
        engine: EngineConfig {
            additional_workspace_roots: None,
            interaction_mode: None,
            provider_instance_id: ProviderInstanceId::from("codex"),
            model_selection: ModelSelection {
                instance_id: ProviderInstanceId::from("codex"),
                model: "m".into(),
                options: None,
            },
            runtime_mode: RuntimeMode::Auto,
            cwd: "/tmp".into(),
        },
        engine_ref: None,
        status: ThreadStatus::Idle,
        needs_you: None,
        active_run_id: None,
        effective_cwd: None,
        active_run_started_at: None,
        created_at: None,
        latest_user_message_at: None,
        latest_answer_excerpt: String::new(),
        children: ChildCounts::default(),
        follow_up_mode: FollowUpMode::Steer,
        archived_at: None,
        organized_parent_thread_id: None,
        pinned_at: None,
        pin_order_key: None,
        workspace: None,
        snoozed_until: None,
        snoozed_at: None,
        settled_at: None,
        unsettled_at: None,
        settled_override: None,
        auto_settle_disabled_at: None,
        forked_from: None,
        title_source: None,
        needs_you_at: None,
        last_activity_at: None,
        latest_run_completed_at: None,
        latest_run_outcome: None,
        latest_run_reason: None,
        persistence_paused_run_id: None,
        last_snooze_wake_at: None,
        updated_at: updated_at.into(),
        epoch: Epoch::new("ep-1"),
        applied_seq: 1,
        card_seq: 1,
        open_asks: 0,
        unread: false,
        woke_at: None,
        context_usage: None,
        open_resends: None,
        pull_requests: None,
        background_wake: false,
        can_promote_to_steer: None,
        active_background_processes: None,
        title_regeneration: None,
        last_title_regeneration: None,
        machine: None,
        fenced: None,
        provider_wait: None,
        start_hold: None,
        run_stop: None,
        repository_key: None,
        root_commit_sha: None,
        checkout: None,
        handoff_pending: None,
        bot_work_kind: None,
    }
}

#[test]
fn thread_list_pagination_is_deterministic_with_timestamp_ties_and_exhausts_cleanly() {
    let cards = vec![
        card("thr-c", "2026-12-01T10:00:00Z"),
        card("thr-a", "2026-12-01T12:00:00Z"),
        card("thr-b", "2026-12-01T12:00:00Z"),
        card("thr-d", "2026-12-01T11:00:00Z"),
        card("thr-e", "2026-12-01T09:00:00Z"),
    ];
    let mut seen = Vec::new();
    let mut cursor: Option<ThreadListCursor> = None;
    let mut pages = 0usize;
    loop {
        pages += 1;
        let (page, truncated, next_cursor) =
            paginate_thread_cards(cards.clone(), 2, cursor.as_ref());
        seen.extend(page.into_iter().map(|c| c.id.as_str().to_owned()));
        if !truncated {
            assert!(next_cursor.is_none());
            break;
        }
        let raw = next_cursor.expect("truncated page must return nextCursor");
        cursor = Some(serde_json::from_str(&raw).unwrap());
    }
    assert_eq!(pages, 3);
    assert_eq!(seen, vec!["thr-a", "thr-b", "thr-d", "thr-c", "thr-e"]);
}

#[test]
fn thread_read_page_byte_cap_trims_front_preserving_seamless_before_paging() {
    let make_line = |seq: u64, payload_len: usize| LogLine {
        v: 1,
        seq,
        at: "2026-12-01T12:00:00Z".into(),
        event: LogEvent::UserNotified(UserNotified {
            work: None,
            stall: None,
            webhook: None,
            run_id: None,
            kind: goat2_contracts::NotifyKind::Ack,
            text: "x".repeat(payload_len),
            source: None,
        }),
    };
    let all: Vec<LogLine> = (1..=6).map(|seq| make_line(seq, 8000)).collect();
    // Walk backwards with `before`, just like thread.read callers do.
    let mut collected_seqs = Vec::new();
    let mut before = u64::MAX;
    loop {
        let window: Vec<LogLine> = all.iter().filter(|l| l.seq < before).cloned().collect();
        if window.is_empty() {
            break;
        }
        let (kept, trimmed) = cap_thread_read_lines(window, THREAD_READ_PAGE_MAX_BYTES);
        assert!(!kept.is_empty());
        for l in kept.iter().rev() {
            collected_seqs.push(l.seq);
        }
        if !trimmed {
            break;
        }
        before = kept.first().unwrap().seq;
    }
    collected_seqs.reverse();
    assert_eq!(collected_seqs, vec![1, 2, 3, 4, 5, 6]);

    // Even a single line exceeding the budget is still returned so paging advances.
    let huge = vec![make_line(1, 40_000), make_line(2, 40_000)];
    let (kept, trimmed) = cap_thread_read_lines(huge, THREAD_READ_PAGE_MAX_BYTES);
    assert_eq!(kept.len(), 1);
    assert_eq!(kept[0].seq, 2);
    assert!(trimmed);
}
