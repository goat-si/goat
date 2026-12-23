//! Idle auto-shutdown of GOAT-booted emulators and simulators, driven with explicit instants and a fake
//! killer (no adb, no sleeps).

use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use super::super::test_support::{FakeDeviceHost, FakeHubDevice, enable_device_support};
use super::super::{DeviceIdleConfig, DeviceOpenInput, DevicePlatform, DeviceService};
use super::*;

const TIMEOUT: Duration = Duration::from_secs(600);
const OWNED: &str = "emulator-5556";

#[test]
fn idle_clock_fires_after_the_timeout_and_restarts_when_busy() {
    let mut clock = EmulatorIdleClock::default();
    let t0 = Instant::now();
    let idle = |serial: &str| vec![(serial.to_owned(), false)];
    assert!(clock.due(t0, TIMEOUT, &idle(OWNED)).is_empty());
    assert!(
        clock
            .due(t0 + TIMEOUT - Duration::from_secs(1), TIMEOUT, &idle(OWNED))
            .is_empty()
    );
    assert_eq!(clock.due(t0 + TIMEOUT, TIMEOUT, &idle(OWNED)), vec![OWNED]);
    // Busy at any point starts the wait over from the next idle sighting.
    let busy = vec![(OWNED.to_owned(), true)];
    assert!(clock.due(t0 + 2 * TIMEOUT, TIMEOUT, &busy).is_empty());
    assert!(
        clock
            .due(t0 + 3 * TIMEOUT, TIMEOUT, &idle(OWNED))
            .is_empty()
    );
    assert!(
        clock
            .due(
                t0 + 4 * TIMEOUT - Duration::from_secs(1),
                TIMEOUT,
                &idle(OWNED)
            )
            .is_empty()
    );
    assert_eq!(
        clock.due(t0 + 4 * TIMEOUT, TIMEOUT, &idle(OWNED)),
        vec![OWNED]
    );
    // A serial that is no longer a candidate is forgotten, so it starts over if it comes back.
    assert!(clock.due(t0 + 5 * TIMEOUT, TIMEOUT, &[]).is_empty());
    assert!(
        clock
            .due(t0 + 6 * TIMEOUT, TIMEOUT, &idle(OWNED))
            .is_empty()
    );
}

#[test]
fn idle_timeout_reads_the_environment_value() {
    assert_eq!(
        emulator_idle_timeout_from(None),
        Some(DEFAULT_EMULATOR_IDLE_TIMEOUT)
    );
    assert_eq!(
        emulator_idle_timeout_from(Some(" ")),
        Some(DEFAULT_EMULATOR_IDLE_TIMEOUT)
    );
    assert_eq!(
        emulator_idle_timeout_from(Some("90")),
        Some(Duration::from_secs(90))
    );
    assert_eq!(emulator_idle_timeout_from(Some("0")), None);
    assert_eq!(emulator_idle_timeout_from(Some("OFF")), None);
    assert_eq!(
        emulator_idle_timeout_from(Some("soon")),
        Some(DEFAULT_EMULATOR_IDLE_TIMEOUT)
    );
}

struct Fixture {
    svc: Arc<DeviceService>,
    fake: Arc<FakeDeviceHost>,
    killed: Arc<Mutex<Vec<String>>>,
    fail: Arc<std::sync::atomic::AtomicBool>,
    _tmp: tempfile::TempDir,
}

/// A physical phone, an emulator someone else started and an AVD that GOAT boots for thread "t"
/// (the fake hub gives it serial `emulator-5556`).
async fn fixture(emulator_idle_timeout: Option<Duration>) -> Fixture {
    let fake = FakeDeviceHost::with_android(vec![
        FakeHubDevice::android("R5CT12345AB", "phone")
            .booted()
            .physical(),
        FakeHubDevice::android("emulator-5554", "external").booted(),
        FakeHubDevice::android("Pixel_8_API_35", "Pixel_8_API_35"),
    ]);
    let tmp = tempfile::tempdir().unwrap();
    // Long agent/hub timeouts keep the background sweeper out of the way; tests drive the sweep.
    let svc = DeviceService::with_host_and_idle_config(
        tmp.path().to_path_buf(),
        "ui".into(),
        fake.clone(),
        DeviceIdleConfig {
            agent_idle_timeout: Duration::from_secs(3600),
            hub_idle_timeout: Duration::from_secs(3600),
            emulator_idle_timeout,
        },
    );
    enable_device_support(&svc, false).await;
    let killed = Arc::new(Mutex::new(Vec::new()));
    let fail = Arc::new(std::sync::atomic::AtomicBool::new(false));
    svc.emulator_idle.set_killer(Arc::new({
        let (killed, fail) = (killed.clone(), fail.clone());
        move |serial, _platform| {
            killed.lock().unwrap().push(serial);
            let failed = fail.load(std::sync::atomic::Ordering::SeqCst);
            Box::pin(async move {
                if failed {
                    Err(DeviceError::operation_failed(
                        "shutdown",
                        "timeout",
                        "still running",
                        true,
                    ))
                } else {
                    Ok(())
                }
            })
        }
    }));
    svc.open(DeviceOpenInput {
        thread_id: "t".into(),
        host_id: None,
        device_id: "Pixel_8_API_35".into(),
        platform: DevicePlatform::Android,
        boot: Some(true),
    })
    .await
    .unwrap();
    Fixture {
        svc,
        fake,
        killed,
        fail,
        _tmp: tmp,
    }
}

impl Fixture {
    fn killed(&self) -> Vec<String> {
        self.killed.lock().unwrap().clone()
    }

    async fn owned_state(&self) -> (bool, bool) {
        let state = self.svc.state().await;
        let booted = state.devices.iter().any(|d| d.id == OWNED && d.booted);
        let recorded = state
            .booted_by
            .as_deref()
            .unwrap_or(&[])
            .iter()
            .any(|r| r.device_id == OWNED);
        (booted, recorded)
    }
}

#[tokio::test]
async fn goat_booted_emulator_stops_once_unused_for_the_timeout_and_nothing_else_is_touched() {
    let f = fixture(Some(TIMEOUT)).await;
    assert_eq!(f.owned_state().await, (true, true));
    let t0 = Instant::now();
    // The agent session keeps it running however long it lasts.
    f.svc.reclaim_idle_emulators_at(t0).await;
    f.svc.reclaim_idle_emulators_at(t0 + 2 * TIMEOUT).await;
    assert!(f.killed().is_empty());

    f.svc.release_thread_if("t", || true).await;
    f.svc.reclaim_idle_emulators_at(t0 + 3 * TIMEOUT).await;
    f.svc
        .reclaim_idle_emulators_at(t0 + 4 * TIMEOUT - Duration::from_secs(1))
        .await;
    assert!(f.killed().is_empty());
    f.svc.reclaim_idle_emulators_at(t0 + 4 * TIMEOUT).await;
    // Only the emulator GOAT booted: never the physical phone or the external emulator.
    assert_eq!(f.killed(), vec![OWNED]);
    assert_eq!(f.owned_state().await, (false, false));
    f.svc.reclaim_idle_emulators_at(t0 + 10 * TIMEOUT).await;
    assert_eq!(f.killed(), vec![OWNED]);
    f.svc.shutdown_all().await;
}

#[tokio::test]
async fn an_open_preview_or_hub_call_keeps_the_emulator_running() {
    let f = fixture(Some(TIMEOUT)).await;
    f.svc.release_thread_if("t", || true).await;
    let t0 = Instant::now();
    let lease = f.svc.acquire_hub_lease().await;
    f.svc.reclaim_idle_emulators_at(t0).await;
    f.svc.reclaim_idle_emulators_at(t0 + 2 * TIMEOUT).await;
    assert!(f.killed().is_empty());
    drop(lease);
    f.svc.reclaim_idle_emulators_at(t0 + 3 * TIMEOUT).await;
    assert!(
        f.killed().is_empty(),
        "the idle wait starts when the lease ends"
    );
    f.svc.reclaim_idle_emulators_at(t0 + 4 * TIMEOUT).await;
    assert_eq!(f.killed(), vec![OWNED]);
    f.svc.shutdown_all().await;
}

#[tokio::test]
async fn a_failed_stop_keeps_the_record_and_waits_a_full_timeout_before_retrying() {
    let f = fixture(Some(TIMEOUT)).await;
    f.svc.release_thread_if("t", || true).await;
    f.fail.store(true, std::sync::atomic::Ordering::SeqCst);
    let t0 = Instant::now();
    f.svc.reclaim_idle_emulators_at(t0).await;
    f.svc.reclaim_idle_emulators_at(t0 + TIMEOUT).await;
    assert_eq!(f.killed(), vec![OWNED]);
    assert_eq!(f.owned_state().await, (true, true));
    f.svc
        .reclaim_idle_emulators_at(t0 + 2 * TIMEOUT - Duration::from_secs(1))
        .await;
    assert_eq!(f.killed().len(), 1);
    f.fail.store(false, std::sync::atomic::Ordering::SeqCst);
    f.svc.reclaim_idle_emulators_at(t0 + 2 * TIMEOUT).await;
    assert_eq!(f.killed(), vec![OWNED, OWNED]);
    assert_eq!(f.owned_state().await, (false, false));
    f.svc.shutdown_all().await;
}

#[tokio::test]
async fn no_timeout_means_no_idle_shutdown() {
    let f = fixture(None).await;
    f.svc.release_thread_if("t", || true).await;
    let t0 = Instant::now();
    f.svc.reclaim_idle_emulators_at(t0).await;
    f.svc.reclaim_idle_emulators_at(t0 + 100 * TIMEOUT).await;
    assert!(f.killed().is_empty());
    assert_eq!(f.owned_state().await, (true, true));
    f.svc.shutdown_all().await;
}

#[tokio::test]
async fn a_paused_unlisted_or_reused_serial_is_never_stopped() {
    let f = fixture(Some(TIMEOUT)).await;
    f.svc.release_thread_if("t", || true).await;
    let t0 = Instant::now();
    f.svc.pause_device(None, OWNED).await.unwrap();
    f.svc.reclaim_idle_emulators_at(t0).await;
    f.svc.reclaim_idle_emulators_at(t0 + 2 * TIMEOUT).await;
    assert!(f.killed().is_empty(), "a paused emulator is the person's");
    f.svc.resume_device(None, OWNED).await.unwrap();

    // The emulator left adb: its record may linger, but an unlisted serial is not a candidate.
    assert!(f.fake.hub().remove_device(OWNED));
    f.svc.list(false, None).await.unwrap();
    f.svc.reclaim_idle_emulators_at(t0 + 3 * TIMEOUT).await;
    f.svc.reclaim_idle_emulators_at(t0 + 5 * TIMEOUT).await;
    assert!(f.killed().is_empty(), "unlisted serial");

    // Someone else's emulator took the port: same serial, another AVD.
    f.fake
        .hub()
        .add_device(FakeHubDevice::android(OWNED, "someone_elses_avd").booted());
    f.svc.list(false, None).await.unwrap();
    f.svc.reclaim_idle_emulators_at(t0 + 6 * TIMEOUT).await;
    f.svc.reclaim_idle_emulators_at(t0 + 8 * TIMEOUT).await;
    assert!(f.killed().is_empty(), "reused port");
    f.svc.shutdown_all().await;
}

#[tokio::test]
async fn new_hub_leases_wait_while_an_idle_emulator_stops() {
    let f = fixture(Some(TIMEOUT)).await;
    f.svc.release_thread_if("t", || true).await;
    let entered = Arc::new(tokio::sync::Notify::new());
    let release = Arc::new(tokio::sync::Notify::new());
    f.svc.emulator_idle.set_killer(Arc::new({
        let (entered, release) = (entered.clone(), release.clone());
        move |_serial, _platform| {
            let (entered, release) = (entered.clone(), release.clone());
            Box::pin(async move {
                entered.notify_one();
                release.notified().await;
                Ok(())
            })
        }
    }));
    let t0 = Instant::now();
    f.svc.reclaim_idle_emulators_at(t0).await;
    let svc = f.svc.clone();
    let sweep = tokio::spawn(async move { svc.reclaim_idle_emulators_at(t0 + TIMEOUT).await });
    // Bounded wait for the stop to start before checking that leases wait on it.
    tokio::time::timeout(Duration::from_secs(10), entered.notified())
        .await
        .expect("the idle stop must start");
    let svc = f.svc.clone();
    let lease = tokio::spawn(async move {
        let _lease = svc.acquire_hub_lease().await;
    });
    // Single-threaded runtime: yielding lets the lease task run until it parks on the claim.
    for _ in 0..100 {
        tokio::task::yield_now().await;
    }
    assert!(
        !lease.is_finished(),
        "a preview must not open on a stopping emulator's hub"
    );
    release.notify_one();
    tokio::time::timeout(Duration::from_secs(10), sweep)
        .await
        .unwrap()
        .unwrap();
    tokio::time::timeout(Duration::from_secs(10), lease)
        .await
        .expect("the lease is granted once the stop is over")
        .unwrap();
    assert_eq!(f.owned_state().await, (false, false));
    f.svc.shutdown_all().await;
}

#[tokio::test]
async fn simulator_ownership_idle_reclaims_owned_only() {
    use super::super::DeviceBootRecord;
    const OWNED_SIM: &str = "0A7ED22A-DD38-470E-8CAC-A0F706BDA4FB";
    const EXTERNAL_SIM: &str = "1A7ED22A-DD38-470E-8CAC-A0F706BDA4FB";
    const PHONE: &str = "2A7ED22A-DD38-470E-8CAC-A0F706BDA4FB";
    let fake = FakeDeviceHost::new(vec![
        FakeHubDevice::ios(OWNED_SIM, "owned"),
        FakeHubDevice::ios(EXTERNAL_SIM, "external").booted(),
        FakeHubDevice::ios(PHONE, "phone").booted().physical(),
    ]);
    let tmp = tempfile::tempdir().unwrap();
    let svc = DeviceService::with_host_and_idle_config(
        tmp.path().to_path_buf(),
        "ui".into(),
        fake,
        DeviceIdleConfig {
            agent_idle_timeout: Duration::from_secs(3600),
            hub_idle_timeout: Duration::from_secs(3600),
            emulator_idle_timeout: Some(TIMEOUT),
        },
    );
    enable_device_support(&svc, false).await;
    svc.open(DeviceOpenInput {
        thread_id: "t".into(),
        host_id: None,
        device_id: OWNED_SIM.into(),
        platform: DevicePlatform::Ios,
        boot: Some(true),
    })
    .await
    .unwrap();
    {
        let mut inner = svc.inner.lock().unwrap();
        inner
            .state
            .booted_by
            .get_or_insert_with(Vec::new)
            .push(DeviceBootRecord {
                host_id: LOCAL_DEVICE_HOST_ID.into(),
                device_id: PHONE.into(),
                device_name: "phone".into(),
                thread_id: "t".into(),
            });
    }
    let killed = Arc::new(Mutex::new(Vec::new()));
    svc.emulator_idle.set_killer(Arc::new({
        let killed = killed.clone();
        move |id, platform| {
            killed.lock().unwrap().push((id, platform));
            Box::pin(async { Ok(()) })
        }
    }));
    let t0 = Instant::now();
    svc.reclaim_idle_emulators_at(t0).await;
    svc.reclaim_idle_emulators_at(t0 + TIMEOUT).await;
    assert!(killed.lock().unwrap().is_empty());
    svc.release_thread_if("t", || true).await;
    {
        let mut inner = svc.inner.lock().unwrap();
        inner
            .state
            .devices
            .iter_mut()
            .find(|d| d.id == OWNED_SIM)
            .unwrap()
            .paused = Some(true);
    }
    svc.reclaim_idle_emulators_at(t0 + 2 * TIMEOUT).await;
    svc.reclaim_idle_emulators_at(t0 + 3 * TIMEOUT).await;
    assert!(killed.lock().unwrap().is_empty());
    {
        let mut inner = svc.inner.lock().unwrap();
        inner
            .state
            .devices
            .iter_mut()
            .find(|d| d.id == OWNED_SIM)
            .unwrap()
            .paused = Some(false);
    }
    svc.reclaim_idle_emulators_at(t0 + 4 * TIMEOUT).await;
    svc.reclaim_idle_emulators_at(t0 + 5 * TIMEOUT).await;
    assert_eq!(
        *killed.lock().unwrap(),
        vec![(OWNED_SIM.to_owned(), DevicePlatform::Ios)]
    );
    svc.shutdown_all().await;
}

#[tokio::test]
async fn an_emulator_that_took_over_the_port_is_never_stopped_as_idle() {
    let f = fixture(Some(TIMEOUT)).await;
    f.svc.release_thread_if("t", || true).await;
    let t0 = Instant::now();
    f.svc.reclaim_idle_emulators_at(t0).await;
    // No listing runs between the swap and the sweep.
    assert!(f.fake.hub().rename_device(OWNED, "someone-elses"));
    f.svc.reclaim_idle_emulators_at(t0 + TIMEOUT).await;
    f.svc.reclaim_idle_emulators_at(t0 + 3 * TIMEOUT).await;
    assert!(f.killed().is_empty(), "{:?}", f.killed());
    f.svc.shutdown_all().await;
}
