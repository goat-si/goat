mod common;
use common::*;
use goat2_thread_store::{contract::*, testing};
use serde_json::{Value, json};

fn change(value: Value) -> LogEvent {
    LogEvent::ThreadChanged(Box::new(serde_json::from_value(value).unwrap()))
}
fn pending(id: &str) -> Value {
    json!({"titleRegeneration":{"requestId":id,"startedAt":"2026-11-30T00:00:00Z"}})
}
fn result(id: &str, outcome: &str) -> Value {
    json!({"lastTitleRegeneration":{"requestId":id,"outcome":outcome,"completedAt":"2026-11-30T00:01:00Z"}})
}

#[test]
fn validation_and_fold_fence_stale_results() {
    let dir = tempfile::tempdir().unwrap();
    let id = tid("c57");
    let (store, _) = open(dir.path());
    store
        .create_thread(Some(id.clone()), created("original", "/w"))
        .unwrap();
    store.append(&id, vec![change(pending("a"))]).unwrap();
    assert_eq!(
        serde_json::to_value(store.card(&id).unwrap().unwrap()).unwrap()["titleRegeneration"]["requestId"],
        "a"
    );
    assert!(store.append(&id, vec![change(pending("b"))]).is_err());
    assert!(
        store
            .append(&id, vec![change(result("a", "renamed"))])
            .is_err()
    );
    let mut invalid = result("a", "failed");
    invalid["title"] = json!("bad");
    assert!(store.append(&id, vec![change(invalid)]).is_err());
    let mut stale = result("b", "renamed");
    stale["title"] = json!("bad");
    stale["titleSource"] = json!("auto");
    assert!(store.append(&id, vec![change(stale)]).is_err());
    store
        .append(&id, vec![change(result("b", "failed"))])
        .unwrap();
    assert_eq!(
        serde_json::to_value(store.card(&id).unwrap().unwrap()).unwrap()["titleRegeneration"]["requestId"],
        "a"
    );
    let mut renamed = result("a", "renamed");
    renamed["title"] = json!("generated");
    renamed["titleSource"] = json!("auto");
    store.append(&id, vec![change(renamed)]).unwrap();
    let card = store.card(&id).unwrap().unwrap();
    let value = serde_json::to_value(&card).unwrap();
    assert!(value.get("titleRegeneration").is_none());
    assert_eq!(value["title"], "generated");
    assert_eq!(value["lastTitleRegeneration"]["requestId"], "a");
    assert!(same_card(&card, &replay(dir.path(), "c57").0));
}

#[test]
fn clean_pending_regeneration_is_settled_once_on_restart() {
    let dir = tempfile::tempdir().unwrap();
    let id = tid("c57restart");
    let (store, _) = open(dir.path());
    store
        .create_thread(Some(id.clone()), created("original", "/w"))
        .unwrap();
    store.append(&id, vec![change(pending("a"))]).unwrap();
    store.flush().unwrap();
    testing::crash(store);
    let (store, _) = open(dir.path());
    let card = store.card(&id).unwrap().unwrap();
    let value = serde_json::to_value(&card).unwrap();
    assert!(value.get("titleRegeneration").is_none());
    assert_eq!(value["lastTitleRegeneration"]["requestId"], "a");
    assert_eq!(value["lastTitleRegeneration"]["outcome"], "failed");
    assert_eq!(
        value["lastTitleRegeneration"]["message"],
        "The host restarted before the title was generated."
    );
    assert!(same_card(&card, &replay(dir.path(), "c57restart").0));
    let log = log_text(dir.path(), "c57restart");
    drop(store);
    let (_store, _) = open(dir.path());
    assert_eq!(log, log_text(dir.path(), "c57restart"));
}

#[test]
fn restart_settles_title_before_active_run_in_same_batch() {
    let dir = tempfile::tempdir().unwrap();
    let id = tid("both");
    let (store, _) = open(dir.path());
    store
        .create_thread(Some(id.clone()), created("original", "/w"))
        .unwrap();
    store
        .append(
            &id,
            vec![
                change(pending("a")),
                input("i", "hello"),
                started("run", &["i"]),
            ],
        )
        .unwrap();
    store.flush().unwrap();
    testing::crash(store);
    let (store, report) = open(dir.path());
    assert_eq!(report.settled.len(), 1);
    let log = log_text(dir.path(), "both");
    let completion = log
        .find("The host restarted before the title was generated.")
        .unwrap();
    let finished = log.find("run.finished").unwrap();
    assert!(completion < finished);
    assert!(same_card(
        &store.card(&id).unwrap().unwrap(),
        &replay(dir.path(), "both").0
    ));
}

#[test]
fn store_rejects_bad_timestamps_with_fixed_errors() {
    let dir = tempfile::tempdir().unwrap();
    let id = tid("badtime");
    let (store, _) = open(dir.path());
    store
        .create_thread(Some(id.clone()), created("original", "/w"))
        .unwrap();
    let mut started: ThreadChanged = serde_json::from_value(pending("a")).unwrap();
    started.title_regeneration.as_mut().unwrap().started_at = "SECRET_SENTINEL".into();
    let err = store
        .append(&id, vec![LogEvent::ThreadChanged(Box::new(started))])
        .unwrap_err()
        .to_string();
    assert!(
        err.contains("startedAt is not an RFC 3339 timestamp") && !err.contains("SECRET_SENTINEL")
    );
    let mut completed: ThreadChanged = serde_json::from_value(result("a", "failed")).unwrap();
    completed
        .last_title_regeneration
        .as_mut()
        .unwrap()
        .completed_at = "SECRET_SENTINEL".into();
    let err = store
        .append(&id, vec![LogEvent::ThreadChanged(Box::new(completed))])
        .unwrap_err()
        .to_string();
    assert!(
        err.contains("completedAt is not an RFC 3339 timestamp")
            && !err.contains("SECRET_SENTINEL")
    );
}

#[test]
fn stale_completions_cannot_change_other_card_fields() {
    let dir = tempfile::tempdir().unwrap();
    let id = tid("stale");
    let (store, _) = open(dir.path());
    store
        .create_thread(Some(id.clone()), created("person title", "/w"))
        .unwrap();
    store
        .append(
            &id,
            vec![
                change(json!({"titleSource":"person"})),
                change(pending("current")),
            ],
        )
        .unwrap();
    for outcome in ["failed", "unchanged"] {
        for extra in [
            json!({"titleSource":"auto"}),
            json!({"archivedAt":"2026-11-30T00:00:00Z"}),
            json!({"titleRegeneration":{"requestId":"another","startedAt":"2026-11-30T00:00:00Z"}}),
        ] {
            let mut value = result("old", outcome);
            value
                .as_object_mut()
                .unwrap()
                .extend(extra.as_object().unwrap().clone());
            let before = store.card(&id).unwrap().unwrap();
            let error = store
                .append(&id, vec![change(value)])
                .unwrap_err()
                .to_string();
            assert!(
                error.contains("stale title regeneration completion cannot change other fields"),
                "{error}"
            );
            assert_eq!(store.card(&id).unwrap().unwrap(), before);
        }
        store
            .append(&id, vec![change(result("old", outcome))])
            .unwrap();
        let card = serde_json::to_value(store.card(&id).unwrap().unwrap()).unwrap();
        assert_eq!(card["titleSource"], "person");
        assert_eq!(card["titleRegeneration"]["requestId"], "current");
        assert_eq!(card["lastTitleRegeneration"]["requestId"], "old");
    }
}
