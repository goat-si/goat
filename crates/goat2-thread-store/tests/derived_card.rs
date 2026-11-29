mod common;
use common::*;
use goat2_thread_store::{contract::*, fold};
use serde_json::json;

#[test]
fn derived_timestamps_follow_counted_events_and_oldest_request() {
    let (mut card, mut state) = fold::initial(
        &tid("t"),
        &created("x", "/w"),
        &Epoch::new("e"),
        1,
        "2026-01-01T00:00:00Z",
    );
    let mut seq = 1;
    let mut apply = |event, at: &str| {
        seq += 1;
        fold::apply(&mut card, &mut state, &LogLine::new(seq, at, event));
    };
    apply(input("i", "hello"), "2026-01-01T00:00:01Z");
    let mut system = input("s", "system");
    if let LogEvent::InputAccepted(ref mut e) = system {
        e.from = InputSource::System;
    }
    apply(system, "2026-01-01T00:00:02Z");
    apply(
        request("limit", None, RequestKind::UsageLimit),
        "2026-01-01T00:00:03Z",
    );
    apply(
        request("q", None, RequestKind::Question),
        "2026-01-01T00:00:04Z",
    );
    apply(
        request("r", None, RequestKind::Resend),
        "2026-01-01T00:00:05Z",
    );
    let v = serde_json::to_value(&card).unwrap();
    assert_eq!(v["lastActivityAt"], "2026-01-01T00:00:01Z");
    assert_eq!(v["needsYouAt"], "2026-01-01T00:00:04Z");
    fold::apply(
        &mut card,
        &mut state,
        &LogLine::new(
            7,
            "2026-01-01T00:00:06Z",
            resolved("q", RequestOutcome::Cancel),
        ),
    );
    assert_eq!(
        serde_json::to_value(&card).unwrap()["needsYouAt"],
        "2026-01-01T00:00:05Z"
    );
    fold::apply(
        &mut card,
        &mut state,
        &LogLine::new(
            8,
            "2026-01-01T00:00:07Z",
            resolved("r", RequestOutcome::Cancel),
        ),
    );
    assert!(
        card.needs_you_at.is_none(),
        "usage limits do not require you"
    );
    fold::apply(
        &mut card,
        &mut state,
        &LogLine::new(
            9,
            "2026-01-01T00:00:07Z",
            resolved("limit", RequestOutcome::Cancel),
        ),
    );
    assert!(state.open_requests.is_empty());
    assert!(card.needs_you_at.is_none());
    fold::apply(
        &mut card,
        &mut state,
        &LogLine::new(10, "2026-01-01T00:00:07Z", started("run", &[])),
    );
    fold::apply(
        &mut card,
        &mut state,
        &LogLine::new(
            11,
            "2026-01-01T00:00:08Z",
            finished("run", RunOutcome::Failed),
        ),
    );
    let v = serde_json::to_value(&card).unwrap();
    assert_eq!(v["lastActivityAt"], "2026-01-01T00:00:08Z");
    assert_eq!(v["latestRunCompletedAt"], "2026-01-01T00:00:08Z");
    let change: ThreadChanged =
        serde_json::from_value(json!({"lastSnoozeWakeAt":"2026-01-01T00:00:09Z"})).unwrap();
    fold::apply(
        &mut card,
        &mut state,
        &LogLine::new(
            12,
            "2026-01-01T00:00:09Z",
            LogEvent::ThreadChanged(Box::new(change)),
        ),
    );
    assert_eq!(
        serde_json::to_value(&card).unwrap()["lastSnoozeWakeAt"],
        "2026-01-01T00:00:09Z"
    );
}

#[test]
fn old_cached_requests_have_unknown_open_time() {
    let (mut card, mut state) = fold::initial(
        &tid("t"),
        &created("x", "/w"),
        &Epoch::new("e"),
        1,
        "2026-01-01T00:00:00Z",
    );
    let old = request("old", None, RequestKind::Question);
    if let LogEvent::RequestOpened(r) = old {
        state.open_requests.push(r);
    }
    fold::apply(
        &mut card,
        &mut state,
        &LogLine::new(
            2,
            "2026-01-01T00:00:01Z",
            request("new", None, RequestKind::Resend),
        ),
    );
    assert!(
        card.needs_you_at.is_none(),
        "an older request has an unknown opening time"
    );
    fold::apply(
        &mut card,
        &mut state,
        &LogLine::new(
            3,
            "2026-01-01T00:00:02Z",
            resolved("old", RequestOutcome::Cancel),
        ),
    );
    assert_eq!(
        serde_json::to_value(&card).unwrap()["needsYouAt"],
        "2026-01-01T00:00:01Z"
    );
    let mut old_card = serde_json::to_value(&card).unwrap();
    for key in [
        "needsYouAt",
        "lastActivityAt",
        "latestRunCompletedAt",
        "latestRunOutcome",
        "lastSnoozeWakeAt",
    ] {
        old_card.as_object_mut().unwrap().remove(key);
    }
    let decoded: ThreadCard = serde_json::from_value(old_card).unwrap();
    assert_absent(&decoded);
}

#[test]
fn request_opened_at_is_not_written_to_the_log() {
    let dir = tempfile::tempdir().unwrap();
    let t = tid("t");
    let (store, _) = open(dir.path());
    store
        .create_thread(Some(t.clone()), created("x", "/w"))
        .unwrap();
    let mut event = request("q", None, RequestKind::Question);
    if let LogEvent::RequestOpened(ref mut e) = event {
        e.opened_at = Some("2020-01-01T00:00:00Z".into());
    }
    store.append(&t, vec![event]).unwrap();
    let raw = store.read_raw(&t, 1, 10).unwrap();
    assert_eq!(raw.len(), 1);
    assert!(
        serde_json::from_str::<serde_json::Value>(&raw[0])
            .unwrap()
            .get("openedAt")
            .is_none()
    );
}

fn assert_absent(card: &ThreadCard) {
    assert!(card.needs_you_at.is_none());
    assert!(card.last_activity_at.is_none());
    assert!(card.latest_run_completed_at.is_none());
    assert!(card.latest_run_outcome.is_none());
    assert!(card.last_snooze_wake_at.is_none());
}

fn strip_derived(card: &mut serde_json::Value) {
    for key in [
        "needsYouAt",
        "lastActivityAt",
        "latestRunCompletedAt",
        "latestRunOutcome",
        "lastSnoozeWakeAt",
    ] {
        card.as_object_mut().unwrap().remove(key);
    }
}

#[test]
fn flushed_and_unflushed_active_cards_recover_all_derived_timestamps() {
    for flushed in [false, true] {
        let dir = tempfile::tempdir().unwrap();
        let t = tid("t");
        let (store, _) = open(dir.path());
        store
            .create_thread(Some(t.clone()), created("x", "/w"))
            .unwrap();
        store.append(&t, full_run("first", "i", "hello")).unwrap();
        let set: ThreadChanged =
            serde_json::from_value(json!({"lastSnoozeWakeAt":"2026-01-01T00:00:00Z"})).unwrap();
        store
            .append(
                &t,
                vec![
                    started("active", &[]),
                    request("q", None, RequestKind::Question),
                    LogEvent::ThreadChanged(Box::new(set)),
                ],
            )
            .unwrap();
        let live = store.card(&t).unwrap().unwrap();
        assert!(live.needs_you_at.is_some());
        assert!(live.last_activity_at.is_some());
        assert!(live.latest_run_completed_at.is_some());
        assert!(live.last_snooze_wake_at.is_some());
        assert!(same_card(&live, &replay(dir.path(), "t").0));
        if flushed {
            store.flush().unwrap();
        }
        let cached: CardFile = serde_json::from_slice(
            &std::fs::read(log_path(dir.path(), "t").with_file_name("card.json")).unwrap(),
        )
        .unwrap();
        // The active card can be written before flush; flush controls durability rather than
        // whether this process can read its last write.
        assert!(same_card(&cached.card, &live));
        goat2_thread_store::testing::crash(store);
        let (store, _) = open(dir.path());
        let recovered = store.card(&t).unwrap().unwrap();
        assert!(
            same_card(&recovered, &replay(dir.path(), "t").0),
            "flushed={flushed}"
        );
        assert_eq!(recovered.needs_you_at, live.needs_you_at);
        assert_eq!(recovered.last_snooze_wake_at, live.last_snooze_wake_at);
        assert!(recovered.last_activity_at.is_some());
        assert!(recovered.latest_run_completed_at.is_some());
    }
}

#[test]
fn old_card_cache_loads_absent_fields() {
    let dir = tempfile::tempdir().unwrap();
    let t = tid("t");
    {
        let (store, _) = open(dir.path());
        store
            .create_thread(Some(t.clone()), created("x", "/w"))
            .unwrap();
    }
    let path = log_path(dir.path(), "t").with_file_name("card.json");
    let mut doc: serde_json::Value =
        serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
    strip_derived(&mut doc["card"]);
    std::fs::write(&path, doc.to_string()).unwrap();
    let db = rusqlite::Connection::open(dir.path().join("cards.sqlite")).unwrap();
    db.execute(
        "UPDATE cards SET doc = ?1 WHERE id = 't'",
        [doc.to_string()],
    )
    .unwrap();
    drop(db);
    let (store, _) = open(dir.path());
    let card = store.card(&t).unwrap().unwrap();
    assert_absent(&card);
    assert!(same_card(&card, &replay(dir.path(), "t").0));
}

#[test]
fn old_checkpoint_snapshot_loads_absent_fields() {
    let dir = tempfile::tempdir().unwrap();
    let t = tid("t");
    {
        let (store, _) = open(dir.path());
        store
            .create_thread(Some(t.clone()), created("x", "/w"))
            .unwrap();
        store.append(&t, full_run("r", "i", "hello")).unwrap();
    }
    let path = log_path(dir.path(), "t");
    let text = std::fs::read_to_string(&path).unwrap();
    let mut found = false;
    let mut out = String::new();
    for line in text.lines() {
        let mut doc: serde_json::Value = serde_json::from_str(line).unwrap();
        if doc["type"] == "checkpoint" {
            strip_derived(&mut doc["card"]);
            found = true;
            // Preserve byte offsets used by the cached index.
            let altered = doc.to_string();
            assert!(altered.len() <= line.len());
            out.push_str(&altered);
            out.push_str(&" ".repeat(line.len() - altered.len()));
        } else {
            out.push_str(line);
        }
        out.push('\n');
    }
    assert!(found);
    std::fs::write(path, out).unwrap();
    let (store, _) = open(dir.path());
    let snapshot = store.read(&t, None).unwrap().snapshot.unwrap();
    assert!(snapshot.from_checkpoint);
    assert_absent(&snapshot.card);
    assert!(same_card(
        &store.card(&t).unwrap().unwrap(),
        &replay(dir.path(), "t").0
    ));
}

#[test]
fn live_replay_restart_settlement_and_snooze_clear() {
    let dir = tempfile::tempdir().unwrap();
    let t = tid("t");
    let (store, _) = open(dir.path());
    store
        .create_thread(Some(t.clone()), created("x", "/w"))
        .unwrap();
    let set: ThreadChanged =
        serde_json::from_value(json!({"lastSnoozeWakeAt":"2026-01-01T00:00:00Z"})).unwrap();
    store
        .append(
            &t,
            vec![
                LogEvent::ThreadChanged(Box::new(set)),
                input("i", "x"),
                started("r", &["i"]),
            ],
        )
        .unwrap();
    assert!(same_card(
        &store.card(&t).unwrap().unwrap(),
        &replay(dir.path(), "t").0
    ));
    goat2_thread_store::testing::crash(store);
    let (store, report) = open(dir.path());
    assert_eq!(report.settled.len(), 1);
    let card = store.card(&t).unwrap().unwrap();
    assert!(same_card(&card, &replay(dir.path(), "t").0));
    let log = log_text(dir.path(), "t");
    let finish = log
        .lines()
        .map(|l| serde_json::from_str::<serde_json::Value>(l).unwrap())
        .find(|v| v["type"] == "run.finished")
        .unwrap();
    assert_eq!(
        serde_json::to_value(&card).unwrap()["latestRunCompletedAt"],
        finish["at"]
    );
    let clear: ThreadChanged = serde_json::from_value(json!({"lastSnoozeWakeAt":null})).unwrap();
    store
        .append(&t, vec![LogEvent::ThreadChanged(Box::new(clear))])
        .unwrap();
    assert!(
        store
            .card(&t)
            .unwrap()
            .unwrap()
            .last_snooze_wake_at
            .is_none()
    );
    assert!(same_card(
        &store.card(&t).unwrap().unwrap(),
        &replay(dir.path(), "t").0
    ));
    assert!(
        serde_json::from_value::<ThreadChanged>(json!({"lastSnoozeWakeAt":"invalid"})).is_err()
    );
}

#[test]
fn timestamps_compare_instants_not_strings_or_log_order() {
    let (mut card, mut state) = fold::initial(
        &tid("t"),
        &created("x", "/w"),
        &Epoch::new("e"),
        1,
        "2026-01-01T00:00:00Z",
    );
    for (seq, at, event) in [
        (2, "2026-01-01T02:00:01+02:00", input("i", "x")),
        (3, "2026-01-01T00:00:00.9Z", input("j", "x")),
        (
            4,
            "2026-01-01T02:00:02+02:00",
            request("a", None, RequestKind::Question),
        ),
        (
            5,
            "2026-01-01T00:00:01.5Z",
            request("b", None, RequestKind::Resend),
        ),
    ] {
        fold::apply(&mut card, &mut state, &LogLine::new(seq, at, event));
    }
    let v = serde_json::to_value(card).unwrap();
    assert_eq!(v["lastActivityAt"], "2026-01-01T02:00:01+02:00");
    assert_eq!(v["needsYouAt"], "2026-01-01T00:00:01.5Z");
}
