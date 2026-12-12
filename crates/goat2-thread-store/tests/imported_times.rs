//! #5518: history recorded elsewhere keeps its times. `create_thread_at` and `append_at` write the
//! caller's time (in UTC) on every line, so the card's `createdAt`/`updatedAt` are when the work
//! happened, not when it was imported; everything else is validated like a live write.

mod common;

use common::*;
use goat2_thread_store::StoreError;
use goat2_thread_store::contract::*;

fn drop_caches(dir: &std::path::Path, id: &str) {
    for name in ["cards.sqlite", "cards.sqlite-wal", "cards.sqlite-shm"] {
        let _ = std::fs::remove_file(dir.join(name));
    }
    std::fs::remove_file(dir.join("threads").join(id).join("card.json")).unwrap();
}

fn created_at(card: &ThreadCard) -> String {
    serde_json::to_value(card).unwrap()["createdAt"]
        .as_str()
        .unwrap_or_default()
        .to_owned()
}

#[test]
fn imported_lines_keep_their_times_through_a_rebuild() {
    let dir = tempfile::tempdir().unwrap();
    let id = tid("t-old");
    {
        let (store, _) = open(dir.path());
        let card = store
            .create_thread_at(
                Some(id.clone()),
                created("old", "/work"),
                "2025-03-01T09:00:00+09:00",
            )
            .unwrap();
        assert!(
            created_at(&card).starts_with("2025-03-01T00:00:00"),
            "{}",
            created_at(&card)
        );
        let appended = store
            .append_at(
                &id,
                full_run("r1", "i1", "old question"),
                "2025-03-01T00:05:00Z",
            )
            .unwrap();
        assert!(
            appended
                .lines
                .iter()
                .all(|l| l.at == "2025-03-01T00:05:00Z")
        );
        assert!(
            appended
                .lines
                .iter()
                .any(|l| matches!(l.event, LogEvent::Checkpoint(_))),
            "the store still writes its checkpoint after run.finished"
        );
        assert_eq!(appended.card.updated_at, "2025-03-01T00:05:00Z");
        store.close().unwrap();
    }
    drop_caches(dir.path(), id.as_str());
    let (store, _) = open(dir.path());
    let card = store.card(&id).unwrap().unwrap();
    assert!(
        created_at(&card).starts_with("2025-03-01T00:00:00"),
        "{}",
        created_at(&card)
    );
    assert_eq!(card.updated_at, "2025-03-01T00:05:00Z");
    assert_eq!(card.latest_run_outcome, Some(LatestRunOutcome::Completed));
}

#[test]
fn a_time_before_the_last_line_or_not_rfc3339_is_refused_and_writes_nothing() {
    let dir = tempfile::tempdir().unwrap();
    let id = tid("t-order");
    let (store, _) = open(dir.path());
    store
        .create_thread_at(
            Some(id.clone()),
            created("order", "/work"),
            "2025-03-01T00:00:00Z",
        )
        .unwrap();
    store
        .append_at(&id, full_run("r1", "i1", "first"), "2025-03-02T00:00:00Z")
        .unwrap();
    let before = store.card(&id).unwrap().unwrap();
    let earlier = store.append_at(&id, full_run("r2", "i2", "second"), "2025-03-01T12:00:00Z");
    assert!(
        matches!(earlier, Err(StoreError::InvalidEvent(_))),
        "{earlier:?}"
    );
    let garbage = store.append_at(&id, full_run("r2", "i2", "second"), "yesterday");
    assert!(
        matches!(garbage, Err(StoreError::InvalidEvent(_))),
        "{garbage:?}"
    );
    let created = store.create_thread_at(Some(tid("t-bad")), created("bad", "/work"), "2025-13-01");
    assert!(
        matches!(created, Err(StoreError::InvalidEvent(_))),
        "{created:?}"
    );
    assert!(store.card(&tid("t-bad")).unwrap().is_none());
    assert_eq!(
        store.card(&id).unwrap().unwrap().applied_seq,
        before.applied_seq
    );
    // An equal time is fine: one GOAT 1 second can hold several runs.
    store
        .append_at(&id, full_run("r2", "i2", "second"), "2025-03-02T00:00:00Z")
        .unwrap();
}

#[test]
fn append_at_validates_like_append() {
    let dir = tempfile::tempdir().unwrap();
    let id = tid("t-valid");
    let (store, _) = open(dir.path());
    store
        .create_thread_at(
            Some(id.clone()),
            created("valid", "/work"),
            "2025-03-01T00:00:00Z",
        )
        .unwrap();
    // A steer into a run that is not active is refused exactly as a live append refuses it.
    let steer = || -> LogEvent {
        serde_json::from_value(serde_json::json!({
            "type": "input.steering", "inputId": "i9", "runId": "r9"
        }))
        .unwrap()
    };
    let lone = store.append_at(&id, vec![steer()], "2025-03-01T00:00:01Z");
    assert!(lone.is_err());
    let live = store.append(&id, vec![steer()]);
    assert_eq!(
        format!("{:?}", lone.unwrap_err()),
        format!("{:?}", live.unwrap_err())
    );
}
