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
fn hydrated_detached_machine_resumes_and_counts_towards_cap() {
    let hub = RemoteCards::with_machine_cap(NonZeroUsize::new(10).unwrap(), 1);
    hub.hydrate_detached(machine("a"), Epoch::new("source"), 9, vec![card("x", 3)])
        .unwrap();
    let before = hub.answer(None);
    assert!(!before.machines[0].reachable);
    assert!(before.machines[0].synced);
    assert_eq!(ids(&before.machines[0].changes), ["+x@1"]);
    let mut feed = hub.attach(machine("a")).unwrap();
    assert_eq!(
        feed.apply(|p| (vec![], p.resume_from())),
        Some((Epoch::new("source"), 9))
    );
    assert!(hub.detach("a"));
    let _b = hub.attach(machine("b")).unwrap();
    assert_eq!(hub.answer(None).machines[0].machine.node_id, "b");
}

#[test]
fn mirror_only_emits_committed_source_frames_and_explicit_lifecycle() {
    #[derive(Default)]
    struct Sink(Mutex<Vec<MirrorChange>>);
    impl CardMirror for Sink {
        fn enqueue(&self, op: MirrorChange) {
            self.0.lock().unwrap().push(op);
        }
    }
    let sink = Arc::new(Sink::default());
    let hub = RemoteCards::with_mirror(NonZeroUsize::new(10).unwrap(), 10, Some(sink.clone()));
    let mut feed = hub.attach(machine("a")).unwrap();
    feed.apply(|p| {
        p.begin_replay();
        (p.changed(card("x", 5)), ())
    });
    assert!(sink.0.lock().unwrap().is_empty());
    feed.apply(|p| (p.caught_up(Epoch::new("source"), 6), ()));
    feed.apply(|p| (p.changed(card("x", 5)), ()));
    let mut refresh = card("x", 5);
    refresh.title = "refreshed".into();
    feed.apply(|p| (p.changed(refresh), ()));
    feed.apply(|p| (p.changed(card("x", 9)), ()));
    feed.apply(|p| (p.removed(ThreadId::new("x"), 10), ()));
    feed.apply(|p| {
        p.reset(Epoch::new("announced"));
        let changes = p.changed(card("rejected", 11));
        (changes, ())
    });
    feed.apply(|p| (p.caught_up(Epoch::new("different"), 11), ()));
    feed.apply(|p| (p.changed(card("rejected", 12)), ()));
    assert!(hub.detach("a"));
    hub.purge_mirror("a");
    let ops = sink.0.lock().unwrap();
    assert_eq!(ops.len(), 6);
    assert!(
        matches!(&ops[0], MirrorChange::Snapshot { seq: 6, cards, .. } if cards[0].card_seq == 5)
    );
    assert!(
        matches!(&ops[1], MirrorChange::Delta { seq: 6, cards, .. } if cards[0].card_seq == 5 && cards[0].title == "refreshed")
    );
    assert!(matches!(&ops[2], MirrorChange::Delta { seq: 9, cards, .. } if cards[0].card_seq == 9));
    assert!(
        matches!(&ops[3], MirrorChange::Delta { seq: 10, removals, .. } if removals[0].1 == 10)
    );
    assert!(matches!(&ops[4], MirrorChange::Detached { .. }));
    assert!(matches!(&ops[5], MirrorChange::Purge { .. }));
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
            reachable: false,
            attached: true,
        }
    );
}

/// The completed card the machine sends as its `i`th, at remote seq `i`.
fn completed(i: u64) -> ThreadCard {
    let mut c = card(&format!("done-{i}"), i);
    c.status = goat2_contracts::ThreadStatus::Idle;
    c.latest_run_outcome = Some(goat2_contracts::LatestRunOutcome::Completed);
    c
}

/// P0-B: a link this host's policy closes (LRU, WORK_GRACE, summary) is Detached. The machine keeps its cards,
/// generation and remote cursor, subscribers see it unreachable (never Left), the closed feed can neither write nor
/// purge, and the next attach resumes the same projection.
#[test]
fn a_detached_machine_keeps_its_cards_and_cursor_and_resumes_without_a_reset() {
    let hub = hub();
    let mut a = hub.attach(machine("a")).unwrap();
    sync(&mut a, &[("x", 1), ("y", 2)]);
    let before = hub.answer(None).machines[0].clone();
    let mut rx = hub.subscribe();
    assert!(hub.detach("a"));
    assert!(!hub.detach("a"), "already detached");
    assert!(matches!(
        rx.try_recv(),
        Ok(RemoteEvent::Reachable { reachable: false, ref node_id }) if node_id == "a"
    ));
    assert!(rx.try_recv().is_err(), "no Left, no change");
    // the closed link's late write lands nowhere; its late drop does not purge
    a.apply(|p| (p.changed(card("late", 9)), ()));
    drop(a);
    assert!(rx.try_recv().is_err(), "a stale feed's drop is not a Left");
    let held = hub.answer(None).machines[0].clone();
    assert_eq!(
        (held.cursor.clone(), held.changes.len()),
        (before.cursor.clone(), 2)
    );
    assert!(!held.reachable);
    assert!(!hub.counters()[0].attached);

    // reattach: same generation, the link resumes from the saved remote cursor, a subscriber's cursor is a delta
    let mut again = hub.attach(machine("a")).unwrap();
    assert_eq!(hub.attach(machine("a")).err(), Some(AttachError::Attached));
    let resume = again.apply(|p| (Vec::new(), p.resume_from()));
    assert_eq!(resume, Some((Epoch::new("remote-1"), 2)));
    again.apply(|p| (p.changed(card("z", 3)), ()));
    let delta = hub.answer(Some(std::slice::from_ref(&before.cursor)));
    assert_eq!(delta.machines[0].reset, None);
    assert_eq!(ids(&delta.machines[0].changes), ["+z@3"]);
    assert!(delta.gone.is_empty());
}

/// Left stays the purge: forget drops a detached machine too, with its one scoped reset event.
#[test]
fn forget_purges_attached_and_detached_machines_with_one_left() {
    let hub = hub();
    let mut a = hub.attach(machine("a")).unwrap();
    let mut b = hub.attach(machine("b")).unwrap();
    sync(&mut a, &[("x", 1)]);
    sync(&mut b, &[("x", 1)]);
    hub.detach("a");
    let mut rx = hub.subscribe();
    assert!(hub.forget("a"));
    assert!(hub.forget("b"));
    assert!(!hub.forget("a"));
    let left: Vec<String> = std::iter::from_fn(|| rx.try_recv().ok())
        .filter_map(|e| match e {
            RemoteEvent::Left { machine, .. } => Some(machine.node_id.clone()),
            _ => None,
        })
        .collect();
    assert_eq!(left, ["a", "b"]);
    drop((a, b));
    assert!(rx.try_recv().is_err(), "the dropped feeds own nothing");
    assert!(hub.answer(None).machines.is_empty());
}

/// Detached machines count against the machine cap; a full hub lets the one detached longest ago leave, and never
/// an attached one.
#[test]
fn a_full_hub_evicts_the_longest_detached_machine_and_never_an_attached_one() {
    let hub = RemoteCards::with_machine_cap(NonZeroUsize::new(10).unwrap(), 3);
    let _a = hub.attach(machine("a")).unwrap();
    let _b = hub.attach(machine("b")).unwrap();
    let _c = hub.attach(machine("c")).unwrap();
    assert_eq!(hub.attach(machine("d")).err(), Some(AttachError::Full));
    hub.detach("c");
    hub.detach("b");
    let mut rx = hub.subscribe();
    let _d = hub.attach(machine("d")).unwrap();
    assert!(
        matches!(rx.try_recv(), Ok(RemoteEvent::Left { machine, .. }) if machine.node_id == "c")
    );
    let nodes: Vec<String> = hub.counters().into_iter().map(|c| c.node_id).collect();
    assert_eq!(nodes, ["a", "b", "d"]);
}

/// P0-B acceptance: 1,000 synthetic attach / LRU-evict / WORK_GRACE-expire cycles. Each cycle the machine
/// finishes one more thread, then its link is closed by policy (alternating: detach before the old feed's drop, and
/// the old feed dropping only after the next attach). 0 completed cards lost, 0 Left events (the only source of a
/// machine-scoped `cards_reset` on a subscription), one generation throughout, and a subscriber's first cursor
/// still catches up as a delta.
#[test]
fn thousand_detach_cycles_lose_no_completed_card_and_publish_no_left() {
    const CYCLES: u64 = 1_000;
    let hub = RemoteCards::new(NonZeroUsize::new(2_000).unwrap());
    let mut rx = hub.subscribe();
    let mut feed = hub.attach(machine("worker")).unwrap();
    feed.apply(|p| (p.caught_up(Epoch::new("remote-1"), 0), ()));
    let first = hub.answer(None).machines[0].cursor.clone();
    let generation = first.epoch.clone();
    let mut stale: Option<Feed> = None;
    let (mut lefts, mut changes) = (0u64, 0u64);
    for i in 1..=CYCLES {
        // the link reopens from where the last one stopped
        let resume = feed.apply(|p| (Vec::new(), p.resume_from()));
        assert_eq!(resume, Some((Epoch::new("remote-1"), i - 1)), "cycle {i}");
        feed.apply(|p| {
            let mut out = p.changed(completed(i));
            out.extend(p.caught_up(Epoch::new("remote-1"), i));
            (out, ())
        });
        // LRU eviction on even cycles, WORK_GRACE expiry on odd ones: both are a detach
        assert!(hub.detach("worker"), "cycle {i}");
        if i % 2 == 0 {
            drop(feed);
        } else {
            stale = Some(feed);
        }
        feed = hub.attach(machine("worker")).unwrap();
        // the previous link's task is torn down late, after the new attach
        if let Some(mut old) = stale.take() {
            old.apply(|p| (p.changed(card("ghost", 999_999)), ()));
            drop(old);
        }
        while let Ok(event) = rx.try_recv() {
            match event {
                RemoteEvent::Left { .. } => lefts += 1,
                RemoteEvent::Changes { .. } => changes += 1,
                RemoteEvent::Watched { .. } => panic!("nothing is watched here"),
                RemoteEvent::Reachable { .. } => {}
            }
        }
    }
    assert_eq!(lefts, 0, "no spurious Left (machine-scoped cards_reset)");
    assert_eq!(
        changes,
        CYCLES + 1,
        "the first sync, then one change event per completed card"
    );
    let answer = hub.answer(Some(std::slice::from_ref(&first)));
    let held = &answer.machines[0];
    assert_eq!(held.cursor.epoch, generation, "one projection generation");
    assert_eq!(
        held.reset, None,
        "the first cursor still catches up as a delta"
    );
    let mut got: Vec<String> = held
        .changes
        .iter()
        .map(|c| match c {
            CardChange::Changed(card) => card.id.to_string(),
            CardChange::Removed { thread_id, .. } => format!("-{thread_id}"),
        })
        .collect();
    got.sort();
    let mut want: Vec<String> = (1..=CYCLES).map(|i| format!("done-{i}")).collect();
    want.sort();
    assert_eq!(
        got, want,
        "0 completed cards lost, no ghost from a stale feed"
    );
    assert_eq!(hub.counters()[0].held, CYCLES as usize);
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

/// Review r1 P1 2: a feed publishes before it lets the hub lock go, so a detach + reattach + write racing an old
/// feed's write can never publish its newer seq before the old one (a subscriber would skip the older change).
#[test]
fn events_go_out_in_change_order_across_a_detach_and_reattach() {
    // One round does not always notice a publish that comes after the lock.
    (0..200).for_each(|_| race_a_write_with_a_detach_and_reattach());
}

fn race_a_write_with_a_detach_and_reattach() {
    let hub = hub();
    let mut old = hub.attach(machine("a")).unwrap();
    sync(&mut old, &[("x", 1)]);
    let mut rx = hub.subscribe();
    let mut racer = None;
    old.apply(|p| {
        // The old feed holds the hub lock here. It goes on when the racer is trying to get it.
        let (trying_tx, trying) = std::sync::mpsc::channel();
        let hub = hub.clone();
        racer = Some(std::thread::spawn(move || {
            assert!(hub.machines.try_lock().is_err());
            trying_tx.send(()).unwrap();
            // Looking at the queue all the time holds a late publish up, so that it is noticed here.
            while hub.machines.try_lock().is_err() {
                let _ = hub.events.is_empty();
            }
            assert!(!hub.events.is_empty(), "published before the lock is free");
            hub.detach("a");
            let mut new = hub.attach(machine("a")).unwrap();
            new.apply(|p| (p.changed(card("z", 3)), ()));
            new
        }));
        trying.recv().unwrap();
        (p.changed(card("y", 2)), ())
    });
    let _new = racer.unwrap().join().unwrap();
    let mut seqs = Vec::new();
    while let Ok(event) = rx.try_recv() {
        if let RemoteEvent::Changes { seq, .. } = event {
            seqs.push(seq);
        }
    }
    let mut sorted = seqs.clone();
    sorted.sort();
    assert_eq!(seqs, sorted, "published in change order");
    assert_eq!(seqs.len(), 2);
}

#[test]
fn hundred_machines_20k_threads_inbox_fan_in_is_complete_and_silent_on_quiet_churn() {
    let hub = RemoteCards::new(NonZeroUsize::new(1_500).unwrap());
    let mut feeds = Vec::with_capacity(100);
    for m in 1..=100usize {
        let node = format!("node-{m:03}");
        let mut feed = hub.attach(machine(&node)).unwrap();
        feed.apply(|p| {
            let mut out = Vec::new();
            for t in 0..200usize {
                let mut c = card(&format!("m{m:03}-t{t:04}"), (t + 1) as u64);
                c.updated_at = format!(
                    "2026-12-18T{:02}:{:02}:{:02}Z",
                    (t / 60) % 24,
                    t % 60,
                    m % 60
                );
                // 50 concurrent needs_you items spread across machines #2, #4, ..., #100
                // (plus swap #96 -> #95 so machine #95 and #100 are explicitly covered).
                if t == 199 && (m % 2 == 0 || m == 95) && m != 96 {
                    c.status = goat2_contracts::ThreadStatus::NeedsYou;
                    c.needs_you = Some(goat2_contracts::NeedsYou {
                        kind: goat2_contracts::RequestKind::Approval,
                        summary: format!("Approve on {node}"),
                        request_id: None,
                    });
                    c.needs_you_at = Some(c.updated_at.clone());
                    c.open_asks = 1;
                }
                out.extend(p.changed(c));
            }
            out.extend(p.caught_up(Epoch::new(format!("ep-{m}")), 200));
            (out, ())
        });
        feeds.push(feed);
    }

    let mut inbox_rx = hub.watch_inbox();
    let _ = *inbox_rx.borrow_and_update();

    let snap = hub.inbox_snapshot();
    assert_eq!(snap.len(), 50, "all 50 machines with needs_you appear");
    let nodes: Vec<&str> = snap.iter().map(|m| m.machine.node_id.as_str()).collect();
    assert!(nodes.contains(&"node-095"), "machine #95 must be present");
    assert!(nodes.contains(&"node-100"), "machine #100 must be present");

    // Quiet card churn across all 100 machines must NOT wake `watch_inbox`.
    for (idx, feed) in feeds.iter_mut().enumerate() {
        let m = idx + 1;
        let quiet = card(&format!("m{m:03}-quiet-live"), 201);
        feed.apply(|p| (p.changed(quiet), ()));
    }
    assert!(
        !inbox_rx.has_changed().unwrap(),
        "quiet churn across 100 machines must not wake watch_inbox"
    );

    // Adding a new needs_you on machine #1 immediately wakes `watch_inbox`.
    let mut urgent = card("m001-urgent", 202);
    urgent.status = goat2_contracts::ThreadStatus::NeedsYou;
    urgent.needs_you = Some(goat2_contracts::NeedsYou {
        kind: goat2_contracts::RequestKind::Decision,
        summary: "Urgent decision on node-001".into(),
        request_id: None,
    });
    feeds[0].apply(|p| (p.changed(urgent), ()));
    assert!(
        inbox_rx.has_changed().unwrap(),
        "new needs_you must wake watch_inbox"
    );
    assert_eq!(hub.inbox_snapshot().len(), 51);

    // Scoped visit_cards on machine #100 touches ONLY machine #100's 201 cards.
    let mut visited_m100 = 0usize;
    hub.visit_cards(Some("node-100"), |m, _| {
        assert_eq!(m.node_id, "node-100");
        visited_m100 += 1;
    });
    assert_eq!(visited_m100, 201);

    // Full visit_cards sees all 20,101 cards across 100 machines.
    let mut total_visited = 0usize;
    hub.visit_cards(None, |_, _| total_visited += 1);
    assert_eq!(total_visited, 100 * 201 + 1);
}
