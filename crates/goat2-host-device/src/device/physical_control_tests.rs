//! Plan 2026-12-09 S12: physical phones on USB start with agent control; a person's Disable/Revoke is
//! saved and survives restart, replug and rediscovery; a revoke takes effect in memory before it is saved
//! and stays in effect when the save fails; leases end when a phone leaves USB; the hardware serial of an
//! automatic grant is recorded.

use std::sync::{Arc, Mutex};

use async_trait::async_trait;

use super::phone_relay::AndroidRead;
use super::test_support::{FakeDeviceHost, FakeHubDevice, enable_device_support};
use super::{DeviceService, DeviceServiceState, PhoneEngineBridge};

const USB: &str = "R5CT1ABC";
const TCP: &str = "192.168.0.7:41234";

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

async fn service(dir: &std::path::Path, fake: Arc<FakeDeviceHost>) -> Arc<DeviceService> {
    let svc = DeviceService::with_host(dir.to_path_buf(), "tok".into(), fake);
    enable_device_support(&svc, true).await;
    svc
}

#[tokio::test]
async fn usb_android_starts_with_control_and_wifi_stays_read_only() {
    let fake = FakeDeviceHost::with_android(vec![phone(USB), phone(TCP)]);
    let tmp = tempfile::tempdir().unwrap();
    let svc = service(tmp.path(), fake).await;
    let state = svc.list(false, None).await.unwrap();
    assert_eq!(allow_control(&state, USB), Some(Some(true)));
    assert_eq!(allow_control(&state, TCP), Some(Some(false)));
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
    // Rediscovery and a replug keep the revoke.
    let state = svc.list(false, None).await.unwrap();
    assert_eq!(allow_control(&state, USB), Some(Some(false)));
    assert!(fake.hub().remove_device(USB));
    svc.list(false, None).await.unwrap();
    fake.hub().add_device(phone(USB));
    let state = svc.list(false, None).await.unwrap();
    assert_eq!(allow_control(&state, USB), Some(Some(false)));
    svc.shutdown_all().await;

    // A restart keeps it too.
    let svc = service(tmp.path(), fake.clone()).await;
    let state = svc.list(false, None).await.unwrap();
    assert_eq!(allow_control(&state, USB), Some(Some(false)));
    // Enable clears it, and that is saved as well.
    let state = svc
        .set_physical_android_control(None, USB, true, None, svc.android_control_generation())
        .await
        .unwrap();
    assert_eq!(allow_control(&state, USB), Some(Some(true)));
    svc.shutdown_all().await;
    let svc = service(tmp.path(), fake).await;
    let state = svc.list(false, None).await.unwrap();
    assert_eq!(allow_control(&state, USB), Some(Some(true)));
    svc.shutdown_all().await;
}

#[tokio::test]
async fn a_revoke_whose_save_fails_keeps_the_phone_read_only() {
    let fake = FakeDeviceHost::with_android(vec![phone(USB)]);
    let tmp = tempfile::tempdir().unwrap();
    let svc = service(tmp.path(), fake).await;
    svc.list(false, None).await.unwrap();
    // A directory where config.json belongs makes every save fail.
    let config = tmp.path().join("device").join("config.json");
    std::fs::remove_file(&config).ok();
    std::fs::create_dir_all(&config).unwrap();

    let err = svc
        .set_physical_android_control(None, USB, false, None, svc.android_control_generation())
        .await
        .unwrap_err();
    assert_eq!(err.reason, "settings_failed");
    let state = svc.state().await;
    assert_eq!(allow_control(&state, USB), Some(Some(false)));
    // Rediscovery never re-grants it while the revoke is unsaved.
    let state = svc.list(false, None).await.unwrap();
    assert_eq!(allow_control(&state, USB), Some(Some(false)));
    svc.shutdown_all().await;
}

#[tokio::test]
async fn leaving_usb_ends_the_automatic_grant_and_its_lease() {
    let fake = FakeDeviceHost::with_android(vec![phone(USB)]);
    let tmp = tempfile::tempdir().unwrap();
    let svc = service(tmp.path(), fake.clone()).await;
    let bridge = Arc::new(RecordingBridge::default());
    svc.attach_phone_bridge(bridge.clone());
    let state = svc.list(false, None).await.unwrap();
    assert_eq!(allow_control(&state, USB), Some(Some(true)));

    // Unplugged, the phone stays reachable over Wi-Fi only: no automatic grant there, and the USB
    // lease is ended.
    assert!(fake.hub().remove_device(USB));
    fake.hub().add_device(phone(TCP));
    let state = svc.list(false, None).await.unwrap();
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

#[tokio::test]
async fn an_automatic_grant_records_the_hardware_serial() {
    let fake = FakeDeviceHost::with_android(vec![phone(USB)]);
    let tmp = tempfile::tempdir().unwrap();
    let svc = service(tmp.path(), fake).await;
    svc.set_android_adb_probe_for_test(Arc::new(|serial: &str, read: AndroidRead| {
        (read == AndroidRead::HardwareSerial && serial == USB).then(|| b"HW-USB-1".to_vec())
    }));
    svc.list(false, None).await.unwrap();
    assert_eq!(
        svc.android_grant_hardware_serial(None, USB).as_deref(),
        Some("HW-USB-1")
    );
    svc.shutdown_all().await;
}
