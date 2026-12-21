//! Red-first tests for PR #6886 parity: latest-first `replayGap` & `historyBackfill`.

use crate::feed_projection::{
    HISTORY_BACKFILL_MAX_LIMIT, ProjectedReplayGap, ReplayBackfillError, ThreadReplayBackfillStore,
    advance_replay_gap, merge_replay_gap, project_history_backfill, project_thread_caught_up,
};
use crate::routing::WireMachineRef;
use goat2_contracts::{ClientFrame, Epoch, HostFrame, ReplayGap, ThreadCursor, ThreadId};
use serde_json::json;

#[test]
fn project_thread_caught_up_preserves_valid_replay_gap_and_ignores_invalid() {
    let valid_json = json!({
        "type": "thread_caught_up",
        "subId": "sub-1",
        "threadId": "thr-1",
        "cursor": { "epoch": "ep-1", "seq": 100 },
        "replayRule": 2,
        "replayGap": {
            "fromSeq": 21,
            "toSeq": 80,
            "omittedCount": 60,
            "cursor": { "epoch": "ep-1", "seq": 80 }
        }
    })
    .to_string();

    let projected = project_thread_caught_up(&valid_json).expect("valid caught_up");
    assert_eq!(
        projected.replay_gap,
        Some(ProjectedReplayGap {
            from_seq: 21,
            to_seq: 80,
            omitted_count: 60,
            cursor_epoch: "ep-1".into(),
            cursor_seq: 80,
        })
    );

    // Malformed gap (cursor.seq != toSeq) must fail closed to None without breaking thread open.
    let bad_gap_json = json!({
        "type": "thread_caught_up",
        "subId": "sub-1",
        "threadId": "thr-1",
        "cursor": { "epoch": "ep-1", "seq": 100 },
        "replayGap": {
            "fromSeq": 21,
            "toSeq": 80,
            "omittedCount": 60,
            "cursor": { "epoch": "ep-1", "seq": 79 }
        }
    })
    .to_string();
    let bad_projected = project_thread_caught_up(&bad_gap_json).expect("valid outer caught_up");
    assert_eq!(bad_projected.replay_gap, None);
}

#[test]
fn merge_and_advance_replay_gap_match_rn_thread_sync_semantics() {
    let g1 = ProjectedReplayGap {
        from_seq: 11,
        to_seq: 40,
        omitted_count: 30,
        cursor_epoch: "ep-1".into(),
        cursor_seq: 40,
    };
    let g2 = ProjectedReplayGap {
        from_seq: 61,
        to_seq: 90,
        omitted_count: 30,
        cursor_epoch: "ep-1".into(),
        cursor_seq: 90,
    };
    // Consecutive over-budget reconnects in same epoch merge into one spanning gap [11..=90].
    let merged = merge_replay_gap(Some(&g1), Some(&g2)).expect("merged");
    assert_eq!(
        merged,
        ProjectedReplayGap {
            from_seq: 11,
            to_seq: 90,
            omitted_count: 80,
            cursor_epoch: "ep-1".into(),
            cursor_seq: 90,
        }
    );

    // Different epoch replaces the old gap instead of merging across epochs.
    let g_ep2 = ProjectedReplayGap {
        from_seq: 5,
        to_seq: 20,
        omitted_count: 16,
        cursor_epoch: "ep-2".into(),
        cursor_seq: 20,
    };
    assert_eq!(merge_replay_gap(Some(&g1), Some(&g_ep2)), Some(g_ep2));

    // Advance with explicit nextBeforeSeq.
    let shrunk =
        advance_replay_gap(Some(&merged), &[71, 72, 90], true, Some(71)).expect("partially filled");
    assert_eq!(
        shrunk,
        ProjectedReplayGap {
            from_seq: 11,
            to_seq: 70,
            omitted_count: 60,
            cursor_epoch: "ep-1".into(),
            cursor_seq: 70,
        }
    );

    // Advance without nextBeforeSeq uses lowest seq in lines.
    let shrunk2 = advance_replay_gap(Some(&shrunk), &[55, 60, 70], true, None)
        .expect("partially filled from lines");
    assert_eq!(shrunk2.to_seq, 54);
    assert_eq!(shrunk2.omitted_count, 44);

    // Non-advancing response (nextBeforeSeq > toSeq) or !hasMore clears the gap.
    assert_eq!(
        advance_replay_gap(Some(&shrunk2), &[55], true, Some(56)),
        None
    );
    assert_eq!(
        advance_replay_gap(Some(&shrunk2), &[11, 12], false, None),
        None
    );
    assert_eq!(
        advance_replay_gap(Some(&shrunk2), &[11], true, Some(11)),
        None
    );
}

#[test]
fn replay_backfill_store_round_trips_real_contract_frames_without_blanking() {
    let mut store = ThreadReplayBackfillStore::new();

    // Serialize a real goat2-contracts HostFrame::ThreadCaughtUp with ReplayGap.
    let caught_up = HostFrame::ThreadCaughtUp {
        machine: None,
        sub_id: "sub-1".into(),
        thread_id: ThreadId::new("thr-1"),
        cursor: ThreadCursor {
            epoch: Epoch::new("ep-1"),
            seq: 120,
        },
        replay_rule: 2,
        card: None,
        fold: None,
        native_agents: Vec::new(),
        native_agents_truncated: 0,
        native_agents_from: None,
        inherited_history: None,
        folded_turns: Vec::new(),
        replay_gap: Some(ReplayGap {
            from_seq: 11,
            to_seq: 90,
            omitted_count: 80,
            cursor: ThreadCursor {
                epoch: Epoch::new("ep-1"),
                seq: 90,
            },
        }),
    };
    let caught_up_json = serde_json::to_string(&caught_up).expect("serialize caught_up");
    let state = store
        .apply_thread_caught_up_json("env-1", &caught_up_json)
        .expect("apply caught_up");
    assert_eq!(state.cursor_seq, 120);
    assert!(state.has_older);
    assert_eq!(state.replay_gap.as_ref().unwrap().from_seq, 11);
    assert_eq!(state.replay_gap.as_ref().unwrap().to_seq, 90);

    // Request a bounded backfill slice and verify wire_json deserializes as ClientFrame::HistoryBackfill!
    let cmd = store
        .begin_history_backfill("env-1", "thr-1", "req-bf-1", None, 999, Some(65_536))
        .expect("begin backfill");
    assert_eq!(cmd.from_seq, 11);
    assert_eq!(cmd.before_seq, 91);
    assert_eq!(cmd.limit, HISTORY_BACKFILL_MAX_LIMIT);
    let parsed_wire: ClientFrame =
        serde_json::from_str(&cmd.wire_json).expect("valid ClientFrame::HistoryBackfill");
    assert!(matches!(
        parsed_wire,
        ClientFrame::HistoryBackfill {
            req_id,
            from_seq: 11,
            before_seq: 91,
            limit: 500,
            max_bytes: Some(65_536),
            ..
        } if req_id == "req-bf-1"
    ));

    // Duplicate concurrent backfill for the same thread is rejected while req-bf-1 is in flight.
    assert!(matches!(
        store.begin_history_backfill("env-1", "thr-1", "req-bf-2", None, 100, None),
        Err(ReplayBackfillError::BackfillInFlight { .. })
    ));

    // Stale/mismatched reqId response is ignored without mutating state.
    let stale_json = json!({
        "type": "history_backfill",
        "reqId": "req-other",
        "threadId": "thr-1",
        "lines": [],
        "hasMore": false
    })
    .to_string();
    let stale = store
        .apply_history_backfill_json("env-1", &stale_json)
        .expect("parse stale");
    assert!(!stale.applied);
    assert_eq!(
        store
            .state("env-1", "thr-1")
            .unwrap()
            .in_flight_req_id
            .as_deref(),
        Some("req-bf-1")
    );

    // Matching first slice advances the gap from [11..=90] -> [11..=50].
    let slice1_json = json!({
        "type": "history_backfill",
        "reqId": "req-bf-1",
        "threadId": "thr-1",
        "lines": [
            { "v": 1, "seq": 51, "at": "2026-12-21T00:00:00Z", "type": "goal.updated", "goal": null },
            { "v": 1, "seq": 90, "at": "2026-12-21T00:00:01Z", "type": "goal.updated", "goal": null }
        ],
        "hasMore": true,
        "nextBeforeSeq": 51
    })
    .to_string();
    // Verify wire compatibility with goat2_contracts::HostFrame::HistoryBackfill.
    let parsed_host_frame: HostFrame =
        serde_json::from_str(&slice1_json).expect("valid HostFrame::HistoryBackfill");
    assert!(matches!(
        parsed_host_frame,
        HostFrame::HistoryBackfill { .. }
    ));
    let projected_bf = project_history_backfill(&slice1_json).expect("project backfill");
    assert_eq!(projected_bf.line_seqs, vec![51, 90]);
    let res1 = store
        .apply_history_backfill_json("env-1", &slice1_json)
        .expect("apply slice1");
    assert!(res1.applied);
    assert_eq!(res1.replay_gap.as_ref().unwrap().to_seq, 50);
    assert_eq!(res1.replay_gap.as_ref().unwrap().omitted_count, 40);

    // Second slice finishes the gap.
    let cmd2 = store
        .begin_history_backfill("env-1", "thr-1", "req-bf-2", None, 100, None)
        .expect("begin backfill 2");
    assert_eq!(cmd2.from_seq, 11);
    assert_eq!(cmd2.before_seq, 51);
    let slice2_json = json!({
        "type": "history_backfill",
        "reqId": "req-bf-2",
        "threadId": "thr-1",
        "lines": [{ "seq": 11, "ts": 1, "type": "turn_started", "runId": "r1" }],
        "hasMore": false
    })
    .to_string();
    let res2 = store
        .apply_history_backfill_json("env-1", &slice2_json)
        .expect("apply slice2");
    assert!(res2.applied);
    assert_eq!(res2.replay_gap, None);
}

#[test]
fn replay_backfill_store_handles_failure_retry_epoch_change_page_reconcile_and_eviction() {
    let mut store = ThreadReplayBackfillStore::new();
    let caught_up = json!({
        "type": "thread_caught_up",
        "subId": "sub-1",
        "threadId": "thr-r",
        "cursor": { "epoch": "ep-1", "seq": 100 },
        "replayGap": {
            "fromSeq": 10,
            "toSeq": 60,
            "omittedCount": 51,
            "cursor": { "epoch": "ep-1", "seq": 60 }
        }
    })
    .to_string();
    store
        .apply_thread_caught_up_json("env-1", &caught_up)
        .unwrap();

    // Begin with remote machine ref, then fail -> gap preserved and retryable.
    let remote = WireMachineRef {
        node_id: "node-remote".into(),
        name: "Mac Studio".into(),
    };
    let cmd = store
        .begin_history_backfill("env-1", "thr-r", "req-fail", Some(&remote), 0, None)
        .unwrap();
    let wire: ClientFrame = serde_json::from_str(&cmd.wire_json).expect("valid remote backfill");
    assert!(matches!(
        wire,
        ClientFrame::HistoryBackfill {
            machine: Some(_),
            limit: 100,
            ..
        }
    ));
    assert!(!store.fail_history_backfill("env-1", "thr-r", "req-wrong", "ignored"));
    assert!(store.fail_history_backfill("env-1", "thr-r", "req-fail", "timeout"));
    let after_fail = store.state("env-1", "thr-r").unwrap();
    assert_eq!(after_fail.in_flight_req_id, None);
    assert_eq!(after_fail.last_error.as_deref(), Some("timeout"));
    assert_eq!(after_fail.replay_gap.as_ref().unwrap().to_seq, 60);

    // Reconcile legacy read_page at gap.to_seq + 1 advances gap cleanly.
    let reconciled = store
        .reconcile_page_read("env-1", "thr-r", Some(61), &[41, 60], true, false)
        .unwrap();
    assert_eq!(reconciled.replay_gap.as_ref().unwrap().to_seq, 40);

    // Window eviction past gap.to_seq clears the unreachable gap while keeping has_older = true.
    let evicted = store.note_window_evicted("env-1", "thr-r", 41).unwrap();
    assert_eq!(evicted.replay_gap, None);
    assert!(evicted.has_older);

    // Epoch change on a subsequent ThreadCaughtUp with no gap clears stale-epoch gap.
    store
        .apply_thread_caught_up_json("env-1", &caught_up)
        .unwrap();
    assert!(store.state("env-1", "thr-r").unwrap().replay_gap.is_some());
    let new_epoch = json!({
        "type": "thread_caught_up",
        "subId": "sub-2",
        "threadId": "thr-r",
        "cursor": { "epoch": "ep-2", "seq": 5 }
    })
    .to_string();
    let switched = store
        .apply_thread_caught_up_json("env-1", &new_epoch)
        .unwrap();
    assert_eq!(switched.cursor_epoch, "ep-2");
    assert_eq!(switched.replay_gap, None);
}
