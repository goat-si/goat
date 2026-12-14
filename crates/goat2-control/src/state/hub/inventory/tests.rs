use super::*;

#[test]
fn inventory_batch_without_grant_is_refused() {
    let mut state = ControlState {
        lineage: LineageId {
            n: 1,
            id: "fleet".into(),
        },
        ..Default::default()
    };
    let entry = ControlEntry {
        v: 4,
        at_ms: 1,
        origin: Some(state.lineage.clone()),
        cmd: serde_json::json!({"type":"hub","command":{
            "type":"importBatch", "v":1, "generation":1, "operation":"move",
            "digest":"a".repeat(64), "index":0, "data":"{}"
        }}),
    };
    assert!(matches!(
        state.apply(1, &entry),
        Response::HubRefused { .. }
    ));
}
fn apply(state: &mut ControlState, index: u64, cmd: impl Into<Command>) -> Response {
    state.apply(
        index,
        &ControlEntry::new(index, &cmd.into()).from_lineage(state.lineage.clone()),
    )
}

fn accept(state: &mut ControlState, index: u64, cmd: HubCommand) {
    let r = apply(state, index, cmd);
    assert!(matches!(r, Response::HubApplied { .. }), "{r:?}");
    assert_eq!(state.estimated_bytes(), state.recompute_estimated_bytes());
}

fn solo(machine: &str) -> ControlState {
    let mut s = ControlState {
        lineage: LineageId {
            n: 1,
            id: format!("cluster-{machine}"),
        },
        ..Default::default()
    };
    apply(
        &mut s,
        1,
        Command::SetHome {
            machine: machine.into(),
        },
    );
    apply(
        &mut s,
        2,
        Command::PoolMainClaim {
            machine: machine.into(),
            node: 1,
            bot_id: "main".into(),
        },
    );
    accept(
        &mut s,
        3,
        HubCommand::Initialize {
            owner: machine.into(),
            node: 1,
            roster: [(format!("{machine}/main"), "main".into())].into(),
        },
    );
    s
}

fn resolve(key: &str) -> Command {
    Command::PlacementResolve {
        owner_key: key.into(),
        target: "runner".into(),
        payload_json: "{}".into(),
    }
}

fn fixture() -> (ControlState, HubInventory, HubGrant) {
    let mut b = solo("B");
    for n in 1..=10 {
        let firing_id = format!("req-{n}");
        apply(
            &mut b,
            n * 2 + 4,
            Command::ScheduleFire {
                task_id: "task".into(),
                occurrence: format!("2026-01-{n:02}T00:00:00.000Z"),
                firing_id: firing_id.clone(),
            },
        );
        apply(
            &mut b,
            n * 2 + 5,
            Command::ScheduleReceipt {
                firing_id,
                dispatch: Dispatch::Accepted,
            },
        );
    }
    apply(&mut b, 26, resolve("task"));
    apply(
        &mut b,
        27,
        Command::DesiredSet {
            key: "task".into(),
            spec_json: "{}".into(),
            expected: None,
        },
    );
    apply(
        &mut b,
        28,
        Command::DesiredSet {
            key: entry_format_key(1),
            spec_json: "4".into(),
            expected: None,
        },
    );
    apply(
        &mut b,
        29,
        Command::InboxPut {
            item_id: "report".into(),
            kind: "ask".into(),
            machine: "runner".into(),
            thread_id: Some("thread".into()),
        },
    );
    apply(
        &mut b,
        30,
        Command::InboxPut {
            item_id: "old".into(),
            kind: "ask".into(),
            machine: "runner".into(),
            thread_id: None,
        },
    );
    apply(
        &mut b,
        31,
        Command::InboxRemove {
            item_id: "old".into(),
        },
    );
    let mut s = solo("A");
    accept(
        &mut s,
        4,
        HubCommand::Assign {
            generation: 1,
            digest: "a".repeat(64),
        },
    );
    accept(
        &mut s,
        5,
        HubCommand::Reserve {
            generation: 1,
            machine: "B".into(),
            candidate: 2,
        },
    );
    apply(
        &mut s,
        6,
        Command::PoolBrainAcquire {
            machine: "A".into(),
            node: 1,
            ttl_ms: 100,
            wall_ms: 6,
            waited_ms: 0,
        },
    );
    accept(
        &mut s,
        7,
        HubCommand::Dirty {
            dirty: HubDirty {
                generation: 1,
                previous_revision: 0,
                roster_revision: 1,
                operation: "copy".into(),
                fence: 6,
                replicas: ["B".into()].into(),
            },
        },
    );
    accept(
        &mut s,
        8,
        HubCommand::Clean {
            clean: HubClean {
                receipts: vec![HubReceipt {
                    generation: 1,
                    revision: 1,
                    roster_revision: 1,
                    operation: "copy".into(),
                    fence: 6,
                    digest: "c".repeat(64),
                    replica: "B".into(),
                }],
            },
        },
    );
    apply(
        &mut s,
        9,
        Command::ScheduleFire {
            task_id: "task".into(),
            occurrence: "2026-01-01T00:00:00.000Z".into(),
            firing_id: "req-10".into(),
        },
    );
    apply(
        &mut s,
        10,
        Command::InboxPut {
            item_id: "report".into(),
            kind: "keep".into(),
            machine: "A".into(),
            thread_id: None,
        },
    );
    let inventory = b.export_hub_inventory().unwrap();
    let grant = HubGrant {
        generation: 1,
        operation: "move".into(),
        source: b.lineage,
        destination: s.lineage.clone(),
        machine: "B".into(),
        node: 2,
        digest: inventory.grant_digest(&"d".repeat(64)).unwrap(),
    };
    (s, inventory, grant)
}

fn prepare() -> HubCommand {
    HubCommand::Prepare {
        transfer: HubTransfer {
            generation: 1,
            roster_revision: 1,
            operation: "move".into(),
            source: "A".into(),
            target: "B".into(),
            pin: false,
        },
    }
}

fn commit(g: &HubGrant) -> HubCommand {
    HubCommand::Commit {
        generation: 1,
        operation: "move".into(),
        digest: g.digest.clone(),
        roster: [("B/main".into(), "new".into())].into(),
        main: "B/main".into(),
    }
}

#[test]
fn inventory_cutover_replays_after_snapshot_and_holds_unknowns() {
    let (mut s, inventory, grant) = fixture();
    let seal = "d".repeat(64);
    s.check_hub_import(&grant, &inventory, &seal).unwrap();
    let cmds = inventory.import_commands(&grant, &seal).unwrap();
    accept(&mut s, 11, cmds[0].clone());
    reject(&mut s, prepare());
    reject(&mut s, commit(&grant));
    assert!(matches!(
        apply(&mut s, 11, resolve(&inventory.mapped_id("task"))),
        Response::HubRefused { .. }
    ));
    for cmd in &cmds {
        accept(&mut s, 12, cmd.clone());
    }
    let mut s = decode_snapshot(&encode_snapshot(&s)).unwrap();
    for cmd in &cmds {
        accept(&mut s, 13, cmd.clone());
    }
    let task = inventory.mapped_id("task");
    assert!(!s.schedules.contains_key(&task) && s.placements.is_empty() && s.inbox.len() == 1);
    let mut aborted = s.clone();
    accept(
        &mut aborted,
        14,
        HubCommand::Abort {
            generation: 1,
            operation: "move".into(),
        },
    );
    assert!(matches!(
        apply(&mut aborted, 15, cmds[0].clone()),
        Response::HubRefused { .. }
    ));
    assert!(aborted.placements.is_empty());
    accept(&mut s, 14, prepare());
    accept(&mut s, 120, commit(&grant));
    accept(&mut s, 121, commit(&grant));
    assert_eq!(s.schedules["task"][0].firing_id, "req-10");
    assert_eq!(
        s.schedules[&task][0].firing_id,
        inventory.mapped_id("req-10")
    );
    assert_eq!(s.schedules[&task][0].fence, 120);
    assert_eq!(s.schedules[&task][0].dispatch, Dispatch::Accepted);
    assert_eq!(s.fired_through[&task], "2026-01-03T00:00:00.000Z");
    assert_eq!(s.placements[&task].next_attempt, 1);
    assert_eq!(s.placements[&task].attempts[0].fence, 120);
    assert_eq!(s.desired[&task].generation, 120);
    assert_eq!(s.desired.len(), 1);
    assert_eq!(s.inbox["report"].seq, 1);
    assert_eq!(s.inbox[&inventory.mapped_id("report")].seq, 2);
    assert_eq!(s.inbox_next_seq, 3);
    assert!(s.leases.is_empty());
    accept(
        &mut s,
        122,
        HubCommand::Installed {
            generation: 2,
            operation: "move".into(),
            digest: grant.digest.clone(),
        },
    );
    assert!(matches!(
        apply(&mut s, 123, resolve(&task)),
        Response::HubRefused { .. }
    ));
    assert!(matches!(
        apply(
            &mut s,
            124,
            Command::ScheduleFire {
                task_id: task,
                occurrence: "2026-01-01T00:00:00.000Z".into(),
                firing_id: "late".into()
            }
        ),
        Response::OccurrencePassed { .. }
    ));
    assert_eq!(decode_snapshot(&encode_snapshot(&s)).unwrap(), s);
}

fn reject(s: &mut ControlState, cmd: HubCommand) {
    let before = s.clone();
    let r = apply(s, s.clock_ms, cmd);
    assert!(matches!(r, Response::HubRefused { .. }), "{r:?}");
    assert_eq!(s, &before);
}

#[test]
fn batches_are_ordered_bounded_and_authenticated_across_restart() {
    let (mut s, mut inv, mut grant) = fixture();
    let seal = "d".repeat(64);
    inv.desired
        .insert("large".into(), format!("\"{}\"", "한".repeat(20000)));
    grant.digest = inv.grant_digest(&seal).unwrap();
    let cmds = inv.import_commands(&grant, &seal).unwrap();
    assert!(cmds.len() >= 3);
    for cmd in &cmds {
        let entry =
            ControlEntry::new(u64::MAX, &cmd.clone().into()).from_lineage(s.lineage.clone());
        assert!(serde_json::to_vec(&entry).unwrap().len() <= MAX_ENTRY_BYTES);
    }
    let mut forged = grant.clone();
    forged.source.id = "elsewhere".into();
    assert!(inv.import_commands(&forged, &seal).is_err());
    assert!(inv.import_commands(&grant, &"b".repeat(64)).is_err());
    let mut bad = cmds[0].clone();
    let HubCommand::ImportBegin { hashes, .. } = &mut bad else {
        panic!()
    };
    hashes.swap(0, 1);
    reject(&mut s, bad);
    accept(&mut s, 11, cmds[0].clone());
    reject(
        &mut s,
        HubCommand::Grant {
            grant: grant.clone(),
        },
    );
    reject(&mut s, cmds[2].clone());
    for n in 0..6 {
        let mut bad = cmds[1].clone();
        let HubCommand::ImportBatch {
            v,
            generation,
            operation,
            digest,
            index,
            data,
        } = &mut bad
        else {
            panic!()
        };
        match n {
            0 => *v = 2,
            1 => *generation = 2,
            2 => operation.push('x'),
            3 => *digest = "c".repeat(64),
            4 => *index = u32::MAX,
            _ => data.push('x'),
        }
        reject(&mut s, bad);
    }
    accept(&mut s, 12, cmds[1].clone());
    let mut restored = decode_snapshot(&encode_snapshot(&s)).unwrap();
    s.hub.as_mut().unwrap().import.as_mut().unwrap().chunks[0].push('!');
    assert!(decode_snapshot(&encode_snapshot(&s)).is_err());
    restored.check_hub_import(&grant, &inv, &seal).unwrap();
    for cmd in cmds {
        accept(&mut restored, 13, cmd);
    }
    accept(&mut restored, 14, prepare());
    let mut wrong = commit(&grant);
    let HubCommand::Commit { roster, .. } = &mut wrong else {
        panic!()
    };
    roster.insert("B/extra".into(), "other".into());
    restored.clock_ms = 120;
    reject(&mut restored, wrong);
    accept(&mut restored, 121, commit(&grant));
    assert_eq!(
        restored.desired[&inv.mapped_id("large")].spec_json,
        inv.desired["large"]
    );
}

#[test]
fn same_namespace_unions_receipts_and_preserves_greater_counters() {
    let (mut s, mut inv, _) = fixture();
    let mut h = s.hub.take().unwrap();
    s.merge_inventory(&inv, &mut h, 120).unwrap();
    let key = inv.mapped_id("task");
    let mut next = inv.clone();
    next.placements.get_mut("task").unwrap().next_attempt = 7;
    next.fired_through
        .insert("task".into(), "2026-01-04T00:00:00.000Z".into());
    next.schedules.get_mut("task").unwrap().push(Receipt {
        firing_id: "new-request".into(),
        occurrence: "2026-01-11T00:00:00.000Z".into(),
        dispatch: Dispatch::Unknown,
    });
    s.merge_inventory(&next, &mut h, 121).unwrap();
    s.merge_inventory(&inv, &mut h, 122).unwrap();
    assert_eq!(s.placements[&key].next_attempt, 7);
    assert_eq!(s.placements[&key].attempts.len(), 1);
    assert_eq!(s.fired_through[&key], "2026-01-04T00:00:00.000Z");
    assert_eq!(s.inbox_next_seq, 3);
    assert_eq!(s.schedules[&key].len(), 8);
    assert_eq!(s.schedules[&key][0].dispatch, Dispatch::Unknown);
    inv.schedules.get_mut("task").unwrap()[0].dispatch = Dispatch::Failed;
    assert!(s.merge_inventory(&inv, &mut h, 123).is_err());
}

#[test]
fn budget_and_occupied_namespace_refuse_before_retirement() {
    let (mut s, mut inv, mut g) = fixture();
    let seal = "d".repeat(64);
    let mut occupied = s.clone();
    apply(&mut occupied, 11, resolve(&inv.mapped_id("task")));
    assert!(occupied.check_hub_import(&g, &inv, &seal).is_err());
    let wire = serde_json::to_string(&inv).unwrap();
    for field in [
        "fence",
        "issuedAtMs",
        "clockMs",
        "generation",
        "pool/",
        "control/format/",
        "lease",
    ] {
        assert!(!wire.contains(field));
    }
    inv.v = 2;
    assert!(inv.grant_digest(&seal).is_err());
    inv.v = 1;
    inv.desired.insert("control/hub".into(), "{}".into());
    assert!(inv.grant_digest(&seal).is_err());
    inv.desired.remove("control/hub");
    inv.inbox_next_seq = u64::MAX - 1;
    g.digest = inv.grant_digest(&seal).unwrap();
    assert!(s.check_hub_import(&g, &inv, &seal).is_err());
    inv.inbox_next_seq = 2;
    g.digest = inv.grant_digest(&seal).unwrap();
    let slack = MAX_STATE_BUDGET_BYTES - s.estimated_bytes() - 512;
    for (i, len) in (0..slack).step_by(MAX_INLINE_PAYLOAD_BYTES).enumerate() {
        let key = format!("filler{i}");
        let size = (slack - len)
            .min(MAX_INLINE_PAYLOAD_BYTES)
            .saturating_sub(desired_bytes(&key, ""));
        s.desired.insert(
            key,
            Desired {
                spec_json: "a".repeat(size),
                generation: 1,
            },
        );
    }
    s.cached_bytes.clear();
    assert!(s.estimated_bytes() < MAX_STATE_BUDGET_BYTES);
    assert!(s.check_hub_import(&g, &inv, &seal).is_err());
    assert!(s.hub.unwrap().grant.is_none());
}

#[test]
fn inventory_rejects_embedded_authority_and_foreign_bot_definitions() {
    let (_, mut inv, _) = fixture();
    let seal = "d".repeat(64);
    for spec in [
        r#"{"botId":"outside"}"#,
        r#"{"job":{"fence":123}}"#,
        r#"{"permit":"stale"}"#,
    ] {
        inv.desired.insert("task".into(), spec.into());
        assert!(inv.grant_digest(&seal).is_err());
    }
    inv.desired.clear();
    inv.placements.get_mut("task").unwrap().attempts[0].payload_json =
        r#"{"lease":{"ttlMs":100}}"#.into();
    assert!(inv.grant_digest(&seal).is_err());
}

#[test]
fn desired_references_and_reserved_capacity_follow_the_committed_namespace() {
    let (mut s, mut inv, mut g) = fixture();
    let seal = "d".repeat(64);
    inv.desired.insert(
        "task".into(),
        r#"{"taskId":"task","requestId":"req-10","label":"task","botId":"main"}"#.into(),
    );
    for i in 1..100 {
        inv.fired_through
            .insert(format!("pruned-{i}"), "2026-01-04T00:00:00.000Z".into());
    }
    g.digest = inv.grant_digest(&seal).unwrap();
    for cmd in inv.import_commands(&g, &seal).unwrap() {
        accept(&mut s, 11, cmd);
    }
    let stage = s.hub.as_ref().unwrap().import.as_ref().unwrap();
    assert!(stage.reserve > 0);
    accept(&mut s, 12, prepare());
    accept(&mut s, 120, commit(&g));
    let json: serde_json::Value =
        serde_json::from_str(&s.desired[&inv.mapped_id("task")].spec_json).unwrap();
    assert_eq!(json["taskId"], inv.mapped_id("task"));
    assert_eq!(json["requestId"], inv.mapped_id("req-10"));
    assert_eq!(json["label"], "task");
    assert_eq!(json["botId"], "new");
    assert_eq!(
        s.fired_through[&inv.mapped_id("pruned-99")],
        "2026-01-04T00:00:00.000Z"
    );
}

#[test]
fn imported_counters_cannot_wrap_on_the_next_allocation() {
    let (mut s, mut inv, mut g) = fixture();
    let seal = "d".repeat(64);
    inv.inbox_next_seq = u64::MAX - 2;
    let placement = inv.placements.get_mut("task").unwrap();
    placement.next_attempt = u64::MAX - 1;
    placement.attempts[0].attempt = u64::MAX - 1;
    placement.attempts[0].state = AttemptState::NotStarted;
    g.digest = inv.grant_digest(&seal).unwrap();
    for cmd in inv.import_commands(&g, &seal).unwrap() {
        accept(&mut s, 11, cmd);
    }
    accept(&mut s, 12, prepare());
    accept(&mut s, 120, commit(&g));
    accept(
        &mut s,
        121,
        HubCommand::Installed {
            generation: 2,
            operation: g.operation,
            digest: g.digest,
        },
    );
    let put = |id: &str| Command::InboxPut {
        item_id: id.into(),
        kind: "ask".into(),
        machine: "B".into(),
        thread_id: None,
    };
    assert_eq!(
        apply(&mut s, 122, put("last")),
        Response::InboxSeq { seq: u64::MAX }
    );
    assert!(matches!(
        apply(&mut s, 123, put("overflow")),
        Response::HubRefused { .. }
    ));
    let key = inv.mapped_id("task");
    assert!(matches!(
        apply(&mut s, 124, resolve(&key)),
        Response::Placement(Resolved::Created { .. })
    ));
    apply(
        &mut s,
        125,
        Command::PlacementNotStarted {
            owner_key: key.clone(),
            attempt: u64::MAX,
            thread_id: None,
        },
    );
    assert!(matches!(
        apply(&mut s, 126, resolve(&key)),
        Response::HubRefused { .. }
    ));
}

#[test]
fn only_record_owned_archive_references_move_into_the_import_namespace() {
    let (_, inventory, _) = fixture();
    assert_eq!(
        inventory.schedule_reference("task"),
        Some(inventory.mapped_id("task"))
    );
    assert_eq!(
        inventory.placement_reference("task"),
        Some(inventory.mapped_id("task"))
    );
    assert_eq!(inventory.placement_reference("local-only"), None);
    assert_eq!(inventory.schedule_reference("local-only"), None);
}
