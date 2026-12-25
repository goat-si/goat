use super::*;

const CARD: &str = include_str!("../../goat2-contracts/tests/fixtures/thread_card/example.json");

fn card(id: &str, remote_seq: u64, title: &str, at: &str) -> ThreadCard {
    let mut c: ThreadCard = serde_json::from_str(CARD).unwrap();
    c.id = ThreadId::new(id);
    c.card_seq = remote_seq;
    c.title = title.into();
    c.updated_at = at.into();
    c.last_activity_at = None;
    c
}

fn machine() -> MachineRef {
    serde_json::from_value(serde_json::json!({"nodeId":"m1","name":"Mac"})).unwrap()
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

const T: &str = "2026-11-30T00:00:00Z";

fn live(p: &mut MachineCards, cards: &[(&str, u64)]) {
    for (id, seq) in cards {
        p.changed(card(id, *seq, "t", T));
    }
    p.caught_up(
        Epoch::new("remote-1"),
        cards.iter().map(|c| c.1).max().unwrap_or(0),
    );
}

#[test]
fn cards_are_renumbered_tagged_with_their_machine_and_caught_up_by_range() {
    let mut p = MachineCards::new(machine(), cap(100));
    live(&mut p, &[("a", 10), ("b", 11), ("c", 12)]);
    assert_eq!(p.seq(), 3);
    assert!(p.cards().iter().all(|c| c.machine == Some(machine())));
    let g = p.generation().clone();
    // a stale or repeated card of the machine changes nothing (a same-seq card with other content is a C5-3
    // replace: a_same_seq_republish_replaces_the_held_card)
    assert!(p.changed(card("a", 9, "old", T)).is_empty());
    assert!(p.changed(card("a", 10, "t", T)).is_empty());
    assert_eq!(ids(&p.changed(card("b", 20, "b2", T))), ["+b@4"]);
    assert_eq!(ids(&p.removed(ThreadId::new("a"), 21)), ["-a@5"]);
    assert_eq!(ids(&p.catch_up(&g, 3).unwrap()), ["+b@4", "-a@5"]);
    assert_eq!(ids(&p.catch_up(&g, 0).unwrap()), ["+c@3", "+b@4", "-a@5"]);
    assert!(p.catch_up(&g, 5).unwrap().is_empty());
    assert_eq!(
        p.resume_from(),
        Some((Epoch::new("remote-1"), 12)),
        "the last caught_up cursor, never the newest live seq"
    );
}

#[test]
fn a_machine_that_changed_epoch_replays_and_only_the_differences_go_out() {
    let mut p = MachineCards::new(machine(), cap(100));
    live(&mut p, &[("a", 10), ("b", 11), ("c", 12)]);
    let g = p.generation().clone();
    // the machine's store restarted its seqs under a new epoch
    p.reset(Epoch::new("remote-2"));
    assert!(p.changed(card("a", 1, "t", T)).is_empty());
    assert!(p.changed(card("b", 2, "b changed", T)).is_empty());
    assert!(p.changed(card("d", 3, "t", T)).is_empty());
    let out = p.caught_up(Epoch::new("remote-2"), 3);
    assert_eq!(ids(&out), ["-c@4", "+b@5", "+d@6"]);
    // still one generation: a client at seq 3 catches up by range, no reset
    assert_eq!(ids(&p.catch_up(&g, 3).unwrap()), ["-c@4", "+b@5", "+d@6"]);
    assert_eq!(p.resume_from(), Some((Epoch::new("remote-2"), 3)));
    // the new epoch's order holds from now on
    assert!(p.changed(card("a", 1, "t", T)).is_empty());
    assert_eq!(ids(&p.changed(card("a", 4, "a2", T))), ["+a@7"]);
}

#[test]
fn another_generation_a_cursor_ahead_or_one_older_than_the_kept_removals_is_unservable() {
    let mut p = MachineCards::new(machine(), cap(100_000));
    live(&mut p, &[("a", 1)]);
    let g = p.generation().clone();
    assert_eq!(p.catch_up(&Epoch::new("other"), 0), Err(Unservable));
    assert_eq!(p.catch_up(&g, 99), Err(Unservable));
    for i in 0..=MAX_REMOVALS as u64 {
        let id = format!("t{i}");
        p.changed(card(&id, 10 + 2 * i, "t", T));
        p.removed(ThreadId::new(id), 11 + 2 * i);
    }
    assert_eq!(
        p.catch_up(&g, 0),
        Err(Unservable),
        "the oldest removals were dropped"
    );
    let recent = p.seq() - 10;
    assert!(p.catch_up(&g, recent).is_ok());
}

#[test]
fn over_the_cap_the_least_recently_active_card_gives_way_and_is_counted() {
    let mut p = MachineCards::new(machine(), cap(2));
    p.changed(card("old", 1, "t", "2026-11-01T00:00:00Z"));
    p.changed(card("mid", 2, "t", "2026-11-15T00:00:00Z"));
    assert_eq!(
        ids(&p.changed(card("new", 3, "t", "2026-11-30T00:00:00Z"))),
        ["-old@3", "+new@4"]
    );
    assert_eq!((p.len(), p.omitted()), (2, 1));
    // a card older than everything held stays out
    assert!(
        p.changed(card("ancient", 4, "t", "2026-01-01T00:00:00Z"))
            .is_empty()
    );
    assert_eq!(p.omitted(), 2);
    // the machine removing an omitted thread uncounts it
    p.removed(ThreadId::new("ancient"), 5);
    assert_eq!(p.omitted(), 1);
}

#[test]
fn ten_thousand_cards_with_five_percent_churn_catch_up_exactly_the_changed_ones() {
    let mut p = MachineCards::new(machine(), cap(20_000));
    for i in 0..10_000u64 {
        p.changed(card(&format!("t{i:05}"), i + 1, "t", T));
    }
    let (g, cursor) = (p.generation().clone(), p.seq());
    for i in (0..10_000u64).step_by(20) {
        p.changed(card(&format!("t{i:05}"), 20_000 + i, "changed", T));
    }
    let out = p.catch_up(&g, cursor).unwrap();
    assert_eq!(out.len(), 500);
    assert!(
        out.iter()
            .all(|c| matches!(c, CardChange::Changed(card) if card.title == "changed"))
    );
}

#[test]
fn a_replay_cut_short_is_dropped_and_the_next_link_replays_in_full() {
    let mut p = MachineCards::new(machine(), cap(100));
    live(&mut p, &[("a", 10), ("b", 11), ("c", 12)]);
    let g = p.generation().clone();
    // the machine starts a replay, sends one card, and the link drops
    p.reset(Epoch::new("remote-2"));
    p.changed(card("a", 1, "t", T));
    p.disconnected();
    assert_eq!(
        p.resume_from(),
        None,
        "no cursor to resume from: replay in full"
    );
    assert_eq!(p.len(), 3, "nothing committed from the partial replay");
    // the next link replays everything; only real differences go out
    p.begin_replay();
    for (id, seq) in [("a", 1), ("b", 2), ("c", 3)] {
        p.changed(card(id, seq, "t", T));
    }
    assert!(p.caught_up(Epoch::new("remote-2"), 3).is_empty());
    assert_eq!(p.len(), 3);
    assert!(p.catch_up(&g, 3).unwrap().is_empty());
}

#[test]
fn a_freed_place_with_cards_left_out_asks_for_a_replay_that_refills_it() {
    let mut p = MachineCards::new(machine(), cap(2));
    p.changed(card("a", 1, "t", "2026-11-20T00:00:00Z"));
    p.changed(card("b", 2, "t", "2026-11-21T00:00:00Z"));
    p.changed(card("c", 3, "t", "2026-11-01T00:00:00Z")); // older than both: left out
    p.caught_up(Epoch::new("r"), 3);
    assert_eq!(p.omitted(), 1);
    p.removed(ThreadId::new("a"), 4);
    assert_eq!(p.resume_from(), None, "a refill is wanted");
    p.begin_replay();
    p.changed(card("b", 2, "t", "2026-11-21T00:00:00Z"));
    p.changed(card("c", 3, "t", "2026-11-01T00:00:00Z"));
    let out = p.caught_up(Epoch::new("r"), 4);
    assert_eq!(ids(&out).len(), 1);
    assert!(ids(&out)[0].starts_with("+c@"));
    assert_eq!((p.len(), p.omitted()), (2, 0));
    assert_eq!(p.resume_from(), Some((Epoch::new("r"), 4)));
}

#[test]
fn activity_is_compared_as_instants_not_text() {
    let mut p = MachineCards::new(machine(), cap(1));
    // 10:00+09:00 is 01:00Z: older than 02:00Z although it sorts after it as text
    p.changed(card("tokyo", 1, "t", "2026-11-30T10:00:00+09:00"));
    let out = p.changed(card("utc", 2, "t", "2026-11-30T02:00:00Z"));
    assert_eq!(ids(&out), ["-tokyo@2", "+utc@3"]);
}

fn cap(n: usize) -> NonZeroUsize {
    NonZeroUsize::new(n).unwrap()
}

#[test]
fn an_older_or_repeated_event_changes_nothing_for_a_removed_or_left_out_thread() {
    let mut p = MachineCards::new(machine(), cap(1));
    live(&mut p, &[("a", 10)]);
    assert_eq!(ids(&p.removed(ThreadId::new("a"), 11)).len(), 1);
    // a repeated card from before the removal does not bring the thread back
    assert!(p.changed(card("a", 10, "t", T)).is_empty());
    assert_eq!(p.len(), 0);
    // left out: an older removal neither removes nor uncounts it
    p.changed(card("held", 20, "t", "2026-11-30T00:00:00Z"));
    p.changed(card("old", 21, "t", "2026-01-01T00:00:00Z"));
    assert_eq!(p.omitted(), 1);
    assert!(p.removed(ThreadId::new("old"), 19).is_empty());
    assert_eq!(p.omitted(), 1);
}

#[test]
fn a_replay_ending_under_another_epoch_is_dropped_and_replayed_in_full() {
    let mut p = MachineCards::new(machine(), cap(100));
    live(&mut p, &[("a", 10), ("b", 11)]);
    p.reset(Epoch::new("remote-2"));
    p.changed(card("a", 1, "t", T));
    assert!(p.caught_up(Epoch::new("remote-3"), 1).is_empty());
    assert_eq!(p.len(), 2, "nothing committed");
    assert_eq!(p.resume_from(), None, "replay again in full");
}

#[test]
fn after_an_epoch_mismatch_every_frame_is_ignored_until_a_new_replay() {
    let mut p = MachineCards::new(machine(), cap(100));
    live(&mut p, &[("a", 10)]);
    p.reset(Epoch::new("remote-2"));
    p.changed(card("b", 1, "t", T));
    assert!(p.caught_up(Epoch::new("remote-3"), 1).is_empty());
    assert!(p.needs_replay());
    // the rest of that stream changes nothing and sets no cursor
    assert!(
        p.changed(card("c", 20, "t", T)).is_empty(),
        "past the high-water mark, still ignored"
    );
    assert!(p.caught_up(Epoch::new("remote-3"), 20).is_empty());
    assert_eq!(p.resume_from(), None);
    assert_eq!(p.len(), 1);
    // a new replay starts over
    p.begin_replay();
    p.changed(card("a", 1, "t", T));
    p.caught_up(Epoch::new("remote-3"), 1);
    assert!(!p.needs_replay());
    assert_eq!(p.resume_from(), Some((Epoch::new("remote-3"), 1)));
}

#[test]
fn a_thread_removed_inside_a_replay_stays_removed() {
    let mut p = MachineCards::new(machine(), cap(100));
    p.begin_replay();
    p.changed(card("a", 1, "t", T));
    p.removed(ThreadId::new("a"), 2);
    p.caught_up(Epoch::new("r"), 2);
    assert_eq!(p.len(), 0);
    assert!(
        p.changed(card("a", 1, "t", T)).is_empty(),
        "a repeated card from before the removal"
    );
    assert_eq!(p.len(), 0);
}

#[test]
fn a_replay_keeps_the_most_recently_active_cards_whatever_their_order() {
    let mut p = MachineCards::new(machine(), cap(1));
    p.changed(card("a", 1, "t", "2026-11-10T00:00:00Z"));
    p.changed(card("b", 2, "t", "2026-11-05T00:00:00Z")); // left out
    p.caught_up(Epoch::new("r"), 2);
    // the replay sends b (still day 5) before a, which went back to day 1
    p.reset(Epoch::new("r2"));
    p.changed(card("b", 1, "t", "2026-11-05T00:00:00Z"));
    p.changed(card("a", 2, "t", "2026-11-01T00:00:00Z"));
    let out = p.caught_up(Epoch::new("r2"), 2);
    let names = ids(&out);
    assert!(
        names[0].starts_with("-a@") && names[1].starts_with("+b@"),
        "{names:?}"
    );
    assert_eq!((p.len(), p.omitted()), (1, 1));
    assert!(!p.needs_replay());
}

#[test]
fn removals_far_in_the_past_still_refuse_a_stale_card_and_memory_stays_bounded() {
    let mut p = MachineCards::new(machine(), cap(1));
    p.changed(card("x", 1, "t", "2026-11-30T00:00:00Z"));
    p.removed(ThreadId::new("x"), 2);
    let mut seq = 2;
    for i in 0..(2 * MAX_REMOVALS as u64) {
        // churn of cards that are left out and removed
        seq += 1;
        p.changed(card(&format!("o{i}"), seq, "t", "2026-01-01T00:00:00Z"));
        seq += 1;
        p.removed(ThreadId::new(format!("o{i}")), seq);
    }
    assert_eq!(p.omitted(), 0);
    assert!(
        p.changed(card("x", 1, "t", "2026-11-30T00:00:00Z"))
            .is_empty()
    );
    assert_eq!(p.len(), 0);
}

#[test]
fn a_held_card_that_goes_back_in_time_with_cards_left_out_asks_for_a_replay() {
    let mut p = MachineCards::new(machine(), cap(1));
    p.changed(card("a", 1, "t", "2026-11-10T00:00:00Z"));
    p.changed(card("b", 2, "t", "2026-11-09T00:00:00Z")); // older: left out
    p.caught_up(Epoch::new("r"), 2);
    assert!(!p.needs_replay());
    p.changed(card("a", 3, "t", "2026-11-01T00:00:00Z")); // a is now older than b
    assert!(p.needs_replay());
    assert_eq!(p.resume_from(), None);
    p.begin_replay();
    p.changed(card("a", 3, "t", "2026-11-01T00:00:00Z"));
    p.changed(card("b", 4, "t", "2026-11-09T00:00:00Z"));
    let out = p.caught_up(Epoch::new("r"), 4);
    assert!(
        ids(&out).iter().any(|c| c.starts_with("+b@")),
        "{:?}",
        ids(&out)
    );
    assert!(!p.needs_replay());
}

#[test]
fn a_replay_keeps_the_most_recent_card_when_it_comes_last_too() {
    let mut p = MachineCards::new(machine(), cap(1));
    p.changed(card("a", 1, "t", "2026-11-10T00:00:00Z"));
    p.caught_up(Epoch::new("r"), 1);
    p.reset(Epoch::new("r2"));
    p.changed(card("a", 1, "t", "2026-11-01T00:00:00Z"));
    p.changed(card("b", 2, "t", "2026-11-05T00:00:00Z"));
    let names = ids(&p.caught_up(Epoch::new("r2"), 2));
    assert!(
        names[0].starts_with("-a@") && names[1].starts_with("+b@"),
        "{names:?}"
    );
    assert_eq!((p.len(), p.omitted()), (1, 1));
}

#[test]
fn a_card_overtaken_by_another_threads_newer_card_still_applies_and_resume_does_not_skip_it() {
    let mut p = MachineCards::new(machine(), cap(100));
    live(&mut p, &[("a", 5), ("b", 6)]); // caught up at 6
    // the machine published b's 10 before a's 9 (cards are published outside any lock)
    assert_eq!(ids(&p.changed(card("b", 10, "b2", T))), ["+b@3"]);
    assert_eq!(ids(&p.changed(card("a", 9, "a2", T))), ["+a@4"]);
    // resubscribing starts from the last caught_up cursor, so nothing between it and the newest seq is skipped
    assert_eq!(p.resume_from(), Some((Epoch::new("remote-1"), 6)));
    // what the resubscribe sends again changes nothing
    assert!(p.changed(card("a", 9, "a2", T)).is_empty());
    assert!(p.changed(card("b", 10, "b2", T)).is_empty());
}

#[test]
fn equal_activity_keeps_the_same_card_live_and_in_a_replay_whatever_the_order() {
    for order in [["a", "b"], ["b", "a"]] {
        let mut p = MachineCards::new(machine(), cap(1));
        for (i, id) in order.iter().enumerate() {
            p.changed(card(id, i as u64 + 1, "t", T));
        }
        p.caught_up(Epoch::new("r"), 2);
        let live_kept = p.cards()[0].id.clone();
        p.begin_replay();
        for (i, id) in order.iter().enumerate() {
            p.changed(card(id, i as u64 + 1, "t", T));
        }
        assert!(
            p.caught_up(Epoch::new("r"), 2).is_empty(),
            "{order:?}: the replay keeps the same card"
        );
        assert_eq!(p.cards()[0].id, live_kept);
        assert_eq!(live_kept, ThreadId::new("a"), "the smaller id wins a tie");
    }
}

#[test]
fn a_replay_that_already_picked_the_best_cards_asks_for_no_second_one() {
    let mut p = MachineCards::new(machine(), cap(1));
    p.changed(card("a", 1, "t", "2026-11-10T00:00:00Z"));
    p.changed(card("b", 2, "t", "2026-11-01T00:00:00Z")); // left out
    p.caught_up(Epoch::new("r"), 2);
    p.reset(Epoch::new("r2"));
    // a went back to day 5: still newer than b, and applied as a change during the commit
    p.changed(card("a", 1, "t", "2026-11-05T00:00:00Z"));
    p.changed(card("b", 2, "t", "2026-11-01T00:00:00Z"));
    p.caught_up(Epoch::new("r2"), 2);
    assert!(!p.needs_replay());
    assert_eq!(p.cards()[0].id, ThreadId::new("a"));
}

#[test]
fn a_link_owner_checking_after_every_frame_starts_exactly_one_replay() {
    let mut p = MachineCards::new(machine(), cap(1));
    p.changed(card("a", 1, "t", "2026-11-10T00:00:00Z"));
    p.changed(card("b", 2, "t", "2026-11-01T00:00:00Z")); // left out
    p.caught_up(Epoch::new("r"), 2);
    p.removed(ThreadId::new("a"), 3);
    let mut replays = 0;
    let frames = [card("b", 2, "t", "2026-11-01T00:00:00Z")];
    if p.needs_replay() {
        replays += 1;
        p.begin_replay();
    }
    for f in frames {
        p.changed(f);
        if p.needs_replay() {
            replays += 1;
            p.begin_replay();
        }
    }
    p.caught_up(Epoch::new("r"), 3);
    assert!(!p.needs_replay());
    assert_eq!(replays, 1);
    assert_eq!(p.cards()[0].id, ThreadId::new("b"));
}

#[test]
fn a_late_card_of_a_thread_the_replay_no_longer_has_stays_out() {
    // through begin_replay
    let mut p = MachineCards::new(machine(), cap(100));
    live(&mut p, &[("x", 9), ("y", 10)]);
    p.begin_replay();
    p.changed(card("y", 10, "t", T));
    assert_eq!(ids(&p.caught_up(Epoch::new("remote-1"), 11)), ["-x@3"]);
    assert!(
        p.changed(card("x", 8, "t", T)).is_empty(),
        "x was gone at the replay's cursor"
    );
    assert_eq!(p.len(), 1);
    // through reset, on a fresh projection
    let mut q = MachineCards::new(machine(), cap(100));
    q.reset(Epoch::new("e"));
    q.changed(card("y", 10, "t", T));
    q.caught_up(Epoch::new("e"), 11);
    assert!(q.changed(card("x", 5, "t", T)).is_empty());
    assert_eq!(q.len(), 1);
    // a card past the cursor is new and applies
    assert_eq!(ids(&q.changed(card("x", 12, "t", T))).len(), 1);
}

#[test]
fn committed_replays_are_counted_and_cut_ones_are_not() {
    let mut p = MachineCards::new(machine(), cap(10));
    live(&mut p, &[("a", 1)]); // a first catch-up without staging is no replay
    assert_eq!(p.replays(), 0);
    p.begin_replay();
    p.changed(card("a", 1, "t", T));
    p.disconnected(); // cut short: not counted
    assert_eq!(p.replays(), 0);
    p.begin_replay();
    p.changed(card("a", 1, "t", T));
    p.caught_up(Epoch::new("remote-1"), 1);
    p.reset(Epoch::new("remote-2"));
    p.changed(card("a", 1, "t", T));
    p.caught_up(Epoch::new("remote-2"), 1);
    assert_eq!(p.replays(), 2);
}

/// C5-3 (lane E, goat2 49a5cb333fc): a card republished at the same cardSeq with other content (the fence, a
/// mark_read refresh) replaces the held one and goes on as a change; an identical repeat changes nothing; during a
/// replay the staged card is replaced.
#[test]
fn a_same_seq_republish_replaces_the_held_card() {
    let mut p = MachineCards::new(machine(), cap(100));
    live(&mut p, &[("a", 10)]);
    assert!(
        p.changed(card("a", 10, "t", T)).is_empty(),
        "an identical repeat changes nothing"
    );
    let out = p.changed(card("a", 10, "fenced", T));
    assert_eq!(ids(&out), ["+a@2"]);
    assert_eq!(p.cards()[0].title, "fenced");
    assert!(
        p.changed(card("a", 9, "older", T)).is_empty(),
        "an older seq is still refused"
    );
    // replay: the staged card is replaced by the same seq's newer content
    p.begin_replay();
    assert!(p.changed(card("a", 10, "staged", T)).is_empty());
    assert!(p.changed(card("a", 10, "staged again", T)).is_empty());
    let out = p.caught_up(Epoch::new("remote-1"), 10);
    assert_eq!(ids(&out), ["+a@3"]);
    assert_eq!(p.cards()[0].title, "staged again");
}

/// S1b: a relayed card keeps its `botWorkKind` (Threads list's `Bots · N running` row reads it
/// on another machine's cards), and a card without one stays without.
#[test]
fn a_relayed_card_keeps_its_bot_work_kind() {
    let mut p = MachineCards::new(machine(), cap(100));
    let mut coding: serde_json::Value = serde_json::from_str(CARD).unwrap();
    coding["id"] = "coding".into();
    coding["botWorkKind"] = "coding".into();
    coding["activeRunId"] = "run-1".into();
    let coding: ThreadCard = serde_json::from_value(coding).unwrap();
    p.changed(coding);
    p.changed(card("plain", 2, "t", T));
    p.caught_up(Epoch::new("remote-1"), 2);
    let relayed: std::collections::HashMap<String, serde_json::Value> = p
        .cards()
        .iter()
        .map(|c| (c.id.to_string(), serde_json::to_value(c.as_ref()).unwrap()))
        .collect();
    assert_eq!(relayed["coding"]["botWorkKind"], "coding");
    assert_eq!(relayed["coding"]["activeRunId"], "run-1");
    assert!(relayed["plain"].get("botWorkKind").is_none());
}

#[test]
fn pinning_an_omitted_card_requests_a_replay_and_keeps_it_above_the_cap() {
    let mut p = MachineCards::new(machine(), cap(2));
    p.changed(card("cold", 1, "t", "2026-01-01T00:00:00Z"));
    p.changed(card("warm", 2, "t", "2026-11-20T00:00:00Z"));
    p.changed(card("hot", 3, "t", "2026-11-30T00:00:00Z"));
    p.caught_up(Epoch::new("r"), 3);
    assert!(!p.contains_thread(&ThreadId::new("cold")));
    p.pin(ThreadId::new("cold"));
    assert!(p.needs_replay());
    p.begin_replay();
    p.changed(card("cold", 1, "t", "2026-01-01T00:00:00Z"));
    p.changed(card("warm", 2, "t", "2026-11-20T00:00:00Z"));
    p.changed(card("hot", 3, "t", "2026-11-30T00:00:00Z"));
    p.caught_up(Epoch::new("r"), 3);
    assert_eq!(p.len(), 3);
    for name in ["cold", "warm", "hot"] {
        assert!(p.contains_thread(&ThreadId::new(name)));
    }
    assert!(!p.needs_replay());
}

#[test]
fn pinned_cards_are_never_evicted_to_make_room() {
    let mut p = MachineCards::new(machine(), cap(1));
    p.pin(ThreadId::new("cold"));
    p.changed(card("cold", 1, "t", "2026-01-01T00:00:00Z"));
    p.changed(card("hot", 2, "t", "2026-11-20T00:00:00Z"));
    p.changed(card("hotter", 3, "t", "2026-11-30T00:00:00Z"));
    assert!(p.contains_thread(&ThreadId::new("cold")));
    assert!(p.contains_thread(&ThreadId::new("hotter")));
    assert_eq!(p.len(), 2);
}

#[test]
fn pin_set_is_bounded_and_drops_the_oldest_pin() {
    let mut p = MachineCards::new(machine(), cap(1));
    for n in 0..65 {
        p.pin(ThreadId::new(format!("t{n}")));
    }
    p.changed(card("t64", 1, "t", "2026-01-01T00:00:00Z"));
    p.changed(card("new", 2, "t", "2026-11-30T00:00:00Z"));
    p.changed(card("t0", 3, "t", "2026-01-01T00:00:00Z"));
    assert!(p.contains_thread(&ThreadId::new("t64")));
    assert!(!p.contains_thread(&ThreadId::new("t0")));
    assert_eq!(p.len(), 2);
}

#[test]
fn expiring_an_old_pin_does_not_remove_its_held_card() {
    let mut p = MachineCards::new(machine(), cap(1));
    p.pin(ThreadId::new("old"));
    p.changed(card("old", 1, "t", T));
    for n in 0..64 {
        p.pin(ThreadId::new(format!("other-{n}")));
    }
    assert!(p.contains_thread(&ThreadId::new("old")));
    assert_eq!(p.len(), 1);
}

/// Fleet scale H5 (docs/lanes/goat2_fleet_scale_100.md): over the cap, a card waiting on a person or running never
/// gives way to an idle one, however much newer the idle cards are, live and in a replay.
#[test]
fn over_the_cap_a_waiting_or_running_card_is_kept_ahead_of_newer_idle_ones() {
    let waiting = |id: &str, seq: u64, at: &str| {
        let mut c = card(id, seq, "t", at);
        c.status = goat2_contracts::ThreadStatus::NeedsYou;
        c.open_asks = 1;
        c
    };
    let running = |id: &str, seq: u64, at: &str| {
        let mut c = card(id, seq, "t", at);
        c.status = goat2_contracts::ThreadStatus::Running;
        c
    };
    let mut p = MachineCards::new(machine(), cap(2));
    p.changed(waiting("asks", 1, "2026-10-01T00:00:00Z"));
    p.changed(running("works", 2, "2026-10-02T00:00:00Z"));
    assert!(
        p.changed(card("idle-new", 3, "t", "2026-11-30T00:00:00Z"))
            .is_empty()
    );
    let held: Vec<String> = p.cards().iter().map(|c| c.id.to_string()).collect();
    assert!(
        held.contains(&"asks".to_owned()) && held.contains(&"works".to_owned()),
        "{held:?}"
    );

    let mut q = MachineCards::new(machine(), cap(2));
    q.reset(Epoch::new("remote-1"));
    q.changed(card("idle-a", 1, "t", "2026-11-30T00:00:00Z"));
    q.changed(waiting("asks", 2, "2026-10-01T00:00:00Z"));
    q.changed(card("idle-b", 3, "t", "2026-11-29T00:00:00Z"));
    q.caught_up(Epoch::new("remote-1"), 3);
    let held: Vec<String> = q.cards().iter().map(|c| c.id.to_string()).collect();
    assert!(
        held.contains(&"asks".to_owned()),
        "a replay keeps the waiting card: {held:?}"
    );
}

/// Review P2 of 899445555f4f: a card that finishes on a machine over the cap asks for a replay only when it became
/// the lowest held card (a card left out may now outrank it), never when it still outranks another held card.
#[test]
fn a_finished_card_asks_for_a_replay_only_when_it_becomes_the_lowest_held_card() {
    let running = |id: &str, seq: u64, at: &str| {
        let mut c = card(id, seq, "t", at);
        c.status = goat2_contracts::ThreadStatus::Running;
        c
    };
    // held: running "new" (newest), idle "mid"; left out: idle "old".
    let mut p = MachineCards::new(machine(), cap(2));
    p.changed(running("new", 1, "2026-11-30T00:00:00Z"));
    p.changed(card("mid", 2, "t", "2026-11-20T00:00:00Z"));
    p.changed(card("old", 3, "t", "2026-11-01T00:00:00Z"));
    p.caught_up(Epoch::new("r"), 3);
    assert_eq!(p.omitted(), 1);
    // "new" finishes with the same time: it still outranks "mid", so nothing left out can outrank it.
    p.changed(card("new", 4, "t", "2026-11-30T00:00:00Z"));
    assert_eq!(
        p.resume_from(),
        Some((Epoch::new("r"), 3)),
        "no replay wanted"
    );

    // held: running "early" (oldest time), idle "late"; left out: idle "between".
    let mut q = MachineCards::new(machine(), cap(2));
    q.changed(running("early", 1, "2026-11-01T00:00:00Z"));
    q.changed(card("late", 2, "t", "2026-11-30T00:00:00Z"));
    q.changed(card("between", 3, "t", "2026-11-15T00:00:00Z"));
    q.caught_up(Epoch::new("r"), 3);
    assert_eq!(q.omitted(), 1);
    // "early" finishes: now the lowest held card, and "between" (left out) is newer: a replay is wanted.
    q.changed(card("early", 4, "t", "2026-11-01T00:00:00Z"));
    assert_eq!(q.resume_from(), None, "a refill is wanted");
}

fn running(id: &str, seq: u64, at: &str) -> ThreadCard {
    let mut c = card(id, seq, "t", at);
    c.status = goat2_contracts::ThreadStatus::Running;
    c
}

fn needs_you_card(
    id: &str,
    seq: u64,
    at: &str,
    status: goat2_contracts::ThreadStatus,
) -> ThreadCard {
    let mut c = card(id, seq, "t", at);
    c.status = status;
    c.needs_you = Some(goat2_contracts::NeedsYou {
        kind: goat2_contracts::RequestKind::Approval,
        summary: format!("approve {id}"),
        request_id: None,
    });
    c
}

/// Fail-first scale invariant: a `needs_you` / inbox / running card is NEVER evicted by cap or by
/// newer running/quiet cards, in live delivery or replay.
#[test]
fn needs_you_and_running_cards_are_never_evicted_past_cap() {
    // Live path: 2 newer running cards fill cap(2); an older NeedsYou card and an idle card with
    // needs_you/open_resends must STILL be admitted and NEVER evicted.
    let mut p = MachineCards::new(machine(), cap(2));
    p.changed(running("run-1", 1, "2026-11-30T01:00:00Z"));
    p.changed(running("run-2", 2, "2026-11-30T02:00:00Z"));
    p.changed(needs_you_card(
        "ask-old",
        3,
        "2026-10-01T00:00:00Z",
        goat2_contracts::ThreadStatus::NeedsYou,
    ));
    p.changed(needs_you_card(
        "ask-idle-status",
        4,
        "2026-10-01T00:00:00Z",
        goat2_contracts::ThreadStatus::Idle,
    ));
    let mut resend = card("resend-old", 5, "t", "2026-10-01T00:00:00Z");
    resend.open_resends = Some(1);
    p.changed(resend);
    p.caught_up(Epoch::new("r"), 5);

    for must_keep in ["run-1", "run-2", "ask-old", "ask-idle-status", "resend-old"] {
        assert!(
            p.contains_thread(&ThreadId::new(must_keep)),
            "live projection evicted protected card {must_keep}"
        );
    }

    // Replay path: 2 newer running + 2 older needs_you + 5 newer quiet cards on cap(2) must keep
    // ALL running and needs_you cards and omit only the quiet cards.
    let mut q = MachineCards::new(machine(), cap(2));
    q.reset(Epoch::new("r2"));
    for i in 0..5u64 {
        q.changed(card(
            &format!("quiet-{i}"),
            i + 1,
            "t",
            "2026-12-01T00:00:00Z",
        ));
    }
    q.changed(running("run-a", 6, "2026-11-30T01:00:00Z"));
    q.changed(running("run-b", 7, "2026-11-30T02:00:00Z"));
    q.changed(needs_you_card(
        "ask-a",
        8,
        "2026-10-01T00:00:00Z",
        goat2_contracts::ThreadStatus::NeedsYou,
    ));
    q.changed(needs_you_card(
        "ask-b",
        9,
        "2026-10-01T00:00:00Z",
        goat2_contracts::ThreadStatus::Idle,
    ));
    q.caught_up(Epoch::new("r2"), 9);

    for must_keep in ["run-a", "run-b", "ask-a", "ask-b"] {
        assert!(
            q.contains_thread(&ThreadId::new(must_keep)),
            "replay evicted protected card {must_keep}"
        );
    }
    assert_eq!(q.omitted(), 5, "only quiet cards should be omitted");
}

#[test]
fn same_seq_promotion_of_omitted_card_admits_protected_but_still_rejects_tombstone() {
    let mut p = MachineCards::new(machine(), cap(1));
    p.reset(Epoch::new("e1"));
    p.changed(card("a", 1, "newer quiet", "2026-12-01T00:00:00Z"));
    p.caught_up(Epoch::new("e1"), 1);

    // Older quiet card B arrives at seq 2 and is omitted under cap(1).
    p.changed(card("b", 2, "older quiet", "2026-10-01T00:00:00Z"));
    assert!(!p.contains_thread(&ThreadId::new("b")));
    assert_eq!(p.omitted(), 1);
    let rev_before = p.inbox_revision();

    // B is republished at the SAME card_seq = 2 now carrying needs_you -> must be promoted!
    let promoted = needs_you_card(
        "b",
        2,
        "2026-10-01T00:00:00Z",
        goat2_contracts::ThreadStatus::NeedsYou,
    );
    let changes = p.changed(promoted);
    assert!(!changes.is_empty());
    assert!(p.contains_thread(&ThreadId::new("b")));
    assert_eq!(p.inbox_len(), 1);
    assert!(p.inbox_revision() > rev_before);

    // Explicit removal (tombstone) at seq 3 must still reject a same-seq needs_you republish!
    p.removed(ThreadId::new("b"), 3);
    assert!(!p.contains_thread(&ThreadId::new("b")));
    let tombstoned = needs_you_card(
        "b",
        3,
        "2026-12-05T00:00:00Z",
        goat2_contracts::ThreadStatus::NeedsYou,
    );
    assert!(p.changed(tombstoned).is_empty());
    assert!(!p.contains_thread(&ThreadId::new("b")));
}

#[test]
fn protected_cards_enforce_hard_protected_cap_and_prefer_inbox_over_running() {
    let mut p = MachineCards::with_protected_cap(machine(), cap(1), cap(3));
    p.reset(Epoch::new("e1"));
    p.changed(running("run-1", 1, "2026-12-01T01:00:00Z"));
    p.changed(running("run-2", 2, "2026-12-01T02:00:00Z"));
    p.changed(running("run-3", 3, "2026-12-01T03:00:00Z"));
    p.caught_up(Epoch::new("e1"), 3);
    assert_eq!(p.len(), 3);
    assert_eq!(p.protected_omitted(), 0);

    // An older inbox card arrives when protected_cap(3) is full of Running cards -> evicts oldest
    // Running card (`run-1`) and records explicit protected overflow accounting.
    p.changed(needs_you_card(
        "ask-1",
        4,
        "2026-10-01T00:00:00Z",
        goat2_contracts::ThreadStatus::NeedsYou,
    ));
    assert_eq!(p.len(), 3);
    assert!(p.contains_thread(&ThreadId::new("ask-1")));
    assert!(!p.contains_thread(&ThreadId::new("run-1")));
    assert_eq!(p.protected_omitted(), 1);

    // Replay with 5 protected cards (3 inbox + 2 running) on protected_cap(3) keeps all 3 inbox
    // cards and bounds total held cards strictly at 3.
    p.reset(Epoch::new("e2"));
    p.changed(running("r-a", 1, "2026-12-02T01:00:00Z"));
    p.changed(running("r-b", 2, "2026-12-02T02:00:00Z"));
    for i in 1..=3u64 {
        p.changed(needs_you_card(
            &format!("i-{i}"),
            i + 2,
            &format!("2026-10-0{i}T00:00:00Z"),
            goat2_contracts::ThreadStatus::NeedsYou,
        ));
    }
    p.caught_up(Epoch::new("e2"), 5);
    assert_eq!(p.len(), 3);
    assert_eq!(p.inbox_len(), 3);
    assert_eq!(p.protected_omitted(), 2);
}

#[test]
fn inbox_parent_metadata_survives_cap_eviction_and_replay_and_cleans_up_on_resolution() {
    let parent_ref = || goat2_contracts::ParentRef {
        thread_id: ThreadId::new("parent-p"),
        by_item_id: goat2_contracts::ItemId::new("item-1"),
        wake_policy: goat2_contracts::ParentWakePolicy::Always,
    };

    // Live eviction path: cap(1), quiet parent P with title + bot_id, child C with needs_you evicts P.
    let mut p = MachineCards::new(machine(), cap(1));
    p.reset(Epoch::new("e1"));
    let mut parent = card("parent-p", 1, "Parent Workflow", "2026-11-01T00:00:00Z");
    parent.bot_id = Some(goat2_contracts::BotId::new("bot-ops"));
    p.changed(parent);
    p.caught_up(Epoch::new("e1"), 1);

    let mut child = needs_you_card(
        "child-c",
        2,
        "2026-11-02T00:00:00Z",
        goat2_contracts::ThreadStatus::NeedsYou,
    );
    child.parent = Some(parent_ref());
    child.bot_id = None;
    p.changed(child.clone());

    assert!(!p.contains_thread(&ThreadId::new("parent-p")));
    let meta = p
        .inbox_parent_meta(&ThreadId::new("parent-p"))
        .expect("evicted parent metadata must survive for open inbox child");
    assert_eq!(meta.title, "Parent Workflow");
    assert_eq!(meta.bot_id.as_ref().map(|b| b.as_str()), Some("bot-ops"));

    // Updating the omitted parent card updates preserved metadata and bumps inbox_revision.
    let rev_before = p.inbox_revision();
    let mut renamed_parent = card("parent-p", 3, "Renamed Parent", "2026-11-01T01:00:00Z");
    renamed_parent.bot_id = Some(goat2_contracts::BotId::new("bot-renamed"));
    p.changed(renamed_parent);
    assert!(p.inbox_revision() > rev_before);
    let updated_meta = p.inbox_parent_meta(&ThreadId::new("parent-p")).unwrap();
    assert_eq!(updated_meta.title, "Renamed Parent");
    assert_eq!(
        updated_meta.bot_id.as_ref().map(|b| b.as_str()),
        Some("bot-renamed")
    );

    // Resolving the final inbox child cleans up preserved parent metadata (zero leak).
    let mut resolved = card("child-c", 4, "t", "2026-11-03T00:00:00Z");
    resolved.parent = Some(parent_ref());
    p.changed(resolved);
    assert!(p.inbox_parent_meta(&ThreadId::new("parent-p")).is_none());

    // Replay path: cap(1) with parent P and inbox child C preserves P's metadata.
    let mut q = MachineCards::new(machine(), cap(1));
    q.reset(Epoch::new("e2"));
    let mut parent2 = card("parent-p", 1, "Replay Parent", "2026-11-01T00:00:00Z");
    parent2.bot_id = Some(goat2_contracts::BotId::new("bot-replay"));
    q.changed(parent2);
    q.changed(child);
    q.caught_up(Epoch::new("e2"), 2);
    assert!(!q.contains_thread(&ThreadId::new("parent-p")));
    let replay_meta = q.inbox_parent_meta(&ThreadId::new("parent-p")).unwrap();
    assert_eq!(replay_meta.title, "Replay Parent");
    assert_eq!(
        replay_meta.bot_id.as_ref().map(|b| b.as_str()),
        Some("bot-replay")
    );
}

#[test]
fn protected_overflow_refills_on_settlement_and_clears_demoted_omission() {
    let mut p = MachineCards::with_protected_cap(machine(), cap(1), cap(3));
    p.reset(Epoch::new("e1"));
    for i in 1..=3u64 {
        p.changed(needs_you_card(
            &format!("ask-{i}"),
            i,
            &format!("2026-12-0{i}T00:00:00Z"),
            goat2_contracts::ThreadStatus::NeedsYou,
        ));
    }
    p.caught_up(Epoch::new("e1"), 3);
    // 4th older inbox card is omitted into omitted_protected.
    p.changed(needs_you_card(
        "ask-0",
        4,
        "2026-10-01T00:00:00Z",
        goat2_contracts::ThreadStatus::NeedsYou,
    ));
    assert_eq!(p.protected_omitted(), 1);
    assert!(!p.needs_replay());

    // Resolving a held inbox card into quiet trims it under cap(1) and MUST request replay to
    // bring back `ask-0` into the freed protected slot.
    p.changed(card("ask-1", 5, "resolved", "2026-12-04T00:00:00Z"));
    assert!(
        p.needs_replay(),
        "settling a protected card with omitted protected overflow must request replay"
    );

    // Demoting an omitted protected card to quiet clears stale `omitted_protected` membership.
    let mut q = MachineCards::with_protected_cap(machine(), cap(1), cap(2));
    q.reset(Epoch::new("e2"));
    q.changed(needs_you_card(
        "i1",
        1,
        "2026-12-02T00:00:00Z",
        goat2_contracts::ThreadStatus::NeedsYou,
    ));
    q.changed(needs_you_card(
        "i2",
        2,
        "2026-12-03T00:00:00Z",
        goat2_contracts::ThreadStatus::NeedsYou,
    ));
    q.caught_up(Epoch::new("e2"), 2);
    q.changed(needs_you_card(
        "i0",
        3,
        "2026-10-01T00:00:00Z",
        goat2_contracts::ThreadStatus::NeedsYou,
    ));
    assert_eq!(q.protected_omitted(), 1);
    q.changed(card("i0", 4, "quiet now", "2026-10-02T00:00:00Z"));
    assert_eq!(q.protected_omitted(), 0);
}

#[test]
fn pin_rotation_cannot_bypass_protected_cap_ceiling() {
    let mut p = MachineCards::with_protected_cap(machine(), cap(1), cap(2));
    p.reset(Epoch::new("e1"));
    p.caught_up(Epoch::new("e1"), 0);
    for i in 0..(MAX_PINNED_CARDS + 6) {
        let id = format!("pin-{i}");
        p.pin(ThreadId::new(id.clone()));
        p.changed(running(&id, (i + 1) as u64, "2026-12-01T00:00:00Z"));
    }
    assert!(
        p.len() <= MAX_PINNED_CARDS + 2,
        "held count {} exceeded MAX_PINNED_CARDS + protected_cap",
        p.len()
    );
}

#[test]
fn previously_omitted_parent_triggers_recovery_and_accepts_same_seq_metadata_refresh() {
    let mut p = MachineCards::new(machine(), cap(1));
    p.reset(Epoch::new("e1"));
    let mut parent = card("parent-p", 1, "Initial Parent", "2026-10-01T00:00:00Z");
    parent.bot_id = Some(goat2_contracts::BotId::new("bot-1"));
    p.changed(parent);
    p.changed(card("newer-q", 2, "Newer Quiet", "2026-12-01T00:00:00Z"));
    p.caught_up(Epoch::new("e1"), 2);
    assert!(!p.contains_thread(&ThreadId::new("parent-p")));
    assert!(!p.needs_replay());

    // Child C becomes needs_you referencing already-omitted parent-p -> must request replay.
    let mut child = needs_you_card(
        "child-c",
        3,
        "2026-12-02T00:00:00Z",
        goat2_contracts::ThreadStatus::NeedsYou,
    );
    child.parent = Some(goat2_contracts::ParentRef {
        thread_id: ThreadId::new("parent-p"),
        by_item_id: goat2_contracts::ItemId::new("item-1"),
        wake_policy: goat2_contracts::ParentWakePolicy::Always,
    });
    p.changed(child);
    assert!(
        p.needs_replay(),
        "registering an already-omitted inbox parent must request replay to recover metadata"
    );

    // Same-sequence refresh of omitted parent updates metadata and bumps inbox_revision.
    let rev_before = p.inbox_revision();
    let mut same_seq_parent = card("parent-p", 1, "Refreshed Parent", "2026-10-01T00:00:00Z");
    same_seq_parent.bot_id = Some(goat2_contracts::BotId::new("bot-2"));
    p.changed(same_seq_parent);
    assert!(p.inbox_revision() > rev_before);
    let meta = p.inbox_parent_meta(&ThreadId::new("parent-p")).unwrap();
    assert_eq!(meta.title, "Refreshed Parent");
    assert_eq!(meta.bot_id.as_ref().map(|b| b.as_str()), Some("bot-2"));
}

#[test]
fn a_page_older_than_what_the_machine_told_of_a_left_out_thread_is_behind() {
    let mut p = MachineCards::new(machine(), cap(1));
    live(&mut p, &[("old", 10), ("new", 11)]);
    p.changed(card("new", 12, "t", "2026-11-30T00:00:01Z"));
    let old = ThreadId::new("old");
    assert!(p.leaves_out(&old) && !p.is_behind(&old, 10));
    p.watch([old.clone()]);
    // it changes, and stays the less recent one
    p.changed(card("old", 13, "later", T));
    assert!(p.leaves_out(&old));
    assert!(p.is_behind(&old, 10) && !p.is_behind(&old, 13));
    let told = p.take_watched();
    assert_eq!(ids(&told), [format!("+old@{}", p.seq())]);
    assert!(
        !p.is_behind(&ThreadId::new("new"), 1),
        "a held card is sent as held"
    );
}
