//! Plan 2026-12-09 S12: physical phones on USB start with agent control once their hardware serial is
//! read; a person's Disable/Revoke is saved (adb serial and hardware serial) and survives restart, replug,
//! rediscovery and other transports of the same phone; a revoke takes effect in memory before it is saved
//! and stays in effect when the save fails; an Enable is saved before it takes effect; every discovery pass
//! ends the leases of phones that left USB or changed behind the same adb serial.

use std::sync::{Arc, Mutex};

use async_trait::async_trait;

use super::phone_relay::AndroidRead;
use super::test_support::{FakeDeviceHost, FakeHubDevice, enable_device_support};
use super::{
    DeviceOpenInput, DevicePlatform, DeviceService, DeviceServiceState, PhoneEngineBridge,
};

const USB: &str = "R5CT1ABC";
const TCP: &str = "192.168.0.7:41234";
const EMULATOR: &str = "emulator-5554";

fn phone(id: &str) -> FakeHubDevice {
    FakeHubDevice::android(id, "Pixel 9").booted().physical()
}

fn allow_control(state: &DeviceServiceState, id: &str) -> Option<Option<bool>> {
    state
        .devices
        .iter()
        .find(|d| d.id == id)
        .map(|d| d.allow_control)
}

#[derive(Default)]
struct RecordingBridge {
    revoked: Mutex<Vec<String>>,
}

#[async_trait]
impl PhoneEngineBridge for RecordingBridge {
    fn is_emergency_stopped(&self) -> bool {
        false
    }
    fn is_device_stopped(&self, _device_id: &str) -> bool {
        false
    }
    async fn resume_device(&self, _device_id: &str) {}
    async fn resume_all(&self) {}
    async fn revoke_device_control(&self, device_id: &str) {
        self.revoked.lock().unwrap().push(device_id.to_owned());
    }
}

/// Hardware serials adb would read, by adb serial (absent: unreadable).
type Identities = Arc<Mutex<Vec<(String, String)>>>;

async fn service_with(
    dir: &std::path::Path,
    fake: Arc<FakeDeviceHost>,
    identities: Identities,
) -> Arc<DeviceService> {
    let svc = DeviceService::with_host(dir.to_path_buf(), "tok".into(), fake);
    svc.set_android_adb_probe_for_test(Arc::new(move |serial: &str, read: AndroidRead| {
        (read == AndroidRead::HardwareSerial)
            .then(|| {
                identities
                    .lock()
                    .unwrap()
                    .iter()
                    .find(|(s, _)| s == serial)
                    .map(|(_, hw)| hw.clone().into_bytes())
            })
            .flatten()
    }));
    enable_device_support(&svc, true).await;
    svc
}

fn identities(pairs: &[(&str, &str)]) -> Identities {
    Arc::new(Mutex::new(
        pairs
            .iter()
            .map(|(s, hw)| ((*s).to_owned(), (*hw).to_owned()))
            .collect(),
    ))
}

async fn service(dir: &std::path::Path, fake: Arc<FakeDeviceHost>) -> Arc<DeviceService> {
    service_with(dir, fake, identities(&[(USB, "HW-1"), (TCP, "HW-1")])).await
}

#[tokio::test]
async fn usb_android_starts_with_control_and_wifi_stays_read_only() {
    let fake = FakeDeviceHost::with_android(vec![phone(USB), phone(TCP)]);
    let tmp = tempfile::tempdir().unwrap();
    let svc = service(tmp.path(), fake).await;
    let state = svc.list(false, None).await.unwrap();
    assert_eq!(allow_control(&state, USB), Some(Some(true)));
    assert_eq!(allow_control(&state, TCP), Some(Some(false)));
    assert_eq!(
        svc.android_grant_hardware_serial(None, USB).as_deref(),
        Some("HW-1")
    );
    svc.shutdown_all().await;
}

/// A phone that dropped off USB for a moment gets its automatic control back with its row, without a new
/// `device.open`.
#[tokio::test]
async fn usb_android_back_from_a_flicker_is_listed_with_control() {
    let fake = FakeDeviceHost::with_android(vec![phone(USB)]);
    let tmp = tempfile::tempdir().unwrap();
    let svc = service(tmp.path(), fake.clone()).await;
    assert!(fake.hub().remove_device(USB));
    let state = svc.list(false, None).await.unwrap();
    assert_eq!(allow_control(&state, USB), None);

    fake.hub().add_device(phone(USB));
    svc.ensure_android_phone_listed(USB).await;
    assert_eq!(allow_control(&svc.state().await, USB), Some(Some(true)));
    svc.shutdown_all().await;
}

#[tokio::test]
async fn no_automatic_grant_while_the_hardware_serial_cannot_be_read() {
    let fake = FakeDeviceHost::with_android(vec![phone(USB)]);
    let tmp = tempfile::tempdir().unwrap();
    let svc = service_with(tmp.path(), fake, identities(&[])).await;
    let state = svc.list(false, None).await.unwrap();
    assert_eq!(allow_control(&state, USB), Some(Some(false)));
    svc.shutdown_all().await;
}

#[tokio::test]
async fn android_revoke_survives_rediscovery_replug_and_restart_until_enabled() {
    let fake = FakeDeviceHost::with_android(vec![phone(USB)]);
    let tmp = tempfile::tempdir().unwrap();
    let svc = service(tmp.path(), fake.clone()).await;
    let bridge = Arc::new(RecordingBridge::default());
    svc.attach_phone_bridge(bridge.clone());
    svc.list(false, None).await.unwrap();

    let state = svc
        .set_physical_android_control(None, USB, false, None, svc.android_control_generation())
        .await
        .unwrap();
    assert_eq!(allow_control(&state, USB), Some(Some(false)));
    assert!(bridge.revoked.lock().unwrap().iter().any(|s| s == USB));
    let state = svc.list(false, None).await.unwrap();
    assert_eq!(allow_control(&state, USB), Some(Some(false)));
    assert!(fake.hub().remove_device(USB));
    svc.list(false, None).await.unwrap();
    fake.hub().add_device(phone(USB));
    let state = svc.list(false, None).await.unwrap();
    assert_eq!(allow_control(&state, USB), Some(Some(false)));
    svc.shutdown_all().await;

    let svc = service(tmp.path(), fake.clone()).await;
    let state = svc.list(false, None).await.unwrap();
    assert_eq!(allow_control(&state, USB), Some(Some(false)));
    let state = svc
        .set_physical_android_control(
            None,
            USB,
            true,
            Some("HW-1".into()),
            svc.android_control_generation(),
        )
        .await
        .unwrap();
    assert_eq!(allow_control(&state, USB), Some(Some(true)));
    svc.shutdown_all().await;
    let svc = service(tmp.path(), fake).await;
    let state = svc.list(false, None).await.unwrap();
    assert_eq!(allow_control(&state, USB), Some(Some(true)));
    svc.shutdown_all().await;
}

/// C-gate R1 #2: revoking the phone through its Wi-Fi transport also holds for its USB transport (same
/// hardware serial), across a restart.
#[tokio::test]
async fn a_revoke_through_wifi_holds_for_the_same_phone_on_usb() {
    let fake = FakeDeviceHost::with_android(vec![phone(TCP)]);
    let tmp = tempfile::tempdir().unwrap();
    let svc = service(tmp.path(), fake.clone()).await;
    svc.list(false, None).await.unwrap();
    svc.set_physical_android_control(None, TCP, false, None, svc.android_control_generation())
        .await
        .unwrap();
    fake.hub().add_device(phone(USB));
    let state = svc.list(false, None).await.unwrap();
    assert_eq!(allow_control(&state, USB), Some(Some(false)));
    svc.shutdown_all().await;
    let svc = service(tmp.path(), fake).await;
    let state = svc.list(false, None).await.unwrap();
    assert_eq!(allow_control(&state, USB), Some(Some(false)));
    svc.shutdown_all().await;
}

#[tokio::test]
async fn a_revoke_whose_save_fails_keeps_the_phone_read_only() {
    let fake = FakeDeviceHost::with_android(vec![phone(USB)]);
    let tmp = tempfile::tempdir().unwrap();
    let svc = service(tmp.path(), fake).await;
    svc.list(false, None).await.unwrap();
    let config = tmp.path().join("device").join("config.json");
    std::fs::remove_file(&config).ok();
    std::fs::create_dir_all(&config).unwrap();

    let err = svc
        .set_physical_android_control(None, USB, false, None, svc.android_control_generation())
        .await
        .unwrap_err();
    assert_eq!(err.reason, "settings_failed");
    assert_eq!(allow_control(&svc.state().await, USB), Some(Some(false)));
    let state = svc.list(false, None).await.unwrap();
    assert_eq!(allow_control(&state, USB), Some(Some(false)));
    svc.shutdown_all().await;
}

/// C-gate R1 #1: an Enable whose save fails changes nothing: no grant is published, and discovery does
/// not grant the revoked phone either.
#[tokio::test]
async fn an_enable_whose_save_fails_leaves_the_phone_revoked() {
    let fake = FakeDeviceHost::with_android(vec![phone(USB)]);
    let tmp = tempfile::tempdir().unwrap();
    let svc = service(tmp.path(), fake).await;
    svc.list(false, None).await.unwrap();
    svc.set_physical_android_control(None, USB, false, None, svc.android_control_generation())
        .await
        .unwrap();
    let config = tmp.path().join("device").join("config.json");
    std::fs::remove_file(&config).unwrap();
    std::fs::create_dir_all(&config).unwrap();
    let mut events = svc.subscribe();

    let err = svc
        .set_physical_android_control(
            None,
            USB,
            true,
            Some("HW-1".into()),
            svc.android_control_generation(),
        )
        .await
        .unwrap_err();
    assert_eq!(err.reason, "settings_failed");
    while let Ok(state) = events.try_recv() {
        assert_ne!(
            allow_control(&state, USB),
            Some(Some(true)),
            "an unsaved Enable was published"
        );
    }
    let state = svc.list(false, None).await.unwrap();
    assert_eq!(allow_control(&state, USB), Some(Some(false)));
    svc.shutdown_all().await;
}

/// C-gate R1 #3: any discovery pass (here the one `open` runs, no list) ends the lease of a phone that
/// left USB.
#[tokio::test]
async fn leaving_usb_ends_the_automatic_grant_and_its_lease_on_any_discovery_pass() {
    let fake = FakeDeviceHost::with_android(vec![
        phone(USB),
        FakeHubDevice::android(EMULATOR, "goat-dev").booted(),
    ]);
    let tmp = tempfile::tempdir().unwrap();
    let svc = service(tmp.path(), fake.clone()).await;
    let bridge = Arc::new(RecordingBridge::default());
    svc.attach_phone_bridge(bridge.clone());
    let state = svc.list(false, None).await.unwrap();
    assert_eq!(allow_control(&state, USB), Some(Some(true)));

    assert!(fake.hub().remove_device(USB));
    fake.hub().add_device(phone(TCP));
    svc.open(DeviceOpenInput {
        thread_id: "thr-open".into(),
        host_id: None,
        device_id: EMULATOR.into(),
        platform: DevicePlatform::Android,
        boot: Some(false),
    })
    .await
    .unwrap();
    let state = svc.state().await;
    assert_eq!(allow_control(&state, USB), None);
    assert_eq!(allow_control(&state, TCP), Some(Some(false)));
    assert!(!svc.has_physical_android_control_grants(None));
    assert!(
        bridge.revoked.lock().unwrap().iter().any(|s| s == USB),
        "{:?}",
        bridge.revoked.lock().unwrap()
    );
    svc.shutdown_all().await;
}

/// C-gate R1 #4: another phone behind the same adb serial never inherits the grant.
#[tokio::test]
async fn a_different_phone_behind_the_same_serial_loses_the_grant() {
    let fake = FakeDeviceHost::with_android(vec![phone(USB)]);
    let tmp = tempfile::tempdir().unwrap();
    let ids = identities(&[(USB, "HW-1")]);
    let svc = service_with(tmp.path(), fake.clone(), ids.clone()).await;
    let bridge = Arc::new(RecordingBridge::default());
    svc.attach_phone_bridge(bridge.clone());
    let state = svc.list(false, None).await.unwrap();
    assert_eq!(allow_control(&state, USB), Some(Some(true)));

    *ids.lock().unwrap() = vec![(USB.to_owned(), "HW-2".to_owned())];
    let state = svc.list(false, None).await.unwrap();
    assert_eq!(allow_control(&state, USB), Some(Some(false)));
    assert!(bridge.revoked.lock().unwrap().iter().any(|s| s == USB));
    // C-gate R2: the other phone stays read-only on later passes and after a restart, until a person
    // enables it.
    let state = svc.list(false, None).await.unwrap();
    assert_eq!(allow_control(&state, USB), Some(Some(false)));
    svc.shutdown_all().await;
    let svc = service_with(tmp.path(), fake, ids).await;
    let state = svc.list(false, None).await.unwrap();
    assert_eq!(allow_control(&state, USB), Some(Some(false)));
    let state = svc
        .set_physical_android_control(
            None,
            USB,
            true,
            Some("HW-2".into()),
            svc.android_control_generation(),
        )
        .await
        .unwrap();
    assert_eq!(allow_control(&state, USB), Some(Some(true)));
    svc.shutdown_all().await;
}

#[tokio::test]
async fn an_automatic_grant_records_the_hardware_serial() {
    let fake = FakeDeviceHost::with_android(vec![phone(USB)]);
    let tmp = tempfile::tempdir().unwrap();
    let svc = service_with(tmp.path(), fake, identities(&[(USB, "HW-USB-1")])).await;
    svc.list(false, None).await.unwrap();
    assert_eq!(
        svc.android_grant_hardware_serial(None, USB).as_deref(),
        Some("HW-USB-1")
    );
    svc.shutdown_all().await;
}

/// C-gate R2: a revoke records the revoked phone's own identity, never another phone's grant; when it
/// cannot be read, a persisted fence holds automatic grants (across a restart) until it can.
#[tokio::test]
async fn a_revoke_without_its_phone_identity_fences_automatic_grants() {
    const OTHER_USB: &str = "OTHER9";
    // Phone A over Wi-Fi only (identity unreadable for now), phone B on USB (granted automatically).
    let fake = FakeDeviceHost::with_android(vec![phone(TCP), phone(OTHER_USB)]);
    let tmp = tempfile::tempdir().unwrap();
    let ids = identities(&[(OTHER_USB, "HW-B")]);
    let svc = service_with(tmp.path(), fake.clone(), ids.clone()).await;
    let state = svc.list(false, None).await.unwrap();
    assert_eq!(allow_control(&state, OTHER_USB), Some(Some(true)));

    // Disabling A (fail closed) also drops B's grant, but records nothing of B's identity for A.
    svc.set_physical_android_control(None, TCP, false, None, svc.android_control_generation())
        .await
        .unwrap();
    // A plugged in over USB while its identity is still unknown: nothing is granted automatically.
    fake.hub().add_device(phone(USB));
    ids.lock()
        .unwrap()
        .push((USB.to_owned(), "HW-A".to_owned()));
    let state = svc.list(false, None).await.unwrap();
    assert_eq!(allow_control(&state, USB), Some(Some(false)));
    assert_eq!(allow_control(&state, OTHER_USB), Some(Some(false)));
    svc.shutdown_all().await;

    // After a restart the fence still holds.
    let svc = service_with(tmp.path(), fake.clone(), ids.clone()).await;
    let state = svc.list(false, None).await.unwrap();
    assert_eq!(allow_control(&state, USB), Some(Some(false)));
    // Once A's identity reads on its Wi-Fi serial, the fence becomes A's own revoke: A stays read-only on
    // USB, B (never revoked by a person) is granted again.
    ids.lock()
        .unwrap()
        .push((TCP.to_owned(), "HW-A".to_owned()));
    let state = svc.list(false, None).await.unwrap();
    assert_eq!(allow_control(&state, USB), Some(Some(false)));
    assert_eq!(allow_control(&state, OTHER_USB), Some(Some(true)));
    svc.shutdown_all().await;
}
