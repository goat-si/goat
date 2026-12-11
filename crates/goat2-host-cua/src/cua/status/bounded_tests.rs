//! [ProbeSlot] under a paused clock: each fake probe proves it started (a channel) before the
//! test lets time reach a deadline, and no test sleeps.

use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use tokio::sync::oneshot;

use super::{Bounded, Deadlines, ProbeSlot};

const SOFT: Duration = Duration::from_secs(2);
const HARD: Duration = Duration::from_secs(10);
const TTL: Duration = Duration::from_secs(30);
const DEADLINES: Deadlines = Deadlines {
    soft: SOFT,
    hard: HARD,
    late_result_ttl: TTL,
};

/// A probe that says it started, then answers `value` once released.
fn held_probe(
    value: u32,
) -> (
    impl std::future::Future<Output = u32> + Send + 'static,
    oneshot::Receiver<()>,
    oneshot::Sender<()>,
) {
    let (started_tx, started_rx) = oneshot::channel();
    let (release_tx, release_rx) = oneshot::channel::<()>();
    let probe = async move {
        let _ = started_tx.send(());
        let _ = release_rx.await;
        value
    };
    (probe, started_rx, release_tx)
}

fn counted(
    calls: &Arc<AtomicUsize>,
    value: u32,
) -> impl std::future::Future<Output = u32> + Send + 'static {
    calls.fetch_add(1, Ordering::SeqCst);
    async move { value }
}

#[tokio::test(start_paused = true)]
async fn a_fast_probe_answers_and_the_next_check_probes_again() {
    let slot = ProbeSlot::new();
    assert_eq!(
        slot.run(DEADLINES, SOFT, || async { 1 }).await,
        Bounded::Ready(1)
    );
    assert_eq!(
        slot.run(DEADLINES, SOFT, || async { 2 }).await,
        Bounded::Ready(2)
    );
    assert_eq!(
        slot.started_probes(),
        2,
        "an answered probe is never cached"
    );
    assert!(slot.is_idle());
}

#[tokio::test(start_paused = true)]
async fn a_slow_probe_answers_pending_at_the_soft_deadline() {
    let slot = ProbeSlot::new();
    let (probe, mut started, _release) = held_probe(7);
    let answer = slot.run(DEADLINES, SOFT, move || probe).await;
    started
        .try_recv()
        .expect("the probe started before the deadline fired");
    assert_eq!(answer, Bounded::Pending { waited: SOFT });
}

#[tokio::test(start_paused = true)]
async fn past_the_hard_deadline_a_stuck_probe_times_out_and_is_reused() {
    let slot = ProbeSlot::new();
    let (probe, mut started, release) = held_probe(7);
    assert!(matches!(
        slot.run(DEADLINES, SOFT, move || probe).await,
        Bounded::Pending { .. }
    ));
    started.try_recv().expect("the probe started");
    tokio::time::advance(HARD).await;
    let second = Arc::new(AtomicUsize::new(0));
    let answer = slot.run(DEADLINES, SOFT, || counted(&second, 99)).await;
    assert!(
        matches!(answer, Bounded::TimedOut { after } if after >= HARD),
        "{answer:?}"
    );
    assert_eq!(
        second.load(Ordering::SeqCst),
        0,
        "no second probe while one is stuck"
    );
    assert_eq!(slot.started_probes(), 1);
    // Still stuck later: still timed out, still one probe.
    tokio::time::advance(HARD).await;
    assert!(matches!(
        slot.run(DEADLINES, SOFT, || counted(&second, 99)).await,
        Bounded::TimedOut { .. }
    ));
    assert_eq!(slot.started_probes(), 1);
    drop(release);
}

#[tokio::test(start_paused = true)]
async fn a_late_result_is_recorded_for_the_next_check_once() {
    let slot = ProbeSlot::new();
    let (probe, mut started, release) = held_probe(7);
    assert!(matches!(
        slot.run(DEADLINES, SOFT, move || probe).await,
        Bounded::Pending { .. }
    ));
    started.try_recv().expect("the probe started");
    release.send(()).expect("release the probe");
    slot.settled().await;
    let next = Arc::new(AtomicUsize::new(0));
    assert_eq!(
        slot.run(DEADLINES, SOFT, || counted(&next, 99)).await,
        Bounded::Ready(7),
        "the late answer is the next check's answer"
    );
    assert_eq!(next.load(Ordering::SeqCst), 0);
    // Taken once: the check after it reads again.
    assert_eq!(
        slot.run(DEADLINES, SOFT, || counted(&next, 99)).await,
        Bounded::Ready(99)
    );
    assert_eq!(next.load(Ordering::SeqCst), 1);
}

#[tokio::test(start_paused = true)]
async fn a_stale_late_result_is_not_reused() {
    let slot = ProbeSlot::new();
    let (probe, mut started, release) = held_probe(7);
    assert!(matches!(
        slot.run(DEADLINES, SOFT, move || probe).await,
        Bounded::Pending { .. }
    ));
    started.try_recv().expect("the probe started");
    release.send(()).expect("release the probe");
    slot.settled().await;
    tokio::time::advance(TTL + Duration::from_secs(1)).await;
    assert_eq!(
        slot.run(DEADLINES, SOFT, || async { 99 }).await,
        Bounded::Ready(99)
    );
    assert_eq!(slot.started_probes(), 2);
}

#[tokio::test(start_paused = true)]
async fn concurrent_checks_share_one_probe() {
    let slot = ProbeSlot::new();
    let (probe, started, release) = held_probe(7);
    let first = tokio::spawn({
        let slot = slot.clone();
        async move { slot.run(DEADLINES, HARD, move || probe).await }
    });
    started.await.expect("the probe started");
    let second_calls = Arc::new(AtomicUsize::new(0));
    let second = tokio::spawn({
        let slot = slot.clone();
        let calls = Arc::clone(&second_calls);
        async move { slot.run(DEADLINES, HARD, || counted(&calls, 99)).await }
    });
    tokio::task::yield_now().await;
    release.send(()).expect("release the probe");
    assert_eq!(first.await.unwrap(), Bounded::Ready(7));
    assert_eq!(second.await.unwrap(), Bounded::Ready(7));
    assert_eq!(second_calls.load(Ordering::SeqCst), 0);
    assert_eq!(slot.started_probes(), 1);
    assert!(slot.is_idle(), "a delivered answer is not handed out again");
}

#[tokio::test(start_paused = true)]
async fn a_lost_probe_frees_the_slot_and_never_answers() {
    let slot = ProbeSlot::<u32>::new();
    let (lost_tx, lost_rx) = oneshot::channel::<u32>();
    drop(lost_tx);
    // The owning task ends without a value (its future panics).
    let answer = slot
        .run(DEADLINES, SOFT, move || async move {
            lost_rx.await.expect("lost probe has no answer")
        })
        .await;
    assert!(matches!(answer, Bounded::TimedOut { .. }), "{answer:?}");
    assert_eq!(
        slot.run(DEADLINES, SOFT, || async { 5 }).await,
        Bounded::Ready(5)
    );
    assert_eq!(slot.started_probes(), 2);
}
