//! Concurrency: one serialized section per board.

mod common;

use std::collections::BTreeSet;
use std::sync::{Arc, Barrier};

use common::*;
use goat2_board::store::BoardStore;
use goat2_board::{AuthenticatedPrincipal, BoardError};
use goat2_contracts::{BoardPlanUpdateInput, BoardWaitFilter, BoardWaitInput, BoardWaitResult};

#[test]
fn concurrent_posts_get_gapless_sequence_numbers() {
    let f = Arc::new(fixture());
    let barrier = Arc::new(Barrier::new(8));
    let handles: Vec<_> = (0..8)
        .map(|t| {
            let (f, barrier) = (Arc::clone(&f), Arc::clone(&barrier));
            std::thread::spawn(move || {
                barrier.wait();
                (0..100)
                    .map(|i| {
                        f.post(&AuthenticatedPrincipal::Person, "p", &format!("t{t}-{i}"))
                            .unwrap()
                            .result
                            .event
                            .seq
                    })
                    .collect::<Vec<_>>()
            })
        })
        .collect();
    let seqs: BTreeSet<u64> = handles
        .into_iter()
        .flat_map(|h| h.join().unwrap())
        .collect();
    assert_eq!(seqs, (2..=801).collect());
}

#[test]
fn concurrent_retries_of_one_request_make_one_event() {
    let f = Arc::new(fixture());
    let barrier = Arc::new(Barrier::new(8));
    let handles: Vec<_> = (0..8)
        .map(|_| {
            let (f, barrier) = (Arc::clone(&f), Arc::clone(&barrier));
            std::thread::spawn(move || {
                barrier.wait();
                f.post(&AuthenticatedPrincipal::Person, "same", "one")
                    .unwrap()
                    .result
            })
        })
        .collect();
    let results: Vec<_> = handles.into_iter().map(|h| h.join().unwrap()).collect();
    assert_eq!(results.iter().filter(|r| !r.replayed).count(), 1);
    assert!(results.iter().all(|r| r.event == results[0].event));
    assert_eq!(f.read_all(&AuthenticatedPrincipal::Person).high_water, 2);
}

#[test]
fn concurrent_plan_updates_have_one_winner() {
    let f = Arc::new(fixture());
    let barrier = Arc::new(Barrier::new(8));
    let handles: Vec<_> = (0..8)
        .map(|i| {
            let (f, barrier) = (Arc::clone(&f), Arc::clone(&barrier));
            std::thread::spawn(move || {
                barrier.wait();
                f.store.plan_update(
                    &AuthenticatedPrincipal::Person,
                    &BoardPlanUpdateInput {
                        board_id: f.board.clone(),
                        expected_revision: 0,
                        goal: None,
                        outcomes: vec![goat2_contracts::BoardOutcome {
                            channel: None,
                            members: vec![],
                            id: format!("o{i}"),
                            text: "x".into(),
                        }],
                    },
                )
            })
        })
        .collect();
    let results: Vec<_> = handles.into_iter().map(|h| h.join().unwrap()).collect();
    assert_eq!(results.iter().filter(|r| r.is_ok()).count(), 1);
    assert!(results.iter().filter_map(|r| r.as_ref().err()).all(|e| *e
        == BoardError::PlanConflict {
            current_revision: 1
        }));
}

#[test]
fn f06_reader_looping_read_then_wait_never_misses_concurrent_posts() {
    let f = Arc::new(fixture());
    let (reader, _) = f.child("thr_reader");
    let start = f.read_all(&reader).high_water;
    let epoch = f.store.summary(&f.board).unwrap().unwrap().epoch;
    let posters: Vec<_> = (0..4)
        .map(|t| {
            let f = Arc::clone(&f);
            std::thread::spawn(move || {
                for i in 0..50 {
                    f.post(&AuthenticatedPrincipal::Person, "p", &format!("t{t}-{i}"))
                        .unwrap();
                }
            })
        })
        .collect();
    let mut seen = BTreeSet::new();
    let mut cursor = start;
    let total = start + 200;
    while cursor < total {
        let input = BoardWaitInput {
            board_id: f.board.clone(),
            epoch: epoch.clone(),
            after_seq: cursor,
            filter: BoardWaitFilter::default(),
            timeout_ms: Some(60_000),
            until_answer_to: None,
        };
        match f.store.wait(&reader, &input).unwrap() {
            BoardWaitResult::Ready { events, high_water } => {
                assert!(!events.is_empty());
                for event in &events {
                    assert!(seen.insert(event.seq), "seq {} twice", event.seq);
                }
                assert!(high_water >= events.last().unwrap().seq);
                cursor = events.last().unwrap().seq;
            }
            BoardWaitResult::Parked { waiter } => {
                assert_eq!(waiter.after_seq, cursor);
                // Woken (in the host) by the next post: catch up with a read.
                let read = f.read_after(&reader, cursor).unwrap();
                for event in &read.events {
                    assert!(seen.insert(event.seq), "seq {} twice", event.seq);
                }
                cursor = read.next_after_seq.max(cursor);
            }
            other => panic!("unexpected {other:?}"),
        }
    }
    for poster in posters {
        poster.join().unwrap();
    }
    assert_eq!(seen, ((start + 1)..=total).collect());
}
