//! #7241: a thread whose log write failed is put back in use on its own, without reopening the store.

mod common;

use common::*;
use goat2_thread_store::contract::*;
use goat2_thread_store::{Faults, Store, StoreError, StoreOptions, testing};

fn failing_syncs(store: &Store, fail_log_syncs: bool) {
    testing::set_faults(
        store,
        Faults {
            fail_log_syncs,
            ..Default::default()
        },
    );
}

fn running() -> (tempfile::TempDir, Store, ThreadId) {
    let dir = tempfile::tempdir().unwrap();
    let (store, _) = open(dir.path());
    let t = tid("t");
    store
        .create_thread(Some(t.clone()), created("io", "/w"))
        .unwrap();
    store
        .append(
            &t,
            vec![input("i1", "q"), started("r1", &["i1"]), accepted("r1")],
        )
        .unwrap();
    (dir, store, t)
}

fn seqs(store: &Store, t: &ThreadId) -> Vec<u64> {
    let lines = store.read_after(t, 0).unwrap();
    lines.iter().map(|l| l.seq).collect()
}

/// The write that was reported as failed is gone, the run is settled once, and the log a restart
/// reads is the one the running store holds.
#[test]
fn a_failed_write_never_comes_back_and_the_thread_goes_on() {
    let (dir, store, t) = running();
    failing_syncs(&store, true);
    assert!(matches!(
        store.append(&t, vec![input("lost", "sent twice?")]),
        Err(StoreError::Io(_))
    ));
    assert!(log_text(dir.path(), "t").contains("sent twice?"));
    assert!(matches!(
        store.append(&t, vec![input("i2", "refused")]),
        Err(StoreError::Poisoned { .. })
    ));
    // The disk still fails: the thread stays out of use and can be tried again.
    assert!(store.recover_thread(&t).is_err());
    assert!(matches!(store.card(&t), Err(StoreError::Poisoned { .. })));
    assert!(store.recover_thread(&t).is_err());

    failing_syncs(&store, false);
    let before = store.cards_after(None).cards[0].card_seq;
    let recovered = store.recover_thread(&t).unwrap();
    let settled = recovered.settled.expect("the run was cut off");
    assert!(recovered.new_epoch.is_none());
    assert!(settled.card.card_seq > before, "readers see a newer card");
    assert_eq!(settled.lines[0].seq, 5, "the seq nobody was told about");
    assert!(matches!(&settled.lines[0].event, LogEvent::RunFinished(f)
        if f.outcome == RunOutcome::Interrupted
            && f.reason.as_deref().unwrap().contains("log could not be written")));
    assert!(!log_text(dir.path(), "t").contains("sent twice?"));
    store.append(&t, vec![input("i2", "next")]).unwrap();
    let expected: Vec<u64> = (1..=7).collect();
    assert_eq!(seqs(&store, &t), expected);
    assert!(store.flush().is_ok());
    // Nothing is open any more: a second recovery writes nothing.
    assert!(store.recover_thread(&t).unwrap().settled.is_none());

    let card = store.card(&t).unwrap().unwrap();
    drop(store);
    let (reopened, report) = open(dir.path());
    assert!(report.corrupt.is_empty() && report.settled.is_empty());
    assert_eq!(seqs(&reopened, &t), expected);
    assert_eq!(
        reopened.card(&t).unwrap().unwrap().applied_seq,
        card.applied_seq
    );
}

/// A write that stopped in the middle of a line (a full disk) leaves a longer file than the store
/// wrote: the piece is cut off.
#[test]
fn a_half_written_line_is_cut_off() {
    use std::io::Write;
    let (dir, store, t) = running();
    failing_syncs(&store, true);
    assert!(store.append(&t, vec![input("lost", "x")]).is_err());
    failing_syncs(&store, false);
    let mut log = std::fs::OpenOptions::new()
        .append(true)
        .open(log_path(dir.path(), "t"))
        .unwrap();
    log.write_all(br#"{"v":1,"seq":6,"at":"2026"#).unwrap();
    store.recover_thread(&t).unwrap().settled.unwrap();
    assert_eq!(seqs(&store, &t), (1..=6).collect::<Vec<u64>>());
}

/// A log another program replaced is not taken for the store's own.
#[test]
fn a_replaced_log_is_not_recovered() {
    let (dir, store, t) = running();
    failing_syncs(&store, true);
    assert!(store.append(&t, vec![input("lost", "x")]).is_err());
    failing_syncs(&store, false);
    let path = log_path(dir.path(), "t");
    let copy = path.with_extension("copy");
    std::fs::copy(&path, &copy).unwrap();
    std::fs::rename(&copy, &path).unwrap();
    assert!(matches!(
        store.recover_thread(&t),
        Err(StoreError::CorruptLog { .. })
    ));
    assert!(matches!(
        store.append(&t, vec![input("i2", "x")]),
        Err(StoreError::CorruptLog { .. })
    ));
}

/// A compaction that stopped between its two renames is finished by the recovery. A check that
/// fails right after that swap does not leave the thread's own new file looking like another's.
#[test]
fn an_interrupted_compaction_is_finished_by_the_recovery() {
    let dir = tempfile::tempdir().unwrap();
    let open = |compact_bytes, stop_compaction_before_swap| {
        let options = StoreOptions {
            compact_bytes,
            faults: Faults {
                stop_compaction_before_swap,
                ..Default::default()
            },
            ..Default::default()
        };
        Store::open(dir.path(), options).unwrap().0
    };
    let store = open(4 * 1024, true);
    let t = tid("t");
    store
        .create_thread(Some(t.clone()), created("io", "/w"))
        .unwrap();
    for n in 0..12 {
        let run = full_run(&format!("r{n}"), &format!("i{n}"), &"x".repeat(900));
        store.append(&t, run).unwrap();
    }
    testing::crash(store);
    // The sealed segment appears under a store that is running, as its own compaction leaves it.
    let folder = dir.path().join("threads/t");
    let segment = std::fs::read_dir(&folder)
        .unwrap()
        .map(|e| e.unwrap().path())
        .find(|p| p.to_str().unwrap().ends_with(".jsonl.zst"))
        .expect("a sealed segment");
    let aside = dir.path().join("aside");
    std::fs::rename(&segment, &aside).unwrap();
    let store = open(u64::MAX, false);
    let before = seqs(&store, &t);
    let hot = log_text(dir.path(), "t").len();
    failing_syncs(&store, true);
    assert!(store.append(&t, vec![input("lost", "x")]).is_err());
    std::fs::rename(&aside, &segment).unwrap();
    testing::set_faults(
        &store,
        Faults {
            fail_tail_check: true,
            ..Default::default()
        },
    );
    assert!(matches!(store.recover_thread(&t), Err(StoreError::Io(_))));
    assert!(
        log_text(dir.path(), "t").len() < hot,
        "the swap was finished"
    );
    failing_syncs(&store, false);
    assert!(store.recover_thread(&t).unwrap().settled.is_none());
    assert_eq!(seqs(&store, &t), before);
    store.append(&t, vec![input("next", "x")]).unwrap();
}
