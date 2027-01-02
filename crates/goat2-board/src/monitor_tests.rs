use super::*;
use goat2_contracts::{BoardEpoch, BoardProvenance};

fn board_id() -> BoardId {
    BoardId::for_owner(&ThreadId::new("thr_owner"))
}

fn member(
    id: &str,
    thread: &str,
    is_owner: bool,
    last_read_seq: u64,
    last_post_seq: Option<u64>,
) -> StallMemberInfo {
    StallMemberInfo {
        member_id: BoardMemberId::new(id),
        thread_key: ThreadId::new(thread),
        alias: Some(id.trim_start_matches("bmb_").to_owned()),
        is_owner,
        active: true,
        working: false,
        queued: false,
        done: false,
        muted: false,
        held: false,
        remote: false,
        joined_at_seq: 1,
        last_read_seq,
        last_post_seq,
        has_parked_waiter: false,
    }
}

fn ev(
    seq: u64,
    author: &str,
    kind: BoardEventKind,
    to: &[&str],
    urgent: bool,
    outcome_id: Option<&str>,
) -> BoardEvent {
    let id = BoardEventId::new(format!("bev_{seq}"));
    BoardEvent {
        board_id: board_id(),
        epoch: BoardEpoch::new("ep_1"),
        seq,
        event_id: id.clone(),
        author: BoardPrincipal::Member {
            member_id: BoardMemberId::new(author),
        },
        kind,
        text: "secret-untrusted-body-must-not-leak".into(),
        to: to.iter().map(|s| BoardMemberId::new(*s)).collect(),
        broadcast: false,
        reply_to: None,
        root_event_id: id,
        hop: 0,
        membership_generation: 1,
        urgent,
        attachment_ids: Vec::new(),
        provenance: BoardProvenance::Trusted,
        created_at: "2026-12-20T00:00:00Z".into(),
        client_request_id: Some(format!("req-{seq}")),
        system: None,
        channel: None,
        outcome_id: outcome_id.map(str::to_owned),
    }
}

fn done_snapshot(w1: StallMemberInfo) -> StallSnapshot {
    StallSnapshot {
        board_id: board_id(),
        high_water: 2,
        tombstoned: false,
        owner_member_id: Some(BoardMemberId::new("bmb_owner")),
        members: vec![member("bmb_owner", "thr_owner", true, 1, Some(1)), w1],
        recent_events: vec![ev(2, "bmb_w1", BoardEventKind::Done, &[], false, None)],
        plan_outcome_ids: Vec::new(),
        resolved_by_event: HashMap::new(),
    }
}

fn unanswered_instruction() -> StallSnapshot {
    StallSnapshot {
        board_id: board_id(),
        high_water: 5,
        tombstoned: false,
        owner_member_id: Some(BoardMemberId::new("bmb_owner")),
        members: vec![
            member("bmb_owner", "thr_owner", true, 5, Some(5)),
            // Worker read #5 but went idle without posting a reply!
            member("bmb_w1", "thr_w1", false, 5, Some(2)),
        ],
        recent_events: vec![ev(
            5,
            "bmb_owner",
            BoardEventKind::Instruction,
            &["bmb_w1"],
            false,
            None,
        )],
        plan_outcome_ids: Vec::new(),
        resolved_by_event: HashMap::new(),
    }
}

#[test]
fn active_working_member_is_never_stalled() {
    let mut w1 = member("bmb_w1", "thr_w1", false, 1, Some(1));
    w1.working = true;
    let snap = done_snapshot(w1);
    assert!(!diagnose_stall(&snap).stalled);
}

#[test]
fn class_a_unaddressed_result_after_owner_read_seq() {
    let mut w1 = member("bmb_w1", "thr_w1", false, 2, Some(2));
    w1.done = true;
    let snap = done_snapshot(w1);
    let d = diagnose_stall(&snap);
    assert!(d.stalled);
    assert_eq!(d.class, Some(BoardStallClass::UnaddressedResult));
    assert_eq!(d.target_member_id, Some(BoardMemberId::new("bmb_owner")));
    assert_eq!(d.event_seq, Some(2));
    let reason = d.reason.unwrap();
    assert!(reason.contains("#2"));
    assert!(!reason.contains("secret-untrusted-body"));
}

#[test]
fn class_b_owner_idle_with_unread_actionable_post() {
    let snap = StallSnapshot {
        board_id: board_id(),
        high_water: 3,
        tombstoned: false,
        owner_member_id: Some(BoardMemberId::new("bmb_owner")),
        members: vec![
            member("bmb_owner", "thr_owner", true, 1, Some(1)),
            member("bmb_w1", "thr_w1", false, 3, Some(3)),
        ],
        recent_events: vec![ev(3, "bmb_w1", BoardEventKind::Blocked, &[], false, None)],
        plan_outcome_ids: Vec::new(),
        resolved_by_event: HashMap::new(),
    };
    let d = diagnose_stall(&snap);
    assert!(d.stalled);
    assert_eq!(d.class, Some(BoardStallClass::OwnerUnreadActionable));
    assert_eq!(d.target_member_id, Some(BoardMemberId::new("bmb_owner")));
    assert_eq!(d.event_seq, Some(3));
}

#[test]
fn class_c_unanswered_addressed_instruction_wakes_idle_target_member() {
    let snap = unanswered_instruction();
    let d = diagnose_stall(&snap);
    assert!(d.stalled);
    assert_eq!(d.class, Some(BoardStallClass::UnansweredAddressed));
    assert_eq!(d.target_member_id, Some(BoardMemberId::new("bmb_w1")));
    assert_eq!(d.event_seq, Some(5));
}

#[test]
fn class_d_mutual_wait_and_pending_outcomes_deadlock() {
    let mut owner = member("bmb_owner", "thr_owner", true, 4, Some(4));
    owner.has_parked_waiter = true;
    let mut w1 = member("bmb_w1", "thr_w1", false, 4, Some(4));
    w1.has_parked_waiter = true;
    let snap = StallSnapshot {
        board_id: board_id(),
        high_water: 4,
        tombstoned: false,
        owner_member_id: Some(BoardMemberId::new("bmb_owner")),
        members: vec![owner, w1],
        recent_events: vec![ev(4, "bmb_w1", BoardEventKind::Progress, &[], false, None)],
        plan_outcome_ids: vec!["out-1".into()],
        resolved_by_event: HashMap::new(),
    };
    let d = diagnose_stall(&snap);
    assert!(d.stalled);
    assert_eq!(d.class, Some(BoardStallClass::MutualWaitDeadlock));
    assert_eq!(d.target_member_id, Some(BoardMemberId::new("bmb_owner")));
    assert_eq!(d.event_seq, Some(4));
}

#[test]
fn class_e_caps_at_three_alerts_becomes_dormant_and_resumes_on_new_post() {
    let mut tracker = BoardStallTracker::new(StallMonitorConfig {
        grace_ms: 100,
        alert_interval_ms: 200,
        max_alerts_per_signature: 3,
        dormant_after_ms: 10_000,
    });
    let mut w1 = member("bmb_w1", "thr_w1", false, 2, Some(2));
    w1.done = true;
    let mut snap = done_snapshot(w1);

    // Initial detection inside grace window -> Pending.
    assert!(matches!(
        tracker.evaluate(&snap, 1_000),
        StallDecision::Pending { alerts_sent: 0, .. }
    ));
    // Alert 1 after grace_ms (100ms).
    let a1 = tracker.evaluate(&snap, 1_100);
    let StallDecision::EmitWake {
        wake: w1_wake,
        alerts_sent: 1,
        ..
    } = a1
    else {
        panic!("expected alert 1, got {a1:?}");
    };
    assert!(w1_wake.text.contains("#2"));
    assert!(crate::wake::wake_joins(&w1_wake.text, &w1_wake.text));
    assert!(!w1_wake.text.contains("secret-untrusted-body"));

    // Before alert_interval_ms -> Pending.
    assert!(matches!(
        tracker.evaluate(&snap, 1_200),
        StallDecision::Pending { alerts_sent: 1, .. }
    ));
    // Alert 2 after 200ms.
    assert!(matches!(
        tracker.evaluate(&snap, 1_300),
        StallDecision::EmitWake { alerts_sent: 2, .. }
    ));
    // Alert 3 after 200ms.
    assert!(matches!(
        tracker.evaluate(&snap, 1_500),
        StallDecision::EmitWake { alerts_sent: 3, .. }
    ));
    // 4th attempt -> Capped + Dormant!
    assert!(matches!(
        tracker.evaluate(&snap, 1_800),
        StallDecision::Capped { alerts_sent: 3, .. }
    ));
    assert!(tracker.active_boards().is_empty());
    assert!(matches!(
        tracker.evaluate(&snap, 2_500),
        StallDecision::Dormant { alerts_sent: 3, .. }
    ));

    // New post arrives -> auto-resume and reset!
    tracker.on_board_post(&snap.board_id, 3, 3_000);
    assert_eq!(tracker.active_boards(), vec![snap.board_id.clone()]);
    snap.high_water = 3;
    snap.recent_events
        .push(ev(3, "bmb_w1", BoardEventKind::Blocked, &[], false, None));
    assert!(matches!(
        tracker.evaluate(&snap, 3_050),
        StallDecision::Pending { alerts_sent: 0, .. }
    ));
    assert!(matches!(
        tracker.evaluate(&snap, 3_200),
        StallDecision::EmitWake { alerts_sent: 1, .. }
    ));
}

#[test]
fn auto_dormant_after_inactivity_and_resumes_on_post() {
    let mut tracker = BoardStallTracker::new(StallMonitorConfig {
        grace_ms: 100,
        alert_interval_ms: 200,
        max_alerts_per_signature: 3,
        dormant_after_ms: 5_000,
    });
    let snap = StallSnapshot {
        board_id: board_id(),
        high_water: 1,
        tombstoned: false,
        owner_member_id: Some(BoardMemberId::new("bmb_owner")),
        members: vec![member("bmb_owner", "thr_owner", true, 1, Some(1))],
        recent_events: Vec::new(),
        plan_outcome_ids: Vec::new(),
        resolved_by_event: HashMap::new(),
    };
    tracker.on_board_post(&snap.board_id, 1, 1_000);
    assert!(matches!(
        tracker.evaluate(&snap, 2_000),
        StallDecision::Healthy(_)
    ));
    // Past dormant_after_ms -> Dormant!
    assert!(matches!(
        tracker.evaluate(&snap, 6_500),
        StallDecision::Dormant { .. }
    ));
    assert!(tracker.active_boards().is_empty());
    // New post -> active again!
    tracker.on_board_post(&snap.board_id, 2, 7_000);
    assert_eq!(tracker.active_boards(), vec![snap.board_id.clone()]);
}

#[test]
fn working_turn_between_alerts_preserves_cap_and_distinct_request_ids() {
    let mut tracker = BoardStallTracker::new(StallMonitorConfig {
        grace_ms: 100,
        alert_interval_ms: 200,
        max_alerts_per_signature: 3,
        dormant_after_ms: 500,
    });
    let mut snap = unanswered_instruction();

    // Alert 1 fires after grace.
    assert!(matches!(
        tracker.evaluate(&snap, 1_000),
        StallDecision::Pending { alerts_sent: 0, .. }
    ));
    let StallDecision::EmitWake {
        wake: w1,
        alerts_sent: 1,
        ..
    } = tracker.evaluate(&snap, 1_100)
    else {
        panic!("expected alert 1");
    };

    // Past the interval the woken worker's turn has still not started: alert 2 is not spent on it.
    snap.members[1].queued = true;
    assert!(matches!(
        tracker.evaluate(&snap, 1_350),
        StallDecision::Pending { alerts_sent: 1, .. }
    ));
    snap.members[1].queued = false;

    // Worker runs a turn longer than dormant_after_ms (600ms > 500ms) while watchdog ticks.
    snap.members[1].working = true;
    for now in [1_400, 1_700] {
        let decision = tracker.evaluate(&snap, now);
        assert!(matches!(decision, StallDecision::Healthy(_)));
    }

    // Worker goes idle again without posting -> alert 2 fires with a DISTINCT request_id!
    snap.members[1].working = false;
    let StallDecision::EmitWake {
        wake: w2,
        alerts_sent: 2,
        ..
    } = tracker.evaluate(&snap, 1_800)
    else {
        panic!("expected alert 2 without resetting cap");
    };
    assert_ne!(w1.request_id, w2.request_id);

    // Worker runs and goes idle again -> alert 3 fires, then Capped.
    snap.members[1].working = true;
    assert!(matches!(
        tracker.evaluate(&snap, 1_900),
        StallDecision::Healthy(_)
    ));
    snap.members[1].working = false;
    let StallDecision::EmitWake {
        wake: w3,
        alerts_sent: 3,
        ..
    } = tracker.evaluate(&snap, 2_050)
    else {
        panic!("expected alert 3");
    };
    assert_ne!(w2.request_id, w3.request_id);

    // Capped only after the turn that alert 3 queued.
    snap.members[1].queued = true;
    assert!(matches!(
        tracker.evaluate(&snap, 2_300),
        StallDecision::Pending { alerts_sent: 3, .. }
    ));
    snap.members[1].queued = false;
    assert!(matches!(
        tracker.evaluate(&snap, 2_300),
        StallDecision::Capped { alerts_sent: 3, .. }
    ));
}

#[test]
fn held_worker_suppresses_mutual_wait_deadlock_false_positive() {
    let mut owner = member("bmb_owner", "thr_owner", true, 4, Some(4));
    owner.has_parked_waiter = true;
    let mut w1 = member("bmb_w1", "thr_w1", false, 4, Some(4));
    w1.held = true;
    let snap = StallSnapshot {
        board_id: board_id(),
        high_water: 4,
        tombstoned: false,
        owner_member_id: Some(BoardMemberId::new("bmb_owner")),
        members: vec![owner, w1],
        recent_events: vec![ev(4, "bmb_w1", BoardEventKind::Progress, &[], false, None)],
        plan_outcome_ids: vec!["out-1".into()],
        resolved_by_event: HashMap::new(),
    };
    assert!(
        !diagnose_stall(&snap).stalled,
        "held worker must not trigger mutual wait deadlock"
    );
}

#[test]
fn class_c_reply_to_answer_clears_stall_even_when_last_post_seq_is_missing() {
    let ask = ev(6, "bmb_w1", BoardEventKind::Ask, &["bmb_owner"], true, None);
    let mut answer = ev(7, "bmb_owner", BoardEventKind::Answer, &[], false, None);
    answer.reply_to = Some(ask.event_id.clone());
    let snap = StallSnapshot {
        board_id: board_id(),
        high_water: 7,
        tombstoned: false,
        owner_member_id: Some(BoardMemberId::new("bmb_owner")),
        members: vec![
            // Simulates pre-#6822 state where last_post_seq is None despite answering at #7.
            member("bmb_owner", "thr_owner", true, 7, None),
            member("bmb_w1", "thr_w1", false, 7, Some(6)),
        ],
        recent_events: vec![ask, answer],
        plan_outcome_ids: Vec::new(),
        resolved_by_event: HashMap::new(),
    };
    let d = diagnose_stall(&snap);
    assert!(
        !d.stalled,
        "answered ask with reply_to must not raise false UnansweredAddressed: {d:?}"
    );
}

#[test]
fn class_c_resolved_ack_clears_stall_for_target_only() {
    let ask = ev(
        5,
        "bmb_owner",
        BoardEventKind::Ask,
        &["bmb_w1", "bmb_w2"],
        false,
        None,
    );
    let mut resolved = HashMap::new();
    resolved.insert(
        ask.event_id.clone(),
        HashSet::from([BoardMemberId::new("bmb_w1")]),
    );
    let mut snap = StallSnapshot {
        board_id: board_id(),
        high_water: 5,
        tombstoned: false,
        owner_member_id: Some(BoardMemberId::new("bmb_owner")),
        members: vec![
            member("bmb_owner", "thr_owner", true, 5, Some(5)),
            member("bmb_w1", "thr_w1", false, 5, None),
            member("bmb_w2", "thr_w2", false, 5, None),
        ],
        recent_events: vec![ask.clone()],
        plan_outcome_ids: Vec::new(),
        resolved_by_event: resolved,
    };
    // w1 resolved it, so only w2 remains unanswered.
    let d1 = diagnose_stall(&snap);
    assert!(d1.stalled);
    assert_eq!(d1.class, Some(BoardStallClass::UnansweredAddressed));
    assert_eq!(d1.target_member_id, Some(BoardMemberId::new("bmb_w2")));

    // Once w2 also resolves it, the board is healthy.
    snap.resolved_by_event
        .get_mut(&ask.event_id)
        .unwrap()
        .insert(BoardMemberId::new("bmb_w2"));
    assert!(!diagnose_stall(&snap).stalled);
}

#[test]
fn tracker_persists_alerts_sent_and_dormant_cap_across_restarts() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().to_path_buf();
    let board = board_id();
    let board_dir = root.join("thr_owner/board");
    std::fs::create_dir_all(&board_dir).unwrap();

    let cfg = StallMonitorConfig {
        grace_ms: 100,
        alert_interval_ms: 200,
        max_alerts_per_signature: 3,
        dormant_after_ms: 10_000,
    };
    let mut snap = unanswered_instruction();

    // Process 1: emit alert 1, then simulate restart.
    {
        let mut tracker = BoardStallTracker::open(root.clone(), cfg);
        tracker.on_board_post(&board, 5, 1_000);
        assert!(matches!(
            tracker.evaluate(&snap, 1_050),
            StallDecision::Pending { alerts_sent: 0, .. }
        ));
        assert!(matches!(
            tracker.evaluate(&snap, 1_150),
            StallDecision::EmitWake { alerts_sent: 1, .. }
        ));
    }

    // Process 2 (after restart): board_wake::start calls on_board_post(&board, 5, now).
    // Must preserve alerts_sent=1, continue to 2 -> 3 -> Capped (dormant).
    {
        let mut tracker = BoardStallTracker::open(root.clone(), cfg);
        assert_eq!(tracker.state_for(&board), (1, false));
        tracker.on_board_post(&board, 5, 1_200);
        assert_eq!(tracker.active_boards(), vec![board.clone()]);
        assert!(matches!(
            tracker.evaluate(&snap, 1_250),
            StallDecision::Pending { alerts_sent: 1, .. }
        ));
        assert!(matches!(
            tracker.evaluate(&snap, 1_400),
            StallDecision::EmitWake { alerts_sent: 2, .. }
        ));
        assert!(matches!(
            tracker.evaluate(&snap, 1_650),
            StallDecision::EmitWake { alerts_sent: 3, .. }
        ));
        assert!(matches!(
            tracker.evaluate(&snap, 1_900),
            StallDecision::Capped { alerts_sent: 3, .. }
        ));
    }

    // Process 3 (restart after cap exhausted): must stay dormant and emit ZERO alerts.
    {
        let mut tracker = BoardStallTracker::open(root.clone(), cfg);
        assert_eq!(tracker.state_for(&board), (3, true));
        assert_eq!(tracker.state_for_high_water(&board, 5), (3, true));
        tracker.on_board_post(&board, 5, 2_500);
        assert!(
            tracker.active_boards().is_empty(),
            "capped board must remain dormant after restart"
        );
        assert!(matches!(
            tracker.evaluate(&snap, 3_000),
            StallDecision::Dormant { alerts_sent: 3, .. }
        ));

        // A genuinely new post (seq 6 > 5) resumes tracking and clears persisted cap.
        tracker.on_board_post(&board, 6, 3_500);
        assert_eq!(tracker.active_boards(), vec![board.clone()]);
        assert_eq!(tracker.state_for(&board), (0, false));
        snap.high_water = 6;
        snap.recent_events.push(ev(
            6,
            "bmb_owner",
            BoardEventKind::Instruction,
            &["bmb_w1"],
            false,
            None,
        ));
        assert!(matches!(
            tracker.evaluate(&snap, 3_550),
            StallDecision::Pending { alerts_sent: 0, .. }
        ));
    }

    // Process 4: after reset to seq 6, persisted state was cleared.
    let tracker = BoardStallTracker::open(root, cfg);
    assert_eq!(tracker.state_for(&board), (0, false));
}

#[test]
fn awake_stall_monitor_resets_timer_on_sleep_jump_while_keeping_true_last_activity() {
    let cfg = StallMonitorConfig {
        grace_ms: 30_000,
        alert_interval_ms: 120_000,
        max_alerts_per_signature: 3,
        dormant_after_ms: 300_000,
    };
    let mut tracker = BoardStallTracker::new(cfg);
    let board = BoardId::new("brd_thr_awake");
    let snap = StallSnapshot {
        board_id: board.clone(),
        high_water: 1,
        tombstoned: false,
        owner_member_id: Some(BoardMemberId::new("bmb_owner")),
        members: vec![
            member("bmb_owner", "thr_owner", true, 0, None),
            member("bmb_w1", "thr_w1", false, 1, Some(1)),
        ],
        recent_events: vec![ev(1, "bmb_w1", BoardEventKind::Done, &[], false, None)],
        plan_outcome_ids: Vec::new(),
        resolved_by_event: HashMap::new(),
    };
    // Initial stall detected at wall=1_000_000, awake=0.
    assert!(matches!(
        tracker.evaluate_awake(&snap, 1_000_000, 0),
        StallDecision::Pending { alerts_sent: 0, .. }
    ));
    assert_eq!(tracker.last_activity_ms_for(&board), Some(1_000_000));

    // 20s awake later: still pending under 30s grace.
    assert!(matches!(
        tracker.evaluate_awake(&snap, 1_020_000, 20_000),
        StallDecision::Pending { alerts_sent: 0, .. }
    ));

    // System sleeps for 10 minutes (>60s wakeup jump): wall jumps +600s, awake +1s.
    // Must reset stall grace timer (NOT go dormant or emit wake) and keep true last_activity_ms.
    assert!(matches!(
        tracker.evaluate_awake(&snap, 1_621_000, 21_000),
        StallDecision::Pending { alerts_sent: 0, .. }
    ));
    assert_eq!(tracker.last_activity_ms_for(&board), Some(1_000_000));

    // 25s awake after wakeup: still within fresh 30s grace.
    assert!(matches!(
        tracker.evaluate_awake(&snap, 1_646_000, 46_000),
        StallDecision::Pending { alerts_sent: 0, .. }
    ));
    // 31s awake after wakeup: grace elapsed in awake time -> emits wake!
    assert!(matches!(
        tracker.evaluate_awake(&snap, 1_652_000, 52_000),
        StallDecision::EmitWake { alerts_sent: 1, .. }
    ));
    assert_eq!(tracker.last_activity_ms_for(&board), Some(1_000_000));

    // A new post while no member is actively working must advance true last_activity_ms and reset
    // the awake anchor so dormancy/stall starts fresh from the new post.
    let mut snap2 = snap.clone();
    snap2.high_water = 2;
    assert!(matches!(
        tracker.evaluate_awake(&snap2, 1_700_000, 100_000),
        StallDecision::Pending { alerts_sent: 0, .. }
    ));
    assert_eq!(tracker.last_activity_ms_for(&board), Some(1_700_000));
}
