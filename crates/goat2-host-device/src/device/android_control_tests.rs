//! Operator control grants for physical Android phones: default read-only, grant and revoke,
//! transport aliases, discovery lifecycle and the phone engine revoke hook.

use std::sync::{Arc, Mutex};

use async_trait::async_trait;

use super::android_adb::{AdbDeviceEntry, AdbDeviceState, AdbTransportKind};
use super::test_support::{FakeDeviceHost, FakeHubDevice, enable_device_support};
use super::{
    DeviceConfigureInput, DevicePlatform, DeviceService, DeviceServiceState, PhoneEngineBridge,
};

const USB: &str = "R5CT1ABC";
const MDNS: &str = "adb-R5CT1ABC-Xy12Zq._adb-tls-connect._tcp";
const TCP: &str = "192.168.0.7:41234";
const OTHER: &str = "OTHER9";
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

fn entry(serial: &str, transport: AdbTransportKind, hardware: &str) -> AdbDeviceEntry {
    AdbDeviceEntry {
        serial: serial.to_owned(),
        state: AdbDeviceState::Device,
        transport,
        product: None,
        model: None,
        device: None,
        transport_id: None,
        hardware_serial: Some(hardware.to_owned()),
        duplicate_usb_tcp: false,
    }
}

#[tokio::test]
async fn physical_android_starts_read_only_and_grants_follow_the_connection() {
    let fake = FakeDeviceHost::with_android(vec![
        phone(USB),
        FakeHubDevice::android(EMULATOR, "goat-dev").booted(),
    ]);
    let tmp = tempfile::tempdir().unwrap();
    let svc = DeviceService::with_host(tmp.path().to_path_buf(), "tok".into(), fake.clone());
    enable_device_support(&svc, true).await;

    // Discovery publishes an explicit read-only flag for the phone, none for the emulator.
    let state = svc.state().await;
    assert_eq!(allow_control(&state, USB), Some(Some(false)));
    assert_eq!(allow_control(&state, EMULATOR), Some(None));

    // Emulators, unknown serials and other hosts are refused and grant nothing.
    let err = svc
        .set_physical_android_control(None, EMULATOR, true)
        .await
        .unwrap_err();
    assert_eq!(err.code, "invalid_input");
    let err = svc
        .set_physical_android_control(None, "NOPE1", true)
        .await
        .unwrap_err();
    assert_eq!(err.code, "device_not_found");
    let err = svc
        .set_physical_android_control(Some("remote-a"), USB, true)
        .await
        .unwrap_err();
    assert_eq!(err.code, "device_host_unavailable");
    assert!(!svc.has_physical_android_control_grants(None));

    // Grant, publish, and keep it across a discovery refresh while the phone stays connected.
    let rev_before = svc.state().await.revision;
    let state = svc
        .set_physical_android_control(None, USB, true)
        .await
        .unwrap();
    assert_eq!(allow_control(&state, USB), Some(Some(true)));
    assert!(
        state.revision > rev_before,
        "grant must publish a new revision"
    );
    let state = svc.list(false, None).await.unwrap();
    assert_eq!(allow_control(&state, USB), Some(Some(true)));

    // The phone leaves adb: the row and its grant go. Reconnecting starts read-only again.
    assert!(fake.hub().remove_device(USB));
    let state = svc.list(false, None).await.unwrap();
    assert_eq!(allow_control(&state, USB), None);
    assert!(!svc.has_physical_android_control_grants(None));
    fake.hub().add_device(phone(USB));
    let state = svc.list(false, None).await.unwrap();
    assert_eq!(allow_control(&state, USB), Some(Some(false)));

    // Revoke after a grant publishes read-only.
    svc.set_physical_android_control(None, USB, true)
        .await
        .unwrap();
    let state = svc
        .set_physical_android_control(None, USB, false)
        .await
        .unwrap();
    assert_eq!(allow_control(&state, USB), Some(Some(false)));

    // Device support off drops every grant; turning it back on starts read-only.
    svc.set_physical_android_control(None, USB, true)
        .await
        .unwrap();
    let off = DeviceConfigureInput {
        enabled: Some(false),
        agent_access_enabled: None,
        onboarding_completed: None,
        block_sensitive_apps: None,
        project_agent_access: None,
    };
    svc.configure(off).await.unwrap();
    assert!(!svc.has_physical_android_control_grants(None));
    let err = svc
        .set_physical_android_control(None, USB, true)
        .await
        .unwrap_err();
    assert_eq!(err.code, "permission_denied");
    assert_eq!(err.reason, "device_support_disabled");
    enable_device_support(&svc, true).await;
    assert_eq!(allow_control(&svc.state().await, USB), Some(Some(false)));
    svc.shutdown_all().await;
}

#[tokio::test]
async fn revoke_covers_transport_aliases_and_ends_the_engine_lease() {
    let fake =
        FakeDeviceHost::with_android(vec![phone(USB), phone(MDNS), phone(TCP), phone(OTHER)]);
    let tmp = tempfile::tempdir().unwrap();
    let svc = DeviceService::with_host(tmp.path().to_path_buf(), "tok".into(), fake);
    enable_device_support(&svc, true).await;
    let bridge = Arc::new(RecordingBridge::default());
    svc.attach_phone_bridge(bridge.clone());

    // Each transport row needs its own grant: granting USB leaves the Wi-Fi rows read-only.
    let state = svc
        .set_physical_android_control(None, USB, true)
        .await
        .unwrap();
    assert_eq!(allow_control(&state, USB), Some(Some(true)));
    assert_eq!(allow_control(&state, MDNS), Some(Some(false)));
    for id in [MDNS, TCP, OTHER] {
        svc.set_physical_android_control(None, id, true)
            .await
            .unwrap();
    }
    assert!(bridge.revoked.lock().unwrap().is_empty());

    // Revoking the USB row revokes its mDNS alias too and tells the engine before returning.
    let state = svc
        .set_physical_android_control(None, USB, false)
        .await
        .unwrap();
    assert_eq!(allow_control(&state, USB), Some(Some(false)));
    assert_eq!(allow_control(&state, MDNS), Some(Some(false)));
    assert_eq!(allow_control(&state, TCP), Some(Some(true)));
    assert_eq!(allow_control(&state, OTHER), Some(Some(true)));
    let mut revoked = bridge.revoked.lock().unwrap().clone();
    revoked.sort();
    let mut expected = vec![MDNS.to_owned(), USB.to_owned()];
    expected.sort();
    assert_eq!(revoked, expected);

    // The ip:port transport of the same phone is matched by adb's hardware serial.
    let entries = vec![
        entry(USB, AdbTransportKind::Usb, "HW-1"),
        entry(TCP, AdbTransportKind::Tcp, "HW-1"),
        entry(OTHER, AdbTransportKind::Usb, "HW-2"),
    ];
    let revoked = svc
        .revoke_physical_android_hardware_aliases(None, USB, &entries)
        .await;
    assert_eq!(revoked, vec![TCP.to_owned()]);
    let state = svc.state().await;
    assert_eq!(allow_control(&state, TCP), Some(Some(false)));
    assert_eq!(allow_control(&state, OTHER), Some(Some(true)));
    assert!(bridge.revoked.lock().unwrap().iter().any(|id| id == TCP));

    // Unknown hardware identity revokes nothing beyond what the serials prove.
    assert!(
        svc.revoke_physical_android_hardware_aliases(None, "NOPE1", &entries)
            .await
            .is_empty()
    );
    assert_eq!(allow_control(&svc.state().await, OTHER), Some(Some(true)));
    svc.shutdown_all().await;
}

#[tokio::test]
async fn emergency_stop_pauses_a_granted_phone_until_the_operator_resumes() {
    let fake = FakeDeviceHost::with_android(vec![phone(USB)]);
    let tmp = tempfile::tempdir().unwrap();
    let svc = DeviceService::with_host(tmp.path().to_path_buf(), "tok".into(), fake);
    enable_device_support(&svc, true).await;
    svc.set_physical_android_control(None, USB, true)
        .await
        .unwrap();
    svc.emergency_stop_physical_sessions().await;
    let state = svc.list(false, None).await.unwrap();
    let row = state.devices.iter().find(|d| d.id == USB).unwrap();
    assert_eq!(row.platform, DevicePlatform::Android);
    assert_eq!(
        row.paused,
        Some(true),
        "stop keeps the phone paused across refresh"
    );
    assert_eq!(row.allow_control, Some(true));
    svc.resume_physical_android(None, USB).await.unwrap();
    let row = svc
        .state()
        .await
        .devices
        .into_iter()
        .find(|d| d.id == USB)
        .unwrap();
    assert_eq!(row.paused, None);
    assert_eq!(row.allow_control, Some(true));
    svc.shutdown_all().await;
}
