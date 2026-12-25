use super::*;
use goat2_contracts::{ProjectId, RunId, SettledOverride, ThreadStatus};
use rand_like::Rng;

/// A small deterministic generator, so a failing sequence can be run again from its seed.
mod rand_like {
    pub struct Rng(pub u64);
    impl Rng {
        pub fn below(&mut self, n: u64) -> u64 {
            self.0 ^= self.0 << 13;
            self.0 ^= self.0 >> 7;
            self.0 ^= self.0 << 17;
            self.0 % n
        }
    }
}

fn card(id: &str, applied: u64, updated: i64) -> ThreadCard {
    let doc: goat2_contracts::CardFile = serde_json::from_str(include_str!(
        "../../goat2-contracts/tests/fixtures/card_file/example.json"
    ))
    .unwrap();
    let mut card = doc.card;
    card.id = ThreadId::new(id);
    card.applied_seq = applied;
    card.updated_at = rfc3339(1_790_000_000_000 + updated * 1000).unwrap();
    card.status = ThreadStatus::Idle;
    card.active_run_id = None;
    card.needs_you = None;
    card.open_asks = 0;
    card.open_resends = None;
    card.parent = None;
    card.launched_by = None;
    card.side_chat_of = None;
    card.organized_parent_thread_id = None;
    card.bot_id = None;
    card.project_id = Some(ProjectId::new("p"));
    card.pinned_at = None;
    card.archived_at = None;
    card.settled_override = Some(SettledOverride::Active);
    card
}

fn under(mut card: ThreadCard, owner: &str) -> ThreadCard {
    card.organized_parent_thread_id = Some(Some(ThreadId::new(owner)));
    card
}

/// The counts of every group, walked over the cards: what the index must equal.
fn walk(cards: &HashMap<String, (ThreadCard, ReadState)>) -> HashMap<String, GroupRollupCounts> {
    let mut out: HashMap<String, GroupRollupCounts> = HashMap::new();
    for (card, marks) in cards.values() {
        if card.archived_at.is_some() {
            continue;
        }
        let unread = marks.news > marks.read;
        let needs = card.open_asks > 0 || card.status == ThreadStatus::NeedsYou;
        let c = out.entry(GroupRef::of(card).key.to_string()).or_default();
        c.total += 1;
        c.needs_you += u32::from(needs);
        c.running += u32::from(
            !needs && (card.active_run_id.is_some() || card.status == ThreadStatus::Running),
        );
        c.unread += u32::from(unread);
        c.failed_unread += u32::from(unread && card.status == ThreadStatus::Failed);
    }
    out
}

fn assert_exact(index: &RollupIndex, cards: &HashMap<String, (ThreadCard, ReadState)>, at: &str) {
    let expected = walk(cards);
    let mut totals = GroupRollupCounts::default();
    for (key, counts) in &expected {
        let row = index
            .row(key)
            .unwrap_or_else(|| panic!("{at}: no row {key}"));
        assert_eq!(row.counts(), *counts, "{at}: {key}");
        add(&mut totals, *counts);
    }
    for (key, group) in &index.groups {
        if !expected.contains_key(&**key) {
            assert_eq!(group.counts, GroupRollupCounts::default(), "{at}: {key}");
        }
        assert_eq!(
            group.active.len() + group.completed.len(),
            group.counts.total as usize,
            "{at}: members of {key}"
        );
    }
    assert_eq!(index.totals, totals, "{at}: totals");
    assert_eq!(index.group_count as usize, expected.len(), "{at}: groups");
    assert_eq!(index.changed.len(), index.groups.len(), "{at}: change log");
}

#[test]
fn counts_equal_a_full_walk_after_every_change() {
    for seed in 1..=8u64 {
        let mut rng = Rng(seed * 0x9E37_79B9);
        let mut index = RollupIndex::default();
        let mut cards: HashMap<String, (ThreadCard, ReadState)> = HashMap::new();
        for step in 0..1500i64 {
            let id = format!("t{}", rng.below(60));
            let at = format!("seed {seed} step {step}");
            match rng.below(10) {
                0 => {
                    index.remove(&id);
                    cards.remove(&id);
                }
                1 | 2 => {
                    if let Some((card, marks)) = cards.get_mut(&id) {
                        let to = rng.below(card.applied_seq + 3);
                        index.note_read(&id, to, true);
                        marks.read = marks.read.max(to.min(card.applied_seq));
                    }
                }
                3 => {
                    // a news line that leaves the card's cardSeq alone
                    if let Some((card, marks)) = cards.get_mut(&id) {
                        card.applied_seq += 1;
                        let seq = card.applied_seq;
                        index.change(&id, |e| {
                            e.marks.news = seq;
                            e.marks.through = seq;
                        });
                        marks.news = seq;
                        index.put(card);
                    }
                }
                _ => {
                    let (held, _) = cards
                        .entry(id.clone())
                        .or_insert_with(|| (card(&id, 1, step), ReadState::default()));
                    held.updated_at = rfc3339(1_790_000_000_000 + step * 1000).unwrap();
                    held.active_run_id = None;
                    held.open_asks = 0;
                    held.status = ThreadStatus::Idle;
                    match rng.below(5) {
                        0 => held.active_run_id = Some(RunId::new("r")),
                        1 => held.open_asks = 1,
                        2 => held.status = ThreadStatus::Failed,
                        3 => held.status = ThreadStatus::Running,
                        _ => {}
                    }
                    held.archived_at = (rng.below(5) == 0).then(|| held.updated_at.clone());
                    held.organized_parent_thread_id = match rng.below(3) {
                        0 => None,
                        1 => Some(None),
                        _ => Some(Some(ThreadId::new(format!("t{}", rng.below(8))))),
                    };
                    index.put(held);
                }
            }
            assert_exact(&index, &cards, &at);
        }
    }
}

#[test]
fn a_group_read_leaves_later_news_unread_also_when_the_card_did_not_change() {
    let mut index = RollupIndex::default();
    for id in ["a", "b"] {
        index.put(&under(card(id, 1, 0), "root"));
        index.put(&under(card(id, 5, 1), "root"));
        index.note_scan(id, 5, 5);
    }
    let seen = index.group_row("thread:root").unwrap();
    assert_eq!(seen.unread, 2);

    // news on b: the card stays as it is, only the lines were looked at
    index.change("b", |e| {
        e.marks.news = 6;
        e.marks.through = 6;
        e.applied = 6;
        e.stamp = seen.latest_seq + 1;
    });
    let marked = index.mark_group("thread:root", seen.latest_seq).unwrap();
    assert_eq!(marked.len(), 1);
    assert_eq!(index.unread("a"), Some(false));
    assert_eq!(index.unread("b"), Some(true));
    assert_eq!(index.group_row("thread:root").unwrap().unread, 1);
}

#[test]
fn a_thread_moved_into_a_group_after_it_was_shown_stays_unread() {
    let mut index = RollupIndex::default();
    index.put(&under(card("a", 5, 0), "root"));
    index.note_scan("a", 5, 5);
    index.put(&under(card("late", 5, 0), "elsewhere"));
    index.note_scan("late", 5, 5);
    let seen = index.group_row("thread:root").unwrap().latest_seq;
    index.put(&under(card("late", 5, 0), "root"));
    assert_eq!(index.mark_group("thread:root", seen).unwrap().len(), 1);
    assert_eq!(index.unread("late"), Some(true));
}

#[test]
fn a_group_read_covers_threads_whose_history_is_not_known_yet() {
    let mut index = RollupIndex::default();
    index.put(&under(card("old", 9, 0), "root"));
    assert_eq!(index.pending(10).len(), 1);
    let seen = index.group_row("thread:root").unwrap().latest_seq;
    index.mark_group("thread:root", seen).unwrap();
    assert!(index.pending(10).is_empty());
    // the scan that was already running finds old news: it was there to see
    index.note_scan("old", 7, 9);
    assert_eq!(index.unread("old"), Some(false));
}

#[test]
fn a_group_read_covers_the_end_of_a_finished_run() {
    let mut index = RollupIndex::default();
    index.put(&under(card("done", 7, 0), "root"));
    // The reply is line 5, and the run ends at line 7, where the phone's alert is placed.
    index.note_scan("done", 5, 7);
    let seen = index.group_row("thread:root").unwrap().latest_seq;
    index.mark_group("thread:root", seen).unwrap();
    assert_eq!(index.unread("done"), Some(false));
    assert_eq!(index.read_state("done").unwrap().read, 7);
}

#[test]
fn a_group_read_from_the_future_or_of_no_group_changes_nothing() {
    let mut index = RollupIndex::default();
    index.put(&under(card("a", 5, 0), "root"));
    index.note_scan("a", 5, 5);
    let seq = index.seq();
    assert_eq!(
        index.mark_group("thread:root", seq + 1),
        Err(GroupReadRefusal::AheadOfIndex)
    );
    assert_eq!(
        index.mark_group("thread:none", seq),
        Err(GroupReadRefusal::UnknownGroup)
    );
    assert_eq!(index.unread("a"), Some(true));
    assert_eq!(index.seq(), seq);
}

#[test]
fn a_mark_of_an_earlier_thread_with_the_same_id_is_not_taken_up() {
    let mut index = RollupIndex::default();
    let state = ReadState {
        read: 4,
        news: 4,
        through: 4,
    };
    index.seed(
        [("a".into(), Epoch::new("another log"), state)],
        HashMap::from([("a".into(), 90)]),
    );
    index.put(&under(card("a", 5, 0), "root"));
    assert_eq!(index.read_state("a"), Some(ReadState::default()));
}

#[test]
fn a_lagging_mark_row_still_holds_its_read_mark() {
    let mut index = RollupIndex::default();
    let c = under(card("a", 9, 0), "root");
    let state = ReadState {
        read: 6,
        news: 6,
        through: 6,
    };
    index.seed([("a".into(), c.epoch.clone(), state)], HashMap::new());
    index.put(&c);
    assert_eq!(index.read_state("a").unwrap().read, 6);
    // lines 7 to 9 were never looked at, and ui-state.json does not hold the mark
    assert_eq!(index.pending(10), vec![("a".into(), 9)]);
    assert_eq!(index.unsynced(10), vec![("a".into(), 6)]);
}

#[test]
fn an_archived_owner_changes_the_row_of_its_threads() {
    let mut index = RollupIndex::default();
    index.put(&card("root", 1, 0));
    index.put(&under(card("a", 1, 0), "root"));
    let before = index.group_row("thread:root").unwrap();
    assert!(!before.owner_missing);
    let mut root = card("root", 2, 1);
    root.archived_at = Some(root.updated_at.clone());
    index.put(&root);
    let rows = index
        .rows_since(&Epoch::new("e"), before.latest_seq, 10)
        .rows;
    let row = rows.iter().find(|r| r.group_key == "thread:root").unwrap();
    assert!(row.owner_missing);
    assert_eq!(row.total, 1);
}

#[test]
fn the_first_answer_holds_every_urgent_thread_and_no_more_than_the_budget_beside_them() {
    let mut index = RollupIndex::default();
    for i in 0..300 {
        index.put(&card(&format!("root{i:03}"), 1, i));
        index.put(&under(
            card(&format!("idle{i:03}"), 1, i),
            &format!("root{i:03}"),
        ));
    }
    for i in 0..5 {
        let mut c = under(card(&format!("busy{i}"), 1, i), &format!("root{i:03}"));
        c.status = ThreadStatus::Running;
        index.put(&c);
    }
    let got = index.select(35, &[], &[]);
    assert_eq!(got.ids.len(), 40);
    assert_eq!(got.left, 0);
    for i in 0..5 {
        assert!(got.ids.contains(&format!("busy{i}").into()));
        assert!(got.ids.contains(&format!("root{i:03}").into()), "its owner");
    }
    assert!(got.ids.contains(&"root299".into()));
    assert!(!got.ids.iter().any(|id| id.starts_with("idle")));

    // other machines' threads compete for the same places
    let newer = vec![i64::MAX; 10];
    let shared = index.select(35, &[], &newer);
    assert_eq!((shared.ids.len(), shared.outside_taken), (30, 10));
}

#[test]
fn pages_of_a_group_visit_every_thread_once_in_update_order() {
    let mut index = RollupIndex::default();
    for i in 0..60 {
        let mut c = under(card(&format!("c{i:02}"), 1, i / 3), "root");
        if i % 10 == 0 {
            c.status = ThreadStatus::Running;
        }
        index.put(&c);
    }
    for (filter, expected) in [
        (GroupPageFilter::All, 60),
        (GroupPageFilter::Active, 6),
        (GroupPageFilter::Completed, 54),
    ] {
        let (mut seen, mut after) = (Vec::new(), None::<(i64, Key)>);
        loop {
            let page = index
                .page(
                    "thread:root",
                    filter,
                    after.as_ref().map(|(ms, id)| (*ms, &**id)),
                    25,
                )
                .unwrap();
            assert_eq!(page.total, expected);
            assert!(page.ids.len() <= 25);
            seen.extend(page.ids);
            after = page.next;
            if after.is_none() {
                break;
            }
        }
        assert_eq!(seen.len(), expected as usize);
        assert_eq!(seen.iter().collect::<HashSet<_>>().len(), seen.len());
        let times: Vec<i64> = seen.iter().map(|id| index.entries[id].updated).collect();
        assert!(times.is_sorted_by(|a, b| a >= b));
    }
    assert!(
        index
            .page("thread:none", GroupPageFilter::All, None, 25)
            .is_none()
    );
}

#[test]
fn changed_rows_are_read_in_bounded_steps_without_a_gap() {
    let mut index = RollupIndex::default();
    for i in 0..25 {
        index.put(&under(card(&format!("c{i}"), 1, 0), &format!("o{i}")));
    }
    let (mut at, mut keys) = (0, HashSet::new());
    loop {
        let got = index.rows_since(&Epoch::new("e"), at, 10);
        assert!(got.rows.len() <= 10);
        keys.extend(got.rows.into_iter().map(|r| r.group_key));
        if got.seq == at {
            break;
        }
        at = got.seq;
    }
    assert_eq!(keys.len(), 25);
    assert_eq!(at, index.seq());
}

fn archived(mut card: ThreadCard) -> ThreadCard {
    card.archived_at = Some(card.updated_at.clone());
    card
}

#[test]
fn a_thread_that_came_back_after_the_row_was_shown_stays_unread() {
    for how in ["unarchived", "restored"] {
        let mut index = RollupIndex::default();
        for id in ["seen", "back"] {
            index.put(&under(card(id, 5, 0), "root"));
            index.note_scan(id, 5, 5);
        }
        if how == "unarchived" {
            index.put(&archived(under(card("back", 6, 1), "root")));
        } else {
            index.remove("back");
        }
        // the row the person sees does not count the thread
        let row = index.group_row("thread:root").unwrap();
        assert_eq!((row.total, row.unread), (1, 1), "{how}");
        index.put(&under(card("back", 7, 2), "root"));
        index.note_scan("back", 5, 7);
        let marked = index.mark_group("thread:root", row.latest_seq).unwrap();
        assert_eq!(marked.len(), 1, "{how}");
        assert_eq!(index.unread("back"), Some(true), "{how}");
    }
}

#[test]
fn a_read_taken_back_leaves_an_earlier_one_in_the_queue() {
    let mut index = RollupIndex::default();
    index.put(&under(card("a", 5, 0), "root"));
    index.note_scan("a", 5, 5);
    let seen = index.group_row("thread:root").unwrap().latest_seq;
    index.mark_group("thread:root", seen).unwrap();
    assert!(index.is_unsynced("a", 5));
    index.put(&under(card("a", 7, 1), "root"));
    index.note_scan("a", 7, 7);
    let seen = index.group_row("thread:root").unwrap().latest_seq;
    let before = index.mark_group("thread:root", seen).unwrap();
    index.restore_reads(before);
    assert_eq!(index.unread("a"), Some(true));
    assert_eq!(index.unsynced(10), vec![("a".into(), 5)]);
    index.remove("a");
    index.put(&under(card("a", 5, 2), "root"));
    assert!(!index.is_unsynced("a", 5), "another thread with this id");
}

#[test]
fn a_log_rewritten_in_place_keeps_what_was_read_and_is_looked_through_again() {
    let mut index = RollupIndex::default();
    let mut c = under(card("a", 9, 0), "root");
    index.put(&c);
    index.note_scan("a", 9, 9);
    index.note_read("a", 6, true);
    c.epoch = Epoch::new("rewritten");
    index.put(&c);
    assert_eq!(
        index.read_state("a"),
        Some(ReadState {
            read: 6,
            news: 0,
            through: 0
        })
    );
    assert_eq!(index.pending(10).len(), 1);
    let writes = index.take_writes();
    assert_eq!(writes.marks.get("a").unwrap().0, Epoch::new("rewritten"));
}

#[test]
fn news_beyond_the_end_of_the_log_is_not_believed() {
    let mut index = RollupIndex::default();
    index.put(&under(card("a", 9, 0), "root"));
    index.note_scan("a", 9, 9);
    index.put(&under(card("a", 6, 1), "root"));
    assert_eq!(index.unread("a"), Some(false));
    assert_eq!(index.pending(10), vec![("a".into(), 6)]);
}

#[test]
fn emptied_groups_take_no_place_in_a_first_answer() {
    let mut index = RollupIndex::default();
    index.put(&under(card("kept", 1, 0), "old-owner"));
    for i in 0..50 {
        let c = under(card(&format!("c{i}"), 1, 0), &format!("o{i}"));
        index.put(&c);
        index.put(&archived(c));
    }
    let rows = index.first_rows(&Epoch::new("e"), [], 10);
    assert_eq!(rows.rows.len(), 1);
    assert_eq!(rows.group_count, 1);
    assert_eq!(index.newest.len(), 1);
    assert_eq!(index.seq_of_newest(10), 0);
}
