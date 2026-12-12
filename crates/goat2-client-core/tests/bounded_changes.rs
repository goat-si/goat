//! Bounded, revisioned change batches: budgets, splits at character boundaries, coalescing per
//! (scope, item, lane), barriers, the revision watermark, and a consumer that always rebuilds the core.

mod support;

use goat2_client_core::{
    CHANGE_OVERHEAD_BYTES, COMMAND_OUTPUT_TAIL_UTF16, Change, ClientCore, LogEvent, StreamKind,
    StreamLane, TextAppendInput, utf16_len,
};
use support::{Consumer, core_view, thread_scope};

fn frame(item: &str, offset: u64, text: &str, kind: Option<StreamKind>) -> TextAppendInput {
    TextAppendInput {
        source_thread: "t".to_owned(),
        item_id: item.to_owned(),
        offset,
        text: text.to_owned(),
        replace: false,
        stream_kind: kind,
    }
}

fn core() -> ClientCore {
    let mut core = ClientCore::new();
    core.open_scope(&thread_scope("t"));
    core.apply_log_event(
        &thread_scope("t"),
        "t",
        &LogEvent::RunStarted {
            seq: 1,
            run_id: "r1".into(),
        },
    );
    core
}

fn append(core: &mut ClientCore, item: &str, offset: u64, text: &str, kind: Option<StreamKind>) {
    core.apply_text_append(&thread_scope("t"), &frame(item, offset, text, kind));
}

#[test]
fn appends_to_one_item_coalesce_into_one_change() {
    let mut core = core();
    let mut end = 0;
    for piece in ["안녕", "하세요", " 😀", "!"] {
        append(&mut core, "msg", end, piece, None);
        end += utf16_len(piece);
    }
    assert_eq!(core.revision(), 4);
    assert_eq!(core.pending_changes(), 1);
    let batch = core.drain_changes(u64::MAX);
    assert_eq!(
        (batch.from_revision, batch.revision, batch.has_more),
        (0, 4, false)
    );
    assert!(
        matches!(&batch.changes[..], [Change::TextReplaced { text, base: 0, lane: StreamLane::Text, .. }] if text == "안녕하세요 😀!")
    );
    // After a drain, the next append is a plain append at the held end.
    append(&mut core, "msg", end, "?", None);
    let batch = core.drain_changes(u64::MAX);
    assert_eq!(batch.from_revision, 4);
    assert!(
        matches!(&batch.changes[..], [Change::TextAppended { offset, text, .. }] if *offset == end && text == "?")
    );
}

#[test]
fn a_barrier_stops_coalescing_and_keeps_order() {
    let mut core = core();
    let scope = thread_scope("t");
    append(&mut core, "msg", 0, "a", None);
    append(&mut core, "other", 0, "o", None);
    append(&mut core, "msg", 5, "gap", None); // resync: a barrier
    append(&mut core, "msg", 1, "b", None);
    core.apply_log_event(
        &scope,
        "t",
        &LogEvent::ItemCompleted {
            seq: 2,
            run_id: "r1".into(),
            item_id: "msg".into(),
            output_persisted: false,
        },
    );
    append(&mut core, "other", 1, "p", None);
    let kinds: Vec<String> = core
        .drain_changes(u64::MAX)
        .changes
        .iter()
        .map(|c| match c {
            Change::TextReplaced { item, text, .. } => format!("replace {} {text}", item.item_id),
            Change::TextAppended { item, text, .. } => format!("append {} {text}", item.item_id),
            Change::ResyncNeeded { item, .. } => format!("resync {}", item.item_id),
            Change::ItemCleared { item, .. } => format!("clear {}", item.item_id),
            other => format!("{other:?}"),
        })
        .collect();
    // msg's text never crosses msg's own resync or completion; other's later text folds into its
    // earlier change across them (items are independent).
    assert_eq!(
        kinds,
        [
            "replace msg a",
            "replace other op",
            "resync msg",
            "append msg b",
            "clear msg"
        ]
    );
}

#[test]
fn lanes_of_one_item_never_merge() {
    // A finished tool output and a later stream of the same id in a new run are two lanes.
    let mut core = core();
    let scope = thread_scope("t");
    append(&mut core, "x", 0, "out", Some(StreamKind::CommandOutput));
    core.finish_tool_outputs(&scope, "t", "r1", Some("x"));
    core.apply_log_event(
        &scope,
        "t",
        &LogEvent::RunStarted {
            seq: 2,
            run_id: "r2".into(),
        },
    );
    let mut consumer = Consumer::default();
    consumer.drain_all(&mut core, u64::MAX);
    append(&mut core, "x", 0, "text", None);
    append(&mut core, "x", 4, " more", None);
    let batch = core.drain_changes(u64::MAX);
    assert_eq!(batch.changes.len(), 1);
    assert!(
        matches!(&batch.changes[0], Change::TextReplaced { lane: StreamLane::Text, text, .. } if text == "text more")
    );
    consumer.apply(&batch);
    assert_eq!(consumer.held, core_view(&core));
    assert_eq!(consumer.held.len(), 2);
}

#[test]
fn every_batch_fits_the_budget_and_splits_at_character_boundaries() {
    let mut core = core();
    let text = "가😀e\u{301}🇰🇷".repeat(40);
    append(&mut core, "msg", 0, &text, None);
    append(&mut core, "cmd", 0, &text, Some(StreamKind::CommandOutput));
    let mut consumer = Consumer::default();
    for budget in [
        CHANGE_OVERHEAD_BYTES + 1,
        CHANGE_OVERHEAD_BYTES + 5,
        100,
        333,
    ] {
        let mut core = core_with(&text);
        let mut batches = 0;
        let mut local = Consumer::default();
        loop {
            let batch = core.drain_changes(budget);
            let cost: u64 = batch.changes.iter().map(Change::cost).sum();
            assert!(
                cost <= budget || batch.changes.len() == 1,
                "budget {budget}: cost {cost}"
            );
            for change in &batch.changes {
                if let Change::TextAppended { text, .. } | Change::TextReplaced { text, .. } =
                    change
                {
                    assert!(!text.is_empty());
                }
            }
            local.apply(&batch);
            batches += 1;
            if !batch.has_more {
                break;
            }
        }
        assert!(
            batches > 2,
            "budget {budget} split the text ({batches} batches)"
        );
        assert_eq!(local.held, core_view(&core), "budget {budget}");
    }
    consumer.drain_all(&mut core, 7);
    assert_eq!(consumer.held, core_view(&core));
}

fn core_with(text: &str) -> ClientCore {
    let mut core = core();
    append(&mut core, "msg", 0, text, None);
    append(&mut core, "cmd", 0, text, Some(StreamKind::CommandOutput));
    core
}

#[test]
fn a_budget_below_one_character_still_makes_progress() {
    let mut core = core();
    append(&mut core, "msg", 0, "😀😀", None);
    let first = core.drain_changes(0);
    assert!(matches!(&first.changes[..], [Change::TextReplaced { text, .. }] if text == "😀"));
    assert!(first.has_more);
    assert_eq!(
        first.revision, 0,
        "a partly delivered change does not count as delivered"
    );
    let second = core.drain_changes(0);
    assert!(
        matches!(&second.changes[..], [Change::TextAppended { offset: 2, text, .. }] if text == "😀")
    );
    assert_eq!((second.revision, second.has_more), (1, false));
}

#[test]
fn the_watermark_waits_for_an_older_revision_behind_a_merged_one() {
    let mut core = core();
    append(&mut core, "a", 0, "1", None); // rev 1, queued first
    append(&mut core, "b", 0, "2", None); // rev 2
    append(&mut core, "a", 1, "3", None); // rev 3 folds into a's change at the front
    assert_eq!(core.pending_changes(), 2);
    let first = core.drain_changes(CHANGE_OVERHEAD_BYTES + 2);
    assert_eq!(first.changes.len(), 1);
    assert_eq!(first.revision, 1, "rev 2 is still queued");
    let second = core.drain_changes(u64::MAX);
    assert_eq!((second.from_revision, second.revision), (1, 3));
}

#[test]
fn the_watermark_counts_the_oldest_revision_folded_into_each_queued_change() {
    // A r1, B r2, B r3 (folds into B), A r4 (folds into A): delivering only A must not report
    // revision 2 as delivered, because B still carries it.
    let mut core = core();
    append(&mut core, "a", 0, "x", None);
    append(&mut core, "b", 0, "y", None);
    append(&mut core, "b", 1, "z", None);
    append(&mut core, "a", 1, "w", None);
    let first = core.drain_changes(CHANGE_OVERHEAD_BYTES + 2);
    assert_eq!(first.changes.len(), 1);
    assert_eq!(
        first.revision, 1,
        "revision 2 is still queued inside b's change"
    );
    let second = core.drain_changes(u64::MAX);
    assert_eq!((second.from_revision, second.revision), (1, 4));
}

#[test]
fn a_barrier_closes_only_its_own_item_for_coalescing() {
    let mut core = core();
    let scope = thread_scope("t");
    append(&mut core, "a", 0, "1", None);
    append(&mut core, "b", 0, "1", None);
    append(&mut core, "b", 9, "gap", None); // resync of b: closes b only
    append(&mut core, "a", 1, "2", None); // still folds into a's change
    append(&mut core, "b", 1, "2", None); // a new change after b's barrier
    assert_eq!(core.pending_changes(), 4);
    core.reset_source(&scope, "t"); // closes every item of the source
    append(&mut core, "a", 0, "3", None);
    let names: Vec<String> = core
        .drain_changes(u64::MAX)
        .changes
        .iter()
        .map(|c| match c {
            Change::TextReplaced { item, text, .. } => format!("replace {} {text}", item.item_id),
            Change::TextAppended { item, text, .. } => format!("append {} {text}", item.item_id),
            Change::ResyncNeeded { item, .. } => format!("resync {}", item.item_id),
            Change::SourceReset { .. } => "reset".to_owned(),
            other => format!("{other:?}"),
        })
        .collect();
    assert_eq!(
        names,
        [
            "replace a 12",
            "replace b 1",
            "resync b",
            "append b 2",
            "reset",
            "replace a 3"
        ]
    );
}

#[test]
fn a_moving_command_tail_turns_merged_appends_into_the_kept_slice() {
    let mut core = core();
    let tail = COMMAND_OUTPUT_TAIL_UTF16;
    let mut consumer = Consumer::default();
    append(
        &mut core,
        "cmd",
        0,
        &"x".repeat(tail as usize),
        Some(StreamKind::CommandOutput),
    );
    consumer.drain_all(&mut core, u64::MAX);
    // Two 40000-unit appends without a drain: the tail moves 80000 units, past the merged start.
    let chunk = "y".repeat(40_000);
    append(&mut core, "cmd", tail, &chunk, None);
    append(&mut core, "cmd", tail + 40_000, &chunk, None);
    let batch = core.drain_changes(u64::MAX);
    assert!(
        matches!(&batch.changes[..], [Change::TextReplaced { base: 80_000, text, .. }] if utf16_len(text) == tail)
    );
    consumer.apply(&batch);
    assert_eq!(consumer.held, core_view(&core));
    // A small append afterwards stays an append whose base trims the consumer's front.
    append(&mut core, "cmd", tail + 80_000, "z", None);
    let batch = core.drain_changes(u64::MAX);
    assert!(
        matches!(&batch.changes[..], [Change::TextAppended { base: 80_001, offset, .. }] if *offset == tail + 80_000)
    );
    consumer.apply(&batch);
    assert_eq!(consumer.held, core_view(&core));
}

/// Deterministic generator (64-bit LCG).
struct Rng(u64);
impl Rng {
    fn below(&mut self, n: u64) -> u64 {
        self.0 = self
            .0
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1_442_695_040_888_963_407);
        if n == 0 { 0 } else { (self.0 >> 33) % n }
    }
}

#[test]
fn a_consumer_rebuilds_the_core_through_any_mix_of_operations_and_budgets() {
    const PIECES: [&str; 6] = ["a", "가", "😀", "e\u{301}", "🇰🇷", "\n"];
    let items = ["m1", "m2", "c1", "c2", "d1"];
    let mut rng = Rng(0x5eed_0003);
    let scope = thread_scope("t");
    let mut core = ClientCore::new();
    core.open_scope(&scope);
    let mut consumer = Consumer::default();
    let mut seq = 0u64;
    let mut run = 0u64;
    let mut ends = std::collections::HashMap::<&str, u64>::new();
    for step in 0..6000 {
        let item = items[rng.below(items.len() as u64) as usize];
        match rng.below(20) {
            0 => {
                run += 1;
                seq += 1;
                core.apply_log_event(
                    &scope,
                    "t",
                    &LogEvent::RunStarted {
                        seq,
                        run_id: format!("r{run}"),
                    },
                );
            }
            1 => {
                seq += 1;
                let event = LogEvent::ItemCompleted {
                    seq,
                    run_id: format!("r{run}"),
                    item_id: item.to_owned(),
                    output_persisted: rng.below(2) == 0,
                };
                core.apply_log_event(&scope, "t", &event);
            }
            2 => {
                seq += 1;
                core.apply_log_event(
                    &scope,
                    "t",
                    &LogEvent::RunFinished {
                        seq,
                        run_id: format!("r{}", run.saturating_sub(rng.below(2))),
                    },
                );
            }
            3 if rng.below(10) == 0 => {
                core.reset_source(&scope, "t");
                ends.clear();
            }
            _ => {
                let longest = if rng.below(30) == 0 { 4000 } else { 6 };
                let count = 1 + rng.below(longest);
                let text: String = (0..count)
                    .map(|_| PIECES[rng.below(PIECES.len() as u64) as usize])
                    .collect();
                let end = ends.get(item).copied().unwrap_or(0);
                let offset = match rng.below(8) {
                    0 => 0,
                    1 => end.saturating_sub(rng.below(3)),
                    2 => end + 1,
                    _ => end,
                };
                let kind = match item.as_bytes()[0] {
                    b'c' => Some(StreamKind::CommandOutput),
                    b'd' => Some(StreamKind::FileChangeOutput),
                    _ => None,
                };
                let mut input = frame(item, offset, &text, kind);
                input.replace = rng.below(25) == 0;
                core.apply_text_append(&scope, &input);
                let held_end = core
                    .texts(&scope, "t")
                    .into_iter()
                    .find(|t| t.item.item_id == item)
                    .map(|t| utf16_len(&t.text))
                    .or_else(|| {
                        core.tool_outputs(&scope, "t")
                            .into_iter()
                            .find(|o| o.item.item_id == item)
                            .map(|o| o.base + utf16_len(&o.text))
                    })
                    .unwrap_or(0);
                ends.insert(item, held_end);
            }
        }
        if rng.below(4) == 0 {
            let budget = [0, 70, 300, 5000, u64::MAX][rng.below(5) as usize];
            consumer.drain_all(&mut core, budget);
            assert_eq!(consumer.held, core_view(&core), "step {step}");
        }
    }
    consumer.drain_all(&mut core, 1024);
    assert_eq!(consumer.held, core_view(&core));
    assert!(!consumer.resyncs.is_empty());
}
