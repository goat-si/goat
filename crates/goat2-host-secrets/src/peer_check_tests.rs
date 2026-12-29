use std::os::fd::AsFd;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::mpsc;

use super::*;

/// Generous, for a loaded machine. Reached only when a test fails.
const PATIENCE: Duration = Duration::from_secs(10);

#[tokio::test]
async fn a_stalled_check_times_out_and_keeps_its_place_until_it_ends() {
    let checks = PeerChecks::new(1, Duration::from_millis(100));
    let (started_tx, started_rx) = mpsc::channel();
    let (release_tx, release_rx) = mpsc::channel::<()>();
    let stalled = checks
        .run(move || {
            started_tx.send(()).unwrap();
            let _ = release_rx.recv();
        })
        .await;
    assert_eq!(stalled, Err(PeerCheckFailure::TimedOut));
    started_rx.recv_timeout(PATIENCE).unwrap();

    // The place is still taken, so the next check does not even start.
    let next = checks
        .run(|| panic!("started beside a stalled check"))
        .await;
    assert_eq!(next, Err::<(), _>(PeerCheckFailure::TimedOut));

    release_tx.send(()).unwrap();
    let place = tokio::time::timeout(PATIENCE, checks.places.acquire()).await;
    drop(place.expect("the place came back").unwrap());
    let patient = PeerChecks {
        places: checks.places.clone(),
        limit: PATIENCE,
    };
    assert_eq!(patient.run(|| 7).await, Ok(7));
}

#[tokio::test]
async fn no_more_than_the_places_run_at_once() {
    let checks = Arc::new(PeerChecks::new(MAX_CHECKS, PATIENCE));
    let (running, most) = (Arc::new(AtomicUsize::new(0)), Arc::new(AtomicUsize::new(0)));
    // The first four meet here, which proves that four do run together.
    let together = Arc::new(std::sync::Barrier::new(MAX_CHECKS));
    let tasks: Vec<_> = (0..MAX_CHECKS * 3)
        .map(|_| {
            let (checks, running) = (checks.clone(), running.clone());
            let (most, together) = (most.clone(), together.clone());
            tokio::spawn(async move {
                checks
                    .run(move || {
                        let now = running.fetch_add(1, Ordering::SeqCst) + 1;
                        most.fetch_max(now, Ordering::SeqCst);
                        together.wait();
                        running.fetch_sub(1, Ordering::SeqCst);
                    })
                    .await
            })
        })
        .collect();
    for task in tasks {
        task.await.unwrap().unwrap();
    }
    assert_eq!(most.load(Ordering::SeqCst), MAX_CHECKS);
}

#[tokio::test]
async fn a_check_that_panics_is_a_failure_and_gives_its_place_back() {
    let checks = PeerChecks::new(1, PATIENCE);
    let broken = checks.run(|| panic!("a broken check")).await;
    assert_eq!(broken, Err::<(), _>(PeerCheckFailure::Interrupted));
    assert_eq!(checks.run(|| 1).await, Ok(1));
}

#[test]
fn the_shared_places_have_the_agreed_limits() {
    assert_eq!(PeerChecks::shared().limit, Duration::from_secs(10));
    assert_eq!(PeerChecks::shared().places.available_permits(), 4);
}

#[tokio::test]
async fn a_duplicate_of_the_socket_names_the_same_peer() {
    let (ours, _theirs) = tokio::net::UnixStream::pair().unwrap();
    let copy = ours.as_fd().try_clone_to_owned().unwrap();
    // SAFETY: geteuid has no arguments and no side effects.
    let me = unsafe { libc::geteuid() };
    assert_eq!(peer_uid(copy.as_fd()).unwrap(), me);
    let file = tempfile::tempfile().unwrap();
    assert!(peer_uid(file.as_fd()).is_err());
}
