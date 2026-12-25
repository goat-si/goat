mod common;

use common::*;
use goat2_thread_store::contract::*;

const LOG: &str = include_str!("../../goat2-contracts/tests/frozen_v1/goat.jsonl");
const CARD: &str = include_str!("../../goat2-contracts/tests/frozen_v1/card.json");

/// The store reads lane C's frozen format v1 sample (all 15 event types) and folds the same card.
#[test]
fn the_frozen_v1_sample_thread_loads_and_folds_to_its_card_file() {
    let file: CardFile = serde_json::from_str(CARD).unwrap();
    let id = file.card.id.clone();
    for with_card_json in [true, false] {
        let dir = tempfile::tempdir().unwrap();
        let thread_dir = dir.path().join("threads").join(id.as_str());
        std::fs::create_dir_all(&thread_dir).unwrap();
        std::fs::write(thread_dir.join("goat.jsonl"), LOG).unwrap();
        if with_card_json {
            std::fs::write(thread_dir.join("card.json"), CARD).unwrap();
        }
        let (store, report) = open(dir.path());
        assert_eq!(report.threads, 1, "{report:?}");
        assert!(report.corrupt.is_empty(), "{:?}", report.corrupt);
        let card = store.card(&id).unwrap().unwrap();
        if with_card_json {
            assert!(card.latest_run_outcome.is_none());
        } else {
            assert_eq!(card.latest_run_outcome, Some(LatestRunOutcome::Completed));
        }
        let mut old_shape = card.clone();
        assert_eq!(card.effective_cwd, card.resolved_cwd_option());
        old_shape.effective_cwd = None;
        old_shape.needs_you_at = None;
        old_shape.last_activity_at = None;
        old_shape.latest_run_completed_at = None;
        old_shape.latest_run_outcome = None;
        old_shape.last_snooze_wake_at = None;
        old_shape.created_at = None;
        old_shape.latest_user_message_at = None;
        old_shape.has_delivered_conversation = None;
        // Child counts are derived from local child threads now (none in this sample), never
        // read from the stored card or the parent's child.* lines.
        assert_eq!(card.children, ChildCounts::default());
        old_shape.children = file.card.children;
        assert!(
            same_card(&old_shape, &file.card),
            "card.json present: {with_card_json}"
        );
        let read = store.read(&id, None).unwrap();
        let head = read.cursor.unwrap().seq;
        assert_eq!(head, file.card.applied_seq);
    }
    let dir = tempfile::tempdir().unwrap();
    let thread_dir = dir.path().join("threads").join(id.as_str());
    std::fs::create_dir_all(&thread_dir).unwrap();
    std::fs::write(thread_dir.join("goat.jsonl"), LOG).unwrap();
    let (card, fold) = replay(dir.path(), id.as_str());
    let mut old_shape = card.clone();
    assert_eq!(card.effective_cwd, card.resolved_cwd_option());
    old_shape.effective_cwd = None;
    old_shape.needs_you_at = None;
    old_shape.last_activity_at = None;
    old_shape.latest_run_completed_at = None;
    old_shape.latest_run_outcome = None;
    old_shape.last_snooze_wake_at = None;
    // C5-34: derived on replay from the frozen lines' own `at`; the frozen card predates them.
    assert!(card.created_at.is_some() && card.latest_user_message_at.is_some());
    old_shape.created_at = None;
    old_shape.latest_user_message_at = None;
    old_shape.has_delivered_conversation = None;
    old_shape.children = file.card.children;
    assert!(same_card(&old_shape, &file.card));
    assert!(card.last_activity_at.is_some());
    assert!(card.latest_run_completed_at.is_some());
    assert_eq!(card.latest_run_outcome, Some(LatestRunOutcome::Completed));
    // A full replay tracks native agents from seq 1 (C5-8); the frozen card predates the field.
    assert_eq!(fold.native_agents_from, Some(1));
    // The frozen card also predates the last settled turn; the replay derives it from run.finished.
    assert_eq!(
        fold.last_settled_turn_id,
        Some(goat2_contracts::RunId::new("run-1"))
    );
    let mut old_fold = fold.clone();
    old_fold.native_agents_from = None;
    old_fold.last_settled_turn_id = None;
    assert_eq!(old_fold, file.fold);
}

#[test]
fn a_refused_delivery_leaves_the_queue_for_good() {
    let dir = tempfile::tempdir().unwrap();
    let (store, _) = open(dir.path());
    let t = tid("t");
    store
        .create_thread(Some(t.clone()), created("r", "/w"))
        .unwrap();
    store
        .append(
            &t,
            vec![
                input("a", "a"),
                input("s", "steer"),
                started("r1", &["a"]),
                delivered("s", "r1", DeliveredAs::Steer, DeliveryOutcome::Refused),
            ],
        )
        .unwrap();
    let fold = replay(dir.path(), "t").1;
    assert_eq!(
        fold.queued_inputs
            .iter()
            .map(|q| q.input_id.as_str())
            .collect::<Vec<_>>(),
        vec!["a"]
    );
    assert!(fold.held_inputs.is_empty());
}
