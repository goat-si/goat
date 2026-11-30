//! C5-24 (G16): until lane A builds the provider-move fold, this store refuses `provider.switched`
//! and a `handoff` item on append, so none of its logs carries a move it would not fold.
mod common;
use common::*;
use goat2_thread_store::StoreError;
use goat2_thread_store::contract::*;
use serde_json::json;

#[test]
fn a_provider_move_and_a_handoff_item_are_refused_on_append_until_the_fold_lands() {
    let dir = tempfile::tempdir().unwrap();
    let (store, _) = open(dir.path());
    let thread = tid("t");
    store
        .create_thread(Some(thread.clone()), created("b", "/w"))
        .unwrap();
    store
        .append(&thread, vec![input("i", "q"), started("r", &["i"])])
        .unwrap();
    let handoff = item(
        "r",
        "h",
        json!({"type": "handoff", "contextHandoffId": "handoff-1", "fromProviderInstanceIds": ["codex"],
            "toProviderInstanceId": "claude", "strategy": "full_thread_summary", "handoffStatus": "ready"}),
    );
    let err = store.append(&thread, vec![handoff]).unwrap_err();
    assert!(
        matches!(err, StoreError::InvalidEvent(ref s) if s.contains("item.type")),
        "{err:?}"
    );
    store
        .append(&thread, vec![finished("r", RunOutcome::Completed)])
        .unwrap();
    let switched: LogEvent = serde_json::from_value(json!({"type": "provider.switched",
        "contextHandoffId": "handoff-1", "providerInstanceId": "claude",
        "modelSelection": {"instanceId": "claude", "model": "claude-opus"},
        "fromProviderInstanceId": "codex", "fromModelSelection": {"instanceId": "codex", "model": "gpt-5"},
        "strategy": "full_thread_summary"}))
    .unwrap();
    let before = std::fs::read(log_path(dir.path(), "t")).unwrap();
    let err = store.append(&thread, vec![switched]).unwrap_err();
    assert!(
        matches!(err, StoreError::InvalidEvent(ref s) if s.contains("type")),
        "{err:?}"
    );
    assert_eq!(std::fs::read(log_path(dir.path(), "t")).unwrap(), before);
}

/// The fence (C5-24 review P1): a reader that does not fold the move stops at the v 2
/// provider.switched line, so a later run.started (the new instance's engine ref) is never folded
/// under the old instance.
#[test]
fn a_reader_without_the_fold_stops_at_a_provider_switch() {
    let dir = tempfile::tempdir().unwrap();
    let (store, _) = open(dir.path());
    let thread = tid("t");
    store
        .create_thread(Some(thread.clone()), created("b", "/w"))
        .unwrap();
    let card = store
        .append(
            &thread,
            vec![
                input("i", "q"),
                started("r", &["i"]),
                finished("r", RunOutcome::Completed),
            ],
        )
        .unwrap()
        .card;
    let switch = card.applied_seq + 1;
    drop(store);
    let lines = format!(
        "{{\"v\":2,\"seq\":{switch},\"at\":\"2026-11-28T10:00:00Z\",\"type\":\"provider.switched\",\"contextHandoffId\":\"handoff-1\",\"providerInstanceId\":\"claude\",\"modelSelection\":{{\"instanceId\":\"claude\",\"model\":\"claude-opus\"}},\"fromProviderInstanceId\":\"codex\",\"fromModelSelection\":{{\"instanceId\":\"codex\",\"model\":\"gpt-5\"}},\"strategy\":\"full_thread_summary\"}}\n{{\"v\":1,\"seq\":{next},\"at\":\"2026-11-28T10:00:01Z\",\"type\":\"run.started\",\"runId\":\"r2\",\"inputIds\":[],\"generation\":1,\"engineRef\":{{\"driver\":\"claudeAgent\",\"id\":\"claude-session\"}}}}\n",
        next = switch + 1
    );
    append_raw(dir.path(), "t", lines.as_bytes());
    let (store, _) = open(dir.path());
    assert!(
        matches!(
            store.read(&thread, None),
            Err(StoreError::UnsupportedEvent { seq, v: 2, .. }) if seq == switch
        ),
        "the switch line must stop the reader: {:?}",
        store.read(&thread, None).map(|r| r.lines.len())
    );
    assert!(matches!(
        store.append(&thread, vec![input("j", "again")]),
        Err(StoreError::UnsupportedEvent { .. })
    ));
}
