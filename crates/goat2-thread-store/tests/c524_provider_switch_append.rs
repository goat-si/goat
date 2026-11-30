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
