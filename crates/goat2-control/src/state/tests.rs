use super::*;

/// The n-th minute of 2026-12-01 as a canonical occurrence.
fn occ(n: u32) -> String {
    format!("2026-12-01T{:02}:{:02}:00.000Z", n / 60, n % 60)
}

fn entry(at_ms: u64, cmd: Command) -> ControlEntry {
    ControlEntry::new(at_ms, &cmd)
}

fn acquire(key: &str, holder: &str, ttl_ms: u64) -> Command {
    Command::LeaseAcquire {
        key: key.into(),
        holder: holder.into(),
        ttl_ms,
    }
}

fn resolve(owner: &str, target: &str) -> Command {
    Command::PlacementResolve {
        owner_key: owner.into(),
        target: target.into(),
        payload_json: "{}".into(),
    }
}

fn attempt_of(r: Response) -> Attempt {
    match r {
        Response::Placement(
            Resolved::Created { attempt }
            | Resolved::Resend { attempt }
            | Resolved::Started { attempt }
            | Resolved::PinnedElsewhere { attempt },
        ) => attempt,
        other => panic!("not a placement: {other:?}"),
    }
}

#[test]
fn lease_fence_grows_and_refuses_the_old_holder() {
    let mut s = ControlState::default();
    assert_eq!(
        s.apply(5, &entry(1_000, acquire("bot:main", "home", 15_000))),
        Response::LeaseGranted {
            fence: 5,
            expires_at_ms: 16_000
        }
    );
    // Another machine is refused while the lease lives; the holder renews under the same fence.
    assert!(matches!(
        s.apply(6, &entry(2_000, acquire("bot:main", "studio", 15_000))),
        Response::LeaseHeld { fence: 5, .. }
    ));
    assert_eq!(
        s.apply(7, &entry(3_000, acquire("bot:main", "home", 15_000))),
        Response::LeaseGranted {
            fence: 5,
            expires_at_ms: 18_000
        }
    );
    assert!(s.lease_fence_ok("bot:main", "home", 5, 0));
    // At a real time past the expiry the token is dead, whatever the record clock says.
    assert!(!s.lease_fence_ok("bot:main", "home", 5, 18_000));
    // Expired: the next holder gets a higher token, and the old token is dead everywhere.
    assert_eq!(
        s.apply(9, &entry(18_000, acquire("bot:main", "studio", 15_000))),
        Response::LeaseGranted {
            fence: 9,
            expires_at_ms: 33_000
        }
    );
    assert!(!s.lease_fence_ok("bot:main", "home", 5, 0));
    let renew = Command::LeaseRenew {
        key: "bot:main".into(),
        holder: "home".into(),
        fence: 5,
        ttl_ms: 15_000,
    };
    assert_eq!(
        s.apply(10, &entry(19_000, renew)),
        Response::StaleFence { current: Some(9) }
    );
    let release = Command::LeaseRelease {
        key: "bot:main".into(),
        holder: "home".into(),
        fence: 5,
    };
    assert_eq!(
        s.apply(11, &entry(19_000, release)),
        Response::StaleFence { current: Some(9) }
    );
    let release = Command::LeaseRelease {
        key: "bot:main".into(),
        holder: "studio".into(),
        fence: 9,
    };
    assert_eq!(
        s.apply(12, &entry(19_000, release)),
        Response::LeaseReleased
    );
    assert!(s.leases.is_empty());
}

#[test]
fn a_new_leader_gives_live_leases_a_full_ttl_from_its_first_entry() {
    let mut s = ControlState::default();
    s.apply(1, &entry(1_000, acquire("bot:main", "home", 15_000)));
    s.apply(2, &entry(1_000, acquire("bot:old", "home", 1_000)));
    // Old leader's last stamp at 10 s; the election ends and the first stamped entry is at 14 s.
    s.apply(
        3,
        &entry(
            10_000,
            Command::SetHome {
                machine: "home".into(),
            },
        ),
    );
    s.apply_blank();
    let r = s.apply(5, &entry(14_000, acquire("bot:main", "studio", 15_000)));
    assert_eq!(
        r,
        Response::LeaseHeld {
            holder: "home".into(),
            fence: 1,
            expires_at_ms: 29_000
        }
    );
    // A lease that had already lapsed under the old leader is not revived.
    let r = s.apply(6, &entry(14_000, acquire("bot:old", "studio", 1_000)));
    assert_eq!(
        r,
        Response::LeaseGranted {
            fence: 6,
            expires_at_ms: 15_000
        }
    );
}

#[test]
fn the_clock_never_goes_back_with_a_lagging_leader() {
    let mut s = ControlState::default();
    s.apply(1, &entry(50_000, acquire("k", "a", 10_000)));
    // A leader whose clock is 45 s behind cannot expire the lease early.
    assert!(matches!(
        s.apply(2, &entry(5_000, acquire("k", "b", 10_000))),
        Response::LeaseHeld { .. }
    ));
    assert_eq!(s.clock_ms, 50_000);
}

#[test]
fn placement_follows_v1_attempt_rules() {
    let mut s = ControlState::default();
    let a1 = attempt_of(s.apply(3, &entry(1, resolve("bot:x", "studio"))));
    assert_eq!(
        (a1.attempt, a1.fence, a1.state),
        (1, 3, AttemptState::Unknown)
    );
    // Unknown: the same target gets the same attempt again; any other target is refused.
    assert_eq!(
        s.apply(4, &entry(2, resolve("bot:x", "studio"))),
        Response::Placement(Resolved::Resend {
            attempt: a1.clone()
        })
    );
    assert_eq!(
        s.apply(5, &entry(3, resolve("bot:x", "epyc"))),
        Response::Placement(Resolved::PinnedElsewhere {
            attempt: a1.clone()
        })
    );
    // A fenced "not started" frees the key: a new attempt, which may go elsewhere.
    let ns = Command::PlacementNotStarted {
        owner_key: "bot:x".into(),
        attempt: 1,
        thread_id: None,
    };
    assert_eq!(
        s.apply(6, &entry(4, ns.clone())),
        Response::PlacementRecorded { changed: true }
    );
    assert_eq!(
        s.apply(7, &entry(4, ns)),
        Response::PlacementRecorded { changed: false }
    );
    let a2 = attempt_of(s.apply(8, &entry(5, resolve("bot:x", "epyc"))));
    assert_eq!((a2.attempt, a2.fence, a2.target.as_str()), (2, 8, "epyc"));
    // A person's "run again" frees it too; the old attempt can still report a late start.
    let again = Command::PlacementRunAgain {
        owner_key: "bot:x".into(),
        attempt: 2,
        decided_by: "jun".into(),
    };
    assert_eq!(
        s.apply(9, &entry(6, again.clone())),
        Response::PlacementRecorded { changed: true }
    );
    assert_eq!(
        s.apply(10, &entry(6, again)),
        Response::PlacementRecorded { changed: false }
    );
    let a3 = attempt_of(s.apply(11, &entry(7, resolve("bot:x", "studio"))));
    assert_eq!(a3.attempt, 3);
    let late = Command::PlacementStarted {
        owner_key: "bot:x".into(),
        attempt: 2,
        thread_id: "t2".into(),
        run_id: None,
    };
    assert_eq!(
        s.apply(12, &entry(8, late)),
        Response::PlacementRecorded { changed: true }
    );
    let started = Command::PlacementStarted {
        owner_key: "bot:x".into(),
        attempt: 3,
        thread_id: "t3".into(),
        run_id: Some("r".into()),
    };
    s.apply(13, &entry(9, started));
    assert!(matches!(
        s.apply(14, &entry(10, resolve("bot:x", "epyc"))),
        Response::Placement(Resolved::Started { .. })
    ));
}

#[test]
fn placement_prunes_only_old_settled_attempts_and_never_reuses_a_number() {
    let mut s = ControlState::default();
    for i in 0..10u64 {
        let a = attempt_of(s.apply(100 + 2 * i, &entry(i, resolve("o", "m"))));
        assert_eq!(a.attempt, i + 1);
        // Attempt 3 left an idle thread to clean up; the others left nothing.
        let thread_id = (a.attempt == 3).then(|| "idle".to_owned());
        let ns = Command::PlacementNotStarted {
            owner_key: "o".into(),
            attempt: a.attempt,
            thread_id,
        };
        s.apply(101 + 2 * i, &entry(i, ns));
    }
    // All within 30 days: nothing goes.
    assert_eq!(s.placements["o"].attempts.len(), 10);
    // 31 days later a new attempt: the old settled ones go, except the one with an idle thread.
    let a = attempt_of(s.apply(200, &entry(ATTEMPT_RETAIN_MS + 31, resolve("o", "m"))));
    assert_eq!(a.attempt, 11);
    let p = &s.placements["o"];
    let kept: Vec<u64> = p.attempts.iter().map(|a| a.attempt).collect();
    assert_eq!((p.next_attempt, kept), (11, vec![3, 11]));
}

#[test]
fn a_schedule_occurrence_fires_once_and_keeps_v1_receipt_rules() {
    let mut s = ControlState::default();
    let fire = |f: &str| Command::ScheduleFire {
        task_id: "t".into(),
        occurrence: "2026-12-01T09:00:00.000Z".into(),
        firing_id: f.into(),
    };
    assert_eq!(
        s.apply(4, &entry(1, fire("f1"))),
        Response::Fired { fence: 4 }
    );
    // A second leader (or a retry) firing the same occurrence gets the first firing back.
    assert_eq!(
        s.apply(5, &entry(2, fire("f2"))),
        Response::AlreadyFired {
            firing_id: "f1".into(),
            dispatch: Dispatch::Dispatching
        }
    );
    let receipt = |d| Command::ScheduleReceipt {
        firing_id: "f1".into(),
        dispatch: d,
    };
    assert_eq!(
        s.apply(6, &entry(3, receipt(Dispatch::Unknown))),
        Response::Receipt {
            dispatch: Dispatch::Unknown,
            changed: true
        }
    );
    assert_eq!(
        s.apply(7, &entry(3, receipt(Dispatch::Failed))),
        Response::Receipt {
            dispatch: Dispatch::Failed,
            changed: true
        }
    );
    assert_eq!(
        s.apply(8, &entry(3, receipt(Dispatch::Unknown))),
        Response::Receipt {
            dispatch: Dispatch::Failed,
            changed: false
        }
    );
    // The launch message turned up after all: failed becomes accepted, and accepted stays.
    assert_eq!(
        s.apply(9, &entry(3, receipt(Dispatch::Accepted))),
        Response::Receipt {
            dispatch: Dispatch::Accepted,
            changed: true
        }
    );
    assert_eq!(
        s.apply(10, &entry(3, receipt(Dispatch::Failed))),
        Response::Receipt {
            dispatch: Dispatch::Accepted,
            changed: false
        }
    );
    let other = Command::ScheduleReceipt {
        firing_id: "nope".into(),
        dispatch: Dispatch::Accepted,
    };
    assert_eq!(s.apply(11, &entry(3, other)), Response::NotFound);
    for i in 0..10u64 {
        let c = Command::ScheduleFire {
            task_id: "t".into(),
            occurrence: occ(600 + i as u32),
            firing_id: format!("g{i}"),
        };
        s.apply(20 + i, &entry(4, c));
    }
    let firings = &s.schedules["t"];
    // Ten newer firings still dispatching all stay; the accepted f1 fell past the newest 7.
    assert_eq!(firings.len(), 10);
    assert_eq!(firings[0].firing_id, "g9");
    assert!(firings.iter().all(|f| f.firing_id != "f1"));
}

#[test]
fn inbox_index_orders_ids_once() {
    let mut s = ControlState::default();
    let put = |id: &str| Command::InboxPut {
        item_id: id.into(),
        kind: "approval".into(),
        machine: "studio".into(),
        thread_id: Some("t".into()),
    };
    assert_eq!(
        s.apply(1, &entry(1, put("a"))),
        Response::InboxSeq { seq: 1 }
    );
    assert_eq!(
        s.apply(2, &entry(1, put("b"))),
        Response::InboxSeq { seq: 2 }
    );
    assert_eq!(
        s.apply(3, &entry(1, put("a"))),
        Response::InboxSeq { seq: 1 }
    );
    assert_eq!(
        s.apply(
            4,
            &entry(
                1,
                Command::InboxRemove {
                    item_id: "a".into()
                }
            )
        ),
        Response::InboxSeq { seq: 1 }
    );
    assert_eq!(
        s.apply(
            5,
            &entry(
                1,
                Command::InboxRemove {
                    item_id: "a".into()
                }
            )
        ),
        Response::NotFound
    );
    assert_eq!(
        s.apply(6, &entry(1, put("a"))),
        Response::InboxSeq { seq: 3 }
    );
}

#[test]
fn desired_state_is_compare_and_set_by_generation() {
    let mut s = ControlState::default();
    let set = |exp| Command::DesiredSet {
        key: "bot:x".into(),
        spec_json: "{\"machine\":\"studio\"}".into(),
        expected: exp,
    };
    let rm = |exp| Command::DesiredRemove {
        key: "bot:x".into(),
        expected: exp,
    };
    assert_eq!(
        s.apply(1, &entry(1, set(None))),
        Response::Desired { generation: 1 }
    );
    assert_eq!(
        s.apply(2, &entry(1, set(None))),
        Response::DesiredConflict {
            generation: Some(1)
        }
    );
    assert_eq!(
        s.apply(3, &entry(1, set(Some(1)))),
        Response::Desired { generation: 3 }
    );
    assert_eq!(
        s.apply(4, &entry(1, rm(1))),
        Response::DesiredConflict {
            generation: Some(3)
        }
    );
    assert_eq!(
        s.apply(5, &entry(1, rm(3))),
        Response::Desired { generation: 3 }
    );
    assert!(s.desired.is_empty());
    // Re-created: a new generation, so a replayed remove of the old one cannot delete it.
    assert_eq!(
        s.apply(6, &entry(1, set(None))),
        Response::Desired { generation: 6 }
    );
    assert_eq!(
        s.apply(7, &entry(1, rm(3))),
        Response::DesiredConflict {
            generation: Some(6)
        }
    );
    assert_eq!(s.desired["bot:x"].generation, 6);
}

#[test]
fn entries_from_a_newer_build_change_nothing() {
    let mut s = ControlState::default();
    // A newer format may have renamed fields: it is not decoded at all.
    let newer: ControlEntry = serde_json::from_str(
        r#"{"v":2,"atMs":9,"cmd":{"type":"leaseAcquire","key":"k","holder":"h","ttl":"15s"}}"#,
    )
    .expect("decodes");
    assert_eq!(newer.command(), None);
    assert_eq!(s.apply(1, &newer), Response::Unsupported);
    let unknown: ControlEntry =
        serde_json::from_str(r#"{"v":1,"atMs":9,"cmd":{"type":"futureThing","x":1}}"#)
            .expect("decodes");
    assert_eq!(unknown.command(), Some(Command::Unknown));
    assert_eq!(s.apply(2, &unknown), Response::Unsupported);
    assert_eq!(
        s,
        ControlState {
            clock_ms: 9,
            ..ControlState::default()
        }
    );
}

#[test]
fn snapshots_are_versioned() {
    let mut s = ControlState::default();
    s.apply(
        1,
        &entry(
            5,
            Command::SetHome {
                machine: "home".into(),
            },
        ),
    );
    // Binary zstd v2 format round-trips and carries SNAPSHOT_VERSION == 2.
    assert_eq!(SNAPSHOT_VERSION, 2);
    let bytes = encode_snapshot(&s);
    assert_eq!(&bytes[..4], &SNAPSHOT_MAGIC);
    assert_eq!(u16::from_le_bytes([bytes[4], bytes[5]]), SNAPSHOT_VERSION);
    assert_eq!(decode_snapshot(&bytes).expect("decodes v2"), s);

    // Legacy JSON v1 snapshot still decodes cleanly.
    let legacy_v1 = serde_json::to_vec(&serde_json::json!({ "v": 1, "state": &s })).expect("json");
    assert_eq!(decode_snapshot(&legacy_v1).expect("decodes legacy v1"), s);

    // Newer binary v3, invalid binary v1, and newer JSON v3 are all refused.
    let mut newer_bin = bytes.clone();
    newer_bin[4..6].copy_from_slice(&(SNAPSHOT_VERSION + 1).to_le_bytes());
    assert_eq!(
        decode_snapshot(&newer_bin).expect_err("v3 bin").kind(),
        std::io::ErrorKind::InvalidData
    );
    let mut old_bin_v1 = bytes.clone();
    old_bin_v1[4..6].copy_from_slice(&1u16.to_le_bytes());
    assert_eq!(
        decode_snapshot(&old_bin_v1).expect_err("v1 bin").kind(),
        std::io::ErrorKind::InvalidData
    );
    let newer_json = br#"{"v":3,"state":{"whatever":true}}"#;
    assert_eq!(
        decode_snapshot(newer_json).expect_err("v3 json").kind(),
        std::io::ErrorKind::InvalidData
    );
    let json_v2 = serde_json::to_vec(&serde_json::json!({ "v": 2, "state": &s })).expect("json");
    assert_eq!(
        decode_snapshot(&json_v2).expect_err("v2 json").kind(),
        std::io::ErrorKind::InvalidData
    );
}

#[test]
fn grace_runs_from_the_term_start_entry_not_from_the_first_command() {
    let mut s = ControlState::default();
    s.apply(1, &entry(1_000, acquire("bot:main", "home", 15_000)));
    s.apply(
        2,
        &entry(
            10_000,
            Command::SetHome {
                machine: "home".into(),
            },
        ),
    );
    // New leader: blank, then its TermStart at 12 s; the first command comes 20 s later.
    s.apply_blank();
    let start = Command::TermStart {
        leaderless_ms: 5_400,
    };
    assert_eq!(s.apply(4, &entry(12_000, start)), Response::TermStarted);
    assert_eq!(s.leases["bot:main"].expires_at_ms, 27_000);
    let r = s.apply(5, &entry(32_000, acquire("bot:main", "studio", 15_000)));
    assert_eq!(
        r,
        Response::LeaseGranted {
            fence: 5,
            expires_at_ms: 47_000
        }
    );
}

#[test]
fn an_unknown_attempt_is_never_pruned() {
    let mut s = ControlState::default();
    attempt_of(s.apply(1, &entry(1, resolve("o", "m"))));
    for (i, a) in (1..=5u64).enumerate() {
        let again = Command::PlacementRunAgain {
            owner_key: "o".into(),
            attempt: a,
            decided_by: "jun".into(),
        };
        assert_eq!(
            s.apply(10 + 2 * i as u64, &entry(2, again)),
            Response::PlacementRecorded { changed: true }
        );
        attempt_of(s.apply(11 + 2 * i as u64, &entry(2, resolve("o", "m"))));
    }
    // Six attempts, all still unknown: none was dropped, and the first can still start late.
    assert_eq!(s.placements["o"].attempts.len(), 6);
    let late = Command::PlacementStarted {
        owner_key: "o".into(),
        attempt: 1,
        thread_id: "t1".into(),
        run_id: None,
    };
    assert_eq!(
        s.apply(30, &entry(3, late)),
        Response::PlacementRecorded { changed: true }
    );
}

#[test]
fn a_dispatching_firing_stays_and_a_dropped_occurrence_never_fires_again() {
    let mut s = ControlState::default();
    let fire = |o: u32| Command::ScheduleFire {
        task_id: "t".into(),
        occurrence: format!("2026-12-01T{o:02}:00:00.000Z"),
        firing_id: format!("f{o}"),
    };
    let receipt = |o: u32, d| Command::ScheduleReceipt {
        firing_id: format!("f{o}"),
        dispatch: d,
    };
    s.apply(1, &entry(1, fire(0)));
    for o in 1..=12u32 {
        s.apply(10 + u64::from(o) * 2, &entry(2, fire(o)));
        s.apply(
            11 + u64::from(o) * 2,
            &entry(2, receipt(o, Dispatch::Accepted)),
        );
    }
    // The first firing never got a receipt: it stays, and its receipt still lands.
    let firings = &s.schedules["t"];
    assert!(firings.iter().any(|f| f.firing_id == "f0"));
    assert_eq!(firings.len(), RECEIPTS_KEPT + 1);
    assert_eq!(
        s.apply(50, &entry(3, receipt(0, Dispatch::Accepted))),
        Response::Receipt {
            dispatch: Dispatch::Accepted,
            changed: true
        }
    );
    // Occurrence 1 was accepted and dropped: firing it again is refused, not a fresh fence.
    assert_eq!(s.fired_through["t"], "2026-12-01T05:00:00.000Z");
    assert_eq!(
        s.apply(51, &entry(3, fire(1))),
        Response::OccurrencePassed {
            through: "2026-12-01T05:00:00.000Z".into()
        }
    );
    assert!(matches!(
        s.apply(52, &entry(3, fire(13))),
        Response::Fired { fence: 52 }
    ));
}

#[test]
fn unknown_firings_beyond_five_go() {
    let mut s = ControlState::default();
    for o in 0..20u32 {
        let f = Command::ScheduleFire {
            task_id: "t".into(),
            occurrence: occ(o),
            firing_id: format!("f{o}"),
        };
        s.apply(100 + u64::from(o) * 2, &entry(1, f));
        let r = Command::ScheduleReceipt {
            firing_id: format!("f{o}"),
            dispatch: Dispatch::Unknown,
        };
        s.apply(101 + u64::from(o) * 2, &entry(1, r));
    }
    // The newest 7 always stay; beyond them only 5 unknowns (counting from the newest) remain.
    assert_eq!(s.schedules["t"].len(), RECEIPTS_KEPT);
}

#[test]
fn entries_and_state_round_trip_as_json() {
    let mut s = ControlState::default();
    let e = entry(7, acquire("bot:main", "home", 15_000));
    let wire = serde_json::to_string(&e).expect("encodes");
    // Compared as JSON values: key order inside `cmd` follows serde_json's map type, which a
    // workspace feature (preserve_order) can change; the state machine reads fields by name.
    let expected: serde_json::Value = serde_json::from_str(
        r#"{"v":1,"atMs":7,"cmd":{"type":"leaseAcquire","key":"bot:main","holder":"home","ttlMs":15000}}"#,
    )
    .expect("expected");
    assert_eq!(
        serde_json::from_str::<serde_json::Value>(&wire).expect("wire"),
        expected
    );
    assert_eq!(
        serde_json::from_str::<ControlEntry>(&wire).expect("decodes"),
        e
    );
    s.apply(1, &e);
    s.apply(2, &entry(8, resolve("o", "m")));
    s.apply(
        3,
        &entry(
            8,
            Command::SetHome {
                machine: "home".into(),
            },
        ),
    );
    let snap = serde_json::to_vec(&s).expect("encodes");
    assert_eq!(
        serde_json::from_slice::<ControlState>(&snap).expect("decodes"),
        s
    );
}

#[test]
fn a_lease_that_expired_long_before_the_failover_gets_no_grace() {
    let mut s = ControlState::default();
    // Granted at 1 s for 15 s, then nothing is written for minutes.
    s.apply(1, &entry(1_000, acquire("bot:main", "home", 15_000)));
    s.apply_blank();
    let start = Command::TermStart {
        leaderless_ms: 5_400,
    };
    assert_eq!(s.apply(3, &entry(300_000, start)), Response::TermStarted);
    assert_eq!(s.leases["bot:main"].expires_at_ms, 16_000, "not revived");
    assert!(!s.lease_fence_ok("bot:main", "home", 1, 300_000));
    let r = s.apply(4, &entry(300_001, acquire("bot:main", "studio", 15_000)));
    assert_eq!(
        r,
        Response::LeaseGranted {
            fence: 4,
            expires_at_ms: 315_001
        }
    );
}

#[test]
fn a_command_racing_ahead_of_term_start_grants_no_look_back() {
    let mut s = ControlState::default();
    s.apply(1, &entry(1_000, acquire("bot:main", "home", 15_000)));
    s.apply_blank();
    // Expired 1 s before the first stamped entry of the new term, which is not TermStart.
    let r = s.apply(3, &entry(17_000, acquire("bot:main", "studio", 15_000)));
    assert_eq!(
        r,
        Response::LeaseGranted {
            fence: 3,
            expires_at_ms: 32_000
        }
    );
}

#[test]
fn a_lease_the_old_leader_had_outlived_is_not_revived() {
    let mut s = ControlState::default();
    s.apply(1, &entry(1_000, acquire("bot:main", "home", 15_000)));
    // The old leader commits at 20 s, after the lease ran out at 16 s, then goes off.
    s.apply(
        2,
        &entry(
            20_000,
            Command::SetHome {
                machine: "home".into(),
            },
        ),
    );
    s.apply_blank();
    let start = Command::TermStart {
        leaderless_ms: 5_400,
    };
    s.apply(4, &entry(23_200, start));
    assert_eq!(s.leases["bot:main"].expires_at_ms, 16_000, "not revived");
    let r = s.apply(5, &entry(23_300, acquire("bot:main", "studio", 15_000)));
    assert_eq!(
        r,
        Response::LeaseGranted {
            fence: 5,
            expires_at_ms: 38_300
        }
    );
}

#[test]
fn a_committed_fence_check_that_said_expired_stays_expired() {
    let mut s = ControlState::default();
    s.apply(1, &entry(1_000, acquire("bot:main", "home", 15_000)));
    let check = |at| {
        entry(
            at,
            Command::FenceCheck {
                key: "bot:main".into(),
                fence: 1,
                holder: Some("home".into()),
            },
        )
    };
    assert_eq!(s.apply(2, &check(15_999)), Response::Fence { live: true });
    assert_eq!(s.apply(3, &check(16_500)), Response::Fence { live: false });
    s.apply_blank();
    s.apply(
        5,
        &entry(
            19_000,
            Command::TermStart {
                leaderless_ms: 5_400,
            },
        ),
    );
    assert_eq!(s.apply(6, &check(19_001)), Response::Fence { live: false });
    assert_eq!(s.leases["bot:main"].expires_at_ms, 16_000);
}

#[test]
fn a_firing_id_names_one_firing_across_tasks() {
    let mut s = ControlState::default();
    let fire = |task: &str, o: &str| Command::ScheduleFire {
        task_id: task.into(),
        occurrence: o.into(),
        firing_id: "f1".into(),
    };
    assert_eq!(
        s.apply(1, &entry(1, fire("a", "2026-12-01T01:00:00.000Z"))),
        Response::Fired { fence: 1 }
    );
    assert_eq!(
        s.apply(2, &entry(1, fire("b", "2026-12-01T01:00:00.000Z"))),
        Response::AlreadyFired {
            firing_id: "f1".into(),
            dispatch: Dispatch::Dispatching
        }
    );
    assert!(s.schedules.get("b").is_none_or(|f| f.is_empty()));
}

#[test]
fn only_canonical_utc_occurrences_fire() {
    let mut s = ControlState::default();
    let fire = |o: &str, f: &str| Command::ScheduleFire {
        task_id: "t".into(),
        occurrence: o.into(),
        firing_id: f.into(),
    };
    for (i, bad) in [
        "2026-12-01T09:00:00+09:00",
        "2026-12-01T01:00:00Z",
        "2026-12-01T01:00:00.5Z",
        "o1",
        "",
    ]
    .iter()
    .enumerate()
    {
        assert_eq!(
            s.apply(i as u64 + 1, &entry(1, fire(bad, &format!("b{i}")))),
            Response::BadOccurrence,
            "{bad}"
        );
    }
    assert!(matches!(
        s.apply(9, &entry(1, fire("2026-12-01T01:00:00.000Z", "g"))),
        Response::Fired { .. }
    ));
}

#[test]
fn an_impossible_date_is_not_an_occurrence() {
    let mut s = ControlState::default();
    for (i, bad) in [
        "9999-99-99T99:99:99.999Z",
        "2026-13-01T00:00:00.000Z",
        "2026-12-32T00:00:00.000Z",
        "2026-12-01T24:00:00.000Z",
        "2026-12-01T00:60:00.000Z",
    ]
    .iter()
    .enumerate()
    {
        let c = Command::ScheduleFire {
            task_id: "t".into(),
            occurrence: (*bad).into(),
            firing_id: format!("b{i}"),
        };
        assert_eq!(
            s.apply(i as u64 + 1, &entry(1, c)),
            Response::BadOccurrence,
            "{bad}"
        );
    }
}

#[test]
fn days_must_exist_in_their_month() {
    let mut s = ControlState::default();
    let fire = |o: &str, f: &str| Command::ScheduleFire {
        task_id: "t".into(),
        occurrence: o.into(),
        firing_id: f.into(),
    };
    for (i, bad) in [
        "9999-02-31T00:00:00.000Z",
        "2026-02-29T00:00:00.000Z",
        "2026-04-31T00:00:00.000Z",
        "2100-02-29T00:00:00.000Z",
    ]
    .iter()
    .enumerate()
    {
        assert_eq!(
            s.apply(i as u64 + 1, &entry(1, fire(bad, &format!("b{i}")))),
            Response::BadOccurrence,
            "{bad}"
        );
    }
    assert!(matches!(
        s.apply(9, &entry(1, fire("2028-02-29T00:00:00.000Z", "leap"))),
        Response::Fired { .. }
    ));
    assert!(matches!(
        s.apply(10, &entry(1, fire("2000-02-29T00:00:00.000Z", "leap400"))),
        Response::AlreadyFired { .. } | Response::OccurrencePassed { .. } | Response::Fired { .. }
    ));
}

#[test]
fn a_new_lineage_hands_out_tokens_above_every_old_one() {
    let mut s = ControlState::default();
    // Old record: the lease granted at index 40; this machine had applied up to 57.
    assert!(matches!(
        s.apply(40, &entry(1_000, acquire("bot:main", "home", 15_000))),
        Response::LeaseGranted { fence: 40, .. }
    ));
    let second = LineageId::first().next("studio:a1");
    let mut s = s.into_new_lineage(57, second.clone());
    assert_eq!(s.leases["bot:main"].fence, 40);
    assert_eq!(
        s.recovered_from,
        Some(RecoveredFrom {
            lineage: LineageId::first(),
            applied_index: 57
        })
    );
    // The new log starts at 1 again; its tokens sit above every token of lineage 1, even ones
    // the old record issued after index 57 that this machine never saw.
    let r = s.apply(3, &entry(20_000, acquire("bot:main", "studio", 15_000)));
    let Response::LeaseGranted { fence, .. } = r else {
        panic!("{r:?}")
    };
    assert_eq!(fence, (1 << TOKEN_LINEAGE_SHIFT) | 3);
    assert!(
        fence > (1 << TOKEN_LINEAGE_SHIFT) - 1,
        "above any lineage-1 index"
    );
    let mut s3 = s.clone().into_new_lineage(5, second.next("epyc:b2"));
    let fire = Command::ScheduleFire {
        task_id: "t".into(),
        occurrence: "2026-12-01T09:00:00.000Z".into(),
        firing_id: "f".into(),
    };
    let Response::Fired { fence: f3 } = s3.apply(1, &entry(21_000, fire)) else {
        panic!()
    };
    assert_eq!(f3, (2 << TOKEN_LINEAGE_SHIFT) | 1);
}

/// Two promotions split from one record share a lineage number, so the same index gives the same
/// token on both; the fence check also names the holder, so the winner refuses the loser's one.
#[test]
fn a_competing_promotions_token_is_refused_by_holder() {
    let old = ControlState::default();
    let base = LineageId::first();
    let mut winner = old.clone().into_new_lineage(3, base.next("studio:t1"));
    let mut loser = old.into_new_lineage(3, base.next("epyc:t1"));
    let grant = |s: &mut ControlState, holder| match s
        .apply(4, &entry(1_000, acquire("bot:main", holder, 15_000)))
    {
        Response::LeaseGranted { fence, .. } => fence,
        r => panic!("{r:?}"),
    };
    let (w, l) = (grant(&mut winner, "studio"), grant(&mut loser, "epyc"));
    assert_eq!(w, l, "same number, same index: the token alone collides");
    let check = |holder: &str| {
        entry(
            2_000,
            Command::FenceCheck {
                key: "bot:main".into(),
                fence: l,
                holder: Some(holder.into()),
            },
        )
    };
    assert_eq!(
        winner.apply(5, &check("epyc")),
        Response::Fence { live: false }
    );
    assert_eq!(
        winner.apply(6, &check("studio")),
        Response::Fence { live: true }
    );
    assert!(!winner.lease_fence_ok("bot:main", "epyc", l, 2_000));
}

/// Two promotions from one record give out equal attempt numbers and generations; a report the
/// loser's machine carries over to the winner names the loser's lineage and is refused unapplied.
#[test]
fn tokens_of_a_competing_promotion_are_refused_by_lineage() {
    let base = LineageId::first();
    let (wl, ll) = (base.next("studio:t1"), base.next("epyc:t1"));
    let mut winner = ControlState::default().into_new_lineage(3, wl.clone());
    let mut loser = ControlState::default().into_new_lineage(3, ll.clone());
    let resolve = |target: &str| Command::PlacementResolve {
        owner_key: "bot:main".into(),
        target: target.into(),
        payload_json: "{}".into(),
    };
    let set = |spec: &str| Command::DesiredSet {
        key: "k".into(),
        spec_json: spec.into(),
        expected: None,
    };
    let at = |s: &mut ControlState, i, c: Command, o: &LineageId| {
        s.apply(i, &entry(1_000, c).from_lineage(o.clone()))
    };
    let w = at(&mut winner, 4, resolve("studio"), &wl);
    let l = at(&mut loser, 4, resolve("epyc"), &ll);
    let attempt = |r: &Response| match r {
        Response::Placement(Resolved::Created { attempt }) => attempt.attempt,
        r => panic!("{r:?}"),
    };
    assert_eq!(attempt(&w), attempt(&l), "equal attempt numbers");
    at(&mut winner, 5, set("winner"), &wl);
    at(&mut loser, 5, set("loser"), &ll);
    assert_eq!(
        winner.desired["k"].generation,
        loser.desired["k"].generation
    );
    let before = winner.clone();
    let started = Command::PlacementStarted {
        owner_key: "bot:main".into(),
        attempt: attempt(&l),
        thread_id: "t-epyc".into(),
        run_id: None,
    };
    let remove = Command::DesiredRemove {
        key: "k".into(),
        expected: loser.desired["k"].generation,
    };
    for (i, c) in [(6, started), (7, remove)] {
        assert_eq!(
            at(&mut winner, i, c, &ll),
            Response::OtherLineage {
                origin: ll.clone(),
                current: wl.clone()
            }
        );
    }
    assert_eq!(winner, before, "nothing applied");
}

#[test]
fn lineages_order_by_number_then_promotion_id() {
    let one = LineageId::first();
    let a = one.next("epyc:1");
    let b = one.next("studio:1");
    assert!(
        one < a && a < b,
        "same number: the promotion id breaks the tie"
    );
    assert!(b < a.next("x"));
}

#[test]
fn inline_payload_cap_rejects_oversized_placement_and_desired_without_mutating() {
    let mut s = ControlState::default();
    let at_cap = "a".repeat(MAX_INLINE_PAYLOAD_BYTES);
    let over_cap = "b".repeat(MAX_INLINE_PAYLOAD_BYTES + 1);

    // Exactly at 64 KiB succeeds.
    assert!(matches!(
        s.apply(
            1,
            &entry(
                10,
                Command::PlacementResolve {
                    owner_key: "ok-owner".into(),
                    target: "m1".into(),
                    payload_json: at_cap.clone(),
                },
            ),
        ),
        Response::Placement(Resolved::Created { .. })
    ));
    assert_eq!(
        s.apply(
            2,
            &entry(
                11,
                Command::DesiredSet {
                    key: "ok-desired".into(),
                    spec_json: at_cap,
                    expected: None,
                },
            ),
        ),
        Response::Desired { generation: 2 }
    );

    let placements_before = s.placements.clone();
    let desired_before = s.desired.clone();

    // 64 KiB + 1 byte is rejected without mutating placement or desired maps.
    assert_eq!(
        s.apply(
            3,
            &entry(
                12,
                Command::PlacementResolve {
                    owner_key: "too-big-owner".into(),
                    target: "m1".into(),
                    payload_json: over_cap.clone(),
                },
            ),
        ),
        Response::PayloadTooLarge {
            max_bytes: MAX_INLINE_PAYLOAD_BYTES,
            actual_bytes: MAX_INLINE_PAYLOAD_BYTES + 1,
        }
    );
    assert_eq!(
        s.apply(
            4,
            &entry(
                13,
                Command::DesiredSet {
                    key: "too-big-desired".into(),
                    spec_json: over_cap,
                    expected: None,
                },
            ),
        ),
        Response::PayloadTooLarge {
            max_bytes: MAX_INLINE_PAYLOAD_BYTES,
            actual_bytes: MAX_INLINE_PAYLOAD_BYTES + 1,
        }
    );
    assert_eq!(s.placements, placements_before);
    assert_eq!(s.desired, desired_before);
}

#[test]
fn binary_zstd_snapshot_compresses_state_and_defends_against_corrupt_and_zip_bombs() {
    let mut s = ControlState::default();
    let spec = "x".repeat(4096);
    for i in 0..64u64 {
        s.apply(
            i + 1,
            &entry(
                100 + i,
                Command::DesiredSet {
                    key: format!("k-{i}"),
                    spec_json: spec.clone(),
                    expected: None,
                },
            ),
        );
    }
    let raw_json_len = serde_json::to_vec(&s).expect("json").len();
    let encoded = encode_snapshot(&s);
    assert!(
        encoded.len() < raw_json_len / 10,
        "expected strong zstd compression: encoded={} raw={}",
        encoded.len(),
        raw_json_len
    );
    assert_eq!(decode_snapshot(&encoded).expect("decode"), s);

    // Reject truncated header, bad magic, version 0, corrupt zstd body.
    assert_eq!(
        decode_snapshot(b"G2C").expect_err("truncated").kind(),
        std::io::ErrorKind::InvalidData
    );
    let mut bad_magic = encoded.clone();
    bad_magic[0] = b'X';
    assert_eq!(
        decode_snapshot(&bad_magic).expect_err("magic").kind(),
        std::io::ErrorKind::InvalidData
    );
    let mut v0 = encoded.clone();
    v0[4..6].copy_from_slice(&0u16.to_le_bytes());
    assert_eq!(
        decode_snapshot(&v0).expect_err("v0").kind(),
        std::io::ErrorKind::InvalidData
    );
    let mut corrupt = Vec::new();
    corrupt.extend_from_slice(&SNAPSHOT_MAGIC);
    corrupt.extend_from_slice(&SNAPSHOT_VERSION.to_le_bytes());
    corrupt.extend_from_slice(&[0xff, 0x00, 0xab, 0xcd]);
    assert_eq!(
        decode_snapshot(&corrupt).expect_err("corrupt").kind(),
        std::io::ErrorKind::InvalidData
    );

    // Reject oversized compressed payload directly.
    let too_big_compressed = vec![0u8; MAX_SNAPSHOT_COMPRESSED_BYTES + 1];
    assert_eq!(
        decode_snapshot(&too_big_compressed)
            .expect_err("oversized compressed")
            .kind(),
        std::io::ErrorKind::InvalidData
    );

    // Zip-bomb defense: small compressed payload expanding past MAX_SNAPSHOT_UNCOMPRESSED_BYTES.
    let bomb_plain = vec![b' '; MAX_SNAPSHOT_UNCOMPRESSED_BYTES + 4096];
    let bomb_zstd = zstd::encode_all(&bomb_plain[..], 3).expect("compress bomb");
    assert!(
        bomb_zstd.len() < 64 * 1024,
        "bomb must fit well below compressed cap"
    );
    let mut bomb = Vec::with_capacity(6 + bomb_zstd.len());
    bomb.extend_from_slice(&SNAPSHOT_MAGIC);
    bomb.extend_from_slice(&SNAPSHOT_VERSION.to_le_bytes());
    bomb.extend_from_slice(&bomb_zstd);
    let err = decode_snapshot(&bomb).expect_err("zip bomb rejected");
    assert_eq!(err.kind(), std::io::ErrorKind::InvalidData);
}

fn pseudo_random_ascii(seed: u64, len: usize) -> String {
    let mut x = seed.wrapping_add(0x9e37_79b9_7f4a_7c15);
    let mut out = String::with_capacity(len);
    for _ in 0..len {
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        let ch = b'!' + ((x % 93) as u8);
        out.push(ch as char);
    }
    out
}

#[test]
fn state_budget_caps_incompressible_growth_below_snapshot_limits_and_frees_on_remove() {
    let mut s = ControlState::default();
    let mut inserted = Vec::new();
    let mut hit_full = false;

    for i in 0..200u64 {
        let key = format!("blob-{i:03}");
        let spec = pseudo_random_ascii(500 + i, MAX_INLINE_PAYLOAD_BYTES);
        match s.apply(
            i + 1,
            &entry(
                1000 + i,
                Command::DesiredSet {
                    key: key.clone(),
                    spec_json: spec,
                    expected: None,
                },
            ),
        ) {
            Response::Desired { generation } => inserted.push((key, generation)),
            Response::StateFull {
                max_bytes,
                estimated_bytes,
            } => {
                assert_eq!(max_bytes, MAX_STATE_BUDGET_BYTES);
                assert!(estimated_bytes <= MAX_STATE_BUDGET_BYTES);
                hit_full = true;
                break;
            }
            other => panic!("unexpected response: {other:?}"),
        }
    }
    assert!(hit_full, "expected StateFull before 200 x 64 KiB entries");
    assert!(
        !inserted.is_empty(),
        "must accept entries up to state budget"
    );

    // Even at full budget with incompressible 64 KiB blobs, snapshot encoding stays well inside
    // both uncompressed (16 MiB) and compressed (8 MiB) caps.
    let raw_json = serde_json::to_vec(&s).expect("json");
    assert!(
        raw_json.len() < MAX_SNAPSHOT_UNCOMPRESSED_BYTES,
        "raw json {} >= uncompressed cap",
        raw_json.len()
    );
    let encoded = try_encode_snapshot(&s).expect("snapshot encodes cleanly at full budget");
    assert!(
        encoded.len() < MAX_SNAPSHOT_COMPRESSED_BYTES,
        "compressed {} >= compressed cap",
        encoded.len()
    );
    assert_eq!(decode_snapshot(&encoded).expect("decode"), s);

    // State-freeing command (DesiredRemove) is always allowed at full budget, and frees space
    // so subsequent writes succeed again.
    let (freed_key, freed_gen) = inserted.pop().expect("at least one entry");
    assert_eq!(
        s.apply(
            500,
            &entry(
                2000,
                Command::DesiredRemove {
                    key: freed_key,
                    expected: freed_gen,
                },
            ),
        ),
        Response::Desired {
            generation: freed_gen
        }
    );
    let new_spec = pseudo_random_ascii(999, MAX_INLINE_PAYLOAD_BYTES);
    assert_eq!(
        s.apply(
            501,
            &entry(
                2001,
                Command::DesiredSet {
                    key: "after-free".into(),
                    spec_json: new_spec,
                    expected: None,
                },
            ),
        ),
        Response::Desired { generation: 501 }
    );
}

#[test]
fn json_str_len_matches_serde_json_byte_for_byte() {
    for b in 0u8..=0x7f {
        let s = String::from(b as char);
        let actual = serde_json::to_string(&s).expect("json").len();
        assert_eq!(
            json_str_len(&s),
            actual,
            "mismatch for ASCII byte 0x{b:02x}"
        );
    }
    for sample in [
        "",
        "plain-ascii-123",
        "\"quoted\"\\backslash\n\r\t\x08\x0c",
        "\u{0000}\u{0001}\u{001f}",
        "unicode-한글-🚀-é",
    ] {
        let actual = serde_json::to_string(sample).expect("json").len();
        assert_eq!(json_str_len(sample), actual, "mismatch for {sample:?}");
    }
}

#[test]
fn control_character_payloads_cannot_exceed_snapshot_caps() {
    let mut s = ControlState::default();
    let ctrl_payload = "\u{0001}".repeat(15 * 1024);
    let mut accepted = 0u64;
    let mut hit_full = false;

    for i in 0..500u64 {
        match s.apply(
            i + 1,
            &entry(
                1000 + i,
                Command::PlacementResolve {
                    owner_key: format!("owner-{i:04}"),
                    target: "m1".into(),
                    payload_json: ctrl_payload.clone(),
                },
            ),
        ) {
            Response::Placement(Resolved::Created { .. }) => accepted += 1,
            Response::StateFull {
                max_bytes,
                estimated_bytes,
            } => {
                assert_eq!(max_bytes, MAX_STATE_BUDGET_BYTES);
                assert!(estimated_bytes <= MAX_STATE_BUDGET_BYTES);
                hit_full = true;
                break;
            }
            other => panic!("unexpected response: {other:?}"),
        }
    }
    assert!(hit_full, "control-character payloads must hit StateFull");
    assert!(accepted > 0 && accepted < 100, "accepted={accepted}");

    let raw_json = serde_json::to_vec(&s).expect("json");
    assert!(
        raw_json.len() <= s.estimated_bytes(),
        "raw json {} exceeded estimated_bytes {}",
        raw_json.len(),
        s.estimated_bytes()
    );
    assert!(
        raw_json.len() <= MAX_STATE_BUDGET_BYTES,
        "raw json {} exceeded state budget {}",
        raw_json.len(),
        MAX_STATE_BUDGET_BYTES
    );
    let encoded = try_encode_snapshot(&s).expect("snapshot must encode cleanly");
    assert!(encoded.len() < MAX_SNAPSHOT_COMPRESSED_BYTES);
    assert_eq!(decode_snapshot(&encoded).expect("decode"), s);
}

#[test]
fn placement_metadata_commands_enforce_field_caps_and_state_budget() {
    let mut s = ControlState::default();
    let create = s.apply(
        1,
        &entry(
            100,
            Command::PlacementResolve {
                owner_key: "o1".into(),
                target: "m1".into(),
                payload_json: "{}".into(),
            },
        ),
    );
    assert!(matches!(
        create,
        Response::Placement(Resolved::Created { .. })
    ));

    // Oversized thread_id, run_id, and decided_by are refused without mutating state.
    let huge = "x".repeat(MAX_METADATA_STRING_BYTES + 1);
    assert_eq!(
        s.apply(
            2,
            &entry(
                101,
                Command::PlacementStarted {
                    owner_key: "o1".into(),
                    attempt: 1,
                    thread_id: huge.clone(),
                    run_id: None,
                },
            ),
        ),
        Response::PayloadTooLarge {
            max_bytes: MAX_METADATA_STRING_BYTES,
            actual_bytes: MAX_METADATA_STRING_BYTES + 1,
        }
    );
    assert_eq!(
        s.apply(
            3,
            &entry(
                102,
                Command::PlacementStarted {
                    owner_key: "o1".into(),
                    attempt: 1,
                    thread_id: "ok".into(),
                    run_id: Some(huge.clone()),
                },
            ),
        ),
        Response::PayloadTooLarge {
            max_bytes: MAX_METADATA_STRING_BYTES,
            actual_bytes: MAX_METADATA_STRING_BYTES + 1,
        }
    );
    assert_eq!(
        s.apply(
            4,
            &entry(
                103,
                Command::PlacementNotStarted {
                    owner_key: "o1".into(),
                    attempt: 1,
                    thread_id: Some(huge.clone()),
                },
            ),
        ),
        Response::PayloadTooLarge {
            max_bytes: MAX_METADATA_STRING_BYTES,
            actual_bytes: MAX_METADATA_STRING_BYTES + 1,
        }
    );
    assert_eq!(
        s.apply(
            5,
            &entry(
                104,
                Command::PlacementRunAgain {
                    owner_key: "o1".into(),
                    attempt: 1,
                    decided_by: huge,
                },
            ),
        ),
        Response::PayloadTooLarge {
            max_bytes: MAX_METADATA_STRING_BYTES,
            actual_bytes: MAX_METADATA_STRING_BYTES + 1,
        }
    );
    assert_eq!(s.placements["o1"].attempts[0].state, AttemptState::Unknown);

    // Fill state near the budget, then verify PlacementStarted/NotStarted/RunAgain obey StateFull.
    let mut seq = 10u64;
    let filler = "a".repeat(MAX_INLINE_PAYLOAD_BYTES);
    loop {
        match s.apply(
            seq,
            &entry(
                1000 + seq,
                Command::DesiredSet {
                    key: format!("fill-{seq:04}"),
                    spec_json: filler.clone(),
                    expected: None,
                },
            ),
        ) {
            Response::Desired { .. } => seq += 1,
            Response::StateFull { .. } => break,
            other => panic!("unexpected: {other:?}"),
        }
    }
    // Top off the remaining slack with smaller entries so less than 4 KiB remains.
    let small = "b".repeat(1024);
    loop {
        match s.apply(
            seq,
            &entry(
                1000 + seq,
                Command::DesiredSet {
                    key: format!("pad-{seq:04}"),
                    spec_json: small.clone(),
                    expected: None,
                },
            ),
        ) {
            Response::Desired { .. } => seq += 1,
            Response::StateFull { .. } => break,
            other => panic!("unexpected: {other:?}"),
        }
    }
    let big_valid_meta = "z".repeat(MAX_METADATA_STRING_BYTES);
    assert!(matches!(
        s.apply(
            seq + 1,
            &entry(
                5000,
                Command::PlacementStarted {
                    owner_key: "o1".into(),
                    attempt: 1,
                    thread_id: big_valid_meta.clone(),
                    run_id: Some(big_valid_meta.clone()),
                },
            ),
        ),
        Response::StateFull { .. }
    ));
    assert!(matches!(
        s.apply(
            seq + 2,
            &entry(
                5001,
                Command::PlacementNotStarted {
                    owner_key: "o1".into(),
                    attempt: 1,
                    thread_id: Some(big_valid_meta.clone()),
                },
            ),
        ),
        Response::StateFull { .. }
    ));
    assert!(matches!(
        s.apply(
            seq + 3,
            &entry(
                5002,
                Command::PlacementRunAgain {
                    owner_key: "o1".into(),
                    attempt: 1,
                    decided_by: big_valid_meta,
                },
            ),
        ),
        Response::StateFull { .. }
    ));
    let encoded = try_encode_snapshot(&s).expect("snapshot encodes cleanly");
    assert!(encoded.len() < MAX_SNAPSHOT_COMPRESSED_BYTES);
}
