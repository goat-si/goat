//! The order of log lines when some carry a `seq` and some do not. Rust's sort can panic on a comparison that is not a
//! total order, in release builds too, so both ways into the approvals must hold for any mix a host sends.

use serde_json::{Value, json};

use super::*;

const ENV: &str = "env-a";
const THREAD: &str = "thr-goat";

fn opened(name: usize, seq: Option<i64>) -> Value {
    let mut line = json!({
        "type": "request.opened", "requestId": format!("r{name}"), "kind": "approval", "summary": "Run"
    });
    if let Some(seq) = seq {
        line["seq"] = json!(seq);
    }
    line
}

fn resolved(name: usize, seq: Option<i64>) -> Value {
    let mut line = json!({
        "type": "request.resolved", "requestId": format!("r{name}"), "outcome": "accept"
    });
    if let Some(seq) = seq {
        line["seq"] = json!(seq);
    }
    line
}

fn names(cards: &[BotApprovalCard]) -> Vec<usize> {
    let name = |card: &BotApprovalCard| card.request_id[1..].parse().expect("name");
    cards.iter().map(name).collect()
}

/// The approvals of a stored page, in the order its lines were applied.
fn from_page(lines: &[Value]) -> Vec<usize> {
    let page = json!({ "page": { "lines": lines } }).to_string();
    names(&parse_approvals_from_page_json(THREAD, &page, true).expect("page"))
}

/// The approvals of a live batch, in the order its lines were applied.
fn from_batch(lines: &[Value]) -> Vec<usize> {
    let mut store = BotSessionStore::new();
    let frame = json!({ "type": "thread_event_batch", "threadId": THREAD, "lines": lines });
    store
        .ingest_host_frame_json(ENV, &frame.to_string(), 1)
        .expect("batch");
    names(&store.project_approvals(ENV, THREAD))
}

fn open_all(seqs: &[Option<i64>]) -> Vec<Value> {
    let lines = seqs.iter().enumerate();
    lines.map(|(name, seq)| opened(name, *seq)).collect()
}

/// Mixes that repeat on every run: about a third of the lines have no `seq`, the others come out of order.
fn mixes() -> impl Iterator<Item = Vec<Option<i64>>> {
    let mut state = 0x2545_f491_4f6c_dd1d_u64;
    let mut next = move || {
        state ^= state << 13;
        state ^= state >> 7;
        state ^= state << 17;
        state
    };
    (0..200).map(move |round| {
        (0..21 + round)
            .map(|_| (next() % 3 != 0).then(|| (next() % 100) as i64))
            .collect()
    })
}

fn assert_ordered(seqs: &[Option<i64>], order: &[usize]) {
    let mut all = order.to_vec();
    all.sort_unstable();
    assert_eq!(all, (0..seqs.len()).collect::<Vec<_>>(), "{seqs:?}");
    let numbered: Vec<(i64, usize)> = order
        .iter()
        .filter_map(|&name| seqs[name].map(|seq| (seq, name)))
        .collect();
    assert!(numbered.is_sorted(), "{seqs:?} -> {order:?}");
    for (at, &name) in order.iter().enumerate() {
        if seqs[name].is_none() {
            let early = order[at..].iter().find(|&&later| later < name);
            assert_eq!(early, None, "line {name} of {seqs:?} -> {order:?}");
        }
    }
}

#[test]
fn a_page_that_mixes_lines_with_and_without_seq_is_ordered() {
    for seqs in mixes() {
        assert_ordered(&seqs, &from_page(&open_all(&seqs)));
    }
}

#[test]
fn a_batch_that_mixes_lines_with_and_without_seq_is_ordered() {
    for seqs in mixes() {
        assert_ordered(&seqs, &from_batch(&open_all(&seqs)));
    }
}

#[test]
fn three_lines_that_had_no_order_get_one() {
    let lines = open_all(&[Some(20), None, Some(10)]);
    assert_eq!(from_page(&lines), [2, 0, 1]);
    assert_eq!(from_batch(&lines), [2, 0, 1]);
    // The answer has the later seq and came first, with a line without a seq between the two.
    let answered = [resolved(0, Some(20)), opened(1, None), opened(0, Some(10))];
    assert_eq!(from_page(&answered), [1]);
    assert_eq!(from_batch(&answered), [1]);
}

#[test]
fn an_order_that_was_already_clear_stays() {
    let clear: [(&[Option<i64>], &[usize]); 6] = [
        (&[None, None, None], &[0, 1, 2]),
        (&[Some(3), Some(1), Some(2)], &[1, 2, 0]),
        (&[Some(5), Some(5), Some(5)], &[0, 1, 2]),
        (&[None, Some(1), None, Some(2)], &[0, 1, 2, 3]),
        (&[Some(1), Some(3), Some(2), None], &[0, 2, 1, 3]),
        (&[Some(i64::MIN), None, Some(i64::MAX)], &[0, 1, 2]),
    ];
    for (seqs, order) in clear {
        assert_eq!(from_page(&open_all(seqs)), order, "{seqs:?}");
        assert_eq!(from_batch(&open_all(seqs)), order, "{seqs:?}");
    }
}
