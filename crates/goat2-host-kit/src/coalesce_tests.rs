//! Every wait here is on a caller count or a channel, never on elapsed time.

use std::sync::atomic::AtomicUsize;
use std::sync::mpsc;

use tokio::sync::{oneshot, watch};

use super::*;

type Numbers = Arc<Coalescer<&'static str, usize>>;

/// Counts computations and holds each one until `open` is true.
#[derive(Clone)]
struct Work {
    began: Arc<AtomicUsize>,
    open: watch::Sender<bool>,
}

impl Work {
    fn held() -> Self {
        Self {
            began: Arc::default(),
            open: watch::Sender::new(false),
        }
    }

    /// Asks for `key`; the answer is the number of the computation that made it.
    fn ask(&self, shared: &Numbers, key: &'static str) -> tokio::task::JoinHandle<usize> {
        let (shared, work) = (Arc::clone(shared), self.clone());
        tokio::spawn(async move {
            shared
                .run(key, move || async move {
                    let number = work.began.fetch_add(1, Ordering::SeqCst) + 1;
                    let _ = work.open.subscribe().wait_for(|open| *open).await;
                    number
                })
                .await
        })
    }

    fn count(&self) -> usize {
        self.began.load(Ordering::SeqCst)
    }
}

async fn until(what: impl Fn() -> bool) {
    while !what() {
        tokio::task::yield_now().await;
    }
}

#[tokio::test]
async fn identical_callers_share_one_running_and_one_following_computation() {
    let (shared, work) = (Numbers::default(), Work::held());
    let first = work.ask(&shared, "a");
    until(|| work.count() == 1).await;
    let later: Vec<_> = (0..7).map(|_| work.ask(&shared, "a")).collect();
    until(|| shared.callers(&"a") == 8).await;
    work.open.send_replace(true);
    assert_eq!(first.await.unwrap(), 1);
    for caller in later {
        assert_eq!(caller.await.unwrap(), 2, "a caller joined a running read");
    }
    assert_eq!(work.count(), 2);
    until(|| shared.callers(&"a") == 0).await;
    assert!(lock(&shared.0.keys).is_empty(), "an idle key stays");
}

#[tokio::test]
async fn an_answer_is_not_kept_for_a_later_caller() {
    let (shared, work) = (Numbers::default(), Work::held());
    work.open.send_replace(true);
    assert_eq!(work.ask(&shared, "a").await.unwrap(), 1);
    assert_eq!(work.ask(&shared, "a").await.unwrap(), 2);
}

#[tokio::test]
async fn different_keys_run_side_by_side_and_never_share() {
    let (shared, work) = (Numbers::default(), Work::held());
    let (a, b) = (work.ask(&shared, "a"), work.ask(&shared, "b"));
    until(|| work.count() == 2).await;
    work.open.send_replace(true);
    assert_ne!(a.await.unwrap(), b.await.unwrap());
}

#[tokio::test]
async fn callers_that_leave_stop_neither_the_running_nor_the_following_computation() {
    let (shared, work) = (Numbers::default(), Work::held());
    let first = work.ask(&shared, "a");
    until(|| work.count() == 1).await;
    let second = work.ask(&shared, "a");
    until(|| shared.callers(&"a") == 2).await;
    let last = work.ask(&shared, "a");
    until(|| shared.callers(&"a") == 3).await;
    first.abort();
    assert!(first.await.unwrap_err().is_cancelled());
    second.abort();
    assert!(second.await.unwrap_err().is_cancelled());
    // The first caller's task still works, and the last caller waits for its own.
    assert_eq!((work.count(), shared.callers(&"a")), (1, 2));
    work.open.send_replace(true);
    assert_eq!(last.await.unwrap(), 2);
}

#[tokio::test]
async fn a_panic_reaches_only_its_own_caller_and_frees_the_key() {
    let shared = Numbers::default();
    let (go, wait) = oneshot::channel::<()>();
    let asked = Arc::clone(&shared);
    let broken = tokio::spawn(async move {
        asked
            .run("a", move || async move {
                let _ = wait.await;
                panic!("broken read")
            })
            .await
    });
    until(|| shared.callers(&"a") == 1).await;
    let work = Work::held();
    work.open.send_replace(true);
    let waiting = work.ask(&shared, "a");
    until(|| shared.callers(&"a") == 2).await;
    go.send(()).unwrap();
    assert!(broken.await.unwrap_err().is_panic());
    assert_eq!(waiting.await.unwrap(), 1);
    assert_eq!(work.ask(&shared, "a").await.unwrap(), 2);
    until(|| shared.callers(&"a") == 0).await;
}

#[tokio::test]
async fn a_limit_over_all_keys_counts_work_whose_callers_left() {
    let shared = Numbers::default();
    let (work, places) = (Work::held(), Arc::new(tokio::sync::Semaphore::new(1)));
    let ask = |key| {
        let (shared, work, places) = (Arc::clone(&shared), work.clone(), Arc::clone(&places));
        tokio::spawn(async move {
            let place = async move { places.acquire_owned().await.unwrap() };
            let count = move |place| async move {
                let _place: tokio::sync::OwnedSemaphorePermit = place;
                let number = work.began.fetch_add(1, Ordering::SeqCst) + 1;
                let _ = work.open.subscribe().wait_for(|open| *open).await;
                number
            };
            shared.run_admitted(key, place, count).await
        })
    };
    let running = ask("a");
    until(|| work.count() == 1).await;
    running.abort();
    assert!(running.await.unwrap_err().is_cancelled());
    // The abandoned work keeps its place: another key waits, and leaving there starts nothing.
    let gone = ask("b");
    until(|| shared.callers(&"b") == 1).await;
    gone.abort();
    assert!(gone.await.unwrap_err().is_cancelled());
    let waiting = [ask("c"), ask("c")];
    until(|| shared.callers(&"c") == 2).await;
    assert_eq!(work.count(), 1);
    work.open.send_replace(true);
    for caller in waiting {
        assert_eq!(caller.await.unwrap(), 2, "waiting callers share one");
    }
    assert_eq!(work.count(), 2);
}

#[test]
fn blocking_callers_share_the_following_computation() {
    let shared = BlockingCoalescer::<&str, usize>::default();
    let began = AtomicUsize::new(0);
    let (entered, running) = mpsc::channel();
    let (go, wait) = mpsc::channel::<()>();
    let number = || began.fetch_add(1, Ordering::SeqCst) + 1;
    std::thread::scope(|scope| {
        let first = scope.spawn(|| {
            shared.run_blocking("a", move || {
                let number = number();
                entered.send(()).unwrap();
                wait.recv().unwrap();
                number
            })
        });
        running.recv().unwrap();
        let later: Vec<_> = (0..7)
            .map(|_| scope.spawn(|| shared.run_blocking("a", number)))
            .collect();
        while shared.callers(&"a") < 8 {
            std::thread::yield_now();
        }
        go.send(()).unwrap();
        assert_eq!(first.join().unwrap(), 1);
        for caller in later {
            assert_eq!(caller.join().unwrap(), 2);
        }
    });
    assert!(lock(&shared.0.keys).is_empty());
}

#[test]
fn a_blocking_panic_does_not_wedge_the_key() {
    let shared = BlockingCoalescer::<&str, usize>::default();
    std::thread::scope(|scope| {
        let broken = scope.spawn(|| shared.run_blocking("a", || panic!("broken read")));
        assert!(broken.join().is_err());
    });
    assert_eq!(shared.run_blocking("a", || 7), 7);
    assert!(lock(&shared.0.keys).is_empty());
}
