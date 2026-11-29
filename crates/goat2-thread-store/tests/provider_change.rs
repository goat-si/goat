mod common;
use common::*;
use goat2_thread_store::StoreError;
use goat2_thread_store::contract::*;
use serde_json::json;

fn change(value: serde_json::Value) -> LogEvent {
    LogEvent::ThreadChanged(Box::new(serde_json::from_value(value).unwrap()))
}
fn selection() -> serde_json::Value {
    json!({"providerInstanceId":"claude", "modelSelection":{"instanceId":"claude","model":"test"}})
}
#[test]
fn provider_change_survives_replay_and_restart() {
    let dir = tempfile::tempdir().unwrap();
    let t = tid("t");
    let (store, _) = open(dir.path());
    store
        .create_thread(Some(t.clone()), created("test", "/w"))
        .unwrap();
    store.append(&t, vec![change(selection())]).unwrap();
    let card = store.card(&t).unwrap().unwrap();
    assert_eq!(card.engine.provider_instance_id.as_str(), "claude");
    assert!(same_card(&card, &replay(dir.path(), "t").0));
    let cached: serde_json::Value =
        serde_json::from_slice(&std::fs::read(dir.path().join("threads/t/card.json")).unwrap())
            .unwrap();
    assert_eq!(cached["card"]["engine"]["providerInstanceId"], "claude");
    drop(store);
    let (store, _) = open(dir.path());
    assert!(same_card(&card, &store.card(&t).unwrap().unwrap()));
}
fn refused_after(event: LogEvent) {
    {
        let dir = tempfile::tempdir().unwrap();
        let t = tid("t");
        let (store, _) = open(dir.path());
        store
            .create_thread(Some(t.clone()), created("test", "/w"))
            .unwrap();
        store.append(&t, vec![event]).unwrap();
        let err = store.append(&t, vec![change(selection())]).unwrap_err();
        assert!(
            matches!(err, StoreError::InvalidEvent(ref msg) if msg == "providerInstanceId: the engine instance can change only before the thread's first input")
        );
    }
}
#[test]
fn refused_after_input() {
    refused_after(input("i", "x"));
}
#[test]
fn refused_after_run() {
    refused_after(started("r", &[]));
}
#[test]
fn provider_change_requires_model() {
    let dir = tempfile::tempdir().unwrap();
    let t = tid("t");
    let (store, _) = open(dir.path());
    store
        .create_thread(Some(t.clone()), created("test", "/w"))
        .unwrap();
    let err = store
        .append(&t, vec![change(json!({"providerInstanceId":"claude"}))])
        .unwrap_err();
    assert!(
        matches!(err, StoreError::InvalidEvent(ref msg) if msg == "providerInstanceId: requires modelSelection")
    );
}

#[test]
fn mismatched_model_instance_is_refused() {
    let dir = tempfile::tempdir().unwrap();
    let t = tid("t");
    let (store, _) = open(dir.path());
    store
        .create_thread(Some(t.clone()), created("test", "/w"))
        .unwrap();
    let event = change(
        json!({"providerInstanceId":"claude", "modelSelection":{"instanceId":"codex","model":"test"}}),
    );
    let err = store.append(&t, vec![event]).unwrap_err();
    assert!(
        matches!(err, goat2_thread_store::StoreError::InvalidEvent(ref msg) if msg == "providerInstanceId: providerInstanceId and modelSelection.instanceId must name the same instance")
    );
}

#[test]
fn input_then_change_in_same_append_is_refused() {
    let dir = tempfile::tempdir().unwrap();
    let t = tid("t");
    let (store, _) = open(dir.path());
    store
        .create_thread(Some(t.clone()), created("test", "/w"))
        .unwrap();
    let err = store
        .append(&t, vec![input("i", "x"), change(selection())])
        .unwrap_err();
    assert!(
        matches!(err, goat2_thread_store::StoreError::InvalidEvent(ref msg) if msg == "providerInstanceId: the engine instance can change only before the thread's first input")
    );
}

fn assert_locked(store: &goat2_thread_store::Store, t: &ThreadId) {
    let err = store.append(t, vec![change(selection())]).unwrap_err();
    assert!(
        matches!(err, StoreError::InvalidEvent(ref msg) if msg == "providerInstanceId: the engine instance can change only before the thread's first input")
    );
}

#[test]
fn cached_card_reopen_preserves_input_and_run_locks() {
    for is_input in [true, false] {
        let dir = tempfile::tempdir().unwrap();
        let t = tid("t");
        let (store, _) = open(dir.path());
        store
            .create_thread(Some(t.clone()), created("test", "/w"))
            .unwrap();
        let events = if is_input {
            vec![input("i", "x")]
        } else {
            vec![started("r", &[]), finished("r", RunOutcome::Completed)]
        };
        store.append(&t, events).unwrap();
        let disk: serde_json::Value =
            serde_json::from_slice(&std::fs::read(dir.path().join("threads/t/card.json")).unwrap())
                .unwrap();
        assert!(
            disk["fold"]["counters"]["inputs"].as_u64().unwrap() > 0
                || disk["fold"]["counters"]["runs"].as_u64().unwrap() > 0
        );
        drop(store);
        std::fs::remove_file(dir.path().join("cards.sqlite")).unwrap();
        let (store, report) = open(dir.path());
        assert!(report.refolded.is_empty(), "{report:?}");
        let fold = store.fold(&t).unwrap().unwrap();
        assert_eq!(
            (fold.counters.inputs, fold.counters.runs),
            if is_input { (1, 0) } else { (0, 1) }
        );
        assert_locked(&store, &t);
    }
}

// A synthetic complete checkpoint permits testing each independent lock, including engine_ref
// with zero counters, a state current normal writers cannot produce by themselves.
#[test]
fn checkpoint_recovery_preserves_each_lock() {
    for condition in ["input", "run", "engine_ref"] {
        let dir = tempfile::tempdir().unwrap();
        let t = tid("t");
        let (store, _) = open(dir.path());
        store
            .create_thread(Some(t.clone()), created("test", "/w"))
            .unwrap();
        if condition == "input" {
            store.append(&t, vec![input("i", "x")]).unwrap();
        }
        if condition == "run" {
            store
                .append(
                    &t,
                    vec![started("r", &[]), finished("r", RunOutcome::Completed)],
                )
                .unwrap();
        }
        let mut card = store.card(&t).unwrap().unwrap();
        let fold = store.fold(&t).unwrap().unwrap();
        if condition == "engine_ref" {
            card.engine_ref = Some(EngineRef {
                driver: EngineDriver::Codex,
                id: "session".into(),
            });
        }
        card.applied_seq = 1;
        let log_path = dir.path().join("threads/t/goat.jsonl");
        let original = std::fs::read_to_string(&log_path).unwrap();
        let header = original.lines().next().unwrap().to_owned();
        let line = LogLine::new(
            card.applied_seq,
            card.updated_at.clone(),
            LogEvent::Checkpoint(Box::new(Checkpoint { card, fold })),
        );
        drop(store);
        std::fs::write(
            &log_path,
            format!("{}\n{}\n", header, serde_json::to_string(&line).unwrap()),
        )
        .unwrap();
        std::fs::remove_file(dir.path().join("threads/t/card.json")).unwrap();
        std::fs::remove_file(dir.path().join("cards.sqlite")).unwrap();
        let (store, report) = open(dir.path());
        assert!(
            report.refolded.contains(&"t".to_string()),
            "{condition}: {report:?}"
        );
        let fold = store.fold(&t).unwrap().unwrap();
        let card = store.card(&t).unwrap().unwrap();
        match condition {
            "input" => assert_eq!((fold.counters.inputs, fold.counters.runs), (1, 0)),
            "run" => assert_eq!((fold.counters.inputs, fold.counters.runs), (0, 1)),
            _ => {
                assert_eq!((fold.counters.inputs, fold.counters.runs), (0, 0));
                assert!(card.engine_ref.is_some());
            }
        }
        assert_locked(&store, &t);
    }
}

#[test]
fn compacted_checkpoint_recovery_refuses_provider_change() {
    for with_input in [true, false] {
        let dir = tempfile::tempdir().unwrap();
        let t = tid("t");
        let opts = goat2_thread_store::StoreOptions {
            compact_bytes: 1,
            ..Default::default()
        };
        let (store, _) = goat2_thread_store::Store::open(dir.path(), opts).unwrap();
        store
            .create_thread(Some(t.clone()), created("test", "/w"))
            .unwrap();
        let mut events = Vec::new();
        if with_input {
            events.push(input("i", "x"));
        }
        events.push(started("r", &[]));
        events.push(finished("r", RunOutcome::Completed));
        store.append(&t, events).unwrap();
        let hot = std::fs::read_to_string(dir.path().join("threads/t/goat.jsonl")).unwrap();
        let first: LogLine = serde_json::from_str(hot.lines().nth(1).unwrap()).unwrap();
        assert!(matches!(first.event, LogEvent::Checkpoint(_)));
        drop(store);
        std::fs::remove_file(dir.path().join("threads/t/card.json")).unwrap();
        std::fs::remove_file(dir.path().join("cards.sqlite")).unwrap();
        let (store, report) = open(dir.path());
        assert!(report.refolded.contains(&"t".to_owned()), "{report:?}");
        let fold = store.fold(&t).unwrap().unwrap();
        assert_eq!(fold.counters.runs, 1);
        assert_eq!(fold.counters.inputs, u64::from(with_input));
        assert_locked(&store, &t);
    }
}
