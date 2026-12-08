//! Screenshots, keep-awake, pause and the idle sweeper never wait on each other's slow device
//! I/O, and none of their timeouts or contention reads as a lock state.

use tokio::sync::{Notify, Semaphore};

use super::*;

/// How long a probe may wait for an answer that must not depend on the gated call.
const BOUND: Duration = Duration::from_secs(3);

fn gate_shots(backend: &FakePhysicalIosBackend) -> (Arc<Notify>, Arc<Semaphore>) {
    let entered = Arc::new(Notify::new());
    let gate = Arc::new(Semaphore::new(0));
    let mut s = backend.state.lock().unwrap();
    s.shot_entered = Some(entered.clone());
    s.shot_gate = Some(gate.clone());
    (entered, gate)
}

fn gate_keep_awake(backend: &FakePhysicalIosBackend) -> (Arc<Notify>, Arc<Semaphore>) {
    let entered = Arc::new(Notify::new());
    let gate = Arc::new(Semaphore::new(0));
    let mut s = backend.state.lock().unwrap();
    s.keep_awake_entered = Some(entered.clone());
    s.keep_awake_gate = Some(gate.clone());
    (entered, gate)
}

fn captures(backend: &FakePhysicalIosBackend) -> usize {
    backend
        .calls()
        .iter()
        .filter(|c| matches!(c, BackendCall::Screenshot(_)))
        .count()
}

fn tap() -> PhysicalActionRequest {
    PhysicalActionRequest {
        command: PhysicalInputCommand::Tap { x: 0.5, y: 0.5 },
        expected_observation_id: None,
        control_lease_id: None,
        call_guard: false,
        banner_guard: false,
        observe_after: false,
        settle_before_observe: false,
        observe_options: None,
        orientation: None,
    }
}

/// Red before: concurrent /screenshot requests queued FIFO on the per-device screenshot mutex
/// and each ran its own capture, so one released capture left the second blocked.
#[tokio::test]
async fn concurrent_screenshots_share_one_capture() {
    let backend = FakePhysicalIosBackend::new();
    let service = PhysicalIosService::new(backend.clone());
    let (entered, gate) = gate_shots(&backend);
    let release = async {
        entered.notified().await;
        for _ in 0..8 {
            tokio::task::yield_now().await;
        }
        gate.add_permits(1);
    };
    let (a, b, c, ()) = tokio::time::timeout(BOUND, async {
        tokio::join!(
            service.screenshot_png(UDID),
            service.screenshot_png(UDID),
            service.screenshot_png(UDID),
            release
        )
    })
    .await
    .expect("all three callers answered from one capture");
    let png = a.unwrap();
    assert_eq!(b.unwrap(), png);
    assert_eq!(c.unwrap(), png);
    assert_eq!(captures(&backend), 1, "one capture shared by every waiter");
    assert!(
        !service.screenshots.in_flight(UDID),
        "the next caller captures anew"
    );
    gate.add_permits(1);
    service.screenshot_png(UDID).await.unwrap();
    assert_eq!(captures(&backend), 2);
}

/// Red before: a caller queued behind a capture that never returned waited forever. Now waiters
/// are capped (the ninth is refused at once) and bounded, both with retryable `device_busy`,
/// and the stuck capture itself ends as `timeout`; none of them is `device_locked`.
#[tokio::test]
async fn screenshot_waiters_are_capped_and_bounded_with_retryable_busy() {
    let backend = FakePhysicalIosBackend::new();
    let service = Arc::new(PhysicalIosService::new(backend.clone()));
    let (entered, _gate) = gate_shots(&backend);
    let leader = tokio::spawn({
        let service = service.clone();
        async move { service.screenshot_png(UDID).await }
    });
    tokio::time::timeout(BOUND, entered.notified())
        .await
        .expect("leader capture started");
    let waiters: Vec<_> = (0..8)
        .map(|_| {
            let service = service.clone();
            tokio::spawn(async move { service.screenshot_png(UDID).await })
        })
        .collect();
    for _ in 0..32 {
        tokio::task::yield_now().await;
    }
    let started = Instant::now();
    let refused = tokio::time::timeout(BOUND, service.screenshot_png(UDID))
        .await
        .expect("a caller over the waiter cap is answered at once");
    assert_eq!(refused, Err(PhysicalIosError::DeviceBusy));
    assert!(started.elapsed() < Duration::from_secs(1));
    for waiter in waiters {
        let result = tokio::time::timeout(Duration::from_secs(15), waiter)
            .await
            .expect("a waiter's wait is bounded")
            .unwrap();
        assert_eq!(result, Err(PhysicalIosError::DeviceBusy));
    }
    let result = tokio::time::timeout(Duration::from_secs(15), leader)
        .await
        .expect("the capture is bounded")
        .unwrap();
    assert_eq!(result, Err(PhysicalIosError::Timeout));
    assert_eq!(captures(&backend), 1);
    assert!(!service.screenshots.in_flight(UDID));
    for err in [PhysicalIosError::DeviceBusy, PhysicalIosError::Timeout] {
        assert!(err.retryable(), "{err:?}");
        assert_ne!(err.code(), "device_locked");
    }
    assert_eq!(
        PhysicalIosError::DeviceBusy.http_status(),
        StatusCode::SERVICE_UNAVAILABLE
    );
}

/// Red before: the idle sweeper held the activity gate for writing across the keep-awake
/// daemon call, so every /screenshot waited for that call.
#[tokio::test]
async fn reclaim_keep_awake_revalidation_never_blocks_screenshots() {
    let backend = FakePhysicalIosBackend::new();
    let service = PhysicalIosService::with_config(backend.clone(), idle_cfg(), vec![]);
    let (_ep, _viewer) = service.open_stream_viewer(UDID, None).await.unwrap();
    assert!(service.keep_awake_active(UDID));
    let (entered, gate) = gate_keep_awake(&backend);
    let sweep = service.reclaim_idle_at(Instant::now() + Duration::from_secs(20));
    let probe = async {
        tokio::time::timeout(BOUND, entered.notified())
            .await
            .expect("the sweep revalidates keep-awake");
        let shot = tokio::time::timeout(BOUND, service.screenshot_png(UDID)).await;
        gate.add_permits(1);
        shot
    };
    let (_report, shot) = tokio::time::timeout(BOUND * 3, async { tokio::join!(sweep, probe) })
        .await
        .expect("sweep finished once keep-awake answered");
    shot.expect("screenshot answered while keep-awake was in flight")
        .unwrap();
}

/// Red before: execute_action awaited the keep-awake start under the device's control lock
/// (behind the idle operation mutex), so a slow keep-awake stalled every action.
#[tokio::test]
async fn actions_do_not_wait_for_keep_awake() {
    let backend = FakePhysicalIosBackend::new();
    let service = PhysicalIosService::new(backend.clone());
    service.set_control_mode(UDID, true).await.unwrap();
    let (entered, gate) = gate_keep_awake(&backend);
    let action = tokio::time::timeout(BOUND, service.execute_action(UDID, "agent", tap())).await;
    let started = tokio::time::timeout(BOUND, entered.notified()).await;
    gate.add_permits(8);
    action
        .expect("action answered while keep-awake was in flight")
        .unwrap();
    started.expect("the action still asks for keep-awake");
}

/// Red before: pause waited on the idle operation mutex that an in-flight keep-awake start held.
/// Now pause answers at once, and a start that lands after the release is undone.
#[tokio::test]
async fn pause_does_not_wait_for_keep_awake_and_a_late_start_is_undone() {
    let backend = FakePhysicalIosBackend::new();
    let service = PhysicalIosService::with_config(backend.clone(), idle_cfg(), vec![]);
    service.screenshot_png(UDID).await.unwrap();
    let (entered, gate) = gate_keep_awake(&backend);
    let engage = service.idle.engage_keep_awake(UDID, backend.clone());
    let probe = async {
        tokio::time::timeout(BOUND, entered.notified())
            .await
            .expect("keep-awake start in flight");
        let paused = tokio::time::timeout(BOUND, service.pause(UDID)).await;
        gate.add_permits(1);
        paused
    };
    let (engaged, paused) = tokio::time::timeout(BOUND * 3, async { tokio::join!(engage, probe) })
        .await
        .expect("keep-awake start finished once released");
    paused
        .expect("pause answered while keep-awake start was in flight")
        .unwrap();
    assert!(!engaged, "a start overtaken by pause does not count");
    assert!(!service.keep_awake_active(UDID));
    let calls = keep_awake_calls(&backend);
    assert!(calls.contains(&(UDID.to_owned(), true)), "{calls:?}");
    assert_eq!(
        calls.last(),
        Some(&(UDID.to_owned(), false)),
        "the late start is released again: {calls:?}"
    );
}

/// Red before: a caller dropped while its keep-awake start was talking to the device left the
/// start marked in flight forever, so every later start returned at once without asking the
/// device, and a pause that landed meanwhile never undid the start. Now the start runs to its
/// end on its own: the flag clears and the late start is released again.
#[tokio::test]
async fn a_cancelled_keep_awake_start_clears_its_flight_and_is_undone() {
    let backend = FakePhysicalIosBackend::new();
    let service = PhysicalIosService::with_config(backend.clone(), idle_cfg(), vec![]);
    service.screenshot_png(UDID).await.unwrap();
    let (entered, gate) = gate_keep_awake(&backend);
    {
        let engage = service.idle.engage_keep_awake(UDID, backend.clone());
        tokio::select! {
            _ = engage => panic!("a gated start cannot answer"),
            _ = tokio::time::timeout(BOUND, entered.notified()) => {}
        }
    }
    service.pause(UDID).await.unwrap();
    gate.add_permits(8);
    let undone = async {
        loop {
            let calls = keep_awake_calls(&backend);
            if calls.contains(&(UDID.to_owned(), true))
                && calls.last() == Some(&(UDID.to_owned(), false))
            {
                return;
            }
            // discipline-allow: test-fixed-sleep poll interval of a bounded wait for a condition (outer timeout), no fake child
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    };
    tokio::time::timeout(BOUND, undone)
        .await
        .unwrap_or_else(|_| panic!("late start undone: {:?}", keep_awake_calls(&backend)));

    service.resume(UDID).await.unwrap();
    service.screenshot_png(UDID).await.unwrap();
    let restarted = async {
        while !service.idle.engage_keep_awake(UDID, backend.clone()).await {
            // discipline-allow: test-fixed-sleep poll interval of a bounded wait for a condition (outer timeout), no fake child
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    };
    tokio::time::timeout(BOUND, restarted)
        .await
        .unwrap_or_else(|_| {
            panic!(
                "a new start reaches the device: {:?}",
                keep_awake_calls(&backend)
            )
        });
}

/// Red before: a keep-awake start that never answered held the idle operation mutex forever.
/// Now it is bounded, backs off, and the next sleep still releases it.
#[tokio::test]
async fn keep_awake_start_is_bounded_and_backs_off() {
    let backend = FakePhysicalIosBackend::new();
    let service = PhysicalIosService::with_config(backend.clone(), idle_cfg(), vec![]);
    service.screenshot_png(UDID).await.unwrap();
    let (entered, _gate) = gate_keep_awake(&backend);
    let engaged = tokio::time::timeout(
        Duration::from_secs(15),
        service.idle.engage_keep_awake(UDID, backend.clone()),
    )
    .await
    .expect("a keep-awake start that never answers is bounded");
    assert!(!engaged);
    tokio::time::timeout(BOUND, entered.notified())
        .await
        .expect("the start was attempted");
    let again = tokio::time::timeout(
        Duration::from_millis(500),
        service.idle.engage_keep_awake(UDID, backend.clone()),
    )
    .await
    .expect("backed off: no new start");
    assert!(!again);
    service.pause(UDID).await.unwrap();
    assert_eq!(
        keep_awake_calls(&backend).last(),
        Some(&(UDID.to_owned(), false)),
        "a start whose outcome is unknown is released on sleep"
    );
}
