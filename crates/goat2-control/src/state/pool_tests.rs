//! The Pool registry: main compare-and-set, member imports and names, entry formats and
//! snapshots written before the Pool existed.

use super::*;

fn claim(bot_id: &str, machine: &str) -> ControlEntry {
    claim_as(bot_id, machine, 1)
}

fn claim_as(bot_id: &str, machine: &str, node: u64) -> ControlEntry {
    ControlEntry::new(
        1_000,
        &Command::PoolMainClaim {
            bot_id: bot_id.into(),
            machine: machine.into(),
            node,
        },
    )
}

fn desired(key: String, spec: &str) -> ControlEntry {
    ControlEntry::new(
        1,
        &Command::DesiredSet {
            key,
            spec_json: spec.into(),
            expected: None,
        },
    )
}

fn import(machine: &str, label: &str, bot_id: &str, name: &str) -> ControlEntry {
    ControlEntry::new(
        2_000,
        &Command::PoolMemberImport {
            machine: machine.into(),
            machine_label: label.into(),
            bot_id: bot_id.into(),
            name: name.into(),
        },
    )
}

fn named(r: Response) -> (String, bool) {
    match r {
        Response::PoolMember { name, created, .. } => (name, created),
        other => panic!("not a member answer: {other:?}"),
    }
}

#[test]
fn the_first_main_claim_wins_and_every_later_one_gets_the_winner() {
    let mut s = ControlState::default();
    assert_eq!(
        s.apply(4, &claim("goat", "m-home")),
        Response::PoolMain {
            bot_id: "goat".into(),
            machine: "m-home".into(),
            fence: 4,
            won: true,
        }
    );
    // Another machine's claim (its main bot has the same local id) loses to the winner.
    assert_eq!(
        s.apply(5, &claim("goat", "m-studio")),
        Response::PoolMain {
            bot_id: "goat".into(),
            machine: "m-home".into(),
            fence: 4,
            won: false,
        }
    );
    // The winner's retry after a crash is still won, under the first token.
    assert_eq!(
        s.apply(6, &claim("goat", "m-home")),
        Response::PoolMain {
            bot_id: "goat".into(),
            machine: "m-home".into(),
            fence: 4,
            won: true,
        }
    );
    let main = s.pool.main.clone().unwrap();
    assert_eq!((main.machine.as_str(), main.fence), ("m-home", 4));
    assert_eq!(main.claimed_at_ms, 1_000);
}

#[test]
fn replicas_applying_the_same_racing_claims_agree() {
    // Two machines' claims commit in some order; every voter applies that order.
    let entries = [
        claim("goat", "m-a"),
        claim("goat", "m-b"),
        claim("goat", "m-a"),
    ];
    let mut a = ControlState::default();
    let mut b = ControlState::default();
    let ra: Vec<_> = entries
        .iter()
        .enumerate()
        .map(|(i, e)| a.apply(i as u64 + 1, e))
        .collect();
    let rb: Vec<_> = entries
        .iter()
        .enumerate()
        .map(|(i, e)| b.apply(i as u64 + 1, e))
        .collect();
    assert_eq!(ra, rb);
    assert_eq!(a, b);
    let won = ra
        .iter()
        .filter(|r| matches!(r, Response::PoolMain { machine, won: true, .. } if machine == "m-b"))
        .count();
    assert_eq!(won, 0, "the second machine never wins");
}

#[test]
fn a_member_is_imported_once_and_a_taken_name_gets_one_machine_suffix() {
    let mut s = ControlState::default();
    assert_eq!(
        named(s.apply(1, &import("m-home", "home", "bot-1", "Ops"))),
        ("Ops".into(), true)
    );
    assert_eq!(
        named(s.apply(2, &import("m-studio", "studio", "bot-1", "Ops"))),
        ("Ops (studio)".into(), true)
    );
    // A retry gets the first answer back and adds nothing.
    assert_eq!(
        named(s.apply(3, &import("m-studio", "studio", "bot-1", "Ops"))),
        ("Ops (studio)".into(), false)
    );
    // A bot the machine already renamed is not suffixed again ...
    assert_eq!(
        named(s.apply(4, &import("m-studio", "studio", "bot-2", "Ops (studio)"))),
        ("Ops (studio 2)".into(), true)
    );
    assert_eq!(
        named(s.apply(5, &import("m-studio", "studio", "bot-3", "ops"))),
        ("ops (studio 3)".into(), true)
    );
    // ... and keeps its own name when nobody shows it.
    assert_eq!(
        named(s.apply(6, &import("m-lab", "lab", "bot-9", "Docs (lab)"))),
        ("Docs (lab)".into(), true)
    );
    assert_eq!(
        named(s.apply(7, &import("m-lab", "lab", "bot-8", "Docs (lab)"))),
        ("Docs (lab 2)".into(), true)
    );
    assert_eq!(s.pool.members.len(), 6);
    let stored = &s.pool.members[&pool_member_key("m-studio", "bot-2")];
    assert_eq!(stored.source_name, "Ops (studio)");
    assert_eq!(stored.machine_label, "studio");
    assert_eq!(stored.fence, 4);
    let names: std::collections::BTreeSet<_> = s
        .pool
        .members
        .values()
        .map(|m| m.name.to_ascii_lowercase())
        .collect();
    assert_eq!(names.len(), 6, "names are unique: {names:?}");
}

#[test]
fn display_names_never_nest_a_suffix() {
    let mut members = BTreeMap::new();
    for (i, name) in ["Ops", "Ops (studio)", "Ops (studio 2)"].iter().enumerate() {
        members.insert(
            format!("k{i}"),
            PoolMember {
                bot_id: format!("b{i}"),
                machine: "m".into(),
                machine_label: "studio".into(),
                source_name: (*name).into(),
                name: (*name).into(),
                fence: 1,
                imported_at_ms: 0,
            },
        );
    }
    for name in ["Ops", "Ops (studio)", "Ops (studio 2)", "ops (STUDIO)"] {
        let want = if name.starts_with('o') {
            "ops (studio 3)"
        } else {
            "Ops (studio 3)"
        };
        assert_eq!(pool_display_name(&members, name, "studio"), want, "{name}");
    }
    // A name nobody shows is kept as the person wrote it; the Pool adds no suffix to it.
    assert_eq!(
        pool_display_name(&members, "Ops (studio) (studio)", "studio"),
        "Ops (studio) (studio)"
    );
    // Another machine's label is part of the name, not a suffix to strip.
    assert_eq!(
        pool_display_name(&members, "Ops (lab)", "studio"),
        "Ops (lab)"
    );
    assert_eq!(
        pool_display_name(&members, " (studio)", "studio"),
        "(studio)"
    );
}

#[test]
fn bad_or_oversized_pool_fields_change_nothing() {
    let mut s = ControlState::default();
    for entry in [
        claim("", "m"),
        claim("goat", " "),
        claim("a/b", "m"),
        claim("..", "m"),
        import("m", "lab", "bot", ""),
        import("m", "lab", "x\\y", "Ops"),
    ] {
        assert_eq!(
            s.apply(1, &entry),
            Response::PoolRefused {
                reason: PoolRefusal::BadField
            }
        );
    }
    let long = "x".repeat(MAX_METADATA_STRING_BYTES + 1);
    assert!(matches!(
        s.apply(2, &claim(&long, "m")),
        Response::PayloadTooLarge { .. }
    ));
    assert!(matches!(
        s.apply(3, &import("m", "lab", "bot", &long)),
        Response::PayloadTooLarge { .. }
    ));
    assert_eq!(s.pool, PoolBots::default());
}

#[test]
fn pool_commands_are_format_2_and_the_rest_stay_format_1() {
    assert_eq!(claim("goat", "m").v, POOL_ENTRY_VERSION);
    assert_eq!(import("m", "l", "b", "n").v, POOL_ENTRY_VERSION);
    assert_eq!(
        ControlEntry::new(
            1,
            &Command::SetHome {
                machine: "m".into()
            }
        )
        .v,
        1
    );
    // Format 3 (the brain) came after the Pool's format 2.
    assert_eq!(POOL_BRAIN_ENTRY_VERSION, 3);
    assert_eq!(ENTRY_VERSION, HUB_ENTRY_VERSION);

    // A Pool command in a format-1 entry is not applied: a format-1 build would not apply it.
    let mut s = ControlState::default();
    let mut old = claim("goat", "m");
    old.v = 1;
    assert_eq!(old.command(), None);
    assert_eq!(s.apply(1, &old), Response::Unsupported);
    assert_eq!(s.pool, PoolBots::default());

    // A format-1 build reads a Pool entry as a newer one: v above its version, so nothing.
    let wire = serde_json::to_value(claim("goat", "m")).unwrap();
    assert_eq!(wire["v"], 2);
    assert_eq!(wire["cmd"]["type"], "poolMainClaim");
}

#[test]
fn records_and_snapshots_from_before_the_pool_read_as_an_empty_pool() {
    // A state as a build before the Pool wrote it (no `pool` key).
    let old = serde_json::json!({
        "clockMs": 7,
        "termStartPending": false,
        "home": "m-home",
        "leases": {"bot:main": {"holder": "m-home", "fence": 3, "ttlMs": 15000, "expiresAtMs": 15007}},
        "placements": {},
        "desired": {},
        "schedules": {},
        "firedThrough": {},
        "inbox": {},
        "inboxNextSeq": 0,
        "lineage": {"n": 1, "id": ""}
    });
    let s: ControlState = serde_json::from_value(old.clone()).unwrap();
    assert_eq!(s.pool, PoolBots::default());
    assert_eq!(s.home.as_deref(), Some("m-home"));
    // It encodes exactly as before: no `pool` key while the Pool is empty.
    assert_eq!(serde_json::to_value(&s).unwrap(), {
        let mut v = old.clone();
        v["recoveredFrom"] = serde_json::Value::Null;
        v
    });
    // A legacy JSON v1 snapshot and a binary v2 one of it decode the same.
    let legacy = serde_json::to_vec(&serde_json::json!({"v": 1, "state": old})).unwrap();
    assert_eq!(decode_snapshot(&legacy).unwrap(), s);
    assert_eq!(decode_snapshot(&encode_snapshot(&s)).unwrap(), s);

    // A state with a Pool round-trips through a snapshot, its budget included.
    let mut s = s;
    s.apply(10, &claim("goat", "m-home"));
    s.apply(11, &import("m-home", "home", "bot-1", "Ops"));
    let back = decode_snapshot(&encode_snapshot(&s)).unwrap();
    assert_eq!(back, s);
    assert_eq!(back.estimated_bytes(), s.estimated_bytes());
}

#[test]
fn pool_entries_count_against_the_state_budget() {
    let mut s = ControlState::default();
    let empty = s.estimated_bytes();
    s.apply(1, &claim("goat", "m-home"));
    s.apply(2, &import("m-home", "home", "bot-1", "Ops"));
    assert!(s.estimated_bytes() > empty);
    assert!(s.estimated_bytes() >= serde_json::to_vec(&s).unwrap().len());

    // A full record refuses a new import and keeps what it has.
    let mut full = ControlState::default();
    let big = "x".repeat(60 * 1024);
    let mut i = 0;
    while !matches!(
        full.apply(
            i + 1,
            &ControlEntry::new(
                1,
                &Command::DesiredSet {
                    key: format!("k{i}"),
                    spec_json: big.clone(),
                    expected: None,
                },
            ),
        ),
        Response::StateFull { .. }
    ) {
        i += 1;
    }
    let name = "n".repeat(MAX_METADATA_STRING_BYTES);
    let refused = loop {
        i += 1;
        let before = full.clone();
        match full.apply(i, &import("m", "l", &format!("b{i}"), &name)) {
            Response::StateFull { .. } => break before,
            Response::PoolMember { created: true, .. } => {}
            other => panic!("unexpected: {other:?}"),
        }
    };
    assert_eq!(full, refused);
    assert!(full.estimated_bytes() <= MAX_STATE_BUDGET_BYTES);
}

#[test]
fn a_node_s_entry_format_is_read_from_the_record() {
    let mut s = ControlState::default();
    assert_eq!(
        s.entry_format_of(3),
        1,
        "a node that recorded nothing reads format 1"
    );
    let set = |spec: &str, expected| {
        ControlEntry::new(
            1,
            &Command::DesiredSet {
                key: entry_format_key(3),
                spec_json: spec.into(),
                expected,
            },
        )
    };
    // Recorded with a format-1 command, so every build applies it alike.
    assert_eq!(set("2", None).v, 1);
    let Response::Desired { generation } = s.apply(5, &set("2", None)) else {
        panic!("not recorded")
    };
    assert_eq!(s.entry_format_of(3), 2);
    assert_eq!(s.entry_format_of(4), 1);
    s.apply(6, &set("junk", Some(generation)));
    assert_eq!(s.entry_format_of(3), 1);
}

#[test]
fn while_the_slot_is_empty_only_the_founder_may_claim_until_it_says_it_holds_no_main() {
    let mut s = ControlState::default();
    // Recorded with format-1 commands, so every build applies them alike.
    assert_eq!(desired(POOL_FOUNDER_KEY.into(), "1").v, 1);
    assert_eq!(desired(pool_no_main_key(1), "1").v, 1);
    s.apply(1, &desired(POOL_FOUNDER_KEY.into(), "1"));
    assert_eq!(s.pool_founder(), Some(1));

    // A machine that joined claims first: it waits, nothing is decided.
    assert_eq!(
        s.apply(2, &claim_as("goat", "m-joiner", 2)),
        Response::PoolMainWait { founder: 1 }
    );
    assert_eq!(s.pool.main, None);
    // The founder claims later and wins; the joiner then loses to it.
    assert!(matches!(
        s.apply(3, &claim_as("goat", "m-founder", 1)),
        Response::PoolMain { won: true, .. }
    ));
    assert!(matches!(
        s.apply(4, &claim_as("goat", "m-joiner", 2)),
        Response::PoolMain { won: false, ref machine, .. } if machine == "m-founder"
    ));

    // A founder that holds no main bot (a worker) lets the first other claim win.
    let mut s = ControlState::default();
    s.apply(1, &desired(POOL_FOUNDER_KEY.into(), "1"));
    s.apply(2, &desired(pool_no_main_key(1), "1"));
    assert!(matches!(
        s.apply(3, &claim_as("goat", "m-joiner", 2)),
        Response::PoolMain { won: true, .. }
    ));

    // A record with no founder (voters that formed it together): the first claim wins.
    let mut s = ControlState::default();
    assert!(matches!(
        s.apply(1, &claim_as("goat", "m-any", 7)),
        Response::PoolMain { won: true, .. }
    ));
}
