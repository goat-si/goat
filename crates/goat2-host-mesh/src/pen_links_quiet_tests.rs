//! Status polls of a quiet linked machine slow down, and an unchanged status is completed from
//! the copy the hub holds.

use super::*;

fn quiet_status() -> PeerHostStatus {
    let mut s = sample_peer_status("device-a", T);
    s.work = None;
    s.admission = None;
    s
}

#[tokio::test]
async fn quiet_statuses_slow_the_refresh_and_any_change_or_focus_restores_it() {
    let bindings = Arc::new(Bindings::in_memory());
    bindings.check_and_bind("device-a", A, T).unwrap();
    let pen = links(bindings, Arc::new(IdentityAlerts::default()));
    pen.sync(&[member(A)]);
    let generation = pen.members.lock().unwrap().get(A).unwrap().member_gen;
    let record = |status: &PeerHostStatus| {
        assert_eq!(
            pen.record_host_status(
                A,
                "device-a",
                generation,
                pen.next_gen(),
                hello("device-a"),
                status,
                0,
                0,
                false
            ),
            RecordStatusOutcome::Applied
        );
        pen.status_refresh_interval_for(A).as_secs()
    };
    let quiet = quiet_status();
    let cadence: Vec<u64> = (0..6).map(|_| record(&quiet)).collect();
    assert_eq!(cadence, vec![15, 15, 45, 45, 60, 60]);

    // A thread count change is not quiet.
    let mut busier = quiet_status();
    busier.threads.queued = 1;
    assert_eq!(record(&busier), 15);
    assert_eq!(record(&busier), 15);
    assert_eq!(record(&busier), 45);
    // A new provider (the slow-changing part) is not quiet either.
    let mut provider = busier.clone();
    provider.capabilities.push("remote_dispatch/1".into());
    assert_eq!(record(&provider), 15);

    // Someone looking at the machine keeps the 15 s cadence.
    for _ in 0..4 {
        record(&provider);
    }
    assert_eq!(pen.status_refresh_interval_for(A).as_secs(), 60);
    pen.interests
        .lock()
        .unwrap()
        .set_interest(1, "device-a", MachineInterest::Focus);
    assert_eq!(pen.status_refresh_interval_for(A).as_secs(), 15);
    pen.stop();
}

#[tokio::test]
async fn an_unchanged_status_is_completed_only_from_the_copy_whose_hash_was_sent() {
    let bindings = Arc::new(Bindings::in_memory());
    bindings.check_and_bind("device-a", A, T).unwrap();
    let pen = links(bindings, Arc::new(IdentityAlerts::default()));
    pen.sync(&[member(A)]);
    let generation = pen.members.lock().unwrap().get(A).unwrap().member_gen;
    let held = quiet_status();
    pen.record_host_status(
        A,
        "device-a",
        generation,
        pen.next_gen(),
        hello("device-a"),
        &held,
        0,
        0,
        false,
    );
    let hash = peer_status_hash(&held);
    let mut fresh = quiet_status();
    fresh.collected_at = "2026-11-30T00:00:15Z".into();
    let light = fresh.clone().without_stable_part();
    assert_eq!(
        pen.complete_unchanged_status(A, Some(&hash), light.clone()),
        Some(fresh)
    );
    // Another hash (the held copy changed meanwhile) or none: ask again in full.
    assert_eq!(
        pen.complete_unchanged_status(A, Some("0"), light.clone()),
        None
    );
    assert_eq!(pen.complete_unchanged_status(A, None, light), None);
    pen.stop();
}

#[test]
fn the_refresh_cadence_steps() {
    assert_eq!(
        host_status::status_refresh_interval(0, false),
        STATUS_REFRESH_INTERVAL
    );
    assert_eq!(
        host_status::status_refresh_interval(2, false),
        STATUS_REFRESH_QUIET
    );
    assert_eq!(
        host_status::status_refresh_interval(4, false),
        STATUS_REFRESH_IDLE
    );
    assert_eq!(
        host_status::status_refresh_interval(40, true),
        STATUS_REFRESH_INTERVAL
    );
}
