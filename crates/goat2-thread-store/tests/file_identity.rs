//! The hot log's identity check (store.rs `file_id` / `check_recovery_head`) works on every
//! platform: unix by device and inode, Windows by volume serial number and file id of the open
//! handle. Before it, Windows refused every recovery check ("cannot be verified on this
//! platform"), which broke merge-back, fork and recovery on Windows hosts.

mod common;

use common::*;
use goat2_thread_store::StoreError;

fn detail(err: StoreError) -> String {
    match err {
        StoreError::CorruptLog { detail, .. } => detail,
        other => panic!("expected CorruptLog, got {other:?}"),
    }
}

#[test]
fn recovery_head_verifies_the_store_own_log() {
    let dir = tempfile::tempdir().unwrap();
    let (store, _) = open(dir.path());
    let id = tid("t");
    store
        .create_thread(Some(id.clone()), created("a", "/w"))
        .unwrap();
    let boundary = store.recovery_boundary(&id).unwrap();
    store
        .append_recovery_checked(&id, &boundary, vec![renamed("b")])
        .unwrap();
    let (upper, lines) = store.recovery_scan(&id, &boundary).unwrap();
    assert_eq!(upper.seq, boundary.seq + 1);
    assert_eq!(lines.len(), 1);
}

#[test]
fn recovery_head_detects_a_same_length_replacement_by_identity() {
    let dir = tempfile::tempdir().unwrap();
    let (store, _) = open(dir.path());
    let id = tid("t");
    store
        .create_thread(Some(id.clone()), created("a", "/w"))
        .unwrap();
    let boundary = store.recovery_boundary(&id).unwrap();
    // Same bytes, another file: only the identity tells them apart.
    let path = log_path(dir.path(), "t");
    let copy = path.with_extension("copy");
    std::fs::write(&copy, std::fs::read(&path).unwrap()).unwrap();
    std::fs::rename(&copy, &path).unwrap();
    let err = store.recovery_boundary(&id).unwrap_err();
    assert_eq!(detail(err), "recovery log identity changed");
    let err = store
        .append_recovery_checked(&id, &boundary, vec![renamed("bad")])
        .unwrap_err();
    assert_eq!(detail(err), "recovery log identity changed");
}

#[test]
fn recovery_head_detects_a_truncated_log() {
    let dir = tempfile::tempdir().unwrap();
    let (store, _) = open(dir.path());
    let id = tid("t");
    store
        .create_thread(Some(id.clone()), created("a", "/w"))
        .unwrap();
    store.append(&id, vec![renamed("b")]).unwrap();
    store.recovery_boundary(&id).unwrap();
    let path = log_path(dir.path(), "t");
    let len = std::fs::metadata(&path).unwrap().len();
    let file = std::fs::OpenOptions::new().write(true).open(&path).unwrap();
    file.set_len(len - 3).unwrap();
    drop(file);
    let err = store.recovery_boundary(&id).unwrap_err();
    assert_eq!(detail(err), "recovery log length changed");
}
