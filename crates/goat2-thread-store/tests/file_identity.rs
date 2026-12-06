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

fn open_capped(dir: &std::path::Path, cap: usize) -> goat2_thread_store::Store {
    goat2_thread_store::Store::open(
        dir,
        goat2_thread_store::StoreOptions {
            max_open_logs: cap,
            ..Default::default()
        },
    )
    .unwrap()
    .0
}

fn fail_file_id(store: &goat2_thread_store::Store, on: bool) {
    goat2_thread_store::testing::set_faults(
        store,
        goat2_thread_store::Faults {
            fail_file_id: on,
            ..Default::default()
        },
    );
}

/// Review R1 P1-a: once the store recorded the hot log's identity, a reopened append handle whose
/// identity cannot be read is refused (nothing appended) and the recorded identity is kept, so a
/// file swapped in meanwhile is still caught once lookups work again.
#[test]
fn a_failed_identity_lookup_refuses_the_reopened_handle_and_keeps_the_identity() {
    for replaced in [false, true] {
        let dir = tempfile::tempdir().unwrap();
        let store = open_capped(dir.path(), 1);
        let (t, u) = (tid("t"), tid("u"));
        store
            .create_thread(Some(t.clone()), created("t", "/w"))
            .unwrap();
        store
            .create_thread(Some(u.clone()), created("u", "/w"))
            .unwrap();
        store.append(&t, vec![input("i1", "one")]).unwrap();
        let before = goat2_thread_store::testing::log_identity(&store, &t);
        assert!(before.is_some(), "identity recorded on this platform");
        // u's append closes t's handle.
        store.append(&u, vec![input("j1", "one")]).unwrap();
        let path = log_path(dir.path(), "t");
        if replaced {
            let copy = path.with_extension("copy");
            std::fs::write(&copy, std::fs::read(&path).unwrap()).unwrap();
            std::fs::rename(&copy, &path).unwrap();
        }
        let bytes = std::fs::read(&path).unwrap();
        fail_file_id(&store, true);
        let err = store.append(&t, vec![input("i2", "two")]).unwrap_err();
        assert!(
            matches!(&err, StoreError::CorruptLog { detail, .. } if detail.contains("identity")),
            "replaced={replaced}: {err:?}"
        );
        assert_eq!(std::fs::read(&path).unwrap(), bytes, "nothing appended");
        assert_eq!(
            goat2_thread_store::testing::log_identity(&store, &t),
            before,
            "recorded identity kept"
        );
        let err = store.recovery_boundary(&t).unwrap_err();
        assert!(matches!(err, StoreError::CorruptLog { .. }), "{err:?}");
        fail_file_id(&store, false);
        let next = store.append(&t, vec![input("i3", "three")]);
        if replaced {
            let err = next.unwrap_err();
            assert!(
                matches!(&err, StoreError::CorruptLog { detail, .. } if detail.contains("outside the store")),
                "{err:?}"
            );
            assert_eq!(std::fs::read(&path).unwrap(), bytes, "nothing appended");
        } else {
            // A failed lookup is not a replacement: the thread appends again once it works.
            next.unwrap();
            store.recovery_boundary(&t).unwrap();
        }
    }
}

/// Review R2 P1: the first writer of a slot (after open, or after the store's own compaction swap)
/// must read an identity before it may append; an unreadable one refuses (nothing written, the
/// thread stays usable) until a lookup works, and a file swapped in meanwhile is never appended to
/// while the identity stays unreadable.
#[test]
fn a_first_writer_without_an_identity_refuses_until_one_is_read() {
    let dir = tempfile::tempdir().unwrap();
    let t = tid("t");
    {
        let store = open_capped(dir.path(), 1);
        store
            .create_thread(Some(t.clone()), created("t", "/w"))
            .unwrap();
    }
    let store = open_capped(dir.path(), 1);
    let path = log_path(dir.path(), "t");
    let bytes = std::fs::read(&path).unwrap();
    fail_file_id(&store, true);
    let err = store.append(&t, vec![input("i1", "one")]).unwrap_err();
    assert!(
        matches!(&err, StoreError::CorruptLog { detail, .. } if detail.contains("NTFS or ReFS")),
        "{err:?}"
    );
    assert_eq!(std::fs::read(&path).unwrap(), bytes, "nothing appended");
    assert_eq!(goat2_thread_store::testing::log_identity(&store, &t), None);
    // A same-length file swapped in while the identity stays unreadable is never appended to.
    let copy = path.with_extension("copy");
    std::fs::write(&copy, &bytes).unwrap();
    std::fs::rename(&copy, &path).unwrap();
    assert!(store.append(&t, vec![input("i2", "two")]).is_err());
    assert!(store.recovery_boundary(&t).is_err());
    assert_eq!(std::fs::read(&path).unwrap(), bytes, "nothing appended");
    assert_eq!(goat2_thread_store::testing::log_identity(&store, &t), None);
    // Once a lookup works the thread appends again and records the identity.
    fail_file_id(&store, false);
    store.append(&t, vec![input("i3", "three")]).unwrap();
    assert!(goat2_thread_store::testing::log_identity(&store, &t).is_some());
    store.recovery_boundary(&t).unwrap();
}

/// Final delta check P1: creating a thread runs the same volume + handle-identity check before the
/// log is written; a refusal leaves no thread, no log, no folder, no index row and no announcement,
/// and the same id can be created once the check passes.
fn assert_create_refused(faults: goat2_thread_store::Faults, expect: &str) {
    let dir = tempfile::tempdir().unwrap();
    let t = tid("t");
    {
        let store = open_capped(dir.path(), 4);
        goat2_thread_store::testing::set_faults(&store, faults);
        let (_, cards) = store.subscribe_cards(None);
        let err = store
            .create_thread(Some(t.clone()), created("t", "/w"))
            .unwrap_err();
        let StoreError::CorruptLog { detail, .. } = &err else {
            panic!("{err:?}");
        };
        for needle in [expect, "NTFS or ReFS", "GOAT2_DATA_DIR", "--data-dir"] {
            assert!(detail.contains(needle), "{needle}: {detail}");
        }
        assert!(store.card(&t).unwrap().is_none());
        assert!(
            !dir.path().join("threads").join("t").exists(),
            "no folder or log"
        );
        assert!(cards.try_recv().is_err(), "nothing announced");
    }
    let (store, report) = open(dir.path());
    assert_eq!(report.threads, 0, "no index row");
    assert!(
        report.abandoned_creates.is_empty(),
        "creation intent removed: {:?}",
        report.abandoned_creates
    );
    assert!(report.repaired.is_empty(), "{:?}", report.repaired);
    assert!(store.card(&t).unwrap().is_none());
    store
        .create_thread(Some(t.clone()), created("t", "/w"))
        .unwrap();
    assert!(goat2_thread_store::testing::log_identity(&store, &t).is_some());
    store.append(&t, vec![input("i1", "one")]).unwrap();
}

#[test]
fn create_thread_refuses_when_the_new_log_has_no_identity() {
    assert_create_refused(
        goat2_thread_store::Faults {
            fail_file_id: true,
            ..Default::default()
        },
        "identity lookup failed",
    );
}

#[test]
fn create_thread_refuses_on_an_unsupported_volume() {
    assert_create_refused(
        goat2_thread_store::Faults {
            fake_unsupported_volume: true,
            ..Default::default()
        },
        "an exFAT volume",
    );
}
