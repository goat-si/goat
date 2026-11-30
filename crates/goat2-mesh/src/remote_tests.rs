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
fn a_machine_attaches_once_and_at_most_256_do() {
    let hub = hub();
    let _a = hub.attach(machine("a")).unwrap();
    assert_eq!(hub.attach(machine("a")).err(), Some(AttachError::Attached));
    let more: Vec<Feed> = (1..MAX_REMOTE_MACHINES)
        .map(|i| hub.attach(machine(&format!("m{i}"))).unwrap())
        .collect();
    assert_eq!(hub.attach(machine("full")).err(), Some(AttachError::Full));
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
