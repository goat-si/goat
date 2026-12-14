//! The brain lease: grant, renewal, takeover after a lapse, stale and expired fences, the margin,
//! worker refusal, the primary's hand-back, failover grace, entry format 3 and snapshots.

use super::*;

const TTL: u64 = 15_000;

/// An entry stamped `at_ms`; a brain command's requester clock agrees with it.
fn at(at_ms: u64, mut cmd: Command) -> ControlEntry {
    if let Command::PoolBrainAcquire { wall_ms, .. } | Command::PoolBrainCheck { wall_ms, .. } =
        &mut cmd
    {
        *wall_ms = at_ms;
    }
    ControlEntry::new(at_ms, &cmd)
}

fn acquire(machine: &str, node: u64) -> Command {
    Command::PoolBrainAcquire {
        machine: machine.into(),
        node,
        ttl_ms: TTL,
        wall_ms: 0,
        waited_ms: 0,
    }
}

/// An acquire from a machine that has waited one ttl on its monotonic clock since its pending
/// takeover was recorded.
fn acquire_waited(machine: &str, node: u64) -> Command {
    Command::PoolBrainAcquire {
        machine: machine.into(),
        node,
        ttl_ms: TTL,
        wall_ms: 0,
        waited_ms: TTL,
    }
}

fn check(machine: &str, fence: u64, margin_ms: u64) -> Command {
    Command::PoolBrainCheck {
        machine: machine.into(),
        fence,
        margin_ms,
        wall_ms: 0,
    }
}

/// An entry stamped `at_ms` by the leader whose requester's clock read `wall_ms`.
fn skewed(at_ms: u64, wall_ms: u64, mut cmd: Command) -> ControlEntry {
    if let Command::PoolBrainAcquire { wall_ms: w, .. }
    | Command::PoolBrainCheck { wall_ms: w, .. } = &mut cmd
    {
        *w = wall_ms;
    }
    ControlEntry::new(at_ms, &cmd)
}

fn granted(r: Response) -> PoolBrainLease {
    match r {
        Response::PoolBrain {
            lease,
            granted: true,
        } => lease,
        other => panic!("not granted: {other:?}"),
    }
}

fn held_by(r: Response) -> String {
    match r {
        Response::PoolBrain {
            lease,
            granted: false,
        } => lease.holder_machine,
        other => panic!("not held by another: {other:?}"),
    }
}

fn live(r: Response) -> bool {
    match r {
        Response::PoolBrainFence { live, .. } => live,
        other => panic!("not a fence answer: {other:?}"),
    }
}

fn worker(machine: &str) -> ControlEntry {
    at(
        1,
        Command::DesiredSet {
            key: pool_worker_key(machine),
            spec_json: "1".into(),
            expected: None,
        },
    )
}

#[test]
fn a_lapsed_holder_loses_the_brain_to_an_online_machine_under_a_higher_seq_and_fence() {
    let mut s = ControlState::default();
    let a = granted(s.apply(5, &at(1_000, acquire("m-a", 1))));
    assert_eq!((a.lease_seq, a.fence, a.expires_at_ms), (1, 5, 16_000));
    // Another machine asking while the lease is live gets the holder.
    assert_eq!(held_by(s.apply(6, &at(2_000, acquire("m-b", 2)))), "m-a");
    // The holder renews: same seq and fence, later expiry.
    let a2 = granted(s.apply(7, &at(10_000, acquire("m-a", 1))));
    assert_eq!((a2.lease_seq, a2.fence, a2.expires_at_ms), (1, 5, 25_000));
    assert_eq!(held_by(s.apply(8, &at(24_999, acquire("m-b", 2)))), "m-a");
    // m-a sleeps: once its lease ran out, m-b asks; its takeover waits one ttl of its clock, then
    // m-b takes the brain with the next seq and a new fence.
    assert_eq!(held_by(s.apply(9, &at(25_000, acquire("m-b", 2)))), "m-a");
    let pending = s
        .pool
        .brain_lease
        .as_ref()
        .unwrap()
        .pending_takeover
        .clone();
    assert_eq!(
        pending,
        Some(PendingTakeover {
            machine: "m-b".into(),
            since_wall_ms: 25_000
        })
    );
    assert_eq!(
        held_by(s.apply(10, &at(25_000 + TTL - 1, acquire("m-b", 2)))),
        "m-a"
    );
    let b = granted(s.apply(11, &at(25_000 + TTL, acquire_waited("m-b", 2))));
    assert_eq!(
        (b.holder_machine.as_str(), b.lease_seq, b.fence),
        ("m-b", 2, 11)
    );
    assert!(b.fence > a.fence);
    assert_eq!(b.pending_takeover, None);
    // m-a wakes: it cannot take the brain back while m-b holds it.
    assert_eq!(
        held_by(s.apply(12, &at(26_000 + TTL, acquire("m-a", 1)))),
        "m-b"
    );
    assert_eq!(s.pool.brain_lease.as_ref().unwrap().holder_node, 2);
}

#[test]
fn a_stale_or_expired_fence_never_answers_again() {
    let mut s = ControlState::default();
    let a = granted(s.apply(5, &at(1_000, acquire("m-a", 1))));
    assert!(live(s.apply(6, &at(2_000, check("m-a", a.fence, 0)))));
    // Wrong machine or wrong fence: refused.
    assert!(!live(s.apply(7, &at(2_000, check("m-b", a.fence, 0)))));
    assert!(!live(s.apply(8, &at(2_000, check("m-a", a.fence + 1, 0)))));
    // Expired with nobody else holding it: refused, and a check fixes the clock past it.
    assert!(!live(s.apply(9, &at(16_000, check("m-a", a.fence, 0)))));
    // A failover's leader with an older clock cannot revive it.
    assert!(!live(s.apply(10, &at(3_000, check("m-a", a.fence, 0)))));
    // The same machine coming back gets a new lease: the old fence stays dead.
    let again = granted(s.apply(11, &at(17_000, acquire("m-a", 1))));
    assert_eq!((again.lease_seq, again.fence), (2, 11));
    assert!(!live(s.apply(12, &at(17_001, check("m-a", a.fence, 0)))));
    assert!(live(s.apply(13, &at(17_001, check("m-a", again.fence, 0)))));
    // Taken over: the old holder's live-looking fence is stale.
    held_by(s.apply(14, &at(40_000, acquire("m-b", 2))));
    let b = granted(s.apply(15, &at(40_000 + TTL, acquire_waited("m-b", 2))));
    assert!(!live(
        s.apply(16, &at(40_001 + TTL, check("m-a", again.fence, 0)))
    ));
    assert!(live(
        s.apply(17, &at(40_001 + TTL, check("m-b", b.fence, 0)))
    ));
}

#[test]
fn a_check_needs_the_margin_left_on_the_lease() {
    let mut s = ControlState::default();
    let a = granted(s.apply(5, &at(1_000, acquire("m-a", 1))));
    // 16_000 - 12_000 = 4_000 left.
    assert!(live(s.apply(6, &at(12_000, check("m-a", a.fence, 3_999)))));
    assert!(!live(s.apply(7, &at(12_000, check("m-a", a.fence, 4_000)))));
}

#[test]
fn a_worker_never_holds_the_brain_or_becomes_the_primary() {
    let mut s = ControlState::default();
    s.apply(1, &worker("cc-1"));
    let before = s.pool.clone();
    assert_eq!(
        s.apply(2, &at(1_000, acquire("cc-1", 3))),
        Response::PoolRefused {
            reason: PoolRefusal::Worker
        }
    );
    assert_eq!(
        s.apply(
            3,
            &at(
                1_000,
                Command::PoolPrimarySet {
                    machine: Some("cc-1".into())
                }
            )
        ),
        Response::PoolRefused {
            reason: PoolRefusal::Worker
        }
    );
    assert_eq!(s.pool, before);
    // A desktop still gets it.
    granted(s.apply(4, &at(1_000, acquire("m-a", 1))));
    // Empty machine and out-of-range ttl are refused.
    let bad = |m: &str, ttl_ms| Command::PoolBrainAcquire {
        machine: m.into(),
        node: 1,
        ttl_ms,
        wall_ms: 1_000,
        waited_ms: 0,
    };
    for cmd in [
        bad(" ", TTL),
        bad("m-b", 0),
        bad("m-b", MAX_BRAIN_TTL_MS + 1),
    ] {
        assert_eq!(
            s.apply(5, &at(1_000, cmd)),
            Response::PoolRefused {
                reason: PoolRefusal::BadField
            }
        );
    }
}

#[test]
fn the_primary_coming_back_gets_the_brain_once_the_stand_in_lease_runs_out() {
    let mut s = ControlState::default();
    assert_eq!(
        s.apply(
            1,
            &at(
                500,
                Command::PoolPrimarySet {
                    machine: Some("m-home".into())
                }
            )
        ),
        Response::PoolPrimary {
            machine: Some("m-home".into())
        }
    );
    // The primary slept: a stand-in holds the brain.
    let b = granted(s.apply(2, &at(1_000, acquire("m-b", 2))));
    // The primary wakes and asks: it waits, and the lease records the hand-back.
    assert_eq!(held_by(s.apply(3, &at(5_000, acquire("m-home", 1)))), "m-b");
    let lease = s.pool.brain_lease.clone().unwrap();
    assert_eq!(lease.hand_back_to.as_deref(), Some("m-home"));
    // The stand-in's renewal no longer extends its lease; its fence still answers until then.
    let renewed = granted(s.apply(4, &at(6_000, acquire("m-b", 2))));
    assert_eq!(renewed.expires_at_ms, b.expires_at_ms);
    assert!(live(s.apply(5, &at(6_000, check("m-b", b.fence, 0)))));
    // Once it ran out the primary takes it, one ttl after its first ask then.
    held_by(s.apply(6, &at(16_000, acquire("m-home", 1))));
    let home = granted(s.apply(7, &at(16_000 + TTL, acquire_waited("m-home", 1))));
    assert_eq!((home.lease_seq, home.hand_back_to), (2, None));
    // Auto: no hand-back is asked any more.
    s.apply(8, &at(31_001, Command::PoolPrimarySet { machine: None }));
    assert_eq!(s.pool.primary_machine, None);
    held_by(s.apply(9, &at(50_000, acquire("m-b", 2))));
    let b2 = granted(s.apply(10, &at(50_000 + TTL, acquire_waited("m-b", 2))));
    assert_eq!(
        held_by(s.apply(11, &at(66_000, acquire("m-home", 1)))),
        "m-b"
    );
    assert_eq!(s.pool.brain_lease.as_ref().unwrap().hand_back_to, None);
    assert_eq!(b2.lease_seq, 3);
}

#[test]
fn a_failover_gives_the_brain_lease_grace_from_the_new_leaders_first_entry() {
    let mut s = ControlState::default();
    let a = granted(s.apply(2, &at(1_000, acquire("m-a", 1))));
    // A new leader at 14_000 after at most 3_000 without one: the lease (to 16_000) was live.
    s.apply_blank();
    s.apply(
        3,
        &at(
            14_000,
            Command::TermStart {
                leaderless_ms: 3_000,
            },
        ),
    );
    let lease = s.pool.brain_lease.clone().unwrap();
    assert_eq!((lease.fence, lease.expires_at_ms), (a.fence, 29_000));
    // A new leader whose clock is far ahead still gives the lease live at the last stamp a full
    // ttl: its clock cannot end the lease early.
    let mut s = ControlState::default();
    granted(s.apply(2, &at(1_000, acquire("m-a", 1))));
    s.apply_blank();
    s.apply(
        3,
        &at(
            90_000,
            Command::TermStart {
                leaderless_ms: 3_000,
            },
        ),
    );
    assert_eq!(s.pool.brain_lease.unwrap().expires_at_ms, 90_000 + TTL);
    // One the record already found expired (an entry after its end) gets none.
    let mut s = ControlState::default();
    let a = granted(s.apply(2, &at(1_000, acquire("m-a", 1))));
    assert!(!live(s.apply(3, &at(20_000, check("m-a", a.fence, 0)))));
    s.apply_blank();
    s.apply(
        4,
        &at(
            30_000,
            Command::TermStart {
                leaderless_ms: 3_000,
            },
        ),
    );
    assert_eq!(s.pool.brain_lease.unwrap().expires_at_ms, 16_000);
}

#[test]
fn a_clock_off_by_more_than_the_bound_gets_no_brain_and_no_live_answer() {
    let mut s = ControlState::default();
    let a = granted(s.apply(2, &at(10_000, acquire("m-a", 1))));
    // A leader whose clock jumped 20 s ahead: an honest requester is refused, nothing granted.
    assert_eq!(
        s.apply(3, &skewed(40_000, 20_000, acquire("m-b", 2))),
        Response::PoolRefused {
            reason: PoolRefusal::ClockSkew
        }
    );
    assert_eq!(s.pool.brain_lease.as_ref().unwrap().fence, a.fence);
    // A requester whose own clock is off neither takes the brain nor gets a live answer.
    let mut s = ControlState::default();
    let a = granted(s.apply(2, &at(10_000, acquire("m-a", 1))));
    assert!(!live(s.apply(
        3,
        &skewed(
            11_000,
            11_000 + MAX_BRAIN_SKEW_MS + 1,
            check("m-a", a.fence, 0)
        )
    )));
    assert!(live(s.apply(
        4,
        &skewed(11_000, 11_000 + MAX_BRAIN_SKEW_MS, check("m-a", a.fence, 0))
    )));
    match s.apply(5, &at(11_500, check("m-a", a.fence, 0))) {
        Response::PoolBrainFence { checked_at_ms, .. } => assert_eq!(checked_at_ms, 11_500),
        other => panic!("{other:?}"),
    }
}

#[test]
fn a_lapsed_hand_back_is_reserved_for_the_primary_for_one_ttl() {
    let mut s = ControlState::default();
    s.apply(
        1,
        &at(
            500,
            Command::PoolPrimarySet {
                machine: Some("m-home".into()),
            },
        ),
    );
    let b = granted(s.apply(2, &at(1_000, acquire("m-b", 2))));
    held_by(s.apply(3, &at(2_000, acquire("m-home", 1))));
    // Lapsed: the primary asks; a third desktop cannot take it while the reservation runs.
    held_by(s.apply(4, &at(b.expires_at_ms, acquire("m-home", 1))));
    assert_eq!(
        held_by(s.apply(5, &at(b.expires_at_ms + TTL - 1, acquire("m-c", 3)))),
        "m-b"
    );
    // The primary takes it after its wait; had it not come back, anyone could after two ttls.
    granted(s.apply(6, &at(b.expires_at_ms + TTL, acquire_waited("m-home", 1))));
    let mut s2 = ControlState::default();
    s2.apply(
        1,
        &at(
            500,
            Command::PoolPrimarySet {
                machine: Some("m-home".into()),
            },
        ),
    );
    let b = granted(s2.apply(2, &at(1_000, acquire("m-b", 2))));
    held_by(s2.apply(3, &at(2_000, acquire("m-home", 1))));
    assert_eq!(
        held_by(s2.apply(4, &at(b.expires_at_ms + 2 * TTL - 1, acquire("m-c", 3)))),
        "m-b"
    );
    held_by(s2.apply(5, &at(b.expires_at_ms + 2 * TTL, acquire("m-c", 3))));
    granted(s2.apply(6, &at(b.expires_at_ms + 3 * TTL, acquire_waited("m-c", 3))));
}

/// R2: the leader's own clock jumps ahead while it is itself the requester (no leader change, so
/// no grace): its first ask only starts its wait, and the grant comes a full ttl of its clock
/// later, after the old holder's last confirmation (given before the jump) has run out.
#[test]
fn a_leader_whose_own_clock_jumps_waits_a_ttl_before_taking_over() {
    let mut s = ControlState::default();
    let a = granted(s.apply(2, &at(1_000, acquire("m-a", 1))));
    // m-a's last confirmation: live at 5_000 with 11_000 left.
    assert!(live(s.apply(3, &at(5_000, check("m-a", a.fence, 0)))));
    // The leader, m-b, jumps to 60_000 and asks at once: requester clock and stamp agree.
    assert_eq!(held_by(s.apply(4, &at(60_000, acquire("m-b", 2)))), "m-a");
    // m-a's lease reads expired on the jumped clock: refused from now on.
    assert!(!live(s.apply(5, &at(60_001, check("m-a", a.fence, 0)))));
    assert_eq!(
        held_by(s.apply(6, &at(60_000 + TTL - 1, acquire("m-b", 2)))),
        "m-a"
    );
    // A second jump of its wall clock changes nothing: it has not waited on its monotonic clock.
    assert_eq!(
        held_by(s.apply(7, &at(75_000 + TTL, acquire("m-b", 2)))),
        "m-a"
    );
    let b = granted(s.apply(8, &at(75_000 + TTL, acquire_waited("m-b", 2))));
    assert_eq!(b.lease_seq, 2);
    // A takeover that never came back for its grant gives way to another machine after two ttls.
    let mut s = ControlState::default();
    granted(s.apply(2, &at(1_000, acquire("m-a", 1))));
    held_by(s.apply(3, &at(20_000, acquire("m-b", 2))));
    assert_eq!(
        held_by(s.apply(4, &at(20_000 + 2 * TTL - 1, acquire("m-c", 3)))),
        "m-a"
    );
    held_by(s.apply(5, &at(20_000 + 2 * TTL, acquire("m-c", 3))));
    let c = granted(s.apply(6, &at(20_000 + 3 * TTL, acquire_waited("m-c", 3))));
    assert_eq!(c.holder_machine, "m-c");
    // The lapsed holder itself takes its lease back at once.
    let mut s = ControlState::default();
    granted(s.apply(2, &at(1_000, acquire("m-a", 1))));
    held_by(s.apply(3, &at(20_000, acquire("m-b", 2))));
    let again = granted(s.apply(4, &at(20_001, acquire("m-a", 1))));
    assert_eq!((again.lease_seq, again.pending_takeover), (2, None));
}

#[test]
fn brain_commands_are_format_3_and_a_format_2_entry_of_one_changes_nothing() {
    for cmd in [
        acquire("m", 1),
        check("m", 1, 0),
        Command::PoolPrimarySet { machine: None },
    ] {
        assert_eq!(cmd.entry_version(), POOL_BRAIN_ENTRY_VERSION);
        let mut old = ControlEntry::new(1, &cmd);
        assert_eq!(old.v, 3);
        // A W2-Pool-1 build (format 2) would not apply it: neither does this one in a v2 entry.
        old.v = 2;
        let mut s = ControlState::default();
        assert_eq!(s.apply(1, &old), Response::Unsupported);
        assert_eq!(s.pool, PoolBots::default());
    }
    assert_eq!(POOL_BRAIN_ENTRY_VERSION, 3);
    assert_eq!(ENTRY_VERSION, HUB_ENTRY_VERSION);
    let wire = serde_json::to_value(ControlEntry::new(1, &acquire("m", 1))).unwrap();
    assert_eq!(wire["cmd"]["type"], "poolBrainAcquire");
}

#[test]
fn the_pool_state_names_the_format_its_voters_need() {
    let mut s = ControlState::default();
    assert_eq!(s.pool_entry_version(), 1);
    s.apply(
        1,
        &ControlEntry::new(
            1,
            &Command::PoolMainClaim {
                bot_id: "goat".into(),
                machine: "m".into(),
                node: 1,
            },
        ),
    );
    assert_eq!(s.pool_entry_version(), POOL_ENTRY_VERSION);
    granted(s.apply(2, &at(1_000, acquire("m", 1))));
    assert_eq!(s.pool_entry_version(), POOL_BRAIN_ENTRY_VERSION);
}

#[test]
fn the_brain_survives_a_snapshot_and_a_pool_without_one_encodes_as_before() {
    let mut s = ControlState::default();
    s.apply(
        1,
        &at(
            500,
            Command::PoolPrimarySet {
                machine: Some("m-home".into()),
            },
        ),
    );
    granted(s.apply(2, &at(1_000, acquire("m-b", 2))));
    held_by(s.apply(3, &at(2_000, acquire("m-home", 1))));
    let back = decode_snapshot(&encode_snapshot(&s)).unwrap();
    assert_eq!(back, s);
    assert_eq!(back.estimated_bytes(), s.estimated_bytes());
    let wire = serde_json::to_value(&back).unwrap();
    assert_eq!(wire["pool"]["brainLease"]["leaseSeq"], 1);
    assert_eq!(wire["pool"]["primaryMachine"], "m-home");
    // A Pool with only a main has no brain keys (a W2-Pool-1 snapshot reads the same).
    let mut main_only = ControlState::default();
    main_only.apply(
        1,
        &ControlEntry::new(
            1,
            &Command::PoolMainClaim {
                bot_id: "goat".into(),
                machine: "m".into(),
                node: 1,
            },
        ),
    );
    let wire = serde_json::to_value(&main_only).unwrap();
    assert!(wire["pool"].get("brainLease").is_none());
    assert!(wire["pool"].get("primaryMachine").is_none());
}

#[test]
fn auto_hands_the_brain_back_to_the_machine_of_the_pool_main_bot() {
    let mut s = ControlState::default();
    s.apply(
        1,
        &ControlEntry::new(
            500,
            &Command::PoolMainClaim {
                bot_id: "goat".into(),
                machine: "m-home".into(),
                node: 1,
            },
        ),
    );
    assert_eq!(s.pool_primary(), Some("m-home"));
    // The main bot's machine slept; a stand-in holds the brain.
    granted(s.apply(2, &at(1_000, acquire("m-b", 2))));
    // It wakes: the stand-in hands the brain back when its lease runs out.
    held_by(s.apply(3, &at(2_000, acquire("m-home", 1))));
    assert_eq!(
        s.pool.brain_lease.as_ref().unwrap().hand_back_to.as_deref(),
        Some("m-home")
    );
    // A fixed primary elsewhere voids that hand-back.
    s.apply(
        4,
        &at(
            2_500,
            Command::PoolPrimarySet {
                machine: Some("m-c".into()),
            },
        ),
    );
    assert_eq!(s.pool.brain_lease.as_ref().unwrap().hand_back_to, None);
    let renewed = granted(s.apply(5, &at(3_000, acquire("m-b", 2))));
    assert_eq!(renewed.expires_at_ms, 3_000 + TTL);
}
