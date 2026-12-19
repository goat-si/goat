use super::*;

fn roster() -> BTreeMap<String, String> {
    [
        ("A/goat".into(), "goat".into()),
        ("A/member".into(), "member".into()),
    ]
    .into()
}

fn hub(s: &ControlState) -> &HubState {
    s.hub.as_ref().unwrap()
}

fn accept(s: &mut ControlState, index: u64, cmd: HubCommand) {
    let result = apply(s, index, cmd.into());
    assert!(matches!(result, Response::HubApplied { .. }), "{result:?}");
    assert_eq!(s.estimated_bytes(), s.recompute_estimated_bytes());
}

fn reject(s: &mut ControlState, index: u64, cmd: impl Into<Command>) {
    let mut before = s.clone();
    before.clock_ms = before.clock_ms.max(index);
    let result = apply(s, index, cmd.into());
    assert!(matches!(result, Response::HubRefused { .. }), "{result:?}");
    assert_eq!(&before, s);
}

fn initialized() -> ControlState {
    let mut s = initial();
    accept(
        &mut s,
        3,
        HubCommand::Initialize {
            owner: "A".into(),
            node: 1,
            roster: roster(),
        },
    );
    accept(
        &mut s,
        4,
        HubCommand::Assign {
            generation: 1,
            digest: "a".repeat(64),
        },
    );
    for (i, machine) in [(5, "B"), (6, "C"), (7, "B")] {
        accept(
            &mut s,
            i,
            HubCommand::Reserve {
                generation: 1,
                machine: machine.into(),
                candidate: 1,
            },
        );
    }
    assert_eq!(
        hub(&s).reservations,
        [("A".into(), 1), ("B".into(), 2), ("C".into(), 3)].into()
    );
    assert_eq!(s.pool_entry_version(), 4);
    s
}

fn acquire(machine: &str, node: u64, wall_ms: u64, waited_ms: u64) -> Command {
    Command::PoolBrainAcquire {
        machine: machine.into(),
        node,
        ttl_ms: 100,
        wall_ms,
        waited_ms,
    }
}

fn dirty() -> HubDirty {
    HubDirty {
        generation: 1,
        previous_revision: 0,
        roster_revision: 1,
        operation: "write".into(),
        fence: 8,
        replicas: ["B".into(), "C".into()].into(),
    }
}

fn clean() -> HubClean {
    HubClean {
        receipts: ["B", "C"]
            .into_iter()
            .map(|replica| HubReceipt {
                generation: 1,
                revision: 1,
                roster_revision: 1,
                operation: "write".into(),
                fence: 8,
                digest: "b".repeat(64),
                replica: replica.into(),
            })
            .collect(),
    }
}

fn protected() -> ControlState {
    let mut s = initialized();
    assert!(matches!(
        apply(&mut s, 8, acquire("A", 1, 8, 0)),
        Response::PoolBrain { granted: true, .. }
    ));
    accept(&mut s, 9, HubCommand::Dirty { dirty: dirty() });
    s
}

fn prepare() -> HubCommand {
    HubCommand::Prepare {
        transfer: HubTransfer {
            generation: 1,
            roster_revision: 1,
            operation: "move".into(),
            source: "A".into(),
            target: "B".into(),
            pin: true,
        },
    }
}

fn commit() -> HubCommand {
    let mut roster = roster();
    roster.insert("A/goat".into(), "mapped".into());
    HubCommand::Commit {
        generation: 1,
        operation: "move".into(),
        digest: "b".repeat(64),
        roster,
        main: "A/goat".into(),
    }
}

#[test]
fn dirty_serializes_receipts_and_invalidates_older_completions() {
    let mut s = protected();
    accept(&mut s, 10, HubCommand::Dirty { dirty: dirty() });
    assert_eq!(hub(&s).revision, 1);
    reject(
        &mut s,
        11,
        HubCommand::Dirty {
            dirty: HubDirty {
                operation: "later".into(),
                ..dirty()
            },
        },
    );
    for field in 0..9 {
        let mut clean = clean();
        let r = &mut clean.receipts[0];
        match field {
            0 => r.generation += 1,
            1 => r.revision += 1,
            2 => r.roster_revision += 1,
            3 => r.operation.push('x'),
            4 => r.fence += 1,
            5 => r.digest = "c".repeat(64),
            6 => r.replica = "C".into(),
            7 => r.replica = "A".into(),
            _ => {
                clean.receipts.pop();
            }
        }
        reject(&mut s, 12 + field, HubCommand::Clean { clean });
    }
    let mut s = decode_snapshot(&encode_snapshot(&s)).unwrap();
    let mut reversed = clean();
    reversed.receipts.reverse();
    accept(&mut s, 21, HubCommand::Clean { clean: reversed });
    accept(&mut s, 22, HubCommand::Clean { clean: clean() });
    accept(
        &mut s,
        23,
        HubCommand::Dirty {
            dirty: HubDirty {
                previous_revision: 1,
                operation: "later".into(),
                ..dirty()
            },
        },
    );
    assert!(hub(&s).clean.is_none());
    reject(&mut s, 24, HubCommand::Clean { clean: clean() });
    accept(&mut s, 25, prepare());
    reject(&mut s, 120, commit());
}

#[test]
fn transfer_is_atomic_and_requires_install_and_fresh_lease() {
    let mut s = protected();
    accept(&mut s, 10, prepare());
    reject(&mut s, 11, acquire("A", 1, 11, 0));
    assert!(matches!(
        apply(
            &mut s,
            12,
            Command::PoolBrainCheck {
                machine: "A".into(),
                fence: 8,
                margin_ms: 0,
                wall_ms: 12
            }
        ),
        Response::PoolBrainFence { live: false, .. }
    ));
    accept(&mut s, 13, HubCommand::Clean { clean: clean() });
    reject(&mut s, 14, commit());
    s.apply_blank();
    apply(&mut s, 100, Command::TermStart { leaderless_ms: 1 });
    reject(&mut s, 109, commit());
    accept(&mut s, 201, commit());
    accept(&mut s, 202, commit());
    assert!(!hub(&s).ready());
    assert_eq!(hub(&s).generation, 2);
    assert_eq!(hub(&s).roster_revision, 2);
    assert_eq!(s.home.as_deref(), Some("B"));
    assert_eq!(s.pool_primary(), Some("B"));
    let m = s.pool.main.as_ref().unwrap();
    assert_eq!((&*m.machine, &*m.bot_id, m.fence), ("B", "mapped", 201));
    reject(&mut s, 203, acquire("B", 2, 203, 0));
    reject(
        &mut s,
        204,
        HubCommand::Abort {
            generation: 1,
            operation: "move".into(),
        },
    );
    let mut s = decode_snapshot(&encode_snapshot(&s)).unwrap();
    accept(
        &mut s,
        205,
        HubCommand::Installed {
            generation: 2,
            operation: "move".into(),
            digest: "b".repeat(64),
        },
    );
    assert!(hub(&s).ready());
    reject(&mut s, 206, acquire("A", 1, 206, 0));
    assert!(matches!(
        apply(&mut s, 207, acquire("B", 2, 207, 0)),
        Response::PoolBrain { granted: false, .. }
    ));
    assert!(
        matches!(apply(&mut s,307,acquire("B",2,307,100)),Response::PoolBrain{granted:true,lease} if lease.fence==307)
    );
    reject(&mut s, 308, HubCommand::Clean { clean: clean() });
}

#[test]
fn roster_rejects_stale_edits_spoofed_ids_and_raw_bypasses() {
    let mut s = initialized();
    reject(
        &mut s,
        8,
        Command::PoolPrimarySet {
            machine: Some("C".into()),
        },
    );
    reject(&mut s, 9, acquire("B", 2, 9, 0));
    reject(&mut s, 10, acquire("A", 2, 10, 0));
    reject(
        &mut s,
        11,
        HubCommand::Assign {
            generation: 1,
            digest: "d".repeat(64),
        },
    );
    let edit = |roster| HubCommand::Roster {
        generation: 1,
        roster_revision: 1,
        roster,
    };
    let mut bots = roster();
    bots.insert("A/extra".into(), "goat".into());
    reject(&mut s, 12, edit(bots));
    let mut bots = roster();
    bots.remove("A/member");
    accept(&mut s, 13, edit(bots));
    reject(&mut s, 14, edit(roster()));
    assert_eq!(hub(&s).roster_revision, 2);
}

#[test]
fn sealed_grant_is_consumed_or_cancelled_once() {
    let mut s = protected();
    let grant = HubGrant {
        generation: 1,
        operation: "move".into(),
        source: LineageId {
            n: 1,
            id: "00594135-0299-4909-8a8a-d643d8b1eea8".into(),
        },
        destination: s.lineage.clone(),
        machine: "B".into(),
        node: 2,
        digest: "e".repeat(64),
    };
    reject(
        &mut s,
        10,
        HubCommand::Grant {
            grant: HubGrant {
                node: 3,
                ..grant.clone()
            },
        },
    );
    accept(
        &mut s,
        11,
        HubCommand::Grant {
            grant: grant.clone(),
        },
    );
    accept(&mut s, 12, prepare());
    accept(&mut s, 13, HubCommand::Clean { clean: clean() });
    let mut cancelled = s.clone();
    accept(
        &mut cancelled,
        14,
        HubCommand::Abort {
            generation: 1,
            operation: "move".into(),
        },
    );
    assert!(hub(&cancelled).ready() && hub(&cancelled).grant.is_none());
    reject(
        &mut cancelled,
        15,
        HubCommand::Grant {
            grant: grant.clone(),
        },
    );
    reject(&mut s, 120, commit());
    accept(
        &mut s,
        121,
        HubCommand::Commit {
            generation: 1,
            operation: "move".into(),
            digest: grant.digest.clone(),
            roster: [("B/main".into(), "new-main".into())].into(),
            main: "B/main".into(),
        },
    );
    assert!(hub(&s).grant.is_none());
    reject(&mut s, 122, HubCommand::Grant { grant });
}

#[test]
fn committed_bindings_and_wraparound_are_never_reused() {
    let mut s = initialized();
    let reserve = |machine: &str| {
        ControlEntry::new(
            8,
            &HubCommand::Reserve {
                generation: 1,
                machine: machine.into(),
                candidate: u64::MAX,
            }
            .into(),
        )
        .from_lineage(s.lineage.clone())
    };
    let a = reserve("D");
    let b = reserve("E");
    let c = reserve("F");
    let members = [(1, "A", true), (u64::MAX, "X", false), (4, "Y", false)];
    for (index, entry) in [(8, &a), (9, &b), (10, &a)] {
        assert!(matches!(
            s.apply_with_members(index, entry, &members),
            Response::HubApplied { .. }
        ));
    }
    assert_eq!(hub(&s).reservations["D"], 5);
    assert_eq!(hub(&s).reservations["E"], 6);
    let before = s.clone();
    for invalid in [[(1, "F", true)], [(7, "A", true)]] {
        assert!(matches!(
            s.apply_with_members(11, &c, &invalid),
            Response::HubRefused { .. }
        ));
        assert_eq!(s, before);
    }
}

#[test]
fn record_rejects_wrong_format_manual_hub_and_corrupt_snapshot() {
    let mut s = initialized();
    let cmd = Command::from(HubCommand::Reserve {
        generation: 1,
        machine: "D".into(),
        candidate: 4,
    });
    let mut old = ControlEntry::new(8, &cmd);
    assert_eq!(old.v, 4);
    old.v = 3;
    assert_eq!(s.apply(8, &old), Response::Unsupported);
    let mut extra = ControlEntry::new(9, &cmd);
    extra.cmd["command"]["surprise"] = true.into();
    assert_eq!(s.apply(9, &extra), Response::Unsupported);
    let mut manual = ControlState::default();
    reject(&mut manual, 10, cmd);
    assert!(serde_json::to_value(&manual).unwrap().get("hub").is_none());
    assert_eq!(decode_snapshot(&encode_snapshot(&manual)).unwrap(), manual);
    let mut bad = s.clone();
    bad.hub.as_mut().unwrap().v = 2;
    assert!(decode_snapshot(&encode_snapshot(&bad)).is_err());
    s.hub.as_mut().unwrap().reservations.insert("B".into(), 1);
    assert!(decode_snapshot(&encode_snapshot(&s)).is_err());
}

#[test]
fn old_fence_cannot_seal_after_lease_recovery() {
    let mut s = protected();
    assert!(matches!(
        apply(&mut s, 110, acquire("A", 1, 110, 0)),
        Response::PoolBrain { granted: true, .. }
    ));
    reject(&mut s, 111, HubCommand::Clean { clean: clean() });
    accept(
        &mut s,
        112,
        HubCommand::Dirty {
            dirty: HubDirty {
                previous_revision: 1,
                fence: 110,
                ..dirty()
            },
        },
    );
    reject(&mut s, 113, HubCommand::Clean { clean: clean() });
    let mut sealed = clean();
    for r in &mut sealed.receipts {
        r.fence = 110;
        r.revision = 2;
    }
    accept(&mut s, 114, HubCommand::Clean { clean: sealed });
}

#[test]
fn budget_failure_keeps_the_whole_previous_roster() {
    let mut s = initialized();
    let mut i = 8;
    let spec_json = "x".repeat(MAX_INLINE_PAYLOAD_BYTES);
    while s.estimated_bytes() + MAX_INLINE_PAYLOAD_BYTES + 128 < MAX_STATE_BUDGET_BYTES {
        let r = apply(
            &mut s,
            i,
            Command::DesiredSet {
                key: i.to_string(),
                spec_json: spec_json.clone(),
                expected: None,
            },
        );
        assert!(matches!(r, Response::Desired { .. }));
        i += 1;
    }
    let mut bots = roster();
    for n in 0..18 {
        let id = format!("{n}{}", "b".repeat(2000));
        bots.insert(pool_member_key("A", &id), id);
    }
    let cmd = Command::from(HubCommand::Roster {
        generation: 1,
        roster_revision: 1,
        roster: bots,
    });
    let before = hub(&s).clone();
    assert!(matches!(apply(&mut s, i, cmd), Response::StateFull { .. }));
    assert_eq!(hub(&s), &before);
}

#[test]
fn unrelated_secondary_cannot_enter_roster_as_a_restore() {
    let mut s = initialized();
    let mut archive = roster();
    archive.remove("A/member");
    accept(
        &mut s,
        8,
        HubCommand::Roster {
            generation: 1,
            roster_revision: 1,
            roster: archive.clone(),
        },
    );
    assert_eq!(hub(&s).tombstones["A/member"], 2);
    archive.insert("B/unrelated".into(), "unrelated".into());
    reject(
        &mut s,
        9,
        HubCommand::Roster {
            generation: 1,
            roster_revision: 2,
            roster: archive,
        },
    );
    let mut s = decode_snapshot(&encode_snapshot(&s)).unwrap();
    accept(
        &mut s,
        10,
        HubCommand::Roster {
            generation: 1,
            roster_revision: 2,
            roster: roster(),
        },
    );
    assert_eq!(hub(&s).roster, roster());
    assert!(hub(&s).tombstones.is_empty());
}

#[test]
fn commit_compares_the_applied_voter_and_format_at_cutover() {
    let mut s = protected();
    accept(&mut s, 10, HubCommand::Clean { clean: clean() });
    accept(&mut s, 11, prepare());
    let entry = ControlEntry::new(120, &commit().into()).from_lineage(s.lineage.clone());
    let voters = [(1, "A", false), (2, "B", true)];
    assert!(matches!(
        s.apply_with_members(120, &entry, &voters),
        Response::HubRefused { .. }
    ));
    let response = apply(
        &mut s,
        121,
        Command::DesiredSet {
            key: entry_format_key(2),
            spec_json: "4".into(),
            expected: None,
        },
    );
    assert!(matches!(response, Response::Desired { .. }));
    for invalid in [
        [(1, "A", true), (2, "B", false)],
        [(1, "A", false), (3, "B", true)],
        [(1, "A", false), (2, "C", true)],
    ] {
        assert!(matches!(
            s.apply_with_members(122, &entry, &invalid),
            Response::HubRefused { .. }
        ));
        assert_eq!(hub(&s).owner, "A");
    }
    assert!(matches!(
        s.apply_with_members(123, &entry, &voters),
        Response::HubApplied { generation: 2, .. }
    ));
    assert_eq!(hub(&s).owner, "B");
}

#[test]
fn round_trip_does_not_revive_a_previous_owner_fence_or_generation() {
    let mut s = protected();
    accept(&mut s, 10, HubCommand::Clean { clean: clean() });
    accept(&mut s, 11, prepare());
    accept(&mut s, 110, commit());
    accept(
        &mut s,
        111,
        HubCommand::Installed {
            generation: 2,
            operation: "move".into(),
            digest: "b".repeat(64),
        },
    );
    apply(&mut s, 112, acquire("B", 2, 112, 0));
    apply(&mut s, 212, acquire("B", 2, 212, 100));
    let dirty = HubDirty {
        generation: 2,
        previous_revision: 1,
        roster_revision: 2,
        operation: "write2".into(),
        fence: 212,
        replicas: ["A".into()].into(),
    };
    accept(&mut s, 213, HubCommand::Dirty { dirty });
    let receipt = HubReceipt {
        generation: 2,
        revision: 2,
        roster_revision: 2,
        operation: "write2".into(),
        fence: 212,
        digest: "c".repeat(64),
        replica: "A".into(),
    };
    accept(
        &mut s,
        214,
        HubCommand::Clean {
            clean: HubClean {
                receipts: vec![receipt],
            },
        },
    );
    accept(
        &mut s,
        215,
        HubCommand::Prepare {
            transfer: HubTransfer {
                generation: 2,
                roster_revision: 2,
                operation: "back".into(),
                source: "B".into(),
                target: "A".into(),
                pin: true,
            },
        },
    );
    accept(
        &mut s,
        313,
        HubCommand::Commit {
            generation: 2,
            operation: "back".into(),
            digest: "c".repeat(64),
            main: "A/goat".into(),
            roster: roster(),
        },
    );
    accept(
        &mut s,
        314,
        HubCommand::Installed {
            generation: 3,
            operation: "back".into(),
            digest: "c".repeat(64),
        },
    );
    reject(&mut s, 315, commit());
    assert_eq!(hub(&s).generation, 3);
    assert_eq!(hub(&s).owner, "A");
    assert_eq!(s.pool.main.as_ref().unwrap().bot_id, "goat");
    assert!(matches!(
        apply(
            &mut s,
            316,
            Command::PoolBrainCheck {
                machine: "A".into(),
                fence: 8,
                margin_ms: 0,
                wall_ms: 316
            }
        ),
        Response::PoolBrainFence { live: false, .. }
    ));
}

#[test]
fn disconnected_replica_requires_new_revision_before_survivor_can_seal() {
    let mut s = protected();
    let mut survivor = clean();
    survivor.receipts.remove(0);
    reject(
        &mut s,
        10,
        HubCommand::Clean {
            clean: survivor.clone(),
        },
    );
    let replacement = HubDirty {
        previous_revision: 1,
        replicas: ["C".into()].into(),
        ..dirty()
    };
    accept(&mut s, 11, HubCommand::Dirty { dirty: replacement });
    assert_eq!(hub(&s).revision, 2);
    reject(&mut s, 12, HubCommand::Clean { clean: clean() });
    reject(
        &mut s,
        13,
        HubCommand::Clean {
            clean: survivor.clone(),
        },
    );
    survivor.receipts[0].revision = 2;
    survivor.receipts[0].digest = "c".repeat(64);
    let mut wrong = survivor.clone();
    wrong.receipts[0].replica = "B".into();
    reject(&mut s, 14, HubCommand::Clean { clean: wrong });
    accept(&mut s, 15, HubCommand::Clean { clean: survivor });
    let mut missing = s.clone();
    accept(&mut missing, 16, prepare());
    let mut cutover = commit();
    if let HubCommand::Commit { digest, .. } = &mut cutover {
        *digest = "c".repeat(64);
    }
    reject(&mut missing, 120, cutover.clone());
    let mut movement = prepare();
    if let HubCommand::Prepare { transfer } = &mut movement {
        transfer.target = "C".into();
    }
    accept(&mut s, 16, movement);
    accept(&mut s, 120, cutover);
    assert_eq!(hub(&s).owner, "C");
}

#[test]
fn disconnected_learner_leaves_only_the_sole_owner_voter_dirty_until_reseal() {
    let mut s = protected();
    accept(&mut s, 10, HubCommand::Clean { clean: clean() });
    let offline = HubDirty {
        previous_revision: 1,
        replicas: Default::default(),
        operation: "offline".into(),
        ..dirty()
    };
    let cmd = HubCommand::Dirty {
        dirty: offline.clone(),
    };
    let entry = ControlEntry::new(11, &cmd.into()).from_lineage(s.lineage.clone());
    for members in [
        &[(1, "A", true), (2, "B", true), (3, "C", true)][..],
        &[(1, "A", false), (2, "B", true)],
        &[(1, "A", true), (2, "B", true)],
        &[],
    ] {
        assert!(matches!(
            s.apply_with_members(11, &entry, members),
            Response::HubRefused { .. }
        ));
        assert!(hub(&s).clean.is_some());
    }
    let members = [(1, "A", true), (2, "B", false)];
    let response = s.apply_with_members(12, &entry, &members);
    assert!(
        matches!(response, Response::HubApplied { revision: 2, .. }),
        "{response:?}"
    );
    // A sole voting Hub owner with 2+ sleeping learners must also be allowed to record an
    // unprotected dirty revision when all standby learners are offline (#6394).
    let mut multi_learner = protected();
    accept(&mut multi_learner, 10, HubCommand::Clean { clean: clean() });
    let three_members_one_voter = [(1, "A", true), (2, "B", false), (3, "C", false)];
    let multi_resp = multi_learner.apply_with_members(12, &entry, &three_members_one_voter);
    assert!(
        matches!(multi_resp, Response::HubApplied { revision: 2, .. }),
        "sole voter with multiple learners should allow unprotected write: {multi_resp:?}"
    );
    assert!(matches!(
        s.apply_with_members(13, &entry, &members),
        Response::HubApplied { revision: 2, .. }
    ));
    let mut s = decode_snapshot(&encode_snapshot(&s)).unwrap();
    assert!(hub(&s).clean.is_none());
    reject(&mut s, 14, HubCommand::Clean { clean: clean() });
    reject(
        &mut s,
        15,
        HubCommand::Clean {
            clean: HubClean { receipts: vec![] },
        },
    );
    let mut stale = s.clone();
    reject(&mut stale, 16, prepare());
    reject(&mut stale, 120, commit());
    accept(
        &mut s,
        17,
        HubCommand::Dirty {
            dirty: HubDirty {
                previous_revision: 2,
                replicas: ["B".into()].into(),
                ..offline
            },
        },
    );
    let mut restored = clean();
    restored.receipts.truncate(1);
    restored.receipts[0].operation = "offline".into();
    restored.receipts[0].revision = 3;
    restored.receipts[0].digest = "d".repeat(64);
    accept(&mut s, 18, HubCommand::Clean { clean: restored });
    assert!(hub(&s).dirty.is_none());
}

#[test]
fn delayed_receipts_after_expiry_cannot_clean_an_unprepared_write() {
    let mut s = protected();
    let mut prepared = s.clone();
    accept(&mut prepared, 10, prepare());
    reject(&mut s, 110, HubCommand::Clean { clean: clean() });
    assert!(hub(&s).dirty.is_some());
    accept(&mut prepared, 110, HubCommand::Clean { clean: clean() });
    accept(&mut prepared, 111, commit());
}
