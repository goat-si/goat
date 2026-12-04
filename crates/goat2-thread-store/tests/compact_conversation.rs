mod common;

use common::*;
use goat2_thread_store::contract::*;
use goat2_thread_store::{Store, StoreOptions};

fn cancel(id: &str) -> LogEvent {
    LogEvent::InputChanged(InputChanged {
        input_id: InputId::new(id),
        text: None,
        mode: None,
        cancelled: Some(true),
        position: None,
        starts_run: None,
    })
}

#[test]
fn cancelled_queue_never_counts_and_later_cancellation_keeps_delivered_history() {
    let dir = tempfile::tempdir().unwrap();
    let (store, _) = open(dir.path());
    let id = tid("t");
    store
        .create_thread(Some(id.clone()), created("t", "/w"))
        .unwrap();
    store
        .append(&id, vec![input("cancelled", "hello"), cancel("cancelled")])
        .unwrap();
    assert_eq!(
        store.card(&id).unwrap().unwrap().has_delivered_conversation,
        Some(false)
    );
    store
        .append(
            &id,
            vec![
                input("real", "hello"),
                started("r", &["real"]),
                accepted("r"),
                delivered("real", "r", DeliveredAs::Turn, DeliveryOutcome::Accepted),
                finished("r", RunOutcome::Completed),
            ],
        )
        .unwrap();
    store
        .append(&id, vec![input("later", "queued"), cancel("later")])
        .unwrap();
    assert_eq!(
        store.card(&id).unwrap().unwrap().has_delivered_conversation,
        Some(true)
    );
    drop(store);
    let (store, _) = open(dir.path());
    assert_eq!(
        store.card(&id).unwrap().unwrap().has_delivered_conversation,
        Some(true)
    );
}

#[test]
fn bare_compact_is_not_conversation_but_structured_compact_is() {
    let dir = tempfile::tempdir().unwrap();
    let (store, _) = open(dir.path());
    let id = tid("t");
    store
        .create_thread(Some(id.clone()), created("t", "/w"))
        .unwrap();
    store
        .append(
            &id,
            vec![
                input("compact", "/compact"),
                started("r1", &["compact"]),
                accepted("r1"),
                delivered(
                    "compact",
                    "r1",
                    DeliveredAs::Turn,
                    DeliveryOutcome::Accepted,
                ),
                finished("r1", RunOutcome::Completed),
            ],
        )
        .unwrap();
    assert_eq!(
        store.card(&id).unwrap().unwrap().has_delivered_conversation,
        Some(false)
    );
    let LogEvent::InputAccepted(mut structured) = input("structured", "/compact") else {
        unreachable!()
    };
    structured.context_records.push(ComposerContextRecord::App {
        mention_id: "m".into(),
        app_bundle_id: "test.app".into(),
        name: None,
    });
    store
        .append(
            &id,
            vec![
                LogEvent::InputAccepted(structured),
                started("r2", &["structured"]),
                accepted("r2"),
                delivered(
                    "structured",
                    "r2",
                    DeliveredAs::Turn,
                    DeliveryOutcome::Accepted,
                ),
                finished("r2", RunOutcome::Completed),
            ],
        )
        .unwrap();
    assert_eq!(
        store.card(&id).unwrap().unwrap().has_delivered_conversation,
        Some(true)
    );
}

#[test]
fn accepted_run_without_delivery_record_stays_unknown_until_delivery() {
    let dir = tempfile::tempdir().unwrap();
    let (store, _) = open(dir.path());
    let id = tid("t");
    store
        .create_thread(Some(id.clone()), created("t", "/w"))
        .unwrap();
    store
        .append(
            &id,
            vec![input("i", "real"), started("r", &["i"]), accepted("r")],
        )
        .unwrap();
    assert_eq!(
        store.card(&id).unwrap().unwrap().has_delivered_conversation,
        None
    );
    store
        .append(
            &id,
            vec![delivered(
                "i",
                "r",
                DeliveredAs::Turn,
                DeliveryOutcome::Accepted,
            )],
        )
        .unwrap();
    assert_eq!(
        store.card(&id).unwrap().unwrap().has_delivered_conversation,
        Some(true)
    );
}

#[test]
fn imported_native_session_starts_unknown() {
    let dir = tempfile::tempdir().unwrap();
    let (store, _) = open(dir.path());
    let mut creation = created("t", "/w");
    creation.engine_ref = Some(EngineRef {
        driver: EngineDriver::Codex,
        id: "existing".into(),
    });
    let card = store.create_thread(Some(tid("t")), creation).unwrap();
    assert_eq!(card.has_delivered_conversation, None);
}

#[test]
fn an_unsettled_steer_does_not_prove_the_message_was_read() {
    let dir = tempfile::tempdir().unwrap();
    let (store, _) = open(dir.path());
    let id = tid("t");
    store
        .create_thread(Some(id.clone()), created("t", "/w"))
        .unwrap();
    store
        .append(
            &id,
            vec![
                input("compact", "/compact"),
                started("r", &["compact"]),
                accepted("r"),
                delivered("compact", "r", DeliveredAs::Turn, DeliveryOutcome::Accepted),
                input_mode("steer", "hello", InputMode::Steer),
            ],
        )
        .unwrap();
    store
        .append(
            &id,
            vec![
                LogEvent::InputSteering(InputSteering {
                    input_id: InputId::new("steer"),
                    run_id: RunId::new("r"),
                }),
                delivered("steer", "r", DeliveredAs::Steer, DeliveryOutcome::Accepted),
            ],
        )
        .unwrap();
    assert_eq!(
        store.card(&id).unwrap().unwrap().has_delivered_conversation,
        None
    );
    store
        .append(
            &id,
            vec![
                delivered("steer", "r", DeliveredAs::Steer, DeliveryOutcome::Declined),
                cancel("steer"),
            ],
        )
        .unwrap();
    assert_ne!(
        store.card(&id).unwrap().unwrap().has_delivered_conversation,
        Some(true)
    );
}

#[test]
fn projection_survives_checkpoint_and_compacted_log_restart() {
    let dir = tempfile::tempdir().unwrap();
    let options = StoreOptions {
        compact_bytes: 4096,
        ..Default::default()
    };
    let (store, _) = Store::open(dir.path(), options.clone()).unwrap();
    let id = tid("t");
    store
        .create_thread(Some(id.clone()), created("t", "/w"))
        .unwrap();
    for n in 0..12 {
        store
            .append(
                &id,
                full_run(&format!("r{n}"), &format!("i{n}"), &"x".repeat(900)),
            )
            .unwrap();
    }
    assert_eq!(
        store.card(&id).unwrap().unwrap().has_delivered_conversation,
        Some(true)
    );
    drop(store);
    let (store, _) = Store::open(dir.path(), options).unwrap();
    assert_eq!(
        store.card(&id).unwrap().unwrap().has_delivered_conversation,
        Some(true)
    );
}

#[test]
fn older_cached_card_is_backfilled_once_from_a_small_retained_log() {
    let dir = tempfile::tempdir().unwrap();
    let id = tid("t");
    {
        let (store, _) = open(dir.path());
        store
            .create_thread(Some(id.clone()), created("t", "/w"))
            .unwrap();
        store
            .append(&id, full_run("r", "i", "a real question"))
            .unwrap();
    }
    let path = dir.path().join("threads/t/card.json");
    let mut doc: serde_json::Value =
        serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
    doc["card"]
        .as_object_mut()
        .unwrap()
        .remove("hasDeliveredConversation");
    std::fs::write(&path, doc.to_string()).unwrap();
    let db = rusqlite::Connection::open(dir.path().join("cards.sqlite")).unwrap();
    db.execute(
        "UPDATE cards SET doc = ?1 WHERE id = 't'",
        [doc.to_string()],
    )
    .unwrap();
    drop(db);
    let (store, _) = open(dir.path());
    let (snapshot, updates) = store.subscribe_cards(None);
    assert_eq!(snapshot.cards[0].has_delivered_conversation, None);
    assert_eq!(
        store.card(&id).unwrap().unwrap().has_delivered_conversation,
        Some(true)
    );
    assert!(
        matches!(updates.try_recv(), Ok(goat2_thread_store::CardUpdate::Changed(card)) if card.has_delivered_conversation == Some(true))
    );
    let persisted: serde_json::Value =
        serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
    assert_eq!(persisted["card"]["hasDeliveredConversation"], true);
    drop(store);
    let (store, _) = open(dir.path());
    assert_eq!(
        store.card(&id).unwrap().unwrap().has_delivered_conversation,
        Some(true)
    );
}

/// A compacted thread (checkpoints plus retained segments) whose card, checkpoints and index row
/// predate the delivered-conversation projection.
fn older_compacted_thread(dir: &std::path::Path) -> (ThreadId, StoreOptions) {
    let id = tid("t");
    let options = StoreOptions {
        compact_bytes: 4096,
        ..Default::default()
    };
    {
        let (store, _) = Store::open(dir, options.clone()).unwrap();
        store
            .create_thread(Some(id.clone()), created("t", "/w"))
            .unwrap();
        for n in 0..12 {
            store
                .append(
                    &id,
                    full_run(&format!("r{n}"), &format!("i{n}"), &"x".repeat(900)),
                )
                .unwrap();
        }
    }
    let log = log_path(dir, "t");
    let raw = std::fs::read_to_string(&log).unwrap();
    let mut lines = Vec::new();
    let mut checkpoints = 0;
    for line in raw.lines() {
        let mut value: serde_json::Value = serde_json::from_str(line).unwrap();
        if value["type"] == "checkpoint" {
            value["card"]
                .as_object_mut()
                .unwrap()
                .remove("hasDeliveredConversation");
            checkpoints += 1;
        }
        lines.push(value.to_string());
    }
    assert!(checkpoints > 0);
    std::fs::write(&log, format!("{}\n", lines.join("\n"))).unwrap();
    let path = dir.join("threads/t/card.json");
    let mut doc: serde_json::Value =
        serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
    doc["card"]
        .as_object_mut()
        .unwrap()
        .remove("hasDeliveredConversation");
    std::fs::write(&path, doc.to_string()).unwrap();
    let db = rusqlite::Connection::open(dir.join("cards.sqlite")).unwrap();
    db.execute(
        "UPDATE cards SET doc = ?1 WHERE id = 't'",
        [doc.to_string()],
    )
    .unwrap();
    (id, options)
}

#[test]
fn older_compacted_checkpoint_backfills_from_retained_segments() {
    let dir = tempfile::tempdir().unwrap();
    let (id, options) = older_compacted_thread(dir.path());
    let (store, _) = Store::open(dir.path(), options).unwrap();
    assert_eq!(
        store.card(&id).unwrap().unwrap().has_delivered_conversation,
        Some(true)
    );
}

#[test]
fn unreadable_retained_segments_leave_the_projection_unknown_and_reads_working() {
    // Review P1: the probe is optional; a corrupt segment must not fail a card read that the
    // valid checkpoint served before the projection existed.
    let dir = tempfile::tempdir().unwrap();
    let (id, options) = older_compacted_thread(dir.path());
    let thread_dir = dir.path().join("threads/t");
    let mut corrupted = 0;
    for entry in std::fs::read_dir(&thread_dir).unwrap() {
        let path = entry.unwrap().path();
        let name = path.file_name().unwrap().to_string_lossy().into_owned();
        if path.is_file() && name.starts_with("goat.") && name.ends_with(".zst") {
            std::fs::write(&path, b"not a zstd frame").unwrap();
            corrupted += 1;
        }
    }
    assert!(corrupted > 0, "no retained segment to corrupt");
    let (store, _) = Store::open(dir.path(), options).unwrap();
    for _ in 0..2 {
        let card = store.card(&id).unwrap().unwrap();
        assert_eq!(card.has_delivered_conversation, None);
        assert!(store.fold(&id).unwrap().is_some());
    }
}

#[test]
fn older_history_beyond_probe_budget_remains_explicitly_unknown() {
    let dir = tempfile::tempdir().unwrap();
    let id = tid("t");
    let options = StoreOptions {
        compact_bytes: u64::MAX,
        ..Default::default()
    };
    {
        let (store, _) = Store::open(dir.path(), options.clone()).unwrap();
        store
            .create_thread(Some(id.clone()), created("t", "/w"))
            .unwrap();
        for n in 0..12 {
            store
                .append(
                    &id,
                    full_run(&format!("r{n}"), &format!("i{n}"), &"x".repeat(50_000)),
                )
                .unwrap();
        }
    }
    assert!(std::fs::metadata(log_path(dir.path(), "t")).unwrap().len() > 1024 * 1024);
    let path = dir.path().join("threads/t/card.json");
    let mut doc: serde_json::Value =
        serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
    doc["card"]
        .as_object_mut()
        .unwrap()
        .remove("hasDeliveredConversation");
    std::fs::write(&path, doc.to_string()).unwrap();
    let db = rusqlite::Connection::open(dir.path().join("cards.sqlite")).unwrap();
    db.execute(
        "UPDATE cards SET doc = ?1 WHERE id = 't'",
        [doc.to_string()],
    )
    .unwrap();
    drop(db);
    let (store, _) = Store::open(dir.path(), options).unwrap();
    for _ in 0..2 {
        assert_eq!(
            store.card(&id).unwrap().unwrap().has_delivered_conversation,
            None
        );
    }
    store
        .append(&id, full_run("new", "new-input", "a new message"))
        .unwrap();
    assert_eq!(
        store.card(&id).unwrap().unwrap().has_delivered_conversation,
        Some(true)
    );
}
