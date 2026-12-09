//! P4-B: the store tells its flusher when something waits for `flush`, so an idle host can sleep
//! instead of flushing on a timer, and a cache write that fails is still retried.

mod common;

use common::*;
use goat2_thread_store::{Faults, testing};
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

fn counting_waker(store: &goat2_thread_store::Store) -> Arc<AtomicUsize> {
    let calls = Arc::new(AtomicUsize::new(0));
    let seen = calls.clone();
    store.set_flush_waker(Arc::new(move || {
        seen.fetch_add(1, Ordering::SeqCst);
    }));
    calls
}

#[test]
fn an_idle_store_never_wakes_its_flusher_and_a_batched_card_does() {
    let dir = tempfile::tempdir().unwrap();
    let (store, _) = open(dir.path());
    let t = tid("t");
    store
        .create_thread(Some(t.clone()), created("t", "/w"))
        .unwrap();
    store
        .append(
            &t,
            vec![input("i1", "x"), started("r1", &["i1"]), accepted("r1")],
        )
        .unwrap();
    let calls = counting_waker(&store);
    assert_eq!(
        calls.load(Ordering::SeqCst),
        1,
        "registration flushes what open left"
    );
    store.flush().unwrap();
    store.flush().unwrap();
    assert_eq!(calls.load(Ordering::SeqCst), 1, "nothing to write: no wake");

    // An in-run item is batched until the next flush: the flusher is woken for it.
    store.append(&t, vec![answer("r1", "a1", "hello")]).unwrap();
    assert_eq!(calls.load(Ordering::SeqCst), 2);
    store.flush().unwrap();
    assert_eq!(calls.load(Ordering::SeqCst), 2, "flushed: idle again");
}

#[test]
fn a_cache_write_that_fails_wakes_the_flusher_until_it_is_written() {
    let dir = tempfile::tempdir().unwrap();
    let (store, _) = open(dir.path());
    let t = tid("t");
    store
        .create_thread(Some(t.clone()), created("t", "/w"))
        .unwrap();
    store
        .append(
            &t,
            vec![input("i1", "x"), started("r1", &["i1"]), accepted("r1")],
        )
        .unwrap();
    let calls = counting_waker(&store);
    store.append(&t, vec![answer("r1", "a1", "hello")]).unwrap();
    let before = calls.load(Ordering::SeqCst);
    testing::set_faults(
        &store,
        Faults {
            fail_cache_writes: true,
            ..Faults::default()
        },
    );
    assert!(store.flush().is_err());
    assert!(
        calls.load(Ordering::SeqCst) > before,
        "a failed cache write asks for another flush"
    );
    testing::set_faults(&store, Faults::default());
    store.flush().unwrap();
    let written = calls.load(Ordering::SeqCst);
    store.flush().unwrap();
    assert_eq!(
        calls.load(Ordering::SeqCst),
        written,
        "written: no more wakes"
    );
}
