//! Red-first UniFFI handle tests for PR #6886 parity (`ThreadSessionHandle` `replayGap` &
//! `historyBackfill` state + commands).

use goat2_contracts::ClientFrame;
use serde_json::json;

use crate::thread_session_ffi::{
    FfiActivityError, FfiBackfillMachineRef, FfiClientSurface, ThreadSessionHandle,
};

#[test]
fn thread_session_handle_exposes_latest_first_replay_gap_and_backfill_without_blanking() {
    let handle = ThreadSessionHandle::new();
    handle
        .open_thread_session("env-1".into(), "thr-1".into(), 1_000)
        .unwrap();
    handle
        .set_active_surface(FfiClientSurface::Thread {
            environment_id: "env-1".into(),
            thread_id: "thr-1".into(),
        })
        .unwrap();
    // Enqueue a live delta first to prove applying caught_up with replayGap NEVER blanks the session.
    handle
        .enqueue_session_delta("env-1".into(), "thr-1".into(), "live-tail".into(), 1_000)
        .unwrap();

    let caught_up = json!({
        "type": "thread_caught_up",
        "subId": "sub-1",
        "threadId": "thr-1",
        "cursor": { "epoch": "ep-1", "seq": 150 },
        "replayRule": 2,
        "replayGap": {
            "fromSeq": 21,
            "toSeq": 100,
            "omittedCount": 80,
            "cursor": { "epoch": "ep-1", "seq": 100 }
        }
    })
    .to_string();

    let state = handle
        .apply_thread_caught_up_json("env-1".into(), caught_up)
        .expect("apply caught_up");
    assert_eq!(state.cursor_seq, 150);
    assert!(state.has_older);
    let gap = state.replay_gap.expect("replay_gap");
    assert_eq!(gap.from_seq, 21);
    assert_eq!(gap.to_seq, 100);
    assert_eq!(gap.omitted_count, 80);

    // Buffered live delta survived intact (no blanking/reload from seq 0).
    let flushed = handle.flush_due_session_deltas(2_000).unwrap();
    assert_eq!(flushed.len(), 1);
    assert_eq!(flushed[0].deltas, vec!["live-tail".to_owned()]);

    // Request bounded backfill command over UniFFI.
    let cmd = handle
        .begin_history_backfill(
            "env-1".into(),
            "thr-1".into(),
            "req-ffi-1".into(),
            Some(FfiBackfillMachineRef {
                node_id: "node-studio".into(),
                name: "Mac Studio".into(),
            }),
            50,
            Some(32_768),
        )
        .expect("begin backfill");
    assert_eq!(cmd.from_seq, 21);
    assert_eq!(cmd.before_seq, 101);
    assert_eq!(cmd.limit, 50);
    let wire: ClientFrame = serde_json::from_str(&cmd.wire_json).expect("valid wire frame");
    assert!(matches!(
        wire,
        ClientFrame::HistoryBackfill {
            from_seq: 21,
            before_seq: 101,
            limit: 50,
            max_bytes: Some(32_768),
            machine: Some(_),
            ..
        }
    ));

    // Concurrent backfill while in-flight returns Conflict.
    assert!(matches!(
        handle.begin_history_backfill(
            "env-1".into(),
            "thr-1".into(),
            "req-ffi-2".into(),
            None,
            50,
            None,
        ),
        Err(FfiActivityError::Conflict { .. })
    ));

    // Missing machine origin for a remote backfill request is safely ignored (`applied == false`).
    let wrong_origin = json!({
        "type": "history_backfill",
        "reqId": "req-ffi-1",
        "threadId": "thr-1",
        "lines": [],
        "hasMore": false
    })
    .to_string();
    let ignored = handle
        .apply_history_backfill_json("env-1".into(), wrong_origin)
        .expect("parse wrong origin");
    assert!(!ignored.applied);

    // Apply partial slice from matching remote machine -> advances gap from [21..=100] to [21..=60].
    let slice1 = json!({
        "type": "history_backfill",
        "reqId": "req-ffi-1",
        "threadId": "thr-1",
        "machine": { "nodeId": "node-studio", "name": "Mac Studio" },
        "lines": [
            { "v": 1, "seq": 61, "at": "2026-12-21T00:00:00Z", "type": "goal.updated", "goal": null }
        ],
        "hasMore": true,
        "nextBeforeSeq": 61
    })
    .to_string();
    let res1 = handle
        .apply_history_backfill_json("env-1".into(), slice1)
        .expect("apply slice1");
    assert!(res1.applied);
    assert_eq!(res1.replay_gap.as_ref().unwrap().to_seq, 60);
    assert_eq!(res1.replay_gap.as_ref().unwrap().omitted_count, 40);

    // Failure clears in-flight lock and preserves gap; close cleans up.
    let _ = handle
        .begin_history_backfill(
            "env-1".into(),
            "thr-1".into(),
            "req-ffi-2".into(),
            None,
            50,
            None,
        )
        .unwrap();
    assert!(
        handle
            .fail_history_backfill(
                "env-1".into(),
                "thr-1".into(),
                "req-ffi-2".into(),
                "offline".into(),
            )
            .unwrap()
    );
    let polled = handle
        .replay_gap_state("env-1".into(), "thr-1".into())
        .unwrap()
        .expect("state preserved");
    assert_eq!(polled.in_flight_req_id, None);
    assert_eq!(polled.last_error.as_deref(), Some("offline"));
    assert_eq!(polled.replay_gap.as_ref().unwrap().to_seq, 60);

    assert!(
        handle
            .close_thread_session("env-1".into(), "thr-1".into())
            .unwrap()
    );
    assert_eq!(
        handle
            .replay_gap_state("env-1".into(), "thr-1".into())
            .unwrap(),
        None
    );
}

#[test]
fn replay_gap_is_offered_only_when_resuming_from_a_cursor() {
    use crate::thread_session_ffi::should_offer_allow_replay_gap;
    assert!(should_offer_allow_replay_gap(true));
    assert!(!should_offer_allow_replay_gap(false));
}
