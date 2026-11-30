mod common;

use common::*;
use goat2_thread_store::{StoreError, contract::*};

fn accepted() -> InputAccepted {
    let LogEvent::InputAccepted(event) = input("i", "summary") else {
        unreachable!()
    };
    event
}

fn source() -> MergeBackSource {
    MergeBackSource {
        thread_id: tid("fork"),
        epoch: Epoch::new("epoch"),
        seq: 1,
        run_id: None,
    }
}

fn append(event: InputAccepted) -> Result<(), StoreError> {
    let dir = tempfile::tempdir().unwrap();
    let (store, _) = open(dir.path());
    let thread = tid("target");
    store
        .create_thread(Some(thread.clone()), created("target", "/w"))
        .unwrap();
    store
        .append(&thread, vec![LogEvent::InputAccepted(event)])
        .map(|_| ())
}

#[test]
fn rejects_unknown_kind() {
    let mut event = accepted();
    event.kind = Some(InputKind::Unknown("future".into()));
    assert!(matches!(append(event), Err(StoreError::InvalidEvent(_))));
}

#[test]
fn rejects_source_without_merge_back_kind() {
    let mut event = accepted();
    event.source = Some(source());
    assert!(matches!(append(event), Err(StoreError::InvalidEvent(_))));
}

#[test]
fn rejects_hash_without_merge_back_kind() {
    let mut event = accepted();
    event.request_hash = Some("a".repeat(64));
    assert!(matches!(append(event), Err(StoreError::InvalidEvent(_))));
}

#[test]
fn rejects_merge_back_without_source() {
    let mut event = accepted();
    event.kind = Some(InputKind::MergeBack);
    event.request_hash = Some("a".repeat(64));
    assert!(matches!(append(event), Err(StoreError::InvalidEvent(_))));
}

#[test]
fn rejects_merge_back_without_hash() {
    let mut event = accepted();
    event.kind = Some(InputKind::MergeBack);
    event.source = Some(source());
    assert!(matches!(append(event), Err(StoreError::InvalidEvent(_))));
}

#[test]
fn accepts_complete_merge_back() {
    let mut event = accepted();
    event.kind = Some(InputKind::MergeBack);
    event.source = Some(source());
    event.request_hash = Some("a".repeat(64));
    append(event).unwrap();
}
