//! [ProbeSlot] under a paused clock: each fake probe proves it started (a channel) before the
//! test lets time reach a deadline, and no test sleeps.

use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use tokio::sync::oneshot;
use tokio::task::JoinHandle;
use tokio::time::Instant;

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

/// Runs `probe` in `slot` on its own task, waiting up to `wait`, and returns once the probe has
/// proved it started, with the paused clock not moved: no deadline is reached before then.
async fn start_held(
    slot: &ProbeSlot<u32>,
    probe: impl std::future::Future<Output = u32> + Send + 'static,
    started: oneshot::Receiver<()>,
    wait: Duration,
) -> JoinHandle<Bounded<u32>> {
    let before = Instant::now();
    let task = tokio::spawn({
        let slot = slot.clone();
        async move { slot.run(DEADLINES, wait, move || probe).await }
    });
    started.await.expect("the probe started");
    assert_eq!(
        Instant::now(),
        before,
        "the probe started before the clock moved"
    );
    task
}

/// [start_held] with the soft wait, then the clock runs to the soft deadline: pending.
async fn pending_at_soft_deadline(
    slot: &ProbeSlot<u32>,
    probe: impl std::future::Future<Output = u32> + Send + 'static,
    started: oneshot::Receiver<()>,
) {
    let task = start_held(slot, probe, started, SOFT).await;
    tokio::time::advance(SOFT).await;
    assert_eq!(task.await.unwrap(), Bounded::Pending { waited: SOFT });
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
    let (probe, started, _release) = held_probe(7);
    pending_at_soft_deadline(&slot, probe, started).await;
}

#[tokio::test(start_paused = true)]
async fn past_the_hard_deadline_a_stuck_probe_times_out_and_is_reused() {
    let slot = ProbeSlot::new();
    let (probe, started, release) = held_probe(7);
    pending_at_soft_deadline(&slot, probe, started).await;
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
    let (probe, started, release) = held_probe(7);
    pending_at_soft_deadline(&slot, probe, started).await;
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
    let (probe, started, release) = held_probe(7);
    pending_at_soft_deadline(&slot, probe, started).await;
    release.send(()).expect("release the probe");
    slot.settled().await;
    tokio::time::advance(TTL + Duration::from_secs(1)).await;
    assert_eq!(
        slot.run(DEADLINES, SOFT, || async { 99 }).await,
        Bounded::Ready(99)
    );
    assert_eq!(slot.started_probes(), 2);
}

/// A fresh caller (an app action's readiness) never takes a late result, yet still reuses a
/// stuck probe instead of starting a second one.
#[tokio::test(start_paused = true)]
async fn a_fresh_caller_skips_a_late_result_but_reuses_a_stuck_probe() {
    let slot = ProbeSlot::new();
    let (probe, started, release) = held_probe(7);
    pending_at_soft_deadline(&slot, probe, started).await;
    release.send(()).expect("release the probe");
    slot.settled().await;
    let (stuck, stuck_started, _hold) = held_probe(8);
    let before = Instant::now();
    let fresh = tokio::spawn({
        let slot = slot.clone();
        async move { slot.run_fresh(DEADLINES, HARD, move || stuck).await }
    });
    stuck_started.await.expect("a fresh probe started");
    assert_eq!(
        Instant::now(),
        before,
        "the probe started before the clock moved"
    );
    assert_eq!(slot.started_probes(), 2, "the late result was not taken");
    tokio::time::advance(HARD).await;
    assert!(
        matches!(fresh.await.unwrap(), Bounded::TimedOut { after } if after >= HARD),
        "a stuck probe never answers"
    );
    let calls = Arc::new(AtomicUsize::new(0));
    let again = slot
        .run_fresh(DEADLINES, HARD, || counted(&calls, 99))
        .await;
    assert!(matches!(again, Bounded::TimedOut { .. }), "{again:?}");
    assert_eq!(
        calls.load(Ordering::SeqCst),
        0,
        "no second probe while one is stuck"
    );
    assert_eq!(slot.started_probes(), 2);
}

#[tokio::test(start_paused = true)]
async fn concurrent_checks_share_one_probe() {
    let slot = ProbeSlot::new();
    let (probe, started, release) = held_probe(7);
    let first = start_held(&slot, probe, started, HARD).await;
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
