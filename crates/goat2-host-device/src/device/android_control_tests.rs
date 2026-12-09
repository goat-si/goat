//! Operator control grants for physical Android phones: grant and revoke, transport aliases, discovery
//! lifecycle and the phone engine revoke hook. These start from the USB control default off
//! ([usb_control_default_off]) so each grant is a person's; the default itself is in `physical_control_tests`.

use std::sync::{Arc, Mutex};

use async_trait::async_trait;

use super::test_support::{
    FakeDeviceHost, FakeHubDevice, enable_device_support, usb_control_default_off,
};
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

#[tokio::test]
async fn with_the_usb_default_off_physical_android_starts_read_only_and_grants_follow_the_connection()
 {
    let fake = FakeDeviceHost::with_android(vec![
        phone(USB),
        FakeHubDevice::android(EMULATOR, "goat-dev").booted(),
    ]);
    let tmp = tempfile::tempdir().unwrap();
    usb_control_default_off(tmp.path());
    let svc = DeviceService::with_host(tmp.path().to_path_buf(), "tok".into(), fake.clone());
    enable_device_support(&svc, true).await;

    // Discovery publishes an explicit read-only flag for the phone, none for the emulator.
    let state = svc.state().await;
    assert_eq!(allow_control(&state, USB), Some(Some(false)));
    assert_eq!(allow_control(&state, EMULATOR), Some(None));

    // Emulators, unknown serials and other hosts are refused and grant nothing.
    let err = svc
        .set_physical_android_control(None, EMULATOR, true, None, svc.android_control_generation())
        .await
        .unwrap_err();
    assert_eq!(err.code, "invalid_input");
    let err = svc
        .set_physical_android_control(None, "NOPE1", true, None, svc.android_control_generation())
        .await
        .unwrap_err();
    assert_eq!(err.code, "device_not_found");
    let err = svc
        .set_physical_android_control(
            Some("remote-a"),
            USB,
            true,
            None,
            svc.android_control_generation(),
        )
        .await
        .unwrap_err();
    assert_eq!(err.code, "device_host_unavailable");
    assert!(!svc.has_physical_android_control_grants(None));

    // Grant, publish, and keep it across a discovery refresh while the phone stays connected.
    let rev_before = svc.state().await.revision;
    let state = svc
        .set_physical_android_control(None, USB, true, None, svc.android_control_generation())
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
    svc.set_physical_android_control(None, USB, true, None, svc.android_control_generation())
        .await
        .unwrap();
    let state = svc
        .set_physical_android_control(None, USB, false, None, svc.android_control_generation())
        .await
        .unwrap();
    assert_eq!(allow_control(&state, USB), Some(Some(false)));

    // Device support off drops every grant; turning it back on starts read-only.
    svc.set_physical_android_control(None, USB, true, None, svc.android_control_generation())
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
        .set_physical_android_control(None, USB, true, None, svc.android_control_generation())
        .await
        .unwrap_err();
    assert_eq!(err.code, "permission_denied");
    assert_eq!(err.reason, "device_support_disabled");
    enable_device_support(&svc, true).await;
    assert_eq!(allow_control(&svc.state().await, USB), Some(Some(false)));
    svc.shutdown_all().await;
}

#[tokio::test]
async fn revoke_drops_every_grant_not_proven_to_be_another_phone() {
    let fake =
        FakeDeviceHost::with_android(vec![phone(USB), phone(MDNS), phone(TCP), phone(OTHER)]);
    let tmp = tempfile::tempdir().unwrap();
    let svc = DeviceService::with_host(tmp.path().to_path_buf(), "tok".into(), fake);
    enable_device_support(&svc, true).await;
    let bridge = Arc::new(RecordingBridge::default());
    svc.attach_phone_bridge(bridge.clone());
    let hw = |s: &str| Some(s.to_owned());

    // Each transport row needs its own grant: granting USB leaves the Wi-Fi rows read-only.
    let state = svc
        .set_physical_android_control(
            None,
            USB,
            true,
            hw("HW-1"),
            svc.android_control_generation(),
        )
        .await
        .unwrap();
    assert_eq!(allow_control(&state, USB), Some(Some(true)));
    assert_eq!(allow_control(&state, MDNS), Some(Some(false)));
    assert_eq!(allow_control(&state, TCP), Some(Some(false)));
    svc.set_physical_android_control(None, MDNS, true, None, svc.android_control_generation())
        .await
        .unwrap();
    svc.set_physical_android_control(
        None,
        TCP,
        true,
        hw("HW-1"),
        svc.android_control_generation(),
    )
    .await
    .unwrap();
    svc.set_physical_android_control(
        None,
        OTHER,
        true,
        hw("HW-2"),
        svc.android_control_generation(),
    )
    .await
    .unwrap();
    assert!(bridge.revoked.lock().unwrap().is_empty());

    // Revoking USB drops its mDNS name, the ip:port transport with the same hardware serial, and
    // tells the engine before returning; the phone proven different keeps its grant.
    let state = svc
        .set_physical_android_control(None, USB, false, None, svc.android_control_generation())
        .await
        .unwrap();
    for id in [USB, MDNS, TCP] {
        assert_eq!(allow_control(&state, id), Some(Some(false)), "{id}");
    }
    assert_eq!(allow_control(&state, OTHER), Some(Some(true)));
    let mut revoked = bridge.revoked.lock().unwrap().clone();
    revoked.sort();
    let mut expected = vec![USB.to_owned(), MDNS.to_owned(), TCP.to_owned()];
    expected.sort();
    assert_eq!(revoked, expected);

    // Without a recorded identity nothing proves two grants are different phones: revoking one
    // revokes the other (fail closed), in both directions.
    svc.set_physical_android_control(None, TCP, true, None, svc.android_control_generation())
        .await
        .unwrap();
    let state = svc
        .set_physical_android_control(None, OTHER, false, None, svc.android_control_generation())
        .await
        .unwrap();
    assert_eq!(allow_control(&state, TCP), Some(Some(false)));
    assert_eq!(allow_control(&state, OTHER), Some(Some(false)));
    svc.set_physical_android_control(
        None,
        USB,
        true,
        hw("HW-1"),
        svc.android_control_generation(),
    )
    .await
    .unwrap();
    svc.set_physical_android_control(None, TCP, true, None, svc.android_control_generation())
        .await
        .unwrap();
    let state = svc
        .set_physical_android_control(None, TCP, false, None, svc.android_control_generation())
        .await
        .unwrap();
    assert_eq!(allow_control(&state, USB), Some(Some(false)));
    svc.shutdown_all().await;
}

#[tokio::test]
async fn adb_disconnect_revokes_the_transport_and_its_unproven_aliases() {
    let fake = FakeDeviceHost::with_android(vec![phone(USB), phone(TCP), phone(OTHER)]);
    let tmp = tempfile::tempdir().unwrap();
    usb_control_default_off(tmp.path());
    let svc = DeviceService::with_host(tmp.path().to_path_buf(), "tok".into(), fake.clone());
    enable_device_support(&svc, true).await;
    let bridge = Arc::new(RecordingBridge::default());
    svc.attach_phone_bridge(bridge.clone());
    svc.set_physical_android_control(
        None,
        USB,
        true,
        Some("HW-1".into()),
        svc.android_control_generation(),
    )
    .await
    .unwrap();
    svc.set_physical_android_control(
        None,
        TCP,
        true,
        Some("HW-1".into()),
        svc.android_control_generation(),
    )
    .await
    .unwrap();
    svc.set_physical_android_control(
        None,
        OTHER,
        true,
        Some("HW-2".into()),
        svc.android_control_generation(),
    )
    .await
    .unwrap();

    // Disconnecting the ip:port transport revokes it and the USB transport of the same phone.
    let mut revoked = svc.revoke_physical_android_control(None, TCP).await;
    revoked.sort();
    let mut expected = vec![USB.to_owned(), TCP.to_owned()];
    expected.sort();
    assert_eq!(revoked, expected);
    let state = svc.state().await;
    assert_eq!(allow_control(&state, USB), Some(Some(false)));
    assert_eq!(allow_control(&state, OTHER), Some(Some(true)));
    assert!(bridge.revoked.lock().unwrap().iter().any(|id| id == USB));

    // A transport already gone from discovery still revokes the grants it cannot prove distinct.
    svc.set_physical_android_control(None, USB, true, None, svc.android_control_generation())
        .await
        .unwrap();
    assert!(fake.hub().remove_device(TCP));
    svc.list(false, None).await.unwrap();
    let revoked = svc.revoke_physical_android_control(None, TCP).await;
    assert_eq!(revoked.len(), 2, "{revoked:?}");
    assert!(!svc.has_physical_android_control_grants(None));
    svc.shutdown_all().await;
}

#[tokio::test]
async fn emergency_stop_pauses_a_granted_phone_until_the_operator_resumes() {
    let fake = FakeDeviceHost::with_android(vec![phone(USB)]);
    let tmp = tempfile::tempdir().unwrap();
    let svc = DeviceService::with_host(tmp.path().to_path_buf(), "tok".into(), fake);
    enable_device_support(&svc, true).await;
    svc.set_physical_android_control(None, USB, true, None, svc.android_control_generation())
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

#[tokio::test]
async fn a_grant_prepared_before_a_revoke_is_refused() {
    let fake = FakeDeviceHost::with_android(vec![phone(USB), phone(TCP)]);
    let tmp = tempfile::tempdir().unwrap();
    let svc = DeviceService::with_host(tmp.path().to_path_buf(), "tok".into(), fake);
    enable_device_support(&svc, true).await;
    svc.set_physical_android_control(None, USB, true, None, svc.android_control_generation())
        .await
        .unwrap();
    // The Wi-Fi grant reads the generation, then a revoke lands before it is recorded.
    let stale = svc.android_control_generation();
    svc.set_physical_android_control(None, USB, false, None, svc.android_control_generation())
        .await
        .unwrap();
    let err = svc
        .set_physical_android_control(None, TCP, true, None, stale)
        .await
        .unwrap_err();
    assert_eq!(err.reason, "control_changed");
    let state = svc.state().await;
    assert_eq!(allow_control(&state, TCP), Some(Some(false)));
    assert_eq!(allow_control(&state, USB), Some(Some(false)));
    // adb disconnect counts as a revoke too.
    let stale = svc.android_control_generation();
    svc.revoke_physical_android_control(None, USB).await;
    let err = svc
        .set_physical_android_control(None, TCP, true, None, stale)
        .await
        .unwrap_err();
    assert_eq!(err.reason, "control_changed");
    assert!(!svc.has_physical_android_control_grants(None));
    svc.shutdown_all().await;
}
