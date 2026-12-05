//! The write gate's new API and report fields (goat2_win_store_write_gate): the guard for writes
//! from outside the store, the read-only report, and the creation cleanup that keeps its intent.
//! These need hooks or API added on this branch, so they cannot run at 682014fef59; the behaviour
//! each one pins was checked red with the hook alone (lane doc test table).

mod common;

use std::path::Path;

use common::*;
use goat2_thread_store::{Faults, Store, StoreError, StoreOptions, testing};

fn refused(err: &StoreError) -> bool {
    matches!(err, StoreError::CorruptLog { detail, .. } if detail.starts_with("the identity of goat.jsonl could not be read"))
}

fn open_faults(dir: &Path, faults: Faults) -> (Store, goat2_thread_store::StartupReport) {
    Store::open(
        dir,
        StoreOptions {
            max_open_logs: 1,
            faults,
            ..Default::default()
        },
    )
    .unwrap()
}

/// #22: when the cleanup after an identity refusal cannot remove the empty log, the creation
/// intent stays, so the next start abandons the create and the id can be used again. At
/// 682014fef59 the intent was deleted anyway and the id stayed taken by an unindexed folder.
#[test]
fn a_failed_create_cleanup_keeps_the_creation_intent() {
    let dir = tempfile::tempdir().unwrap();
    let (store, _) = open_faults(
        dir.path(),
        Faults {
            fail_file_id: true,
            fail_create_cleanup: true,
            ..Default::default()
        },
    );
    let err = store
        .create_thread(Some(tid("t")), created("t", "/w"))
        .unwrap_err();
    assert!(refused(&err), "{err:?}");
    assert!(
        log_path(dir.path(), "t").exists(),
        "the hook kept the empty log"
    );
    testing::crash(store);
    let (store, report) = open(dir.path());
    assert_eq!(report.abandoned_creates, vec!["t".to_string()]);
    store
        .create_thread(Some(tid("t")), created("t", "/w"))
        .unwrap();
}

/// The cleanup that succeeds still removes the intent, the empty log and the folder.
#[test]
fn a_create_refusal_cleans_up_completely_when_it_can() {
    let dir = tempfile::tempdir().unwrap();
    let (store, _) = open_faults(
        dir.path(),
        Faults {
            fail_file_id: true,
            ..Default::default()
        },
    );
    let err = store
        .create_thread(Some(tid("t")), created("t", "/w"))
        .unwrap_err();
    assert!(refused(&err), "{err:?}");
    assert!(!dir.path().join("threads").join("t").exists());
    testing::crash(store);
    let (_store, report) = open(dir.path());
    assert!(report.abandoned_creates.is_empty());
}

/// Decision 2: `with_thread_write_gate` runs the write only after V + LH, under the thread's lock;
/// a refusal is the append's error and the closure never runs.
#[test]
fn the_thread_write_gate_refuses_like_an_append_and_runs_the_write_otherwise() {
    let dir = tempfile::tempdir().unwrap();
    let (store, _) = open_faults(dir.path(), Faults::default());
    for name in ["t", "u"] {
        store
            .create_thread(Some(tid(name)), created(name, "/w"))
            .unwrap();
    }
    // u's create closed t's handle.
    let dir_seen = store
        .with_thread_write_gate(&tid("t"), |dir| dir.to_path_buf())
        .unwrap();
    assert_eq!(dir_seen, dir.path().join("threads").join("t"));
    store.append(&tid("u"), vec![renamed("evict t")]).unwrap();
    for faults in [
        Faults {
            fail_file_id: true,
            ..Default::default()
        },
        Faults {
            fake_unsupported_volume: true,
            ..Default::default()
        },
    ] {
        testing::set_faults(&store, faults);
        let mut ran = false;
        let err = store
            .with_thread_write_gate(&tid("t"), |_| ran = true)
            .unwrap_err();
        assert!(refused(&err), "{err:?}");
        assert!(!ran, "the write ran after a refusal");
        let append = store.append(&tid("t"), vec![renamed("x")]).unwrap_err();
        assert_eq!(err.to_string(), append.to_string(), "the same refusal");
    }
    testing::set_faults(&store, Faults::default());
    let missing = store
        .with_thread_write_gate(&tid("nope"), |_| ())
        .unwrap_err();
    assert!(
        matches!(missing, StoreError::ThreadMissing(_)),
        "{missing:?}"
    );
}

/// Decision 1: a read-only open says so and lists what it left untouched.
#[test]
fn a_read_only_open_reports_what_it_left_untouched() {
    let dir = tempfile::tempdir().unwrap();
    {
        let (store, _) = open(dir.path());
        store
            .create_thread(Some(tid("active")), created("active", "/w"))
            .unwrap();
        store
            .append(
                &tid("active"),
                vec![input("i1", "go"), started("r1", &["i1"])],
            )
            .unwrap();
        store
            .create_thread(Some(tid("torn")), created("torn", "/w"))
            .unwrap();
        store
            .append(&tid("torn"), vec![input("j1", "one")])
            .unwrap();
        // A clean close: the index is current, so the read-only open reads it as it is and the
        // torn thread is first checked at its first touch.
        drop(store);
    }
    append_raw(dir.path(), "torn", br#"{"seq":3,"at":"#);
    let (store, report) = open_faults(
        dir.path(),
        Faults {
            fake_unsupported_volume: true,
            ..Default::default()
        },
    );
    assert!(
        report
            .read_only
            .as_deref()
            .is_some_and(|m| m.contains("exFAT"))
    );
    assert!(report.settled.is_empty());
    assert!(
        report
            .untouched
            .iter()
            .any(|p| p.thread_id == "active" && p.detail.contains("not settled")),
        "{:?}",
        report.untouched
    );
    // The torn thread is checked at first touch: its tail is read up to the last full line, and
    // the repair it may not make is reported (review R1: a first touch's note is not dropped).
    let card = store.card(&tid("torn")).unwrap().unwrap();
    assert_eq!(card.applied_seq, 2);
    assert!(
        store
            .untouched()
            .iter()
            .any(|p| p.thread_id == "torn" && p.detail.contains("incomplete bytes")),
        "{:?}",
        store.untouched()
    );
    drop(store);
    // Without the index the rebuild meets the torn tail first and reports it.
    std::fs::remove_file(dir.path().join("cards.sqlite")).unwrap();
    let (_store, report) = open_faults(
        dir.path(),
        Faults {
            fake_unsupported_volume: true,
            ..Default::default()
        },
    );
    assert!(
        report
            .untouched
            .iter()
            .any(|p| p.thread_id == "torn" && p.detail.contains("incomplete bytes")),
        "{:?}",
        report.untouched
    );
}

/// A refused settlement (identity unavailable at open) is reported as untouched.
#[test]
fn a_refused_settlement_is_reported_untouched() {
    let dir = tempfile::tempdir().unwrap();
    {
        let (store, _) = open(dir.path());
        store
            .create_thread(Some(tid("t")), created("t", "/w"))
            .unwrap();
        store
            .append(&tid("t"), vec![input("i1", "go"), started("r1", &["i1"])])
            .unwrap();
        testing::crash(store);
    }
    let (_store, report) = open_faults(
        dir.path(),
        Faults {
            fail_file_id: true,
            ..Default::default()
        },
    );
    assert!(report.read_only.is_none());
    assert!(
        report.untouched.iter().any(|p| p.thread_id == "t"),
        "{:?}",
        report.untouched
    );
}
