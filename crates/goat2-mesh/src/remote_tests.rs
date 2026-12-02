use super::*;
use goat2_contracts::{ThreadCard, ThreadId};

const CARD: &str = include_str!("../../goat2-contracts/tests/fixtures/thread_card/example.json");
const T: &str = "2026-11-30T00:00:00Z";

fn card(id: &str, remote_seq: u64) -> ThreadCard {
    let mut c: ThreadCard = serde_json::from_str(CARD).unwrap();
    c.id = ThreadId::new(id);
    c.card_seq = remote_seq;
    c.updated_at = T.into();
    c.last_activity_at = None;
    c
}

fn machine(node: &str) -> MachineRef {
    serde_json::from_value(serde_json::json!({"nodeId": node, "name": node})).unwrap()
}

fn hub() -> Arc<RemoteCards> {
    RemoteCards::new(NonZeroUsize::new(100).unwrap())
}

/// One live batch: the machine's cards, then its caught_up.
fn sync(feed: &mut Feed, cards: &[(&str, u64)]) {
    feed.apply(|p| {
        let mut out = Vec::new();
        for (id, seq) in cards {
            out.extend(p.changed(card(id, *seq)));
        }
        let top = cards.iter().map(|c| c.1).max().unwrap_or(0);
        out.extend(p.caught_up(Epoch::new("remote-1"), top));
        (out, ())
    });
}

fn ids(changes: &[CardChange]) -> Vec<String> {
    changes
        .iter()
        .map(|c| match c {
            CardChange::Changed(card) => format!("+{}@{}", card.id, card.card_seq),
            CardChange::Removed {
                thread_id,
                card_seq,
            } => format!("-{thread_id}@{card_seq}"),
        })
        .collect()
}

#[test]
fn one_batch_is_one_event_and_each_machine_keeps_its_own_order() {
    let hub = hub();
    let mut rx = hub.subscribe();
    let mut a = hub.attach(machine("a")).unwrap();
    let mut b = hub.attach(machine("b")).unwrap();
    sync(&mut a, &[("x", 1), ("y", 2)]);
    sync(&mut b, &[("x", 1)]);
    a.apply(|p| (p.changed(card("x", 3)), ()));
    b.apply(|p| (p.removed(ThreadId::new("x"), 2), ()));
    a.apply(|p| (p.changed(card("y", 4)), ()));
    let mut per: BTreeMap<String, Vec<String>> = BTreeMap::new();
    let mut events = 0;
    while let Ok(RemoteEvent::Changes {
        machine, changes, ..
    }) = rx.try_recv()
    {
        events += 1;
        per.entry(machine.node_id.clone())
            .or_default()
            .extend(ids(&changes));
    }
    assert_eq!(events, 5, "one event per applied batch");
    assert_eq!(per["a"], ["+x@1", "+y@2", "+x@3", "+y@4"]);
    assert_eq!(per["b"], ["+x@1", "-x@2"]);
}

#[test]
fn an_answer_catches_up_each_machine_by_range_and_resets_only_an_unservable_one() {
    let hub = hub();
    let mut a = hub.attach(machine("a")).unwrap();
    let mut b = hub.attach(machine("b")).unwrap();
    sync(&mut a, &[("x", 1), ("y", 2)]);
    sync(&mut b, &[("z", 1)]);
    let first = hub.answer(None);
    assert_eq!(first.machines.len(), 2);
    assert!(first.machines.iter().all(|m| m.reset.is_none() && m.synced));
    let cursor: Vec<RemoteCardCursor> = first.machines.iter().map(|m| m.cursor.clone()).collect();
    a.apply(|p| (p.changed(card("y", 3)), ()));
    let mut stale = cursor.clone();
    stale[1].epoch = Epoch::new("an older generation");
    let again = hub.answer(Some(&stale));
    assert_eq!(again.machines[0].reset, None);
    assert_eq!(
        ids(&again.machines[0].changes),
        ["+y@3"],
        "only what changed after the entry"
    );
    assert_eq!(again.machines[1].reset, Some(ResetReason::EpochChanged));
    assert_eq!(
        ids(&again.machines[1].changes),
        ["+z@1"],
        "every card after a reset"
    );
    let mut ahead = cursor.clone();
    ahead[0].card_seq = 99;
    assert_eq!(
        hub.answer(Some(&ahead)).machines[0].reset,
        Some(ResetReason::InvalidCursor)
    );
    // a cursor without an entry for a machine: that machine's reset, then every card (lane C (b))
    let only_b = vec![cursor[1].clone()];
    let fresh = hub.answer(Some(&only_b));
    assert_eq!(fresh.machines[0].reset, Some(ResetReason::EpochChanged));
    assert_eq!(ids(&fresh.machines[0].changes).len(), 2);
    assert_eq!(
        hub.answer(None).machines[0].reset,
        None,
        "cursorless: never a reset"
    );
}

#[test]
fn a_machine_that_leaves_is_announced_once_and_answered_as_gone() {
    let hub = hub();
    let mut a = hub.attach(machine("a")).unwrap();
    sync(&mut a, &[("x", 1)]);
    let cursor: Vec<RemoteCardCursor> = hub
        .answer(None)
        .machines
        .iter()
        .map(|m| m.cursor.clone())
        .collect();
    let mut rx = hub.subscribe();
    drop(a);
    assert!(
        matches!(rx.try_recv(), Ok(RemoteEvent::Left { machine, .. }) if machine.node_id == "a")
    );
    assert!(rx.try_recv().is_err());
    let answer = hub.answer(Some(&cursor));
    assert!(answer.machines.is_empty());
    assert_eq!(answer.gone.len(), 1);
    assert_eq!(
        (answer.gone[0].0.name.as_str(), &answer.gone[0].1),
        ("a", &cursor[0].epoch),
        "the machine that left, under the generation the entry named"
    );
    // rejoining starts a new generation, so the old entry cannot be served
    let _a = hub.attach(machine("a")).unwrap();
    assert_eq!(
        hub.answer(Some(&cursor)).machines[0].reset,
        Some(ResetReason::EpochChanged)
    );
}

#[test]
fn synced_and_reachable_are_reported_once_per_change() {
    let hub = hub();
    let mut a = hub.attach(machine("a")).unwrap();
    let mut rx = hub.subscribe();
    assert!(!hub.answer(None).machines[0].synced);
    a.set_reachable(false);
    a.set_reachable(false);
    assert!(matches!(
        rx.try_recv(),
        Ok(RemoteEvent::Reachable {
            reachable: false,
            ..
        })
    ));
    assert!(rx.try_recv().is_err(), "an unchanged state sends nothing");
    // an empty machine syncing is still an event: a waiting subscription stops waiting for it
    sync(&mut a, &[]);
    assert!(
        matches!(rx.try_recv(), Ok(RemoteEvent::Changes { synced: true, ref changes, .. }) if changes.is_empty())
    );
    assert_eq!(
        hub.counters()[0],
        MachineCounters {
            node_id: "a".into(),
            held: 0,
            omitted: 0,
            replays: 0,
            seq: 0,
            synced: true,
            reachable: false
        }
    );
}

#[test]
fn a_machine_attaches_once_and_at_most_max_remote_machines_do() {
    assert_eq!(MAX_REMOTE_MACHINES, goat2_contracts::MAX_CURSOR_REMOTES);
    let hub = hub();
    let _a = hub.attach(machine("a")).unwrap();
    assert_eq!(hub.attach(machine("a")).err(), Some(AttachError::Attached));
    let more: Vec<Feed> = (1..MAX_REMOTE_MACHINES)
        .map(|i| hub.attach(machine(&format!("m{i:03}"))).unwrap())
        .collect();
    assert_eq!(hub.attach(machine("full")).err(), Some(AttachError::Full));

    // A full 256-machine CardCursor serializes and deserializes cleanly under goat2-contracts.
    let remotes: Vec<RemoteCardCursor> = hub
        .answer(None)
        .machines
        .into_iter()
        .map(|m| m.cursor)
        .collect();
    assert_eq!(remotes.len(), MAX_REMOTE_MACHINES);
    let cursor = goat2_contracts::CardCursor {
        epoch: Epoch::new("local-epoch"),
        card_seq: 1,
        remotes,
    };
    let wire = serde_json::to_vec(&cursor).expect("256-machine CardCursor serializes");
    let decoded: goat2_contracts::CardCursor =
        serde_json::from_slice(&wire).expect("256-machine CardCursor deserializes");
    assert_eq!(decoded, cursor);

    drop(more);
    assert!(hub.attach(machine("full")).is_ok());
}

#[test]
fn truncated_lists_only_machines_with_cards_left_out() {
    assert_eq!(
        truncated([("a", 0), ("b", 3)]),
        [RemoteCardsTruncated {
            node_id: "b".into(),
            omitted_cards: 3
        }]
    );
}

/// Review of 25fac5f8ee1, P2 3: a batch that only changes how many cards are left out is still an event.
#[test]
fn a_change_in_left_out_cards_alone_is_published() {
    let hub = RemoteCards::new(NonZeroUsize::new(1).unwrap());
    let mut a = hub.attach(machine("a")).unwrap();
    a.apply(|p| {
        let mut newer = card("x", 1);
        newer.updated_at = "2026-11-30T00:00:02Z".into();
        let mut out = p.changed(newer);
        out.extend(p.changed(card("y", 2)));
        out.extend(p.caught_up(Epoch::new("remote-1"), 2));
        (out, ())
    });
    assert_eq!(hub.counters()[0].omitted, 1);
    let mut rx = hub.subscribe();
    a.apply(|p| (p.removed(ThreadId::new("y"), 3), ()));
    assert!(
        matches!(rx.try_recv(), Ok(RemoteEvent::Changes { omitted: 0, ref changes, .. }) if changes.is_empty())
    );
}

#[test]
fn thousand_machines_2000_hot_card_cap_and_o1_gone_churn() {
    assert_eq!(MAX_HOT_CARDS, 2_000);
    assert_eq!(MAX_FLEET_MACHINES, 1_024);
    let hub = RemoteCards::with_machine_cap(
        NonZeroUsize::new(MAX_HOT_CARDS).unwrap(),
        MAX_FLEET_MACHINES,
    );
    assert_eq!(hub.machine_cap(), MAX_FLEET_MACHINES);

    // Attach 1,000 remote machines cleanly.
    let mut feeds: Vec<Feed> = (0..1_000usize)
        .map(|i| {
            hub.attach(MachineRef {
                node_id: format!("node-{i:04}"),
                name: format!("Host {i:04}"),
            })
            .expect("attach")
        })
        .collect();

    // Push 2,100 cards into machine 0: cap enforces MAX_HOT_CARDS (2,000) held and 100 omitted.
    feeds[0].apply(|p| {
        let mut out = Vec::new();
        for i in 0..2_100u64 {
            let mut c = card(&format!("t-{i:04}"), i + 1);
            c.updated_at = format!(
                "2026-11-30T{:02}:{:02}:{:02}Z",
                (i / 3600) % 24,
                (i / 60) % 60,
                i % 60
            );
            out.extend(p.changed(c));
        }
        out.extend(p.caught_up(Epoch::new("remote-e1"), 2_100));
        (out, ())
    });
    let first_counter = hub.counters().into_iter().next().unwrap();
    assert_eq!(first_counter.held, MAX_HOT_CARDS);
    assert_eq!(first_counter.omitted, 100);

    // Snapshot cursors across all 1,000 machines (sorted by node_id).
    let initial = hub.answer(None);
    assert_eq!(initial.machines.len(), 1_000);
    let cursors: Vec<RemoteCardCursor> =
        initial.machines.iter().map(|m| m.cursor.clone()).collect();

    // Detach all 1,000 machines (exercises O(1) LeftHistory::record), then resolve all 1,000 gone
    // cursors in O(N) instead of O(N^2), verifying every departed machine preserves its display name.
    drop(feeds);
    let after_churn = hub.answer(Some(&cursors));
    assert!(after_churn.machines.is_empty());
    assert_eq!(after_churn.gone.len(), 1_000);
    assert_eq!(after_churn.gone[0].0.name, "Host 0000");
    assert_eq!(after_churn.gone[999].0.name, "Host 0999");

    // Repeated detach churn on the same node stays bounded and keeps latest display name.
    for round in 0..20usize {
        let f = hub
            .attach(MachineRef {
                node_id: "flapper".into(),
                name: format!("Flapper v{round}"),
            })
            .expect("attach flapper");
        drop(f);
    }
    let flapper_cursor = vec![RemoteCardCursor {
        node_id: "flapper".into(),
        epoch: Epoch::new("e"),
        card_seq: 1,
    }];
    let resolved = hub.answer(Some(&flapper_cursor));
    assert_eq!(resolved.gone.len(), 1);
    assert_eq!(resolved.gone[0].0.name, "Flapper v19");
}
