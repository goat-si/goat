//! Sessions of one device end with that device: revocation scope, unplug, failed cleanup.
use super::*;

const OTHER: &str = "00008140-00FACE0000000001";

fn revokes(backend: &FakePhysicalIosBackend, udid: &str) -> usize {
    backend
        .calls()
        .iter()
        .filter(|c| matches!(c, BackendCall::RevokeControl { udid: u, .. } if u == udid))
        .count()
}

#[tokio::test]
async fn ending_one_device_never_signals_another_device() {
    let backend = FakePhysicalIosBackend::new();
    let service = PhysicalIosService::new(backend);
    let other = service.subscribe_device_revocations(OTHER);

    let mine = service.subscribe_device_revocations(UDID);
    service.pause(UDID).await.unwrap();
    assert!(mine.has_changed().unwrap());
    let mine = service.subscribe_device_revocations(UDID);
    service.resume(UDID).await.unwrap();
    service.set_control_mode(UDID, false).await.unwrap();
    assert!(mine.has_changed().unwrap());
    assert!(!other.has_changed().unwrap());

    // Agent-wide revocation and shutdown still reach every device.
    service.revoke_agent_sessions_and_fence().await;
    assert!(other.has_changed().unwrap());
    let other = service.subscribe_device_revocations(OTHER);
    service.shutdown().await;
    assert!(other.has_changed().unwrap());
}

#[tokio::test]
async fn unplugging_a_person_enabled_device_ends_its_sessions_after_two_listings() {
    let backend = FakePhysicalIosBackend::new();
    backend.state.lock().unwrap().devices[1].udid = OTHER.into();
    let service = PhysicalIosService::new(backend.clone());
    service.list_devices().await.unwrap();
    service.set_control_mode(OTHER, true).await.unwrap();
    service.acquire_control_lock(OTHER, "agent-a", 300).unwrap();
    assert!(service.acquire_control_lock(OTHER, "agent-b", 60).is_err());
    let epoch = service.control_epoch(OTHER);
    let socket = service.subscribe_device_revocations(OTHER);
    let all = backend.state.lock().unwrap().devices.clone();

    // One listing without the device (a Wi-Fi dropout) changes nothing.
    backend.state.lock().unwrap().devices.truncate(1);
    service.list_devices().await.unwrap();
    backend.state.lock().unwrap().devices = all.clone();
    service.list_devices().await.unwrap();
    backend.state.lock().unwrap().devices.truncate(1);
    service.list_devices().await.unwrap();
    assert!(!socket.has_changed().unwrap());
    assert_eq!(service.control_epoch(OTHER), epoch);
    assert_eq!(revokes(&backend, OTHER), 0);

    // The second one in a row ends the sessions and keeps the person's permission.
    service.list_devices().await.unwrap();
    assert!(socket.has_changed().unwrap());
    assert!(service.control_epoch(OTHER) > epoch);
    assert_eq!(revokes(&backend, OTHER), 1);
    assert!(service.device_policy(OTHER).allow_control);

    // Back again: the old 300 s lease no longer blocks another agent, and nothing is revoked twice.
    backend.state.lock().unwrap().devices = all;
    service.list_devices().await.unwrap();
    service.acquire_control_lock(OTHER, "agent-b", 60).unwrap();
    assert_eq!(revokes(&backend, OTHER), 1);
}

#[tokio::test]
async fn a_failed_unplug_revoke_is_retried_on_the_next_listing() {
    let backend = FakePhysicalIosBackend::new();
    let service = PhysicalIosService::new(backend.clone());
    service.set_usb_control_default(Arc::new(|_: &str| true));
    service.list_devices().await.unwrap();
    assert!(service.device_policy(UDID).allow_control);

    {
        let mut s = backend.state.lock().unwrap();
        s.devices.remove(0);
        s.revoke_error = Some(PhysicalIosError::Timeout);
    }
    service.list_devices().await.unwrap();
    assert_eq!(revokes(&backend, UDID), 1);
    service.list_devices().await.unwrap();
    assert_eq!(revokes(&backend, UDID), 2, "unconfirmed: asked again");

    backend.state.lock().unwrap().revoke_error = None;
    service.list_devices().await.unwrap();
    assert_eq!(revokes(&backend, UDID), 3);
    service.list_devices().await.unwrap();
    assert_eq!(revokes(&backend, UDID), 3, "confirmed: not asked again");
}

#[tokio::test]
async fn a_failing_tunnel_close_is_retried_three_times_then_the_daemon_stops() {
    let backend = FakePhysicalIosBackend::new();
    backend.state.lock().unwrap().close_tunnel_error = Some(PhysicalIosError::Timeout);
    let cfg = IdleReclaimConfig {
        idle_sleep_after: Duration::from_secs(45),
        stop_media_timeout: Duration::from_secs(2),
        tunnel_close_after: Duration::from_secs(300),
    };
    let service = PhysicalIosService::with_config(backend.clone(), cfg, vec![]);
    let t0 = Instant::now();
    drop(service.idle_acquire_viewer_for_test(UDID, t0));
    let at = |secs| Instant::now() + Duration::from_secs(secs);
    let closes = || {
        backend
            .calls()
            .iter()
            .filter(|c| matches!(c, BackendCall::CloseTunnel(_)))
            .count()
    };
    service.reclaim_idle_at(at(46)).await;

    let first = service.reclaim_idle_at(at(301)).await;
    assert!(first.closed_tunnels.is_empty() && !first.stopped_sidecar);
    service.reclaim_idle_at(at(310)).await;
    assert_eq!(closes(), 1, "backing off");
    service.reclaim_idle_at(at(340)).await;
    assert_eq!(closes(), 2);
    let last = service.reclaim_idle_at(at(420)).await;
    assert_eq!(closes(), 3);
    assert_eq!(last.closed_tunnels, vec![UDID.to_owned()]);
    assert!(
        last.stopped_sidecar,
        "stopping the daemon drops what is left"
    );
    service.reclaim_idle_at(at(900)).await;
    assert_eq!(closes(), 3);
}
