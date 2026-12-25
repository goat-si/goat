use super::*;
use std::sync::atomic::AtomicUsize;
use std::sync::mpsc;
use std::time::Duration;

const LIMIT: Duration = Duration::from_secs(10);

#[tokio::test]
async fn the_worker_runs_other_tasks_during_a_step() {
    let (free, worker_is_free) = mpsc::channel();
    let step = bulk(move |_| worker_is_free.recv_timeout(LIMIT).is_ok());
    // Both share this one worker: the signal arrives only when the step does not hold it.
    let (seen, ()) = tokio::join!(step, async move { free.send(()).unwrap() });
    assert!(seen.unwrap(), "the step held the async worker");
}

#[tokio::test]
async fn a_panic_of_a_step_reaches_the_caller() {
    let joined = tokio::spawn(bulk(|_| panic!("broken step"))).await;
    let panic = joined.unwrap_err().into_panic();
    assert_eq!(panic.downcast_ref::<&str>(), Some(&"broken step"));
}

#[tokio::test]
async fn a_dropped_caller_stops_the_step() {
    let (started, has_started) = tokio::sync::oneshot::channel();
    let (dropped, was_dropped) = mpsc::channel::<()>();
    let (ended, end) = tokio::sync::oneshot::channel();
    let caller = tokio::spawn(bulk(move |stop| {
        let before = stop.check().is_ok();
        started.send(()).unwrap();
        was_dropped.recv_timeout(LIMIT).unwrap();
        ended
            .send((before, stop.check().map_err(|e| e.kind())))
            .unwrap();
    }));
    has_started.await.unwrap();
    caller.abort();
    assert!(caller.await.unwrap_err().is_cancelled());
    dropped.send(()).unwrap();
    assert_eq!(end.await.unwrap(), (true, Err(io::ErrorKind::Interrupted)));
}

#[tokio::test]
async fn as_many_steps_run_at_once_as_there_are_places() {
    let places = Arc::new(Semaphore::new(2));
    let (now, most) = (Arc::new(AtomicUsize::new(0)), Arc::new(AtomicUsize::new(0)));
    let until = std::time::Instant::now() + LIMIT;
    let steps = (0..12).map(|_| {
        let (now, most) = (now.clone(), most.clone());
        bulk_in(&places, move |_| {
            most.fetch_max(now.fetch_add(1, Ordering::SeqCst) + 1, Ordering::SeqCst);
            // Until two steps have met, then a little longer for a third that should not come.
            while most.load(Ordering::SeqCst) < 2 && std::time::Instant::now() < until {
                std::thread::sleep(Duration::from_millis(1));
            }
            std::thread::sleep(Duration::from_millis(5));
            now.fetch_sub(1, Ordering::SeqCst);
        })
    });
    for step in futures_util::future::join_all(steps).await {
        step.unwrap();
    }
    assert_eq!(most.load(Ordering::SeqCst), 2);
    assert_eq!(places.available_permits(), 2);
}
