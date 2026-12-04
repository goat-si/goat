//! P0-02.4 (GOAT 1 #3865): GOAT 1 kept every superseded update of a settled thread, so history
//! grew to 20x its budget. The store keeps finished items only, and the one line it writes per run on
//! its own (`checkpoint` after `run.finished`) copies the current card and fold, which hold
//! present state rather than history: a long thread's checkpoint is as small as a short one's, so a
//! thread's log grows with what was said and done, not with how often it ran.

mod common;

use common::*;
use goat2_thread_store::{Store, StoreOptions};

const RUNS: usize = 300;

#[test]
fn a_checkpoint_does_not_grow_with_the_number_of_runs_before_it() {
    let dir = tempfile::tempdir().unwrap();
    let (store, _) = Store::open(
        dir.path(),
        StoreOptions {
            fsync: false,
            ..Default::default()
        },
    )
    .unwrap();
    let t = tid("long");
    store
        .create_thread(Some(t.clone()), created("long", "/w"))
        .unwrap();
    for n in 0..RUNS {
        store
            .append(
                &t,
                full_run(&format!("r{n}"), &format!("i{n}"), "the same answer"),
            )
            .unwrap();
    }
    store.close().unwrap();

    let checkpoints: Vec<usize> = log_text(dir.path(), "long")
        .lines()
        .filter(|line| line.contains("\"type\":\"checkpoint\""))
        .map(str::len)
        .collect();
    assert_eq!(checkpoints.len(), RUNS, "one checkpoint per finished run");
    let (tenth, last) = (checkpoints[9], checkpoints[RUNS - 1]);
    // Only counters, seqs and ids gain digits between run 10 and run 300.
    assert!(
        last <= tenth + 64,
        "checkpoint after run 10: {tenth} bytes, after run {RUNS}: {last} bytes"
    );
}
