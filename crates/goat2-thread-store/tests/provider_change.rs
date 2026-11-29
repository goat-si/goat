mod common;
use common::*;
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
            err.to_string()
                .contains("the engine instance can change only before the thread's first input")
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
    assert!(
        store
            .append(&t, vec![change(json!({"providerInstanceId":"claude"}))])
            .is_err()
    );
}
