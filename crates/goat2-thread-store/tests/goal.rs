mod common;
use common::*;
use goat2_thread_store::contract::*;

#[test]
fn goal_replays_and_survives_restart_then_clear() {
    let dir = tempfile::tempdir().unwrap();
    let id = tid("goal");
    let goal = ProviderGoal {
        objective: "Ship".into(),
        status: ProviderGoalStatus::Paused,
        tokens_used: Some(12),
        token_budget: Some(None),
        time_used_seconds: Some(2),
        checks: None,
        last_check: None,
    };
    let (store, _) = open(dir.path());
    store
        .create_thread(Some(id.clone()), created("test", "/w"))
        .unwrap();
    store
        .append(
            &id,
            vec![LogEvent::GoalUpdated(GoalUpdated {
                goal: Some(goal.clone()),
            })],
        )
        .unwrap();
    assert_eq!(replay(dir.path(), "goal").0.goal, Some(goal.clone()));
    drop(store);
    let (store, _) = open(dir.path());
    assert_eq!(store.card(&id).unwrap().unwrap().goal, Some(goal));
    store
        .append(&id, vec![LogEvent::GoalUpdated(GoalUpdated { goal: None })])
        .unwrap();
    assert_eq!(replay(dir.path(), "goal").0.goal, None);
    drop(store);
    let (store, _) = open(dir.path());
    assert_eq!(store.card(&id).unwrap().unwrap().goal, None);
}

#[test]
fn bounded_heavily_escaped_goal_is_accepted_on_the_card() {
    let dir = tempfile::tempdir().unwrap();
    let (store, _) = open(dir.path());
    let id = tid("goal-escaped");
    store
        .create_thread(Some(id.clone()), created("test", "/w"))
        .unwrap();
    let objective = format!("{}…", "\0".repeat(3_999));
    let goal = ProviderGoal {
        objective,
        status: ProviderGoalStatus::Active,
        tokens_used: Some(1),
        token_budget: Some(None),
        time_used_seconds: Some(2),
        checks: None,
        last_check: None,
    };
    store
        .append(
            &id,
            vec![LogEvent::GoalUpdated(GoalUpdated {
                goal: Some(goal.clone()),
            })],
        )
        .unwrap();
    assert_eq!(store.card(&id).unwrap().unwrap().goal, Some(goal));
}

#[test]
fn durable_goal_fences_old_readers_and_survives_compaction() {
    let dir = tempfile::tempdir().unwrap();
    let options = || goat2_thread_store::StoreOptions {
        compact_bytes: 8 * 1024,
        ..Default::default()
    };
    let id = tid("goal");
    let goal = ProviderGoal {
        objective: "Ship".into(),
        status: ProviderGoalStatus::Active,
        tokens_used: Some(1),
        token_budget: Some(None),
        time_used_seconds: Some(1),
        checks: None,
        last_check: None,
    };
    {
        let (store, _) = goat2_thread_store::Store::open(dir.path(), options()).unwrap();
        store
            .create_thread(Some(id.clone()), created("test", "/w"))
            .unwrap();
        store
            .append(
                &id,
                vec![LogEvent::GoalUpdated(GoalUpdated {
                    goal: Some(goal.clone()),
                })],
            )
            .unwrap();
        store.flush().unwrap();
        let lines = log_text(dir.path(), "goal");
        let line: serde_json::Value =
            serde_json::from_str(lines.lines().find(|l| l.contains("goal.updated")).unwrap())
                .unwrap();
        assert_eq!(line["v"], 3, "older readers must stop at goal updates");
        let card: serde_json::Value = serde_json::from_slice(
            &std::fs::read(dir.path().join("threads/goal/card.json")).unwrap(),
        )
        .unwrap();
        assert_eq!(card["v"], 3, "older readers must rebuild the cache");
        let db = rusqlite::Connection::open(dir.path().join("cards.sqlite")).unwrap();
        let doc: String = db
            .query_row("SELECT doc FROM cards WHERE id = ?1", ["goal"], |row| {
                row.get(0)
            })
            .unwrap();
        let index_card: serde_json::Value = serde_json::from_str(&doc).unwrap();
        assert_eq!(
            index_card["v"], 3,
            "older readers must reject the index cache too"
        );
        drop(db);
        // An older reader does not know goal.updated. Give this store an unknown event at the
        // same version: its unsupported-line path is the older reader's path. The old cache
        // reader accepts only its v1/v2 card versions, so it must rebuild instead of trusting v3.
        assert!(!matches!(card["v"].as_u64(), Some(1 | 2)));
        let legacy = tempfile::tempdir().unwrap();
        let legacy_dir = legacy.path().join("threads/goal");
        std::fs::create_dir_all(&legacy_dir).unwrap();
        let legacy_log = lines.replace("\"type\":\"goal.updated\"", "\"type\":\"goal.future\"");
        std::fs::write(legacy_dir.join("goat.jsonl"), &legacy_log).unwrap();
        let (old, _) = open(legacy.path());
        assert!(matches!(
            old.append(&id, vec![input("old", "must not write")]),
            Err(goat2_thread_store::StoreError::UnsupportedEvent { v: 3, .. })
        ));
        if let Ok(bytes) = std::fs::read(legacy_dir.join("card.json")) {
            let old_card: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
            assert!(
                old_card["card"]["appliedSeq"].as_u64().unwrap() < line["seq"].as_u64().unwrap()
            );
        }
        assert_eq!(log_text(legacy.path(), "goal"), legacy_log);
        drop(old);
        let big = "y".repeat(10_000);
        store
            .append(
                &id,
                vec![
                    input("i", &big),
                    started("r", &["i"]),
                    accepted("r"),
                    finished("r", RunOutcome::Completed),
                ],
            )
            .unwrap();
        store.flush().unwrap();
    }
    let hot = log_text(dir.path(), "goal");
    let checkpoint: serde_json::Value = serde_json::from_str(hot.lines().nth(1).unwrap()).unwrap();
    assert_eq!(checkpoint["type"], "checkpoint");
    assert_eq!(
        checkpoint["v"], 3,
        "the compaction checkpoint must retain the fence"
    );
    // A legacy reader computes the known checkpoint's version without the goal and rejects v3.
    // The unknown-type path at v3 has the same unsupported result in this store.
    let legacy = tempfile::tempdir().unwrap();
    let legacy_dir = legacy.path().join("threads/goal");
    std::fs::create_dir_all(&legacy_dir).unwrap();
    let legacy_log = hot.replace("\"type\":\"checkpoint\"", "\"type\":\"checkpoint.future\"");
    std::fs::write(legacy_dir.join("goat.jsonl"), &legacy_log).unwrap();
    let (old, _) = open(legacy.path());
    assert!(
        old.append(&id, vec![input("old", "must not write")])
            .is_err()
    );
    assert_eq!(log_text(legacy.path(), "goal"), legacy_log);
    drop(old);
    let (store, report) = goat2_thread_store::Store::open(dir.path(), options()).unwrap();
    assert!(report.corrupt.is_empty() && report.unsupported.is_empty());
    assert_eq!(store.card(&id).unwrap().unwrap().goal, Some(goal.clone()));
    drop(store);
    std::fs::remove_file(dir.path().join("cards.sqlite")).unwrap();
    std::fs::remove_file(dir.path().join("threads/goal/card.json")).unwrap();
    let (store, report) = goat2_thread_store::Store::open(dir.path(), options()).unwrap();
    assert!(report.corrupt.is_empty() && report.unsupported.is_empty());
    assert_eq!(store.card(&id).unwrap().unwrap().goal, Some(goal));
}
